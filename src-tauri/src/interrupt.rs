//! Optional interruption without a wake phrase. The webview supplies locally
//! echo-cancelled PCM; Silero detects speech onset and preserves a bounded
//! pre-roll. The same stream continues until silence, with no mic handoff.
//! Only the active reply owner may supply a replacement request. Recognition
//! uses the selected voice backend, and cancellation revokes admission.
use crate::AppState;
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::State;

/// One chunk is at most 300 ms of 16 kHz audio.
pub const MAX_CHUNK: usize = 4_800;
/// A detection must be followed by its capture within this time.
const CAPTURE_WINDOW: Duration = Duration::from_secs(3);
/// A session that receives no audio for this long has ended.
const IDLE_LIMIT: Duration = Duration::from_secs(5);

pub struct Interrupt {
    inner: Mutex<Inner>,
    audio_ready: tokio::sync::Notify,
    /// The detector and the wake phrase it was built for.
    detector: Mutex<Option<(String, crate::wake::speech::SpeechGate)>>,
    models: PathBuf,
}
#[derive(Default)]
struct Inner {
    /// The webview reported an echo-cancelled track in this session.
    support: Option<Support>,
    #[cfg(target_os = "linux")]
    permission_until: Option<Instant>,
    session: Option<Session>,
    /// A detected session waiting for its request capture.
    triggered: Option<(String, Owner, Instant)>,
    /// The capture of the request after a detected wake phrase.
    capture: Option<(String, Owner)>,
}
#[derive(Clone, Serialize)]
pub struct Support {
    pub echo_cancellation: bool,
    pub detail: String,
}
/// Whose reply is being interrupted: the person, their permission epoch and
/// the exact spoken turn. Every later step must match it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
    pub profile: notdot_core::profiles::ProfileId,
    pub epoch: u64,
    pub turn: String,
}
struct Session {
    id: String,
    last_audio: Instant,
    priming: bool,
    owner: Owner,
    utterance: Utterance,
}

impl Session {
    fn accept_packet(&mut self, now: Instant) -> bool {
        let limit = if self.priming {
            Duration::from_secs(15)
        } else {
            IDLE_LIMIT
        };
        if now.duration_since(self.last_audio) > limit {
            return false;
        }
        self.priming = false;
        self.last_audio = now;
        true
    }
}

#[derive(Default)]
struct Utterance {
    audio: zeroize::Zeroizing<Vec<f32>>,
    // A single detection can be a transient after playback starts.
    candidate: bool,
    floor: f32,
    speaking: bool,
    quiet: usize,
    paused: bool,
    /// Samples classified as speech so far.
    voiced: usize,
    complete: bool,
}
/// Silence that ends an utterance, at 16 kHz.
const ENDPOINT: usize = 8_960; // 560 ms
/// After only a word or two ("Actually…", "Wait…") people often pause before
/// the request itself; wait longer so the request is not cut to its lead-in.
const LEAD_IN_ENDPOINT: usize = 19_200; // 1.2 s
/// Less speech than this counts as a lead-in.
const LEAD_IN_SPEECH: usize = 12_800; // 800 ms
impl Utterance {
    fn push(&mut self, samples: &[f32], speech: bool) -> bool {
        if self.complete {
            return false;
        }
        // Require two detections, retaining the first in pre-roll.
        // Once speaking, keep quiet syllables without applying the floor.
        // Learn only from non-speech before the onset. Peak-only checks
        // admit clicks and very faint residual playback tagged by the VAD.
        let speech = if self.speaking {
            speech
        } else {
            let rms =
                (samples.iter().map(|x| x * x).sum::<f32>() / samples.len().max(1) as f32).sqrt();
            if !speech {
                self.floor = 0.8 * self.floor + 0.2 * rms.min(0.003);
            }
            speech
                && rms >= (self.floor * 1.6).clamp(0.00015, 0.002)
                && samples.iter().filter(|x| x.abs() >= 0.0001).take(8).count() == 8
        };
        let onset = speech && self.candidate && !self.speaking;
        self.candidate = speech;
        self.speaking |= onset;
        self.audio.extend_from_slice(samples);
        if !self.speaking {
            let excess = self.audio.len().saturating_sub(8_000);
            self.audio.drain(..excess);
        } else {
            if speech {
                self.paused |= self.quiet >= 4_800;
                self.voiced += samples.len();
            }
            self.quiet = if speech {
                0
            } else {
                self.quiet + samples.len()
            };
            let endpoint = if self.voiced <= 4_000 && !self.paused {
                // Brief commands have a shorter tail. Longer lead-ins keep their full pause.
                // This only ends capture. Only final, verified text can stop playback.
                11_200
            } else if self.voiced <= 4_800 && !self.paused {
                // A short lead-in may still have a long hesitation.
                14_400
            } else if self.voiced < LEAD_IN_SPEECH {
                LEAD_IN_ENDPOINT
            } else if self.voiced >= 16_000 && !self.paused {
                // Silero already includes a silence tail. A fluent steering
                // request can finish after a further 200 ms of quiet.
                3_200
            } else if !self.paused {
                7_680
            } else {
                ENDPOINT
            };
            self.complete = self.quiet >= endpoint || self.audio.len() >= 192_000;
            self.audio.truncate(192_000);
        }
        onset
    }
}

impl Interrupt {
    pub fn new(models: PathBuf) -> Self {
        Self {
            inner: Mutex::default(),
            audio_ready: tokio::sync::Notify::new(),
            detector: Mutex::default(),
            models,
        }
    }
    /// Release the detector when interruption is turned off.
    pub fn unload(&self) {
        self.end();
        if let Ok(mut d) = self.detector.lock() {
            *d = None;
        }
    }
    pub fn supported(&self) -> bool {
        self.inner
            .lock()
            .ok()
            .and_then(|i| i.support.clone())
            .is_some_and(|s| s.echo_cancellation)
    }
    /// Revoke listening, a pending detection and a pending capture (settings,
    /// mute, stop, update install, person change).
    pub fn end(&self) {
        self.end_matching(None);
    }

