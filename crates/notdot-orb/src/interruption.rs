//! Interrupt a spoken reply without repeating the wake phrase.
//!
//! The webview captures the microphone with echo cancellation, which uses
//! notdot's own playback as its reference, and streams 16 kHz audio to the
//! on-device speech detector. Playback holds on speech onset; the utterance
//! it decides whether the reply stops, is replaced or carries on.
use crate::{Shared, call, message, stop_audio};
use serde_json::json;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};

#[wasm_bindgen(inline_js = r#"
let active = null, guarded = false;
const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);
// Avoid changing the system input gain just before native follow-up capture.
const constraints = local => ({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: !local } });
let shared = null, opening = 0;
let closing = 0, releasedAt = -Infinity;
export function inputReleased() {
  return !active && (shared !== null || !closing && performance.now() - releasedAt >= 200);
}
export function releaseProbe(stream) {
  if (stream) for (const track of stream.getTracks()) track.stop();
}
export async function interruptSupport(retain, local) {
  if (local && shared) return "ok";
  try {
    const supported = navigator.mediaDevices?.getSupportedConstraints?.() || {};
    if (!supported.echoCancellation) return 'unsupported: no echoCancellation constraint';
    if (typeof AudioWorkletNode === 'undefined') return 'unsupported: no AudioWorklet';
    let expired = false;
    await bounded('microphone permission', invoke('interrupt_permission', {}), 3000);
    const request = navigator.mediaDevices.getUserMedia(constraints(local));
    request.then(stream => { if (expired) for (const track of stream.getTracks()) track.stop(); }, () => {});
    let stream;
    try { stream = await bounded('microphone check', request, 5000); }
    catch (error) { expired = true; throw error; }
    try {
      const settings = stream.getAudioTracks()[0]?.getSettings?.() || {};
      if (retain && settings.echoCancellation === true) {
        const checked = stream;
        stream = null;
        return checked;
      }
      return settings.echoCancellation === true ? 'ok' : 'unsupported: track reports echoCancellation=' + settings.echoCancellation;
    } finally {
      releaseProbe(stream);
    }
  } catch (error) {
    return 'unsupported: ' + (error && error.name || error);
  }
}
export function interruptGuard(value) { guarded = !!value; }
const bounded = (label, promise, ms) => Promise.race([
  promise,
  new Promise((_, reject) => setTimeout(() => reject(new Error(label + ' timed out')), ms)),
]);
// Keep the AEC reference and device stable. Between consumers, discard
// blocks here instead of forwarding background sound to the native app.
export function closeInput() {
  opening++;
  const input = shared;
  shared = null;
  if (!input) return;
  clearTimeout(input.timer);
  if (active?.shared === input) void teardown(active);
  input.node.port.onmessage = null;
  input.node.disconnect();
  releaseProbe(input.stream);
  void input.context.close().catch(() => {});
}
window.addEventListener('pagehide', closeInput);
export async function openInput() {
  if (shared) return;
  const id = ++opening;
  const stream = await interruptSupport(true, true);
  if (typeof stream === 'string') throw Error('Echo cancellation unavailable. Check microphone access.');
  let context;
  try {
    if (id !== opening) throw Error('Cancelled');
    context = new AudioContext();
    await bounded('audio start', context.resume(), 2000);
    await bounded('worklet', context.audioWorklet.addModule('interrupt-worklet.js'), 3000);
    if (id !== opening) throw Error('Cancelled');
    const source = context.createMediaStreamSource(stream);
    const node = new AudioWorkletNode(context, 'interrupt-16k');
    source.connect(node);
    shared = {stream, source, context, node};
  } catch (error) {
    releaseProbe(stream);
    if (context) void context.close().catch(() => {});
    throw error;
  }
}
export function routeInput(token) {
  const input = shared;
  if (!input) return;
  clearTimeout(input.timer);
  input.timer = setTimeout(closeInput, 180000);
  const port = input.node.port;
  let pending = 0;
  function detach() {
    if (port.onmessage === send) port.onmessage = null;
  }
  async function send({data}) {
    if (pending >= 8) { detach(); return; }
    pending++;
    try {
      if (!await invoke('local_capture_audio', {token, samples:Array.from(data)})) detach();
    } catch (_) { detach(); } // The worker times out a stalled input.
    finally { pending--; }
  }
  port.onmessage = send;
}
// Release one listening attempt. Never touches a newer attempt.
async function teardown(state) {
  state.stopped = true;
  if (active === state) active = null;
  if (state.shared) {
    const port = state.shared.node.port;
    if (port.onmessage === state.handler) port.onmessage = null;
    return;
  }
  if (state.node) { state.node.port.onmessage = null; state.node.disconnect(); }
  if (state.stream) for (const t of state.stream.getTracks()) t.stop();
  closing++;
  try {
    if (state.context && state.context.state !== 'closed') await bounded('audio close', state.context.close(), 2000).catch(() => {});
  } finally {
    closing--;
    releasedAt = performance.now();
  }
}
export async function interruptStart(session, onDetect, checked, prime, local) {
  const previous = active;
  const state = { session, prime, stream: checked, context: null, node: null, busy: 0, stopped: false };
  active = state;
  if (previous) await teardown(previous);
  if (state.stopped || active !== state) return false;
  try {
    if (local && shared) {
      releaseProbe(checked);
      state.shared = shared;
      state.node = shared.node;
    } else {
    if (!state.stream) {
      await bounded('microphone permission', invoke('interrupt_permission', {}), 3000);
      if (state.stopped) return false;
      const request = navigator.mediaDevices.getUserMedia(constraints(local));
      request.then(stream => { if (state.stopped) releaseProbe(stream); }, () => {});
      state.stream = await bounded('microphone', request, 5000);
    }
    if (state.stopped || state.stream.getAudioTracks()[0]?.getSettings?.().echoCancellation !== true) {
      await teardown(state);
      return false;
    }
    state.context = new AudioContext();
    await bounded('audio start', state.context.resume(), 2000);
    await bounded('worklet', state.context.audioWorklet.addModule('interrupt-worklet.js'), 3000);
    if (state.stopped) { await teardown(state); return false; }
    const source = state.context.createMediaStreamSource(state.stream);
    state.node = new AudioWorkletNode(state.context, 'interrupt-16k');
    source.connect(state.node);
    }
  } catch (error) {
    await teardown(state);
    throw error;
  }
  // Serialize native detection. Absorb short scheduling stalls without
  // dropping a consonant or joining two unrelated pieces of speech.
  const pending = [];
  async function drain() {
    state.busy = true;
    try {
      while (!state.stopped && pending.length) {
        const samples = Array.from(pending.shift());
        const heard = await invoke('interrupt_audio', {session, samples, guarded});
        if (state.stopped) return;
        if (heard === 'complete') { await teardown(state); return; }
        if (heard === true && !state.detected) { state.detected = true; onDetect(); }
      }
    } catch (_) { await teardown(state); }
    finally { pending.length = 0; state.busy = false; }
  }
  state.node.port.onmessage = state.handler = ({ data }) => {
    if (state.stopped) return;
    // WebKit may supply zero-filled buffers during a Mac device switch.
    // Discard pre-roll locally until playback begins, even on timeout.
    // If speech was already present during warm-up, wait for a fresh
    // onset. Preserve only levels, never the pre-playback samples. Eight
    // quiet 80 ms blocks avoid rearming between words in the background.
    if (state.prime || state.quietNeeded) {
      let power = 0;
      for (const sample of data) power += sample * sample;
      const rms = Math.sqrt(power / data.length);
      if (state.prime) {
        // Local QA can receive digital silence until output starts. Two
        // complete worklet blocks show the clock is advancing. They are
        // still discarded here, never admitted as an interruption.
        state.blocks = (state.blocks || 0) + 1;
        state.flowing ||= !navigator.userAgent?.includes('Macintosh') || rms > 0 ||
          (local && state.blocks >= 2);
        state.peak = Math.max(state.peak || 0, rms);
      }
      if (rms > .02 || (state.quietNeeded && rms > .006)) state.quietNeeded = 8;
      else if (state.quietNeeded) state.quietNeeded--;
      if (state.prime) return;
      // A much louder new voice can cut in over steady background sound.
      // Otherwise keep the native session alive with silence alone.
      if (rms > state.peak * 3) state.quietNeeded = 0;
      if (state.quietNeeded) data.fill(0);
    }
    if (pending.length >= 4) {
      pending.length = 0;
      void teardown(state);
      return;
    }
    pending.push(data);
    if (!state.busy) void drain();
  };
  return true;
}
export async function interruptStop() {
  if (active) await teardown(active);
}
export function interruptArm() { if (active) active.prime = false; }
export function interruptPriming() { return !!active && !active.flowing; }
export function interruptActive() { return active !== null; }
"#)]
extern "C" {
    #[wasm_bindgen(js_name = openInput)]
    pub fn open_input() -> js_sys::Promise;
    #[wasm_bindgen(js_name = routeInput)]
    pub fn route_input(token: &str);
    #[wasm_bindgen(js_name = closeInput)]
    pub fn close_input();
    #[wasm_bindgen(js_name = interruptSupport)]
    fn interrupt_support(retain: bool, local: bool) -> js_sys::Promise;
    #[wasm_bindgen(js_name = releaseProbe)]
    fn release_probe(stream: &JsValue);
    #[wasm_bindgen(js_name = interruptPriming)]
    pub fn priming() -> bool;
    #[wasm_bindgen(js_name = interruptArm)]
    pub fn arm();
    #[wasm_bindgen(js_name = interruptGuard)]
    fn interrupt_guard(value: bool);
    #[wasm_bindgen(js_name = interruptStart)]
    fn interrupt_start(
        session: &str,
        on_detect: &js_sys::Function,
        checked: JsValue,
        prime: bool,
        local: bool,
    ) -> js_sys::Promise;
    #[wasm_bindgen(js_name = interruptStop)]
    fn interrupt_stop() -> js_sys::Promise;
    #[wasm_bindgen(js_name = inputReleased)]
    pub fn input_released() -> bool;
    #[wasm_bindgen(js_name = interruptActive)]
    fn interrupt_active() -> bool;
}

