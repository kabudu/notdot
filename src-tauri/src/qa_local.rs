//! Isolated Mac QA route. No provider keys, redirects, downloads or hosted retry.
use serde_json::{Value, json};
use std::{io::Cursor, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex,
    time::timeout,
};

pub const MODEL: &str = "phi4-mini:latest";
// The QA trial uses the same local manifest as the silent comparison. A tag
// alone could be rebound to a remote model.
const DIGEST: &str = "78fad5d182a7c33065e153a5f8ba210754207ba9d91973f57dffa7f487363753";
pub const OFFLINE: &str =
    "Open Ollama on this Mac with the tested Phi-4 Mini model installed, then choose Reconnect.";
const FAILED: &str = "The local model couldn’t finish. Please try again.";
const SPEECH: &str =
    "Local speech isn't ready. Check the Samantha voice and the local QA speech helper.";
const URL: &str = "http://127.0.0.1:11434/api/chat";

pub fn settings(mut s: crate::Settings) -> crate::Settings {
    s.model = MODEL.into();
    s.effort = "medium".into();
    s.voice_id = "samantha".into();
    s.voice_name = "Samantha".into();
    s.voice_provider = "local".into();
    s.speech_language = "en".into();
    s.stt_provider = "voice".into();
    s.codex_voice = false;
    s.onboarding_complete = true;
    s.open_desktop = false;
    s.automatic_updates = false;
    s.startup = notdot_core::settings::Startup::Manual;
    s.live_web_search = false;
    s.browser_use = false;
    s.computer_use = false;
    s
}

fn allowed(tags: &Value) -> bool {
    tags["models"].as_array().is_some_and(|list| {
        list.iter()
            .any(|m| m["name"] == MODEL && m["digest"] == DIGEST)
    })
}
async fn check(http: &reqwest::Client) -> Result<(), &'static str> {
    let mut res = http
        .get("http://127.0.0.1:11434/api/tags")
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .map_err(|_| OFFLINE)?;
    if !res.status().is_success() {
        return Err(OFFLINE);
    }
    let mut data = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| OFFLINE)? {
        if data.len() + chunk.len() > 1024 * 1024 {
            return Err(OFFLINE);
        }
        data.extend_from_slice(&chunk);
    }
    if !allowed(&serde_json::from_slice(&data).map_err(|_| OFFLINE)?) {
        return Err(OFFLINE);
    }
    Ok(())
}
// Use only the synthetic clip, never a previous microphone buffer.
static WARM_CLIP: std::sync::OnceLock<(u32, Vec<u8>)> = std::sync::OnceLock::new();
static LAST_ACTIVE: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
static WARMING: Mutex<()> = Mutex::const_new(());
fn touch(now: std::time::Instant, last: &mut Option<std::time::Instant>) -> bool {
    last.replace(now)
        .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(10))
}

async fn load_model(http: &reqwest::Client) -> Result<(), &'static str> {
    let res = http.post(URL)
        .json(&json!({"model": MODEL, "messages": [], "options":{"num_ctx":4096}, "keep_alive":"5m", "stream":false}))
        .send().await.map_err(|_| OFFLINE)?;
    res.error_for_status().map_err(|_| OFFLINE)?;
    Ok(())
}

pub fn prepare_capture(http: reqwest::Client) {
    if !touch(
        std::time::Instant::now(),
        &mut LAST_ACTIVE.lock().expect("local activity"),
    ) {
        return;
    }
    let Ok(guard) = WARMING.try_lock() else {
        return;
    };
    // Overlap paging after idle with the user's question. Never prime on a
    // follow-up or interruption and never place a synthetic turn in history.
    tokio::spawn(async move {
        let _guard = guard;
        let prime = async {
            if check(&http).await.is_ok() {
                let _ = load_model(&http).await;
            }
        };
        let recognise = async {
            if let Some((rate, pcm)) = WARM_CLIP.get() {
                let _ = crate::local_voice::decode_clip(*rate, pcm).await;
            }
        };
        tokio::join!(prime, recognise);
    });
}