    // Detection runs off-thread. A late packet must never revoke a newer turn.
    fn end_matching(&self, session: Option<&str>) {
        if let Ok(mut i) = self.inner.lock() {
            if session.is_some_and(|id| i.session.as_ref().is_none_or(|s| s.id != id)) {
                return;
            }
            i.session = None;
            i.triggered = None;
            i.capture = None;
            self.audio_ready.notify_one();
            #[cfg(target_os = "linux")]
            {
                i.permission_until = None;
            }
        }
    }
    /// The owner of an interruption capture, if `token` is one.
    pub fn capture_owner(&self, token: &str) -> Option<Owner> {
        self.inner.lock().ok().and_then(|i| {
            i.capture
                .as_ref()
                .filter(|(t, _)| t == token)
                .map(|(_, owner)| owner.clone())
        })
    }
    /// Single use: the capture's result is handled once.
    pub fn finish_capture(&self, token: &str) -> Option<Owner> {
        let mut i = self.inner.lock().ok()?;
        match i.capture.take() {
            Some((t, owner)) if t == token => Some(owner),
            other => {
                i.capture = other;
                None
            }
        }
    }
    /// A capture for `session` may start during a reply only just after its
    /// wake phrase was detected. Single use; returns the reply's owner.
    pub fn take_trigger(&self, session: &str, token: &str) -> Option<Owner> {
        let mut i = self.inner.lock().ok()?;
        match i.triggered.take() {
            Some((id, owner, at)) if id == session && at.elapsed() < CAPTURE_WINDOW => {
                i.capture = Some((token.to_owned(), owner.clone()));
                Some(owner)
            }
            _ => None,
        }
    }
    #[cfg(test)]
    pub fn trigger_for_test(&self, owner: Owner) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let mut i = self.inner.lock().unwrap();
        i.support = Some(Support {
            echo_cancellation: true,
            detail: "test".into(),
        });
        i.triggered = Some((id.clone(), owner, Instant::now()));
        id
    }
}

/// Why listening is not allowed right now, checked natively on every call.
async fn refusal(state: &AppState) -> Option<&'static str> {
    let s = state.snapshot.lock().await;
    if !s.settings.interrupt_enabled {
        Some("Interrupting by voice is off")
    } else if s.settings.microphone_muted {
        Some("The microphone is muted")
    } else if !s.window_visible
        || !s.settings.onboarding_complete
        || !s.voice_key_ready(&state.credentials)
    {
        Some("notdot is not ready to listen")
    } else if state.speakers.enrol_capture_active() {
        Some("A voice is being taught")
    } else if matches!(s.updates.phase.as_str(), "downloading" | "installing") {
        Some("notdot is updating")
    } else {
        None
    }
}

/// The current owner of the reply that is speaking, or why there is none.
pub async fn current_owner(state: &AppState) -> Result<Owner, String> {
    let profile = state.context().id.clone();
    let epoch = state
        .speakers
        .roster()?
        .profile(&profile)
        .ok_or("This person is no longer set up")?
        .epoch;
    let turn = state.snapshot.lock().await.speech.turn.clone();
    if turn.is_empty() {
        return Err("Nothing is being said".into());
    }
    Ok(Owner {
        profile,
        epoch,
        turn,
    })
}
/// Checked before a capture's speaker is admitted: an interruption may only
/// come from the person whose reply is held, with unchanged permissions,
/// while that same reply is still current. A refusal never switches person.
pub async fn admit(state: &AppState, token: &str, identity: &TurnLock) -> Result<(), String> {
    let Some(owner) = state.interrupt.capture_owner(token) else {
        return if token.starts_with("interrupt-") {
            Err("That interruption was cancelled".into())
        } else {
            Ok(())
        };
    };
    let current = current_owner(state).await;
    let identification = state.speakers.needs_identification();
    if identity.profile != owner.profile
        || identity.epoch != owner.epoch
        || (identification && identity.open_fallback)
        || current.as_ref() != Ok(&owner)
    {
        return Err("I didn't recognise that voice, so I'll carry on.".into());
    }
    Ok(())
}
use notdot_core::profiles::TurnLock;

/// A one-use, short-lived browser permission request. This never changes OS
/// microphone permissions. The trusted UI calls it immediately before capture.
#[tauri::command]
pub async fn interrupt_permission(
    window: tauri::WebviewWindow,
    state: State<'_, std::sync::Arc<AppState>>,
) -> Result<(), String> {
    if window.label() != "main" || !window.is_visible().unwrap_or(false) {
        return Err("Show notdot before using the microphone".into());
    }
    if state.snapshot.lock().await.settings.microphone_muted {
        return Err("The microphone is muted".into());
    }
    #[cfg(target_os = "linux")]
    {
        state
            .interrupt
            .inner
            .lock()
            .map_err(|_| "interrupt state")?
            .permission_until = Some(Instant::now() + Duration::from_secs(6));
    }
    Ok(())
}
#[cfg(any(target_os = "linux", test))]
fn trusted_media_page(label: &str, url: &tauri::Url, development: bool) -> bool {
    if label != "main" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match (url.scheme(), url.host_str(), url.port()) {
        ("tauri", Some("localhost"), None) => true,
        ("http" | "https", Some("tauri.localhost"), None) => true,
        ("http", Some("localhost" | "127.0.0.1"), Some(1420)) if development => true,
        _ => false,
    }
}
#[cfg(any(target_os = "linux", test))]
fn consume_permission(until: &mut Option<Instant>) -> bool {
    until.take().is_some_and(|at| Instant::now() < at)
}
/// WebKitGTK has no browser chrome to ask for media permission. Grant only
/// the app's own main page, following its explicit bounded request above.
#[cfg(target_os = "linux")]
pub fn webview_permission(
    view: tauri::Webview,
    kind: tauri::webview::PermissionKind,
) -> tauri::webview::PermissionResponse {
    use tauri::{
        Manager,
        webview::{PermissionKind, PermissionResponse},
    };
    if !matches!(kind, PermissionKind::Microphone) {
        return PermissionResponse::Default;
    }
    let Ok(url) = view.url() else {
        return PermissionResponse::Deny;
    };
    if !trusted_media_page(view.label(), &url, cfg!(debug_assertions)) {
        return PermissionResponse::Deny;
    }
    let Some(state) = view.try_state::<std::sync::Arc<AppState>>() else {
        return PermissionResponse::Deny;
    };
    let Ok(snapshot) = state.snapshot.try_lock() else {
        return PermissionResponse::Deny;
    };
    if !snapshot.window_visible || snapshot.settings.microphone_muted {
        return PermissionResponse::Deny;
    }
    let Ok(mut inner) = state.interrupt.inner.lock() else {
        return PermissionResponse::Deny;
    };
    if consume_permission(&mut inner.permission_until) {
        PermissionResponse::Allow
    } else {
        PermissionResponse::Deny
    }
}

