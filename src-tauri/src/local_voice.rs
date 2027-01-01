//! English local recognition experiment. Only linked into debug builds.
//! Pinned local engines only. No downloads or network fallback.
use notdot_voice::{
    VoiceError, VoiceErrorKind,
    realtime::{StreamStats, StreamingTranscriber},
};
use ring::digest::{SHA256, digest};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::{path::PathBuf, sync::OnceLock};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};
use zeroize::Zeroizing;

pub fn hybrid() -> bool {
    crate::qa_tiny::root().is_some() && crate::qa_mlx::root().is_some()
}

pub fn provider() -> &'static str {
    if hybrid() {
        if crate::qa_mlx::miskal_root().is_some() {
            "tinyasr_miskal_mlx"
        } else {
            "tinyasr_mlx"
        }
    } else if crate::qa_tiny::root().is_some() {
        "tinyasr"
    } else if crate::qa_mlx::root().is_some() {
        "mlx_whisper"
    } else {
        "local_whisper"
    }
}
pub fn model() -> Option<PathBuf> {
    let path = crate::qa_tiny::root()
        .or_else(crate::qa_mlx::root)
        .or_else(|| std::env::var_os("NOTDOT_QA_WHISPER_BASE_EN").map(PathBuf::from))?;
    crate::isolated_stt_vault().then_some(path)
}

pub fn ready() -> bool {
    if crate::qa_tiny::root().is_some() {
        crate::qa_tiny::ready() && (!hybrid() || crate::qa_mlx::ready())
    } else {
        crate::qa_mlx::ready()
    }
}
pub async fn warm() {
    if hybrid() {
        tokio::join!(
            crate::qa_tiny::warm(),
            crate::qa_mlx::warm(),
            crate::qa_mlx::warm_stop()
        );
    } else if crate::qa_tiny::root().is_some() {
        crate::qa_tiny::warm().await
    } else {
        crate::qa_mlx::warm().await
    }
}
pub async fn decode_clip(rate: u32, pcm: &[u8]) -> Result<(String, bool), VoiceError> {
    let mut stream = LocalVoice::new(model().ok_or_else(invalid)?, rate);
    for packet in pcm.chunks((rate as usize / 10).max(1) * 2) {
        stream.send(packet).await?;
    }
    let text = stream.commit().await?;
    Ok((text, stream.stats.uncertain))
}
pub(crate) fn invalid() -> VoiceError {
    VoiceError::new(
        VoiceErrorKind::InvalidInput,
        "Local recognition couldn’t finish. Check the English voice model and try again.",
    )
}

