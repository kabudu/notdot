//! One bounded streaming session for the current activated recording. Recoverable failures
//! preserve the local WAV for a retry only when the backend supports batch STT.
//! Cancellation, authentication, quota and permission failures never trigger a retry.
use crate::{AppState, recognition_backend, wake::CaptureEvent};
use notdot_voice::{VoiceError, VoiceErrorKind, realtime::StreamStats};
use serde::Serialize;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter};
use tokio::{
    sync::{Mutex, mpsc, oneshot},
    task::JoinHandle,
};
#[derive(Clone, Default, Serialize)]
pub struct Report {
    pub capture: Option<crate::wake::CaptureMetrics>,
    pub local_decode_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_verified: Option<bool>,
    /// Present for short-command checks. True only for a Miskal stop.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub miskal_stop: Option<bool>,
    pub mode: String,
    pub sample_rate: u32,
    pub stats_available: bool,
    pub uncertain: bool,
    pub audio_chunks: u64,
    pub partial_events: u64,
    pub committed_segments: u64,
    pub completed_ms: u64,
    pub first_audio_ms: u64,
    pub first_partial_ms: u64,
    pub capture_end_ms: u64,
    #[serde(skip)]
    capture_ended: Option<Instant>,
    /// Time waiting for the final transcript after capture, excluding speech.
    pub transcription_ms: Option<u64>,
    pub error_kind: Option<VoiceErrorKind>,
}
enum Input {
    Audio { sequence: u64, pcm: Vec<u8> },
    Finish { sequence: u64 },
}
#[derive(Debug)]
pub enum Transcript {
    Service(String),
    Uncertain(String),
    Codex(Result<String, VoiceError>),
    #[cfg(debug_assertions)]
    Local(Result<String, VoiceError>, bool),
}
#[derive(PartialEq)]
enum Route {
    Service,
    Codex,
    #[cfg(debug_assertions)]
    Local,
}
pub(crate) struct Completion {
    route: Route,
    pub(crate) result: Result<String, VoiceError>,
    pub(crate) stats: Option<StreamStats>,
}
impl Completion {
    #[cfg(debug_assertions)]
    pub(crate) fn is_local(&self) -> bool {
        self.route == Route::Local
    }

    fn failed(error: VoiceError) -> Self {
        Self {
            route: Route::Service,
            result: Err(error),
            stats: None,
        }
    }
}
struct Session {
    token: String,
    input: mpsc::Sender<Input>,
    result: Option<oneshot::Receiver<Completion>>,
    task: JoinHandle<()>,
    cancelled: Arc<AtomicBool>,
    started: Instant,
}
#[derive(Default)]
pub struct Streaming {
    inner: Mutex<Option<Session>>,
    report: Mutex<Report>,
    #[cfg(debug_assertions)]
    history: Mutex<std::collections::VecDeque<serde_json::Value>>,
    cancelled: Mutex<notdot_core::request_cancel::Requests>,
}
impl Streaming {
    #[cfg(debug_assertions)]
    pub async fn report(&self) -> serde_json::Value {
        let mut report = serde_json::json!(&*self.report.lock().await);
        report["history"] = serde_json::json!(&*self.history.lock().await);
        report
    }
    /// Recognition can outlive the wake lease after the WAV has been taken.
    pub async fn cancel_current(&self) {
        let token = self.inner.lock().await.as_ref().map(|s| s.token.clone());
        if let Some(token) = token {
            self.cancel(&token).await;
        }
    }
    pub async fn cancel(&self, token: &str) {
        let mut cancellations = self.cancelled.lock().await;
        let _ = cancellations.cancel(token);
        let mut slot = self.inner.lock().await;
        if slot.as_ref().is_some_and(|s| s.token == token) {
            let s = slot.take().expect("matched session");
            s.cancelled.store(true, Ordering::Relaxed);
            s.task.abort();
        }
    }
    pub async fn take(
        &self,
        token: &str,
        allow_batch_retry: bool,
    ) -> Result<Option<Transcript>, VoiceError> {
        // Match cancellation's lock order so a concurrent cancel cannot remove
        // a session between the tombstone check and taking its receiver.
        let mut cancellations = self.cancelled.lock().await;
        if cancellations.is_cancelled(token) {
            return Err(VoiceError::new(
                VoiceErrorKind::InvalidInput,
                "Voice capture cancelled",
            ));
        }
        let (result, cancelled, started) = {
            let mut slot = self.inner.lock().await;
            let Some(s) = slot.as_mut().filter(|s| s.token == token) else {
                return Ok(None);
            };
            let Some(result) = s.result.take() else {
                return Err(VoiceError::new(
                    VoiceErrorKind::InvalidInput,
                    "Transcription was already consumed",
                ));
            };
            (result, s.cancelled.clone(), s.started)
        };
        drop(cancellations);
        let result = tokio::time::timeout(Duration::from_secs(12), result).await;
        if cancelled.load(Ordering::Relaxed) {
            return Err(VoiceError::new(
                VoiceErrorKind::InvalidInput,
                "Voice capture cancelled",
            ));
        }
        let mut slot = self.inner.lock().await;
        if let Some(s) = slot.as_ref().filter(|s| s.token == token) {
            s.task.abort();
        }
        if slot.as_ref().is_some_and(|s| s.token == token) {
            slot.take();
        }
        drop(slot);
        let result = match result {
            Ok(Ok(result)) => result,
            _ => Completion::failed(VoiceError::new(
                // The provider may already have received the recording.
                // Without a completion we cannot safely infer a retry route.
                VoiceErrorKind::InvalidInput,
                "Speech recognition did not finish. Please try again.",
            )),
        };
        let mut report = self.report.lock().await;
        report.transcription_ms = report
            .capture_ended
            .map(|end| end.elapsed().as_millis() as u64);
        report.completed_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        #[cfg(debug_assertions)]
        if result.route == Route::Local {
            report.mode = if result.result.is_ok() {
                crate::local_voice::provider()
            } else {
                "local_failed"
            }
            .into();
            if let Some(stats) = result.stats {
                report.local_decode_ms = stats.local_decode_ms;
                report.local_verified = stats.local_verified;
                report.miskal_stop = stats.miskal_stop;
                report.first_audio_ms = stats.first_audio_ms;
                report.first_partial_ms = stats.first_partial_ms;
                report.partial_events = stats.partial_events;
                report.audio_chunks = stats.audio_chunks;
                report.committed_segments = stats.committed_segments;
            }
            report.stats_available = result.stats.is_some();
            report.uncertain = result.stats.is_some_and(|s| s.uncertain);
            report.error_kind = result.result.as_ref().err().map(|e| e.kind);
            crate::remember_timing(&mut *self.history.lock().await, serde_json::json!(&*report));
            return Ok(Some(Transcript::Local(result.result, report.uncertain)));
        }
        if result.route == Route::Codex {
            report.mode = if result.result.is_ok() {
                "codex_clip"
            } else {
                "codex_failed"
            }
            .into();
            report.error_kind = result.result.as_ref().err().map(|err| err.kind);
            #[cfg(debug_assertions)]
            crate::remember_timing(&mut *self.history.lock().await, serde_json::json!(&*report));
            return Ok(Some(Transcript::Codex(result.result)));
        }
        report.stats_available = result.stats.is_some();
        if let Some(stats) = result.stats {
            report.uncertain = stats.uncertain;
            report.audio_chunks = stats.audio_chunks;
            report.partial_events = stats.partial_events;
            report.committed_segments = stats.committed_segments;
            report.first_audio_ms = stats.first_audio_ms;
            report.first_partial_ms = stats.first_partial_ms;
        }
        let output = match result.result {
            Ok(text) => {
                report.mode = "streaming".into();
                report.error_kind = None;
                Ok(Some(if result.stats.is_some_and(|s| s.uncertain) {
                    Transcript::Uncertain(text)
                } else {
                    Transcript::Service(text)
                }))
            }
            Err(error) => {
                report.error_kind = Some(error.kind);
                let retry = allow_batch_retry
                    && !matches!(
                        error.kind,
                        VoiceErrorKind::NoSpeech
                            | VoiceErrorKind::Authentication
                            | VoiceErrorKind::Permission
                            | VoiceErrorKind::Refused
                            | VoiceErrorKind::Quota
                            | VoiceErrorKind::RateLimit
                            | VoiceErrorKind::InvalidInput
                    );
                report.mode = if retry { "batch_fallback" } else { "failed" }.into();
                if retry { Ok(None) } else { Err(error) }
            }
        };
        #[cfg(debug_assertions)]
        crate::remember_timing(&mut *self.history.lock().await, serde_json::json!(&*report));
        output
    }
}
const INTERRUPT_FRAME: usize = 16_000 * 80 / 1000;
const INTERRUPT_QUEUE: usize = 192_000_usize.div_ceil(INTERRUPT_FRAME) + 1;