#[tauri::command]
pub async fn interrupt_support(
    state: State<'_, std::sync::Arc<AppState>>,
    echo_cancellation: bool,
    detail: String,
) -> Result<(), String> {
    let mut i = state
        .interrupt
        .inner
        .lock()
        .map_err(|_| "interrupt state")?;
    i.support = Some(Support {
        echo_cancellation,
        detail: detail.chars().take(200).collect(),
    });
    if !echo_cancellation {
        i.session = None;
        i.triggered = None;
        i.capture = None;
    }
    Ok(())
}
#[tauri::command]
pub fn interrupt_status(state: State<'_, std::sync::Arc<AppState>>) -> Option<Support> {
    state
        .interrupt
        .inner
        .lock()
        .ok()
        .and_then(|i| i.support.clone())
}

/// Start listening for the wake phrase while `turn`'s reply plays.
#[tauri::command]
pub async fn interrupt_begin(
    state: State<'_, std::sync::Arc<AppState>>,
    turn: String,
    prime: bool,
) -> Result<String, String> {
    if let Some(why) = refusal(&state).await {
        return Err(why.into());
    }
    if !state.interrupt.supported() {
        return Err("Interrupting needs echo cancellation, which isn't available".into());
    }
    let owner = current_owner(&state).await?;
    if owner.turn != turn {
        return Err("That reply is no longer speaking".into());
    }
    let id = uuid::Uuid::new_v4().to_string();
    let detector_id = id.clone();
    let interrupt = state.inner().clone();
    let models = interrupt.interrupt.models.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut slot = interrupt
            .interrupt
            .detector
            .lock()
            .map_err(|_| "interrupt detector")?;
        if let Some((owner, detector)) = slot.as_mut() {
            detector.reset();
            *owner = detector_id;
        } else {
            *slot = Some((detector_id, crate::wake::speech::SpeechGate::new(&models)?));
        }
        Ok::<(), String>(())
    })
    .await
    .map_err(|e| e.to_string())??;
    // Re-check after loading: the reply or person may have changed.
    if current_owner(&state).await.as_ref() != Ok(&owner) {
        return Err("That reply is no longer speaking".into());
    }
    let mut i = state
        .interrupt
        .inner
        .lock()
        .map_err(|_| "interrupt state")?;
    i.session = Some(Session {
        id: id.clone(),
        last_audio: Instant::now(),
        priming: prime,
        owner,
        utterance: Utterance::default(),
    });
    i.triggered = None;
    i.capture = None;
    Ok(id)
}
/// Feed echo-cancelled 16 kHz audio. Returns true once at speech onset.
/// Keep feeding the same stream until interrupt_collect finishes.
#[tauri::command]
pub async fn interrupt_audio(
    state: State<'_, std::sync::Arc<AppState>>,
    session: String,
    samples: Vec<f32>,
    guarded: bool,
) -> Result<serde_json::Value, String> {
    if samples.len() > MAX_CHUNK || samples.iter().any(|s| !s.is_finite()) {
        return Err("Invalid audio".into());
    }
    if let Some(why) = refusal(&state).await {
        state.interrupt.end_matching(Some(&session));
        return Err(why.into());
    }
    let current = current_owner(&state).await.ok();
    let owner = {
        let mut i = state
            .interrupt
            .inner
            .lock()
            .map_err(|_| "interrupt state")?;
        let Some(open) = i.session.as_mut().filter(|s| s.id == session) else {
            return Err("Interrupt listening ended".into());
        };
        // The webview discards audio locally during inference. Only the
        // first packet gets extra time, never a gap in active capture.
        if current.as_ref() != Some(&open.owner) || !open.accept_packet(Instant::now()) {
            i.session = None;
            return Err("Interrupt listening ended".into());
        }
        open.owner.clone()
    };
    let interrupt = state.inner().clone();
    let packet = samples.clone();
    let detector_session = session.clone();
    let voiced = tauri::async_runtime::spawn_blocking(move || {
        let mut detector = interrupt
            .interrupt
            .detector
            .lock()
            .map_err(|_| "interrupt detector")?;
        let (id, gate) = detector
            .as_mut()
            .ok_or("Interrupt detector unavailable".to_string())?;
        if *id != detector_session {
            return Err("Interrupt listening ended".into());
        }
        gate.accept(&packet, 16_000)
    })
    .await
    .map_err(|e| e.to_string())??;
    // The echo-cancelled stream is classified for speech, not a keyword. Keep
    // the pre-roll so short commands such as Stop are never clipped at onset.
    let _ = guarded; // Compatibility with older webviews; no wake-name guard.
    // Revalidate after detection work: the same reply must still be playing.
    if current_owner(&state).await.ok().as_ref() != Some(&owner) {
        state.interrupt.end_matching(Some(&session));
        return Ok(serde_json::json!(false));
    }
    let mut i = state
        .interrupt
        .inner
        .lock()
        .map_err(|_| "interrupt state")?;
    if i.session.as_ref().is_none_or(|s| s.id != session) {
        return Ok(serde_json::json!(false));
    }
    let onset = i
        .session
        .as_mut()
        .expect("checked session")
        .utterance
        .push(&samples, voiced);
    if onset {
        i.triggered = Some((session, owner, Instant::now()));
    }
    if i.capture.is_some() {
        // The collector drains every unsent sample, so one pending signal
        // covers any number of packets received while the socket connects.
        state.interrupt.audio_ready.notify_one();
    }
    let complete = i.session.as_ref().is_some_and(|s| s.utterance.complete);
    Ok(if complete {
        serde_json::json!("complete")
    } else {
        serde_json::json!(onset)
    })
}
// Flux can hear a short "stop" as "start". Only a second, independent
// local reading may turn that ambiguous word into a playback stop. Never
// turn local text into a request, approval or change of speaker.
fn check_short_stop(models: &std::path::Path, samples: &[f32]) -> Option<bool> {
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};
    whisper_rs::install_logging_hooks();
    let mut config = WhisperContextParameters::default();
    config.use_gpu(false);
    let context =
        WhisperContext::new_with_params(models.join("ggml-tiny.en-q5_1.bin"), config).ok()?;
    let mut decoder = context.create_state().ok()?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_n_threads(3);
    params.set_temperature_inc(0.);
    params.set_language(Some("en"));
    params.set_no_context(true);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_print_special(false);
    decoder.full(params, samples).ok()?;
    let mut segments = decoder.as_iter();
    let segment = segments.next()?;
    Some(
        segments.next().is_none()
            && segment.no_speech_probability() <= 0.6
            && words(segment.to_str().ok()?) == ["stop"],
    )
}