/// The first reply can hand its already checked track to the worklet.
/// Cancellation, a stale turn or a failed native check drops it here.
#[derive(Default)]
pub struct Probe(JsValue);

impl Drop for Probe {
    fn drop(&mut self) {
        release_probe(&self.0);
    }
}

async fn check_support(view: &Shared, probe: Option<&mut Probe>) -> Result<bool, String> {
    let local = view.borrow().snapshot.settings.voice_provider == "local";
    let result = JsFuture::from(interrupt_support(probe.is_some(), local))
        .await
        .map_err(crate::js_error)?;
    let detail = if let Some(probe) = probe
        && result.is_object()
    {
        probe.0 = result;
        "ok".to_owned()
    } else {
        result.as_string().unwrap_or_default()
    };
    let ok = detail == "ok";
    call(
        "interrupt_support",
        json!({"echoCancellation": ok, "detail": detail}),
    )
    .await?;
    Ok(ok)
}

/// Words of the wake name. A sentence that says them is "guarded": notdot
/// treats a detection then as hearing itself.
fn says_name(text: &str, name: &str) -> bool {
    let words = |t: &str| {
        t.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
    };
    let name = words(name);
    let text = words(text);
    !name.is_empty() && text.windows(name.len()).any(|w| w == name.as_slice())
}

