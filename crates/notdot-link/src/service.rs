//! Desktop-side execution of `link/1` calls, independent of the transport.
//!
//! - Idempotency: a call is identified by (device, [`RequestId`]) and bound
//!   to its operation's digest. A retry after a reconnect returns the
//!   recorded outcome of a committed (or cancelled) side effect, or joins
//!   the call still running; the side effect happens at most once. Refusals
//!   and read-only results are not recorded: they change nothing, so a retry
//!   simply runs again (e.g. after fetching a step-up challenge).
//! - Across restarts: with a [`ServiceStore`], a side-effecting call is
//!   written down before it runs and its outcome after. A call that was
//!   running when the desktop stopped comes back as
//!   [`OpError::Interrupted`] for that id: it may or may not have happened,
//!   so it is never run again under the same id.
//! - Independence from the connection: calls run in their own task, so a
//!   dropped connection never abandons or cancels a half-done call.
//! - Cancellation: only an explicit cancel stops a call, and only before it
//!   commits.
//! - Backpressure: at most [`MAX_IN_FLIGHT`] calls per device; more get
//!   `Busy` (not recorded, so the same id can be retried).
//! - Isolation: every call acts on the device's own profile, chosen at
//!   pairing; scopes are checked on every call, and the [`Backend`] checks
//!   again against the desktop's own people and permissions.
use crate::{
    DeviceId, LinkError,
    attest::AttestationPolicy,
    pairing::{DeviceRecord, Scope},
    protocol::{MAX_NOTE_BYTES, Op, OpError, RequestId, ServerFrame, StepUpProof},
    stepup::{Registration, StepUpDesk, StepUpState, op_digest},
    voice::{self, SyntheticVoice, VoiceAudio, VoiceSink, VoiceStream},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::watch;

/// Calls in flight per device.
pub const MAX_IN_FLIGHT: usize = 8;
/// Recorded outcomes per device, oldest evicted first.
pub const MAX_RECORDED: usize = 256;
/// Longest synthetic task, in steps of [`TASK_STEP`].
pub const MAX_TASK_STEPS: u32 = 2_000;
pub const TASK_STEP: Duration = Duration::from_millis(5);
/// Notes kept per profile in the synthetic store.
pub const MAX_NOTES_PER_PROFILE: usize = 500;
/// ListNotes returns the newest notes that fit in this many bytes of text,
/// so the reply always fits one frame.
pub const MAX_LIST_BYTES: usize = 48 * 1024;

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
/// A settings revision and its values.
pub type Settings = (u64, BTreeMap<String, String>);

/// Where calls take effect. The desktop implements this over its own notes,
/// settings and memory, re-checking each profile's permissions; tests and
/// the desktop simulator use [`SyntheticBackend`]. `profile` is always the
/// calling phone's own profile.
pub trait Backend: Send + Sync + 'static {
    fn add_note(&self, profile: String, text: String) -> BoxFuture<Result<u64, OpError>>;
    /// All notes, oldest first.
    fn list_notes(&self, profile: String) -> BoxFuture<Result<Vec<(u64, String)>, OpError>>;
    fn read_settings(&self, profile: String) -> BoxFuture<Result<Settings, OpError>>;
    /// A read-only summary for the profile bound to the requesting phone.
    fn read_task_status(&self, _profile: String) -> BoxFuture<Result<serde_json::Value, OpError>> {
        Box::pin(std::future::ready(Ok(
            serde_json::json!({"cue":"none","detail":""}),
        )))
    }
    fn open_task_chat(&self, _profile: String, _key: String) -> BoxFuture<Result<(), OpError>> {
        ready(Err(OpError::NotAvailable {
            reason: "Open the chat in Codex on your computer.".into(),
        }))
    }
    fn stage_setting(
        &self,
        profile: String,
        key: String,
        value: String,
        base_revision: u64,
    ) -> BoxFuture<Result<u64, OpError>>;
    /// Run a task; `Ok(None)` if `cancelled` was set before it committed.
    fn run_task(
        &self,
        profile: String,
        label: String,
        steps: u32,
        cancelled: watch::Receiver<bool>,
    ) -> BoxFuture<Result<Option<serde_json::Value>, OpError>>;
    /// Erase the profile's memories; returns how many were removed.
    fn reset_memory(&self, profile: String) -> BoxFuture<Result<u64, OpError>>;
    /// Optionally recognise audio before it is sealed. EOF means the validated
    /// upload is complete. Dropping the future discards an incomplete upload.
    fn prepare_voice(
        &self,
        _profile: String,
        _audio: tokio::sync::mpsc::Receiver<Vec<u8>>,
    ) -> BoxFuture<Option<Result<String, OpError>>> {
        Box::pin(std::future::ready(None))
    }

    fn prepare_interruption(
        &self,
        profile: String,
        audio: tokio::sync::mpsc::Receiver<Vec<u8>>,
    ) -> BoxFuture<Option<Result<String, OpError>>> {
        self.prepare_voice(profile, audio)
    }

    /// Recognise a bounded candidate without submitting it as a request.
    fn recognise_interruption(
        &self,
        _profile: String,
        _audio: VoiceAudio,
    ) -> BoxFuture<Result<String, OpError>> {
        Box::pin(std::future::ready(Ok(String::new())))
    }

    /// One voice turn: transcribe `audio`, answer it for `profile` and
    /// write the reply to `reply` as it is produced. `Ok(None)` if
    /// `cancelled` was set before it finished. The default refuses.
    fn voice_turn(
        &self,
        _device: DeviceId,
        _profile: String,
        _audio: VoiceAudio,
        _transcript: Option<Result<String, OpError>>,
        _reply: VoiceSink,
        _cancelled: watch::Receiver<bool>,
    ) -> BoxFuture<Result<Option<serde_json::Value>, OpError>> {
        Box::pin(std::future::ready(Err(OpError::NotAvailable {
            reason: "voice turns aren't available on this computer".into(),
        })))
    }
}

#[derive(Debug, Default, Clone)]
pub struct ProfileData {
    pub notes: Vec<(u64, String)>,
    next_note: u64,
    pub settings: BTreeMap<String, String>,
    pub revision: u64,
    pub memories: Vec<String>,
    pub tasks_completed: u64,
    task_status: Option<(&'static str, &'static str)>,
}

/// An in-memory store for tests and the desktop simulator.
#[derive(Default)]
pub struct SyntheticBackend {
    profiles: Mutex<HashMap<String, ProfileData>>,
    voice: Mutex<SyntheticVoice>,
    voice_turns: std::sync::atomic::AtomicU64,
    interruption: Mutex<String>,
    interruption_bytes: std::sync::atomic::AtomicU64,
}
impl SyntheticBackend {
    fn with<T>(&self, profile: &str, f: impl FnOnce(&mut ProfileData) -> T) -> T {
        let mut profiles = self.profiles.lock().unwrap_or_else(|e| e.into_inner());
        f(profiles.entry(profile.to_owned()).or_default())
    }
    pub fn profile(&self, id: &str) -> ProfileData {
        self.with(id, |d| d.clone())
    }
    pub fn remember(&self, profile: &str, memory: &str) {
        self.with(profile, |d| d.memories.push(memory.to_owned()));
    }
    pub fn set_task_status(&self, profile: &str, cue: &'static str, detail: &'static str) {
        self.with(profile, |data| data.task_status = Some((cue, detail)));
    }
    /// Configure the fake voice pipeline (tests and the simulator).
    pub fn set_voice(&self, voice: SyntheticVoice) {
        *self.voice.lock().unwrap_or_else(|e| e.into_inner()) = voice;
    }
    /// Configure the buffered recognition result for a simulated interruption.
    pub fn set_interruption(&self, text: &str) {
        *self.interruption.lock().unwrap_or_else(|e| e.into_inner()) = text.to_owned();
    }
    pub fn interruption_bytes(&self) -> u64 {
        self.interruption_bytes
            .load(std::sync::atomic::Ordering::Relaxed)
    }
    /// How many voice turns the fake pipeline has started.
    pub fn voice_turns(&self) -> u64 {
        self.voice_turns.load(std::sync::atomic::Ordering::Relaxed)
    }
}
fn ready<T: Send + 'static>(value: T) -> BoxFuture<T> {
    Box::pin(std::future::ready(value))
}
impl Backend for Arc<SyntheticBackend> {
    fn read_task_status(&self, profile: String) -> BoxFuture<Result<serde_json::Value, OpError>> {
        let (cue, detail) = self.with(&profile, |data| data.task_status.unwrap_or(("none", "")));
        let receipts = if detail.is_empty() {
            Vec::new()
        } else {
            vec![serde_json::json!({
                "key": "task:00000000-0000-4000-8000-000000000001:1",
                "title": "Sample task",
                "status": if cue == "attention" { "Needs you" } else { "Working" },
                "detail": detail,
            })]
        };
        ready(Ok(
            serde_json::json!({"cue":cue,"detail":detail,"receipts":receipts}),
        ))
    }

