import {readFileSync} from 'node:fs';
import vm from 'node:vm';
import assert from 'node:assert/strict';
const handlers=new Map(),sent=[],positions=[],attributes=new Map();
let visualState;
const control={addEventListener:(name,fn)=>handlers.set(name,fn),setPointerCapture(){},setAttribute:(key,value)=>attributes.set(key,value),removeAttribute:key=>attributes.delete(key),dataset:{}};
const main={outerPosition:async()=>({x:100,y:200}),scaleFactor:async()=>2,setPosition:async p=>positions.push(p)};
const context={console,Math,window:{__TAURI__:{window:{Window:{getByLabel:async()=>main}},dpi:{PhysicalPosition:class {constructor(x,y){this.x=x;this.y=y;}}},event:{emitTo:async(label,name,p)=>sent.push(p),listen:async(name,fn)=>{visualState=fn;}}}},document:{querySelector:()=>control,addEventListener(){}}};
vm.runInNewContext(readFileSync(new URL('../assets/orb-input.js',import.meta.url),'utf8'),context);
const event=(x,y,button=0)=>({screenX:x,screenY:y,button,pointerId:1,ctrlKey:false});
const dispatch=(name,e)=>handlers.get(name)(e);
const flush=()=>new Promise(resolve=>setImmediate(resolve));
// A click speaks once. Small pointer jitter remains a click.
dispatch('pointerdown',event(20,20));await dispatch('pointermove',event(22,21));dispatch('pointerup',event(22,21));dispatch('click',event(22,21));await flush();
assert.equal(sent.filter(p=>p.action==='click').length,1);assert.equal(positions.length,0);
assert.equal(sent.filter(p=>p.action==='blur').length,1,'Pointer use clears the visual keyboard focus cue before a click or drag.');
// Drag follows physical display coordinates and cannot also activate speech.
dispatch('pointerdown',event(20,20));await dispatch('pointermove',event(50,40));dispatch('pointerup',event(50,40));dispatch('click',event(50,40));await flush();
assert.deepEqual({...positions.at(-1)},{x:160,y:240});assert.equal(sent.filter(p=>p.action==='click').length,1);
// Remote desktops may coalesce the last move. Release must land at its position.
dispatch('pointerdown',event(20,20));await dispatch('pointermove',event(35,30));dispatch('pointerup',event(80,60));dispatch('click',event(80,60));await flush();
assert.deepEqual({...positions.at(-1)},{x:220,y:280});assert.equal(sent.filter(p=>p.action==='click').length,1);
// Movement after release never drags, and cancellation clears a pending gesture.
const count=positions.length;await dispatch('pointermove',event(90,90));dispatch('pointerdown',event(20,20));dispatch('pointercancel',event(20,20));await dispatch('pointermove',event(90,90));await flush();assert.equal(positions.length,count);
// Right-click is reserved for Settings.
dispatch('pointerdown',event(20,20,2));dispatch('click',event(20,20,2));dispatch('contextmenu',{preventDefault(){}});await flush();assert.equal(sent.filter(p=>p.action==='click').length,1);assert.equal(sent.filter(p=>p.action==='settings').length,1);
console.log('Orb input: click, jitter, scaled drag, release, cancellation and Settings passed.');