fn audible(pcm: &[u8]) -> bool {
    pcm.chunks_exact(2)
        .any(|x| i16::from_le_bytes([x[0], x[1]]).unsigned_abs() >= 4)
}
fn timestamp() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
// A final playback command is reversible. A question prefixed by an
// explicit correction can also skip the second pass. Keep actions, negative
// instructions and incomplete hypotheses on the verified route. The normal
// owner, echo, task and confirmation checks still apply to the final text.
fn fast_interrupt(text: &str) -> bool {
    let words = crate::interrupt::words(text);
    if matches!(
        crate::interrupt::classify(text, "", ""),
        crate::interrupt::Outcome::Stop
    ) {
        return true;
    }
    if words.len() < 4
        || words.len() > 24
        || words[0] != "actually"
        || !matches!(
            words[1].as_str(),
            "what" | "what's" | "who" | "who's" | "when" | "where" | "which" | "how" | "why"
        )
        || !text.trim_end().ends_with('?')
        || text.trim_end_matches('?').contains(['.', '!', '?', ';'])
    {
        return false;
    }
    !words.iter().any(|word| {
        matches!(
            word.as_str(),
            "not"
                | "never"
                | "no"
                | "dont"
                | "stop"
                | "cancel"
                | "confirm"
                | "approve"
                | "deny"
                | "allow"
                | "delete"
                | "send"
                | "change"
                | "remember"
                | "forget"
                | "save"
                | "remove"
                | "run"
                | "execute"
        ) || word.ends_with("n't")
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShortRoute {
    Whisper,
    Sequential,
    Concurrent,
}

fn stop_allowed(tiny: &Result<String, VoiceError>, exact: bool) -> bool {
    exact
        && match tiny {
            Ok(text) => crate::interrupt::words(text) == ["stop"],
            Err(error) => error.kind == VoiceErrorKind::NoSpeech,
        }
}

async fn short_command(
    worker: crate::qa_tiny::Worker,
    rate: u32,
    pcm: Zeroizing<Vec<u8>>,
    route: ShortRoute,
    stats: &mut StreamStats,
) -> Result<(String, bool), VoiceError> {
    // Allow only one speculative decode, including draining a late frame.
    // Other short turns use the original Whisper path without queuing a race.
    static RACE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let two_seconds = rate as usize * 2 * size_of::<i16>();
    let permit =
        (route != ShortRoute::Whisper && pcm.len() <= two_seconds && crate::qa_mlx::stop_ready())
            .then(|| RACE.try_lock().ok())
            .flatten();
    let Some(permit) = permit else {
        let (_, verified) = tokio::join!(worker.finish(), crate::qa_mlx::decode(rate, &pcm));
        return verified;
    };
    stats.miskal_stop = Some(false);
    let audio = std::sync::Arc::new(pcm);
    let copy = audio.clone();
    let mut whisper = Box::pin(async move { crate::qa_mlx::decode(rate, &copy).await });
    let mut stop = Box::pin(async move {
        let (tiny, exact) = tokio::join!(worker.finish(), crate::qa_mlx::exact_stop(rate, &audio));
        stop_allowed(&tiny, exact)
    });
    let matched = if route == ShortRoute::Concurrent {
        tokio::select! {
            biased;
            result = &mut whisper => {
                // Preserve the already completed Whisper result on disagreement.
                tokio::spawn(async move {
                    let _guard = permit;
                    let _ = stop.await;
                });
                return result;
            }
            matched = &mut stop => matched,
        }
    } else {
        stop.await
    };
    if !matched {
        return whisper.await;
    }
    if route == ShortRoute::Concurrent {
        // Consume the pending frame so the GPU worker stays warm. This task
        // has no access to the conversation and cannot publish a second answer.
        tokio::spawn(async move {
            let _guard = permit;
            let _ = whisper.await;
        });
    }
    stats.miskal_stop = Some(true);
    stats.local_verified = Some(false);
    Ok(("Stop.".into(), false))
}

pub struct LocalVoice {
    short_route: ShortRoute,
    path: PathBuf,
    rate: u32,
    pcm: Zeroizing<Vec<u8>>,
    stats: StreamStats,
    use_tiny: bool,
    verify: bool,

    tiny: Option<crate::qa_tiny::Worker>,
    received: usize,
}

impl LocalVoice {
    pub fn new(path: PathBuf, rate: u32) -> Self {
        Self::for_turn(path, rate, false)
    }
    pub fn for_turn(path: PathBuf, rate: u32, interrupt: bool) -> Self {
        let verify = hybrid() && interrupt;
        Self {
            path,
            rate,
            pcm: Zeroizing::default(),
            stats: StreamStats::default(),
            use_tiny: crate::qa_tiny::root().is_some() && (!hybrid() || interrupt),
            verify,
            short_route: if verify && crate::qa_mlx::miskal_root().is_some() {
                ShortRoute::Sequential
            } else {
                ShortRoute::Whisper
            },
            tiny: None,
            received: 0,
        }
    }
}

fn decode(
    path: PathBuf,
    rate: u32,
    samples: Zeroizing<Vec<f32>>,
) -> Result<(String, bool), VoiceError> {
    static MODEL: OnceLock<WhisperContext> = OnceLock::new();
    if samples.is_empty() || !samples.iter().any(|x| x.abs() > 0.0001) {
        return Err(VoiceError::new(VoiceErrorKind::NoSpeech, "No speech heard"));
    }
    if MODEL.get().is_none() {
        if !path.is_absolute()
            || !path.is_file()
            || path.metadata().map_err(|_| invalid())?.len() > 160_000_000
        {
            return Err(invalid());
        }
        let bytes = std::fs::read(path).map_err(|_| invalid())?;
        if digest(&SHA256, &bytes).as_ref()
            != [
                0xa0, 0x37, 0x79, 0xc8, 0x6d, 0xf3, 0x32, 0x30, 0x75, 0xf5, 0xe7, 0x96, 0xcb, 0x2c,
                0xe5, 0x02, 0x9f, 0x00, 0xec, 0x88, 0x69, 0xee, 0xe3, 0xfd, 0xfb, 0x89, 0x7a, 0xfe,
                0x36, 0xc6, 0xd0, 0x02,
            ]
        {
            return Err(invalid());
        }
        whisper_rs::install_logging_hooks();
        let mut config = WhisperContextParameters::default();
        config.use_gpu(false);
        let _ = MODEL.set(
            WhisperContext::new_from_buffer_with_params(&bytes, config).map_err(|_| invalid())?,
        );
    }
    let audio = if rate == 16000 {
        samples
    } else {
        let params = SincInterpolationParameters {
            sinc_len: 128,
            f_cutoff: 0.95,
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 128,
            window: WindowFunction::BlackmanHarris2,
        };
        let mut resampler =
            SincFixedIn::<f32>::new(16000. / f64::from(rate), 1., params, samples.len(), 1)
                .map_err(|_| invalid())?;
        Zeroizing::new(
            resampler
                .process(&[samples.as_slice()], None)
                .map_err(|_| invalid())?
                .remove(0),
        )
    };
    let context = MODEL.get().ok_or_else(invalid)?;
    let mut state = context.create_state().map_err(|_| invalid())?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_n_threads(4);
    params.set_language(Some("en"));
    params.set_no_context(true);
    params.set_temperature_inc(0.);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_print_special(false);
    state.full(params, &audio).map_err(|_| invalid())?;
    let mut text = String::new();
    let mut uncertain = false;
    for segment in state.as_iter() {
        if segment.no_speech_probability() > 0.6 {
            return Err(VoiceError::new(VoiceErrorKind::NoSpeech, "No speech heard"));
        }
        uncertain |= (0..segment.n_tokens())
            .filter_map(|i| segment.get_token(i))
            // Timestamp/control tokens are timing predictions, not words.
            .filter(|token| token.token_id() < context.token_eot())
            .filter(|token| {
                token
                    .to_str()
                    .is_ok_and(|s| s.chars().any(char::is_alphanumeric))
            })
            .any(|token| token.token_probability() < 0.2);
        text.push_str(segment.to_str().map_err(|_| invalid())?);
    }
    if text.trim().is_empty() {
        return Err(VoiceError::new(VoiceErrorKind::NoSpeech, "No speech heard"));
    }
    Ok((text.trim().into(), uncertain))
}

#[async_trait::async_trait]
impl StreamingTranscriber for LocalVoice {
    fn continuous_turn(&self) -> bool {
        true
    }
    async fn send(&mut self, pcm: &[u8]) -> Result<(), VoiceError> {
        if !(8000..=192000).contains(&self.rate)
            || !pcm.len().is_multiple_of(2)
            || self.received.saturating_add(pcm.len()) > 8_000_000
        {
            return Err(invalid());
        }
        if pcm.is_empty() {
            return Ok(());
        }
        self.received += pcm.len();
        if self.verify {
            self.pcm.extend_from_slice(pcm);
        }
        if self.use_tiny {
            if self.stats.first_audio_ms == 0 {
                self.stats.first_audio_ms = timestamp();
            }
            let mut worker = match self.tiny.take() {
                Some(w) => w,
                None => crate::qa_tiny::Worker::start(self.rate).await?,
            };
            if worker.send(pcm).await? {
                self.stats.partial_events += 1;
                if self.stats.first_partial_ms == 0 {
                    self.stats.first_partial_ms = timestamp();
                }
            }
            self.stats.audio_chunks += 1;
            self.tiny = Some(worker);
            return Ok(());
        }
        // MLX consumes the microphone's original little-endian PCM directly.
        self.pcm.extend_from_slice(pcm);
        self.stats.audio_chunks += 1;
        Ok(())
    }
    async fn commit(&mut self) -> Result<String, VoiceError> {
        if self.use_tiny {
            let start = std::time::Instant::now();
            let worker = self.tiny.take().ok_or_else(invalid)?;
            let text = if self.verify {
                let pcm = std::mem::take(&mut self.pcm);
                if !audible(&pcm) {
                    return Err(VoiceError::new(VoiceErrorKind::NoSpeech, "No speech heard"));
                }
                self.stats.local_verified = Some(true);
                let decoded = if self.stats.partial_events == 0 {
                    short_command(worker, self.rate, pcm, self.short_route, &mut self.stats).await
                } else {
                    match worker.finish().await {
                        Ok(text) if fast_interrupt(&text) => {
                            self.stats.local_verified = Some(false);
                            Ok((text, false))
                        }
                        Err(e) if e.kind == VoiceErrorKind::Refused => return Err(e),
                        _ => crate::qa_mlx::decode(self.rate, &pcm).await,
                    }
                };
                self.stats.local_decode_ms = Some(start.elapsed().as_millis() as u64);
                let (text, uncertain) = decoded?;
                self.stats.uncertain = uncertain;
                text
            } else {
                worker.finish().await?
            };
            self.stats.local_decode_ms = Some(start.elapsed().as_millis() as u64);
            self.stats.committed_segments += 1;
            return Ok(text);
        }
        let (path, rate, pcm) = (self.path.clone(), self.rate, std::mem::take(&mut self.pcm));
        let (text, uncertain) = if crate::qa_mlx::root().is_some() {
            if !audible(&pcm) {
                return Err(VoiceError::new(VoiceErrorKind::NoSpeech, "No speech heard"));
            }
            let start = std::time::Instant::now();
            let result = crate::qa_mlx::decode(rate, &pcm).await;
            self.stats.local_decode_ms = Some(start.elapsed().as_millis() as u64);
            result?
        } else {
            tokio::task::spawn_blocking(move || {
                let samples = Zeroizing::new(
                    pcm.chunks_exact(2)
                        .map(|x| f32::from(i16::from_le_bytes([x[0], x[1]])) / 32768.)
                        .collect(),
                );
                decode(path, rate, samples)
            })
            .await
            .map_err(|_| invalid())??
        };
        self.stats.uncertain = uncertain;
        self.stats.committed_segments += 1;
        Ok(text)
    }
    fn stats(&self) -> StreamStats {
        self.stats
    }
    async fn close(&mut self) {
        self.tiny = None;
        self.pcm = Zeroizing::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "requires both local workers, QA identity and synthetic fixtures"]
    async fn hybrid_replay() {
        use std::time::{Duration, Instant};
        assert!(crate::isolated_stt_vault() && hybrid());
        let manifest =
            std::fs::read_to_string(std::env::var_os("NOTDOT_HYBRID_MANIFEST").unwrap()).unwrap();
        let trials: Vec<serde_json::Value> = serde_json::from_str(&manifest).unwrap();
        let start = Instant::now();
        warm().await;
        assert!(ready());
        if trials.iter().any(|case| case["route"].is_string()) {
            assert!(crate::qa_mlx::stop_ready());
        }
        println!(
            "HYBRID {}",
            serde_json::json!({"startup_ms":start.elapsed().as_millis()})
        );
        for case in trials {
            let bytes = std::fs::read(case["path"].as_str().unwrap()).unwrap();
            let hash = digest(&SHA256, &bytes)
                .as_ref()
                .iter()
                .map(|v| format!("{v:02x}"))
                .collect::<String>();
            assert_eq!(case["sha"], hash);
            let (rate, pcm) = crate::wav_pcm(&bytes).unwrap();
            let interrupt = case["interrupt"].as_bool().unwrap();
            let mut voice = LocalVoice::for_turn(model().unwrap(), rate, interrupt);
            if let Some(route) = case["route"].as_str() {
                assert!(interrupt);
                voice.short_route = match route {
                    "hybrid" => ShortRoute::Whisper,
                    "sequential" => ShortRoute::Sequential,
                    "concurrent" => ShortRoute::Concurrent,
                    _ => panic!("unknown benchmark route"),
                };
            }
            let start = Instant::now();
            let mut end = start;
            let mut samples = 0;
            for chunk in pcm.chunks(rate as usize / 5) {
                samples += chunk.len() / 2;
                end = start + Duration::from_secs_f64(samples as f64 / f64::from(rate));
                tokio::time::sleep_until(end.into()).await;
                voice.send(chunk).await.unwrap();
            }
            let commit = Instant::now();
            let text = voice.commit().await;
            let elapsed = commit.elapsed().as_secs_f64() * 1000.;
            let last = end.elapsed().as_secs_f64() * 1000.;
            let stats = voice.stats();
            let text = match text {
                Ok(text) => text,
                Err(e) if e.kind == VoiceErrorKind::NoSpeech => String::new(),
                Err(e) => panic!("{e}"),
            };
            let outcome = if interrupt {
                match crate::interrupt::checked_request(
                    &text,
                    "Clouds form when moist air cools.",
                    "Ava",
                    stats.uncertain,
                ) {
                    crate::interrupt::Outcome::Stop => "stop",
                    crate::interrupt::Outcome::Resume(_) => "resume",
                    crate::interrupt::Outcome::Request(_) => "redirect",
                }
            } else {
                "ordinary"
            };
            println!(
                "HYBRID {}",
                serde_json::json!({"i":case["i"],"route":case["route"],"miskal":stats.miskal_stop,"sha":hash,"text":text,"uncertain":stats.uncertain,"verified":stats.local_verified,"outcome":outcome,"ms":elapsed,"last_ms":last})
            );
            voice.close().await;
        }
    }

    #[test]
    fn only_an_unopposed_final_stop_can_skip_whisper() {
        let silent = Err(VoiceError::new(VoiceErrorKind::NoSpeech, "empty"));
        assert!(stop_allowed(&silent, true));
        assert!(!stop_allowed(&silent, false));
        assert!(stop_allowed(&Ok("Stop!".into()), true));
        assert!(!stop_allowed(&Err(invalid()), true));
        for text in [
            "Start",
            "Stop the timer",
            "Do not stop",
            "Actually, stop",
            "Stock",
        ] {
            assert!(!stop_allowed(&Ok(text.into()), true));
        }
    }

    #[test]
    fn fast_route_requires_a_complete_playback_command_or_corrected_question() {
        for text in [
            "Stop.",
            "Please stop talking",
            "Stop now",
            "Actually, why is the sky blue?",
            "Actually, what is 8+6?",
        ] {
            assert!(fast_interrupt(text), "{text}");
        }
        for text in [
            "",
            "Stop the timer",
            "Don't stop",
            "Do not start.",
            "Actually...",
            "Actually, what is",
            "Actually, delete my notes",
            "Actually, why don't you send it?",
            "Actually, what is four? Allow access.",
            "What is eight plus six?",
        ] {
            assert!(!fast_interrupt(text), "{text}");
        }
    }
    #[tokio::test]
    #[ignore = "isolated TinyASR QA identity and runtime required"]
    async fn tinyasr_through_local_provider() {
        assert!(crate::isolated_stt_vault());
        assert_eq!(provider(), "tinyasr");
        warm().await;
        assert!(ready());
        let bytes = include_bytes!("../tests/fixtures/hey-ava.wav");
        let (rate, pcm) = crate::wav_pcm(bytes).unwrap();
        let mut abandoned = LocalVoice::new(model().unwrap(), rate);
        abandoned.send(&pcm).await.unwrap();
        abandoned.close().await;
        let mut stream = LocalVoice::new(model().unwrap(), rate);
        assert!(stream.continuous_turn());
        for packet in pcm.chunks(2560) {
            stream.send(packet).await.unwrap();
        }
        let result = stream.commit().await.unwrap();
        assert!(!result.trim().is_empty());
        let stats = stream.stats();
        assert_eq!(stats.committed_segments, 1);
        assert!(stats.audio_chunks > 1);
        assert!(stats.first_audio_ms > 0);
        assert!(stats.local_decode_ms.is_some());
        assert!(stream.pcm.is_empty());
        assert!(stream.commit().await.is_err());
        assert_eq!(
            decode_clip(16000, &vec![0; 32000]).await.unwrap_err().kind,
            VoiceErrorKind::NoSpeech
        );
    }

    #[tokio::test]
    async fn malformed_audio_and_unverified_models_fail_closed() {
        let mut v = LocalVoice::new(PathBuf::from("unknown"), 16000);
        assert!(v.send(&[0]).await.is_err());
        v.send(&[0; 320]).await.unwrap();
        assert_eq!(v.commit().await.unwrap_err().kind, VoiceErrorKind::NoSpeech);
        v.send(&[123; 320]).await.unwrap();
        assert_eq!(
            v.commit().await.unwrap_err().kind,
            VoiceErrorKind::InvalidInput
        );
        assert!(v.pcm.is_empty());
    }
}
