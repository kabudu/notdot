//! Smooth only the opening of the first generated Mac reply. Keep the actual
//! player on WebKit's direct output path, including when decoding fails.
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen(inline_js = r#"
function softenPcm(buffer) {
  const {length, sampleRate: rate, numberOfChannels: channels} = buffer;
  if (!length || length > rate * 60 || channels < 1 || channels > 2) return null;
  const samples = Array.from({length:channels}, (_, i) => buffer.getChannelData(i));
  // Anchor the ramp to speech, not the MP3 encoder's leading silence.
  let start = 0;
  while (start < length && samples.every(c => Math.abs(c[start]) < 0.002)) start++;
  if (start === length) return null;
  const size = length * channels * 2;
  const view = new DataView(new ArrayBuffer(44 + size));
  const word = (offset, value) => view.setUint16(offset, value, true);
  const int = (offset, value) => view.setUint32(offset, value, true);
  const tag = (offset, value) => {
    for (let i=0; i<4; i++) view.setUint8(offset+i, value.charCodeAt(i));
  };
  tag(0,'RIFF'); int(4,36+size); tag(8,'WAVE'); tag(12,'fmt ');
  int(16,16); word(20,1); word(22,channels); int(24,rate);
  int(28,rate*channels*2); word(32,channels*2); word(34,16);
  tag(36,'data'); int(40,size);
  // Fast attack preserves consonants. Bring the remainder up gradually
  // without boosting quiet material or automating system volume.
  const ease = x => x*x*(3-2*x);
  let offset = 44;
  for (let i=0; i<length; i++) {
    const t = Math.max(0,i-start) / rate;
    const gain = t >= .105 ? 1 : .55*ease(Math.min(1,t/.012)) + .45*ease(t/.105);
    for (const channel of samples) {
      const sample = Math.max(-1,Math.min(1,channel[i]*gain));
      view.setInt16(offset,Math.round(sample*32767),true);
      offset += 2;
    }
  }
  return new Blob([view.buffer], {type:'audio/wav'});
}
export async function softenOpening(blob) {
  if (!navigator.userAgent.includes('Macintosh') || blob.type !== 'audio/mpeg' ||
      blob.size > 1024*1024 || typeof OfflineAudioContext === 'undefined') return blob;
  let timer;
  try {
    const decoder = new OfflineAudioContext(1,1,44100);
    const decoded = await Promise.race([
      decoder.decodeAudioData(await blob.arrayBuffer()),
      new Promise(resolve => { timer=setTimeout(()=>resolve(null),250); })
    ]);
    return decoded && softenPcm(decoded) || blob;
  } catch (_) {
    return blob;
  } finally {
    clearTimeout(timer);
  }
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = softenOpening)]
    fn soften_opening(blob: &web_sys::Blob) -> js_sys::Promise;
}

pub async fn first_clip(blob: web_sys::Blob) -> web_sys::Blob {
    JsFuture::from(soften_opening(&blob))
        .await
        .ok()
        .and_then(|value| value.dyn_into().ok())
        .unwrap_or(blob)
}