// Native click surface exposes task changes, including updates while still idle.
for(const status of ['Two tasks need your attention.', 'One task finished successfully.', 'No saved task updates.']){
 visualState({payload:{mode:'idle',status,help:'Hey Ava',pressed:null}});
 assert.equal(attributes.get('aria-label'),'notdot voice companion. '+status);
}
visualState({payload:{mode:'speaking',status:'Speaking. Press Escape to stop.',pressed:'false'}});
assert.equal(attributes.get('aria-label'),'notdot voice companion. Speaking. Press Escape to stop.');
visualState({payload:{mode:'idle',help:'Hey Ava',pressed:null}});
assert.equal(attributes.get('aria-label'),'notdot voice companion. Ready. Hey Ava');
// Exercise the actual WASM bridge producer, not a separately reimplemented payload.
const source=readFileSync(new URL('../crates/notdot-orb/src/lib.rs',import.meta.url),'utf8');
const bridge=source.slice(source.indexOf('export function installOrbControls(){'),source.indexOf('let resizeQueue=')).replace('export function','function');
const observers=[],forwarded=[];
const statusNode={textContent:'One task needs attention.'};
const orb={dataset:{state:'idle'},title:'Hey Ava',getAttribute:()=>null};
let forward;const producer={document:{addEventListener(){},getElementById:id=>id==='orb'?orb:statusNode},window:{__TAURI__:{event:{emitTo:async(label,name,p)=>forwarded.push(p),listen:async(name,fn)=>{forward=fn;}}}},MutationObserver:class{constructor(fn){this.fn=fn;}observe(node,options){observers.push({node,options,notify:this.fn});}}};
vm.runInNewContext(bridge+';installOrbControls();',producer);
let focused=false;orb.focus=()=>{focused=true};
forward({payload:{action:'focus'}});assert.equal(focused,true);
orb.getAttribute=name=>name==='aria-label'?'Listening for a follow-up.':null;
const labelObserver=observers.find(o=>o.node===orb);
assert.ok(labelObserver.options.attributeFilter.includes('aria-label'));
labelObserver.notify();visualState({payload:forwarded.at(-1)});
assert.equal(attributes.get('aria-label'),'Listening for a follow-up. One task needs attention.');
const statusObserver=observers.find(o=>o.node===statusNode);
assert.ok(statusObserver.options.childList&&statusObserver.options.characterData&&statusObserver.options.subtree);
statusObserver.notify();
assert.equal(forwarded.at(-1).status,'One task needs attention.');
statusNode.textContent='All tasks finished.';statusObserver.notify();
assert.equal(forwarded.at(-1).status,'All tasks finished.');
console.log('Orb accessibility: task status producer and native label passed.');

// Settings-to-setup transitions issue overlapping native size changes.
// The last requested window must win even when the first operation is slow.
const nativeSizes=[], nativeModes=[];
let releaseFirst;
const gate=new Promise(resolve=>{releaseFirst=resolve;});
let reads=0;
const nativeWindow={setSize:async size=>nativeSizes.push([size.width,size.height]),outerPosition:async()=>({x:16,y:16}),outerSize:async()=>({width:450,height:540}),setPosition:async()=>{}};
const resizeContext={screen:{availWidth:1920,availHeight:1080},window:{__TAURI__:{core:{invoke:async(name,p)=>nativeModes.push(p.collapsed)},window:{getCurrentWindow:()=>nativeWindow,currentMonitor:async()=>{if(++reads===1)await gate;return null;}},dpi:{LogicalSize:class{constructor(width,height){this.width=width;this.height=height;}}}}}};
const resizeSource=source.slice(source.indexOf('let resizeQueue='),source.indexOf('"#)]')).replace('export function resize','function resize');
vm.runInNewContext(resizeSource+';this.resize=resize;',resizeContext);
const shrinking=resizeContext.resize(360,360), reopening=resizeContext.resize(450,540);
await flush();releaseFirst();await Promise.all([shrinking,reopening]);
assert.deepEqual(nativeSizes,[[360,360],[450,540]]);
assert.equal(nativeModes.at(-1),false);
console.log('Native resize ordering: setup remains expanded after Settings closes.');

// Exercise the actual media monitor without connecting Web Audio or recording.
{
 const monitor=source.slice(source.indexOf('const clocks ='),source.indexOf('export function listenCapture')).replaceAll('export function','function');
 let now=0;
 const ctx={performance:{now:()=>now}};
 vm.runInNewContext(monitor,ctx);
 const audio=new EventTarget();
 const fire=name=>audio.dispatchEvent(new Event(name));
 ctx.watchClip(audio);
 audio.currentTime=0;
 fire('waiting'); // initial buffering
 fire('playing');
 now=250;audio.currentTime=.25;fire('timeupdate');
 assert.equal(ctx.playbackStats().maxLagMs,0);
 now=550;audio.currentTime=.35;fire('timeupdate');
 fire('waiting');fire('stalled');fire('playing');fire('pause');
 fire('playing');audio.ended=true;fire('pause');fire('ended');
 now=740;ctx.watchClip(audio);audio.ended=false;fire('playing');fire('error');
 assert.deepEqual({...ctx.playbackStats()},{clips:2,waits:1,stalls:1,pauses:1,errors:1,maxLagMs:200,maxGapMs:190});
 console.log('Media clock: buffering, pauses, delays, gaps and player reuse passed.');
}