/// Whether interruption listening should run on this tick.
pub fn wanted(view: &Shared) -> bool {
    let v = view.borrow();
    let s = &v.snapshot;
    v.interrupt_supported == Some(true)
        && s.settings.interrupt_enabled
        && !s.settings.microphone_muted
        && s.window_visible
        && s.settings.onboarding_complete
        && v.interrupt_hold.is_none()
        && v.confirmation_listening.is_none()
        && v.update_listening.is_none()
        && !crate::dialog("panel").open()
        && (speaking(&v) || preparing(&v))
}
// Start the device switch during inference. Stay below the native first-packet
// idle lease even for a slow turn. The worklet discards every pre-roll block.
fn preparing(v: &crate::View) -> bool {
    v.speech_worker
        && v.speech_started.is_none()
        && !v.reply_turn.is_empty()
        && v.snapshot.speech.turn == v.reply_turn
        && !v.snapshot.speech.failed
        && v.snapshot.session_pending.is_none()
        && v.snapshot.settings_pending.is_none()
        && v.reply_timing.submitted.is_some_and(|start| {
            let age = crate::conversation_now() - start;
            // Local answers can arrive before the usual half-second head start.
            let start_after = if v.snapshot.settings.voice_provider == "local" {
                0.
            } else {
                500.
            };
            (start_after..12_500.0).contains(&age)
        })
}
/// Only a companion reply owns an interruptible turn. Opening a microphone
/// over a confirmation, receipt or preview can reconfigure the output device
/// mid-clip and would associate the interruption with an unrelated old turn.
fn speaking(v: &crate::View) -> bool {
    v.speech_worker && v.speech_started == Some(v.generation)
}