pub async fn connect() -> Result<reqwest::Client, String> {
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(75))
        .build()
        .map_err(|_| OFFLINE)?;
    check(&http).await?;
    crate::local_voice::warm().await;
    if !crate::local_voice::ready() {
        return Err("Check this Mac’s local recognition model and reconnect.".into());
    }
    // Exercise the voice without playing anything, and load the model without user data.
    // A silent buffer alone does not exercise the spoken-token decoder.
    // Run this once per connection, never while capturing the user's turn.
    let (rate, pcm) = synthetic_pcm("Ready to listen.").await?;
    let _ = crate::local_voice::decode_clip(rate, &pcm).await;
    let _ = WARM_CLIP.set((rate, pcm));
    load_model(&http).await?;
    touch(
        std::time::Instant::now(),
        &mut LAST_ACTIVE.lock().expect("local activity"),
    );
    Ok(http)
}

fn event(
    line: &[u8],
    out: &mut String,
    emit: &mut impl FnMut(&str) -> bool,
) -> Result<bool, &'static str> {
    let e: Value = serde_json::from_slice(line).map_err(|_| FAILED)?;
    if e["model"] != MODEL
        || e["message"]["role"] != "assistant"
        || e.get("error").is_some()
        || e["message"].get("tool_calls").is_some()
    {
        return Err(FAILED);
    }
    let delta = e["message"]["content"].as_str().ok_or(FAILED)?;
    let done = e["done"].as_bool().ok_or(FAILED)?;
    if done && e["done_reason"] != "stop" {
        return Err(FAILED);
    }
    if out.len() + delta.len() > 32768 || (!delta.is_empty() && !emit(delta)) {
        return Err(FAILED);
    }
    out.push_str(delta);
    if done && out.trim().is_empty() {
        return Err(FAILED);
    }
    Ok(done)
}
pub async fn stream(
    http: &reqwest::Client,
    instructions: String,
    mut messages: Vec<Value>,
    mut emit: impl FnMut(&str) -> bool,
) -> Result<String, &'static str> {
    touch(
        std::time::Instant::now(),
        &mut LAST_ACTIVE.lock().expect("local activity"),
    );
    check(http).await?;
    messages.insert(0, json!({"role":"system","content":instructions}));
    let mut res=http.post(URL).json(&json!({"model":MODEL,"messages":messages,"stream":true,"options":{"num_ctx":4096,"temperature":0,"num_predict":768},"keep_alive":"5m"})).send().await.map_err(|_|OFFLINE)?;
    if !res.status().is_success() {
        return Err(OFFLINE);
    }
    let mut line = Vec::new();
    let mut text = String::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| FAILED)? {
        for byte in chunk {
            if byte == b'\n' {
                if !line.is_empty() && event(&line, &mut text, &mut emit)? {
                    return Ok(text);
                }
                line.clear();
            } else if line.len() < 65536 {
                line.push(byte)
            } else {
                return Err(FAILED);
            }
        }
    }
    if !line.is_empty() && event(&line, &mut text, &mut emit)? {
        return Ok(text);
    }
    Err(FAILED)
}

struct Worker {
    _child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}
