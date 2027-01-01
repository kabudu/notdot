#![forbid(unsafe_code)]
mod audio_meter;
mod conversation;
#[cfg(all(debug_assertions, target_arch = "wasm32"))]
mod cue_acceptance;
mod interaction;
mod interruption;
mod notes_panel;
mod onboarding;
mod orb_renderer;
mod settings_navigation;
mod shader_renderer;
mod speakers;
mod speech_onset;
mod speech_pipeline;
mod speech_queue;
mod speech_stream;
mod update_panel;
mod visual_state;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{cell::RefCell, f64::consts::TAU, rc::Rc};
use wasm_bindgen::{JsCast, prelude::*};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    CanvasRenderingContext2d as Context, Event, HtmlCanvasElement, HtmlDialogElement,
    HtmlInputElement,
};
#[wasm_bindgen(inline_js = r#"
// Numeric media diagnostics only. Never attach a Web Audio node to the
// output: doing so changes WebKit's playback path. No samples or URLs.
const clocks = new WeakMap();
let playback = {clips:0, waits:0, stalls:0, pauses:0, errors:0, maxLagMs:0, maxGapMs:0};
export function watchClip(audio) {
    playback.clips++;
    if (clocks.has(audio)) return;
    const state = {last:null, ended:null};
    clocks.set(audio, state);
    const reset = () => { state.last = null; };
    audio.addEventListener('playing', () => {
        const now = performance.now();
        if (state.ended !== null && now - state.ended < 2000)
            playback.maxGapMs = Math.max(playback.maxGapMs, Math.round(now - state.ended));
        state.ended = null;
        state.last = [now, audio.currentTime];
    });
    audio.addEventListener('timeupdate', () => {
        if (!state.last || audio.paused || audio.seeking) return;
        const now = performance.now();
        const lag = now - state.last[0] - (audio.currentTime - state.last[1])*1000;
        if (Number.isFinite(lag) && lag > 80)
            playback.maxLagMs = Math.max(playback.maxLagMs, Math.round(lag));
        state.last = [now, audio.currentTime];
    });
    audio.addEventListener('waiting', () => { if (state.last) playback.waits++; reset(); });
    audio.addEventListener('stalled', () => { playback.stalls++; });
    audio.addEventListener('error', () => { playback.errors++; reset(); });
    audio.addEventListener('pause', () => { if (!audio.ended && state.last) playback.pauses++; reset(); });
    audio.addEventListener('ended', () => { state.ended = performance.now(); reset(); });
    audio.addEventListener('emptied', reset);
}
export function playbackStats() { return {...playback}; }
let openingTick;
export function listenOpening(f){
  openingTick = () => f(true);
  return window.__TAURI__.event.listen('reply-opening', openingTick);
}
export function retryOpening(){ if (openingTick) queueMicrotask(openingTick); }
export function listenCapture(f){return window.__TAURI__.event.listen('voice-capture',e=>f(e.payload))}
export function invoke(c,a){return window.__TAURI__.core.invoke(c,a)}
export function drag(){return window.__TAURI__.window.getCurrentWindow().startDragging()}
export function installOrbControls(){
const orb=document.getElementById('orb');
const closeOutside=e=>{
 const popup=document.getElementById('voice-popup'),toggle=document.getElementById('voice-toggle');
 if(popup&&!popup.hidden&&toggle&&!popup.contains(e.target)&&!toggle.contains(e.target)){
   popup.hidden=true;toggle.setAttribute('aria-expanded','false');
 }
};
document.addEventListener('focusin',closeOutside);
document.addEventListener('pointerdown',closeOutside);
const notify=()=>window.__TAURI__.event.emitTo('orb-input','orb-visual-state',{
    mode:orb.dataset.state||'idle',label:orb.getAttribute('aria-label'),help:orb.title,status:document.getElementById('orb-status')?.textContent||'',pressed:orb.getAttribute('aria-pressed')
}).catch(()=>{});
new MutationObserver(notify).observe(document.getElementById('orb-status'),{childList:true,characterData:true,subtree:true});
new MutationObserver(notify).observe(orb,{attributes:true,attributeFilter:['data-state','title','aria-pressed','aria-label']});
return window.__TAURI__.event.listen('orb-control',e=>{
    const c=document.getElementById('orb'),p=e.payload;
    if(!c||!p||typeof p!=='object')return;
    if(p.action==='state'){notify();}
    else if(p.action==='click'){
        c.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true}));
        c.dispatchEvent(new MouseEvent('mousedown',{bubbles:true,clientX:1,clientY:1,button:0}));
        c.dispatchEvent(new MouseEvent('click',{bubbles:true,clientX:1,clientY:1,button:0}));
    }else if(p.action==='settings')c.dispatchEvent(new MouseEvent('contextmenu',{bubbles:true,cancelable:true}));
    else if(p.action==='key'){c.focus();c.dispatchEvent(new KeyboardEvent('keydown',{bubbles:true,cancelable:true,key:p.key,metaKey:p.meta,ctrlKey:p.ctrl,repeat:p.repeat}));}
    else if(p.action==='focus')c.focus();
    else if(p.action==='blur')c.blur();
})}
let resizeQueue=Promise.resolve();
export function resize(w,h){
    const next=resizeQueue.catch(()=>{}).then(()=>resizeWindow(w,h));
    resizeQueue=next;
    return next;
}
async function resizeWindow(w,h){
    const api=window.__TAURI__, win=api.window.getCurrentWindow();
    await api.core.invoke('orb_input_mode',{collapsed:false}).catch(()=>{});
    const monitor=await api.window.currentMonitor();
    if(!monitor){
        await win.setSize(new api.dpi.LogicalSize(Math.min(w,screen.availWidth-32),Math.min(h,screen.availHeight-64)));
        await api.core.invoke('orb_input_mode',{collapsed:w===360&&h===360}).catch(()=>{});
        return;
    }
    const area=monitor.workArea, margin=Math.round(16*monitor.scaleFactor);
    await win.setSize(new api.dpi.PhysicalSize(
        Math.max(1,Math.min(Math.round(w*monitor.scaleFactor),area.size.width-2*margin)),
        Math.max(1,Math.min(Math.round(h*monitor.scaleFactor),area.size.height-2*margin))));
    const [position,size]=await Promise.all([win.outerPosition(),win.outerSize()]);
    const x=Math.max(area.position.x+margin,Math.min(position.x,area.position.x+area.size.width-size.width-margin));
    const y=Math.max(area.position.y+margin,Math.min(position.y,area.position.y+area.size.height-size.height-margin));
    if(x!==position.x || y!==position.y) await win.setPosition(new api.dpi.PhysicalPosition(x,y));
    await api.core.invoke('orb_input_mode',{collapsed:w===360&&h===360}).catch(()=>{});
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name=watchClip)]
    fn watch_clip(audio: &web_sys::HtmlAudioElement);
    #[wasm_bindgen(js_name=playbackStats)]
    fn playback_stats() -> JsValue;
    fn invoke(c: &str, a: JsValue) -> js_sys::Promise;
    #[wasm_bindgen(js_name=retryOpening)]
    fn retry_opening();
    #[wasm_bindgen(js_name=listenOpening)]
    fn listen_opening(f: &js_sys::Function) -> js_sys::Promise;
    #[wasm_bindgen(js_name=listenCapture)]
    fn listen_capture(f: &js_sys::Function) -> js_sys::Promise;
    #[wasm_bindgen(js_name=installOrbControls)]
    fn install_orb_controls() -> js_sys::Promise;
    fn drag() -> js_sys::Promise;
    fn resize(w: f64, h: f64) -> js_sys::Promise;
}
fn default_followup_seconds() -> u32 {
    8
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct Settings {
    name: String,
    model: String,
    effort: String,
    hue: u16,
    voice_id: String,
    voice_provider: String,
    speech_language: String,
    stt_provider: String,
    #[serde(default)]
    codex_voice: bool,
    voice_name: String,
    memory_enabled: bool,
    #[serde(default)]
    conversation_history: bool,
    #[serde(default)]
    history_days: u16,
    #[serde(default)]
    session_control: String,
    #[serde(default)]
    task_notifications: bool,
    initiative: Value,
    onboarding_complete: bool,
    thread_id: Option<String>,
    startup: String,
    open_desktop: bool,
    automatic_updates: bool,
    #[serde(default)]
    followup_enabled: bool,
    #[serde(default = "default_followup_seconds")]
    followup_seconds: u32,
    wake_enabled: bool,
    wake_name_only: bool,
    #[serde(default)]
    interrupt_enabled: bool,
    microphone_muted: bool,
    #[serde(default)]
    live_web_search: bool,
    #[serde(default)]
    browser_use: bool,
    #[serde(default)]
    computer_use: bool,
}
#[derive(Clone, Default, Deserialize)]
struct Snapshot {
    #[serde(default)]
    connected_mode: bool,
    #[serde(default)]
    setup_required: bool,
    #[serde(default)]
    profile_id: String,
    settings: Settings,
    #[serde(default)]
    session_pending: Option<String>,
    #[serde(default)]
    settings_pending: Option<String>,
    phase: String,
    reply: String,
    #[serde(default)]
    speech: SpeechText,
    request_id: Option<String>,
    error: Option<String>,
    key_configured: bool,
    key_checking: bool,
    key_authorized: bool,
    stt_ready: bool,
    #[serde(default)]
    codex_voice_status: Option<String>,
    window_visible: bool,
    version: String,
    desktop_launch_supported: bool,
    #[serde(default)]
    host_controls: HostControls,
    #[serde(default)]
    host_confirmation: Option<HostConfirmation>,
    updates: UpdateStatus,
    quota: Value,
    wake: Value,
    learning: Value,
    initiative: Value,
}
/// Readiness of notdot's own browser and desktop control.
#[derive(Clone, Default, Deserialize, PartialEq)]
struct HostControls {
    #[serde(default)]
    browser: HostStatus,
    #[serde(default)]
    desktop: HostStatus,
}
#[derive(Clone, Default, Deserialize, PartialEq)]
struct HostStatus {
    #[serde(default)]
    state: String,
    #[serde(default)]
    detail: String,
}
#[derive(Clone, Default, Deserialize, PartialEq)]
struct HostConfirmation {
    id: String,
    message: String,
    #[serde(default)]
    timeout_ms: u64,
}
#[derive(Clone, Default, Deserialize)]
struct SpeechText {
    turn: String,
    text: String,
    done: bool,
    failed: bool,
}
#[derive(Clone, Default, Deserialize)]
struct UpdateStatus {
    phase: String,
    version: Option<String>,
    message: String,
    received: u64,
    total: Option<u64>,
    prompt: bool,
}
#[derive(Clone, Deserialize)]
struct VoiceChoice {
    id: String,
    name: String,
    description: String,
}
#[derive(Deserialize)]
struct VoicePage {
    voices: Vec<VoiceChoice>,
    next_cursor: Option<String>,
}
#[derive(Deserialize)]
struct EncodedAudio {
    data: String,
    mime: String,
}
/// Monotonic boundaries for the first spoken sentence only. Later requests
/// can complete out of order while the first sentence is playing.
#[derive(Default)]
struct ReplyTiming {
    submitted: Option<f64>,
    accepted: Option<f64>,
    synthesis: Option<f64>,
    received: Option<f64>,
    prepared: Option<f64>,
    play_requested: Option<f64>,
    playing: Option<f64>,
}

impl ReplyTiming {
    fn report(&self) -> Value {
        let elapsed = |start: Option<f64>, end: Option<f64>| {
            start.zip(end).map(|(a, b)| (b - a).round() as u64)
        };
        json!({
            "submit_ms": elapsed(self.submitted, self.accepted),
            "accepted_to_synthesis_ms": elapsed(self.accepted, self.synthesis),
            "answer_ms": elapsed(self.submitted, self.synthesis),
            "synthesis_ms": elapsed(self.synthesis, self.received),
            "clip_setup_ms": elapsed(self.received, self.prepared),
            "interrupt_setup_ms": elapsed(self.prepared, self.play_requested),
            "player_ms": elapsed(self.play_requested, self.playing),
            "playback_startup_ms": elapsed(self.received, self.playing)
        })
    }
}

#[derive(Default)]
struct View {
    reply_timing: ReplyTiming,
    snapshot: Snapshot,
    conversation: conversation::Conversation,
    recording: Option<web_sys::MediaRecorder>,
    stream: Option<web_sys::MediaStream>,
    audio: Option<web_sys::HtmlAudioElement>,
    audio_url: Option<String>,
    voice_pending: bool,
    speech_end: Option<interaction::SpeechEnd>,
    discard_capture: bool,
    reply_turn: String,
    request_id: Option<String>,
    speech_queue: speech_queue::SpeechQueue,
    /// Synthesized sentences (blob URL, text) waiting to play, in order.
    speech_pipeline: speech_pipeline::Pipeline<(String, String)>,
    /// Identifies the speech loop that owns `speech_pipeline`. A follow-up
    /// reply can share a generation, so synthesis results are matched to the
    /// loop that requested them, not only to the generation.
    speech_stream: u64,
    /// A synthesis failure for the current reply, reported by its request.
    speech_error: Option<String>,
    /// Wakes the speech loop early: a clip ended or a synthesis finished.
    speech_wake: Option<js_sys::Function>,
    /// The generation whose reply has started speaking. Interruption listening
    /// spans the whole reply from here, including gaps between sentences.
    speech_started: Option<u64>,
    /// `ended` handler of the playback element; wakes the speech loop.
    audio_ended: Option<Closure<dyn FnMut()>>,
    speech_worker: bool,
    polling: bool,
    opening_pending: bool,
    native_manual: bool,
    capture_token: Option<String>,
    /// The capture this window just ended. The native status can report it as
    /// capturing for one more poll; that stale report must not show as listening.
    ended_capture: Option<String>,
    last_capture_cue: String,
    capture_feedback_events: u64,
    followup_capture: Option<String>,
    goodbye_events: u64,
    last_poll_at: f64,
    generation: u64,
    frame_clock: visual_state::FrameClock,
    orb_motion: visual_state::OrbMotion,
    task_motion: visual_state::TaskMotion,
    speech_energy: f64,
    listening_cue: visual_state::ListeningCue,
    keyboard_navigation: bool,
    local_phase: Option<&'static str>,
    voices: Vec<VoiceChoice>,
    next_cursor: Option<String>,
    catalog_generation: u64,
    models: Vec<Value>,
    model_refreshing: bool,
    model_refresh_at: f64,
    preview_hue: Option<u16>,
    initialized: bool,
    meter: audio_meter::Meter,
    last_mode: visual_state::Mode,
    last_task_cue: String,
    last_task_description: String,
    setup_prompted: bool,
    last_wake_enabled: bool,
    last_wake_status: String,
    last_report: f64,
    frames: u64,
    peak_speaking_rms: f64,
    update_announced: Option<String>,
    update_listening: Option<String>,
    confirmation_listening: Option<String>,
    consent_heard_voice: bool,
    quota_display: Option<Value>,
    quota_retry_at: f64,
    consent_silence: Option<f64>,
    /// Playback held after the wake phrase was heard during a reply.
    interrupt_hold: Option<f64>,
    /// The capture token of the current hold; results for others are ignored.
    interrupt_token: Option<String>,
    interrupt_session: Option<String>,
    interrupt_callback: Option<Closure<dyn FnMut()>>,
    interrupt_starting: bool,
    interrupt_start_cancelled: bool,
    interrupt_armed: bool,
    /// This webview's echo cancellation, checked once per session.
    interrupt_supported: Option<bool>,
    interrupt_checking: bool,
    interrupt_failures: u32,
    /// The sentence being spoken, for the wake-name guard.
    playing_text: String,
}
type Shared = Rc<RefCell<View>>;
fn window() -> web_sys::Window {
    web_sys::window().expect("WASM requires a browser window")
}
fn document() -> web_sys::Document {
    window().document().expect("notdot document exists")
}
fn show_stt_fields() {
    if !element("connected-voice").has_attribute("hidden") {
        return;
    }
    let codex = input("codex-voice").checked();
    element("recognition-label").set_text_content(Some(if codex {
        "Backup speech recognition"
    } else {
        "Speech recognition"
    }));
    if codex {
        let _ = element("codex-fallback").remove_attribute("hidden");
    } else {
        let _ = element("codex-fallback").set_attribute("hidden", "");
    }
    if select("stt-provider").value() == "deepgram" {
        let _ = element("deepgram-settings").remove_attribute("hidden");
    } else {
        let _ = element("deepgram-settings").set_attribute("hidden", "");
    }
}
fn element(id: &str) -> web_sys::Element {
    document()
        .get_element_by_id(id)
        .expect("notdot bundled UI element exists")
}
fn input(id: &str) -> HtmlInputElement {
    element(id).unchecked_into()
}
fn dialog(id: &str) -> HtmlDialogElement {
    element(id).unchecked_into()
}
/// About or the update panel covers the orb; speech and prompts wait for it.
fn overlay_open() -> bool {
    dialog("about").open() || update_panel::is_open()
}
fn select(id: &str) -> web_sys::HtmlSelectElement {
    element(id).unchecked_into()
}
fn apply_theme(hue: u16) {
    if let Some(root) = document().document_element() {
        let _ = root.set_attribute("style", &format!("--hue:{hue}"));
    }
}
fn close_voice_picker() {
    let _ = element("voice-popup").set_attribute("hidden", "");
    let _ = element("voice-toggle").set_attribute("aria-expanded", "false");
}
fn render_voice_options(view: &Shared, chosen: &str, saved_name: &str) {
    let dropdown = element("voice");
    dropdown.set_text_content(None);
    let empty = document().create_element("option").expect("voice option");
    let _ = empty.set_attribute("value", "");
    empty.set_text_content(Some("Choose a voice"));
    let _ = dropdown.append_child(&empty);
    let state = view.borrow();
    if !chosen.is_empty() && !state.voices.iter().any(|v| v.id == chosen) {
        let option = document().create_element("option").expect("saved voice");
        let _ = option.set_attribute("value", chosen);
        option.set_text_content(Some(if saved_name.is_empty() {
            "Saved voice"
        } else {
            saved_name
        }));
        let _ = dropdown.append_child(&option);
    }
    for voice in &state.voices {
        let option = document().create_element("option").expect("voice option");
        let _ = option.set_attribute("value", &voice.id);
        option.set_text_content(Some(&voice.name));
        let _ = dropdown.append_child(&option);
    }
    select("voice").set_value(chosen);
    let name = state
        .voices
        .iter()
        .find(|v| v.id == chosen)
        .map(|v| v.name.as_str())
        .unwrap_or(saved_name);
    element("voice-value").set_text_content(Some(if chosen.is_empty() {
        "Choose a voice"
    } else if name.is_empty() {
        "Saved voice"
    } else {
        name
    }));
    let _ = element("preview-voice").toggle_attribute_with_force("disabled", chosen.is_empty());
    let results = element("voice-results");
    results.set_text_content(None);
    for voice in &state.voices {
        let button = document().create_element("button").expect("voice choice");
        let _ = button.set_attribute("type", "button");
        let _ = button.set_attribute(
            "aria-pressed",
            if voice.id == chosen { "true" } else { "false" },
        );
        button.set_text_content(Some(&voice.name));
        let _ = button.set_attribute("data-voice-id", &voice.id);
        let _ = button.set_attribute("data-description", &voice.description);
        let _ = results.append_child(&button);
    }
}
async fn load_catalog(view: Shared, append: bool) -> Result<(), String> {
    let provider = select("provider").value();
    let key = input("key").value();
    if !key.is_empty() {
        call("save_voice_key", json!({"provider":provider,"key":key})).await?;
        input("key").set_value("");
        view.borrow_mut().snapshot.key_configured = true;
        input("key").set_placeholder("Key saved · leave blank to keep");
    }
    let search = input("voice-search").value();
    let cursor = if append {
        view.borrow().next_cursor.clone()
    } else {
        None
    };
    let generation = {
        let mut v = view.borrow_mut();
        v.catalog_generation += 1;
        v.catalog_generation
    };
    element("voice-info").set_text_content(Some("Loading voices…"));
    let result = call(
        "voice_catalog",
        json!({"provider":provider,"search":search,"cursor":cursor}),
    )
    .await;
    if view.borrow().catalog_generation != generation {
        return Ok(());
    }
    let page: VoicePage = match result
        .and_then(|value| serde_wasm_bindgen::from_value(value).map_err(|error| error.to_string()))
    {
        Ok(page) => page,
        Err(error) => {
            element("voice-info")
                .set_text_content(Some(&format!("Could not load voices: {error}")));
            return Err(error);
        }
    };
    let chosen = select("voice").value();
    let saved_name = element("voice-value").text_content().unwrap_or_default();
    let has_more = page.next_cursor.is_some()
        && (!append || view.borrow().voices.len() + page.voices.len() <= 1000);
    if search.is_empty() {
        if page.voices.len() > 5 || has_more {
            let _ = element("voice-search-label").remove_attribute("hidden");
        } else {
            let _ = element("voice-search-label").set_attribute("hidden", "");
        }
    }
    {
        let mut v = view.borrow_mut();
        if !append {
            v.voices.clear();
        }
        for voice in page.voices {
            if !v.voices.iter().any(|v| v.id == voice.id) && v.voices.len() < 1000 {
                v.voices.push(voice);
            }
        }
        v.next_cursor = if has_more { page.next_cursor } else { None };
    }
    render_voice_options(&view, &chosen, &saved_name);
    if has_more {
        let _ = element("more-voices").remove_attribute("hidden");
    } else {
        let _ = element("more-voices").set_attribute("hidden", "");
    }
    element("voice-info").set_text_content(Some(if view.borrow().voices.is_empty() {
        "No matching voices"
    } else {
        "Choose a voice, then preview it."
    }));
    Ok(())
}
fn usage_time(value: &Value) -> String {
    value
        .as_f64()
        .map(|t| {
            js_sys::Date::new(&JsValue::from_f64(t * 1000.))
                .to_locale_string("default", &JsValue::UNDEFINED)
                .as_string()
                .unwrap_or_default()
        })
        .unwrap_or_else(|| "not reported".into())
}
fn usage_text(parent: &web_sys::Element, tag: &str, class: &str, text: &str) -> web_sys::Element {
    let node = document().create_element(tag).expect("usage element");
    node.set_class_name(class);
    node.set_text_content(Some(text));
    let _ = parent.append_child(&node);
    node
}
fn credit_count(value: u64) -> String {
    let digits = value.to_string();
    let mut output = String::with_capacity(digits.len() + 6);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            output.push(',');
        }
        output.push(ch);
    }
    output
}
fn usage_date(value: &Value) -> String {
    value
        .as_u64()
        .filter(|n| *n > 0)
        .map(|n| {
            let options = json!({"day":"numeric", "month":"short"})
                .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
                .unwrap_or(JsValue::UNDEFINED);
            js_sys::Date::new(&JsValue::from_f64(n as f64 * 1000.))
                .to_locale_date_string("en-GB", &options)
                .into()
        })
        .unwrap_or_else(|| "Not reported".into())
}
fn render_usage(quota: &Value) {
    let expanded = document()
        .get_element_by_id("usage-more")
        .is_some_and(|e| e.has_attribute("open"));
    let area = element("usage-details");
    area.set_text_content(None);
    if let Some(card) = element("usage-title")
        .parent_element()
        .and_then(|e| e.parent_element())
    {
        let _ = card.set_attribute("data-level", quota["level"].as_str().unwrap_or("normal"));
    }
    let overview = quota["report"]["meters"]
        .as_array()
        .and_then(|m| m.first())
        .and_then(|m| {
            let used = m["used"].as_u64()?;
            let limit = m["limit"].as_u64()?;
            (limit > 0).then(|| {
                format!(
                    "{:.1}% used{}",
                    used as f64 / limit as f64 * 100.,
                    if quota["stale"] == true {
                        " · last known"
                    } else {
                        ""
                    }
                )
            })
        })
        .unwrap_or_else(|| "Not checked yet".into());
    element("usage-overview").set_text_content(Some(&overview));
    let stale = quota["availability"] != "available" || quota["stale"] == true;
    let has_report = quota["report"]["meters"]
        .as_array()
        .is_some_and(|m| !m.is_empty());
    if stale {
        usage_text(
            &area,
            "p",
            "usage-notice",
            if has_report {
                "Last known balance · unable to refresh"
            } else {
                quota["message"]
                    .as_str()
                    .unwrap_or("Usage has not been checked yet.")
            },
        );
    }
    let more = document().create_element("details").expect("usage details");
    more.set_id("usage-more");
    if expanded {
        let _ = more.set_attribute("open", "");
    }
    usage_text(&more, "summary", "", "Details");
    if let Some(meters) = quota["report"]["meters"].as_array() {
        for meter in meters {
            let used = meter["used"].as_u64().unwrap_or(0);
            let limit = meter["limit"].as_u64().unwrap_or(0);
            let label = meter["label"].as_str().unwrap_or("Voice allowance");
            let unit = match meter["unit"].as_str().unwrap_or("units") {
                "provider credits" | "provider credits (legacy character fields)" => "credits",
                unit => unit,
            };
            if limit > 0 {
                let percent = used as f64 / limit as f64 * 100.;
                let summary = usage_text(&area, "div", "usage-main", "");
                let used_block = usage_text(&summary, "div", "usage-number", "");
                usage_text(&used_block, "strong", "", &format!("{percent:.1}%"));
                usage_text(&used_block, "span", "", "used");
                let left_block = usage_text(&summary, "div", "usage-number usage-left", "");
                usage_text(
                    &left_block,
                    "strong",
                    "",
                    &credit_count(limit.saturating_sub(used)),
                );
                usage_text(&left_block, "span", "", &format!("{unit} left"));
                let bar = document()
                    .create_element("progress")
                    .expect("usage progress");
                let _ = bar.set_attribute("max", "100");
                let _ = bar.set_attribute("value", &percent.min(100.).to_string());
                let _ = bar.set_attribute("aria-label", label);
                let _ = bar.set_attribute(
                    "aria-valuetext",
                    &format!(
                        "{percent:.1}% used; {} of {} {unit}",
                        credit_count(used),
                        credit_count(limit)
                    ),
                );
                let _ = area.append_child(&bar);
                usage_text(
                    &area,
                    "p",
                    "usage-total",
                    &format!("{} of {} {unit}", credit_count(used), credit_count(limit)),
                );
            } else {
                usage_text(
                    &area,
                    "p",
                    "usage-notice",
                    &format!(
                        "{} {unit} used. Allowance not reported.",
                        credit_count(used)
                    ),
                );
            }
            usage_text(
                &area,
                "p",
                "usage-reset",
                &format!("Resets {}", usage_date(&meter["reset_unix"])),
            );
            let billing = match meter["overage"].as_str() {
                Some("enabled") => {
                    "Your provider allows extra billed usage. notdot will not change this setting."
                }
                Some("disabled") => "Extra usage billing is off.",
                _ => "Extra usage billing: not reported.",
            };
            usage_text(&more, "p", "", billing);
            usage_text(
                &more,
                "p",
                "",
                &format!("Full reset time: {}", usage_time(&meter["reset_unix"])),
            );
        }
        if let Some(note) = quota["report"]["note"].as_str() {
            usage_text(&more, "p", "", note);
        }
    }
    if stale && has_report {
        usage_text(
            &more,
            "p",
            "",
            quota["message"]
                .as_str()
                .unwrap_or("Balance may be out of date."),
        );
        usage_text(
            &more,
            "p",
            "",
            &format!(
                "Last successful check: {}",
                usage_time(&quota["last_success"])
            ),
        );
    }
    if let Some(fault) = quota["fault"]["message"].as_str() {
        usage_text(&more, "p", "", &format!("Last voice error: {fault}"));
    }
    usage_text(
        &area,
        "p",
        "usage-checked",
        &format!("Checked {}", usage_time(&quota["last_checked"])),
    );
    let _ = area.append_child(&more);
}
fn message(error: impl AsRef<str>) {
    element("error").set_text_content(Some(error.as_ref()));
    if let Some(reply) = document().get_element_by_id("reply") {
        reply.set_text_content(Some(error.as_ref()));
    }
}
/// Text for a rejected call: the string itself, or an Error's message.
/// Never a debug dump or stack trace, which would end up on screen.
fn js_error(v: JsValue) -> String {
    if let Some(text) = v.as_string() {
        return text;
    }
    v.dyn_ref::<js_sys::Error>()
        .map(|e| String::from(e.message()))
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| "Something went wrong. Please try again.".to_owned())
}
async fn call(command: &str, args: Value) -> Result<JsValue, String> {
    let args = args
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|e| e.to_string())?;
    JsFuture::from(invoke(command, args))
        .await
        .map_err(js_error)
}
fn on(target: &web_sys::EventTarget, event: &str, f: impl FnMut(Event) + 'static) {
    let c = Closure::<dyn FnMut(Event)>::new(f);
    target
        .add_event_listener_with_callback(event, c.as_ref().unchecked_ref())
        .expect("event registration");
    c.forget();
}
fn render_followup_settings() {
    let enabled = input("followup-enabled").checked();
    let _ = element("followup-window").toggle_attribute_with_force("hidden", !enabled);
    let seconds = input("followup-seconds").value();
    element("followup-seconds-label")
        .set_text_content(Some(&format!("Wait up to {seconds} seconds")));
    let _ =
        element("followup-seconds").set_attribute("aria-valuetext", &format!("{seconds} seconds"));
}
fn render_session_mode() {
    let label = if input("session-direct").checked() {
        "Send when asked"
    } else if input("session-confirm").checked() {
        "Confirm before sending"
    } else {
        "Read only"
    };
    element("session-mode-label").set_text_content(Some(label));
}
fn render_wake_phrase() {
    let name = input("name").value();
    let phrase = if select("wake-phrase").value() == "name" {
        name.trim().to_owned()
    } else {
        format!("Hey {}", name.trim())
    };
    element("wake-phrase-preview").set_text_content(Some(&format!("Say “{phrase}”, then speak after the orb lights up. Name-only phrases may trigger accidentally.")));
}
fn wake_hint(snapshot: &Snapshot) -> &str {
    if snapshot.settings.microphone_muted {
        "Microphone muted. Open Settings to turn it on."
    } else if snapshot.key_checking {
        "Wake listening is paused while saved key access is checked."
    } else if !snapshot.key_configured {
        "Wake listening is paused. Open Settings → Voice to allow saved key access or add a key."
    } else if snapshot.settings.voice_id.is_empty() {
        "Wake listening is paused. Choose a voice in Settings."
    } else {
        snapshot.wake["message"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("Preparing wake listening…")
    }
}
fn conversation_now() -> f64 {
    window()
        .performance()
        .expect("browser performance clock")
        .now()
}
fn reflect_manual_capture_ready(view: &mut View, wake: &Value) -> bool {
    if !matches!(wake["phase"].as_str(), Some("capturing" | "ready"))
        || wake["manual"] != true
        || !view.native_manual
        || wake["capture_token"].as_str() != view.capture_token.as_deref()
    {
        return false;
    }
    if view.local_phase == Some("starting_capture") {
        if wake["phase"] == "capturing" {
            let _ = view.meter.capture_cue(view.conversation.starting());
        }
        view.local_phase = Some("listening");
        if view.conversation.starting() {
            view.conversation.opened();
        }
    }
    true
}
fn followup_allowed(view: &Shared, snapshot: &Snapshot) -> bool {
    let v = view.borrow();
    snapshot.settings.followup_enabled
        && snapshot.session_pending.is_none()
        && snapshot.settings_pending.is_none()
        && snapshot.phase == "idle"
        && snapshot.window_visible
        && snapshot.settings.onboarding_complete
        && snapshot.key_configured
        && snapshot.stt_ready
        && !snapshot.key_checking
        && !snapshot.settings.voice_id.is_empty()
        && !snapshot.settings.microphone_muted
        && !v.voice_pending
        && !v.speech_worker
        && v.recording.is_none()
        && v.update_listening.is_none()
        && v.confirmation_listening.is_none()
        && !dialog("panel").open()
        && !overlay_open()
        && !matches!(
            snapshot.updates.phase.as_str(),
            "downloading" | "installing"
        )
        && v.audio.as_ref().is_none_or(|audio| audio.ended())
}
fn wake_ready(view: &Shared, snapshot: &Snapshot) -> bool {
    let v = view.borrow();
    snapshot.phase == "idle"
        && snapshot.window_visible
        && (!v.conversation.active() || v.native_manual)
        && (snapshot.settings.wake_enabled || v.native_manual)
        && !snapshot.settings.microphone_muted
        && (snapshot.settings.onboarding_complete || onboarding::trial())
        && snapshot.key_configured
        && snapshot.stt_ready
        && !snapshot.key_checking
        && !snapshot.settings.voice_id.is_empty()
        && !v.voice_pending
        && (v.local_phase.is_none()
            || (v.native_manual && matches!(v.local_phase, Some("starting_capture" | "listening"))))
        && v.recording.is_none()
        && ((v.update_listening.is_none() && v.confirmation_listening.is_none()) || v.native_manual)
        && !dialog("panel").open()
        && !overlay_open()
        && !matches!(
            snapshot.updates.phase.as_str(),
            "downloading" | "installing"
        )
        && v.audio.as_ref().is_none_or(|a| a.paused() || a.ended())
}
async fn wake_request(view: Shared, id: u64, generation: u64) -> Result<(), String> {
    // An interruption result is bound to the hold that started this capture.
    let hold_token = view.borrow().interrupt_token.clone();
    let heard: Value =
        serde_wasm_bindgen::from_value(call("transcribe_wake", json!({"id":id})).await?)
            .map_err(|e| e.to_string())?;
    if heard.get("interrupt").is_some() {
        if let Some(token) = hold_token {
            interruption::outcome(view, &heard, &token, generation).await;
        }
        return Ok(());
    }
    if let Some(line) = heard["refusal"].as_str() {
        return say_refusal(view, line.to_owned(), generation).await;
    }
    let text = heard
        .as_str()
        .map(str::to_owned)
        .ok_or("Transcription returned no text")?;
    if text.trim().is_empty() {
        if view.borrow().generation == generation {
            stop_audio(&view);
            onboarding::capture_ended(
                "I didn’t catch a request. Try speaking a little closer to the microphone, then try again.",
            );
        }
        return Ok(());
    }
    submit_transcript(view, text, generation).await
}
/// Answer a capture that notdot refused on this computer (for example "I
/// didn't catch enough of that") in the assistant's voice. It is an ordinary
/// answer, so Settings stays closed; the person can simply ask again.
async fn say_refusal(view: Shared, line: String, generation: u64) -> Result<(), String> {
    if view.borrow().generation != generation {
        return Ok(());
    }
    interruption::close_input();
    {
        let mut v = view.borrow_mut();
        v.capture_token = None;
        v.native_manual = false;
        v.local_phase = Some("synthesizing");
    }
    message(&line);
    let spoken = async {
        let audio = call("speak", json!({"text":line})).await?;
        if view.borrow().generation != generation {
            return Ok(());
        }
        play_encoded(view.clone(), audio, generation).await?;
        let playback = view.borrow().audio.clone();
        if let Some(audio) = playback {
            wait_for_audio(&view, generation, &audio).await?;
        }
        Ok::<(), String>(())
    }
    .await;
    if view.borrow().generation == generation {
        view.borrow_mut().local_phase = None;
    }
    // If the voice itself is unavailable, the line stays on screen without
    // opening Settings.
    if spoken.is_err() && view.borrow().generation == generation {
        stop_audio(&view);
        message(&line);
    }
    Ok(())
}
fn close_intelligence_picker() {
    let _ = element("intelligence-section").remove_attribute("open");
}
fn effort_label(value: &str) -> String {
    let mut label = match value {
        "xhigh" => "Extra high",
        "max" => "Maximum",
        _ => value,
    }
    .to_string();
    if let Some(first) = label.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    label
}
fn render_intelligence_summary(view: &Shared) {
    let model = select("model").value();
    let effort = select("effort").value();
    let v = view.borrow();
    let name = v
        .models
        .iter()
        .find(|m| m["model"] == model)
        .and_then(|m| m["displayName"].as_str())
        .unwrap_or("Choose intelligence");
    element("intelligence-model").set_text_content(Some(name));
    let summary = if model == "phi4-mini:latest" && v.snapshot.settings.voice_provider == "local" {
        "On this Mac".into()
    } else if effort.is_empty() {
        "Choose a model and thinking level".to_string()
    } else {
        format!(
            "{} thinking{}",
            effort_label(&effort),
            if model == "gpt-6.1-terra" && effort == "medium" {
                " · notdot default"
            } else {
                ""
            }
        )
    };
    element("intelligence-effort").set_text_content(Some(&summary));
}
fn render_model_cards(view: &Shared) {
    element("model-options").set_text_content(None);
    let selected = select("model").value();
    for (i, model) in view.borrow().models.iter().enumerate() {
        let Some(value) = model["model"].as_str() else {
            continue;
        };
        let card = document().create_element("label").expect("label");
        card.set_id(&format!("model-card-{i}"));
        card.set_class_name("intelligence-option model-card");
        let radio: HtmlInputElement = document()
            .create_element("input")
            .expect("input")
            .unchecked_into();
        radio.set_type("radio");
        radio.set_name("intelligence-model");
        radio.set_id(&format!("model-choice-{value}"));
        radio.set_value(value);
        radio.set_checked(value == selected);
        let _ = card.append_child(&radio);
        let name = document().create_element("strong").expect("model name");
        name.set_text_content(Some(model["displayName"].as_str().unwrap_or(value)));
        let _ = card.append_child(&name);
        let description = document()
            .create_element("span")
            .expect("model description");
        description.set_text_content(model["description"].as_str());
        let _ = card.append_child(&description);
        let _ = element("model-options").append_child(&card);
    }
    filter_model_cards(view);
}
fn filter_model_cards(view: &Shared) {
    let query = input("model-search").value().to_lowercase();
    let mut count = 0;
    for i in 0..view.borrow().models.len() {
        if let Some(card) = document().get_element_by_id(&format!("model-card-{i}")) {
            let visible = card
                .text_content()
                .unwrap_or_default()
                .to_lowercase()
                .contains(&query);
            let _ = card.toggle_attribute_with_force("hidden", !visible);
            if visible {
                count += 1;
            }
        }
    }
    element("model-search-status").set_text_content(Some(if count == 0 {
        "No matching models. Try another name or refresh."
    } else {
        "Choose a model, then its thinking level below."
    }));
}
fn render_effort_options(view: &Shared) {
    element("effort-options").set_text_content(None);
    let model = select("model").value();
    let effort = select("effort").value();
    if let Some(choices) = view
        .borrow()
        .models
        .iter()
        .find(|m| m["model"] == model)
        .and_then(|m| m["supportedReasoningEfforts"].as_array())
    {
        for choice in choices {
            let Some(value) = choice["reasoningEffort"].as_str() else {
                continue;
            };
            let label = document().create_element("label").expect("effort label");
            label.set_class_name("intelligence-option effort-chip");
            let radio: HtmlInputElement = document()
                .create_element("input")
                .expect("effort input")
                .unchecked_into();
            radio.set_type("radio");
            radio.set_name("intelligence-effort");
            radio.set_id(&format!("effort-choice-{value}"));
            radio.set_value(value);
            radio.set_checked(value == effort);
            let _ = radio.set_attribute("aria-describedby", "effort-description");
            let _ = label.append_child(&radio);
            let text = document().create_element("span").expect("effort text");
            text.set_text_content(Some(&effort_label(value)));
            let _ = label.append_child(&text);
            let _ = element("effort-options").append_child(&label);
        }
    }
}
fn model_option(id: &str, value: &str, label: &str) {
    if let Ok(option) = document().create_element("option") {
        let _ = option.set_attribute("value", value);
        option.set_text_content(Some(label));
        let _ = element(id).append_child(&option);
    }
}
fn render_efforts(view: &Shared, preferred: &str, choose_default: bool) {
    let model = select("model").value();
    let choice = view
        .borrow()
        .models
        .iter()
        .find(|m| m["model"] == model)
        .cloned();
    element("effort").set_text_content(None);
    let Some(choice) = choice else {
        model_option("effort", "", "Choose an available model");
        select("effort").set_disabled(true);
        element("model-description").set_text_content(None);
        element("effort-description").set_text_content(None);
        render_effort_options(view);
        render_intelligence_summary(view);
        return;
    };
    element("model-description").set_text_content(choice["description"].as_str());
    let efforts = choice["supportedReasoningEfforts"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let valid = efforts.iter().any(|e| e["reasoningEffort"] == preferred);
    let selected = if valid {
        preferred.to_string()
    } else if choose_default {
        choice["defaultReasoningEffort"]
            .as_str()
            .unwrap_or("")
            .to_string()
    } else {
        String::new()
    };
    if selected.is_empty() {
        model_option("effort", "", "Choose an available effort");
    }
    for effort in efforts {
        if let Some(value) = effort["reasoningEffort"].as_str() {
            let mut label = match value {
                "xhigh" => "Extra high",
                "max" => "Maximum",
                _ => value,
            }
            .to_string();
            if let Some(first) = label.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            model_option("effort", value, &label);
        }
    }
    select("effort").set_value(&selected);
    select("effort").set_disabled(false);
    render_effort_options(view);
    render_effort_description(view);
}
fn render_effort_description(view: &Shared) {
    let model = select("model").value();
    let effort = select("effort").value();
    let description = view
        .borrow()
        .models
        .iter()
        .find(|m| m["model"] == model)
        .and_then(|m| m["supportedReasoningEfforts"].as_array())
        .and_then(|es| es.iter().find(|e| e["reasoningEffort"] == effort))
        .and_then(|e| e["description"].as_str())
        .unwrap_or("Choose an effort supported by this model.")
        .to_string();
    element("effort-description").set_text_content(Some(&description));
    render_intelligence_summary(view);
}
fn refresh_models(view: &Shared, model: String, effort: String) {
    if view.borrow().model_refreshing {
        return;
    }
    let focus = document()
        .active_element()
        .map(|e| e.id())
        .filter(|id| id.starts_with("model-choice-") || id.starts_with("effort-choice-"));
    for group in ["model-choices-group", "effort-choices-group"] {
        let _ = element(group).set_attribute("disabled", "");
    }
    let _ = element("default-model").set_attribute("disabled", "");
    view.borrow_mut().model_refreshing = true;
    let _ = element("intelligence-toggle").set_attribute("disabled", "");
    element("intelligence-model").set_text_content(Some("Checking available models…"));
    view.borrow_mut().model_refresh_at = js_sys::Date::now() + 60_000.;
    select("model").set_disabled(true);
    select("effort").set_disabled(true);
    element("effort").set_text_content(None);
    model_option("effort", "", "Checking available efforts…");
    let _ = element("refresh-models").set_attribute("disabled", "");
    element("model").set_text_content(None);
    model_option("model", "", "Checking available models…");
    element("model-status")
        .set_text_content(Some("Checking your runtime’s current model offering…"));
    let view = view.clone();
    spawn_local(async move {
        let result = async {
            let value = call("model_catalog", json!({})).await?;
            serde_wasm_bindgen::from_value::<Vec<Value>>(value).map_err(|e| e.to_string())
        }
        .await;
        view.borrow_mut().model_refreshing = false;
        let _ = element("intelligence-toggle").remove_attribute("disabled");
        let _ = element("refresh-models").remove_attribute("disabled");
        for group in ["model-choices-group", "effort-choices-group"] {
            let _ = element(group).remove_attribute("disabled");
        }
        element("model").set_text_content(None);
        match result {
            Ok(models) => {
                let valid = models.iter().any(|m| m["model"] == model);
                model_option(
                    "model",
                    "",
                    if valid {
                        "Choose a model"
                    } else {
                        "Select an available model"
                    },
                );
                for m in &models {
                    if let Some(value) = m["model"].as_str() {
                        let label = m["displayName"].as_str().unwrap_or(value);
                        model_option(
                            "model",
                            value,
                            &format!(
                                "{label}{}",
                                if value == "gpt-6.1-terra" {
                                    " · notdot default"
                                } else {
                                    ""
                                }
                            ),
                        );
                    }
                }
                let default_available = models.iter().any(|m| {
                    m["model"] == "gpt-6.1-terra"
                        && m["supportedReasoningEfforts"]
                            .as_array()
                            .is_some_and(|es| es.iter().any(|e| e["reasoningEffort"] == "medium"))
                });
                let _ = element("default-model")
                    .toggle_attribute_with_force("disabled", !default_available);
                view.borrow_mut().models = models;
                select("model").set_value(if valid { &model } else { "" });
                select("model").set_disabled(false);
                render_model_cards(&view);
                render_efforts(&view, &effort, false);
                let available = valid && !select("effort").value().is_empty();
                element("model-status").set_text_content(Some(if available {
                    "Up to date. Save to use this choice."
                } else {
                    "Your saved choice is no longer available. Open the picker to choose another."
                }));
            }
            Err(e) => {
                view.borrow_mut().models.clear();
                render_model_cards(&view);
                render_effort_options(&view);
                render_intelligence_summary(&view);
                model_option("model", "", "Model catalog unavailable");
                element("effort").set_text_content(None);
                model_option("effort", "", "Unavailable");
                element("model-description").set_text_content(None);
                element("effort-description").set_text_content(None);
                element("model-status").set_text_content(Some(&format!(
                    "{e}. Retry Refresh; existing preferences are kept."
                )));
            }
        }
        if document()
            .active_element()
            .is_some_and(|e| e.tag_name() == "BODY")
            && let Some(id) = focus
            && let Some(control) = document().get_element_by_id(&id)
        {
            let _ = control.unchecked_into::<web_sys::HtmlElement>().focus();
        }
    });
}
/// Show the owner's Browser Use and Computer Use preferences as saved, and
/// say separately whether notdot's own capability can run now.
fn render_host_controls(view: &Shared, s: &Settings) {
    input("browser-use").set_checked(s.browser_use);
    input("computer-use").set_checked(s.computer_use);
    render_host_status(&view.borrow().snapshot.host_controls);
}
/// The readiness line under each switch follows the switch as shown (saved
/// or not) and the latest readiness, which can change while Settings is open.
fn render_host_status(controls: &HostControls) {
    for (id, label, status) in [
        ("browser-use", "Browser Use", &controls.browser),
        ("computer-use", "Computer Use", &controls.desktop),
    ] {
        element(&format!("{id}-status")).set_text_content(Some(&host_status_text(
            label,
            input(id).checked(),
            status,
        )));
    }
    let setup = controls.desktop.state == "setup_required";
    let _ = element("computer-use-setup").toggle_attribute_with_force("hidden", !setup);
}
fn host_status_text(label: &str, on: bool, status: &HostStatus) -> String {
    match (status.state.as_str(), on) {
        ("ready", true) => {
            "Ready. notdot asks before using each new site or app, and before sensitive actions."
                .into()
        }
        ("ready", false) => format!("Off. {label} is ready if you turn it on."),
        ("setup_required", true) => {
            format!("Setup needed: {} Until then it stays off.", status.detail)
        }
        ("setup_required", false) => format!("Off. Setup is also needed: {}", status.detail),
        ("unsupported", _) => format!("Not available on this computer: {}", status.detail),
        _ => "Checking…".into(),
    }
}
thread_local! {
    /// The question the person last answered. A snapshot taken before the
    /// native side has cleared it must not show it again for a second answer.
    static ANSWERED_HOST_CONFIRMATION: RefCell<Option<String>> = const { RefCell::new(None) };
}
/// Show or close notdot's confirmation dialog to match the snapshot. Closing
/// it without choosing (Escape) answers "Don't allow".
fn render_host_confirmation(
    previous: Option<&HostConfirmation>,
    current: Option<&HostConfirmation>,
) {
    let host = dialog("host-confirm");
    let answered =
        |id: &str| ANSWERED_HOST_CONFIRMATION.with(|a| a.borrow().as_deref() == Some(id));
    match current {
        Some(question) if answered(&question.id) => {}
        Some(question) if previous != Some(question) || !host.open() => {
            element("host-confirm-message").set_text_content(Some(&question.message));
            element("host-confirm-voice-status").set_text_content(None);
            let seconds = (question.timeout_ms / 1000).max(1);
            element("host-confirm-timeout").set_text_content(Some(&format!(
                "If you don't answer within {seconds} seconds, notdot won't do it."
            )));
            let _ = host.set_attribute("data-id", &question.id);
            if !host.open() {
                let _ = resize(430., 360.);
                let _ = host.show_modal();
            }
            if let Some(deny) = document().get_element_by_id("host-confirm-deny") {
                let _ = deny.unchecked_into::<web_sys::HtmlElement>().focus();
            }
        }
        None if host.open() => {
            let _ = host.remove_attribute("data-id");
            host.close();
        }
        _ => {}
    }
}
/// A separate short recording leaves the waiting Codex turn running.
async fn answer_host_with_microphone(view: &Shared, id: &str) -> Result<(), String> {
    let open = || {
        !view.borrow().snapshot.settings.microphone_muted
            && dialog("host-confirm").get_attribute("data-id").as_deref() == Some(id)
    };
    let status = element("host-confirm-voice-status");
    status.set_text_content(Some("Reading the question aloud…"));
    call("speak_host_question", json!({"id":id})).await?;
    speech_delay(400).await?;
    if !open() {
        return Ok(());
    }
    let attempt = js_sys::Date::now() as u64;
    call(
        "start_host_voice_capture",
        json!({"id":id,"attempt":attempt}),
    )
    .await?;
    let token = format!("host-voice-{id}-{attempt}");
    let result = async {
        status.set_text_content(Some("Starting microphone…"));
        let mut listening_announced = false;
        for _ in 0..150 {
            if !open() {
                return Ok(());
            }
            let capture: Value = serde_wasm_bindgen::from_value(
                call(
                    "poll_host_voice_capture",
                    json!({"id":id,"attempt":attempt}),
                )
                .await?,
            )
            .map_err(|error| error.to_string())?;
            if capture["capture_token"].as_str() == Some(&token) {
                if let Some(request_id) = capture["request_id"].as_u64() {
                    status.set_text_content(Some("Checking your reply…"));
                    call(
                        "answer_host_by_voice",
                        json!({"id":id,"attempt":attempt,"requestId":request_id}),
                    )
                    .await?;
                    return Ok(());
                }
                if capture["phase"] == "capturing" && !listening_announced {
                    listening_announced = true;
                    status.set_text_content(Some(
                        "Listening for “Allow this action” or “Do not allow”.",
                    ));
                }
            }
            speech_delay(100).await?;
        }
        Err("No complete voice answer was heard. Try again or use the buttons.".into())
    }
    .await;
    let _ = call("cancel_capture", json!({"token":token})).await;
    result
}

fn answer_host_confirmation(allow: bool) {
    let host = dialog("host-confirm");
    let id = host.get_attribute("data-id");
    let _ = host.remove_attribute("data-id");
    host.close();
    if let Some(id) = id {
        ANSWERED_HOST_CONFIRMATION.with(|a| a.replace(Some(id.clone())));
        spawn_local(async move {
            if let Err(e) = call("answer_host_confirmation", json!({"id":id,"allow":allow})).await {
                message(e);
            }
        });
    }
}
fn open_panel(view: &Shared) {
    spawn_local(async {
        let _ = call("cancel_session", json!({})).await;
        let _ = call("cancel_settings", json!({})).await;
        // An OS permission may have changed since the last check.
        let _ = call("refresh_host_controls", json!({})).await;
    });
    if view.borrow().conversation.active()
        || view.borrow().capture_token.is_some()
        || view.borrow().confirmation_listening.is_some()
        || view.borrow().local_phase == Some("announcing")
    {
        stop_audio(view);
    }
    if !view.borrow().snapshot.settings.onboarding_complete {
        let _ = element("appearance-section").set_attribute("open", "");
        let _ = element("voice-section").set_attribute("open", "");
    }
    close_intelligence_picker();
    input("model-search").set_value("");
    let _ = element("reset-memory-confirm").set_attribute("hidden", "");
    element("reset-memory-status").set_text_content(None);
    let s = view.borrow().snapshot.settings.clone();
    refresh_models(view, s.model.clone(), s.effort.clone());
    close_voice_picker();
    input("name").set_value(&s.name);
    input("hue").set_value(&s.hue.to_string());
    select("provider").set_value(&s.voice_provider);
    select("speech-language").set_value(&s.speech_language);
    select("stt-provider").set_value(&s.stt_provider);
    input("codex-voice").set_checked(s.codex_voice);
    show_stt_fields();
    render_voice_options(view, &s.voice_id, &s.voice_name);
    apply_theme(s.hue);
    input("followup-enabled").set_checked(s.followup_enabled);
    input("followup-seconds").set_value(&s.followup_seconds.to_string());
    render_followup_settings();
    input("wake-enabled").set_checked(s.wake_enabled);
    input("microphone-muted").set_checked(s.microphone_muted);
    input("interrupt-enabled").set_checked(s.interrupt_enabled);
    input("live-web-search").set_checked(s.live_web_search);
    render_host_controls(view, &s);
    select("wake-phrase").set_value(if s.wake_name_only { "name" } else { "hey" });
    render_wake_phrase();
    interruption::render_settings(view);
    spawn_local(async {
        let _ = call("wake_activity", json!({"ready":false})).await;
    });
    input("memory").set_checked(s.memory_enabled);
    notes_panel::configure_history(s.conversation_history, s.history_days);
    for (id, mode) in [
        ("session-read", "read_only"),
        ("session-confirm", "confirm"),
        ("session-direct", "when_asked"),
    ] {
        input(id).set_checked(
            s.session_control == mode || (s.session_control.is_empty() && mode == "read_only"),
        );
    }
    render_session_mode();
    input("task-notifications").set_checked(s.task_notifications);
    select("behaviour").set_value(s.initiative["behaviour"].as_str().unwrap_or("reactive"));
    for (id, key) in [("quiet-start", "quiet_start"), ("quiet-end", "quiet_end")] {
        let minutes = s.initiative[key].as_u64().unwrap_or(0);
        input(id).set_value(&format!("{:02}:{:02}", minutes / 60, minutes % 60));
    }
    input("daily-limit").set_value(
        &s.initiative["daily_limit"]
            .as_u64()
            .unwrap_or(3)
            .to_string(),
    );
    input("followup-gap").set_value(
        &s.initiative["gap_minutes"]
            .as_u64()
            .unwrap_or(60)
            .to_string(),
    );
    input("start-at-login").set_checked(s.startup != "manual");
    select("startup").set_value(if s.startup == "with_codex" {
        "with_codex"
    } else {
        "login"
    });
    select("startup").set_disabled(s.startup == "manual");
    input("open-desktop").set_checked(s.open_desktop);
    let supported = view.borrow().snapshot.desktop_launch_supported;
    let _ = element("open-desktop").toggle_attribute_with_force("disabled", !supported);
    element("desktop-launch-description").set_text_content(Some(if supported {
        "Open Codex / ChatGPT in the background too."
    } else {
        "Opening Codex / ChatGPT automatically is available on macOS."
    }));
    input("automatic-updates").set_checked(s.automatic_updates);
    input("key").set_value("");
    input("key").set_placeholder(if view.borrow().snapshot.key_configured {
        "Key saved · leave blank to keep"
    } else {
        "New key, or use a saved key below"
    });
    element("heading").set_text_content(Some(if s.onboarding_complete {
        "Settings"
    } else {
        "Meet your companion"
    }));
    let _ = resize(450., 680.);
    let provider = s.voice_provider.clone();
    spawn_local(async move {
        if let Ok(value) = call("voice_providers", json!({})).await
            && let Ok(items) = serde_wasm_bindgen::from_value::<Value>(value)
            && let Some(items) = items.as_array()
        {
            let dropdown = element("provider");
            dropdown.set_text_content(None);
            for item in items {
                if let (Some(id), Some(name)) = (item["id"].as_str(), item["name"].as_str())
                    && let Ok(option) = document().create_element("option")
                {
                    let _ = option.set_attribute("value", id);
                    option.set_text_content(Some(name));
                    let _ = dropdown.append_child(&option);
                }
            }
            select("provider").set_value(&provider);
        }
    });
    settings_navigation::on_open(!view.borrow().snapshot.settings.onboarding_complete);
    speakers::on_open();
    let _ = dialog("panel").show_modal();
    if s.voice_provider == "local" {
        element("voice-info").set_text_content(None);
    } else if view.borrow().snapshot.key_authorized {
        let target = view.clone();
        spawn_local(async move {
            if let Err(e) = load_catalog(target, false).await {
                message(e);
            }
        });
    }
}
fn close_panel(view: &Shared) {
    speakers::cancel();
    notes_panel::reset();
    view.borrow_mut().preview_hue = None;
    apply_theme(view.borrow().snapshot.settings.hue);
    dialog("panel").close();
    let _ = resize(360., 360.);
}
fn mute_capture(view: &Shared) {
    interruption::close_input();
    let capturing = {
        let v = view.borrow();
        v.recording.is_some()
            || matches!(v.local_phase, Some("listening" | "transcribing"))
            || v.snapshot.wake["phase"] == "capturing"
            || v.snapshot.wake["request_id"].is_number()
    };
    if capturing {
        stop_audio(view);
    }
}
fn stop_audio(view: &Shared) {
    reset_audio(view, false);
}
fn reset_audio(view: &Shared, keep_input: bool) {
    if !keep_input {
        interruption::close_input();
    }
    spawn_local(async {
        let _ = call("cancel_followup_speech", json!({})).await;
        let _ = call("wake_activity", json!({"ready":false})).await;
    });
    let mut v = view.borrow_mut();
    if let Some(token) = v.capture_token.take() {
        v.ended_capture = Some(token.clone());
        spawn_local(async move {
            let _ = call("cancel_capture", json!({"token":token})).await;
        });
    }
    v.native_manual = false;
    v.followup_capture = None;
    v.conversation.close();
    let held = v.interrupt_hold.take().is_some();
    v.interrupt_token = None;
    v.playing_text.clear();
    if v.interrupt_session.take().is_some() || v.interrupt_starting || held {
        v.interrupt_start_cancelled = true;
        spawn_local(async {
            interruption::stop_listening().await;
        });
    }
    if let Some(id) = v.confirmation_listening.take() {
        spawn_local(async move {
            let _ = call(
                if id.starts_with("session-") {
                    "cancel_session"
                } else if id.starts_with("settings-") {
                    "cancel_settings"
                } else {
                    "cancel_memory"
                },
                json!({"id":id}),
            )
            .await;
        });
    }
    if let Some(request) = v.request_id.take() {
        spawn_local(async move {
            let _ = call("stop", json!({"requestId":request})).await;
        });
    }
    v.generation += 1;
    v.voice_pending = false;
    v.reply_turn.clear();
    v.speech_queue = speech_queue::SpeechQueue::default();
    for (url, _) in v.speech_pipeline.drain() {
        speech_stream::release_clip(&url);
    }
    v.speech_error = None;
    v.interrupt_armed = false;
    v.speech_started = None;
    v.speech_worker = false;
    v.speech_end = None;
    v.discard_capture = false;
    v.local_phase = None;
    v.meter.clear_microphone();
    v.meter.clear_playback();
    if let Some(recording) = v.recording.take() {
        let _ = recording.stop();
    }
    if let Some(stream) = v.stream.take() {
        for track in stream.get_tracks() {
            let track: web_sys::MediaStreamTrack = track.unchecked_into();
            track.stop();
        }
    }
    if let Some(audio) = v.audio.take() {
        let _ = audio.pause();
        // Clear decoded speech on cancellation/profile changes without tearing
        // down its output graph. At most one empty media element is retained.
        let _ = audio.remove_attribute("src");
        audio.load();
    }
    if let Some(url) = v.audio_url.take() {
        speech_stream::release_clip(&url);
    }
    // Let a waiting speech loop see the cancellation now, not at its next tick.
    let wake = v.speech_wake.take();
    drop(v);
    if let Some(wake) = wake {
        let _ = wake.call0(&JsValue::NULL);
    }
}
async fn speech_tick() -> Result<(), String> {
    speech_delay(80).await
}
async fn speech_delay(milliseconds: i32) -> Result<(), String> {
    let promise = js_sys::Promise::new(&mut |resolve, reject| {
        if let Err(error) =
            window().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, milliseconds)
        {
            let _ = reject.call1(&JsValue::NULL, &error);
        }
    });
    JsFuture::from(promise).await.map_err(js_error)?;
    Ok(())
}
async fn wait_for_audio(
    view: &Shared,
    generation: u64,
    audio: &web_sys::HtmlAudioElement,
) -> Result<(), String> {
    let started = js_sys::Date::now();
    loop {
        if view.borrow().generation != generation {
            return Ok(());
        }
        if js_sys::Date::now() - started > 120_000. {
            return Err("Voice playback took too long. Try again.".into());
        }
        if audio.error().is_some() {
            return Err("Voice playback failed".into());
        }
        if audio.ended() || (audio.paused() && view.borrow().interrupt_hold.is_none()) {
            return Ok(());
        }
        speech_tick().await?;
    }
}
/// Wake the speech loop early, when a clip ends or a synthesis completes.
fn wake_speech(view: &Shared) {
    let wake = view.borrow_mut().speech_wake.take();
    if let Some(wake) = wake {
        let _ = wake.call0(&JsValue::NULL);
    }
}
/// Wait for `wake_speech` or, as a backstop for streamed text that arrives
/// by polling, `milliseconds`.
async fn speech_wait(view: &Shared, milliseconds: i32) -> Result<(), String> {
    let target = view.clone();
    let promise = js_sys::Promise::new(&mut |resolve, reject| {
        if let Err(error) =
            window().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, milliseconds)
        {
            let _ = reject.call1(&JsValue::NULL, &error);
        }
        target.borrow_mut().speech_wake = Some(resolve);
    });
    JsFuture::from(promise).await.map_err(js_error)?;
    Ok(())
}
/// The end of the previous sentence, as context for the voice service, so
/// independently synthesized sentences keep a consistent pace and prosody.
fn speech_context(previous: &str) -> Option<String> {
    const LIMIT: usize = 300;
    let previous = previous.trim();
    if previous.is_empty() {
        return None;
    }
    let mut start = previous.len().saturating_sub(LIMIT);
    while !previous.is_char_boundary(start) {
        start += 1;
    }
    Some(previous[start..].to_owned())
}
/// Speak a streamed reply. Up to `speech_pipeline::AHEAD` sentences are
/// synthesized ahead and decoded before they are needed; they play strictly
/// in order, one at a time, and the next starts from the `ended` event with no
/// polling or IPC in between. A hold (interruption) never starts a sentence.
async fn stream_speech(view: Shared, generation: u64) -> Result<(), String> {
    let started = js_sys::Date::now();
    let mut previous = String::new();
    let stream = {
        let mut v = view.borrow_mut();
        for (url, _) in v.speech_pipeline.drain() {
            speech_stream::release_clip(&url);
        }
        v.speech_pipeline = speech_pipeline::Pipeline::default();
        v.speech_stream += 1;
        v.speech_error = None;
        v.interrupt_armed = false;
        v.speech_started = None;
        v.speech_stream
    };
    loop {
        if js_sys::Date::now() - started > 240_000. {
            return Err("The spoken response took too long. Please try again.".into());
        }
        let (requests, next, done) = {
            let mut v = view.borrow_mut();
            if v.generation != generation {
                return Ok(());
            }
            if v.snapshot.speech.turn == v.reply_turn
                && (v.snapshot.speech.failed || v.snapshot.phase == "error")
            {
                return Err("The response was interrupted".into());
            }
            if let Some(error) = v.speech_error.take() {
                return Err(error);
            }
            let holding = v.interrupt_hold.is_some();
            let mut requests = Vec::new();
            // While a reply is held for an interruption, synthesize nothing
            // more: a replacement would discard it, and the capture needs the
            // voice service.
            while !holding && v.speech_pipeline.can_request() {
                let Some(text) = v.speech_queue.next() else {
                    break;
                };
                requests.push((v.speech_pipeline.begin(), text));
            }
            if let Some(audio) = v.audio.as_ref()
                && audio.error().is_some()
            {
                return Err("Voice playback failed".into());
            }
            let playing = v.audio.as_ref().is_some_and(|a| !a.paused() && !a.ended());
            let next = if playing || holding {
                None
            } else {
                v.speech_pipeline.take_next()
            };
            let done = next.is_none()
                && !playing
                && !holding
                && v.speech_queue.finished()
                && v.speech_pipeline.idle();
            (requests, next, done)
        };
        for (seq, text) in requests {
            let context = speech_context(&previous);
            previous.clone_from(&text);
            synthesize_sentence(view.clone(), (generation, stream), seq, text, context);
        }
        if let Some((url, sentence)) = next {
            let first_sentence = view.borrow().speech_started.is_none();
            let mut probe = interruption::Probe::default();
            if first_sentence {
                view.borrow_mut().reply_timing.prepared = Some(conversation_now());
                probe = interruption::prepare_reply(&view).await;
                if view.borrow().generation != generation {
                    speech_stream::release_clip(&url);
                    return Ok(());
                }
            }
            {
                let mut v = view.borrow_mut();
                v.playing_text = sentence;
                v.speech_started = Some(generation);
            }
            // Give echo cancellation a bounded head start before the first
            // sample. Never wait on a device or permission prompt indefinitely.
            interruption::sync_checked(&view, probe, first_sentence);
            // Local QA overlaps route preparation with synthesis. Bound the
            // remaining wait without disabling echo cancellation or the worklet.
            let local = view.borrow().snapshot.settings.voice_provider == "local";
            let deadline = conversation_now() + if local { 200. } else { 800. };
            while conversation_now() < deadline {
                if !first_sentence
                    || view.borrow().generation != generation
                    || (!view.borrow().interrupt_checking
                        && !view.borrow().interrupt_starting
                        && !interruption::priming())
                {
                    break;
                }
                speech_delay(10).await?;
            }
            if view.borrow().generation != generation {
                speech_stream::release_clip(&url);
                return Ok(());
            }
            if first_sentence {
                view.borrow_mut().interrupt_armed = true;
                interruption::arm();
                view.borrow_mut().reply_timing.play_requested = Some(conversation_now());
            }
            start_clip(&view, url).await?;
            if first_sentence {
                let mut v = view.borrow_mut();
                if v.generation == generation && v.speech_stream == stream {
                    v.reply_timing.playing = Some(conversation_now());
                }
            }
            // Native synthesis already paused wake listening; this keeps the
            // lease down without putting an IPC round trip between sentences.
            spawn_local(async {
                let _ = call("wake_activity", json!({"ready":false})).await;
            });
            continue;
        }
        if done {
            return Ok(());
        }
        speech_wait(&view, 80).await?;
    }
}
/// Synthesize one sentence and decode it into a playable blob, then hand it
/// to the pipeline at its reserved position.
fn synthesize_sentence(
    view: Shared,
    (generation, stream): (u64, u64),
    seq: u64,
    text: String,
    previous: Option<String>,
) {
    spawn_local(async move {
        let result = async {
            if seq == 0 {
                let mut v = view.borrow_mut();
                if v.generation != generation || v.speech_stream != stream {
                    return Err("Reply cancelled".to_owned());
                }
                v.reply_timing.synthesis = Some(conversation_now());
            }
            let value = if seq == 0 {
                JsFuture::from(speech_stream::first_speech(&text, previous))
                    .await
                    .map_err(js_error)?
            } else {
                call("speak", json!({"text":text,"previous":previous})).await?
            };
            if seq == 0 {
                let mut v = view.borrow_mut();
                if v.generation == generation && v.speech_stream == stream {
                    v.reply_timing.received = Some(conversation_now());
                }
            }
            if let Some(url) = value.as_string().filter(|u| u.starts_with("blob:")) {
                Ok(url)
            } else if let Some(blob) = value.dyn_ref::<web_sys::Blob>() {
                let softened = speech_onset::first_clip(blob.clone()).await;
                web_sys::Url::create_object_url_with_blob(&softened).map_err(js_error)
            } else {
                prepare_clip(value, seq == 0).await
            }
        }
        .await;
        {
            let mut v = view.borrow_mut();
            if v.generation != generation || v.speech_stream != stream {
                if let Ok(url) = result {
                    speech_stream::release_clip(&url);
                }
                return;
            }
            match result {
                Ok(url) => {
                    if let Err((url, _)) = v.speech_pipeline.complete(seq, (url, text)) {
                        speech_stream::release_clip(&url);
                    }
                }
                Err(error) => v.speech_error = Some(error),
            }
        }
        wake_speech(&view);
    });
}
/// Decode synthesized audio into a blob URL, ready to play.
async fn prepare_clip(value: JsValue, first: bool) -> Result<String, String> {
    let clip: EncodedAudio = serde_wasm_bindgen::from_value(value).map_err(|e| e.to_string())?;
    let binary = window().atob(&clip.data).map_err(js_error)?;
    let bytes: Vec<u8> = binary.chars().map(|c| c as u8).collect();
    let array = js_sys::Array::new();
    array.push(&js_sys::Uint8Array::from(bytes.as_slice()));
    let options = web_sys::BlobPropertyBag::new();
    options.set_type(&clip.mime);
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&array, &options)
        .map_err(js_error)?;
    let blob = if first {
        speech_onset::first_clip(blob).await
    } else {
        blob
    };
    web_sys::Url::create_object_url_with_blob(&blob).map_err(js_error)
}
/// Play a prepared clip on the single playback element.
async fn start_clip(view: &Shared, url: String) -> Result<(), String> {
    let cached_audio = {
        let v = view.borrow();
        v.audio.clone().or_else(|| v.meter.playback_element())
    };
    let audio = if let Some(audio) = cached_audio {
        audio
    } else {
        web_sys::HtmlAudioElement::new().map_err(js_error)?
    };
    if view.borrow().audio.as_ref() != Some(&audio) {
        let weak = Rc::downgrade(view);
        let ended = Closure::<dyn FnMut()>::new(move || {
            if let Some(view) = weak.upgrade() {
                wake_speech(&view);
            }
        });
        audio.set_onended(Some(ended.as_ref().unchecked_ref()));
        view.borrow_mut().audio_ended = Some(ended);
    }
    view.borrow_mut().meter.clear_playback();
    watch_clip(&audio);
    speech_stream::prepare_player(&audio, &url);
    audio.set_src(&url);
    {
        let mut v = view.borrow_mut();
        if let Some(old) = v.audio_url.replace(url.clone()) {
            speech_stream::release_clip(&old);
        }
        v.audio = Some(audio.clone());
    }
    view.borrow_mut().meter.playback(&audio).map_err(js_error)?;
    JsFuture::from(speech_stream::play_clip(&audio, &url))
        .await
        .map_err(js_error)?;
    Ok(())
}
async fn play_encoded(view: Shared, value: JsValue, generation: u64) -> Result<(), String> {
    call("wake_activity", json!({"ready":false})).await?;
    if view.borrow().generation != generation {
        return Ok(());
    }
    let url = prepare_clip(value, true).await?;
    if view.borrow().generation != generation {
        speech_stream::release_clip(&url);
        return Ok(());
    }
    start_clip(&view, url).await
}
async fn submit_clip(
    view: Shared,
    bytes: Vec<u8>,
    mime: String,
    generation: u64,
) -> Result<(), String> {
    if view.borrow().generation != generation || view.borrow().snapshot.settings.microphone_muted {
        return Ok(());
    }
    let text = call("transcribe", json!({"audio":bytes,"mime":mime}))
        .await?
        .as_string()
        .ok_or("Transcription returned no text")?;
    submit_transcript(view, text, generation).await
}
async fn submit_transcript(view: Shared, text: String, generation: u64) -> Result<(), String> {
    if view.borrow().generation != generation {
        return Ok(());
    }
    let capture_token = view.borrow_mut().capture_token.take();
    view.borrow_mut().native_manual = false;
    // Keep the operation ID while native validation is pending, so Escape can
    // revoke approval before a voice/model lookup reaches the save boundary.
    let pending_confirmation = view.borrow().confirmation_listening.clone();
    if let Some(id) = pending_confirmation {
        view.borrow_mut().local_phase = Some("synthesizing");
        let result = call(
            if id.starts_with("session-") {
                "answer_session"
            } else if id.starts_with("settings-") {
                "answer_settings"
            } else {
                "answer_memory"
            },
            json!({"id":id,"text":text,"captureToken":capture_token}),
        )
        .await?;
        if view.borrow().generation != generation {
            return Ok(());
        }
        let (answer, retry) = if let Some(answer) = result.as_string() {
            view.borrow_mut().confirmation_listening = None;
            (answer, false)
        } else if id.starts_with("session-") {
            let response: Value =
                serde_wasm_bindgen::from_value(result).map_err(|e| e.to_string())?;
            (
                response["retry"]
                    .as_str()
                    .ok_or("Missing confirmation question")?
                    .to_owned(),
                true,
            )
        } else {
            return Err("Confirmation returned no answer".into());
        };
        let audio = call("speak", json!({"text":answer})).await?;
        if view.borrow().generation != generation {
            return Ok(());
        }
        play_encoded(view.clone(), audio, generation).await?;
        let playback = view.borrow().audio.clone();
        if let Some(audio) = playback {
            wait_for_audio(&view, generation, &audio).await?;
        }
        if view.borrow().generation != generation {
            return Ok(());
        }
        if retry {
            {
                let mut v = view.borrow_mut();
                v.local_phase = None;
                v.consent_heard_voice = false;
                v.consent_silence = None;
            }
            let result = Box::pin(voice(view.clone())).await;
            if let Err(error) = result {
                let same = view.borrow().confirmation_listening.as_deref() == Some(&id);
                if same {
                    stop_audio(&view);
                    message(error);
                    open_panel(&view);
                }
            }
            return Ok(());
        }
        view.borrow_mut().local_phase = None;
        return Ok(());
    }
    let confirmation = view.borrow_mut().update_listening.take();
    if let Some(version) = confirmation {
        view.borrow_mut().local_phase = None;
        call(
            "answer_update",
            json!({"text":text,"version":version,"captureToken":capture_token}),
        )
        .await?;
        return Ok(());
    }
    // Bind the close command to the original capture even if a profile
    // refresh changed the orb's phase while transcription was pending.
    let captured_followup = view
        .borrow_mut()
        .followup_capture
        .take()
        .is_some_and(|token| Some(token) == capture_token);
    if (captured_followup || view.borrow().conversation.listening())
        && conversation::is_goodbye(&text)
    {
        view.borrow_mut().goodbye_events += 1;
        stop_audio(&view);
        return Ok(());
    }
    view.borrow_mut().conversation.close();
    let request = format!("voice-{:.0}-{generation}", js_sys::Date::now());
    view.borrow_mut().request_id = Some(request.clone());
    view.borrow_mut().reply_timing = ReplyTiming {
        submitted: Some(conversation_now()),
        ..Default::default()
    };
    let turn = call(
        "send_message",
        json!({"text":text,"requestId":request,"captureToken":capture_token}),
    )
    .await?
    .as_string()
    .ok_or("Runtime did not identify the submitted turn")?;
    if view.borrow().generation != generation {
        return Ok(());
    }
    {
        let mut v = view.borrow_mut();
        // A local task correction goes straight to the existing read-back
        // and approval flow. There is no companion reply to synthesise.
        if turn.starts_with("session-") {
            v.local_phase = None;
            return Ok(());
        }
        v.voice_pending = true;
        v.reply_timing.accepted = Some(conversation_now());
        v.reply_turn = turn;
        v.speech_queue = speech_queue::SpeechQueue::default();
    }
    view.borrow_mut().local_phase = None;
    Ok::<(), String>(())
}
async fn voice(view: Shared) -> Result<(), String> {
    voice_inner(view, false).await
}
async fn voice_inner(view: Shared, followup: bool) -> Result<(), String> {
    if !view.borrow().snapshot.settings.onboarding_complete && !onboarding::trial() {
        onboarding::open();
        return Ok(());
    }
    let expected_generation = view.borrow().generation;
    if followup && !view.borrow().conversation.starting() {
        return Ok(());
    }
    if dialog("panel").open() || overlay_open() || !view.borrow().snapshot.window_visible {
        return Err("Close Settings before speaking.".into());
    }
    if view.borrow().native_manual && view.borrow().local_phase == Some("listening") {
        let token = view
            .borrow()
            .capture_token
            .clone()
            .ok_or("Recording is not ready")?;
        call("finish_capture", json!({"token":token})).await?;
        return Ok(());
    }
    if followup && view.borrow().snapshot.settings.voice_provider == "local" {
        // Wait for the interruption consumer to release the shared worklet.
        let deadline = conversation_now() + 2600.;
        loop {
            {
                let v = view.borrow();
                if v.generation != expected_generation || !v.conversation.starting() {
                    return Ok(());
                }
                if !v.interrupt_starting && !v.interrupt_checking && interruption::input_released()
                {
                    break;
                }
            }
            if conversation_now() >= deadline {
                view.borrow_mut().conversation.close();
                return Err(
                    "The microphone is still switching back. Tap the orb to try again.".into(),
                );
            }
            speech_delay(25).await?;
        }
    }
    let providers: Vec<Value> =
        serde_wasm_bindgen::from_value(call("voice_providers", json!({})).await?)
            .map_err(|e| e.to_string())?;
    if view.borrow().generation != expected_generation {
        return Ok(());
    }
    if followup
        && (!view.borrow().conversation.starting()
            || !followup_allowed(&view, &view.borrow().snapshot))
    {
        return Ok(());
    }
    let selected = view.borrow().snapshot.settings.voice_provider.clone();
    if !providers
        .iter()
        .any(|p| p["id"] == selected && p["streaming_transcription"] == true)
    {
        if followup {
            return Err("Follow-up listening needs a streaming speech service.".into());
        }
        return browser_voice(view).await;
    }
    if view.borrow().snapshot.settings.microphone_muted {
        return Err("Microphone is muted".into());
    }
    if view.borrow().local_phase == Some("announcing") {
        return Ok(());
    }
    if matches!(
        view.borrow().snapshot.updates.phase.as_str(),
        "downloading" | "installing"
    ) {
        return Err("An update is being installed".into());
    }
    if view.borrow().snapshot.settings.voice_provider == "local"
        && !view.borrow().snapshot.stt_ready
    {
        return Err("Local recognition isn’t ready. Open Settings → App and reconnect.".into());
    }
    if let Some(error) = interaction::voice_setup_error(
        view.borrow().snapshot.stt_ready,
        view.borrow().snapshot.key_configured,
        !view.borrow().snapshot.settings.voice_id.is_empty(),
    ) {
        return Err(error.into());
    }
    if view.borrow().snapshot.phase == "thinking" {
        let request_id = view.borrow().snapshot.request_id.clone();
        call("stop", json!({"requestId":request_id})).await?;
    }
    let pending_confirmation = view.borrow_mut().confirmation_listening.take();
    reset_audio(&view, followup && selected == "local");
    view.borrow_mut().confirmation_listening = pending_confirmation;
    let generation = view.borrow().generation;
    let limit = if view.borrow().update_listening.is_some()
        || view.borrow().confirmation_listening.is_some()
    {
        12
    } else {
        60
    };
    let continuous = selected == "local" && limit == 60;
    let prefix = if continuous {
        "capture-local"
    } else {
        "capture"
    };
    let token = format!("{prefix}-{:.0}-{generation}", js_sys::Date::now());
    {
        let mut v = view.borrow_mut();
        v.native_manual = true;
        if followup {
            v.followup_capture = Some(token.clone());
            v.conversation.begin_capture();
        }
        v.capture_token = Some(token.clone());
        v.local_phase = Some("starting_capture");
    }
    let result = async {
        if continuous {
            wasm_bindgen_futures::JsFuture::from(interruption::open_input())
                .await
                .map_err(js_error)?;
            if view.borrow().generation != generation {
                return Err("Cancelled".to_owned());
            }
        }
        call(
            "start_capture",
            json!({"token":token,"limit":limit,"followup":followup}),
        )
        .await
    }
    .await;
    if view.borrow().generation != generation {
        let _ = call("cancel_capture", json!({"token":token})).await;
        return Ok(());
    }
    if let Err(error) = result {
        interruption::close_input();
        view.borrow_mut().conversation.close();
        view.borrow_mut().native_manual = false;
        view.borrow_mut().capture_token = None;
        view.borrow_mut().local_phase = None;
        return Err(error);
    }
    if continuous {
        interruption::route_input(&token);
    }
    Ok(())
}
async fn browser_voice(view: Shared) -> Result<(), String> {
    if view.borrow().snapshot.settings.microphone_muted {
        return Err("Microphone is muted. Unmute in Settings or the tray menu.".into());
    }
    call("wake_activity", json!({"ready":false})).await?;
    if view.borrow().local_phase == Some("announcing") {
        return Ok(());
    }

    if matches!(
        view.borrow().snapshot.updates.phase.as_str(),
        "downloading" | "installing"
    ) {
        return Err("An update is being installed".into());
    }
    if let Some(recorder) = view.borrow().recording.clone() {
        recorder.stop().map_err(js_error)?;
        return Ok(());
    }
    if view.borrow().local_phase == Some("listening") {
        return Ok(());
    }
    if view.borrow().local_phase.is_some() {
        let pending_confirmation = view.borrow_mut().confirmation_listening.take();
        stop_audio(&view);
        view.borrow_mut().confirmation_listening = pending_confirmation;
    }
    if view.borrow().snapshot.phase == "thinking" {
        let request_id = view.borrow().snapshot.request_id.clone();
        call("stop", json!({"requestId":request_id})).await?;
    }
    let pending_confirmation = view.borrow_mut().confirmation_listening.take();
    stop_audio(&view);
    view.borrow_mut().confirmation_listening = pending_confirmation;
    if view.borrow().snapshot.key_checking {
        return Err(
            "Waiting for OS keychain access. Check for a system permission prompt, then try again."
                .into(),
        );
    }
    if view.borrow().snapshot.settings.voice_provider == "local"
        && !view.borrow().snapshot.stt_ready
    {
        return Err("Local recognition isn’t ready. Open Settings → App and reconnect.".into());
    }
    if let Some(error) = interaction::voice_setup_error(
        view.borrow().snapshot.stt_ready,
        view.borrow().snapshot.key_configured,
        !view.borrow().snapshot.settings.voice_id.is_empty(),
    ) {
        return Err(error.into());
    }
    let generation = view.borrow().generation;
    view.borrow_mut().local_phase = Some("listening");
    let constraints = web_sys::MediaStreamConstraints::new();
    constraints.set_audio(&JsValue::TRUE);
    let result = JsFuture::from(
        window()
            .navigator()
            .media_devices()
            .map_err(js_error)?
            .get_user_media_with_constraints(&constraints)
            .map_err(js_error)?,
    )
    .await;
    if view.borrow().generation != generation {
        if let Ok(value) = result
            && let Ok(stream) = value.dyn_into::<web_sys::MediaStream>()
        {
            for track in stream.get_tracks() {
                let track: web_sys::MediaStreamTrack = track.unchecked_into();
                track.stop();
            }
        }
        return Ok(());
    }
    let stream: web_sys::MediaStream = result.map_err(js_error)?.dyn_into().map_err(js_error)?;
    if view.borrow().generation != generation {
        for track in stream.get_tracks() {
            let track: web_sys::MediaStreamTrack = track.unchecked_into();
            track.stop();
        }
        return Ok(());
    }
    if let Err(error) = view.borrow_mut().meter.microphone(&stream) {
        for track in stream.get_tracks() {
            track.unchecked_into::<web_sys::MediaStreamTrack>().stop();
        }
        return Err(js_error(error));
    }
    let options = web_sys::MediaRecorderOptions::new();
    let mime = if web_sys::MediaRecorder::is_type_supported("audio/mp4") {
        "audio/mp4"
    } else {
        "audio/webm"
    };
    options.set_mime_type(mime);
    let recorder = match web_sys::MediaRecorder::new_with_media_stream_and_media_recorder_options(
        &stream, &options,
    ) {
        Ok(r) => r,
        Err(e) => {
            for t in stream.get_tracks() {
                let t: web_sys::MediaStreamTrack = t.unchecked_into();
                t.stop();
            }
            return Err(js_error(e));
        }
    };
    let chunks = Rc::new(RefCell::new(Vec::<web_sys::Blob>::new()));
    let collected = chunks.clone();
    on(recorder.as_ref(), "dataavailable", move |e| {
        if let Ok(event) = e.dyn_into::<web_sys::BlobEvent>()
            && let Some(blob) = event.data()
        {
            collected.borrow_mut().push(blob);
        }
    });
    let target = view.clone();
    let media_type = mime.to_string();
    let stream_to_stop = stream.clone();
    on(recorder.as_ref(), "stop", move |_| {
        for track in stream_to_stop.get_tracks() {
            let track: web_sys::MediaStreamTrack = track.unchecked_into();
            track.stop();
        }
        if target.borrow().generation != generation {
            return;
        }
        let discarded = {
            let mut v = target.borrow_mut();
            v.recording = None;
            v.stream = None;
            v.meter.clear_microphone();
            let discard = v.discard_capture
                || ((v.update_listening.is_none() && v.confirmation_listening.is_none())
                    && v.speech_end
                        .as_ref()
                        .is_some_and(|capture| !capture.heard_speech()));
            v.speech_end = None;
            v.discard_capture = false;
            v.local_phase = if discard { None } else { Some("transcribing") };
            discard
        };
        if discarded {
            onboarding::capture_ended(
                "I didn’t hear a request. Check your microphone, then try a conversation again.",
            );
            return;
        }
        let pieces = js_sys::Array::new();
        for blob in chunks.borrow_mut().drain(..) {
            pieces.push(&blob);
        }
        let view = target.clone();
        let mime = media_type.clone();
        spawn_local(async move {
            let result = async {
                let blob = web_sys::Blob::new_with_blob_sequence(&pieces).map_err(js_error)?;
                if blob.size() > 10_000_000. {
                    return Err("Recording exceeded 10 MB".into());
                }
                let bytes = js_sys::Uint8Array::new(
                    &JsFuture::from(blob.array_buffer())
                        .await
                        .map_err(js_error)?,
                )
                .to_vec();
                submit_clip(view.clone(), bytes, mime, generation).await
            }
            .await;
            if let Err(e) = result
                && view.borrow().generation == generation
            {
                message(&e);
                view.borrow_mut().local_phase = None;
                view.borrow_mut().snapshot.phase = "error".into();
                open_panel(&view);
            }
        });
    });
    if let Err(error) = recorder.start() {
        for track in stream.get_tracks() {
            let track: web_sys::MediaStreamTrack = track.unchecked_into();
            track.stop();
        }
        return Err(js_error(error));
    }
    {
        let mut v = view.borrow_mut();
        v.speech_end = Some(interaction::SpeechEnd::new(
            window().performance().map_or(0., |p| p.now()),
        ));
        v.discard_capture = false;
        v.recording = Some(recorder.clone());
        v.stream = Some(stream);
        v.snapshot.phase = "listening".into();
    }
    let recording_limit = if view.borrow().update_listening.is_some()
        || view.borrow().confirmation_listening.is_some()
    {
        12_000
    } else {
        60_000
    };
    let deadline = Closure::once(move || {
        if recorder.state() == web_sys::RecordingState::Recording {
            let _ = recorder.stop();
        }
    });
    window()
        .set_timeout_with_callback_and_timeout_and_arguments_0(
            deadline.as_ref().unchecked_ref(),
            recording_limit,
        )
        .map_err(js_error)?;
    deadline.forget();
    Ok(())
}
#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    let _ = install_orb_controls();
    settings_navigation::install()?;
    speakers::install()?;
    let view = Rc::new(RefCell::new(View {
        snapshot: Snapshot {
            settings: Settings {
                name: "notdot".into(),
                hue: 192,
                ..Settings::default()
            },
            phase: "connecting".into(),
            ..Snapshot::default()
        },
        ..View::default()
    }));
    let canvas: HtmlCanvasElement = element("orb").unchecked_into();
    let target = view.clone();
    on(canvas.as_ref(), "contextmenu", move |e| {
        e.prevent_default();
        open_panel(&target);
    });
    let origin = Rc::new(RefCell::new(interaction::Gesture::default()));
    let point = origin.clone();
    on(canvas.as_ref(), "mousedown", move |e| {
        if let Ok(e) = e.dyn_into::<web_sys::MouseEvent>() {
            point.borrow_mut().press(e.client_x(), e.client_y());
        }
    });
    let down = origin.clone();
    on(canvas.as_ref(), "mousemove", move |event| {
        if let Ok(event) = event.dyn_into::<web_sys::MouseEvent>()
            && down
                .borrow_mut()
                .moved(event.client_x(), event.client_y(), event.buttons() == 1)
        {
            let _ = drag();
        }
    });
    let target = view.clone();
    on(canvas.as_ref(), "click", move |e| {
        if !target.borrow().initialized {
            return;
        }
        if !target.borrow().snapshot.settings.onboarding_complete && !onboarding::trial() {
            onboarding::open();
            return;
        }
        if target.borrow().snapshot.settings.wake_enabled {
            return;
        }
        let Ok(e) = e.dyn_into::<web_sys::MouseEvent>() else {
            return;
        };
        if !origin
            .borrow()
            .activates(e.client_x(), e.client_y(), e.button(), e.ctrl_key())
        {
            return;
        }
        let _ = target.borrow_mut().meter.unlock();
        let target = target.clone();
        spawn_local(async move {
            if let Err(e) = voice(target.clone()).await {
                target.borrow_mut().local_phase = None;
                message(&e);
                open_panel(&target);
            }
        });
    });
    let host_voice_view = view.clone();
    on(element("host-confirm-voice").as_ref(), "click", move |_| {
        let Some(id) = dialog("host-confirm").get_attribute("data-id") else {
            return;
        };
        let button = element("host-confirm-voice").unchecked_into::<web_sys::HtmlButtonElement>();
        button.set_disabled(true);
        let view = host_voice_view.clone();
        spawn_local(async move {
            let result = answer_host_with_microphone(&view, &id).await;
            button.set_disabled(false);
            if dialog("host-confirm").get_attribute("data-id").as_deref() == Some(&id)
                && let Err(error) = result
            {
                element("host-confirm-voice-status").set_text_content(Some(&error));
            }
        });
    });
    on(element("host-confirm-allow").as_ref(), "click", |_| {
        answer_host_confirmation(true);
    });
    on(element("host-confirm-deny").as_ref(), "click", |_| {
        answer_host_confirmation(false);
    });
    // Escape or any other dismissal is a "no", never a silent pending yes.
    on(element("host-confirm").as_ref(), "cancel", |event| {
        event.prevent_default();
        answer_host_confirmation(false);
    });
    for id in ["browser-use", "computer-use"] {
        let target = view.clone();
        on(element(id).as_ref(), "change", move |_| {
            render_host_status(&target.borrow().snapshot.host_controls);
        });
    }
    on(element("computer-use-setup").as_ref(), "click", |_| {
        spawn_local(async {
            if let Err(e) = call("set_up_computer_use", json!({})).await {
                message(e);
            }
        });
    });
    on(element("close-about").as_ref(), "click", |_| {
        dialog("about").close();
        if !dialog("panel").open() {
            let _ = resize(360., 360.);
        }
    });
    on(window().as_ref(), "notdot-about", |_| {
        let _ = resize(430., 540.);
        let _ = dialog("about").show_modal();
    });
    on(element("show-about").as_ref(), "click", |_| {
        let _ = dialog("about").show_modal();
    });
    on(element("refresh-usage").as_ref(), "click", |_| {
        spawn_local(async {
            match call("refresh_usage", json!({})).await {
                Err(e) => message(e),
                Ok(_) => {
                    if element("error")
                        .text_content()
                        .is_some_and(|text| text.starts_with("Usage unavailable:"))
                    {
                        element("error").set_text_content(None);
                    }
                }
            }
        });
    });
    on(element("check-updates").as_ref(), "click", |_| {
        spawn_local(async {
            if let Err(e) = call("check_updates", json!({})).await {
                message(e);
            }
        });
    });
    on(element("defer-update").as_ref(), "click", |_| {
        spawn_local(async {
            if let Err(e) = call("defer_update", json!({})).await {
                message(e);
            }
        });
    });
    let update_target = view.clone();
    on(element("install-update").as_ref(), "click", move |_| {
        // Hide the choice at once: a quick second click must not start a
        // second install and report "already in progress" over the download.
        // The status poll shows the buttons again if the install is refused.
        if element("install-update").has_attribute("hidden") {
            return;
        }
        for id in ["install-update", "defer-update"] {
            let _ = element(id).set_attribute("hidden", "");
        }
        let _ = element("check-updates")
            .dyn_into::<web_sys::HtmlElement>()
            .map(|button| button.focus());
        stop_audio(&update_target);
        spawn_local(async {
            if let Err(e) = call("install_update", json!({})).await {
                message(e);
            }
        });
    });
    let target = view.clone();
    on(window().as_ref(), "notdot-mute", move |_| {
        mute_capture(&target);
        target.borrow_mut().snapshot.settings.microphone_muted = true;
        input("microphone-muted").set_checked(true);
    });
    let target = view.clone();
    on(window().as_ref(), "notdot-settings", move |_| {
        open_panel(&target)
    });
    let updates_view = view.clone();
    on(window().as_ref(), "notdot-updates", move |_| {
        update_panel::open(&updates_view)
    });
    update_panel::install(&view);
    let target = view.clone();
    let focus_view = view.clone();
    on(document().as_ref(), "keydown", move |event| {
        if let Ok(key) = event.dyn_into::<web_sys::KeyboardEvent>()
            && matches!(
                key.key().as_str(),
                "Tab"
                    | "Enter"
                    | " "
                    | "Escape"
                    | ","
                    | "ArrowUp"
                    | "ArrowDown"
                    | "ArrowLeft"
                    | "ArrowRight"
            )
        {
            focus_view.borrow_mut().keyboard_navigation = true;
        }
    });
    let focus_view = view.clone();
    on(document().as_ref(), "pointerdown", move |_| {
        focus_view.borrow_mut().keyboard_navigation = false;
    });
    let focus_view = view.clone();
    on(window().as_ref(), "blur", move |_| {
        focus_view.borrow_mut().keyboard_navigation = false;
    });
    on(window().as_ref(), "keydown", move |e| {
        if let Ok(e) = e.dyn_into::<web_sys::KeyboardEvent>() {
            let modal = dialog("panel").open()
                || dialog("setup-panel").open()
                || overlay_open()
                || document()
                    .get_element_by_id("composer")
                    .is_some_and(|e| e.unchecked_into::<HtmlDialogElement>().open());
            let action = interaction::keyboard_action(
                &e.key(),
                e.repeat(),
                e.meta_key() || e.ctrl_key(),
                e.alt_key(),
                modal,
                cfg!(feature = "debug-ui"),
                target.borrow().snapshot.settings.wake_enabled,
            );
            if action == Some(interaction::KeyboardAction::Settings) {
                e.prevent_default();
                open_panel(&target);
                return;
            }
            if action == Some(interaction::KeyboardAction::Cancel) {
                let trial = onboarding::trial() && !modal;
                // Consume Escape only when it opens recovery. An existing
                // dialog must retain its normal Escape-to-close behaviour.
                if trial {
                    e.prevent_default();
                }
                stop_audio(&target);
                if trial {
                    onboarding::capture_ended(
                        "The conversation test was cancelled. Try again when you’re ready.",
                    );
                }
            }
            if action == Some(interaction::KeyboardAction::Voice) {
                e.prevent_default();
                let _ = target.borrow_mut().meter.unlock();
                let target = target.clone();
                spawn_local(async move {
                    if let Err(e) = voice(target.clone()).await {
                        target.borrow_mut().local_phase = None;
                        message(e);
                        open_panel(&target);
                    }
                });
            }
            #[cfg(feature = "debug-ui")]
            if e.key() == "Enter" && !dialog("panel").open() && !dialog("composer").open() {
                e.prevent_default();
                let _ = resize(430., 430.);
                let _ = dialog("composer").show_modal();
                let _ = element("text")
                    .unchecked_into::<web_sys::HtmlTextAreaElement>()
                    .focus();
            }
        }
    });
    let target = view.clone();
    on(element("close").as_ref(), "click", move |_| {
        close_panel(&target)
    });
    let target = view.clone();
    on(element("panel").as_ref(), "cancel", move |_| {
        target.borrow_mut().preview_hue = None;
        apply_theme(target.borrow().snapshot.settings.hue);
        let _ = resize(360., 360.);
    });
    #[cfg(feature = "debug-ui")]
    mount_debug(&view);
    let target = view.clone();
    on(input("hue").as_ref(), "input", move |_| {
        let hue = input("hue").value().parse::<u16>().unwrap_or(192).min(360);
        target.borrow_mut().preview_hue = Some(hue);
        apply_theme(hue);
    });
    let target = view.clone();
    on(element("codex-voice").as_ref(), "change", |_| {
        show_stt_fields()
    });
    on(element("stt-provider").as_ref(), "change", |_| {
        show_stt_fields();
    });
    on(element("save-stt-key").as_ref(), "click", |_| {
        let button = element("save-stt-key").unchecked_into::<web_sys::HtmlButtonElement>();
        let key = input("stt-key").value();
        if key.trim().is_empty() {
            element("stt-key-status").set_text_content(Some("Enter your Deepgram key first."));
            return;
        }
        button.set_disabled(true);
        spawn_local(async move {
            let result = call("save_deepgram_key", json!({"key":key})).await;
            button.set_disabled(false);
            match result {
                Ok(_) => {
                    input("stt-key").set_value("");
                    element("stt-key-status").set_text_content(Some("Deepgram key saved."));
                }
                Err(error) => element("stt-key-status").set_text_content(Some(&error)),
            }
        });
    });
    on(element("authorize-stt-key").as_ref(), "click", |_| {
        let _ = element("authorize-stt-key").set_attribute("disabled", "");
        element("stt-key-status").set_text_content(Some(
            "Approve your computer’s saved-key request. You do not need to enter the API key again.",
        ));
        spawn_local(async {
            match call("authorize_voice_key", json!({"provider":"deepgram"})).await {
                Ok(_) => message("Deepgram key access allowed."),
                Err(e) => message(e),
            }
            let _ = element("authorize-stt-key").remove_attribute("disabled");
        });
    });
    on(element("authorize-key").as_ref(), "click", |_| {
        let provider = select("provider").value();
        let _ = element("authorize-key").set_attribute("disabled", "");
        element("key-access-status")
            .set_text_content(Some("Approve your computer’s saved-key request. You do not need to enter the API key again."));
        spawn_local(async move {
            let result = call("authorize_voice_key", json!({"provider":provider})).await;
            let _ = element("authorize-key").remove_attribute("disabled");
            match result {
                Ok(_) => message("Your saved key is ready."),
                Err(e) => message(e),
            }
        });
    });
    on(element("load-voices").as_ref(), "click", move |_| {
        let view = target.clone();
        spawn_local(async move {
            if let Err(e) = load_catalog(view, false).await {
                message(e);
            }
        });
    });
    let target = view.clone();
    on(element("more-voices").as_ref(), "click", move |_| {
        let view = target.clone();
        spawn_local(async move {
            if let Err(e) = load_catalog(view, true).await {
                message(e);
            }
        });
    });
    let target = view.clone();
    on(element("provider").as_ref(), "change", move |_| {
        target.borrow_mut().voices.clear();
        target.borrow_mut().next_cursor = None;
        render_voice_options(&target, "", "");
        input("voice-search").set_value("");
        message("Enter this backend's key, then load voices.");
    });
    let target = view.clone();
    on(element("voice-results").as_ref(), "click", |event| {
        let Some(button) = event
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        else {
            return;
        };
        let Some(id) = button.get_attribute("data-voice-id") else {
            return;
        };
        select("voice").set_value(&id);
        element("voice-value").set_text_content(button.text_content().as_deref());
        let _ = element("preview-voice").remove_attribute("disabled");
        element("voice-info").set_text_content(button.get_attribute("data-description").as_deref());
        close_voice_picker();
        let _ = element("voice-toggle")
            .unchecked_into::<web_sys::HtmlElement>()
            .focus();
    });
    on(element("voice-toggle").as_ref(), "click", |_| {
        if element("voice-popup").has_attribute("hidden") {
            let _ = element("voice-popup").remove_attribute("hidden");
            let _ = element("voice-toggle").set_attribute("aria-expanded", "true");
            if !element("voice-search-label").has_attribute("hidden") {
                let _ = input("voice-search").focus();
            }
        } else {
            close_voice_picker();
        }
    });
    on(element("voice-popup").as_ref(), "keydown", |event| {
        if let Ok(key) = event.dyn_into::<web_sys::KeyboardEvent>() {
            if key.key() == "Escape" {
                key.prevent_default();
                key.stop_propagation();
                close_voice_picker();
                let _ = element("voice-toggle")
                    .unchecked_into::<web_sys::HtmlElement>()
                    .focus();
            } else if key.key() == "ArrowDown"
                && key
                    .target()
                    .is_some_and(|t| t == element("voice-search").into())
            {
                key.prevent_default();
                if let Some(first) = element("voice-results").first_element_child() {
                    let _ = first.unchecked_into::<web_sys::HtmlElement>().focus();
                }
            }
        }
    });
    on(element("voice-search").as_ref(), "input", move |_| {
        let generation = {
            let mut v = target.borrow_mut();
            v.catalog_generation += 1;
            v.catalog_generation
        };
        let view = target.clone();
        let callback = Closure::once(move || {
            if view.borrow().catalog_generation == generation {
                spawn_local(async move {
                    if let Err(e) = load_catalog(view, false).await {
                        message(e);
                    }
                });
            }
        });
        let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(
            callback.as_ref().unchecked_ref(),
            300,
        );
        callback.forget();
    });
    let target = view.clone();
    on(element("voice").as_ref(), "change", move |_| {
        let id = select("voice").value();
        let view = target.borrow();
        element("voice-info").set_text_content(
            view.voices
                .iter()
                .find(|v| v.id == id)
                .map(|v| v.description.as_str()),
        );
    });
    let target = view.clone();
    on(element("preview-voice").as_ref(), "click", move |_| {
        let id = select("voice").value();
        if id.is_empty() {
            message("Choose a voice first");
            return;
        }
        stop_audio(&target);
        let _ = target.borrow_mut().meter.unlock();
        let generation = target.borrow().generation;
        target.borrow_mut().local_phase = Some("synthesizing");
        let view = target.clone();
        let provider = select("provider").value();
        element("voice-info").set_text_content(Some("Preparing preview…"));
        spawn_local(async move {
            let result = async {
                let clip = call("preview_voice", json!({"provider":provider,"voiceId":id})).await?;
                play_encoded(view.clone(), clip, generation).await
            }
            .await;
            if view.borrow().generation == generation {
                view.borrow_mut().local_phase = None;
            }
            if view.borrow().generation == generation {
                match result {
                    Ok(()) => element("voice-info").set_text_content(Some("Playing preview")),
                    Err(e) => message(e),
                }
            }
        });
    });
    on(element("panel-drag").as_ref(), "pointerdown", |event| {
        if let Ok(pointer) = event.dyn_into::<web_sys::MouseEvent>()
            && pointer.button() == 0
        {
            pointer.prevent_default();
            spawn_local(async {
                let _ = JsFuture::from(drag()).await;
            });
        }
    });
    for field in [
        "name",
        "daily-limit",
        "followup-gap",
        "quiet-start",
        "quiet-end",
    ] {
        on(element(field).as_ref(), "invalid", |event| {
            if let Some(target) = event
                .target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                && let Ok(Some(section)) = target.closest("details.settings-section")
            {
                let _ = section.set_attribute("open", "");
            }
        });
    }
    on(element("settings").as_ref(), "keydown", |event| {
        if let Ok(key) = event.dyn_into::<web_sys::KeyboardEvent>()
            && key.key() == "Enter"
            && !key
                .target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                .is_some_and(|e| matches!(e.tag_name().as_str(), "BUTTON" | "SUMMARY"))
        {
            key.prevent_default();
        }
    });
    let target = view.clone();
    let models_view = view.clone();
    on(element("default-model").as_ref(), "click", move |_| {
        select("model").set_value("gpt-6.1-terra");
        render_model_cards(&models_view);
        render_efforts(&models_view, "medium", false);
        element("model-status").set_text_content(Some("Terra · Medium selected. Save to apply."));
    });
    on(element("intelligence-section").as_ref(), "toggle", |_| {
        let open = element("intelligence-section").has_attribute("open");

        // Settings search opens matching disclosures programmatically. Keep
        // the caret in that search rather than stealing the remaining input.
        if open && input("settings-search").value().trim().is_empty() {
            let _ = input("model-search").focus();
        }
    });
    on(element("intelligence-done").as_ref(), "click", |_| {
        close_intelligence_picker();
        let _ = element("intelligence-toggle")
            .unchecked_into::<web_sys::HtmlElement>()
            .focus();
    });
    on(
        element("intelligence-picker").as_ref(),
        "keydown",
        |event| {
            if let Ok(key) = event.dyn_into::<web_sys::KeyboardEvent>()
                && key.key() == "Escape"
            {
                key.prevent_default();
                key.stop_propagation();
                close_intelligence_picker();
                let _ = element("intelligence-toggle")
                    .unchecked_into::<web_sys::HtmlElement>()
                    .focus();
            }
        },
    );
    let models_view = view.clone();
    on(element("model-search").as_ref(), "input", move |_| {
        filter_model_cards(&models_view)
    });
    let models_view = view.clone();
    on(element("model-options").as_ref(), "change", move |event| {
        if let Some(radio) = event
            .target()
            .and_then(|t| t.dyn_into::<HtmlInputElement>().ok())
        {
            select("model").set_value(&radio.value());
            let effort = select("effort").value();
            render_efforts(&models_view, &effort, true);
        }
    });
    let models_view = view.clone();
    on(element("effort-options").as_ref(), "change", move |event| {
        if let Some(radio) = event
            .target()
            .and_then(|t| t.dyn_into::<HtmlInputElement>().ok())
        {
            select("effort").set_value(&radio.value());
            render_effort_description(&models_view);
        }
    });
    let models_view = view.clone();
    on(element("refresh-models").as_ref(), "click", move |_| {
        let model = select("model").value();
        let effort = select("effort").value();
        refresh_models(&models_view, model, effort);
    });
    on(element("start-at-login").as_ref(), "change", |_| {
        select("startup").set_disabled(!input("start-at-login").checked());
    });
    on(element("settings").as_ref(), "submit", move |e| {
        e.prevent_default();
        let mut settings = target.borrow().snapshot.settings.clone();
        settings.name = input("name").value();
        if !select("model").disabled() {
            let model = select("model").value();
            let effort = select("effort").value();
            if model.is_empty() || effort.is_empty() {
                message("Choose an available model and effort before saving.");
                return;
            }
            settings.model = model;
            settings.effort = effort;
        }
        settings.hue = input("hue").value().parse().unwrap_or(192);
        settings.voice_id = select("voice").value();
        if !target.borrow().snapshot.connected_mode || settings.voice_provider != "local" {
            settings.voice_provider = select("provider").value();
        }
        settings.voice_name = element("voice-value").text_content().unwrap_or_default();
        if settings.voice_id.is_empty() {
            settings.voice_name.clear();
        }
        settings.speech_language = select("speech-language").value();
        settings.stt_provider = select("stt-provider").value();
        settings.codex_voice = input("codex-voice").checked();
        settings.memory_enabled = input("memory").checked();
        if !element("history-warning").has_attribute("hidden")
            && !input("history-confirm").checked()
        {
            settings_navigation::reveal("memory-section");
            message("Confirm the shorter history period before saving.");
            let _ = input("history-confirm").focus();
            return;
        }
        let period = select("conversation-history").value();
        settings.conversation_history = period != "off";
        settings.history_days = period.parse().unwrap_or(0);
        settings.session_control = if input("session-direct").checked() {
            "when_asked"
        } else if input("session-confirm").checked() {
            "confirm"
        } else {
            "read_only"
        }
        .into();
        let minutes = |id: &str| {
            let value = input(id).value();
            let (h, m) = value.split_once(':').unwrap_or(("0", "0"));
            h.parse::<u16>().unwrap_or(0) * 60 + m.parse::<u16>().unwrap_or(0)
        };
        settings.task_notifications = input("task-notifications").checked();
        settings.initiative = json!({"behaviour":select("behaviour").value(),"quiet_start":minutes("quiet-start"),"quiet_end":minutes("quiet-end"),"daily_limit":input("daily-limit").value().parse::<u8>().unwrap_or(3),"gap_minutes":input("followup-gap").value().parse::<u16>().unwrap_or(60)});
        settings.startup = if input("start-at-login").checked() {
            select("startup").value()
        } else {
            "manual".into()
        };
        settings.open_desktop = input("open-desktop").checked();
        settings.automatic_updates = input("automatic-updates").checked();
        settings.followup_enabled = input("followup-enabled").checked();
        settings.followup_seconds = input("followup-seconds").value().parse().unwrap_or(8);
        settings.wake_enabled = input("wake-enabled").checked();
        settings.wake_name_only = select("wake-phrase").value() == "name";
        settings.microphone_muted = input("microphone-muted").checked();
        settings.interrupt_enabled = input("interrupt-enabled").checked();
        settings.live_web_search = input("live-web-search").checked();
        settings.browser_use = input("browser-use").checked();
        settings.computer_use = input("computer-use").checked();
        settings.onboarding_complete = target.borrow().snapshot.settings.onboarding_complete;
        let key = input("key").value();
        let stt_key = input("stt-key").value();
        let target = target.clone();
        spawn_local(async move {
            match call(
                "save_settings",
                json!({"settings":settings,"key":key,"sttKey":stt_key,"validateModel":!select("model").disabled()}),
            )
            .await
            {
                Ok(_) => {
                    input("key").set_value("");
                    input("stt-key").set_value("");
                    message("");
                    target.borrow_mut().snapshot.settings = settings;
                    close_panel(&target);
                    if !target.borrow().snapshot.settings.onboarding_complete {onboarding::open();}
                }
                Err(e) => message(e),
            }
        });
    });
    on(element("memories").as_ref(), "click", |_| {
        spawn_local(async {
            if let Err(e) = review_memories().await {
                message(e);
            }
        });
    });
    on(element("review-followups").as_ref(), "click", |_| {
        spawn_local(async {
            if let Err(e) = review_followups().await {
                message(e);
            }
        });
    });
    on(element("followups").as_ref(), "click", |e| {
        let Some(t) = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        else {
            return;
        };
        let (Some(id), Some(action)) = (
            t.get_attribute("data-followup-id"),
            t.get_attribute("data-action"),
        ) else {
            return;
        };
        spawn_local(async move {
            match call("followup_action", json!({"id":id,"action":action})).await {
                Ok(_) => {
                    if let Err(e) = review_followups().await {
                        message(e);
                    }
                }
                Err(e) => message(e),
            }
        });
    });
    on(element("notes").as_ref(), "click", |e| {
        let Some(target) = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        else {
            return;
        };
        let Some(id) = target.get_attribute("data-memory-id") else {
            return;
        };
        let action = target
            .get_attribute("data-action")
            .unwrap_or_else(|| "forget".into());
        if action == "edit" {
            if let Some(editor) = document().get_element_by_id(&format!("edit-{id}")) {
                let _ = editor.remove_attribute("hidden");
                if let Some(editor) = editor.dyn_ref::<web_sys::HtmlTextAreaElement>() {
                    let _ = editor.focus();
                }
            }
            return;
        }
        let content = document()
            .get_element_by_id(&format!("edit-{id}"))
            .and_then(|e| e.dyn_into::<web_sys::HtmlTextAreaElement>().ok())
            .map(|e| e.value())
            .unwrap_or_default();
        spawn_local(async move {
            match call(
                if action == "save" {
                    "edit_memory"
                } else {
                    "forget"
                },
                json!({"id":id,"content":content}),
            )
            .await
            {
                Ok(_) => {
                    message(if action == "save" {
                        "Memory corrected. Your version takes precedence."
                    } else {
                        "Memory and derived summaries forgotten."
                    });
                    if let Err(e) = review_memories().await {
                        message(e);
                    }
                }
                Err(e) => message(e),
            }
        });
    });
    on(element("maintain").as_ref(), "click", |_| {
        spawn_local(async {
            match call("maintain_memory", json!({})).await {
                Ok(_) => {
                    message("Memories tidied. Checking for useful summaries…");
                    if let Err(e) = review_memories().await {
                        message(e);
                    }
                }
                Err(e) => message(e),
            }
        });
    });
    notes_panel::install();
    notes_panel::install_history(view.clone());
    interruption::install(&view);
    on(element("reset-memory").as_ref(), "click", |_| {
        let _ = element("reset-memory-confirm").remove_attribute("hidden");
        if let Some(button) = element("cancel-memory-reset").dyn_ref::<web_sys::HtmlElement>() {
            let _ = button.focus();
        }
    });
    on(element("cancel-memory-reset").as_ref(), "click", |_| {
        let _ = element("reset-memory-confirm").set_attribute("hidden", "");
        if let Some(button) = element("reset-memory").dyn_ref::<web_sys::HtmlElement>() {
            let _ = button.focus();
        }
    });
    let reset_view = view.clone();
    on(
        element("confirm-memory-reset").as_ref(),
        "click",
        move |_| {
            stop_audio(&reset_view);
            let _ = element("confirm-memory-reset").set_attribute("disabled", "");
            let _ = element("cancel-memory-reset").set_attribute("disabled", "");
            element("reset-memory-status")
                .set_text_content(Some("Resetting memory and restarting notdot…"));
            reset_view.borrow_mut().local_phase = Some("resetting");
            let view = reset_view.clone();
            spawn_local(async move {
                if let Err(e) = call("reset_memory", json!({"confirmed":true})).await {
                    view.borrow_mut().local_phase = None;
                    let _ = element("confirm-memory-reset").remove_attribute("disabled");
                    let _ = element("cancel-memory-reset").remove_attribute("disabled");
                    element("reset-memory-status").set_text_content(Some(&e));
                }
            });
        },
    );
    on(element("clear-key").as_ref(), "click", |_| {
        spawn_local(async {
            match call("clear_voice_key", json!({})).await {
                Ok(_) => message("Voice key removed"),
                Err(e) => message(e),
            }
        });
    });
    let reconnect_view = view.clone();
    on(element("retry").as_ref(), "click", move |_| {
        stop_audio(&reconnect_view);
        spawn_local(async {
            if let Err(e) = call("reconnect", json!({})).await {
                message(e);
            }
        });
    });
    for id in ["session-read", "session-confirm", "session-direct"] {
        on(element(id).as_ref(), "change", |_| render_session_mode());
    }
    on(element("followup-enabled").as_ref(), "change", |_| {
        render_followup_settings()
    });
    on(element("followup-seconds").as_ref(), "input", |_| {
        render_followup_settings()
    });
    on(element("name").as_ref(), "input", |_| render_wake_phrase());
    on(element("wake-phrase").as_ref(), "change", |_| {
        render_wake_phrase()
    });
    let muted_view = view.clone();
    on(element("microphone-muted").as_ref(), "change", move |_| {
        let muted = input("microphone-muted").checked();
        if muted {
            mute_capture(&muted_view);
        }
        muted_view.borrow_mut().snapshot.settings.microphone_muted = muted;
        spawn_local(async move {
            if let Err(e) = call("set_microphone_muted", json!({"muted":muted})).await {
                message(e);
            }
        });
    });
    let capture_view = view.clone();
    let capture_callback = Closure::<dyn FnMut(JsValue)>::new(move |payload: JsValue| {
        let Ok(event) = serde_wasm_bindgen::from_value::<Value>(payload) else {
            return;
        };
        let owner = capture_view.clone();
        let generation = owner.borrow().generation;
        spawn_local(async move {
            let Ok(value) = call("capture_status", json!({})).await else {
                return;
            };
            let Ok(wake) = serde_wasm_bindgen::from_value::<Value>(value) else {
                return;
            };
            if owner.borrow().generation != generation {
                return;
            }
            let token = event["token"].as_str().unwrap_or("");
            if matches!(event["phase"].as_str(), Some("empty" | "cancelled"))
                && owner.borrow().capture_token.as_deref() == Some(token)
            {
                let failure =
                    (wake["capture_token"] == token && wake["phase"] == "error").then(|| {
                        wake["message"]
                            .as_str()
                            .unwrap_or("Microphone could not continue")
                            .to_owned()
                    });
                stop_audio(&owner);
                owner.borrow_mut().update_listening = None;
                let notice = failure.as_deref().unwrap_or(if event["phase"] == "empty" {
                    "I didn’t hear a request. Check your microphone, then try a conversation again."
                } else {
                    "The conversation test was cancelled. Try again when you’re ready."
                });
                if !onboarding::capture_ended(notice)
                    && let Some(failure) = failure
                {
                    message(failure);
                    open_panel(&owner);
                }
                return;
            }
            if wake["capture_token"] != token {
                return;
            }
            let ready = {
                let snapshot = owner.borrow().snapshot.clone();
                wake_ready(&owner, &snapshot)
            };
            if wake["phase"] == "capturing" && ready {
                let mut v = owner.borrow_mut();
                if wake["manual"] == true && !reflect_manual_capture_ready(&mut v, &wake) {
                    return;
                }
                if wake["manual"] != true && v.last_capture_cue != token {
                    let _ = v.meter.wake_cue();
                    v.last_capture_cue = token.into();
                }
                v.capture_feedback_events += 1;
                v.capture_token = Some(token.into());
                v.snapshot.wake = wake;
                v.last_poll_at = 0.;
            } else if wake["phase"] == "ready" {
                owner.borrow_mut().last_poll_at = 0.;
            }
        });
    });
    let subscription = listen_capture(capture_callback.as_ref().unchecked_ref());
    spawn_local(async move {
        let _ = JsFuture::from(subscription).await;
    });
    capture_callback.forget();
    let target = view.clone();
    let first = Rc::new(RefCell::new(true));
    let tick = Closure::<dyn FnMut(bool)>::new(move |notified: bool| {
        {
            let mut v = target.borrow_mut();
            let now = js_sys::Date::now();
            let fast = v.conversation.active()
                || (v.snapshot.settings.wake_enabled || v.native_manual)
                    && v.snapshot.window_visible
                    && matches!(
                        v.snapshot.wake["phase"].as_str(),
                        Some("listening" | "capturing")
                    );
            // Check each existing tick only while waiting for the opening
            // sentence. Do not poll rapidly through long jobs or idle time.
            let opening = v.voice_pending
                && v.reply_timing.synthesis.is_none()
                && v.reply_timing
                    .submitted
                    .is_some_and(|t| conversation_now() - t < 10_000.);
            let interval = if opening {
                0.
            } else if fast {
                200.
            } else {
                500.
            };
            // A reply event can arrive while a stale snapshot is in flight.
            // Coalesce signals and refresh immediately after the pending read.
            if v.polling {
                v.opening_pending |= notified;
                return;
            }
            if !notified && now >= v.last_poll_at && now - v.last_poll_at < interval {
                return;
            }
            v.last_poll_at = now;
            v.polling = true;
        }
        let target = target.clone();
        let first = first.clone();
        spawn_local(async move {
            let requested_at = js_sys::Date::now();
            match call("snapshot", json!({})).await.and_then(|v| {
                serde_wasm_bindgen::from_value::<Snapshot>(v).map_err(|e| e.to_string())
            }) {
                Ok(mut snapshot) => {
                    let previous_profile = target.borrow().snapshot.profile_id.clone();
                    if !previous_profile.is_empty() && previous_profile != snapshot.profile_id {
                        // Another person's notes, memories or backup must not stay on screen.
                        notes_panel::reset();
                        let capturing = {
                            let v = target.borrow();
                            v.capture_token.as_deref() == snapshot.wake["capture_token"].as_str()
                                && v.capture_token.is_some()
                                && v.audio.is_none()
                                && matches!(
                                    snapshot.wake["phase"].as_str(),
                                    Some("capturing" | "ready")
                                )
                        };
                        if capturing {
                            let mut v = target.borrow_mut();
                            v.speech_queue = Default::default();
                            v.reply_turn.clear();
                            v.voice_pending = false;
                        } else {
                            stop_audio(&target);
                        }
                        target.borrow_mut().conversation.close();
                    }
                    if target.borrow().conversation.active()
                        && !followup_allowed(&target, &snapshot)
                    {
                        stop_audio(&target);
                    }
                    // Polling is a backstop if the capture-start event is lost.
                    reflect_manual_capture_ready(&mut target.borrow_mut(), &snapshot.wake);
                    let allowed = followup_allowed(&target, &snapshot);
                    let start_followup = if target.borrow().conversation.listening() {
                        false
                    } else {
                        target
                            .borrow_mut()
                            .conversation
                            .poll(conversation_now(), allowed)
                    };
                    if start_followup {
                        let companion = target.clone();
                        spawn_local(async move {
                            if let Err(error) = voice_inner(companion.clone(), true).await {
                                stop_audio(&companion);
                                message(error);
                            }
                        });
                    }
                    if !snapshot.window_visible && target.borrow().confirmation_listening.is_some()
                    {
                        stop_audio(&target);
                    }
                    if snapshot.settings.microphone_muted
                        != target.borrow().snapshot.settings.microphone_muted
                    {
                        if snapshot.settings.microphone_muted {
                            mute_capture(&target);
                        }
                        input("microphone-muted").set_checked(snapshot.settings.microphone_muted);
                    }
                    if snapshot.wake["phase"] == "capturing" && !snapshot.settings.microphone_muted
                    {
                        let token = snapshot.wake["capture_token"]
                            .as_str()
                            .unwrap_or("")
                            .to_owned();
                        let mut v = target.borrow_mut();
                        if snapshot.wake["manual"] != true && v.last_capture_cue != token {
                            let _ = v.meter.wake_cue();
                            v.last_capture_cue = token.clone();
                        }
                        if snapshot.wake["manual"] != true
                            || (v.native_manual
                                && v.capture_token.as_deref() == Some(token.as_str()))
                        {
                            v.capture_token = Some(token);
                        }
                    }
                    if target.borrow().native_manual && snapshot.wake["phase"] == "error" {
                        let error = snapshot.wake["message"]
                            .as_str()
                            .unwrap_or("Microphone could not start")
                            .to_owned();
                        stop_audio(&target);
                        message(error);
                        open_panel(&target);
                    }
                    let ready = wake_ready(&target, &snapshot);
                    let interrupt_capture = {
                        let v = target.borrow();
                        v.interrupt_hold.is_some()
                            && v.capture_token.as_deref() == snapshot.wake["capture_token"].as_str()
                            && v.local_phase != Some("transcribing")
                    };
                    let wake_id = if ready || interrupt_capture {
                        snapshot.wake["request_id"].as_u64()
                    } else {
                        None
                    };
                    interruption::tick(&target, &snapshot);
                    element("wake-status").set_text_content(Some(wake_hint(&snapshot)));
                    let health = if snapshot.wake["phase"] == "listening"
                        && let Some(warning) = snapshot.wake["fallback_warning"].as_str()
                    {
                        format!("Wake listening is active. {warning}")
                    } else {
                        String::new()
                    };
                    element("wake-health").set_text_content(Some(&health));
                    let orb = element("orb");
                    let wake_mode = snapshot.settings.wake_enabled;
                    let _ = orb.set_attribute("role", if wake_mode { "img" } else { "button" });
                    let _ = orb.set_attribute(
                        "aria-keyshortcuts",
                        if wake_mode {
                            "Meta+, Control+, Escape"
                        } else {
                            "Enter Space Meta+, Control+, Escape"
                        },
                    );
                    let _ = orb.set_attribute("aria-label", if wake_mode { "notdot wake-word companion. Say your wake phrase to speak. Right-click or Command/Control plus comma opens Settings. Escape cancels." } else { "notdot voice companion. Enter or Space to speak. Command or Control plus comma opens Settings. Escape stops." });
                    if target.borrow().conversation.listening() {
                        let _ = orb.set_attribute("aria-label", "Listening for a follow-up. Say your request or That’s all to stop. Escape cancels.");
                    }
                    interruption::label(&target, &snapshot);
                    let _ = element("orb").set_attribute(
                        "title",
                        if target.borrow().conversation.listening() {
                            "Listening for a follow-up · say That’s all to stop"
                        } else if interruption::reply_hint(&target.borrow(), &snapshot) {
                            interruption::REPLY_HINT
                        } else if snapshot.settings.microphone_muted {
                            "Microphone muted"
                        } else if snapshot.wake["phase"] == "listening" {
                            snapshot.wake["phrase"].as_str().unwrap_or("Wake listening")
                        } else if snapshot.settings.wake_enabled {
                            wake_hint(&snapshot)
                        } else {
                            "Click to speak · right-click for Settings"
                        },
                    );
                    if let Some(id) = wake_id {
                        target.borrow_mut().local_phase = Some("transcribing");
                        let generation = target.borrow().generation;
                        let companion = target.clone();
                        spawn_local(async move {
                            if let Err(e) = wake_request(companion.clone(), id, generation).await
                                && companion.borrow().generation == generation
                            {
                                stop_audio(&companion);
                                message(e);
                                open_panel(&companion);
                            }
                        });
                    } else {
                        let ready = ready || speakers::recording();
                        let _ = call("wake_activity", json!({"ready":ready})).await;
                    }
                    if snapshot.connected_mode && element("connected-voice").has_attribute("hidden")
                    {
                        for id in [
                            "setup-open",
                            "codex-voice-row",
                            "codex-fallback",
                            "recognition-row",
                            "deepgram-settings",
                            "language-row",
                        ] {
                            let _ = element(id).set_attribute("hidden", "");
                        }
                        for id in ["connected-voice", "connected-status"] {
                            let _ = element(id).remove_attribute("hidden");
                        }
                        if snapshot.settings.voice_provider == "local" {
                            let _ = element("panel").set_attribute("data-local-voice", "");
                            element("settings-category-codex").set_text_content(Some("Local"));
                            element("connected-voice").set_text_content(Some("Local mode · MLX Whisper recognises English on this Mac. Samantha speaks your replies."));
                            element("connected-status").set_text_content(Some("Local mode uses Ollama on this Mac. If it stops, open Ollama and reconnect. Your questions stay on this Mac."));
                            element("retry").set_text_content(Some("Reconnect to Ollama"));
                            for (id, text) in [
                                ("voice-summary", "English · Samantha"),
                                ("connection-summary", "On this Mac"),
                            ] {
                                element(id).set_text_content(Some(text));
                            }
                            let preview = element("preview-voice");
                            let _ = preview.set_attribute("aria-label", "Preview Samantha");
                            preview.set_text_content(Some("Preview Samantha"));
                            element("wake-privacy").set_text_content(Some(
                                "Listen for the wake phrase and recognise speech on this Mac.",
                            ));
                            element("followup-privacy").set_text_content(Some("After each reply, listen briefly on this Mac. Say “That’s all” or press Escape to stop."));
                            element("interrupt-description").set_text_content(Some("Keep the microphone on while notdot speaks. Say “Stop” or “Actually…” without the wake phrase. This Mac processes your interruption."));
                            element("notes-privacy").set_text_content(Some("Say “Make a shopping list” or “Take a note”. This Mac transcribes your dictation and stores your notes."));
                            let _ = element("local-model-info").remove_attribute("hidden");
                        } else {
                            element("retry").set_text_content(Some("Sign in with ChatGPT"));
                        }
                    }
                    let speak = {
                        let v = target.borrow();
                        if v.recording.is_some() {
                            snapshot.phase = "listening".into();
                        }
                        v.voice_pending && !v.speech_worker
                    };
                    if let Some(reply) = document().get_element_by_id("reply") {
                        reply.set_text_content(Some(
                            snapshot.error.as_deref().unwrap_or(&snapshot.reply),
                        ));
                    }
                    if let Some(error) = &snapshot.error {
                        element("error").set_text_content(Some(error));
                    }
                    if input("key").value().is_empty() {
                        input("key").set_placeholder(if snapshot.key_checking {
                            "Checking OS keychain…"
                        } else if snapshot.key_configured {
                            "Key saved · leave blank to keep"
                        } else {
                            "New key, or use a saved key below"
                        });
                    }
                    element("followup-status").set_text_content(Some(&format!(
                        "{} available follow-ups. {}",
                        snapshot.initiative["available"].as_u64().unwrap_or(0),
                        snapshot.initiative["error"].as_str().unwrap_or("")
                    )));
                    let _ = element("authorize-key")
                        .toggle_attribute_with_force("hidden", snapshot.key_authorized);
                    let status = element("codex-voice-status");
                    let line = snapshot.codex_voice_status.as_deref().unwrap_or_default();
                    if status.text_content().as_deref() != Some(line) {
                        status.set_text_content(Some(line));
                    }
                    if !element("authorize-stt-key").has_attribute("disabled") {
                        element("stt-key-status").set_text_content(Some(if snapshot.stt_ready && snapshot.settings.stt_provider=="deepgram" {"Deepgram is ready."}else{"Already saved a Deepgram key? Allow access above. Otherwise, enter a new key."}));
                    }
                    if !element("authorize-key").has_attribute("disabled") {
                        element("key-access-status").set_text_content(Some(if snapshot.key_authorized {"Your saved key is ready."} else if snapshot.key_checking {"Checking your saved key…"} else {"Already saved a key? Allow access above; you do not need to enter it again."}));
                    }
                    element("memory-status")
                        .set_text_content(snapshot.learning["message"].as_str());
                    element("about-version")
                        .set_text_content(Some(&format!("Version {}", snapshot.version)));
                    // A status region re-announces replaced text, so only write changes.
                    if element("update-status").text_content().as_deref()
                        != Some(snapshot.updates.message.as_str())
                    {
                        element("update-status").set_text_content(Some(&snapshot.updates.message));
                    }
                    let controls = update_panel::controls(
                        &snapshot.updates.phase,
                        snapshot.updates.received,
                        snapshot.updates.total,
                    );
                    let _ = element("install-update")
                        .toggle_attribute_with_force("hidden", !controls.install);
                    let _ = element("defer-update")
                        .toggle_attribute_with_force("hidden", !controls.later);
                    let updating = matches!(
                        snapshot.updates.phase.as_str(),
                        "downloading" | "installing"
                    );
                    let _ =
                        element("update-progress").toggle_attribute_with_force("hidden", !updating);
                    element("update-progress-label")
                        .set_text_content(Some(&snapshot.updates.message));
                    match controls.progress {
                        update_panel::Progress::Percent(percent) => {
                            let _ =
                                element("update-bar").set_attribute("value", &percent.to_string());
                        }
                        _ => {
                            let _ = element("update-bar").remove_attribute("value");
                        }
                    }
                    update_panel::render(&snapshot.updates, requested_at);
                    if target.borrow().quota_display.as_ref() != Some(&snapshot.quota) {
                        render_usage(&snapshot.quota);
                        target.borrow_mut().quota_display = Some(snapshot.quota.clone());
                    }
                    let usage_notice = {
                        let v = target.borrow();
                        let ready = snapshot.phase == "idle"
                            && snapshot.wake["phase"] != "capturing"
                            && snapshot.window_visible
                            && !speak
                            && !v.conversation.active()
                            && !v.voice_pending
                            && v.local_phase.is_none()
                            && v.recording.is_none()
                            && !overlay_open()
                            && (snapshot.quota["fault"].is_object() || !dialog("panel").open())
                            && v.audio.as_ref().is_none_or(|a| a.paused() || a.ended())
                            && js_sys::Date::now() >= v.quota_retry_at;
                        if ready {
                            snapshot.quota["notice_id"].as_str().map(str::to_owned)
                        } else {
                            None
                        }
                    };
                    let announce = {
                        let v = target.borrow();
                        usage_notice.is_none()
                            && snapshot.wake["phase"] != "capturing"
                            && snapshot.updates.prompt
                            && snapshot.phase == "idle"
                            && !speak
                            && !v.conversation.active()
                            && !v.voice_pending
                            && v.local_phase.is_none()
                            && v.recording.is_none()
                            && !dialog("panel").open()
                            && !overlay_open()
                            && v.audio.as_ref().is_none_or(|a| a.paused() || a.ended())
                            && v.update_announced != snapshot.updates.version
                    };
                    let followup = {
                        let v = target.borrow();
                        if usage_notice.is_none()
                            && !announce
                            && snapshot.phase == "idle"
                            && snapshot.window_visible
                            && !snapshot.settings.microphone_muted
                            && snapshot.session_pending.is_none()
                            && snapshot.settings_pending.is_none()
                            && snapshot.learning["confirmation"].is_null()
                            && snapshot.wake["phase"] != "capturing"
                            && !speak
                            && !v.conversation.active()
                            && !v.voice_pending
                            && v.local_phase.is_none()
                            && v.recording.is_none()
                            && !dialog("panel").open()
                            && !overlay_open()
                            && v.audio.as_ref().is_none_or(|a| a.paused() || a.ended())
                        {
                            snapshot.initiative["announce"].as_str().map(str::to_owned)
                        } else {
                            None
                        }
                    };
                    let memory_check = {
                        let v = target.borrow();
                        if followup.is_none()
                            && usage_notice.is_none()
                            && !announce
                            && snapshot.phase == "idle"
                            && snapshot.window_visible
                            && snapshot.key_configured
                            && !matches!(
                                snapshot.updates.phase.as_str(),
                                "downloading" | "installing"
                            )
                            && !snapshot.settings.microphone_muted
                            && !v.conversation.active()
                            && !v.voice_pending
                            && v.local_phase.is_none()
                            && v.recording.is_none()
                            && !v.native_manual
                            && v.confirmation_listening.is_none()
                            && snapshot.wake["phase"] != "capturing"
                            && !dialog("panel").open()
                            && !overlay_open()
                            && v.audio.as_ref().is_none_or(|a| a.paused() || a.ended())
                        {
                            snapshot
                                .settings_pending
                                .clone()
                                .or_else(|| snapshot.session_pending.clone())
                                .or_else(|| {
                                    snapshot.learning["confirmation"]
                                        .as_str()
                                        .map(str::to_owned)
                                })
                        } else {
                            None
                        }
                    };
                    if dialog("panel").open()
                        && !target.borrow().model_refreshing
                        && js_sys::Date::now() >= target.borrow().model_refresh_at
                    {
                        let model = select("model").value();
                        let effort = select("effort").value();
                        refresh_models(&target, model, effort);
                    }
                    if !dialog("panel").open()
                        && target.borrow().snapshot.settings.hue != snapshot.settings.hue
                    {
                        apply_theme(snapshot.settings.hue);
                    }
                    let onboard = !snapshot.settings.onboarding_complete;
                    render_host_confirmation(
                        target.borrow().snapshot.host_confirmation.as_ref(),
                        snapshot.host_confirmation.as_ref(),
                    );
                    if dialog("panel").open()
                        && target.borrow().snapshot.host_controls != snapshot.host_controls
                    {
                        render_host_status(&snapshot.host_controls);
                    }
                    target.borrow_mut().snapshot = snapshot;
                    let recovery = target.borrow().snapshot.setup_required;
                    if !recovery {
                        target.borrow_mut().setup_prompted = false;
                    }
                    if recovery
                        && !target.borrow().setup_prompted
                        && !dialog("panel").open()
                        && !dialog("setup-panel").open()
                    {
                        target.borrow_mut().setup_prompted = true;
                        onboarding::open();
                    }

                    if !target.borrow().initialized {
                        apply_theme(target.borrow().snapshot.settings.hue);
                        target.borrow_mut().initialized = true;
                        let _ = element("orb").set_attribute("data-ready", "true");
                        // Expose the native input centre only after the saved
                        // appearance has arrived, including on first launch.
                        let _ = call("orb_input_mode", json!({"collapsed": !onboard && document().query_selector("dialog[open]").ok().flatten().is_none()})).await;
                    }
                    if *first.borrow() {
                        *first.borrow_mut() = false;
                        if onboard {
                            onboarding::open();
                        }
                    }
                    if let Some(id) = memory_check {
                        let companion = target.clone();
                        let generation = companion.borrow().generation;
                        {
                            let mut v = companion.borrow_mut();
                            // Once a proposal owns cancellation, starting its
                            // answer capture must not stop the original request.
                            if id.starts_with("session-") {
                                v.request_id = None;
                            }
                            v.confirmation_listening = Some(id.clone());
                            v.consent_heard_voice = false;
                            v.consent_silence = None;
                            v.local_phase = Some("announcing");
                        }
                        spawn_local(async move {
                            let result = async {
                                let mut automatic = false;
                                let question = if id.starts_with("session-") {
                                    let result = call("session_question", json!({"id":id})).await?;
                                    let result: Value = serde_wasm_bindgen::from_value(result)
                                        .map_err(|_| "Chat action returned an invalid result")?;
                                    automatic = result["outcome"].is_string();
                                    result[if automatic { "outcome" } else { "question" }]
                                        .as_str()
                                        .ok_or("Chat action expired")?
                                        .to_owned()
                                } else if id.starts_with("settings-") {
                                    call("settings_question", json!({"id":id}))
                                        .await?
                                        .as_string()
                                        .ok_or("Settings check expired")?
                                } else {
                                    call("memory_question", json!({"id":id}))
                                        .await?
                                        .as_string()
                                        .ok_or("Memory check expired")?
                                };
                                let audio = call("speak", json!({"text":question})).await?;
                                if companion.borrow().generation != generation {
                                    return Ok(());
                                }
                                play_encoded(companion.clone(), audio, generation).await?;
                                let audio = companion.borrow().audio.clone();
                                if let Some(audio) = audio {
                                    wait_for_audio(&companion, generation, &audio).await?;
                                }
                                if companion.borrow().generation != generation {
                                    return Ok(());
                                }
                                companion.borrow_mut().local_phase = None;
                                if automatic {
                                    companion.borrow_mut().confirmation_listening = None;
                                    return Ok(());
                                }
                                voice(companion.clone()).await
                            }
                            .await;
                            if let Err(error) = result {
                                stop_audio(&companion);
                                message(error);
                            }
                        });
                    }
                    if let Some(id) = followup {
                        target.borrow_mut().local_phase = Some("announcing");
                        let companion = target.clone();
                        let generation = companion.borrow().generation;
                        let task_report =
                            companion.borrow().snapshot.initiative["task_report"] == true;
                        spawn_local(async move {
                            let spoken = match call("announce_followup", json!({"id":id})).await {
                                Ok(_) => true,
                                Err(e) => {
                                    if companion.borrow().generation == generation {
                                        message(e);
                                    }
                                    false
                                }
                            };
                            let ended_at = conversation_now();
                            let _ = speech_delay(conversation::ECHO_GUARD_MS as i32).await;
                            if companion.borrow().generation == generation {
                                let mut v = companion.borrow_mut();
                                v.local_phase = None;
                                let enabled = task_report && v.snapshot.settings.followup_enabled;
                                v.conversation.after_reply(ended_at, enabled, spoken);
                            }
                        });
                    }
                    if let Some(id) = usage_notice {
                        target.borrow_mut().local_phase = Some("announcing");
                        let companion = target.clone();
                        let generation = companion.borrow().generation;
                        spawn_local(async move {
                            if let Err(error) = call("announce_usage", json!({"id":id})).await {
                                message(error);
                                companion.borrow_mut().quota_retry_at = js_sys::Date::now() + 5000.;
                            }
                            if companion.borrow().generation == generation {
                                companion.borrow_mut().local_phase = None;
                            }
                        });
                    }
                    if announce {
                        let version = target.borrow().snapshot.updates.version.clone();
                        {
                            let mut v = target.borrow_mut();
                            v.update_announced = version;
                            v.local_phase = Some("announcing");
                        }
                        let companion = target.clone();
                        spawn_local(async move {
                            let result = async {
                                let version = call("announce_update", json!({}))
                                    .await?
                                    .as_string()
                                    .ok_or("Update announcement returned no version")?;
                                {
                                    let mut v = companion.borrow_mut();
                                    v.local_phase = None;
                                    v.update_listening = Some(version);
                                    v.consent_heard_voice = false;
                                    v.consent_silence = None;
                                }
                                voice(companion.clone()).await
                            }
                            .await;
                            if let Err(e) = result {
                                companion.borrow_mut().local_phase = None;
                                companion.borrow_mut().update_listening = None;
                                message(e);
                            }
                        });
                    }
                    let mut text_changed = false;
                    let stream_error = {
                        let mut v = target.borrow_mut();
                        if v.voice_pending && v.snapshot.speech.turn == v.reply_turn {
                            let speech = v.snapshot.speech.clone();
                            if speech.failed {
                                Some("The response was interrupted before it finished".to_string())
                            } else if v.snapshot.session_pending.is_some()
                                || v.snapshot.settings_pending.is_some()
                            {
                                v.speech_queue.finish_for_confirmation();
                                if !v.speech_pipeline.idle() {
                                    v.speech_stream += 1;
                                    for (url, _) in v.speech_pipeline.drain() {
                                        speech_stream::release_clip(&url);
                                    }
                                }
                                None
                            } else {
                                text_changed = v.speech_queue.changed(&speech.text, speech.done);
                                v.speech_queue
                                    .update(&speech.text, speech.done)
                                    .err()
                                    .map(str::to_owned)
                            }
                        } else {
                            None
                        }
                    };
                    if text_changed {
                        wake_speech(&target);
                    }
                    if let Some(error) = stream_error {
                        stop_audio(&target);
                        message(error);
                    } else if speak {
                        let generation = {
                            let mut v = target.borrow_mut();
                            v.speech_worker = true;
                            v.local_phase = Some("synthesizing");
                            v.generation
                        };
                        if target.borrow().snapshot.settings.voice_provider == "local" {
                            let current = target.borrow().snapshot.clone();
                            interruption::tick(&target, &current);
                        }
                        let voice_target = target.clone();
                        spawn_local(async move {
                            let result = stream_speech(voice_target.clone(), generation).await;
                            if voice_target.borrow().generation == generation {
                                if let Err(error) = result {
                                    stop_audio(&voice_target);
                                    message(error);
                                    open_panel(&voice_target);
                                } else {
                                    let mut v = voice_target.borrow_mut();
                                    v.voice_pending = false;
                                    v.speech_worker = false;
                                    v.request_id = None;
                                    v.local_phase = None;
                                    let enabled = v.snapshot.settings.followup_enabled
                                        && v.snapshot.session_pending.is_none()
                                        && v.snapshot.settings_pending.is_none();
                                    let ended = v.audio.as_ref().is_some_and(|audio| audio.ended());
                                    v.conversation
                                        .after_reply(conversation_now(), enabled, ended);
                                    if !v.conversation.active() {
                                        interruption::close_input();
                                    }
                                    drop(v);
                                    // Release interruption listening as the
                                    // reply ends, not at the next poll.
                                    interruption::sync(&voice_target);
                                }
                            }
                        });
                    }
                }
                Err(e) => message(e),
            }
            let mut v = target.borrow_mut();
            v.polling = false;
            if std::mem::take(&mut v.opening_pending) {
                retry_opening();
            }
        });
    });
    window().set_interval_with_callback_and_timeout_and_arguments_0(
        tick.as_ref().unchecked_ref(),
        100,
    )?;
    // The interval remains a fallback if the event subscription fails.
    let opening = listen_opening(tick.as_ref().unchecked_ref());
    spawn_local(async move {
        let _ = JsFuture::from(opening).await;
    });
    tick.forget();
    onboarding::install(&view);
    animate(canvas, view)?;
    Ok(())
}
fn animate(canvas: HtmlCanvasElement, view: Shared) -> Result<(), JsValue> {
    let reduced_query = window().match_media("(prefers-reduced-motion: reduce)")?;
    let context: Context = canvas
        .get_context("2d")?
        .ok_or("Canvas 2D unavailable")?
        .dyn_into()?;
    let shader_canvas: HtmlCanvasElement = element("orb-gl").unchecked_into();
    let mut shader = shader_renderer::Shader::new(&shader_canvas).ok();
    type Frame = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;
    let callback: Frame = Rc::new(RefCell::new(None));
    let next = callback.clone();
    *callback.borrow_mut() = Some(Closure::new(move |now: f64| {
        let reduced = reduced_query.as_ref().is_some_and(|m| m.matches());
        let mut v = view.borrow_mut();
        if v.initialized
            && v.snapshot.window_visible
            && let Some(frame_seconds) = v.frame_clock.tick(
                now,
                reduced || dialog("panel").open() || dialog("setup-panel").open(),
            )
        {
            let w = canvas.client_width() as f64;
            let h = canvas.client_height() as f64;
            let dpr = window().device_pixel_ratio().min(2.);
            let width = (w * dpr) as u32;
            let height = (h * dpr) as u32;
            if canvas.width() != width || canvas.height() != height {
                canvas.set_width(width);
                canvas.set_height(height);
                shader_canvas.set_width(width);
                shader_canvas.set_height(height);
            }
            let _ = context.set_transform(dpr, 0., 0., dpr, 0., 0.);
            context.clear_rect(0., 0., w, h);
            let playing = v
                .audio
                .as_ref()
                .is_some_and(|audio| !audio.paused() && !audio.ended());
            let mode = visual_state::Mode::resolve(
                if v.conversation.listening() && v.local_phase == Some("listening") {
                    "followup"
                } else {
                    v.local_phase.unwrap_or(
                        if visual_state::native_capture_live(
                            v.snapshot.wake["phase"].as_str().unwrap_or(""),
                            v.snapshot.wake["capture_token"].as_str(),
                            v.ended_capture.as_deref(),
                        ) {
                            "listening"
                        } else {
                            v.snapshot.phase.as_str()
                        },
                    )
                },
                playing,
                v.voice_pending,
            );
            let mut level = v.meter.sample(matches!(
                mode,
                visual_state::Mode::Listening | visual_state::Mode::Followup
            ));
            if v.snapshot.wake["phase"] == "capturing" && v.recording.is_none() {
                level.rms = v.snapshot.wake["rms"].as_f64().unwrap_or(0.);
            }
            if (v.update_listening.is_none() && v.confirmation_listening.is_none())
                && v.recording.is_some()
                && let Some(capture) = &mut v.speech_end
            {
                match capture.observe(now, level.rms, level.metered) {
                    interaction::CaptureDecision::Continue => {}
                    decision => {
                        v.discard_capture = decision == interaction::CaptureDecision::Discard;
                        if let Some(recorder) = &v.recording {
                            let _ = recorder.stop();
                        }
                    }
                }
            }
            if (v.update_listening.is_some() || v.confirmation_listening.is_some())
                && v.recording.is_some()
            {
                if level.rms > 0.025 {
                    v.consent_heard_voice = true;
                    v.consent_silence = None;
                } else if v.consent_heard_voice {
                    let since = *v.consent_silence.get_or_insert(now);
                    if now - since > 1400.
                        && let Some(recorder) = &v.recording
                    {
                        let _ = recorder.stop();
                    }
                }
            }
            let energy = (level.rms * 4.5).min(1.);
            let speech_target = if matches!(
                mode,
                visual_state::Mode::Speaking
                    | visual_state::Mode::Listening
                    | visual_state::Mode::Followup
            ) {
                if level.metered { energy } else { 0.25 }
            } else {
                0.
            };
            v.speech_energy =
                visual_state::smooth_speech(v.speech_energy, speech_target, frame_seconds);
            let cue = visual_state::task_cue(
                mode,
                v.snapshot.initiative["tasks"]["cue"]
                    .as_str()
                    .unwrap_or("none"),
            )
            .to_owned();
            let task_text = v.snapshot.initiative["tasks"]["description"]
                .as_str()
                .unwrap_or("Task update available.")
                .to_owned();
            if cue == "finished" && task_text != v.last_task_description {
                v.task_motion = visual_state::TaskMotion::default();
            }
            v.task_motion.advance(&cue, frame_seconds, reduced);
            v.orb_motion.advance(mode, frame_seconds, reduced);
            let hue = v.preview_hue.unwrap_or(v.snapshot.settings.hue) as f64;
            let radius = w.min(h) * 0.17;
            let frame = orb_renderer::Frame {
                center: (w / 2., h / 2.),
                radius,
                hue,
                energy: v.speech_energy,
                reduced,
                motion: &v.orb_motion,
                task: &v.task_motion,
            };
            let gpu = shader
                .as_mut()
                .is_some_and(|shader| shader.draw(&shader_canvas, &frame));
            let renderer = if gpu { "webgl" } else { "canvas" };
            if canvas.get_attribute("data-renderer").as_deref() != Some(renderer) {
                let _ = shader_canvas.set_attribute("data-ready", "true");
                let _ = shader_canvas.set_attribute(
                    "style",
                    if gpu {
                        "visibility:visible"
                    } else {
                        "visibility:hidden"
                    },
                );
                let _ = canvas.set_attribute("data-renderer", renderer);
            }
            if !gpu {
                orb_renderer::draw(&context, frame);
            }
            // Keep acknowledgement within the dark core so a light desktop
            // cannot wash it out. This overlay also works with Canvas fallback.
            let acknowledgement = v.listening_cue.advance(mode, frame_seconds, reduced);
            if acknowledgement > 0. {
                context.save();
                if let Ok(glow) = context.create_radial_gradient(
                    w / 2.,
                    h / 2.,
                    0.,
                    w / 2.,
                    h / 2.,
                    radius * 0.94,
                ) {
                    let _ =
                        glow.add_color_stop(0., &format!("hsla({hue},95%,86%,{acknowledgement})"));
                    let _ = glow.add_color_stop(
                        0.55,
                        &format!("hsla({hue},90%,74%,{})", acknowledgement * 0.65),
                    );
                    let _ = glow.add_color_stop(1., "rgba(0,0,0,0)");
                    context.set_fill_style_canvas_gradient(&glow);
                    context.begin_path();
                    let _ = context.arc(w / 2., h / 2., radius * 0.94, 0., TAU);
                    context.fill();
                }
                context.restore();
            }
            let task_changed = cue != v.last_task_cue || task_text != v.last_task_description;
            if task_changed {
                v.last_task_cue = cue.clone();
                v.last_task_description = task_text.clone();
                let _ = canvas.set_attribute("data-task-state", &cue);
            }
            if v.keyboard_navigation
                && document()
                    .active_element()
                    .is_some_and(|e| e == canvas.clone().into())
            {
                context.save();
                context.begin_path();
                let _ = context.arc(w / 2., h / 2., radius * 0.92, 0., TAU);
                context.set_line_width(3.);
                context.set_stroke_style_str("rgba(1,6,16,.65)");
                context.stroke();
                context.set_line_width(1.25);
                context.set_stroke_style_str("rgba(220,245,255,.8)");
                context.stroke();
                context.restore();
            }

            if matches!(
                v.snapshot.quota["level"].as_str(),
                Some("warning" | "exhausted")
            ) {
                context.save();
                context.set_stroke_style_str(if v.snapshot.quota["level"] == "exhausted" {
                    "#f08c7a"
                } else {
                    "#edb347"
                });
                context.set_line_width(2.5);
                context.begin_path();
                let _ = context.arc(w / 2., h / 2., radius * 1.8, 0., TAU);
                context.stroke();
                context.restore();
            }
            if v.snapshot.initiative["available"].as_u64().unwrap_or(0) > 0 {
                context.save();
                context.set_fill_style_str(&format!("hsl({hue},90%,75%)"));
                context.begin_path();
                let _ = context.arc(w / 2. + radius * 1.55, h / 2. - radius * 1.55, 5., 0., TAU);
                context.fill();
                context.restore();
            }
            if v.snapshot.settings.microphone_muted {
                context.save();
                context.set_stroke_style_str("#a7aeb8");
                context.set_line_width(2.5);
                context.begin_path();
                context.move_to(w / 2. - 7., h / 2. + radius * 1.8);
                context.line_to(w / 2. + 7., h / 2. + radius * 1.8);
                context.stroke();
                context.restore();
            } else if v.snapshot.wake["phase"] == "listening" {
                context.save();
                context.set_fill_style_str("#c7f9e1");
                context.begin_path();
                let _ = context.arc(w / 2., h / 2. + radius * 1.8, 3., 0., TAU);
                context.fill();
                context.restore();
            }
            if mode == visual_state::Mode::Speaking {
                v.peak_speaking_rms = v.peak_speaking_rms.max(level.rms);
            }
            v.frames += 1;
            if task_changed
                || mode != v.last_mode
                || v.frames == 1
                || v.last_wake_enabled != v.snapshot.settings.wake_enabled
                || v.last_wake_status != wake_hint(&v.snapshot)
            {
                v.last_wake_status = wake_hint(&v.snapshot).to_owned();
                v.last_wake_enabled = v.snapshot.settings.wake_enabled;
                if v.snapshot.settings.wake_enabled {
                    let _ = canvas.remove_attribute("aria-pressed");
                } else {
                    let _ = canvas.set_attribute(
                        "aria-pressed",
                        if matches!(
                            mode,
                            visual_state::Mode::Listening | visual_state::Mode::Followup
                        ) {
                            "true"
                        } else {
                            "false"
                        },
                    );
                }
                let _ = canvas.set_attribute(
                    "aria-busy",
                    if mode == visual_state::Mode::Thinking {
                        "true"
                    } else {
                        "false"
                    },
                );
                let _ = canvas.set_attribute("data-state", mode.name());
                let task_description = v.snapshot.initiative["tasks"]["description"]
                    .as_str()
                    .unwrap_or("Task update available.");
                element("orb-status").set_text_content(Some(match mode {
                    visual_state::Mode::Idle if cue != "none" => task_description,
                    visual_state::Mode::Idle if v.snapshot.settings.wake_enabled => {
                        wake_hint(&v.snapshot)
                    }
                    visual_state::Mode::Idle => "Ready. Press Enter or Space to speak.",
                    visual_state::Mode::Followup => {
                        "Listening for a follow-up. Say your request or That’s all to stop."
                    }
                    visual_state::Mode::Listening => {
                        "Listening. Speak, then pause to send. Escape cancels."
                    }
                    visual_state::Mode::Thinking if v.local_phase == Some("starting_capture") => {
                        "Starting microphone. Wait for the listening cue. Escape cancels."
                    }
                    visual_state::Mode::Thinking => "Thinking.",
                    visual_state::Mode::Speaking => "Speaking. Press Escape to stop.",
                    visual_state::Mode::Error => {
                        "Unable to complete the request. Open Settings for details."
                    }
                }));
            }
            if v.last_mode == visual_state::Mode::Speaking
                && mode != visual_state::Mode::Speaking
                && v.audio.as_ref().is_some_and(|audio| audio.ended())
            {
                element("voice-info").set_text_content(Some("Playback finished"));
            }
            if v.frames == 1
                || v.last_mode != mode
                || (matches!(
                    mode,
                    visual_state::Mode::Thinking
                        | visual_state::Mode::Speaking
                        | visual_state::Mode::Listening
                        | visual_state::Mode::Followup
                ) && now - v.last_report >= 1000.)
            {
                v.last_mode = mode;
                v.last_report = now;
                let report = json!({"reply_timing":v.reply_timing.report(),"first_clip":serde_wasm_bindgen::from_value::<Value>(speech_stream::first_clip_stats()).ok(),"playback":serde_wasm_bindgen::from_value::<Value>(playback_stats()).ok(),"mode":mode.name(),"reduced":reduced,"rms":level.rms,"metered":level.metered,"frames":v.frames,"peak_speaking_rms":v.peak_speaking_rms,"goodbye_events":v.goodbye_events,"capture_feedback_events":v.capture_feedback_events});
                spawn_local(async move {
                    let _ = call("report_visual", json!({"report":report})).await;
                });
            }
        }
        drop(v);
        if let Some(f) = next.borrow().as_ref() {
            let _ = window().request_animation_frame(f.as_ref().unchecked_ref());
        }
    }));
    window().request_animation_frame(
        callback
            .borrow()
            .as_ref()
            .ok_or("Animation callback missing")?
            .as_ref()
            .unchecked_ref(),
    )?;
    Ok(())
}
#[cfg(feature = "debug-ui")]
fn mount_debug(view: &Shared) {
    let node = document().create_element("div").expect("debug container");
    node.set_inner_html(r#"<dialog id="composer"><form id="message"><label for="text">Debug spoken request</label><textarea id="text" rows="4"></textarea><p id="reply" role="status"></p><div class="actions"><button type="button" id="dismiss">Close</button><button type="button" id="stop">Stop</button><button type="submit">Send</button></div></form></dialog>"#);
    document()
        .body()
        .expect("debug body")
        .append_child(&node)
        .expect("debug panel");
    on(element("dismiss").as_ref(), "click", |_| {
        dialog("composer").close();
        let _ = resize(360., 360.);
    });
    on(element("composer").as_ref(), "cancel", |_| {
        let _ = resize(360., 360.);
    });
    let target = view.clone();
    on(element("stop").as_ref(), "click", move |_| {
        stop_audio(&target);
    });
    let target = view.clone();
    on(element("message").as_ref(), "submit", move |e| {
        e.prevent_default();
        stop_audio(&target);
        let _ = target.borrow_mut().meter.unlock();
        let text = element("text")
            .unchecked_into::<web_sys::HtmlTextAreaElement>()
            .value();
        let view = target.clone();
        let generation = view.borrow().generation;
        dialog("composer").close();
        let _ = resize(360., 360.);
        spawn_local(async move {
            if let Err(error) = submit_transcript(view.clone(), text, generation).await {
                if view.borrow().generation == generation {
                    message(error);
                    open_panel(&view);
                }
            } else {
                element("text")
                    .unchecked_into::<web_sys::HtmlTextAreaElement>()
                    .set_value("");
            }
        });
    });
}

async fn review_followups() -> Result<(), String> {
    settings_navigation::reveal("reminders-section");
    let value = call("followups", json!({})).await?;
    let entries: Value = serde_wasm_bindgen::from_value(value).map_err(|e| e.to_string())?;
    let container = element("followups");
    container.set_text_content(None);
    for e in entries.as_array().into_iter().flatten() {
        let card = document().create_element("article").map_err(js_error)?;
        let p = document().create_element("p").map_err(js_error)?;
        p.set_text_content(e["message"].as_str());
        card.append_child(&p).map_err(js_error)?;
        let detail = document().create_element("p").map_err(js_error)?;
        detail.set_class_name("hint");
        let due = e["due"].as_f64().unwrap_or(0.);
        let date = js_sys::Date::new(&JsValue::from_f64(due * 1000.));
        detail.set_text_content(Some(&format!(
            "{} · {} · {}",
            date.to_locale_string("default", &JsValue::UNDEFINED),
            if e["permitted"] == true {
                "Spoken permission granted"
            } else {
                "Silent until allowed"
            },
            if e["delivered"] == true {
                "Announced"
            } else {
                "Pending"
            }
        )));
        card.append_child(&detail).map_err(js_error)?;
        let evidence = document().create_element("p").map_err(js_error)?;
        evidence.set_class_name("hint");
        evidence.set_text_content(e["evidence"].as_str());
        card.append_child(&evidence).map_err(js_error)?;
        for (label, action) in [
            ("Allow spoken check-in", "allow"),
            ("Snooze one hour", "snooze"),
            ("Dismiss", "dismiss"),
        ] {
            if action == "allow" && e["permitted"] == true {
                continue;
            }
            let b = document().create_element("button").map_err(js_error)?;
            b.set_attribute("type", "button").map_err(js_error)?;
            b.set_attribute(
                "data-followup-id",
                e["id"].as_str().ok_or("Follow-up ID missing")?,
            )
            .map_err(js_error)?;
            b.set_attribute("data-action", action).map_err(js_error)?;
            b.set_text_content(Some(label));
            card.append_child(&b).map_err(js_error)?;
        }
        container.append_child(&card).map_err(js_error)?;
    }
    Ok(())
}
async fn review_memories() -> Result<(), String> {
    settings_navigation::reveal("memory-section");
    let started = notes_panel::generation();
    let value = call("memories", json!({})).await?;
    if notes_panel::generation() != started {
        return Ok(());
    }
    let records: Value = serde_wasm_bindgen::from_value(value).map_err(|e| e.to_string())?;
    let container = element("notes");
    container.set_text_content(None);
    if let Some(records) = records.as_array() {
        if records.is_empty() {
            container.set_text_content(Some("No saved memories yet."));
        }
        for note in records {
            let card = document().create_element("article").map_err(js_error)?;
            let text = document().create_element("p").map_err(js_error)?;
            text.set_text_content(note["content"].as_str());
            card.append_child(&text).map_err(js_error)?;
            let origin = document().create_element("p").map_err(js_error)?;
            origin.set_class_name("hint");
            let lineage = note["lineage"].as_array().map_or(0, Vec::len);
            origin.set_text_content(Some(&format!(
                "{}{}",
                note["metadata"]["origin"]
                    .as_str()
                    .unwrap_or("Saved memory"),
                if lineage > 0 {
                    format!(" · based on {lineage} saved memories")
                } else {
                    String::new()
                }
            )));
            card.append_child(&origin).map_err(js_error)?;
            if let Some(evidence) = note["metadata"]["evidence"].as_str() {
                let details = document().create_element("details").map_err(js_error)?;
                let summary = document().create_element("summary").map_err(js_error)?;
                summary.set_text_content(Some("Why this was remembered"));
                details.append_child(&summary).map_err(js_error)?;
                let quote = document().create_element("p").map_err(js_error)?;
                quote.set_text_content(Some(evidence));
                details.append_child(&quote).map_err(js_error)?;
                card.append_child(&details).map_err(js_error)?;
            }
            let id = note["id"].as_str().ok_or("Memory ID missing")?;
            let state = document().create_element("p").map_err(js_error)?;
            state.set_class_name("hint");
            let confidence = note["metadata"]["confidence"]
                .as_str()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|n| n.is_finite() && (0. ..=1.).contains(n))
                .map(|n| format!(" · AI confidence estimate: {:.0}%", n * 100.))
                .unwrap_or_default();
            state.set_text_content(Some(&format!(
                "{}{} · updated {}",
                match note["metadata"]["learning_state"].as_str().unwrap_or("") {
                    "provisional" => "Needs confirmation",
                    "corroborated" => "Repeated by you",
                    "corrected" | "explicit correction" => "Corrected",
                    "confirmed" | "confirmed by user" => "Confirmed by you",
                    _ if note["metadata"]["origin"] == "semantic distillation" => "Summary",
                    _ => "Saved by you",
                },
                confidence,
                js_sys::Date::new(&JsValue::from_f64(
                    note["updated_at_unix_ms"].as_f64().unwrap_or(0.)
                ))
                .to_locale_string("en-GB", &JsValue::UNDEFINED)
            )));
            card.append_child(&state).map_err(js_error)?;
            let editor = document()
                .create_element("textarea")
                .map_err(js_error)?
                .dyn_into::<web_sys::HtmlTextAreaElement>()
                .map_err(|_| "Memory editor unavailable")?;
            editor.set_id(&format!("edit-{id}"));
            editor.set_class_name("note-editor");
            editor.set_value(note["content"].as_str().unwrap_or(""));
            editor
                .set_attribute("aria-label", "Correct this memory")
                .map_err(js_error)?;
            editor.set_attribute("hidden", "").map_err(js_error)?;
            card.append_child(&editor).map_err(js_error)?;
            for (label, action) in [("Edit", "edit"), ("Confirm / save correction", "save")] {
                let b = document().create_element("button").map_err(js_error)?;
                b.set_attribute("type", "button").map_err(js_error)?;
                b.set_attribute("data-memory-id", id).map_err(js_error)?;
                b.set_attribute("data-action", action).map_err(js_error)?;
                b.set_text_content(Some(label));
                card.append_child(&b).map_err(js_error)?;
            }
            let button = document().create_element("button").map_err(js_error)?;
            button.set_attribute("type", "button").map_err(js_error)?;
            button.set_text_content(Some("Forget this memory"));
            let id = note["id"].as_str().ok_or("Memory ID missing")?;
            button
                .set_attribute("data-memory-id", id)
                .map_err(js_error)?;
            card.append_child(&button).map_err(js_error)?;
            container.append_child(&card).map_err(js_error)?;
        }
    }
    Ok(())
}

#[test]
fn reply_timing_only_counts_completed_stages() {
    let mut timing = ReplyTiming {
        submitted: Some(100.0),
        accepted: Some(160.0),
        synthesis: Some(1100.0),
        ..Default::default()
    };
    assert_eq!(timing.report()["answer_ms"], 1000);
    assert!(timing.report()["synthesis_ms"].is_null());
    timing.received = Some(1420.0);
    timing.prepared = Some(1430.);
    timing.play_requested = Some(1530.);
    timing.playing = Some(1560.0);
    assert_eq!(
        timing.report(),
        json!({"submit_ms":60,"accepted_to_synthesis_ms":940,"answer_ms":1000, "synthesis_ms":320, "clip_setup_ms":10,"interrupt_setup_ms":100,"player_ms":30,"playback_startup_ms":140})
    );
}
