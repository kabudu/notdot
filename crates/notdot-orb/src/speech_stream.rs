//! Progressive first sentence on the same HTML player used for interruption.
//! Short responses that finish inside the jitter buffer use normal clip playback.
use wasm_bindgen::prelude::*;

#[wasm_bindgen(inline_js = r#"
const streams = new Map();
let latest = null;
export function firstClipStats() { return latest; }
export function firstSpeech(text, previous) {
  const core = window.__TAURI__.core;
  const args = { text, previous };
  const start = performance.now();
  const stats = latest = { progressive:false, firstByteMs:null, completeMs:null };
  if (!core.Channel || !window.MediaSource?.isTypeSupported('audio/mpeg'))
    return core.invoke('speak', args);
  return new Promise((resolve, reject) => {
    const chunks = new core.Channel();
    let queue = [], total = 0, source, buffer, finished = false, failed = false, disposed = false;
    const timer = setTimeout(() => fail('Speech took too long. Please try again.'), 30000);
    // Keep a bounded copy only until first play. WebKit can reject a new
    // MediaSource immediately after interruption, even with a valid MP3.
    let opening = [], complete;
    const ready = new Promise(resolve => { complete = resolve; });
    const forget = () => { opening = null; complete(false); };
    const dispose = () => {
      disposed = true;
      queue = [];
      clearTimeout(timer);
      forget();
      if (dispose.fallback) URL.revokeObjectURL(dispose.fallback);
    };
    dispose.forget = forget;
    dispose.backup = async () => (await ready) && opening
      ? new Blob(opening, {type:'audio/mpeg'}) : null;
    function pump() {
      if (disposed || source?.readyState !== 'open' || buffer?.updating) return;
      try {
        if (failed) { source.endOfStream('network'); return; }
        if (queue.length) buffer.appendBuffer(queue.shift());
        else if (finished) source.endOfStream();
      } catch (_) {
        failed = true;
        try { source.endOfStream('decode'); } catch (_) {}
      }
    }
    function fail(error) {
      if (disposed || finished) return;
      clearTimeout(timer);
      failed = true;
      forget();
      if (source) pump();
      else reject(error);
    }
    chunks.onmessage = data => {
      if (disposed || failed || finished) return;
      const chunk = new Uint8Array(data);
      if (!chunk.length) {
        stats.completeMs = Math.round(performance.now()-start);
        finished = true;
        complete(true);
        clearTimeout(timer);
        if (!source) resolve(new Blob(queue, {type:'audio/mpeg'}));
      } else {
        stats.firstByteMs ??= Math.round(performance.now()-start);
        total += chunk.length;
        if (total > 1024 * 1024) forget();
        opening?.push(chunk);
        queue.push(chunk);
        // Half a second at 128 kbps protects the start against network jitter.
        if (!source && total >= 8000) {
          try {
            source = new MediaSource();
            const url = URL.createObjectURL(source);
            streams.set(url, dispose);
            source.addEventListener('sourceopen', () => {
              if (disposed) return;
              try {
                buffer = source.addSourceBuffer('audio/mpeg');
                buffer.addEventListener('updateend', pump);
                buffer.addEventListener('error', () => fail('Speech playback failed.'));
                pump();
              } catch (_) { source.endOfStream('decode'); }
            }, {once:true});
            // releaseClip owns disposal, including when playback switches to a blob.
            stats.progressive = true;
            resolve(url);
          } catch (_) { source = null; }
        }
      }
      if (source) pump();
    };
    core.invoke('speak', {...args, chunks}).then(clip => {
      // Providers without progressive output return a regular encoded clip.
      if (clip.data && !source) { dispose(); resolve(clip); }
    }, fail);
  });
}
const ramps = new WeakMap();
export function preparePlayer(audio, url) {
  ramps.get(audio)?.();
  if (!streams.has(url) || !navigator.userAgent.includes('Macintosh')) return;
  const level = audio.volume;
  let frame, deadline;
  const restore = () => {
    audio.removeEventListener('playing', fade);
    clearTimeout(deadline);
    cancelAnimationFrame(frame);
    audio.volume = level;
    ramps.delete(audio);
  };
  function fade() {
    deadline ??= setTimeout(restore, 180);
    const x = Math.min(1, audio.currentTime / .105);
    audio.volume = level * (.5 + .5*x*x*(3-2*x));
    if (x >= 1 || audio.ended || audio.paused) restore();
    else frame = requestAnimationFrame(fade);
  }
  audio.volume = level * .5;
  ramps.set(audio, restore);
  audio.addEventListener('playing', fade, {once:true});
}
export async function playClip(audio, url) {
  const stream = streams.get(url);
  if (!stream) return audio.play();
  const unstarted = () => streams.get(url) === stream && audio.src === url &&
    audio.currentTime === 0 && !audio.played.length;
  try {
    await audio.play();
  } catch (error) {
    if (error.name !== 'NotSupportedError' || !unstarted()) throw error;
    const clip = await stream.backup();
    if (!clip || !unstarted()) throw error;
    stream.fallback = URL.createObjectURL(clip);
    audio.src = stream.fallback;
    await audio.play();
  } finally {
    stream.forget();
  }
}
export function releaseClip(url) {
  streams.get(url)?.();
  streams.delete(url);
  URL.revokeObjectURL(url);
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name=firstClipStats)]
    pub fn first_clip_stats() -> JsValue;
    #[wasm_bindgen(js_name=firstSpeech)]
    pub fn first_speech(text: &str, previous: Option<String>) -> js_sys::Promise;
    #[wasm_bindgen(js_name=releaseClip)]
    pub fn release_clip(url: &str);
    #[wasm_bindgen(js_name=playClip)]
    pub fn play_clip(audio: &web_sys::HtmlAudioElement, url: &str) -> js_sys::Promise;
    #[wasm_bindgen(js_name=preparePlayer)]
    pub fn prepare_player(audio: &web_sys::HtmlAudioElement, url: &str);
}
