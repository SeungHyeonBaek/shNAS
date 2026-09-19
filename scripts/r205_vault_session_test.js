'use strict';
// Source-level lifecycle tests. No server, password, network or user data.
const fs=require('fs'),vm=require('vm'),path=require('path');
const {webcrypto}=require('crypto');
const root=path.resolve(__dirname,'..');
const app=fs.readFileSync(path.join(root,'web/app.js'),'utf8');
const sw=fs.readFileSync(path.join(root,'web/sw.js'),'utf8');
const checks=[];const check=(name,value)=>{checks.push({name,passed:!!value});if(!value)throw Error(name)};
const code=(from,to)=>app.slice(app.indexOf(from),app.indexOf(to,app.indexOf(from)));
async function main(){
 const timerContext={DOMException,EventTarget,Event,AbortController,setTimeout,clearTimeout,Promise,Error};
 vm.createContext(timerContext);vm.runInContext(code('function vaultLoadedMedia(', 'async function vaultThumbnailFrame('),timerContext);
 let el=new EventTarget();el.readyState=0;el.seeking=false;
 const c=new AbortController(),pending=timerContext.vaultLoadedMedia(el,'loadedmetadata',{signal:c.signal,timeout:20}).then(()=>false,e=>e.name==='AbortError');c.abort();check('media-wait-aborts',await pending);
 el=new EventTarget();el.readyState=1;el.seeking=false;
 check('metadata-alone-cannot-satisfy-frame-wait',await timerContext.vaultLoadedMedia(el,'seeked',{timeout:10}).then(()=>false,e=>e.message==='vault-thumbnail-timeout'));
 el.readyState=2;check('decoded-frame-completes-wait',await timerContext.vaultLoadedMedia(el,'seeked',{timeout:10}).then(()=>true));
 el=new EventTarget();el.readyState=0;
 const decoding=timerContext.vaultLoadedMedia(el,'loadedmetadata',{timeout:100}).then(()=>false,e=>e.message==='vault-thumbnail-decode-failed');el.dispatchEvent(new Event('error'));check('decode-error-releases-wait',await decoding);
 const listeners=new Set(),messages=[];
 const controller={postMessage(message){messages.push(message);if(message.type==='vault-stream-open'&&!controller.defer)queueMicrotask(()=>{for(const listener of listeners)listener({source:controller,data:{type:'vault-stream-ready',token:message.token}})})}};
 function tab(){const context={crypto:webcrypto,DOMException,AbortController,setTimeout,clearTimeout,encodeURIComponent,Error,navigator:{serviceWorker:{addEventListener(type,listener){listeners.add(listener)},removeEventListener(type,listener){listeners.delete(listener)}}},vaultSwController:()=>controller};vm.createContext(context);vm.runInContext(code('async function vaultSwStreamOpen(', 'async function streamVaultRange('),context);return context}
 const item={id:'synthetic-item',chunk_size:1048576,chunk_count:1,plaintext_size:1024},key={};
 const left=await tab().vaultSwStreamOpen(item,{},key,'video/mp4'),right=await tab().vaultSwStreamOpen(item,{},key,'video/mp4');
 check('two-tabs-never-collide-on-first-stream',left.token!==right.token);check('ready-handshake-listeners-are-released',listeners.size===0);
 controller.defer=true;const abort=new AbortController();const opening=tab().vaultSwStreamOpen(item,{},key,'video/mp4',{signal:abort.signal}).then(()=>false,e=>e.name==='AbortError');abort.abort();
 check('opening-stream-can-be-cancelled',await opening);check('cancelled-open-closes-worker-session',messages.at(-1).type==='vault-stream-close');check('cancelled-open-listeners-are-released',listeners.size===0);
 const handlers={};const worker={TextEncoder,TextDecoder,Uint8Array,Map,Set,Promise,Error,URL,Response,Headers,ReadableStream,AbortController,crypto:webcrypto,setTimeout,clearTimeout,console,location:{origin:'https://synthetic.invalid'},self:{addEventListener(name,fn){handlers[name]=fn},clients:{},skipWaiting(){}},caches:{}};
 vm.createContext(worker);vm.runInContext(sw,worker);
 const a=new AbortController(),b=new AbortController();worker.a=a;worker.b=b;
 vm.runInContext("vaultStreams.set('a',{controller:a});vaultStreams.set('b',{controller:b});vaultForget('a')",worker);
 check('closing-stream-aborts-owned-network-requests',a.signal.aborted);check('closing-stream-does-not-abort-other-tab',!b.signal.aborted);
 vm.runInContext('vaultForgetAll()',worker);check('locking-purges-all-live-network-work',b.signal.aborted&&vm.runInContext('vaultStreams.size===0&&vaultChunks.size===0&&vaultPending.size===0',worker));
 console.log(JSON.stringify({passed:true,count:checks.length,checks},null,2));
}
main().catch(e=>{console.error(JSON.stringify({passed:false,checks,error:e.stack},null,2));process.exitCode=1});