/// Probe before the first reply starts. Do not change the audio route in the
/// middle of a clip, or compete with the separate approval capture.
pub async fn prepare_reply(view: &Shared) -> Probe {
    let mut probe = Probe::default();
    {
        let mut v = view.borrow_mut();
        let s = &v.snapshot;
        if !s.settings.interrupt_enabled
            || s.settings.microphone_muted
            || !s.window_visible
            || !s.settings.onboarding_complete
            || v.interrupt_supported.is_some()
            || v.interrupt_checking
            || v.confirmation_listening.is_some()
            || v.update_listening.is_some()
            || crate::dialog("panel").open()
        {
            return probe;
        }
        v.interrupt_checking = true;
    }
    let ok = check_support(view, Some(&mut probe)).await.ok();
    let mut v = view.borrow_mut();
    if v.snapshot.settings.interrupt_enabled {
        v.interrupt_supported = ok;
    }
    v.interrupt_checking = false;
    probe
}

/// Start, keep or stop listening to match the current state. Called each tick.
pub fn sync(view: &Shared) {
    sync_checked(view, Probe::default(), false);
}
pub fn sync_checked(view: &Shared, mut probe: Probe, prime: bool) {
    let name = view.borrow().snapshot.settings.name.clone();
    interrupt_guard(says_name(&view.borrow().playing_text, &name));
    let want = wanted(view);
    let prime = prime || preparing(&view.borrow());
    let running = interrupt_active() || view.borrow().interrupt_starting;
    if want && !running {
        let generation = view.borrow().generation;
        view.borrow_mut().interrupt_start_cancelled = false;
        view.borrow_mut().interrupt_starting = true;
        let target = view.clone();
        spawn_local(async move {
            // A quick mute/unmute can cancel a pending getUserMedia request
            // without changing turns. Its late result says nothing about support.
            let stale = || {
                target.borrow().generation != generation
                    || target.borrow().interrupt_start_cancelled
            };
            let started = async {
                if stale() || !wanted(&target) {
                    return Ok(());
                }
                let turn = target.borrow().snapshot.speech.turn.clone();
                let session = call("interrupt_begin", json!({"turn":turn,"prime":prime})).await?;
                let session = session.as_string().ok_or("No session")?;
                if stale() || !wanted(&target) {
                    stop_listening().await;
                    return Ok(());
                }
                let detected = std::rc::Rc::downgrade(&target);
                let on_detect = Closure::<dyn FnMut()>::new(move || {
                    if let Some(view) = detected.upgrade() {
                        hold(&view);
                    }
                });
                let prime = prime && !target.borrow().interrupt_armed;
                let local = target.borrow().snapshot.settings.voice_provider == "local";
                let ok = JsFuture::from(interrupt_start(
                    &session,
                    on_detect.as_ref().unchecked_ref(),
                    std::mem::take(&mut probe.0),
                    prime,
                    local,
                ))
                .await
                .map_err(crate::js_error)?;
                if ok.as_bool() != Some(true) {
                    return Err("Echo cancellation was not available".to_string());
                }
                if stale() || !wanted(&target) {
                    stop_listening().await;
                    return Ok(());
                }
                target.borrow_mut().interrupt_session = Some(session);
                target.borrow_mut().interrupt_callback = Some(on_detect);
                Ok::<(), String>(())
            }
            .await;
            target.borrow_mut().interrupt_starting = false;
            if let Err(error) = started
                && !stale()
                && wanted(&target)
            {
                {
                    let mut v = target.borrow_mut();
                    v.interrupt_failures += 1;
                    v.interrupt_supported = Some(false);
                }
                stop_listening().await;
                render_settings(&target);
                message(
                    "Voice interruption couldn't start. Toggle it off and on in Hands-free settings to retry.",
                );
                web_sys::console::warn_1(&JsValue::from_str(&format!(
                    "Interrupt listening: {error}"
                )));
            }
        });
    } else if !want && running && view.borrow().interrupt_hold.is_none() {
        stop(view);
    }
}
pub fn stop(view: &Shared) {
    view.borrow_mut().interrupt_start_cancelled = true;
    view.borrow_mut().interrupt_session = None;
    spawn_local(stop_listening());
}
pub async fn stop_listening() {
    // JS detaches the active stream synchronously. Revoke its native
    // session before waiting for WebKit to finish closing the old context.
    let closing = JsFuture::from(interrupt_stop());
    let _ = call("interrupt_end", json!({})).await;
    let _ = closing.await;
}