static WORKER: Mutex<Option<Worker>> = Mutex::const_new(None);
impl Worker {
    fn start() -> std::io::Result<Self> {
        let path = std::env::current_exe()?.with_file_name("notdot-local-speech");
        let mut child = Command::new(path)
            .env_clear()
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self {
            input: child
                .stdin
                .take()
                .ok_or_else(|| std::io::Error::other("missing speech pipe"))?,
            output: BufReader::new(
                child
                    .stdout
                    .take()
                    .ok_or_else(|| std::io::Error::other("missing speech pipe"))?,
            ),
            _child: child,
        })
    }
    async fn render(&mut self, text: &str) -> Result<notdot_voice::AudioClip, &'static str> {
        let mut request = serde_json::to_vec(text).map_err(|_| SPEECH)?;
        request.push(b'\n');
        self.input.write_all(&request).await.map_err(|_| SPEECH)?;
        let mut rate = 0;
        let mut samples = Vec::new();
        loop {
            let hz = self.output.read_u32_le().await.map_err(|_| SPEECH)?;
            let n = self.output.read_u32_le().await.map_err(|_| SPEECH)? as usize;
            if n == 0 && hz == 0 {
                break;
            }
            if !(8000..=96000).contains(&hz)
                || (rate != 0 && hz != rate)
                || n == 0
                || n > hz as usize * 10
                || samples.len() + n > 4_000_000
            {
                return Err(SPEECH);
            }
            rate = hz;
            let mut buf = vec![0; n * 4];
            self.output.read_exact(&mut buf).await.map_err(|_| SPEECH)?;
            for &bytes in buf.as_chunks::<4>().0 {
                let f = f32::from_le_bytes(bytes);
                if !f.is_finite() {
                    return Err(SPEECH);
                }
                samples.push((f.clamp(-1., 1.) * 32767.) as i16);
            }
        }
        if !samples.iter().any(|&x| x != 0) {
            return Err(SPEECH);
        }
        let mut data = Cursor::new(Vec::new());
        let mut writer = hound::WavWriter::new(
            &mut data,
            hound::WavSpec {
                sample_rate: rate,
                channels: 1,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .map_err(|_| SPEECH)?;
        for sample in samples {
            writer.write_sample(sample).map_err(|_| SPEECH)?
        }
        writer.finalize().map_err(|_| SPEECH)?;
        Ok(notdot_voice::AudioClip {
            bytes: data.into_inner(),
            mime: "audio/wav".into(),
        })
    }
}
pub async fn speech(text: &str) -> Result<notdot_voice::AudioClip, &'static str> {
    if text.trim().is_empty() || text.len() > 4096 {
        return Err(SPEECH);
    }
    let mut slot = WORKER.lock().await;
    // Take ownership until the final marker. Dropping an interrupted read
    // kills that worker instead of replaying its tail into another reply.
    let mut worker = match slot.take() {
        Some(w) => w,
        None => Worker::start().map_err(|_| SPEECH)?,
    };
    let clip = timeout(Duration::from_secs(20), worker.render(text))
        .await
        .map_err(|_| SPEECH)??;
    *slot = Some(worker);
    Ok(clip)
}

async fn synthetic_pcm(question: &str) -> Result<(u32, Vec<u8>), &'static str> {
    let input = speech(question).await?;
    let (rate, pcm) = {
        let mut wav = hound::WavReader::new(Cursor::new(input.bytes)).map_err(|_| SPEECH)?;
        let pcm = wav
            .samples::<i16>()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| SPEECH)?
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect::<Vec<_>>();
        (wav.spec().sample_rate, pcm)
    };
    Ok((rate, pcm))
}