/// Stream complete 80 ms chunks while the interruption is still being
/// captured. Only the final chunk may be shorter. The original samples stay
/// available for the speaker continuity check.
pub(crate) struct InterruptFeed {
    send: mpsc::Sender<Input>,
    sent: usize,
    sequence: u64,
}
impl InterruptFeed {
    pub fn push(&mut self, samples: &[f32], complete: bool) -> Result<(), String> {
        if samples.len() > 192_000 || samples.len() < self.sent {
            return Err("Interruption audio changed or was too long.".into());
        }
        for chunk in samples[self.sent..].chunks(INTERRUPT_FRAME) {
            if chunk.len() < INTERRUPT_FRAME && !complete {
                break;
            }
            if chunk.iter().any(|s| !s.is_finite()) {
                return Err("Invalid interruption audio".into());
            }
            let pcm = chunk
                .iter()
                .flat_map(|s| ((s.clamp(-1., 1.) * 32767.) as i16).to_le_bytes())
                .collect();
            self.send
                .try_send(Input::Audio {
                    sequence: self.sequence,
                    pcm,
                })
                .map_err(|_| "Interruption recognition stopped.")?;
            self.sequence += 1;
            self.sent += chunk.len();
        }
        if complete {
            self.send
                .try_send(Input::Finish {
                    sequence: self.sequence,
                })
                .map_err(|_| "Interruption recognition stopped.")?;
        }
        Ok(())
    }
}
pub(crate) fn interruption(
    state: Arc<AppState>,
    token: String,
) -> (InterruptFeed, impl Future<Output = Completion>) {
    let (send, input) = mpsc::channel(INTERRUPT_QUEUE);
    (
        InterruptFeed {
            send,
            sent: 0,
            sequence: 0,
        },
        run(state, token, 16_000, input),
    )
}

async fn ordinary_owner_request(
    state: &AppState,
    token: &str,
    identity: &notdot_core::profiles::TurnLock,
) -> bool {
    if token.starts_with("interrupt-") || state.interrupt.capture_owner(token).is_some() {
        return false;
    }
    owner_speech(state, token, identity).await
}

#[cfg(debug_assertions)]
async fn local_owner_request(
    state: &AppState,
    token: &str,
    identity: &notdot_core::profiles::TurnLock,
) -> bool {
    if token != identity.capture_token {
        return false;
    }
    // Only an admitted interruption for this exact reply can use the
    // local route. Codex dictation continues to exclude all interruptions.
    if let Some(owner) = state.interrupt.capture_owner(token) {
        if !token.starts_with("interrupt-")
            || owner.profile != identity.profile
            || owner.epoch != identity.epoch
            || crate::interrupt::current_owner(state).await.as_ref() != Ok(&owner)
        {
            return false;
        }
    } else if token.starts_with("interrupt-") {
        return false;
    }
    // A pending note or memory confirmation must stay on device, too.
    // Its authoritative command handler still checks consent and identity.
    if crate::local_mode() {
        return !token.starts_with("host-voice-")
            && !crate::profile_access::member(identity)
            && identity.profile == state.profiles.owner().id
            && !(identity.open_fallback && state.speakers.needs_identification());
    }
    owner_speech(state, token, identity).await
}

async fn owner_speech(
    state: &AppState,
    token: &str,
    identity: &notdot_core::profiles::TurnLock,
) -> bool {
    if token.starts_with("host-voice-")
        || crate::profile_access::member(identity)
        || (identity.open_fallback && state.speakers.needs_identification())
    {
        return false;
    }
    let owner = state.profiles.owner();
    if owner.id != identity.profile
        || owner
            .session_consent
            .lock()
            .expect("session consent")
            .waiting()
        || owner
            .settings_consent
            .lock()
            .expect("settings consent")
            .waiting()
        || owner.learning.confirmations.waiting(&owner.memory)
        || owner.notes.waiting().await
    {
        return false;
    }
    true
}

