// Test the exact first-clip envelope without playing or saving speech.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
const code = readFileSync(new URL('../crates/notdot-orb/src/speech_onset.rs', import.meta.url),'utf8')
  .split('inline_js = r#"')[1].split('"#)]')[0].replaceAll('export ', '');
const ctx = {Blob, navigator:{userAgent:'Macintosh'}, setTimeout, clearTimeout};
vm.runInNewContext(code,ctx);
for(const rate of [16000,44100,48000]) {
  const start=rate/20, length=rate/4;
  const samples=new Float32Array(length).fill(.8,start);
  const pcm=ctx.softenPcm({length,sampleRate:rate,numberOfChannels:1,getChannelData:()=>samples});
  const data=new DataView(await pcm.arrayBuffer());
  assert.equal(data.byteLength,44+2*length);
  assert.equal(data.getUint32(24,true),rate);
  const sample=i=>data.getInt16(44+2*i,true)/32767;
  assert.equal(sample(start),0);
  assert.ok(sample(start+rate/50)>.4 && sample(start+rate/50)<.5);
  assert.ok(Math.abs(sample(start+Math.round(rate*.11))-.8)<.0001);
  for(let i=start;i<length;i++) assert.ok(sample(i)>=sample(i-1)&&sample(i)-sample(i-1)<.005);
}
const original=new Blob(['invalid'],{type:'audio/mpeg'});
ctx.OfflineAudioContext=class { async decodeAudioData(){throw Error('unsupported');} };
assert.equal(await ctx.softenOpening(original),original);
ctx.navigator.userAgent='Linux';
assert.equal(await ctx.softenOpening(original),original);
console.log('Onset ramp, leading silence, full-level tail and decode fallback passed.');

// Mock the native IPC channel, never the clock or an external service.
const streamCode = readFileSync(new URL('../crates/notdot-orb/src/speech_stream.rs', import.meta.url),'utf8')
  .split('inline_js = r#"')[1].split('"#)]')[0].replaceAll('export ', '');
function player() {
  const calls = [], appended = [];
  const buffer = Object.assign(new EventTarget(), {
    appendBuffer(bytes) { appended.push(bytes.length); this.dispatchEvent(new Event('updateend')); },
  });
  const source = Object.assign(new EventTarget(), {
    readyState:'closed', addSourceBuffer:()=>buffer,
    endOfStream(why) { this.end = why ?? 'ok'; this.readyState='ended'; },
  });
  const core = {
    Channel:class {},
    invoke(command,args) {
      calls.push(command);
      this.channel=args.chunks;
      return new Promise((resolve,reject)=>Object.assign(this,{resolve,reject}));
    },
  };
  const media = class { static isTypeSupported() { return true; } constructor(){return source;} };
  const test = { window:{__TAURI__:{core},MediaSource:media}, MediaSource:media,
    URL:{createObjectURL:()=>'blob:reply',revokeObjectURL:()=>{}}, Blob, performance, setTimeout, clearTimeout };
  vm.runInNewContext(streamCode,test);
  const reply=test.firstSpeech('Hello',null);
  const push=n=>core.channel.onmessage(new ArrayBuffer(n));
  return {test,core,source,reply,push,appended,calls};
}
{
  const {test,reply,core,push,source,appended,calls}=player();
  push(7000);
  assert.equal(test.firstClipStats().progressive,false);
  push(1000);
  assert.equal(await reply,'blob:reply');
  source.readyState='open';source.dispatchEvent(new Event('sourceopen'));
  push(500);
  // The invoke result can precede the last ordered channel message.
  core.resolve({data:''});
  await Promise.resolve();
  push(0);
  assert.deepEqual(appended,[7000,1000,500]);
  assert.equal(source.end,'ok');
  assert.deepEqual(calls,['speak']);
  test.releaseClip('blob:reply');
}
{
  const {reply,push,core}=player();
  push(2000);push(0);core.resolve({data:''});
  assert.equal((await reply).size,2000);
}
{
  const {reply,push,core,source,test}=player();
  push(8000);await reply;
  source.readyState='open';source.dispatchEvent(new Event('sourceopen'));
  core.reject(Error('Interrupted'));
  await Promise.resolve();
  assert.equal(source.end,'network');
  test.releaseClip('blob:reply');
}
{
  const {reply,push,source,test,appended}=player();
  push(8000);test.releaseClip(await reply);
  source.readyState='open';source.dispatchEvent(new Event('sourceopen'));
  push(4000);
  assert.deepEqual(appended,[]);
}
{
  const {reply,core}=player();
  core.reject(Error('No voice key'));
  await assert.rejects(reply,/No voice key/);
}
console.log('Progressive playback ordering, short clip, disposal and provider failures passed.');
for (const scenario of ['recover','cancel','partial','abort','oversize','replaced']) {
  const {test,reply,push,calls}=player();
  push(8000);
  const url=await reply;
  const revoked=[];
  test.URL.revokeObjectURL=value=>revoked.push(value);
  test.URL.createObjectURL=blob=>{
    assert.equal(blob.size,8500);
    return 'blob:complete';
  };
  let attempts=0;
  const audio={
    src:url, currentTime:0, played:{length:scenario==='partial'?1:0},
    async play(){
      if (++attempts===1) throw new DOMException('failed',
        scenario==='abort'?'AbortError':'NotSupportedError');
      assert.equal(this.src,'blob:complete');
    },
  };
  const playing=test.playClip(audio,url);
  await Promise.resolve();
  if(scenario==='cancel') test.releaseClip(url);
  if(scenario==='replaced') audio.src='blob:other';
  push(scenario==='oversize'?1024*1024:500);
  push(0);
  if(scenario==='recover') await playing;
  else await assert.rejects(playing,/failed/);
  if(scenario!=='cancel') test.releaseClip(url);
  assert.equal(attempts,scenario==='recover'?2:1);
  assert.deepEqual(calls,['speak']);
  assert.deepEqual(revoked,scenario==='recover'?['blob:complete',url]:[url]);
}
console.log('Single-request recovery, cancellation and replay guards passed.');