/// Keep listening in step with playback and release abandoned holds.
pub fn tick(view: &Shared, snapshot: &crate::Snapshot) {
    let stalled = {
        let v = view.borrow();
        v.interrupt_hold.is_some_and(|since| {
            let age = js_sys::Date::now() - since;
            age > 15_000.
                || (age > 2_500.
                    && v.interrupt_token.is_none()
                    && v.local_phase != Some("transcribing")
                    && v.capture_token.as_deref() != snapshot.wake["capture_token"].as_str()
                    && snapshot.wake["request_id"].is_null())
        })
    };
    if stalled {
        resume(view, Some("I didn't hear a request, so I'll carry on."));
    }
    if preparing(&view.borrow())
        && view.borrow().interrupt_supported.is_none()
        && !view.borrow().interrupt_checking
        && snapshot.settings.interrupt_enabled
    {
        let target = view.clone();
        let generation = target.borrow().generation;
        spawn_local(async move {
            let probe = prepare_reply(&target).await;
            if target.borrow().generation == generation && wanted(&target) {
                sync_checked(&target, probe, true);
            }
        });
    }
    sync(view);
}
/// The orb's accessible name while interruption listening or a hold is on.
/// Applied after the ordinary labels so it is not overwritten.
pub fn label(view: &Shared, snapshot: &crate::Snapshot) {
    let v = view.borrow();
    let orb = crate::element("orb");
    if v.interrupt_hold.is_some() {
        let _ = orb.set_attribute(
            "aria-label",
            "Listening. Paused my reply. Say your request, or Stop. Escape cancels.",
        );
    } else if v.interrupt_session.is_some() && v.interrupt_armed {
        let _ = orb.set_attribute(
            "aria-label",
            "Speaking. You can interrupt with Stop or a new request. Escape stops.",
        );
    } else if reply_hint(&v, snapshot) {
        let _ = orb.set_attribute("aria-label", REPLY_HINT);
    }
}
/// Shown while a reply plays with voice interruption off.
pub const REPLY_HINT: &str = "Speaking. Escape stops me. To interrupt by voice, turn on Interrupt while notdot speaks in Settings.";
/// Nothing listens during a reply unless interrupting is on; say so instead
/// of letting "Actually…" go unheard. The setting is never turned on here.
/// Not shown where turning it on would not help: echo cancellation is
/// unavailable here, or the microphone is muted.
pub fn reply_hint(v: &crate::View, snapshot: &crate::Snapshot) -> bool {
    let s = &snapshot.settings;
    v.interrupt_hold.is_none()
        && speaking(v)
        && !s.interrupt_enabled
        && !s.microphone_muted
        && s.onboarding_complete
        && v.interrupt_supported != Some(false)
}