    fn add_note(&self, profile: String, text: String) -> BoxFuture<Result<u64, OpError>> {
        ready(self.with(&profile, |data| {
            if data.notes.len() >= MAX_NOTES_PER_PROFILE {
                return Err(OpError::BadRequest {
                    reason: "note limit reached".into(),
                });
            }
            data.next_note += 1;
            data.notes.push((data.next_note, text));
            Ok(data.next_note)
        }))
    }
    fn list_notes(&self, profile: String) -> BoxFuture<Result<Vec<(u64, String)>, OpError>> {
        ready(Ok(self.with(&profile, |d| d.notes.clone())))
    }
    fn read_settings(&self, profile: String) -> BoxFuture<Result<Settings, OpError>> {
        ready(Ok(self.with(&profile, |d| (d.revision, d.settings.clone()))))
    }
    fn stage_setting(
        &self,
        profile: String,
        key: String,
        value: String,
        base_revision: u64,
    ) -> BoxFuture<Result<u64, OpError>> {
        ready(self.with(&profile, |data| {
            if data.revision != base_revision {
                return Err(OpError::Conflict {
                    revision: data.revision,
                });
            }
            data.settings.insert(key, value);
            data.revision += 1;
            Ok(data.revision)
        }))
    }
    fn run_task(
        &self,
        profile: String,
        label: String,
        steps: u32,
        cancelled: watch::Receiver<bool>,
    ) -> BoxFuture<Result<Option<serde_json::Value>, OpError>> {
        let this = self.clone();
        Box::pin(async move {
            for _ in 0..steps {
                if *cancelled.borrow() {
                    return Ok(None);
                }
                tokio::time::sleep(TASK_STEP).await;
            }
            // Final check under the commit lock: cancel and commit cannot
            // both happen.
            Ok(this.with(&profile, |data| {
                if *cancelled.borrow() {
                    return None;
                }
                data.tasks_completed += 1;
                Some(serde_json::json!({"label": label, "completed": data.tasks_completed}))
            }))
        })
    }
    fn reset_memory(&self, profile: String) -> BoxFuture<Result<u64, OpError>> {
        ready(Ok(self.with(&profile, |data| {
            let removed = data.memories.len() as u64;
            data.memories.clear();
            removed
        })))
    }
    fn prepare_interruption(
        &self,
        _profile: String,
        mut audio: tokio::sync::mpsc::Receiver<Vec<u8>>,
    ) -> BoxFuture<Option<Result<String, OpError>>> {
        let backend = self.clone();
        Box::pin(async move {
            while let Some(chunk) = audio.recv().await {
                backend
                    .interruption_bytes
                    .fetch_add(chunk.len() as u64, std::sync::atomic::Ordering::Relaxed);
            }
            Some(Ok(backend
                .interruption
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()))
        })
    }

    fn recognise_interruption(
        &self,
        _profile: String,
        _audio: VoiceAudio,
    ) -> BoxFuture<Result<String, OpError>> {
        ready(Ok(self
            .interruption
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()))
    }

    fn voice_turn(
        &self,
        _device: DeviceId,
        _profile: String,
        audio: VoiceAudio,
        transcript: Option<Result<String, OpError>>,
        reply: VoiceSink,
        cancelled: watch::Receiver<bool>,
    ) -> BoxFuture<Result<Option<serde_json::Value>, OpError>> {
        self.voice_turns
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let voice = self.voice.lock().unwrap_or_else(|e| e.into_inner()).clone();
        Box::pin(async move {
            voice
                .run(audio, transcript.transpose()?, reply, cancelled)
                .await
        })
    }
}

/// The durable part of the service.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceSnapshot {
    pub registrations: Vec<Registration>,
    pub outcomes: Vec<SavedOutcome>,
}

/// A side-effecting call: `frame` is its final outcome, or `None` while it
/// is still running.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedOutcome {
    pub device: DeviceId,
    pub id: RequestId,
    #[serde(with = "crate::b64_32")]
    pub digest: [u8; 32],
    pub frame: Option<ServerFrame>,
}

/// Where the service saves its durable part.
pub trait ServiceStore: Send + Sync {
    fn save(&self, snapshot: &ServiceSnapshot) -> Result<(), String>;
}
impl ServiceStore for crate::store::JsonFile {
    fn save(&self, snapshot: &ServiceSnapshot) -> Result<(), String> {
        crate::store::JsonFile::save(self, snapshot).map_err(|e| e.to_string())
    }
}

#[derive(Default)]
struct Calls {
    in_flight: HashMap<RequestId, InFlight>,
    /// Side-effecting calls written down before they ran.
    pending: HashMap<RequestId, [u8; 32]>,
    recorded: HashMap<RequestId, ([u8; 32], ServerFrame)>,
    order: VecDeque<RequestId>,
}
struct InFlight {
    digest: [u8; 32],
    result: watch::Receiver<Option<ServerFrame>>,
    cancel: watch::Sender<bool>,
}
impl Calls {
    fn record(&mut self, id: RequestId, digest: [u8; 32], frame: ServerFrame) {
        if self.recorded.insert(id, (digest, frame)).is_none() {
            self.order.push_back(id);
        }
        while self.order.len() > MAX_RECORDED {
            if let Some(old) = self.order.pop_front() {
                self.recorded.remove(&old);
            }
        }
    }
}

struct State {
    calls: HashMap<DeviceId, Calls>,
    voice: HashMap<DeviceId, voice::Runs>,
    corrections: HashMap<DeviceId, ConfirmedCorrection>,
    interruption_uploads: HashSet<DeviceId>,
    step_up: StepUpDesk,
    policy: AttestationPolicy,
    store: Option<Arc<dyn ServiceStore>>,
    /// Set by [`Service::shutdown`]: nothing more is saved or started.
    closed: bool,
    tasks: tokio::task::JoinSet<()>,
}
pub(crate) struct InterruptionUpload {
    service: Service,
    device: DeviceId,
}

impl Drop for InterruptionUpload {
    fn drop(&mut self) {
        self.service
            .lock()
            .interruption_uploads
            .remove(&self.device);
    }
}

struct ConfirmedCorrection {
    id: RequestId,
    sha256: [u8; 32],
    expires: u64,
    text: String,
}
impl State {
    fn snapshot(&self) -> ServiceSnapshot {
        let mut outcomes = Vec::new();
        for (device, calls) in &self.calls {
            for id in &calls.order {
                if let Some((digest, frame)) = calls.recorded.get(id) {
                    outcomes.push(SavedOutcome {
                        device: *device,
                        id: *id,
                        digest: *digest,
                        frame: Some(frame.clone()),
                    });
                }
            }
            for (id, digest) in &calls.pending {
                outcomes.push(SavedOutcome {
                    device: *device,
                    id: *id,
                    digest: *digest,
                    frame: None,
                });
            }
        }
        ServiceSnapshot {
            registrations: self.step_up.snapshot(),
            outcomes,
        }
    }

    /// Save, if this service has a store and is still running.
    fn persist(&self) -> Result<(), String> {
        if self.closed {
            return Err("phone links stopped".into());
        }
        match &self.store {
            Some(store) => store.save(&self.snapshot()),
            None => Ok(()),
        }
    }
}

pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    })
}

#[derive(Clone)]
pub struct Service {
    state: Arc<Mutex<State>>,
    backend: Arc<dyn Backend>,
    synthetic: Option<Arc<SyntheticBackend>>,
    clock: Clock,
}

fn failed(id: RequestId, error: OpError) -> ServerFrame {
    ServerFrame::Failed { id, error }
}

fn reused(id: RequestId) -> ServerFrame {
    failed(
        id,
        OpError::BadRequest {
            reason: "request id reused for a different operation".into(),
        },
    )
}

fn unsaved() -> OpError {
    OpError::NotAvailable {
        reason: "your computer couldn't save this request, so it didn't run".into(),
    }
}