/// Start the isolated runtime while the user speaks. Drain the bounded
/// microphone channel so a slow start cannot truncate the first words.
/// On a setup failure all packets are still available to the backup.
async fn prepare_clip<T>(
    open: impl Future<Output = Result<T, String>>,
    input: &mut mpsc::Receiver<Input>,
    prelude: &mut std::collections::VecDeque<Input>,
) -> Result<Option<T>, VoiceError> {
    let opening = tokio::time::timeout(Duration::from_secs(3), open);
    tokio::pin!(opening);
    let mut ended = matches!(prelude.back(), Some(Input::Finish { .. }));
    loop {
        tokio::select! {
            ready=&mut opening=>return Ok(ready.ok().and_then(Result::ok)),
            next=input.recv(),if !ended=>{
                let packet=next.ok_or_else(|| VoiceError::new(VoiceErrorKind::InvalidInput,"The recording ended unexpectedly."))?;
                ended=matches!(packet,Input::Finish{..});
                prelude.push_back(packet);
                if prelude.len()>=512 {return Ok(None);}
            }
        }
    }
}
async fn run(
    state: Arc<AppState>,
    token: String,
    rate: u32,
    mut input: mpsc::Receiver<Input>,
) -> Completion {
    // Prepare routing locally while listening. Only the admitted profile can
    // consume this snapshot, and only for the final transcript of this capture.
    // The owner may be speaking after a member. Only bind this snapshot
    // after the speaker has been admitted and matched to the owner.
    let context = state.profiles.owner();
    // Never stall microphone capture behind a runtime still connecting.
    let runtime = context.session_runtime.lock().await.clone();
    let targets = if let Some(runtime) = runtime {
        runtime.steering_targets().await
    } else {
        Default::default()
    };
    let mut prelude = std::collections::VecDeque::new();
    let mut pcm = zeroize::Zeroizing::new(Vec::new());
    // Identification runs locally before opening the provider connection. Hold
    // only a bounded prefix; the rest remains in the bounded capture channel.
    let identified = if state.speakers.needs_identification() {
        if !notdot_speakers::audio::supported_rate(rate) {
            return Completion::failed(VoiceError::new(
                VoiceErrorKind::Refused,
                "The microphone format cannot be checked for trusted voices",
            ));
        }
        let mut target = rate as usize * 4; // first two seconds
        let max_bytes = rate as usize * 12; // six seconds, still on device
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut ended = false;
        loop {
            while !ended && pcm.len() < target {
                let packet = match tokio::time::timeout_at(deadline, input.recv()).await {
                    Ok(Some(packet)) => packet,
                    _ => {
                        return Completion::failed(VoiceError::new(
                            VoiceErrorKind::Refused,
                            "Voice identity could not be checked",
                        ));
                    }
                };
                ended = matches!(packet, Input::Finish { .. });
                if let Input::Audio { pcm: bytes, .. } = &packet {
                    if pcm.len() + bytes.len() > max_bytes {
                        return Completion::failed(VoiceError::new(
                            VoiceErrorKind::Refused,
                            "Voice identity buffer exceeded its limit",
                        ));
                    }
                    pcm.extend_from_slice(bytes);
                }
                prelude.push_back(packet);
            }
            match state.speakers.identify_detailed(&token, rate, &pcm).await {
                Ok(identity) => break Some(identity),
                Err(why)
                    if !ended
                        && target < max_bytes
                        && matches!(
                            why,
                            notdot_core::profiles::Refusal::UnclearAudio
                                | notdot_core::profiles::Refusal::UnrecognisedVoice
                                | notdot_core::profiles::Refusal::UncertainVoice
                        ) =>
                {
                    target = (target + rate as usize * 3).min(max_bytes);
                }
                Err(why) => {
                    return Completion::failed(VoiceError::new(
                        VoiceErrorKind::Refused,
                        why.spoken(),
                    ));
                }
            }
        }
    } else {
        None
    };
    let identity =
        match crate::profile_access::bind_capture(state.clone(), &token, rate, &pcm, identified)
            .await
        {
            Ok(identity) => identity,
            Err(error) => {
                return Completion::failed(VoiceError::new(VoiceErrorKind::Refused, error));
            }
        };

    if context.id == identity.profile && !crate::profile_access::member(&identity) {
        *context.voice_targets.lock().await = Some((token.clone(), targets));
    }
    let valid = || {
        state.speakers.validate(&identity).is_ok()
            && state.context().id == identity.profile
            && (!token.starts_with("interrupt-") || state.interrupt.capture_owner(&token).is_some())
    };
    let use_codex = {
        let snapshot = state.snapshot.lock().await;
        if snapshot.settings.microphone_muted {
            return Completion::failed(VoiceError::new(
                VoiceErrorKind::Refused,
                "The microphone is muted.",
            ));
        }
        snapshot.settings.codex_voice
    };
    // Debug QA opt-in for owner questions and verified interruptions only.
    #[cfg(debug_assertions)]
    if !use_codex
        && let Some(path) = crate::local_voice::model()
        && local_owner_request(&state, &token, &identity).await
    {
        let mut voice =
            crate::local_voice::LocalVoice::for_turn(path, rate, token.starts_with("interrupt-"));
        let mut result = process_stream(&mut voice, rate, input, prelude, &valid).await;
        let snapshot = state.snapshot.lock().await;
        if !valid() || snapshot.settings.codex_voice || snapshot.settings.microphone_muted {
            result = Err(VoiceError::new(
                VoiceErrorKind::Refused,
                "Voice access changed during transcription.",
            ));
        }
        return Completion {
            route: Route::Local,
            result,
            stats: Some(notdot_voice::realtime::StreamingTranscriber::stats(&voice)),
        };
    }
    if crate::connected_mode() {
        return Completion::failed(VoiceError::new(
            VoiceErrorKind::Refused,
            "Local recognition isn’t available for this request.",
        ));
    }
    if use_codex && ordinary_owner_request(&state, &token, &identity).await {
        match prepare_clip(
            crate::codex_voice::CodexVoice::open(rate),
            &mut input,
            &mut prelude,
        )
        .await
        {
            Ok(Some(mut voice)) => {
                let result = process_stream(&mut voice, rate, input, prelude, &valid).await;
                let mut snapshot = state.snapshot.lock().await;
                if !valid() || !snapshot.settings.codex_voice || snapshot.settings.microphone_muted
                {
                    return Completion::failed(VoiceError::new(
                        VoiceErrorKind::Refused,
                        "Voice access changed during transcription.",
                    ));
                }
                snapshot.codex_voice_status = Some(if result.is_ok() {
                    "Codex recognised your last recording."
                } else {
                    "Codex couldn’t transcribe your last recording."
                });
                return Completion {
                    route: Route::Codex,
                    result,
                    stats: None,
                };
            }
            Ok(None) => {
                // No audio sent to Codex. Replay buffered packets once.
                state.snapshot.lock().await.codex_voice_status =
                    Some("Codex couldn’t start for your last recording. Your backup was selected.");
            }
            Err(e) => return Completion::failed(e),
        }
    }
    if !valid() || state.snapshot.lock().await.settings.microphone_muted {
        return Completion::failed(VoiceError::new(
            VoiceErrorKind::Refused,
            "Voice access changed before transcription",
        ));
    }
    let backend = match recognition_backend(&state).await {
        Ok(backend) => backend,
        Err(_) => {
            return Completion::failed(VoiceError::new(
                VoiceErrorKind::Authentication,
                "Saved voice key is unavailable",
            ));
        }
    };
    if state.speakers.validate(&identity).is_err() {
        return Completion::failed(VoiceError::new(
            VoiceErrorKind::Refused,
            "Voice access changed before transcription",
        ));
    }
    let stream = match backend.start_transcription(rate).await {
        Ok(stream) => stream,
        Err(error) => return Completion::failed(error),
    };
    run_stream_with_prelude(stream, rate, input, prelude, &valid).await
}
#[cfg(test)]
async fn run_stream(
    stream: Box<dyn notdot_voice::realtime::StreamingTranscriber>,
    rate: u32,
    input: mpsc::Receiver<Input>,
) -> Completion {
    run_stream_with_prelude(
        stream,
        rate,
        input,
        std::collections::VecDeque::new(),
        &|| true,
    )
    .await
}
async fn run_stream_with_prelude(
    mut stream: Box<dyn notdot_voice::realtime::StreamingTranscriber>,
    rate: u32,
    input: mpsc::Receiver<Input>,
    prelude: std::collections::VecDeque<Input>,
    valid: &(dyn Fn() -> bool + Send + Sync),
) -> Completion {
    let result = process_stream(stream.as_mut(), rate, input, prelude, valid).await;
    // Counters contain no transcript or audio. Retain them even when finalisation
    // fails, so diagnostics can distinguish uploaded audio and observed updates.
    let stats = Some(stream.stats());
    stream.close().await;
    Completion {
        route: Route::Service,
        result,
        stats,
    }
}
async fn process_stream(
    stream: &mut dyn notdot_voice::realtime::StreamingTranscriber,
    rate: u32,
    mut input: mpsc::Receiver<Input>,
    mut prelude: std::collections::VecDeque<Input>,
    valid: &(dyn Fn() -> bool + Send + Sync),
) -> Result<String, VoiceError> {
    let mut expected = 0u64;
    let mut since_commit = 0usize;
    let mut text = String::new();
    loop {
        let next = if let Some(packet) = prelude.pop_front() {
            Ok(Some(packet))
        } else {
            tokio::time::timeout(Duration::from_secs(8), input.recv()).await
        }
        .map_err(|_| VoiceError::new(VoiceErrorKind::Network, "Live microphone audio timed out"))?
        .ok_or_else(|| {
            VoiceError::new(
                VoiceErrorKind::Network,
                "Live microphone audio was interrupted",
            )
        })?;
        if !valid() {
            return Err(VoiceError::new(
                VoiceErrorKind::Refused,
                "Voice access was revoked",
            ));
        }
        match next {
            Input::Audio { sequence, pcm } => {
                if sequence != expected {
                    return Err(VoiceError::new(
                        VoiceErrorKind::Network,
                        "Live microphone audio fell behind",
                    ));
                }
                expected = expected.wrapping_add(1);
                since_commit += pcm.len() / 2;
                stream.send(&pcm).await?;
                if !stream.continuous_turn() && since_commit >= rate as usize * 20 {
                    let segment = stream.commit().await?;
                    append(&mut text, &segment)?;
                    since_commit = 0;
                }
            }
            Input::Finish { sequence } => {
                if sequence != expected {
                    return Err(VoiceError::new(
                        VoiceErrorKind::Network,
                        "Live microphone audio was incomplete",
                    ));
                }
                if since_commit > 0 {
                    append(&mut text, &stream.commit().await?)?;
                }
                if text.trim().is_empty() {
                    return Err(VoiceError::new(
                        VoiceErrorKind::NoSpeech,
                        "No speech was transcribed. Please try again.",
                    ));
                }
                return Ok(text);
            }
        }
    }
}
/// Spoken letters and numbers can be homophones. Preserve the actual
/// transcript for consent, task routing, history and memory. Give the model
/// a second reading only for a complete, standalone arithmetic question.
pub(crate) fn arithmetic_hint(transcript: &str) -> Option<&'static str> {
    if transcript.len() > 100 {
        return None;
    }
    let lower = transcript
        .trim()
        .trim_end_matches(['?', '.', '!'])
        .to_ascii_lowercase();
    let question = lower
        .strip_prefix("actually, ")
        .or_else(|| lower.strip_prefix("actually "))
        .unwrap_or(&lower);
    let expression = [
        "what is ",
        "what's ",
        "what’s ",
        "calculate ",
        "how much is ",
    ]
    .iter()
    .find_map(|prefix| question.strip_prefix(prefix))
    .or_else(|| lower.strip_prefix("actually, with "))?;
    let (lhs, rhs) = [
        " plus ",
        " minus ",
        " times ",
        " divided by ",
        "+",
        "-",
        "*",
        "/",
    ]
    .iter()
    .find_map(|op| expression.split_once(op))?;
    let number = |s: &str| {
        (!s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit()))
            || matches!(
                s,
                "zero"
                    | "one"
                    | "two"
                    | "three"
                    | "four"
                    | "five"
                    | "six"
                    | "seven"
                    | "eight"
                    | "nine"
                    | "ten"
                    | "eleven"
                    | "twelve"
                    | "thirteen"
                    | "fourteen"
                    | "fifteen"
                    | "sixteen"
                    | "seventeen"
                    | "eighteen"
                    | "nineteen"
                    | "twenty"
            )
    };
    let (lhs, rhs) = (lhs.trim(), rhs.trim());
    ((lhs=="a" && number(rhs)) || (rhs=="a" && number(lhs))).then_some(
        "Speech ambiguity: A may sound like eight. For this simple calculation only, give the numeric answer conditionally ('If you meant eight, ...') and briefly explain what the letter would mean. Do not assume either reading or change any data."
    )
}