fn ambiguous_start(text: &str, samples: usize) -> bool {
    (4_000..=40_000).contains(&samples) && words(text) == ["start"]
}

/// Collect the same echo-cancelled stream that detected speech. No microphone
/// handoff, lost first word, temporary WAV or second transcription request.
#[tauri::command]
pub async fn interrupt_collect(
    _app: tauri::AppHandle,
    state: State<'_, std::sync::Arc<AppState>>,
    session: String,
    token: String,
) -> Result<serde_json::Value, String> {
    notdot_core::request_cancel::Requests::validate(&token)?;
    let owner = state
        .interrupt
        .take_trigger(&session, &token)
        .ok_or("Interruption expired")?;
    let generation = state.quota.generation();
    let provider = state
        .snapshot
        .lock()
        .await
        .settings
        .transcription_id()
        .to_string();
    let (mut feed, recognition) =
        crate::transcription::interruption(state.inner().clone(), token.clone());
    tokio::pin!(recognition);
    let mut early_completion = None;
    let started = Instant::now();
    let audio = loop {
        if refusal(&state).await.is_some()
            || current_owner(&state).await.as_ref() != Ok(&owner)
            || state.interrupt.capture_owner(&token).as_ref() != Some(&owner)
        {
            return Err("Interruption cancelled".into());
        }
        let ready = {
            let mut i = state
                .interrupt
                .inner
                .lock()
                .map_err(|_| "interrupt state")?;
            let capture = i
                .session
                .as_mut()
                .filter(|s| s.id == session)
                .ok_or("Interruption cancelled")?;
            if capture.last_audio.elapsed() > IDLE_LIMIT {
                return Err("Microphone stopped".into());
            }
            feed.push(&capture.utterance.audio, capture.utterance.complete)?;
            if capture.utterance.complete {
                Some(std::mem::take(&mut capture.utterance.audio))
            } else {
                None
            }
        };
        if let Some(audio) = ready {
            break audio;
        }
        if started.elapsed() > Duration::from_secs(14) {
            return Err("Interruption timed out".into());
        }
        // Poll the same recognition future throughout. Dropping this command
        // cancels the stream, including when the reply owner changes.
        tokio::select! {
            result = &mut recognition => {
                if result.result.is_ok() { return Err("Unexpected early transcript".into()); }
                early_completion = Some(result);
                break zeroize::Zeroizing::new(Vec::new());
            }
            _ = state.interrupt.audio_ready.notified() => {}
            // Recheck consent and device timeout even if the mic goes quiet.
            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
    };
    #[cfg(debug_assertions)]
    let capture_end = (
        Instant::now(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
    );
    let continuity = if state.speakers.needs_identification() {
        Some((
            16_000,
            zeroize::Zeroizing::new(
                audio
                    .iter()
                    .flat_map(|s| ((s.clamp(-1., 1.) * 32767.) as i16).to_le_bytes())
                    .collect(),
            ),
        ))
    } else {
        None
    };
    #[cfg(debug_assertions)]
    let audio_ms = audio.len() / 16;
    let completion = if let Some(result) = early_completion {
        result
    } else {
        tokio::time::timeout(Duration::from_secs(15), recognition)
            .await
            .map_err(|_| "Interruption recognition timed out")?
    };
    #[cfg(debug_assertions)]
    let finalisation_ms = capture_end.0.elapsed().as_millis();
    #[cfg(debug_assertions)]
    let error_kind = completion.result.as_ref().err().map(|error| error.kind);
    #[cfg(debug_assertions)]
    let provider = if completion.is_local() {
        crate::local_voice::provider().to_owned()
    } else {
        provider
    };
    let heard = match completion.result {
        Err(error) if error.kind == notdot_voice::VoiceErrorKind::Refused => {
            Err(crate::Heard::Refused(error.to_string()))
        }
        result => crate::quota::finish(&state, &provider, generation, "stt", result)
            .await
            .map_err(crate::Heard::Failed),
    };
    let heard = match heard {
        Ok(text) if completion.stats.is_some_and(|s| s.uncertain) => {
            Err(crate::Heard::Uncertain(text))
        }
        other => other,
    };
    #[cfg(debug_assertions)]
    let mut local_check = None;
    let heard = match heard {
        Ok(ref text) | Err(crate::Heard::Uncertain(ref text))
            if provider == "deepgram" && ambiguous_start(text, audio.len()) =>
        {
            let models = state.interrupt.models.clone();
            let check = tokio::time::timeout(
                Duration::from_millis(1500),
                tokio::task::spawn_blocking(move || check_short_stop(&models, &audio)),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .flatten();
            #[cfg(debug_assertions)]
            {
                local_check = Some(match check {
                    Some(true) => "confirmed_stop",
                    Some(false) => "not_stop",
                    None => "unavailable",
                });
            }
            if check == Some(true) {
                Ok("stop".to_owned())
            } else {
                heard
            }
        }
        _ => heard,
    };
    let result = crate::interrupt_result(&state, &token, heard, continuity).await;
    #[cfg(debug_assertions)]
    if crate::is_qa(&_app)
        && let Ok(dir) = crate::app_data_directory(&_app)
    {
        let outcome = result["interrupt"].as_str().unwrap_or("unknown");
        let timing = serde_json::json!({
            "capture_end_ms": capture_end.1,
            "collection_ms": capture_end.0.duration_since(started).as_millis(),
            "finalisation_ms": finalisation_ms,
            "stream": completion.stats,
            "success": matches!(outcome,"request"|"stop"),
            "outcome": outcome,
            "reason": result["reason"],
            "error_kind":error_kind,
            "audio_ms": audio_ms,
            "stop_check": local_check,
            "decision_ms": capture_end.0.elapsed().as_millis(),
            "provider": provider,
        });
        // Keep the latest report for existing readers and retain a short
        // in-session history. Never persist the result body or transcript.
        let mut log = state.visual.lock().await;
        crate::remember_timing(&mut log.interruptions, timing.clone());
        let mut report = timing;
        report["history"] = serde_json::json!(log.interruptions);
        drop(log);
        let _ = crate::file_dialog::write_atomic(
            &dir.join("interrupt-stream-status.json"),
            report.to_string().as_bytes(),
        );
    }
    Ok(result)
}

#[tauri::command]
pub fn interrupt_end(state: State<'_, std::sync::Arc<AppState>>) {
    state.interrupt.end();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResumeReason {
    Expired,
    VoiceRefused,
    RecognitionFailed,
    OwnerChanged,
    SpeakerMismatch,
    Uncertain,
    Empty,
    Echo,
    Continue,
}
impl ResumeReason {
    pub fn response(self) -> serde_json::Value {
        let line = match self {
            Self::Expired => "That interruption expired.",
            Self::VoiceRefused => "I didn't recognise that voice, so I'll carry on.",
            Self::RecognitionFailed | Self::Uncertain => {
                "I couldn't hear that clearly, so I'll carry on."
            }
            Self::OwnerChanged => "The reply changed, so I'll carry on.",
            Self::SpeakerMismatch => "I heard more than one voice, so I'll carry on.",
            Self::Empty => "I didn't hear a request, so I'll carry on.",
            Self::Continue => "I’ll carry on.",
            Self::Echo => "That sounded like my own voice, so I'll carry on.",
        };
        serde_json::json!({"interrupt":"resume", "reason":self, "line":line})
    }
}

/// What an interruption's recognised request means.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Keep the original reply: silence, notdot's own words, or a refusal.
    Resume(ResumeReason),
    /// Stop speaking and wait.
    Stop,
    /// A new request or correction.
    Request(String),
}
pub(crate) fn words(text: &str) -> Vec<String> {
    // Normalise curly apostrophes before splitting: "that’s all" is one phrase.
    text.replace(['’', '‘'], "'")
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(|w| w.trim_matches('\''))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}
pub fn checked_request(text: &str, reply: &str, name: &str, uncertain: bool) -> Outcome {
    match classify(text, reply, name) {
        Outcome::Request(_) if uncertain => Outcome::Resume(ResumeReason::Uncertain),
        outcome => outcome,
    }
}

#[test]
fn unclear_speech_can_stop_but_cannot_redirect_playback() {
    let change = "Actually, tell me about Leeds";
    assert_eq!(
        checked_request("Stop", "a reply", "Ava", true),
        Outcome::Stop
    );
    assert!(matches!(
        checked_request(change, "a reply", "Ava", true),
        Outcome::Resume(_)
    ));
    assert!(matches!(
        checked_request(change, "a reply", "Ava", false),
        Outcome::Request(_)
    ));
}

/// Classify a recognised interruption against the reply that was playing.
pub fn classify(transcript: &str, reply: &str, wake_name: &str) -> Outcome {
    let name = words(wake_name);
    let mut heard = words(transcript);
    // Drop a repeated wake phrase at the start: "hey ava, stop".
    if heard.first().map(String::as_str) == Some("hey") {
        heard.remove(0);
    }
    // An empty or punctuation-only name has no words to drop.
    while !name.is_empty() && heard.len() >= name.len() && heard[..name.len()] == name[..] {
        heard.drain(..name.len());
    }
    if heard.is_empty() {
        return Outcome::Resume(ResumeReason::Empty);
    }
    // A repeated Stop can arrive in one final transcript. Never act on
    // partial text or match arbitrary requests that merely mention stop.
    if heard.iter().all(|word| word == "stop") {
        return Outcome::Stop;
    }
    let mut reply = words(reply);
    let joined = heard.join(" ");
    // A negated command is not a replacement request either. Forwarding
    // it would still cancel the reply the listener wanted to keep.
    if matches!(
        joined.as_str(),
        "do not stop"
            | "don't stop"
            | "dont stop"
            | "please don't stop"
            | "please do not stop"
            | "don't stop talking"
            | "do not stop talking"
    ) {
        return Outcome::Resume(if heard == reply {
            ResumeReason::Echo
        } else {
            ResumeReason::Continue
        });
    }
    if matches!(
        joined.as_str(),
        "stop talking"
            | "stop now"
            | "please stop talking"
            | "stop talking please"
            | "stop speaking"
            | "please stop speaking"
            | "stop it"
            | "that's enough"
            | "that's all"
            | "enough"
            | "be quiet"
            | "quiet"
            | "cancel"
            | "never mind"
            | "shush"
            | "hush"
            | "stop please"
            | "please stop"
            | "ok stop"
            | "okay stop"
    ) {
        return Outcome::Stop;
    }
    // Recognition can render the same number as digits or speech. Match
    // numeric fragments too, without swallowing a single-word correction
    // like a place name. A steering prefix remains part of the request.
    // Echo cancellation may leave a few words from the playing sentence
    // immediately before the command. Require an exact multiword match.
    if let [prefix @ .., last] = heard.as_slice()
        && last == "stop"
        && (2..=6).contains(&prefix.len())
        && !reply.iter().any(|w| w == "stop")
        && !prefix.iter().any(|w| {
            matches!(
                w.as_str(),
                "not" | "never" | "don't" | "dont" | "cannot" | "can't"
            )
        })
        && reply.windows(prefix.len()).any(|part| part == prefix)
    {
        return Outcome::Stop;
    }
    for token in heard.iter_mut().chain(reply.iter_mut()) {
        if let Some(n) = [
            "zero",
            "one",
            "two",
            "three",
            "four",
            "five",
            "six",
            "seven",
            "eight",
            "nine",
            "ten",
            "eleven",
            "twelve",
            "thirteen",
            "fourteen",
            "fifteen",
            "sixteen",
            "seventeen",
            "eighteen",
            "nineteen",
            "twenty",
        ]
        .iter()
        .position(|w| *w == token)
        {
            *token = n.to_string();
        }
    }
    let numeric = heard.len() == 1 && heard[0].bytes().all(|b| b.is_ascii_digit());
    if (heard.len() >= 2 || numeric) && !reply.is_empty() {
        let required = (heard.len() * 7).div_ceil(10);
        if heard
            .windows(required)
            .any(|fragment| reply.windows(required).any(|part| part == fragment))
        {
            return Outcome::Resume(ResumeReason::Echo);
        }
    }
    Outcome::Request(transcript.trim().to_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn media_permission_is_one_use_expiring_and_restricted_to_owned_pages() {
        let owned = tauri::Url::parse("tauri://localhost/index.html").unwrap();
        assert!(super::trusted_media_page("main", &owned, false));
        assert!(!super::trusted_media_page("orb-input", &owned, false));
        for value in [
            "https://example.com",
            "https://tauri.localhost.evil.test",
            "http://localhost:8109",
            "file:///tmp/page.html",
            "http://user@tauri.localhost",
        ] {
            assert!(
                !super::trusted_media_page("main", &tauri::Url::parse(value).unwrap(), false),
                "{value}"
            );
        }
        let development = tauri::Url::parse("http://localhost:1420").unwrap();
        assert!(!super::trusted_media_page("main", &development, false));
        assert!(super::trusted_media_page("main", &development, true));
        let mut lease = Some(std::time::Instant::now() + std::time::Duration::from_secs(6));
        assert!(super::consume_permission(&mut lease));
        assert!(!super::consume_permission(&mut lease));
        lease = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
        assert!(!super::consume_permission(&mut lease));
    }

    #[test]
    fn speech_onset_keeps_short_commands_and_bounds_silence_and_audio() {
        let mut capture = super::Utterance::default();
        for _ in 0..100 {
            assert!(!capture.push(&[0.; 1600], false));
        }
        assert_eq!(
            capture.audio.len(),
            8000,
            "idle audio is only a half-second pre-roll"
        );
        assert!(!capture.push(&[0.3; 1600], true), "ignore one transient");
        assert!(!capture.push(&[0.00001; 1600], true), "silent VAD tail");
        assert!(!capture.push(&[0.1; 1600], true), "start a new candidate");
        assert!(
            capture.push(&[0.2; 1600], true),
            "sustained speech pauses playback"
        );
        assert!(capture.audio.contains(&0.1), "retain the first syllable");
        assert!(
            !capture.push(&[0.2; 1600], true),
            "only one onset per utterance"
        );
        for _ in 0..6 {
            capture.push(&[0.; 1600], false);
        }
        assert!(!capture.complete, "a short word may be a lead-in");
        for _ in 0..6 {
            capture.push(&[0.; 1600], false);
        }
        assert!(capture.complete, "silence submits a short Stop");
        assert!(capture.audio.contains(&0.2), "first word is retained");
        // "Actually," then a natural pause, then the request: one utterance.
        let mut steer = super::Utterance::default();
        for _ in 0..5 {
            steer.push(&[0.2; 1600], true);
        }
        for _ in 0..8 {
            steer.push(&[0.; 1600], false);
        }
        assert!(
            !steer.complete,
            "an 800 ms pause after a lead-in keeps listening"
        );
        for _ in 0..10 {
            steer.push(&[0.2; 1600], true);
        }
        for _ in 0..5 {
            steer.push(&[0.; 1600], false);
        }
        assert!(!steer.complete);
        steer.push(&[0.; 1600], false);
        assert!(steer.complete, "a full request ends by 600 ms");
        let mut long = super::Utterance::default();
        for _ in 0..200 {
            long.push(&[0.2; 1600], true);
        }
        assert_eq!(
            long.audio.len(),
            192000,
            "all buffers are capped at twelve seconds"
        );
        assert!(long.complete);
    }
    #[test]
    fn quiet_playback_and_clicks_do_not_pause_but_a_short_command_does() {
        let mut u = Utterance::default();
        for _ in 0..12 {
            u.push(&[0.001; 1600], false);
        }
        for _ in 0..3 {
            assert!(!u.push(&[0.0011; 1600], true));
        }
        let mut click = [0.; 1600];
        click[0] = 1.;
        for _ in 0..2 {
            assert!(!u.push(&click, true));
        }
        assert!(!u.push(&[0.005; 1600], true));
        assert!(u.push(&[0.005; 1600], true));
        for _ in 0..6 {
            u.push(&[0.; 1600], false);
        }
        assert!(!u.complete);
        u.push(&[0.; 1600], false);
        assert!(u.complete);
    }
    #[test]
    fn short_lead_in_survives_eight_tenths_of_a_second() {
        let mut u = Utterance::default();
        for _ in 0..4 {
            u.push(&[0.2; 1600], true);
        }
        for _ in 0..8 {
            u.push(&[0.; 1600], false);
        }
        assert!(!u.complete);
        u.push(&[0.2; 1600], true);
        assert!(u.paused);
    }
    #[test]
    fn fluent_steering_finishes_in_two_quiet_packets() {
        let mut u = Utterance::default();
        for _ in 0..13 {
            u.push(&[0.2; 1600], true);
        }
        u.push(&[0.; 1600], false);
        assert!(!u.complete);
        u.push(&[0.; 1600], false);
        assert!(u.complete);
    }
    #[test]
    fn shipped_speech_model_detects_speech_without_a_wake_phrase() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut gate = crate::wake::speech::SpeechGate::new(&root.join("resources/wake")).unwrap();
        let mut wav = hound::WavReader::open(root.join("tests/fixtures/negative.wav")).unwrap();
        let rate = wav.spec().sample_rate;
        let pcm: Vec<f32> = wav
            .samples::<i16>()
            .map(|s| f32::from(s.unwrap()) / 32768.)
            .collect();
        let mut heard = false;
        let mut capture = super::Utterance::default();
        for chunk in pcm.chunks((rate / 10) as usize) {
            heard |= capture.push(chunk, gate.accept(chunk, rate).unwrap());
        }
        assert!(
            heard,
            "ordinary speech with no keyword must open interruption capture"
        );
        gate.reset();
        assert!(
            !gate.accept(&[0.; 16000], 16000).unwrap(),
            "silence is not an interruption"
        );
    }

    use super::*;
    #[test]
    fn a_stale_detector_cannot_cancel_a_newer_capture() {
        let listener = Interrupt::new(PathBuf::new());
        let owner = Owner {
            profile: notdot_core::profiles::ProfileId::random(),
            epoch: 1,
            turn: "next".into(),
        };
        listener.inner.lock().unwrap().session = Some(Session {
            id: "next".into(),
            owner: owner.clone(),
            last_audio: Instant::now(),
            priming: false,
            utterance: Utterance::default(),
        });
        listener.inner.lock().unwrap().capture = Some(("capture".into(), owner.clone()));
        listener.end_matching(Some("old"));
        assert_eq!(listener.capture_owner("capture"), Some(owner));
        listener.end_matching(Some("next"));
        assert_eq!(listener.capture_owner("capture"), None);
    }

    #[test]
    fn local_check_only_handles_an_isolated_short_command() {
        assert!(ambiguous_start("Start.", 16000));
        for s in [
            "Stop",
            "Start over",
            "Don't start",
            "Actually, start the timer",
        ] {
            assert!(!ambiguous_start(s, 16000));
        }
        assert!(!ambiguous_start("start", 48000));
    }

    #[test]
    #[ignore = "local synthetic command corpus"]
    fn local_stop_replay() {
        let base = PathBuf::from(std::env::var_os("STOP_AUDIO").unwrap());
        let models = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/wake");
        for i in 0..4 {
            for (name, expected) in [("pad", true), ("start", false)] {
                let mut reader =
                    hound::WavReader::open(base.join(format!("{name}{i}.wav"))).unwrap();
                let audio = reader
                    .samples::<i16>()
                    .map(|s| f32::from(s.unwrap()) / 32768.)
                    .collect::<Vec<_>>();
                let started = Instant::now();
                let verdict = check_short_stop(&models, &audio);
                println!("{name}{i} {verdict:?} {:?}", started.elapsed());
                assert_eq!(verdict, Some(expected));
            }
        }
    }

    #[test]
    fn stop_recovers_repetitions_and_short_playback_bleed() {
        let reply = "Bees use sight and smell to find flowers. They follow colour.";
        for command in [
            "Stop, stop!",
            "stop now",
            "Please stop talking",
            "to find flowers. Stop!",
            "Sight and smell stop",
        ] {
            assert_eq!(checked_request(command, reply, "Ava", true), Outcome::Stop);
        }
        for command in [
            "Don't stop",
            "bus stop",
            "when will they stop",
            "stop and tell me why",
            "flowers stop",
        ] {
            assert_ne!(classify(command, reply, "Ava"), Outcome::Stop);
        }
        for command in ["Do not stop.", "Don't stop", "Please do not stop"] {
            assert_eq!(
                classify(command, reply, "Ava"),
                Outcome::Resume(ResumeReason::Continue)
            );
        }
        for echo in ["At the bus stop", "Please do not stop", "They never stop"] {
            assert_eq!(
                classify(echo, echo, "Ava"),
                Outcome::Resume(ResumeReason::Echo)
            );
        }
        assert_eq!(ResumeReason::Expired.response()["reason"], "expired");
        assert_eq!(
            ResumeReason::OwnerChanged.response()["reason"],
            "owner_changed"
        );
    }

    #[test]
    fn interruptions_are_classified_without_guessing() {
        let reply =
            "The forecast for Leeds is mild with light rain this afternoon, then clearer skies.";
        assert_eq!(
            classify("", reply, "Ava"),
            Outcome::Resume(ResumeReason::Empty)
        );
        assert_eq!(
            classify("Hey Ava", reply, "Ava"),
            Outcome::Resume(ResumeReason::Empty)
        );
        assert_eq!(classify("Hey Ava, stop.", reply, "Ava"), Outcome::Stop);
        assert_eq!(classify("stop talking", reply, "Ava"), Outcome::Stop);
        assert!(matches!(
            classify("light rain this afternoon, then clearer", reply, "Ava"),
            Outcome::Resume(_)
        ));
        assert_eq!(
            classify("Actually, I meant Manchester", reply, "Ava"),
            Outcome::Request("Actually, I meant Manchester".into())
        );
        assert_eq!(
            classify("what about tomorrow", reply, "Ava"),
            Outcome::Request("what about tomorrow".into())
        );
        // A single shared word is not treated as echo.
        assert!(matches!(
            classify("Leeds", reply, "Ava"),
            Outcome::Request(_)
        ));
        // Curly apostrophes from recognition are normal speech.
        assert_eq!(classify("That’s all.", reply, "Ava"), Outcome::Stop);
        assert_eq!(
            classify("Hey Ava, that’s enough", reply, "Ava"),
            Outcome::Stop
        );
        // An empty or punctuation-only name cannot loop or drop words.
        assert_eq!(classify("stop", reply, ""), Outcome::Stop);
        assert_eq!(
            classify("what about tomorrow", reply, "..."),
            Outcome::Request("what about tomorrow".into())
        );
    }

    #[test]
    fn longer_preparation_is_bounded_and_only_applies_before_audio() {
        let now = Instant::now();
        let session = || Session {
            id: String::new(),
            last_audio: now,
            priming: true,
            owner: Owner {
                profile: notdot_core::profiles::ProfileId::random(),
                epoch: 0,
                turn: "reply".into(),
            },
            utterance: Utterance::default(),
        };
        assert!(!session().accept_packet(now + Duration::from_secs(16)));
        let mut primed = session();
        assert!(primed.accept_packet(now + Duration::from_secs(12)));
        assert!(!primed.accept_packet(now + Duration::from_secs(18)));
    }

    #[test]
    fn numeric_echo_does_not_create_another_turn() {
        let reply = "Five plus seven is 12.";
        for echo in ["twelve", "12.", "is twelve", "5 plus 7 is twelve"] {
            assert!(matches!(classify(echo, reply, "Ava"), Outcome::Resume(_)));
        }
        for change in ["thirteen", "Actually, make it thirteen"] {
            assert!(matches!(
                classify(change, reply, "Ava"),
                Outcome::Request(_)
            ));
        }
        assert_eq!(classify("Stop", reply, "Ava"), Outcome::Stop);
    }

    async fn ready(state: &std::sync::Arc<AppState>, turn: &str) {
        let mut s = state.snapshot.lock().await;
        s.settings.interrupt_enabled = true;
        s.settings.wake_enabled = true;
        s.settings.onboarding_complete = true;
        s.key_configured = true;
        s.speech = notdot_core::spoken_reply::SpokenReply::immediate(turn.into(), "Reply".into());
    }
    fn lock(state: &AppState, token: &str, profile: &notdot_core::profiles::ProfileId) -> TurnLock {
        let notdot_core::profiles::Admission::Admit(lock) = state.speakers.roster().unwrap().admit(
            token,
            &notdot_core::profiles::SpeakerOutcome::Recognised {
                profile: profile.clone(),
                score: 0.99,
            },
        ) else {
            panic!("admission")
        };
        lock
    }
    #[tokio::test]
    async fn only_the_reply_owner_can_interrupt_and_a_refusal_never_switches_person() {
        use notdot_core::profiles::{Actor, SpeakerOutcome};
        let dir = tempfile::tempdir().unwrap();
        let state = crate::test_support::state(dir.path());
        let mut roster = state.speakers.roster().unwrap();
        let owner = roster.owner().clone();
        let member = roster.add_member(&Actor::LocalDevice, "Member").unwrap();
        for id in [owner.clone(), member.clone()] {
            roster
                .set_voice_enrolled(&Actor::LocalDevice, &id, true)
                .unwrap();
        }
        state.speakers.save_roster(roster).unwrap();
        crate::test_support::admit(
            &state,
            SpeakerOutcome::Recognised {
                profile: owner.clone(),
                score: 0.99,
            },
        )
        .await
        .unwrap();
        ready(&state, "owner-reply").await;
        let reply_owner = current_owner(&state).await.unwrap();
        assert_eq!(reply_owner.profile, owner);

        // A trusted member says the wake phrase over the owner's reply.
        let session = state.interrupt.trigger_for_test(reply_owner.clone());
        let token = "interrupt-member";
        assert_eq!(
            state.interrupt.take_trigger(&session, token),
            Some(reply_owner.clone())
        );
        let refused = crate::profile_access::bind_capture(
            state.clone(),
            token,
            16_000,
            &[],
            Some(lock(&state, token, &member)),
        )
        .await;
        assert!(refused.unwrap_err().contains("carry on"));
        assert_eq!(
            state.context().id,
            owner,
            "a refusal must not switch person"
        );
        assert_eq!(state.snapshot.lock().await.speech.turn, "owner-reply");

        // An unrecognised voice in Anyone mode is refused once voices exist.
        let session = state.interrupt.trigger_for_test(reply_owner.clone());
        let token = "interrupt-stranger";
        state.interrupt.take_trigger(&session, token).unwrap();
        let notdot_core::profiles::Admission::Admit(stranger) = state
            .speakers
            .roster()
            .unwrap()
            .admit(token, &SpeakerOutcome::Unknown)
        else {
            panic!()
        };
        assert!(stranger.open_fallback);
        assert!(
            crate::profile_access::bind_capture(state.clone(), token, 16_000, &[], Some(stranger))
                .await
                .is_err()
        );
        assert_eq!(state.context().id, owner);

        // A detection for an older reply cannot be used for a newer one.
        let session = state.interrupt.trigger_for_test(reply_owner.clone());
        let token = "interrupt-stale";
        state.interrupt.take_trigger(&session, token).unwrap();
        ready(&state, "newer-reply").await;
        assert!(
            crate::profile_access::bind_capture(
                state.clone(),
                token,
                16_000,
                &[],
                Some(lock(&state, token, &owner))
            )
            .await
            .is_err()
        );

        state.interrupt.end();
        let cancelled_token = "interrupt-cancelled";
        assert!(
            crate::profile_access::bind_capture(
                state.clone(),
                cancelled_token,
                16_000,
                &[],
                Some(lock(&state, cancelled_token, &member))
            )
            .await
            .is_err()
        );
        assert_eq!(
            state.context().id,
            owner,
            "cancelled audio cannot switch profile"
        );

        // The owner, for the same reply, is admitted. Detections are single use.
        let reply_owner = current_owner(&state).await.unwrap();
        let session = state.interrupt.trigger_for_test(reply_owner.clone());
        let token = "interrupt-owner";
        state.interrupt.take_trigger(&session, token).unwrap();
        assert_eq!(state.interrupt.take_trigger(&session, "again"), None);
        crate::profile_access::bind_capture(
            state.clone(),
            token,
            16_000,
            &[],
            Some(lock(&state, token, &owner)),
        )
        .await
        .unwrap();
        assert_eq!(state.interrupt.finish_capture(token), Some(reply_owner));
        assert_eq!(state.interrupt.finish_capture(token), None);
    }
    #[tokio::test]
    async fn listening_is_revoked_by_mute_settings_and_missing_echo_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::test_support::state(dir.path());
        ready(&state, "reply").await;
        let owner = current_owner(&state).await.unwrap();
        let session = state.interrupt.trigger_for_test(owner.clone());
        state.interrupt.end();
        assert_eq!(
            state.interrupt.take_trigger(&session, "t"),
            None,
            "end revokes a detection"
        );
        state.snapshot.lock().await.settings.microphone_muted = true;
        assert_eq!(refusal(&state).await, Some("The microphone is muted"));
        state.snapshot.lock().await.settings.microphone_muted = false;
        state.snapshot.lock().await.settings.interrupt_enabled = false;
        assert!(refusal(&state).await.is_some());
        state.snapshot.lock().await.settings.interrupt_enabled = true;
        state.snapshot.lock().await.updates.phase = "installing".into();
        assert_eq!(refusal(&state).await, Some("notdot is updating"));
        state.snapshot.lock().await.updates.phase = String::new();
        assert_eq!(refusal(&state).await, None);
        // Without a reported echo-cancelled track, nothing starts.
        let fresh = Interrupt::new(dir.path().join("models"));
        assert!(!fresh.supported());
    }
}
