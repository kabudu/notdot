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