// Synthetic-only acceptance path in the packaged binary. No microphone or speaker.
pub async fn probe() -> Result<(), String> {
    timeout(Duration::from_secs(150), probe_turns())
        .await
        .map_err(|_| "Local probe timed out")?
}
async fn probe_turns() -> Result<(), String> {
    let session = crate::connected::Session::login().await?;
    let mut events = session.subscribe();
    let cancelled = session
        .clone()
        .submit(
            "Ava".into(),
            "Describe clouds.".into(),
            "Describe clouds.".into(),
            None,
        )
        .await?;
    session.cancel(&cancelled).await;
    loop {
        let e = events.recv().await.map_err(|_| FAILED)?;
        if e["method"] == "turn/completed" {
            if e["params"]["turn"]["status"] != "interrupted" {
                return Err("Cancel failed".into());
            }
            println!("Cancelled one synthetic turn.");
            break;
        }
    }
    for (question, expected, word) in [
        ("What is eight plus six?", "14", "fourteen"),
        ("Now add one to that.", "15", "fifteen"),
    ] {
        let (rate, pcm) = synthetic_pcm(question).await?;
        if expected == "14"
            && let Ok(mode) = std::env::var("NOTDOT_QA_IDLE_PROBE")
            && matches!(mode.as_str(), "baseline" | "prepare")
        {
            // Matched silent comparison. Allow 3.24 seconds
            // to ask the first question. No microphone is opened by this probe.
            tokio::time::sleep(Duration::from_secs(46)).await;
            if mode == "prepare" {
                session.prepare_local_capture();
            }
            tokio::time::sleep(Duration::from_millis(3240)).await;
        }
        let start = std::time::Instant::now();
        let (text, _) = crate::local_voice::decode_clip(rate, &pcm)
            .await
            .map_err(|e| e.to_string())?;
        let recognition = start.elapsed().as_millis();
        println!("Synthetic input: {text}");
        let id = session
            .clone()
            .submit("Ava".into(), text.clone(), text, None)
            .await?;
        let mut answer = String::new();
        loop {
            let e = events.recv().await.map_err(|_| FAILED)?;
            if e["params"]["turnId"] != id {
                continue;
            }
            match e["method"].as_str() {
                Some("item/agentMessage/delta") => {
                    answer.push_str(e["params"]["delta"].as_str().ok_or(FAILED)?)
                }
                Some("turn/completed") => {
                    if e["params"]["turn"]["status"] != "completed" {
                        return Err(FAILED.into());
                    }
                    break;
                }
                _ => {}
            }
        }
        let generation = start.elapsed().as_millis() - recognition;
        println!("Synthetic reply: {answer}");
        if !answer
            .split(|c: char| !c.is_alphanumeric())
            .any(|s| s == expected || s.eq_ignore_ascii_case(word))
        {
            return Err("Unexpected reply".into());
        }
        let clip = speech(&answer).await?;
        let synthesis = start.elapsed().as_millis() - recognition - generation;
        println!(
            "Recognition {recognition} ms, generation {generation} ms, synthesis {synthesis} ms, {} WAV bytes",
            clip.bytes.len()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_preparation_skips_active_conversations() {
        let mut last = None;
        let start = std::time::Instant::now();
        assert!(touch(start, &mut last));
        assert!(!touch(start + Duration::from_secs(5), &mut last));
        assert!(!touch(start + Duration::from_secs(12), &mut last));
        assert!(touch(start + Duration::from_secs(22), &mut last));
    }
    #[test]
    fn reject_unverified_model_and_empty_catalog() {
        assert!(!allowed(&json!({})));
        assert!(!allowed(
            &json!({"models":[{"name":MODEL,"digest":"other"}]})
        ));
        assert!(!allowed(
            &json!({"models":[{"name":"cloud","digest":DIGEST}]})
        ));
        assert!(allowed(&json!({"models":[{"name":MODEL,"digest":DIGEST}]})));
    }
    #[test]
    fn terminal_event_required_and_cancellation_stops_deltas() {
        let mut out = String::new();
        let mut e =
            json!({"model":MODEL,"message":{"role":"assistant","content":"Hi"},"done":false});
        let parse = |e: &Value, out: &mut String, send: bool| {
            event(e.to_string().as_bytes(), out, &mut |_| send)
        };
        assert_eq!(parse(&e, &mut out, false), Err(FAILED));
        assert!(out.is_empty());
        assert_eq!(parse(&e, &mut out, true), Ok(false));
        e["done"] = json!(true);
        e["message"]["content"] = json!("");
        e["done_reason"] = json!("length");
        assert_eq!(parse(&e, &mut out, true), Err(FAILED));
        e["done_reason"] = json!("stop");
        assert_eq!(parse(&e, &mut out, true), Ok(true));
        assert_eq!(parse(&e, &mut String::new(), true), Err(FAILED));
        e["message"]["tool_calls"] = json!([{}]);
        assert_eq!(parse(&e, &mut out, true), Err(FAILED));
        assert_eq!(out, "Hi");
    }
    #[test]
    fn local_overrides_do_not_modify_original_preferences() {
        let s = crate::Settings {
            codex_voice: true,
            open_desktop: true,
            conversation_history: true,
            history_days: 30,
            ..Default::default()
        };
        let local = settings(s.clone());
        assert!(s.codex_voice && s.open_desktop);
        assert!(!local.codex_voice && !local.open_desktop && !local.automatic_updates);
        assert_eq!(local.transcription_id(), "local");
        assert!(local.conversation_history && local.history_days == 30);
    }
}