/// Operations whose committed outcome must be replayed, not repeated.
fn has_side_effect(op: &Op) -> bool {
    matches!(
        op,
        Op::AddNote { .. }
            | Op::StageSetting { .. }
            | Op::RunTask { .. }
            | Op::ResetMemory {}
            | Op::StepUpEnroll { .. }
            | Op::VoiceTurn { .. }
            | Op::OpenTaskChat { .. }
    )
}

impl Service {
    /// An in-memory service over a [`SyntheticBackend`] (tests, simulator).
    pub fn new(desktop: DeviceId, clock: Clock) -> Self {
        let synthetic = Arc::new(SyntheticBackend::default());
        let mut service = Self::with_backend(desktop, clock, Arc::new(synthetic.clone()));
        service.synthetic = Some(synthetic);
        service
    }

    /// A service over `backend`, with nothing saved yet.
    pub fn with_backend(desktop: DeviceId, clock: Clock, backend: Arc<dyn Backend>) -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                calls: HashMap::new(),
                voice: HashMap::new(),
                corrections: HashMap::new(),
                interruption_uploads: HashSet::new(),
                step_up: StepUpDesk::new(desktop),
                policy: AttestationPolicy::default(),
                store: None,
                closed: false,
                tasks: tokio::task::JoinSet::new(),
            })),
            backend,
            synthetic: None,
            clock,
        }
    }

    /// Restore saved state and save every change from now on. Calls that
    /// were running when it was saved come back as interrupted. Keys of
    /// phones not in `paired` are dropped.
    pub fn restore(
        &self,
        snapshot: ServiceSnapshot,
        store: Arc<dyn ServiceStore>,
        paired: &dyn Fn(&DeviceId) -> bool,
    ) -> Result<(), String> {
        let mut state = self.lock();
        state.step_up.restore(
            snapshot
                .registrations
                .into_iter()
                .filter(|r| paired(&r.phone))
                .collect(),
        );
        state.calls.clear();
        for saved in snapshot.outcomes {
            if !paired(&saved.device) {
                continue;
            }
            let frame = saved.frame.unwrap_or(ServerFrame::Failed {
                id: saved.id,
                error: OpError::Interrupted,
            });
            state
                .calls
                .entry(saved.device)
                .or_default()
                .record(saved.id, saved.digest, frame);
        }
        state.store = Some(store);
        state.persist()
    }

    /// Which platform evidence the desktop accepts for step-up keys. The
    /// default accepts none.
    pub fn set_attestation_policy(&self, policy: AttestationPolicy) {
        self.lock().policy = policy;
    }

    /// Install a freshly fetched Google attestation status list.
    pub fn set_android_status_list(&self, status: crate::attest::android::StatusList) {
        self.lock().policy.set_status_list(status);
    }

    /// A phone's enrolled step-up key and grant, for the owner's screens.
    pub fn step_up_state(&self, device: DeviceId) -> Option<StepUpState> {
        self.lock().step_up.state(device)
    }

    /// Owner action: allow an enrolled phone's sensitive requests until
    /// `until_ms`. The caller checks the phone's profile.
    pub fn grant_sensitive(&self, device: DeviceId, until_ms: u64) -> Result<(), LinkError> {
        let mut state = self.lock();
        let previous = state.step_up.state(device).and_then(|s| s.granted_until_ms);
        state.step_up.grant(device, until_ms)?;
        if let Err(error) = state.persist() {
            // Not saved, so not granted.
            match previous {
                Some(until) => state.step_up.grant(device, until)?,
                None => state.step_up.withdraw(device),
            }
            return Err(LinkError::Io(error));
        }
        Ok(())
    }

    /// Owner action: end a phone's grant now, keeping its key.
    pub fn withdraw_sensitive(&self, device: DeviceId) -> Result<(), LinkError> {
        let mut state = self.lock();
        state.step_up.withdraw(device);
        state.persist().map_err(LinkError::Io)
    }

    /// Save the cleared grants before making a replacement pairing visible.
    /// On registry failure keep the old live state and restore its durable copy.
    pub(crate) fn replace_pairing(
        &self,
        device: DeviceId,
        save: impl FnOnce() -> Result<(), LinkError>,
    ) -> Result<(), LinkError> {
        let mut state = self.lock();
        if state.closed {
            return Err(LinkError::Io("phone links stopped".into()));
        }
        if let Some(store) = &state.store {
            let mut next = state.snapshot();
            next.registrations.retain(|r| r.phone != device);
            next.outcomes.retain(|r| r.device != device);
            store.save(&next).map_err(LinkError::Io)?;
        }
        if let Err(error) = save() {
            state.persist().map_err(LinkError::Io)?;
            return Err(error);
        }
        state.step_up.forget(device);
        state.calls.remove(&device);
        state.corrections.remove(&device);
        if let Some(mut runs) = state.voice.remove(&device) {
            runs.cancel_all();
        }
        Ok(())
    }

    /// Forget a phone's step-up key, grant and recorded calls.
    pub fn forget_device(&self, device: DeviceId) -> Result<(), LinkError> {
        let mut state = self.lock();
        state.step_up.forget(device);
        state.calls.remove(&device);
        state.corrections.remove(&device);
        if let Some(mut runs) = state.voice.remove(&device) {
            runs.cancel_all();
        }
        state.persist().map_err(LinkError::Io)
    }

    /// Stop running calls and saving. Calls already written down as running
    /// stay so, and read as interrupted after a restart.
    pub fn shutdown(&self) {
        let mut state = self.lock();
        state.closed = true;
        state.tasks.abort_all();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        // A panic while holding the lock leaves plain data; keep serving.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The synthetic store, for tests and the desktop simulator.
    pub fn synthetic(&self) -> Option<&Arc<SyntheticBackend>> {
        self.synthetic.as_ref()
    }

    /// Snapshot of a synthetic profile (tests and the simulator).
    pub fn profile(&self, id: &str) -> ProfileData {
        self.synthetic
            .as_ref()
            .map(|s| s.profile(id))
            .unwrap_or_default()
    }

    /// Add a memory to a synthetic profile (tests and the simulator).
    pub fn remember(&self, profile: &str, memory: &str) {
        if let Some(s) = &self.synthetic {
            s.remember(profile, memory);
        }
    }

    /// Reuse completed voice outcomes already stored for idempotent retries.
    /// The authenticated device selects the journal. No chat or profile ID
    /// can be supplied by the phone.
    fn phone_history(&self, device: DeviceId) -> Vec<serde_json::Value> {
        const MAX_TURNS: usize = 50;
        const MAX_ENTRY_BYTES: usize = 4096;
        const PAGE_BYTES: usize = 48_000;
        let state = self.lock();
        let Some(calls) = state.calls.get(&device) else {
            return Vec::new();
        };
        let mut page = Vec::new();
        let mut remaining = PAGE_BYTES;
        for id in calls.order.iter().rev() {
            let Some((_, ServerFrame::Done { result, .. })) = calls.recorded.get(id) else {
                continue;
            };
            let (Some(heard), Some(reply)) = (result["heard"].as_str(), result["reply"].as_str())
            else {
                continue;
            };
            if heard.trim().is_empty() || reply.trim().is_empty() {
                continue;
            }
            let clipped = |text: &str| text.floor_char_boundary(text.len().min(MAX_ENTRY_BYTES));
            let entry = serde_json::json!({
                "heard": &heard[..clipped(heard)],
                "reply": &reply[..clipped(reply)],
                "truncated": heard.len() > MAX_ENTRY_BYTES || reply.len() > MAX_ENTRY_BYTES
            });
            let Ok(bytes) = serde_json::to_vec(&entry) else {
                continue;
            };
            let cost = bytes.len() + 1;
            if cost > remaining || page.len() == MAX_TURNS {
                break;
            }
            remaining -= cost;
            page.push(entry);
        }
        page
    }

    pub fn in_flight(&self, device: &DeviceId) -> usize {
        self.lock()
            .calls
            .get(device)
            .map_or(0, |calls| calls.in_flight.len())
    }

    /// Run (or rejoin) a call and wait for its final frame.
    pub async fn call(
        &self,
        device: &DeviceRecord,
        id: RequestId,
        op: Op,
        step_up: Option<StepUpProof>,
    ) -> ServerFrame {
        let digest = op_digest(&op);
        let mut result = {
            let mut guard = self.lock();
            let state = &mut *guard;
            let calls = state.calls.entry(device.device).or_default();
            if let Some((recorded, frame)) = calls.recorded.get(&id) {
                return if *recorded == digest {
                    frame.clone()
                } else {
                    reused(id)
                };
            }
            if let Some(running) = calls.in_flight.get(&id) {
                if running.digest != digest {
                    return reused(id);
                }
                running.result.clone()
            } else {
                if calls.pending.contains_key(&id) {
                    return reused(id);
                }
                if calls.in_flight.len() >= MAX_IN_FLIGHT {
                    return failed(id, OpError::Busy);
                }
                if state.closed {
                    return failed(
                        id,
                        OpError::NotAvailable {
                            reason: "phone links are stopping".into(),
                        },
                    );
                }
                let replay = has_side_effect(&op);
                if replay {
                    // Written down before it can run.
                    calls.pending.insert(id, digest);
                    if state.persist().is_err() {
                        if let Some(calls) = state.calls.get_mut(&device.device) {
                            calls.pending.remove(&id);
                        }
                        return failed(id, unsaved());
                    }
                }
                let calls = state.calls.entry(device.device).or_default();
                let (done, result) = watch::channel(None);
                let (cancel, cancelled) = watch::channel(false);
                calls.in_flight.insert(
                    id,
                    InFlight {
                        digest,
                        result: result.clone(),
                        cancel,
                    },
                );
                let service = self.clone();
                let device = device.clone();
                while state.tasks.try_join_next().is_some() {}
                state.tasks.spawn(async move {
                    let frame = service.execute(&device, id, op, step_up, cancelled).await;
                    let mut guard = service.lock();
                    let state = &mut *guard;
                    let calls = state.calls.entry(device.device).or_default();
                    calls.in_flight.remove(&id);
                    if replay {
                        calls.pending.remove(&id);
                        if matches!(
                            frame,
                            ServerFrame::Done { .. } | ServerFrame::Cancelled { .. }
                        ) {
                            calls.record(id, digest, frame.clone());
                        }
                        // If this save fails the call stays written down as
                        // running, so after a restart it reads as interrupted
                        // rather than running again.
                        let _ = state.persist();
                    }
                    let _ = done.send(Some(frame));
                });
                result
            }
        };
        match result.wait_for(Option::is_some).await {
            Ok(frame) => frame.clone().expect("waited for Some"),
            // The task always sends before dropping its sender.
            Err(_) => failed(
                id,
                OpError::BadRequest {
                    reason: "call ended without an outcome".into(),
                },
            ),
        }
    }

    /// Check a voice turn before its audio is read: scope, sizes, request
    /// id reuse and the one-running-turn limit. `Ok(Some)` means this turn
    /// is already known (a retry): the audio is read and dropped, and the
    /// phone gets that turn's reply from its start.
    pub fn voice_admit(
        &self,
        device: &DeviceRecord,
        id: RequestId,
        op: &Op,
    ) -> Result<Option<VoiceStream>, ServerFrame> {
        Self::voice_admit_locked(&self.lock(), device, id, op)
    }

    fn voice_admit_locked(
        state: &State,
        device: &DeviceRecord,
        id: RequestId,
        op: &Op,
    ) -> Result<Option<VoiceStream>, ServerFrame> {
        let Op::VoiceTurn { rate, samples, .. } = op else {
            return Err(failed(
                id,
                OpError::BadRequest {
                    reason: "not a voice turn".into(),
                },
            ));
        };
        if !device.allows(Scope::Converse) {
            return Err(failed(id, OpError::Forbidden));
        }
        if *rate != voice::VOICE_RATE || *samples == 0 || *samples > voice::MAX_VOICE_SAMPLES {
            return Err(failed(
                id,
                OpError::BadRequest {
                    reason: format!(
                        "voice requests are 16 kHz mono PCM16 of at most {} seconds",
                        voice::MAX_VOICE_SECONDS
                    ),
                },
            ));
        }
        let digest = op_digest(op);
        if state.closed {
            return Err(failed(
                id,
                OpError::NotAvailable {
                    reason: "phone links are stopping".into(),
                },
            ));
        }
        if let Some(run) = state
            .voice
            .get(&device.device)
            .and_then(|runs| runs.get(&id))
        {
            let same = run.lock().unwrap_or_else(|e| e.into_inner()).digest == digest;
            return if same {
                Ok(Some(VoiceStream::new(run, id, 0)))
            } else {
                Err(reused(id))
            };
        }
        if let Some((recorded, frame)) = state
            .calls
            .get(&device.device)
            .and_then(|c| c.recorded.get(&id))
        {
            return if *recorded == digest {
                Ok(Some(VoiceStream::new(
                    voice::finished_run(digest, frame.clone()),
                    id,
                    0,
                )))
            } else {
                Err(reused(id))
            };
        }
        if state.calls.get(&device.device).is_some_and(|calls| {
            calls.pending.contains_key(&id) || calls.in_flight.contains_key(&id)
        }) {
            return Err(reused(id));
        }
        if state
            .voice
            .get(&device.device)
            .and_then(voice::Runs::running)
            .is_some()
        {
            return Err(failed(id, OpError::Busy));
        }
        Ok(None)
    }

    pub(crate) fn prepare_voice(
        &self,
        device: &DeviceRecord,
        id: RequestId,
        audio: tokio::sync::mpsc::Receiver<Vec<u8>>,
    ) -> BoxFuture<Option<Result<String, OpError>>> {
        let should_prepare = {
            let state = self.lock();
            !state.closed
                && !state
                    .corrections
                    .get(&device.device)
                    .is_some_and(|saved| saved.id == id && saved.expires > (self.clock)())
                && !state
                    .voice
                    .get(&device.device)
                    .is_some_and(|runs| runs.get(&id).is_some() || runs.running().is_some())
                && !state.calls.get(&device.device).is_some_and(|calls| {
                    calls.recorded.contains_key(&id) || calls.pending.contains_key(&id)
                })
        };
        if should_prepare {
            self.backend.prepare_voice(device.profile.id.clone(), audio)
        } else {
            Box::pin(std::future::ready(None))
        }
    }

    pub(crate) fn reserve_interruption(
        &self,
        device: &DeviceRecord,
    ) -> Result<InterruptionUpload, OpError> {
        if !device.allows(Scope::Converse) {
            return Err(OpError::Forbidden);
        }
        let mut state = self.lock();
        if state.closed || !state.interruption_uploads.insert(device.device) {
            return Err(OpError::Busy);
        }
        Ok(InterruptionUpload {
            service: self.clone(),
            device: device.device,
        })
    }

    pub(crate) fn prepare_interruption(
        &self,
        device: &DeviceRecord,
        audio: tokio::sync::mpsc::Receiver<Vec<u8>>,
    ) -> BoxFuture<Option<Result<String, OpError>>> {
        // The previous voice turn may still be producing its reply.
        self.backend
            .prepare_interruption(device.profile.id.clone(), audio)
    }

    pub(crate) async fn recognise_buffered_interruption(
        &self,
        device: &DeviceRecord,
        audio: VoiceAudio,
    ) -> Result<String, OpError> {
        tokio::time::timeout(
            Duration::from_secs(5),
            self.backend
                .recognise_interruption(device.profile.id.clone(), audio),
        )
        .await
        .unwrap_or(Err(OpError::Busy))
    }

    pub(crate) fn interruption_result(
        &self,
        device: &DeviceRecord,
        id: RequestId,
        sha256: [u8; 32],
        heard: &str,
        reply: &str,
    ) -> ServerFrame {
        let mut state = self.lock();
        if state.closed {
            return ServerFrame::Cancelled { id };
        }
        let decision = match voice::classify_interruption(heard, reply) {
            voice::Interruption::Ignore => "ignore",
            voice::Interruption::Stop => "stop",
            voice::Interruption::Replace(text) => {
                state.corrections.insert(
                    device.device,
                    ConfirmedCorrection {
                        id,
                        sha256,
                        text,
                        expires: (self.clock)().saturating_add(15_000),
                    },
                );
                "replace"
            }
        };
        ServerFrame::Done {
            id,
            result: serde_json::json!({ "decision": decision }),
        }
    }

    /// Start an admitted voice turn with its checked audio and return its
    /// reply stream. Written down before it runs, like other side effects,
    /// so a turn interrupted by a restart is never run twice.
    pub fn voice_start(
        &self,
        device: &DeviceRecord,
        id: RequestId,
        op: Op,
        audio: VoiceAudio,
        preparation: Option<BoxFuture<Option<Result<String, OpError>>>>,
    ) -> Result<VoiceStream, ServerFrame> {
        let mut guard = self.lock();
        if let Some(stream) = Self::voice_admit_locked(&guard, device, id, &op)? {
            return Ok(stream);
        }
        let digest = op_digest(&op);
        let state = &mut *guard;
        let calls = state.calls.entry(device.device).or_default();
        calls.pending.insert(id, digest);
        if state.persist().is_err() {
            if let Some(calls) = state.calls.get_mut(&device.device) {
                calls.pending.remove(&id);
            }
            return Err(failed(id, unsaved()));
        }
        let correction = match &op {
            Op::VoiceTurn { sha256, .. }
                if state.corrections.get(&device.device).is_some_and(|saved| {
                    saved.id == id && saved.sha256 == *sha256 && saved.expires > (self.clock)()
                }) =>
            {
                state
                    .corrections
                    .remove(&device.device)
                    .map(|saved| saved.text)
            }
            _ => None,
        };
        let (run, cancelled) = voice::new_run(digest);
        state
            .voice
            .entry(device.device)
            .or_default()
            .insert(id, run.clone());
        let stream = VoiceStream::new(run.clone(), id, 0);
        let service = self.clone();
        let backend = self.backend.clone();
        let profile = device.profile.id.clone();
        let phone = device.device;
        while state.tasks.try_join_next().is_some() {}
        state.tasks.spawn(async move {
            // If this task is aborted (shutdown), the stream still ends.
            struct Interrupted(voice::SharedRun, RequestId);
            impl Drop for Interrupted {
                fn drop(&mut self) {
                    voice::finish(&self.0, failed(self.1, OpError::Interrupted));
                }
            }
            let interrupted = Interrupted(run.clone(), id);
            let mut cancelled = cancelled;
            let outcome = async {
                let transcript = if let Some(text) = correction {
                    Some(Ok(text))
                } else if let Some(preparation) = preparation {
                    tokio::select! {
                        biased;
                        _ = cancelled.wait_for(|value| *value) => return Ok(None),
                        result = preparation => result,
                    }
                } else {
                    None
                };
                backend
                    .voice_turn(
                        phone,
                        profile,
                        audio,
                        transcript,
                        VoiceSink(run.clone()),
                        cancelled,
                    )
                    .await
            }
            .await;
            let frame = match outcome {
                Ok(Some(result)) => ServerFrame::Done { id, result },
                Ok(None) => ServerFrame::Cancelled { id },
                Err(error) => failed(id, error),
            };
            {
                let mut state = service.lock();
                // Removal and re-pairing clear the run. Its late completion
                // must never recreate history for the new pairing.
                if state
                    .voice
                    .get(&phone)
                    .and_then(|runs| runs.get(&id))
                    .is_some_and(|active| Arc::ptr_eq(&active, &run))
                    && let Some(calls) = state.calls.get_mut(&phone)
                {
                    calls.pending.remove(&id);
                    if matches!(
                        frame,
                        ServerFrame::Done { .. } | ServerFrame::Cancelled { .. }
                    ) {
                        calls.record(id, digest, frame.clone());
                    }
                    let _ = state.persist();
                }
            }
            voice::finish(&run, frame);
            drop(interrupted);
        });
        Ok(stream)
    }

    /// The reply of a voice turn from event `next`, for a phone that lost
    /// its connection. A turn the computer no longer holds in memory yields
    /// only its recorded final frame; an unknown one says so.
    pub fn voice_resume(
        &self,
        device: &DeviceId,
        id: RequestId,
        next: u32,
    ) -> Result<VoiceStream, ServerFrame> {
        let state = self.lock();
        if let Some(run) = state.voice.get(device).and_then(|runs| runs.get(&id)) {
            return Ok(VoiceStream::new(run, id, next));
        }
        match state.calls.get(device).and_then(|c| c.recorded.get(&id)) {
            Some((digest, frame)) => Ok(VoiceStream::new(
                voice::finished_run(*digest, frame.clone()),
                id,
                u32::MAX,
            )),
            None => Err(failed(id, OpError::UnknownRequest)),
        }
    }

    /// Ask a running call to stop before it commits.
    pub fn cancel(&self, device: &DeviceId, id: RequestId) -> bool {
        let state = self.lock();
        if let Some(run) = state.voice.get(device).and_then(|runs| runs.get(&id))
            && voice::is_running(&run)
        {
            let _ = run
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .cancel
                .send(true);
            return true;
        }
        match state
            .calls
            .get(device)
            .and_then(|calls| calls.in_flight.get(&id))
        {
            Some(running) => {
                let _ = running.cancel.send(true);
                true
            }
            None => false,
        }
    }

    async fn execute(
        &self,
        device: &DeviceRecord,
        id: RequestId,
        op: Op,
        step_up: Option<StepUpProof>,
        cancelled: watch::Receiver<bool>,
    ) -> ServerFrame {
        let now = (self.clock)();
        let profile = device.profile.id.clone();
        let need = |scope: Scope| device.allows(scope);
        let done = |result: serde_json::Value| ServerFrame::Done { id, result };
        let backend = self.backend.clone();
        match op {
            Op::Ping {} => done(serde_json::json!({"pong": true})),
            Op::ProbeInterruption {
                audio,
                reply,
                sha256,
            } => {
                if !need(Scope::Converse) {
                    return failed(id, OpError::Forbidden);
                }
                if audio.is_empty()
                    || audio.len() > voice::MAX_INTERRUPT_BYTES
                    || reply.is_empty()
                    || reply.len() > voice::MAX_INTERRUPT_REPLY_BYTES
                {
                    return failed(
                        id,
                        OpError::BadRequest {
                            reason: "interruption size".into(),
                        },
                    );
                }
                let _slot = match self.reserve_interruption(device) {
                    Ok(slot) => slot,
                    Err(error) => return failed(id, error),
                };
                let samples = audio
                    .into_iter()
                    .flat_map(|byte| [i16::from(byte as i8) * 256; 2])
                    .collect();
                let audio = VoiceAudio {
                    rate: voice::VOICE_RATE,
                    samples,
                };
                let mut cancelled = cancelled;
                let result = tokio::select! {
                    biased;
                    _ = cancelled.wait_for(|value| *value) => return ServerFrame::Cancelled { id },
                    result = self.recognise_buffered_interruption(device, audio) => result,
                };
                match result {
                    Ok(heard) if !*cancelled.borrow() => {
                        self.interruption_result(device, id, sha256, &heard, &reply)
                    }
                    Ok(_) => ServerFrame::Cancelled { id },
                    Err(error) => failed(id, error),
                }
            }
            Op::AddNote { text } => {
                if !need(Scope::Notes) {
                    return failed(id, OpError::Forbidden);
                }
                if text.trim().is_empty() || text.len() > MAX_NOTE_BYTES {
                    return failed(
                        id,
                        OpError::BadRequest {
                            reason: "note length".into(),
                        },
                    );
                }
                match backend.add_note(profile, text).await {
                    Ok(note) => done(serde_json::json!({"note": note})),
                    Err(error) => failed(id, error),
                }
            }
            Op::ListNotes {} => {
                if !need(Scope::Notes) {
                    return failed(id, OpError::Forbidden);
                }
                let all = match backend.list_notes(profile).await {
                    Ok(all) => all,
                    Err(error) => return failed(id, error),
                };
                // Newest notes that fit, returned oldest first.
                let mut budget = MAX_LIST_BYTES;
                let mut notes: Vec<_> = all
                    .iter()
                    .rev()
                    .take_while(|(_, text)| {
                        let fits = text.len() <= budget;
                        budget = budget.saturating_sub(text.len());
                        fits
                    })
                    .cloned()
                    .collect();
                notes.reverse();
                let truncated = notes.len() < all.len();
                done(serde_json::json!({"notes": notes, "truncated": truncated}))
            }
            Op::ReadPhoneHistory {} => {
                if !need(Scope::Converse) {
                    return failed(id, OpError::Forbidden);
                }
                done(serde_json::json!({"turns":self.phone_history(device.device)}))
            }
            Op::ReadTaskStatus {} => {
                if !need(Scope::Tasks) {
                    return failed(id, OpError::Forbidden);
                }
                match backend.read_task_status(profile).await {
                    Ok(status) => done(status),
                    Err(error) => failed(id, error),
                }
            }
            Op::OpenTaskChat { key } => {
                if !need(Scope::Tasks)
                    || device.device_profile != crate::pairing::DeviceProfile::Owner
                {
                    return failed(id, OpError::Forbidden);
                }
                if key.len() > 256 || !key.starts_with("task:") {
                    return failed(
                        id,
                        OpError::BadRequest {
                            reason: "Unknown task receipt.".into(),
                        },
                    );
                }
                match backend.open_task_chat(profile, key).await {
                    Ok(()) => done(serde_json::json!({})),
                    Err(error) => failed(id, error),
                }
            }
            Op::ReadSettings {} => {
                if !need(Scope::ReadSettings) {
                    return failed(id, OpError::Forbidden);
                }
                match backend.read_settings(profile).await {
                    Ok((revision, settings)) => {
                        done(serde_json::json!({"revision": revision, "settings": settings}))
                    }
                    Err(error) => failed(id, error),
                }
            }
            Op::StageSetting {
                key,
                value,
                base_revision,
            } => {
                if !need(Scope::StageSettings) {
                    return failed(id, OpError::Forbidden);
                }
                if key.is_empty() || key.len() > 64 || value.len() > 256 {
                    return failed(
                        id,
                        OpError::BadRequest {
                            reason: "setting size".into(),
                        },
                    );
                }
                match backend
                    .stage_setting(profile, key, value, base_revision)
                    .await
                {
                    Ok(revision) => done(serde_json::json!({"revision": revision})),
                    Err(error) => failed(id, error),
                }
            }
            Op::RunTask { label, steps } => {
                if !need(Scope::Tasks) {
                    return failed(id, OpError::Forbidden);
                }
                if steps > MAX_TASK_STEPS || label.len() > 128 {
                    return failed(
                        id,
                        OpError::BadRequest {
                            reason: "task too large".into(),
                        },
                    );
                }
                match backend.run_task(profile, label, steps, cancelled).await {
                    Ok(Some(result)) => done(result),
                    Ok(None) => ServerFrame::Cancelled { id },
                    Err(error) => failed(id, error),
                }
            }
            Op::StepUpChallenge { digest } => {
                if !need(Scope::Sensitive) {
                    return failed(id, OpError::Forbidden);
                }
                let mut guard = self.lock();
                let state = &mut *guard;
                if state.step_up.enrollment(device.device).is_none() {
                    return failed(id, OpError::StepUpNotEnrolled);
                }
                match state
                    .step_up
                    .challenge(device.device, digest, &state.policy, now)
                {
                    Ok(nonce) => done(serde_json::json!({"nonce": crate::b64::encode(&nonce)})),
                    Err(LinkError::Busy) => failed(id, OpError::Busy),
                    Err(LinkError::StepUpWithdrawn(reason)) => {
                        let _ = state.persist();
                        failed(id, OpError::AttestationRejected { reason })
                    }
                    Err(_) => failed(id, OpError::Forbidden),
                }
            }
            Op::StepUpEnrollChallenge {} => {
                if !need(Scope::Sensitive) {
                    return failed(id, OpError::Forbidden);
                }
                match self.lock().step_up.enroll_challenge(device.device, now) {
                    Ok(nonce) => done(serde_json::json!({"nonce": crate::b64::encode(&nonce)})),
                    Err(_) => failed(id, OpError::Busy),
                }
            }
            Op::StepUpEnroll { nonce, evidence } => {
                if !need(Scope::Sensitive) {
                    return failed(id, OpError::Forbidden);
                }
                // Verification is CPU-bound (RSA and ECDSA chains); keep it
                // off the async workers. The challenge is checked inside.
                let service = self.clone();
                let phone = device.device;
                let outcome = tokio::task::spawn_blocking(move || {
                    let mut guard = service.lock();
                    let state = &mut *guard;
                    let outcome =
                        state
                            .step_up
                            .enroll(phone, &nonce, &evidence, &state.policy, now);
                    if matches!(outcome, Ok(Ok(_))) && state.persist().is_err() {
                        // Not saved, so not enrolled.
                        state.step_up.forget(phone);
                        return Err(LinkError::Io("not saved".into()));
                    }
                    outcome
                })
                .await;
                match outcome {
                    Ok(Ok(Ok(enrolled))) => done(serde_json::json!({
                        "protection": enrolled.protection,
                        "test_only": enrolled.test_only,
                    })),
                    Ok(Ok(Err(rejected))) => failed(
                        id,
                        OpError::AttestationRejected {
                            reason: rejected.to_string(),
                        },
                    ),
                    Ok(Err(LinkError::StepUpExpired)) => failed(id, OpError::StepUpExpired),
                    Ok(Err(LinkError::Io(_))) => failed(id, unsaved()),
                    Ok(Err(_)) => failed(id, OpError::StepUpRejected),
                    Err(_) => failed(
                        id,
                        OpError::BadRequest {
                            reason: "enrolment stopped".into(),
                        },
                    ),
                }
            }
            Op::StepUpStatus {} => {
                if !need(Scope::Sensitive) {
                    return failed(id, OpError::Forbidden);
                }
                let state = self.lock().step_up.state(device.device);
                done(match state {
                    None => serde_json::json!({"enrolled": false}),
                    Some(state) => serde_json::json!({
                        "enrolled": true,
                        "protection": state.protection,
                        "test_only": state.test_only,
                        "development": state.development,
                        "key_sha256": crate::b64::encode(&state.key_sha256),
                        "granted": state.granted_until_ms.is_some_and(|until| now < until),
                    }),
                })
            }
            Op::VoiceTurn { .. } => failed(
                id,
                OpError::BadRequest {
                    reason: "a voice turn carries its audio on its own stream".into(),
                },
            ),
            op @ Op::ResetMemory {} => {
                if !need(Scope::Sensitive) {
                    return failed(id, OpError::Forbidden);
                }
                let Some(proof) = step_up else {
                    return failed(id, OpError::NeedsStepUp);
                };
                {
                    let mut guard = self.lock();
                    let state = &mut *guard;
                    // Fail closed: any verification error refuses the action.
                    // Verification (including a recheck of the enrolment
                    // against the current policy and revocation list) spends
                    // the challenge; the advanced App Attest counter is saved
                    // before anything changes.
                    if let Err(error) = state.step_up.verify(
                        device.device,
                        &proof.nonce,
                        &op_digest(&op),
                        &proof,
                        &state.policy,
                        now,
                    ) {
                        let _ = state.persist();
                        return failed(
                            id,
                            match error {
                                LinkError::StepUpExpired => OpError::StepUpExpired,
                                LinkError::Forbidden => OpError::Forbidden,
                                LinkError::StepUpWithdrawn(reason) => {
                                    OpError::AttestationRejected { reason }
                                }
                                _ => OpError::StepUpRejected,
                            },
                        );
                    }
                    if state.persist().is_err() {
                        return failed(id, unsaved());
                    }
                }
                // The proof is spent; the effect runs once, outside the lock.
                match backend.reset_memory(profile).await {
                    Ok(removed) => done(serde_json::json!({"removed": removed})),
                    Err(error) => failed(id, error),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        attest::testing::TestRoots,
        pairing::{DeviceProfile, ProfileRef},
        stepup,
    };
    use p256::ecdsa::{Signature, SigningKey, signature::Signer};
    use std::sync::atomic::{AtomicU64, Ordering};

    const DESKTOP: DeviceId = DeviceId([1; 32]);

    fn record(device: u8, profile: &str, kind: DeviceProfile) -> DeviceRecord {
        DeviceRecord {
            device: DeviceId([device; 32]),
            name: "synthetic".into(),
            profile: ProfileRef {
                id: profile.into(),
                epoch: 1,
            },
            device_profile: kind,
            scopes: kind.scopes(),
            paired_ms: 0,
        }
    }

    const START: u64 = 1_790_000_000_000;

    fn service() -> (Service, Arc<AtomicU64>) {
        let now = Arc::new(AtomicU64::new(START));
        let clock = now.clone();
        (
            Service::new(DESKTOP, Arc::new(move || clock.load(Ordering::SeqCst))),
            now,
        )
    }

    fn note(text: &str) -> Op {
        Op::AddNote { text: text.into() }
    }

    #[tokio::test]
    async fn retries_return_the_recorded_outcome_without_repeating_effects() {
        let (service, _) = service();
        let owner = record(2, "owner", DeviceProfile::Owner);
        let id = RequestId(1);
        let first = service.call(&owner, id, note("milk"), None).await;
        let again = service.call(&owner, id, note("milk"), None).await;
        assert_eq!(first, again);
        assert_eq!(service.profile("owner").notes.len(), 1);
        // A different id is a different call.
        service.call(&owner, RequestId(2), note("milk"), None).await;
        assert_eq!(service.profile("owner").notes.len(), 2);
    }

    #[tokio::test]
    async fn a_retry_joins_a_running_call_and_a_dropped_caller_does_not_abort_it() {
        let (service, _) = service();
        let owner = record(2, "owner", DeviceProfile::Owner);
        let task = Op::RunTask {
            label: "sync".into(),
            steps: 20,
        };
        let id = RequestId(9);
        // The first caller goes away mid-call (connection lost).
        let first = tokio::time::timeout(
            Duration::from_millis(20),
            service.call(&owner, id, task.clone(), None),
        )
        .await;
        assert!(first.is_err());
        assert_eq!(service.in_flight(&owner.device), 1);
        let (a, b) = tokio::join!(
            service.call(&owner, id, task.clone(), None),
            service.call(&owner, id, task, None)
        );
        assert_eq!(a, b);
        assert!(matches!(a, ServerFrame::Done { .. }));
        assert_eq!(service.profile("owner").tasks_completed, 1);
    }

    #[tokio::test]
    async fn cancellation_stops_before_commit_and_is_recorded() {
        let (service, _) = service();
        let owner = record(2, "owner", DeviceProfile::Owner);
        let id = RequestId(3);
        let call = service.call(
            &owner,
            id,
            Op::RunTask {
                label: "long".into(),
                steps: 400,
            },
            None,
        );
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert!(service.cancel(&owner.device, id));
        };
        let (frame, ()) = tokio::join!(call, cancel);
        assert_eq!(frame, ServerFrame::Cancelled { id });
        assert_eq!(service.profile("owner").tasks_completed, 0);
        // Cancelling a finished call finds nothing and changes nothing; a
        // retry replays the cancellation instead of running the task.
        assert!(!service.cancel(&owner.device, id));
        let task = Op::RunTask {
            label: "long".into(),
            steps: 400,
        };
        assert_eq!(
            service.call(&owner, id, task, None).await,
            ServerFrame::Cancelled { id }
        );
        assert_eq!(service.profile("owner").tasks_completed, 0);
    }

    #[tokio::test]
    async fn in_flight_calls_are_bounded_per_device() {
        let (service, _) = service();
        let owner = record(2, "owner", DeviceProfile::Owner);
        let member = record(3, "ama", DeviceProfile::Member);
        let long = |n| {
            let service = service.clone();
            let owner = owner.clone();
            tokio::spawn(async move {
                service
                    .call(
                        &owner,
                        RequestId(100 + n),
                        Op::RunTask {
                            label: "x".into(),
                            steps: 40,
                        },
                        None,
                    )
                    .await
            })
        };
        let running: Vec<_> = (0..MAX_IN_FLIGHT as u128).map(long).collect();
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert_eq!(service.in_flight(&owner.device), MAX_IN_FLIGHT);
        let busy = service.call(&owner, RequestId(1), Op::Ping {}, None).await;
        assert_eq!(busy, failed(RequestId(1), OpError::Busy));
        // Another device is not starved by this one.
        assert!(matches!(
            service.call(&member, RequestId(1), Op::Ping {}, None).await,
            ServerFrame::Done { .. }
        ));
        for task in running {
            assert!(matches!(task.await.unwrap(), ServerFrame::Done { .. }));
        }
        // Busy was not recorded: the same id now runs.
        assert!(matches!(
            service.call(&owner, RequestId(1), Op::Ping {}, None).await,
            ServerFrame::Done { .. }
        ));
    }

    #[tokio::test]
    async fn members_see_only_their_own_data_and_cannot_stage_settings() {
        let (service, _) = service();
        let owner = record(2, "owner", DeviceProfile::Owner);
        let member = record(3, "ama", DeviceProfile::Member);
        service
            .call(&owner, RequestId(1), note("owner secret"), None)
            .await;
        service
            .call(&member, RequestId(1), note("ama's list"), None)
            .await;
        let ServerFrame::Done { result, .. } = service
            .call(&member, RequestId(2), Op::ListNotes {}, None)
            .await
        else {
            panic!()
        };
        assert_eq!(result["notes"].as_array().unwrap().len(), 1);
        assert!(!result.to_string().contains("owner secret"));
        let stage = Op::StageSetting {
            key: "hue".into(),
            value: "42".into(),
            base_revision: 0,
        };
        assert_eq!(
            service.call(&member, RequestId(3), stage, None).await,
            failed(RequestId(3), OpError::Forbidden)
        );
        assert_eq!(service.profile("owner").settings.len(), 0);
    }

    #[tokio::test]
    async fn settings_use_compare_and_set_revisions() {
        let (service, _) = service();
        let owner = record(2, "owner", DeviceProfile::Owner);
        let stage = |value: &str, base| Op::StageSetting {
            key: "hue".into(),
            value: value.into(),
            base_revision: base,
        };
        assert!(matches!(
            service
                .call(&owner, RequestId(1), stage("42", 0), None)
                .await,
            ServerFrame::Done { .. }
        ));
        assert_eq!(
            service
                .call(&owner, RequestId(2), stage("90", 0), None)
                .await,
            failed(RequestId(2), OpError::Conflict { revision: 1 })
        );
        assert_eq!(service.profile("owner").settings["hue"], "42");
    }

    fn nonce_of(frame: ServerFrame) -> [u8; 32] {
        let ServerFrame::Done { result, .. } = frame else {
            panic!("no challenge: {frame:?}")
        };
        stepup::challenge_nonce(&result).unwrap()
    }

    /// Enrol an attested (test-root) Android key through the service.
    async fn enrol(service: &Service, phone: &DeviceRecord, roots: &TestRoots) -> SigningKey {
        let nonce = nonce_of(
            service
                .call(
                    phone,
                    RequestId::random(),
                    Op::StepUpEnrollChallenge {},
                    None,
                )
                .await,
        );
        let challenge = crate::attest::attestation_challenge(DESKTOP, phone.device, &nonce);
        let (key, evidence) = roots.android_evidence(challenge);
        let frame = service
            .call(
                phone,
                RequestId::random(),
                Op::StepUpEnroll { nonce, evidence },
                None,
            )
            .await;
        let ServerFrame::Done { result, .. } = frame else {
            panic!("enrolment refused: {frame:?}")
        };
        assert_eq!(result["protection"], "android_trusted_environment");
        assert_eq!(result["test_only"], true);
        key
    }

    fn sign(key: &SigningKey, phone: DeviceId, nonce: [u8; 32], digest: [u8; 32]) -> StepUpProof {
        let signature: Signature = key.sign(&stepup::message(DESKTOP, phone, &nonce, &digest));
        StepUpProof {
            nonce,
            signature: signature.to_der().as_bytes().to_vec(),
            assertion: None,
        }
    }

    #[tokio::test]
    async fn enrolment_needs_attested_evidence_for_this_challenge() {
        let (service, _) = service();
        let roots = TestRoots::new(START);
        let owner = record(2, "owner", DeviceProfile::Owner);
        let member = record(3, "ama", DeviceProfile::Member);
        // Members cannot enrol.
        assert_eq!(
            service
                .call(&member, RequestId(1), Op::StepUpEnrollChallenge {}, None)
                .await,
            failed(RequestId(1), OpError::Forbidden)
        );
        // The default policy accepts no evidence, even well-formed.
        let nonce = nonce_of(
            service
                .call(&owner, RequestId(2), Op::StepUpEnrollChallenge {}, None)
                .await,
        );
        let (_, evidence) = roots.android_evidence(crate::attest::attestation_challenge(
            DESKTOP,
            owner.device,
            &nonce,
        ));
        let frame = service
            .call(
                &owner,
                RequestId(3),
                Op::StepUpEnroll {
                    nonce,
                    evidence: evidence.clone(),
                },
                None,
            )
            .await;
        assert!(
            matches!(&frame, ServerFrame::Failed { error: OpError::AttestationRejected { reason }, .. } if reason.contains("not set up")),
            "{frame:?}"
        );
        assert_eq!(service.step_up_state(owner.device), None);
        // Nor can the spent challenge be reused once a policy exists.
        service.set_attestation_policy(roots.policy(START));
        assert_eq!(
            service
                .call(
                    &owner,
                    RequestId(4),
                    Op::StepUpEnroll { nonce, evidence },
                    None
                )
                .await,
            failed(RequestId(4), OpError::StepUpRejected)
        );
        enrol(&service, &owner, &roots).await;
        let state = service.step_up_state(owner.device).unwrap();
        assert_eq!(
            state.protection,
            crate::attest::Protection::AndroidTrustedEnvironment
        );
        assert!(state.test_only);
        assert_eq!(state.granted_until_ms, None);
        // The phone can read its own status.
        let ServerFrame::Done { result, .. } = service
            .call(&owner, RequestId(5), Op::StepUpStatus {}, None)
            .await
        else {
            panic!()
        };
        assert_eq!(result["enrolled"], true);
        assert_eq!(result["granted"], false);
    }

    #[tokio::test]
    async fn failed_replacement_keeps_the_existing_phone_grant() {
        let (service, _) = service();
        let roots = TestRoots::new(START);
        service.set_attestation_policy(roots.policy(START));
        let owner = record(2, "owner", DeviceProfile::Owner);
        let _key = enrol(&service, &owner, &roots).await;
        service
            .grant_sensitive(owner.device, START + 60_000)
            .unwrap();
        assert!(
            service
                .replace_pairing(owner.device, || Err(LinkError::Io("test".into())))
                .is_err()
        );
        let digest = op_digest(&Op::ResetMemory {});
        nonce_of(
            service
                .call(&owner, RequestId(8), Op::StepUpChallenge { digest }, None)
                .await,
        );
    }

    #[tokio::test]
    async fn sensitive_actions_need_enrolment_grant_and_fresh_operation_bound_step_up() {
        let (service, now) = service();
        let roots = TestRoots::new(START);
        service.set_attestation_policy(roots.policy(START));
        let owner = record(2, "owner", DeviceProfile::Owner);
        let member = record(3, "ama", DeviceProfile::Member);
        service.remember("owner", "likes tea");
        let digest = op_digest(&Op::ResetMemory {});
        // Not enrolled.
        assert_eq!(
            service
                .call(&owner, RequestId(1), Op::StepUpChallenge { digest }, None)
                .await,
            failed(RequestId(1), OpError::StepUpNotEnrolled)
        );
        let key = enrol(&service, &owner, &roots).await;
        // Enrolled but no grant: the phone cannot even ask for a challenge.
        assert_eq!(
            service
                .call(&owner, RequestId(2), Op::StepUpChallenge { digest }, None)
                .await,
            failed(RequestId(2), OpError::Forbidden)
        );
        service
            .grant_sensitive(owner.device, START + 60_000)
            .unwrap();
        assert_eq!(
            service
                .call(&owner, RequestId(3), Op::ResetMemory {}, None)
                .await,
            failed(RequestId(3), OpError::NeedsStepUp)
        );
        let challenge = |n| {
            let service = service.clone();
            let owner = owner.clone();
            async move {
                nonce_of(
                    service
                        .call(&owner, RequestId(n), Op::StepUpChallenge { digest }, None)
                        .await,
                )
            }
        };
        // Signed for another operation.
        let nonce = challenge(4).await;
        assert_eq!(
            service
                .call(
                    &owner,
                    RequestId(5),
                    Op::ResetMemory {},
                    Some(sign(&key, owner.device, nonce, [0; 32]))
                )
                .await,
            failed(RequestId(5), OpError::StepUpRejected)
        );
        // Signed with an unenrolled key.
        let nonce = challenge(6).await;
        let other = crate::attest::testing::random_key();
        assert_eq!(
            service
                .call(
                    &owner,
                    RequestId(7),
                    Op::ResetMemory {},
                    Some(sign(&other, owner.device, nonce, digest))
                )
                .await,
            failed(RequestId(7), OpError::StepUpRejected)
        );
        assert_eq!(service.profile("owner").memories.len(), 1);
        let nonce = challenge(8).await;
        let proof = sign(&key, owner.device, nonce, digest);
        assert!(matches!(
            service
                .call(
                    &owner,
                    RequestId(9),
                    Op::ResetMemory {},
                    Some(proof.clone())
                )
                .await,
            ServerFrame::Done { .. }
        ));
        assert!(service.profile("owner").memories.is_empty());
        // Replaying the proof under a new id fails; under the same id the
        // recorded outcome comes back and nothing runs twice.
        service.remember("owner", "likes coffee");
        assert_eq!(
            service
                .call(
                    &owner,
                    RequestId(10),
                    Op::ResetMemory {},
                    Some(proof.clone())
                )
                .await,
            failed(RequestId(10), OpError::StepUpRejected)
        );
        assert!(matches!(
            service
                .call(&owner, RequestId(9), Op::ResetMemory {}, None)
                .await,
            ServerFrame::Done { .. }
        ));
        assert_eq!(service.profile("owner").memories.len(), 1);
        assert_eq!(
            service
                .call(&member, RequestId(11), Op::ResetMemory {}, Some(proof))
                .await,
            failed(RequestId(11), OpError::Forbidden)
        );
        // An expired challenge says so.
        let nonce = challenge(12).await;
        now.fetch_add(stepup::CHALLENGE_TTL_MS, Ordering::SeqCst);
        assert_eq!(
            service
                .call(
                    &owner,
                    RequestId(13),
                    Op::ResetMemory {},
                    Some(sign(&key, owner.device, nonce, digest))
                )
                .await,
            failed(RequestId(13), OpError::StepUpExpired)
        );
        // Re-enrolling ends the grant.
        enrol(&service, &owner, &roots).await;
        assert_eq!(
            service
                .call(&owner, RequestId(14), Op::StepUpChallenge { digest }, None)
                .await,
            failed(RequestId(14), OpError::Forbidden)
        );
        assert_eq!(service.profile("owner").memories.len(), 1);
    }

    #[tokio::test]
    async fn a_request_id_is_bound_to_its_operation_and_refusals_are_not_replayed() {
        let (service, _) = service();
        let roots = TestRoots::new(START);
        service.set_attestation_policy(roots.policy(START));
        let owner = record(2, "owner", DeviceProfile::Owner);
        let id = RequestId(1);
        assert!(matches!(
            service.call(&owner, id, note("milk"), None).await,
            ServerFrame::Done { .. }
        ));
        // Same id, different operation: refused, nothing recorded or run.
        assert!(matches!(
            service.call(&owner, id, note("eggs"), None).await,
            ServerFrame::Failed {
                error: OpError::BadRequest { .. },
                ..
            }
        ));
        assert_eq!(service.profile("owner").notes.len(), 1);
        // NeedsStepUp is not recorded: the same id succeeds once a proof
        // is attached (the natural client flow).
        let key = enrol(&service, &owner, &roots).await;
        service
            .grant_sensitive(owner.device, START + 60_000)
            .unwrap();
        let reset = RequestId(2);
        assert_eq!(
            service.call(&owner, reset, Op::ResetMemory {}, None).await,
            failed(reset, OpError::NeedsStepUp)
        );
        let digest = op_digest(&Op::ResetMemory {});
        let nonce = nonce_of(
            service
                .call(&owner, RequestId(3), Op::StepUpChallenge { digest }, None)
                .await,
        );
        let proof = sign(&key, owner.device, nonce, digest);
        assert!(matches!(
            service
                .call(&owner, reset, Op::ResetMemory {}, Some(proof))
                .await,
            ServerFrame::Done { .. }
        ));
    }

    #[tokio::test]
    async fn notes_are_bounded_and_listing_always_fits_a_frame() {
        let (service, _) = service();
        let owner = record(2, "owner", DeviceProfile::Owner);
        let big = "n".repeat(MAX_NOTE_BYTES);
        for n in 0..MAX_NOTES_PER_PROFILE as u128 {
            service.call(&owner, RequestId(n), note(&big), None).await;
        }
        assert!(matches!(
            service
                .call(&owner, RequestId(9_999), note("one more"), None)
                .await,
            ServerFrame::Failed {
                error: OpError::BadRequest { .. },
                ..
            }
        ));
        let ServerFrame::Done { result, .. } = service
            .call(&owner, RequestId(10_000), Op::ListNotes {}, None)
            .await
        else {
            panic!()
        };
        assert_eq!(result["truncated"], true);
        let frame = serde_json::to_vec(&ServerFrame::Done {
            id: RequestId(0),
            result,
        })
        .unwrap();
        assert!(frame.len() < crate::protocol::MAX_FRAME, "{}", frame.len());
    }

    #[tokio::test]
    async fn recorded_outcomes_are_bounded() {
        let (service, _) = service();
        let owner = record(2, "owner", DeviceProfile::Owner);
        for n in 0..(MAX_RECORDED as u128 + 10) {
            service.call(&owner, RequestId(n), note("x"), None).await;
        }
        let state = service.lock();
        let calls = &state.calls[&owner.device];
        assert_eq!(calls.recorded.len(), MAX_RECORDED);
        assert!(!calls.recorded.contains_key(&RequestId(0)));
    }
}