/// The wake phrase was heard during a reply: pause playback at once and
/// capture the request after it, exactly like a click.
fn hold(view: &Shared) {
    let Some(session) = view.borrow_mut().interrupt_session.take() else {
        return;
    };
    let token = format!("interrupt-{:.0}", js_sys::Date::now());
    {
        let mut v = view.borrow_mut();
        if let Some(audio) = v.audio.as_ref() {
            let _ = audio.pause();
        }
        v.interrupt_hold = Some(js_sys::Date::now());
        v.interrupt_token = Some(token.clone());
        v.local_phase = Some("listening");
        let _ = v.meter.wake_cue();
    }
    let _ = crate::element("orb").set_attribute(
        "aria-label",
        "Listening. Paused my reply. Say your request, or Stop. Escape cancels.",
    );
    let target = view.clone();
    let generation = target.borrow().generation;
    spawn_local(async move {
        let result = call(
            "interrupt_collect",
            json!({"session":session,"token":token}),
        )
        .await;
        // Escape or a new turn already released the previous stream.
        // An old provider result must not stop the replacement microphone.
        if target.borrow().interrupt_token.as_deref() != Some(token.as_str()) {
            return;
        }
        // Keep the same stream until the complete interruption has arrived.
        // Stop capture before any resumed or replacement reply can play.
        stop_listening().await;
        let current = {
            let v = target.borrow();
            v.generation == generation && v.interrupt_token.as_deref() == Some(token.as_str())
        };
        if !current {
            return;
        }
        match result {
            Ok(value) => match serde_wasm_bindgen::from_value::<serde_json::Value>(value) {
                Ok(result) => outcome(target, &result, &token, generation).await,
                Err(_) => resume(
                    &target,
                    Some("I couldn't hear that clearly, so I'll carry on."),
                ),
            },
            Err(_) => resume(
                &target,
                Some("I couldn't hear that clearly, so I'll carry on."),
            ),
        }
    });
}

/// Carry on with the held reply.
pub fn resume(view: &Shared, line: Option<&str>) {
    let audio = {
        let mut v = view.borrow_mut();
        if v.interrupt_hold.take().is_none() {
            return;
        }
        v.interrupt_token = None;
        if let Some(token) = v.capture_token.take() {
            v.ended_capture = Some(token.clone());
            spawn_local(async move {
                let _ = call("cancel_capture", json!({"token":token})).await;
            });
        }
        v.native_manual = false;
        v.local_phase = None;
        v.audio.clone()
    };
    if let Some(line) = line {
        message(line);
    }
    if let Some(audio) = audio
        && !audio.ended()
        && let Ok(promise) = audio.play()
    {
        spawn_local(async move {
            let _ = JsFuture::from(promise).await;
        });
    }
    // A hold in the gap between sentences kept the next one waiting.
    crate::wake_speech(view);
}