#[test]
fn spoken_arithmetic_keeps_both_readings_without_rewriting_actions() {
    for question in [
        "Actually, with a plus six.",
        "Actually, what's A plus six?",
        "What’s 9 minus a?",
        "Calculate A+3",
    ] {
        assert!(arithmetic_hint(question).is_some(), "{question}");
    }
    for question in [
        "What is the letter A plus six in algebra?",
        "What is A plus B?",
        "What is eight plus six?",
        "Remember a plus six",
        "Send A+6 to Jo",
        "What is A plus six and transfer it",
        "What is a plus?",
        "What is A plus 6.2?",
        "What is a plus sign?",
    ] {
        assert!(arithmetic_hint(question).is_none(), "{question}");
    }
}

fn append(text: &mut String, segment: &str) -> Result<(), VoiceError> {
    if segment.trim().is_empty() {
        return Ok(());
    }
    if text.len() + segment.len() + 1 > 65536 {
        return Err(VoiceError::new(
            VoiceErrorKind::InvalidInput,
            "Transcript exceeded its limit",
        ));
    }
    if !text.is_empty() {
        text.push(' ');
    }
    text.push_str(segment);
    Ok(())
}
fn enrol_progress_payload(
    token: &str,
    result: Result<notdot_speakers::enrol::Progress, String>,
) -> serde_json::Value {
    match result {
        Ok(progress) => serde_json::json!({"token":token,"progress":progress}),
        Err(error) => serde_json::json!({"token":token,"error":error}),
    }
}
pub fn spawn(app: AppHandle, state: Arc<AppState>, mut events: mpsc::Receiver<CaptureEvent>) {
    tauri::async_runtime::spawn(async move {
        loop {
            let event = tokio::select! {
                event = events.recv() => match event { Some(event) => event, None => break },
                _ = state.opening_ready.notified() => {
                    // No text on the event bus. Refresh through the normal
                    // owner, turn, permission and pending-confirmation checks.
                    let _ = app.emit_to("main", "reply-opening", ());
                    continue;
                }
            };
            match event {
                CaptureEvent::Start {
                    id,
                    token,
                    rate,
                    manual,
                } => {
                    if state.speakers.is_enrol_capture(&token) {
                        state.streaming.report.lock().await.sample_rate = rate;
                        state.speakers.enrol_audio(&token, rate, &[]);
                        continue;
                    }
                    let mut cancellations = state.streaming.cancelled.lock().await;
                    if cancellations.is_cancelled(&token) {
                        continue;
                    }
                    let _=app.emit("voice-capture",serde_json::json!({"phase":"capturing","id":id,"token":token,"manual":manual}));
                    let (sender, input) = mpsc::channel(64);
                    let (answer, result) = oneshot::channel();
                    let owner = state.clone();
                    let capture_token = token.clone();
                    let task = tokio::spawn(async move {
                        let _ = answer.send(run(owner, capture_token, rate, input).await);
                    });
                    let session = Session {
                        token,
                        input: sender,
                        result: Some(result),
                        task,
                        cancelled: Arc::new(AtomicBool::new(false)),
                        started: Instant::now(),
                    };
                    if let Some(old) = state.streaming.inner.lock().await.replace(session) {
                        old.cancelled.store(true, Ordering::Relaxed);
                        old.task.abort();
                    }
                    drop(cancellations);
                    *state.streaming.report.lock().await = Report {
                        mode: "streaming_pending".into(),
                        sample_rate: rate,
                        ..Default::default()
                    };
                }
                CaptureEvent::Audio {
                    token,
                    sequence,
                    pcm,
                } => {
                    if state.speakers.is_enrol_capture(&token) {
                        let rate = state.streaming.report.lock().await.sample_rate;
                        // Capture start sets this independently of a cloud session.
                        let rate = if rate == 0 { 16_000 } else { rate };
                        if !state.speakers.enrol_audio(&token, rate, &pcm) {
                            state.speakers.enrol_cancel();
                            let _ = state.wake.cancel_capture(&token);
                            let _=app.emit("speaker-enrol-progress",serde_json::json!({"token":token,"error":"The recording exceeded its limit. Please try again."}));
                        }
                        continue;
                    }
                    let slot = state.streaming.inner.lock().await;
                    if let Some(s) = slot.as_ref().filter(|s| s.token == token)
                        && s.input.try_send(Input::Audio { sequence, pcm }).is_err()
                    {
                        s.task.abort();
                    }
                }
                CaptureEvent::End {
                    metrics,
                    token,
                    valid,
                    sequence,
                } => {
                    if state.speakers.is_enrol_capture(&token) {
                        let result = state.speakers.enrol_capture_end(&token).await;
                        let payload = enrol_progress_payload(&token, result);
                        let _ = app.emit("speaker-enrol-progress", payload);
                        // Discard the separate bounded WAV held by wake as well.
                        if let Some(id) = state.wake.status().request_id {
                            let _ = state.wake.take(id);
                        }
                        continue;
                    }
                    let _ = app.emit(
                        "voice-capture",
                        serde_json::json!({"phase":if valid{"ready"}else{"empty"},"token":token}),
                    );
                    {
                        let mut report = state.streaming.report.lock().await;
                        report.capture = Some(metrics);
                        report.capture_ended = Some(Instant::now());
                        report.capture_end_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis()
                            .min(u128::from(u64::MAX))
                            as u64;
                        if !valid {
                            report.mode = if metrics.requested_finish {
                                "ended_without_request"
                            } else if metrics.voiced_ms == 0 {
                                "no_speech_detected"
                            } else {
                                "speech_too_short"
                            }
                            .into();
                            report.completed_ms = metrics.duration_ms;
                            report.audio_chunks = sequence;
                            #[cfg(debug_assertions)]
                            crate::remember_timing(
                                &mut *state.streaming.history.lock().await,
                                serde_json::json!(&*report),
                            );
                        }
                    }
                    if valid {
                        let slot = state.streaming.inner.lock().await;
                        if let Some(s) = slot.as_ref().filter(|s| s.token == token)
                            && s.input.try_send(Input::Finish { sequence }).is_err()
                        {
                            s.task.abort();
                        }
                    } else {
                        state.streaming.cancel(&token).await;
                    }
                }
                CaptureEvent::Cancel { token } => {
                    if state.speakers.is_enrol_capture(&token) {
                        state.speakers.enrol_cancel();
                        let _=app.emit("speaker-enrol-progress",serde_json::json!({"token":token,"error":"Voice setup cancelled. Nothing was saved."}));
                        continue;
                    }
                    let _ = app.emit(
                        "voice-capture",
                        serde_json::json!({"phase":"cancelled","token":token}),
                    );
                    state.streaming.cancel(&token).await;
                }
            }
        }
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(debug_assertions)]
    #[tokio::test]
    async fn local_interrupt_requires_current_owner_and_live_capture() {
        use notdot_core::{
            profiles::{Role, SpeakerOutcome},
            spoken_reply::SpokenReply,
        };
        let dir = tempfile::tempdir().unwrap();
        let state = crate::test_support::state(dir.path());
        let mut identity = crate::test_support::admit(&state, SpeakerOutcome::Disabled)
            .await
            .unwrap();
        assert!(local_owner_request(&state, &identity.capture_token, &identity).await);
        identity.capture_token = "host-voice-approval".into();
        assert!(!local_owner_request(&state, &identity.capture_token, &identity).await);
        let token = "interrupt-active";
        identity.capture_token = token.into();
        assert!(!local_owner_request(&state, token, &identity).await);
        state.snapshot.lock().await.speech =
            SpokenReply::immediate("current".into(), "Reply".into());
        let owner = crate::interrupt::current_owner(&state).await.unwrap();
        let session = state.interrupt.trigger_for_test(owner);
        state.interrupt.take_trigger(&session, token).unwrap();
        assert!(local_owner_request(&state, token, &identity).await);
        assert!(!ordinary_owner_request(&state, token, &identity).await);
        identity.role = Role::Member;
        assert!(!local_owner_request(&state, token, &identity).await);
        identity.role = Role::Owner;
        state.snapshot.lock().await.speech = SpokenReply::immediate("next".into(), "Reply".into());
        assert!(!local_owner_request(&state, token, &identity).await);
        state.interrupt.end();
        assert!(!local_owner_request(&state, token, &identity).await);
    }

    #[tokio::test]
    async fn codex_never_transcribes_approvals_interruptions_or_members() {
        use notdot_core::{
            profiles::{Role, SpeakerOutcome},
            session_control::{Action, Mode, Plan},
        };
        let dir = tempfile::tempdir().unwrap();
        let state = crate::test_support::state(dir.path());
        let mut identity = crate::test_support::admit(&state, SpeakerOutcome::Disabled)
            .await
            .unwrap();
        let token = identity.capture_token.clone();
        assert!(ordinary_owner_request(&state, &token, &identity).await);
        for special in ["interrupt-1", "host-voice-1"] {
            assert!(!ordinary_owner_request(&state, special, &identity).await);
        }
        identity.role = Role::Member;
        assert!(!ordinary_owner_request(&state, &token, &identity).await);
        identity.role = Role::Owner;
        {
            let owner = state.profiles.owner();
            let mut consent = owner.session_consent.lock().unwrap();
            consent.begin(Mode::Confirm, "Tell Website to make the button clearer.");
            consent.bind("turn");
            consent
                .stage(
                    "turn",
                    Plan {
                        action: Action::Send,
                        thread_id: "other".into(),
                        title: "Website".into(),
                        message: "make the button clearer.".into(),
                        unambiguous: true,
                    },
                )
                .unwrap();
        }
        assert!(!ordinary_owner_request(&state, &token, &identity).await);
        #[cfg(debug_assertions)]
        assert!(!local_owner_request(&state, &token, &identity).await);
    }

    #[tokio::test]
    async fn codex_unavailable_replays_exactly_one_prefix_to_backup() {
        let (tx, mut rx) = mpsc::channel(4);
        tx.send(Input::Audio {
            sequence: 0,
            pcm: vec![1, 2, 3, 4],
        })
        .await
        .unwrap();
        tx.send(Input::Finish { sequence: 1 }).await.unwrap();
        drop(tx);
        let mut prelude = Default::default();
        let unavailable = async {
            tokio::time::sleep(Duration::from_millis(15)).await;
            Err::<(), String>("no audio model".into())
        };
        assert!(
            prepare_clip(unavailable, &mut rx, &mut prelude)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(prelude.len(), 2);
        let mut stream = MockStream {
            continuous: true,
            commits: 0,
            bytes: 0,
        };
        assert_eq!(
            process_stream(&mut stream, 16000, rx, prelude, &|| true)
                .await
                .unwrap(),
            "segment1"
        );
        assert_eq!((stream.commits, stream.bytes), (1, 4));
    }

    #[tokio::test]
    async fn uncertain_final_is_neither_actionable_nor_retried() {
        let manager = Streaming::default();
        let (answer, result) = oneshot::channel();
        let (input, _) = mpsc::channel(1);
        *manager.inner.lock().await = Some(Session {
            input,
            token: "clip".into(),
            started: Instant::now(),
            cancelled: Arc::new(AtomicBool::new(false)),
            result: Some(result),
            task: tokio::spawn(async {}),
        });
        assert!(
            answer
                .send(Completion {
                    route: Route::Service,
                    result: Ok("Allow this action".to_owned()),
                    stats: Some(StreamStats {
                        uncertain: true,
                        ..Default::default()
                    }),
                })
                .is_ok()
        );
        assert!(matches!(
            manager.take("clip", true).await.unwrap(),
            Some(Transcript::Uncertain(_))
        ));
        let report = serde_json::json!(&*manager.report.lock().await);
        assert_eq!(report["uncertain"], true);
        assert!(!report.to_string().contains("Allow this action"));
    }

    #[cfg(debug_assertions)]
    #[tokio::test]
    async fn local_errors_never_retry_and_uncertain_text_stays_private() {
        for failed in [true, false] {
            let manager = Streaming::default();
            let (answer, result) = oneshot::channel();
            let (input, _) = mpsc::channel(1);
            *manager.inner.lock().await = Some(Session {
                input,
                token: "local".into(),
                started: Instant::now(),
                cancelled: Arc::new(AtomicBool::new(false)),
                result: Some(result),
                task: tokio::spawn(async {}),
            });
            let result = if failed {
                Err(VoiceError::new(VoiceErrorKind::Network, "private detail"))
            } else {
                Ok("private transcript".into())
            };
            assert!(
                answer
                    .send(Completion {
                        route: Route::Local,
                        result,
                        stats: Some(StreamStats {
                            uncertain: true,
                            ..Default::default()
                        })
                    })
                    .is_ok()
            );
            let Some(Transcript::Local(text, true)) = manager.take("local", true).await.unwrap()
            else {
                panic!("unexpected fallback")
            };
            assert_eq!(text.is_err(), failed);
            let report = manager.report().await;
            assert_eq!(
                report["mode"],
                if failed {
                    "local_failed"
                } else {
                    crate::local_voice::provider()
                }
            );
            assert!(!report.to_string().contains("private"));
        }
    }

    #[tokio::test]
    async fn codex_errors_and_late_results_never_retry_a_recording() {
        for cancelled in [false, true] {
            let manager = Streaming::default();
            let (answer, result) = oneshot::channel();
            let (input, _) = mpsc::channel(1);
            *manager.inner.lock().await = Some(Session {
                input,
                token: "clip".into(),
                started: Instant::now(),
                cancelled: Arc::new(AtomicBool::new(false)),
                result: Some(result),
                task: tokio::spawn(async {}),
            });
            assert!(
                answer
                    .send(Completion {
                        route: Route::Codex,
                        result: Err(VoiceError::new(
                            VoiceErrorKind::Network,
                            "failed after submission"
                        )),
                        stats: None
                    })
                    .is_ok()
            );
            manager.report.lock().await.capture_ended =
                Some(Instant::now() - Duration::from_millis(250));
            if cancelled {
                manager.cancel_current().await;
                assert!(manager.take("clip", true).await.is_err());
            } else {
                assert!(matches!(
                    manager.take("clip", true).await,
                    Ok(Some(Transcript::Codex(Err(_))))
                ));
                let report = manager.report.lock().await;
                assert_eq!(report.mode, "codex_failed");
                assert!(report.transcription_ms.is_some_and(|ms| ms >= 250));
                assert!(
                    serde_json::to_value(&*report)
                        .unwrap()
                        .get("capture_ended")
                        .is_none()
                );
            }
        }
    }

    #[tokio::test]
    async fn codex_cancelled_during_start_does_not_fall_back() {
        let (tx, mut rx) = mpsc::channel(1);
        drop(tx);
        let err = prepare_clip::<()>(std::future::pending(), &mut rx, &mut Default::default())
            .await
            .unwrap_err();
        assert_eq!(err.kind, VoiceErrorKind::InvalidInput);
    }

    #[tokio::test]
    #[ignore = "requires ChatGPT sign-in, an audio model and a synthetic WAV"]
    async fn codex_voice_capture_live() {
        let temp = tempfile::tempdir().unwrap();
        let state = crate::test_support::state(temp.path());
        state.snapshot.lock().await.settings.codex_voice = true;
        let wav = std::fs::read(std::env::var("NOTDOT_SYNTHETIC_WAV").unwrap()).unwrap();
        let (rate, pcm) = crate::wav_pcm(&wav).unwrap();
        let (tx, rx) = mpsc::channel(16);
        let worker = tokio::spawn(run(state.clone(), "test-owner".into(), rate, rx));
        for (index, chunk) in pcm.chunks(4096).enumerate() {
            tx.send(Input::Audio {
                sequence: index as u64,
                pcm: chunk.to_vec(),
            })
            .await
            .unwrap();
        }
        tx.send(Input::Finish {
            sequence: pcm.len().div_ceil(4096) as u64,
        })
        .await
        .unwrap();
        let complete = worker.await.unwrap();
        assert!(
            complete.route == Route::Codex,
            "unexpected fallback: {:?}",
            complete.result
        );
        assert!(state.snapshot.lock().await.codex_voice_status.is_some());
        let result = complete.result.unwrap();
        let normal = |s: &str| {
            s.to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
        };
        assert_eq!(
            normal(&result),
            normal(&std::env::var("NOTDOT_EXPECTED").unwrap())
        );
        assert_eq!(
            state.snapshot.lock().await.settings.selection(),
            notdot_core::models::Selection::default()
        );
    }

    #[test]
    fn interruptions_stream_before_silence_without_replaying_the_prefix() {
        let (send, mut rx) = mpsc::channel(64);
        let mut feed = InterruptFeed {
            send,
            sent: 0,
            sequence: 0,
        };
        let mut audio = vec![0.5; INTERRUPT_FRAME];
        feed.push(&audio[..INTERRUPT_FRAME - 1], false).unwrap();
        assert!(rx.try_recv().is_err());
        feed.push(&audio, false).unwrap();
        assert!(
            matches!(rx.try_recv(),Ok(Input::Audio{sequence:0,pcm}) if pcm.len()==2 * INTERRUPT_FRAME)
        );
        feed.push(&audio, false).unwrap();
        assert!(rx.try_recv().is_err());
        audio.extend([-1., 1.]);
        feed.push(&audio, true).unwrap();
        assert!(matches!(rx.try_recv(),Ok(Input::Audio{sequence:1,pcm}) if pcm.len()==4));
        assert!(matches!(rx.try_recv(), Ok(Input::Finish { sequence: 2 })));
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn interruption_feed_rejects_truncation_bad_audio_and_lost_receiver() {
        let (send, rx) = mpsc::channel(64);
        let mut feed = InterruptFeed {
            send,
            sent: 0,
            sequence: 0,
        };
        assert!(feed.push(&[f32::NAN], true).is_err());
        assert!(feed.push(&vec![0.; 192001], true).is_err());
        feed.push(&[0.; INTERRUPT_FRAME], false).unwrap();
        assert!(feed.push(&[], false).is_err());
        drop(rx);
        assert!(feed.push(&[0.; 2 * INTERRUPT_FRAME], true).is_err());
    }
    #[test]
    fn longest_interruption_fits_even_if_connection_is_still_starting() {
        let (send, mut rx) = mpsc::channel(INTERRUPT_QUEUE);
        let mut feed = InterruptFeed {
            send,
            sent: 0,
            sequence: 0,
        };
        feed.push(&vec![0.; 192000], true).unwrap();
        for n in 0..150 {
            assert!(matches!(rx.try_recv(),Ok(Input::Audio{sequence,..}) if sequence==n));
        }
        assert!(matches!(rx.try_recv(), Ok(Input::Finish { sequence: 150 })));
    }
    #[test]
    fn segments_are_bounded_and_do_not_replace_stable_text() {
        let mut t = "first".to_string();
        append(&mut t, "second").unwrap();
        assert_eq!(t, "first second");
        assert!(append(&mut t, &"x".repeat(65536)).is_err());
    }
    #[test]
    fn enrol_progress_always_identifies_the_recording_for_stale_event_rejection() {
        let ready = enrol_progress_payload(
            "new-capture",
            Ok(notdot_speakers::enrol::Progress::Ready { of: 4 }),
        );
        assert_eq!(ready["token"], "new-capture");
        assert_eq!(ready["progress"]["step"], "ready");
        let failed = enrol_progress_payload("old-capture", Err("Cancelled".into()));
        assert_eq!(failed["token"], "old-capture");
        assert_eq!(failed["error"], "Cancelled");
    }
    #[tokio::test]
    async fn held_audio_keeps_order_and_revocation_stops_the_next_upload() {
        use std::collections::VecDeque;
        for allowed in [0, 1, 3] {
            let (tx, rx) = mpsc::channel(4);
            tx.send(Input::Audio {
                sequence: 1,
                pcm: vec![0; 32000],
            })
            .await
            .unwrap();
            tx.send(Input::Finish { sequence: 2 }).await.unwrap();
            let prefix = VecDeque::from([Input::Audio {
                sequence: 0,
                pcm: vec![0; 32000],
            }]);
            let checks = std::sync::atomic::AtomicUsize::new(0);
            let valid = || checks.fetch_add(1, Ordering::SeqCst) < allowed;
            let result = run_stream_with_prelude(
                Box::new(MockStream {
                    continuous: false,
                    commits: 0,
                    bytes: 0,
                }),
                16000,
                rx,
                prefix,
                &valid,
            )
            .await;
            if allowed < 3 {
                assert_eq!(result.result.unwrap_err().kind, VoiceErrorKind::Refused);
                assert_eq!(result.stats.unwrap().audio_chunks, allowed as u64 * 32000);
            } else {
                assert_eq!(result.result.unwrap(), "segment1");
                assert_eq!(result.stats.unwrap().audio_chunks, 64000);
            }
        }
    }
    struct MockStream {
        continuous: bool,
        commits: u64,
        bytes: usize,
    }
    #[async_trait::async_trait]
    impl notdot_voice::realtime::StreamingTranscriber for MockStream {
        fn continuous_turn(&self) -> bool {
            self.continuous
        }
        async fn send(&mut self, bytes: &[u8]) -> Result<(), VoiceError> {
            self.bytes += bytes.len();
            Ok(())
        }
        async fn commit(&mut self) -> Result<String, VoiceError> {
            self.commits += 1;
            Ok(format!("segment{}", self.commits))
        }
        async fn close(&mut self) {}
        fn stats(&self) -> StreamStats {
            StreamStats {
                audio_chunks: self.bytes as u64,
                committed_segments: self.commits,
                ..Default::default()
            }
        }
    }
    #[tokio::test]
    async fn missing_middle_or_final_audio_is_rejected_instead_of_submitted() {
        for (sent, end) in [(vec![0, 2], 3), (vec![0, 1], 3)] {
            let (tx, rx) = mpsc::channel(8);
            for sequence in sent {
                tx.send(Input::Audio {
                    sequence,
                    pcm: vec![0; 32],
                })
                .await
                .unwrap();
            }
            tx.send(Input::Finish { sequence: end }).await.unwrap();
            let err = run_stream(
                Box::new(MockStream {
                    continuous: false,
                    commits: 0,
                    bytes: 0,
                }),
                16000,
                rx,
            )
            .await
            .result
            .err()
            .unwrap();
            assert_eq!(err.kind, VoiceErrorKind::Network);
        }
    }
    #[tokio::test]
    async fn long_turn_preserves_committed_segment_order_without_forcing_continuous_recognizers() {
        for continuous in [false, true] {
            let (tx, rx) = mpsc::channel(32);
            for sequence in 0..21 {
                tx.send(Input::Audio {
                    sequence,
                    pcm: vec![0; 32000],
                })
                .await
                .unwrap();
            }
            tx.send(Input::Finish { sequence: 21 }).await.unwrap();
            let completion = run_stream(
                Box::new(MockStream {
                    continuous,
                    commits: 0,
                    bytes: 0,
                }),
                16000,
                rx,
            )
            .await;
            let text = completion.result.unwrap();
            let stats = completion.stats.unwrap();
            assert_eq!(
                text,
                if continuous {
                    "segment1"
                } else {
                    "segment1 segment2"
                }
            );
            assert_eq!(stats.committed_segments, if continuous { 1 } else { 2 });
        }
    }
    struct TextStream(std::collections::VecDeque<String>);
    #[async_trait::async_trait]
    impl notdot_voice::realtime::StreamingTranscriber for TextStream {
        async fn send(&mut self, _: &[u8]) -> Result<(), VoiceError> {
            Ok(())
        }
        async fn commit(&mut self) -> Result<String, VoiceError> {
            Ok(self.0.pop_front().expect("expected commit"))
        }
        async fn close(&mut self) {}
        fn stats(&self) -> StreamStats {
            StreamStats::default()
        }
    }
    #[tokio::test]
    async fn empty_final_segment_keeps_earlier_speech_but_empty_utterance_is_no_speech() {
        for first in ["five plus seven", ""] {
            let (tx, rx) = mpsc::channel(32);
            for sequence in 0..21 {
                tx.send(Input::Audio {
                    sequence,
                    pcm: vec![0; 32000],
                })
                .await
                .unwrap();
            }
            tx.send(Input::Finish { sequence: 21 }).await.unwrap();
            let result = run_stream(
                Box::new(TextStream([first.into(), "".into()].into())),
                16000,
                rx,
            )
            .await
            .result;
            if first.is_empty() {
                assert_eq!(result.unwrap_err().kind, VoiceErrorKind::NoSpeech);
            } else {
                assert_eq!(result.unwrap(), first);
            }
        }
    }
    #[tokio::test]
    async fn streaming_only_errors_survive_and_retry_never_bypasses_restrictions() {
        for allow_retry in [false, true] {
            for kind in [
                VoiceErrorKind::Network,
                VoiceErrorKind::Provider,
                VoiceErrorKind::Authentication,
                VoiceErrorKind::Permission,
                VoiceErrorKind::Refused,
                VoiceErrorKind::Quota,
                VoiceErrorKind::RateLimit,
                VoiceErrorKind::InvalidInput,
            ] {
                let manager = Streaming::default();
                let (input, _receiver) = mpsc::channel(8);
                let (answer, result) = oneshot::channel();
                assert!(
                    answer
                        .send(Completion::failed(VoiceError::new(
                            kind,
                            "Original recognition failure"
                        )))
                        .is_ok()
                );
                *manager.inner.lock().await = Some(Session {
                    token: "failure".into(),
                    input,
                    result: Some(result),
                    task: tokio::spawn(async {}),
                    cancelled: Arc::new(AtomicBool::new(false)),
                    started: Instant::now(),
                });
                let result = manager.take("failure", allow_retry).await;
                let retry = allow_retry
                    && matches!(kind, VoiceErrorKind::Network | VoiceErrorKind::Provider);
                if retry {
                    assert!(result.unwrap().is_none());
                    assert_eq!(manager.report.lock().await.mode, "batch_fallback");
                } else {
                    let error = result.unwrap_err();
                    assert_eq!(error.kind, kind);
                    assert_eq!(error.to_string(), "Original recognition failure");
                    assert_eq!(manager.report.lock().await.mode, "failed");
                }
                assert!(
                    !manager.report.lock().await.stats_available,
                    "setup failure has no decoder counters"
                );
                assert!(manager.inner.lock().await.is_none());
            }
        }
    }
    struct FinalFailure {
        chunks: u64,
        closed: Arc<AtomicBool>,
    }
    #[async_trait::async_trait]
    impl notdot_voice::realtime::StreamingTranscriber for FinalFailure {
        async fn send(&mut self, _: &[u8]) -> Result<(), VoiceError> {
            self.chunks += 1;
            Ok(())
        }
        async fn commit(&mut self) -> Result<String, VoiceError> {
            Err(VoiceError::new(
                VoiceErrorKind::Network,
                "Final transcript timed out",
            ))
        }
        async fn close(&mut self) {
            self.closed.store(true, Ordering::Relaxed);
        }
        fn stats(&self) -> StreamStats {
            StreamStats {
                audio_chunks: self.chunks,
                partial_events: 3,
                first_audio_ms: 1000,
                first_partial_ms: 1010,
                ..Default::default()
            }
        }
    }
    #[tokio::test]
    async fn finalisation_failure_preserves_observed_counters_and_closes_stream() {
        for rate in [16000, 44100, 48000] {
            let manager = Streaming::default();
            let closed = Arc::new(AtomicBool::new(false));
            let (tx, input) = mpsc::channel(8);
            tx.send(Input::Audio {
                sequence: 0,
                pcm: vec![0; 32],
            })
            .await
            .unwrap();
            tx.send(Input::Finish { sequence: 1 }).await.unwrap();
            let (answer, result) = oneshot::channel();
            let stream = FinalFailure {
                chunks: 0,
                closed: closed.clone(),
            };
            let task = tokio::spawn(async move {
                let _ = answer.send(run_stream(Box::new(stream), rate, input).await);
            });
            *manager.inner.lock().await = Some(Session {
                token: "failure".into(),
                input: tx,
                result: Some(result),
                task,
                cancelled: Arc::new(AtomicBool::new(false)),
                started: Instant::now(),
            });
            *manager.report.lock().await = Report {
                sample_rate: rate,
                ..Default::default()
            };
            let error = manager.take("failure", false).await.unwrap_err();
            assert_eq!(error.to_string(), "Final transcript timed out");
            let report = manager.report.lock().await;
            assert!(report.stats_available);
            assert_eq!(report.sample_rate, rate);
            assert_eq!(report.mode, "failed");
            assert_eq!(report.audio_chunks, 1);
            assert_eq!(report.partial_events, 3);
            assert_eq!(report.committed_segments, 0);
            assert_eq!(report.first_audio_ms, 1000);
            assert_eq!(report.first_partial_ms, 1010);
            assert!(closed.load(Ordering::Relaxed));
            assert!(manager.inner.lock().await.is_none());
        }
    }
    #[tokio::test]
    async fn explicit_no_speech_never_falls_back_to_a_billable_batch_request() {
        let manager = Streaming::default();
        let (input, _) = mpsc::channel(1);
        let (answer, result) = oneshot::channel();
        answer
            .send(Completion::failed(VoiceError::new(
                VoiceErrorKind::NoSpeech,
                "No speech heard",
            )))
            .ok()
            .unwrap();
        *manager.inner.lock().await = Some(Session {
            token: "empty-followup".into(),
            input,
            result: Some(result),
            task: tokio::spawn(async {}),
            cancelled: Arc::new(AtomicBool::new(false)),
            started: Instant::now(),
        });
        assert_eq!(
            manager.take("empty-followup", true).await.unwrap_err().kind,
            VoiceErrorKind::NoSpeech
        );
        assert!(manager.inner.lock().await.is_none());
        assert_eq!(manager.report.lock().await.mode, "failed");
    }
    #[tokio::test]
    async fn cancelled_session_never_requests_batch_fallback() {
        let manager = Streaming::default();
        manager.cancel("capture-1").await;
        assert!(manager.take("capture-1", true).await.is_err());
        // A cancellation for another turn cannot block this one.
        assert!(manager.take("capture-2", true).await.unwrap().is_none());
        let (tx, input) = mpsc::channel(8);
        let (answer, result) = oneshot::channel();
        let task = tokio::spawn(async move {
            let value = run_stream(
                Box::new(MockStream {
                    continuous: false,
                    commits: 0,
                    bytes: 0,
                }),
                16000,
                input,
            )
            .await;
            let _ = answer.send(value);
        });
        *manager.inner.lock().await = Some(Session {
            token: "capture-3".into(),
            input: tx,
            result: Some(result),
            task,
            cancelled: Arc::new(AtomicBool::new(false)),
            started: Instant::now(),
        });
        manager.cancel("capture-3").await;
        assert!(manager.take("capture-3", true).await.is_err());
        assert!(manager.inner.lock().await.is_none());
    }
}
