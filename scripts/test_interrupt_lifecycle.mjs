// Exercise the exact inline module shipped in the WASM frontend.
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import assert from 'node:assert/strict';
const source = readFileSync(new URL('../crates/notdot-orb/src/interruption.rs', import.meta.url), 'utf8').split('inline_js = r#"')[1].split('"#)]')[0].replaceAll('export ', '');
const deferred = () => { let resolve; const promise = new Promise(r => { resolve = r; }); return { promise, resolve }; };
const flush = async () => { for (let n = 0; n < 15; n++) await Promise.resolve(); };
function fixture() {
  const requests = [], contexts = [], timers = [], nodes = [];
  const box = {
    performance, clearTimeout,
    window: { addEventListener: (name, fn) => { box[name] = fn; }, __TAURI__: { core: { invoke: async () => box.invokeResult || false } } },
    navigator: { mediaDevices: { getSupportedConstraints: () => ({ echoCancellation: true }), getUserMedia: () => { const d = deferred(); requests.push(d); return d.promise; } } },
    setTimeout: fn => { timers.push(fn); return timers.length; },
    AudioWorkletNode: class { constructor() { this.port = {}; nodes.push(this); } disconnect() {} },
    AudioContext: class {
      constructor() { this.state = 'running'; this.closed = deferred(); contexts.push(this); this.audioWorklet = { addModule: async () => {} }; }
      resume() { return Promise.resolve(); }
      close() { this.state = 'closed'; return this.closed.promise; }
      createMediaStreamSource() { return { connect() {} }; }
    },
  };
  vm.createContext(box); vm.runInContext(source, box);
  const stream = () => { const track = { stopped: false, stop() { this.stopped = true; }, getSettings: () => ({ echoCancellation: true }) }; return { track, getTracks: () => [track], getAudioTracks: () => [track] }; };
  return { box, requests, contexts, timers, nodes, stream };
}
{
  const f = fixture();
  const first = f.box.interruptStart('first', () => {}); await flush();
  const s1 = f.stream(); f.requests[0].resolve(s1); await first;
  const older = f.box.interruptStart('older', () => {}); // waits for first close
  const newer = f.box.interruptStart('newer', () => {});
  await flush();
  assert.equal(f.requests.length, 2);
  const s2 = f.stream(); f.requests[1].resolve(s2); await newer;
  f.contexts[0].closed.resolve(); await older;
  assert.equal(f.requests.length, 2, 'stale start must not reopen microphone');
  assert.equal(s2.track.stopped, false, 'newer microphone remains alive');
  assert.equal(f.box.interruptActive(), true);
}
{
  const f = fixture();
  const support = f.box.interruptSupport(); await flush();
  f.timers.at(-1)(); await support;
  const late = f.stream(); f.requests[0].resolve(late); await flush();
  assert.equal(late.track.stopped, true, 'timed-out permission request releases late track');
}
{
  const f = fixture(); let detections = 0;
  const started = f.box.interruptStart('speech', () => { detections++; }); await flush();
  const stream = f.stream(); f.requests[0].resolve(stream); await started;
  f.box.invokeResult = true;
  f.nodes[0].port.onmessage({ data: new Float32Array(1280) }); await flush();
  assert.equal(detections, 1);
  assert.equal(stream.track.stopped, false, 'speech onset keeps the same capture for the first word');
  f.nodes[0].port.onmessage({ data: new Float32Array(1280) }); await flush();
  assert.equal(detections, 1, 'no repeated hold from continued speech');
  f.box.invokeResult = 'complete';
  f.nodes[0].port.onmessage({ data: new Float32Array(1280) }); await flush();
  assert.equal(stream.track.stopped, true, 'endpoint releases the microphone before waiting for recognition');
}
{
  const f = fixture(); const support = f.box.interruptSupport(); await flush();
  const stream = f.stream(); stream.track.getSettings = () => { throw Error('settings unavailable'); };
  f.requests[0].resolve(stream); await support;
  assert.equal(stream.track.stopped, true, 'capability errors must release microphone tracks');
}
{
  const f = fixture();
  const probe = f.box.interruptSupport(true); await flush();
  const stream = f.stream(); f.requests[0].resolve(stream);
  const checked = await probe;
  f.box.navigator.userAgent = 'Macintosh';
  assert.equal(checked, stream);
  assert.equal(stream.track.stopped, false);
  let detected = 0;
  f.box.invokeResult = true;
  await f.box.interruptStart('first', () => { detected++; }, checked, true);
  assert.equal(f.requests.length, 1, 'no second device open between probe and reply');
  assert.equal(f.box.interruptPriming(), true);
  f.nodes[0].port.onmessage({ data: new Float32Array(1280) });
  assert.equal(f.box.interruptPriming(), true, 'zero-filled startup block does not mean Mac input is flowing');
  f.nodes[0].port.onmessage({ data: new Float32Array(1280).fill(.001) });
  assert.equal(f.box.interruptPriming(), false);
  f.box.interruptArm();
  await flush();
  assert.equal(detected, 0, 'warm-up audio cannot interrupt before playback');
  f.nodes[0].port.onmessage({data:new Float32Array(1280)}); await flush();
  assert.equal(detected, 1, 'next block can interrupt');
  const stop = f.box.interruptStop(); f.contexts[0].closed.resolve(); await stop;
  assert.equal(stream.track.stopped, true);
}
{
  const f = fixture();
  const probe = f.box.interruptSupport(true); await flush();
  const stream = f.stream(); f.requests[0].resolve(stream);
  f.box.releaseProbe(await probe);
  assert.equal(stream.track.stopped, true, 'cancelled turn releases its unused track');
}
{
  const f = fixture();
  const probe = f.box.interruptSupport(true); await flush();
  const stream = f.stream();
  stream.track.getSettings = () => ({ echoCancellation: false });
  f.requests[0].resolve(stream);
  assert.match(await probe, /unsupported/);
  assert.equal(stream.track.stopped, true, 'never retain a track without echo cancellation');
}
{
  const f = fixture();
  const stream = f.stream();
  let detected = 0;
  f.box.window.__TAURI__.core.invoke = async (_,args) => args.samples.some(x => x !== 0);
  await f.box.interruptStart('background', () => { detected++; }, stream, true);
  const packet = async level => {
    f.nodes[0].port.onmessage({data:new Float32Array(1280).fill(level)});
    await flush();
  };
  await packet(.08);
  f.box.interruptArm();
  await packet(.07);
  await packet(.08);
  assert.equal(detected, 0, 'ongoing background speech is not a fresh interruption');
  for (let n=0;n<4;n++) await packet(.001);
  await packet(.08);
  assert.equal(detected, 0, 'a pause between words is not a fresh interruption');
  for (let n=0;n<8;n++) await packet(0);
  await packet(.02);
  assert.equal(detected, 1, 'new speech after quiet is still heard');
  const stop = f.box.interruptStop(); f.contexts[0].closed.resolve(); await stop;
}
{
  const f = fixture();
  let detected = 0;
  f.box.window.__TAURI__.core.invoke = async (_,args) => args.samples.some(x => x !== 0);
  await f.box.interruptStart('louder', () => { detected++; }, f.stream(), true);
  f.nodes[0].port.onmessage({data:new Float32Array(1280).fill(.03)});
  f.box.interruptArm();
  f.nodes[0].port.onmessage({data:new Float32Array(1280).fill(.12)});
  await flush();
  assert.equal(detected, 1, 'a louder new voice can cut in without waiting for quiet');
  const stop = f.box.interruptStop(); f.contexts[0].closed.resolve(); await stop;
}
{
  const f = fixture(), pending = deferred(), seen = [];
  f.box.window.__TAURI__.core.invoke = async (_, args) => {
    seen.push(args.samples[0]);
    return seen.length === 1 ? pending.promise : false;
  };
  await f.box.interruptStart('delay', () => {}, f.stream(), false);
  for (const level of [1,2,3,4])
    f.nodes[0].port.onmessage({data:new Float32Array(1280).fill(level)});
  assert.deepEqual(seen,[1]);
  pending.resolve(false); await flush();
  assert.deepEqual(seen,[1,2,3,4], 'a slow call must not swallow part of a word');
  const stop=f.box.interruptStop(); f.contexts[0].closed.resolve(); await stop;
}
{
  const f = fixture(), pending = deferred(), stream = f.stream();
  let hits=0;
  f.box.window.__TAURI__.core.invoke = () => pending.promise;
  await f.box.interruptStart('overflow', () => hits++, stream, false);
  for (let i=0;i<6;i++) f.nodes[0].port.onmessage({data:new Float32Array(1280)});
  assert.equal(stream.track.stopped,true);
  pending.resolve(true); f.contexts[0].closed.resolve(); await flush();
  assert.equal(hits,0,'a stale packet must never trigger an interruption');
}
{
  const f = fixture(), stream = f.stream();
  const opening = f.box.openInput();
  await flush();
  f.requests[0].resolve(stream);
  await opening;
  f.box.routeInput('question');
  assert.equal(typeof f.nodes[0].port.onmessage, 'function');
  await f.box.interruptStart('reply', () => {}, null, false, true);
  assert.equal(f.requests.length, 1, 'local interruption reuses the microphone');
  assert.equal(f.nodes.length, 1);
  f.box.pagehide();
  assert.equal(stream.track.stopped, true, 'leaving the page releases the shared mic');
  assert.equal(f.nodes[0].port.onmessage, null);
  assert.equal(f.box.interruptActive(), false);
  f.contexts[0].closed.resolve();
}
console.log('Interruption lifecycle: 12 regression scenarios passed');

const worklet = readFileSync(new URL('../assets/interrupt-worklet.js',import.meta.url),'utf8');
function level(rate, hz) {
  let Processor;
  const output=[];
  vm.runInNewContext(worklet, {sampleRate:rate,AudioWorkletProcessor:class {},
    registerProcessor:(_,cls)=>{ Processor=cls; }});
  const node=new Processor();
  node.port={postMessage:chunk=>{assert.equal(chunk.length,1280);output.push(...chunk);}};
  for (let start=0;start<2*rate;start+=128) {
    const block=Float32Array.from({length:Math.min(2*rate-start,128)},
      (_,i)=>Math.sin(2*Math.PI*hz*(start+i)/rate));
    node.process([[block]]);
  }
  assert.equal(output.length,32000);
  return Math.sqrt(output.slice(100).reduce((sum,v)=>sum+v*v,0)/(output.length-100));
}
for (const rate of [44100,48000]) {
  const speech=level(rate,3000), alias=level(rate,12000);
  assert.ok(speech>.67 && speech<.73);
  assert.ok(alias<.01);
  console.log({rate,speech,alias});
}