/// Handle the recognised request after the wake phrase. `token` and
/// `generation` identify the hold it belongs to; a result for anything else
/// (an older capture, after Escape or a change of person) is ignored.
pub async fn outcome(view: Shared, result: &serde_json::Value, token: &str, generation: u64) {
    let current = |view: &Shared| {
        let v = view.borrow();
        v.generation == generation && v.interrupt_token.as_deref() == Some(token)
    };
    if !current(&view) {
        return;
    }
    match result["interrupt"].as_str() {
        Some("stop") => {
            view.borrow_mut().interrupt_token = None;
            stop_audio(&view);
            message("Stopped.");
        }
        Some("request") => {
            let text = result["text"].as_str().unwrap_or_default().to_owned();
            view.borrow_mut().interrupt_token = None;
            // Cancel the held reply through the normal path: queued sentences,
            // synthesis, the model turn and follow-up timers stop together.
            stop_audio(&view);
            // The request belongs to this cancellation. Escape, a change of
            // person or another request while waiting revokes it.
            let after = view.borrow().generation;
            let still = |view: &Shared| view.borrow().generation == after;
            for _ in 0..50 {
                let busy = call("snapshot", json!({}))
                    .await
                    .ok()
                    .and_then(|v| serde_wasm_bindgen::from_value::<serde_json::Value>(v).ok())
                    .is_none_or(|s| !s["active_turn"].is_null() || s["phase"] == "thinking");
                if !still(&view) {
                    return;
                }
                if !busy {
                    break;
                }
                let _ = crate::speech_delay(100).await;
                if !still(&view) {
                    return;
                }
            }
            if !still(&view) {
                return;
            }
            view.borrow_mut().capture_token = Some(token.to_owned());
            if let Err(error) = crate::submit_transcript(view.clone(), text, after).await
                && still(&view)
            {
                message(error);
            }
        }
        _ => resume(&view, result["line"].as_str()),
    }
}

/// Explain the optional echo-cancelled interruption control.
pub fn render_settings(view: &Shared) {
    let status = match view.borrow().interrupt_supported {
        Some(false) => {
            "This computer's echo cancellation isn't available, so interrupting stays off."
        }
        Some(true) => {
            "Say Stop, Actually, or a new request while notdot speaks. No wake phrase needed."
        }
        None => "Checks this computer's echo cancellation when enabled.",
    };
    crate::element("interrupt-status").set_text_content(Some(status));
}
pub fn install(view: &Shared) {
    {
        let id = "interrupt-enabled";
        let target = view.clone();
        crate::on(crate::element(id).as_ref(), "change", move |_| {
            // An explicit user toggle is a retry, never a polling loop.
            if crate::input("interrupt-enabled").checked() {
                target.borrow_mut().interrupt_supported = None;
            }
            render_settings(&target);
            if crate::input("interrupt-enabled").checked()
                && target.borrow().interrupt_supported.is_none()
                && !target.borrow().interrupt_checking
            {
                target.borrow_mut().interrupt_checking = true;
                let checked = target.clone();
                spawn_local(async move {
                    let ok = check_support(&checked, None).await.ok();
                    {
                        let mut v = checked.borrow_mut();
                        v.interrupt_supported = ok;
                        v.interrupt_checking = false;
                    }
                    if ok != Some(true) {
                        crate::input("interrupt-enabled").set_checked(false);
                    }
                    render_settings(&checked);
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sentences_that_say_the_name_are_guarded() {
        assert!(super::says_name("Hey Ava, here is the forecast.", "Ava"));
        assert!(super::says_name("I'm notdot.", "notdot"));
        assert!(!super::says_name("Avalanche warnings are in place.", "Ava"));
        assert!(!super::says_name("Anything else?", "Ava"));
    }
}
