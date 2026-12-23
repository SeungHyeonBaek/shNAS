<<<<<<< HEAD
const VERSION='shnas-shell-v279-security-20261224';const APP_VERSION='20261224-r279-security';
// Everything index.html loads, plus the standalone editor pages. Keep in step with index.html.
const SHELL=['/','/office','/text','/hwp','/assets/icon-32.png?v=20260905-r201-vault-gallery-shared-1-appicon','/assets/icon-192.png?v=20260905-r201-vault-gallery-shared-1-appicon','/assets/icon-180.png?v=20260905-r201-vault-gallery-shared-1-appicon','/assets/manifest.json?v=20261223-r265-item-menu','/assets/shnas.css?v=20261224-r274-albums','/assets/operations-r203.js?v=20261223-r269-lost-styles','/assets/shnas-image-viewer-r213.js?v=20261223-r266-split','/assets/shnas-player-r215.js?v=20261019-r215-continuity','/assets/recovery-r205.js?v=20261002-r206-security','/assets/behavior-r205.js?v=20261223-r245-first-run','/assets/browse-position-r215.js?v=20261224-r276-split','/assets/transfer-download-r216.js?v=20261223-r269-lost-styles','/assets/transfer-upload-r216.js?v=20261031-r234-direct-small','/assets/app-ui-r217.js?v='+APP_VERSION,'/assets/locale-r276.js?v=20261224-r279-security','/assets/strings-ko-r276.js?v=20261224-r279-security','/assets/strings-en-r276.js?v=20261224-r279-security','/assets/photo-library-r273.js?v=20261224-r274-albums','/assets/photo-albums-r274.js?v=20261224-r274-albums','/assets/storage-native.js?v=20261223-r269-lost-styles','/assets/storage-moves.js?v=20261223-r269-lost-styles','/assets/shnas-polish-r194.js?v=20261210-r236-clean','/assets/shnas-mobile-r195.js?v=20261210-r236-clean','/assets/media-focus-r213.js?v=20261223-r256-gallery-viewer','/assets/media-navigation-r215.js?v=20261030-r231-vault-media','/assets/app-center-r217.js?v=20261224-r273-photos','/assets/ui-details-r215.js?v=20261223-r269-lost-styles','/assets/interaction-back-r215.js?v=20261019-r215-back-1','/assets/ui-design-r220.js?v=20261224-r273-photos','/assets/setup-checklist-r232.js?v=20261223-r268-recovery-kit','/assets/backup-locations-r239.js?v=20261222-r239-locations','/assets/start-guard-r272.js?v=20261224-r272-save-files','/assets/save-file-r272.js?v=20261224-r272-save-files','/assets/item-menu-r265.js?v=20261223-r265-item-menu','/assets/connect-kit-r264.js?v=20261223-r263-network-drive','/assets/network-drive-r263.js?v=20261223-r265-item-menu','/assets/internet-drive-r264.js?v=20261223-r263-network-drive','/assets/system-update-r249.js?v=20261223-r258-version','/assets/ui-overlays-r221.js?v=20261025-r222-shnas','/assets/icon-512.png?v=20260905-r201-vault-gallery-shared-1-appicon'];
const OPTIONAL_UI=['/assets/media-experience-r215.js?v=20261019-r215-continuity','/assets/file-actions-r215.js?v=20261223-r269-lost-styles'];OPTIONAL_UI.push('/assets/gallery-r215.js?v=20261224-r274-albums');OPTIONAL_UI.push('/assets/admin-panels-r215.js?v=20261223-r271-app-names');OPTIONAL_UI.push('/assets/vault-r276.js?v=20261224-r279-security');OPTIONAL_UI.push('/assets/pim-r266.js?v=20261223-r266-split');OPTIONAL_UI.push('/assets/storage-pools-r266.js?v=20261223-r266-split');OPTIONAL_UI.push('/assets/recovery-kit-r268.js?v=20261224-r272-save-files');
=======
const VERSION='shnas-shell-v278-pools-20261224';const APP_VERSION='20261224-r278-pools';
// Everything index.html loads, plus the standalone editor pages. Keep in step with index.html.
const SHELL=['/','/office','/text','/hwp','/assets/icon-32.png?v=20260905-r201-vault-gallery-shared-1-appicon','/assets/icon-192.png?v=20260905-r201-vault-gallery-shared-1-appicon','/assets/icon-180.png?v=20260905-r201-vault-gallery-shared-1-appicon','/assets/manifest.json?v=20261223-r265-item-menu','/assets/shnas.css?v=20261224-r274-albums','/assets/operations-r203.js?v=20261223-r269-lost-styles','/assets/shnas-image-viewer-r213.js?v=20261223-r266-split','/assets/shnas-player-r215.js?v=20261019-r215-continuity','/assets/recovery-r205.js?v=20261002-r206-security','/assets/behavior-r205.js?v=20261223-r245-first-run','/assets/browse-position-r215.js?v=20261224-r276-split','/assets/transfer-download-r216.js?v=20261223-r269-lost-styles','/assets/transfer-upload-r216.js?v=20261031-r234-direct-small','/assets/app-ui-r217.js?v='+APP_VERSION,'/assets/locale-r276.js?v=20261224-r278-pools','/assets/strings-ko-r276.js?v=20261224-r278-pools','/assets/strings-en-r276.js?v=20261224-r278-pools','/assets/photo-library-r273.js?v=20261224-r274-albums','/assets/photo-albums-r274.js?v=20261224-r274-albums','/assets/storage-native.js?v=20261223-r269-lost-styles','/assets/storage-moves.js?v=20261223-r269-lost-styles','/assets/shnas-polish-r194.js?v=20261210-r236-clean','/assets/shnas-mobile-r195.js?v=20261210-r236-clean','/assets/media-focus-r213.js?v=20261223-r256-gallery-viewer','/assets/media-navigation-r215.js?v=20261030-r231-vault-media','/assets/app-center-r217.js?v=20261224-r273-photos','/assets/ui-details-r215.js?v=20261223-r269-lost-styles','/assets/interaction-back-r215.js?v=20261019-r215-back-1','/assets/ui-design-r220.js?v=20261224-r273-photos','/assets/setup-checklist-r232.js?v=20261223-r268-recovery-kit','/assets/backup-locations-r239.js?v=20261222-r239-locations','/assets/start-guard-r272.js?v=20261224-r272-save-files','/assets/save-file-r272.js?v=20261224-r272-save-files','/assets/item-menu-r265.js?v=20261223-r265-item-menu','/assets/connect-kit-r264.js?v=20261223-r263-network-drive','/assets/network-drive-r263.js?v=20261223-r265-item-menu','/assets/internet-drive-r264.js?v=20261223-r263-network-drive','/assets/system-update-r249.js?v=20261223-r258-version','/assets/ui-overlays-r221.js?v=20261025-r222-shnas','/assets/icon-512.png?v=20260905-r201-vault-gallery-shared-1-appicon'];
const OPTIONAL_UI=['/assets/media-experience-r215.js?v=20261019-r215-continuity','/assets/file-actions-r215.js?v=20261223-r269-lost-styles'];OPTIONAL_UI.push('/assets/gallery-r215.js?v=20261224-r274-albums');OPTIONAL_UI.push('/assets/admin-panels-r215.js?v=20261223-r271-app-names');OPTIONAL_UI.push('/assets/vault-r276.js?v=20261224-r276-split');OPTIONAL_UI.push('/assets/pim-r266.js?v=20261223-r266-split');OPTIONAL_UI.push('/assets/storage-pools-r266.js?v=20261224-r278-pools');OPTIONAL_UI.push('/assets/recovery-kit-r268.js?v=20261224-r278-pools');
>>>>>>> origin/feat/r278-encrypted-pools
const shellKey=url=>url.pathname+url.search;
self.addEventListener('install',event=>event.waitUntil(caches.open(VERSION).then(cache=>cache.addAll(SHELL)).then(()=>self.skipWaiting())));
self.addEventListener('activate',event=>event.waitUntil(caches.keys().then(keys=>Promise.all(keys.filter(key=>key.startsWith('shnas-shell-')&&key!==VERSION).map(key=>caches.delete(key)))).then(()=>self.clients.claim())));

// Secure-folder media used to be downloaded and decrypted in full before the first
// frame, because a plain (non-fragmented) MP4 cannot be fed to MediaSource. That is
// why a large vault video felt like it never buffered. Here the worker answers Range
// requests for a virtual URL: it maps a plaintext byte range onto the exact ciphertext
// chunks that cover it, fetches only those with Range, and decrypts them. The <video>
// element then streams and seeks natively. The key stays inside the worker as a
// non-extractable CryptoKey and never leaves the origin.
const VAULT_STREAM_PREFIX='/__shnas_vault_stream__/';
const VAULT_TAG_BYTES=28;
const VAULT_CHUNK_CACHE=12;
// AES-GCM authenticates a whole chunk, so a chunk is the smallest unit that can
// be released -- its size is the floor on start-up latency. Items already stored
// use 8 MiB chunks, which cannot be changed without re-encrypting them. What can
// change is how fast that first chunk arrives: fetching it as several concurrent
// sub-ranges uses more of the link than one sequential response, because a single
// response is limited by one connection's window while the browser will run
// several in parallel. Only the chunks the reader is actually blocked on are split;
// the rest stay whole so the request count does not grow for no benefit.
const VAULT_CHUNK_SPLIT_MIN_BYTES=2*1024*1024;
const VAULT_CHUNK_SPLIT_WAYS=4;
const vaultStreams=new Map();
const vaultChunks=new Map();
// Outstanding requests are shared only within the same live vault session.
const vaultPending=new Map();
function vaultRequireLive(token,session){if(vaultStreams.get(token)!==session)throw new Error('vault-stream-closed')}

function vaultCachePut(key,bytes){
 vaultChunks.set(key,bytes);
 while(vaultChunks.size>VAULT_CHUNK_CACHE){const oldest=vaultChunks.keys().next();if(oldest.done)break;vaultChunks.delete(oldest.value)}
}
function vaultForget(token){
 vaultStreams.get(token)?.controller?.abort();
 vaultStreams.delete(token);
 for(const key of [...vaultPending.keys()])if(key.startsWith(token+':'))vaultPending.delete(key);
 for(const key of [...vaultChunks.keys()])if(key.startsWith(token+':'))vaultChunks.delete(key);
}
function vaultForgetAll(){for(const session of vaultStreams.values())session.controller?.abort();vaultStreams.clear();vaultChunks.clear();vaultPending.clear()}
function vaultAad(session,index){
 return new TextEncoder().encode('shNAS-vault-v1:part:'+session.id+':'+index+':'+session.plaintextSize);
}
async function vaultCipherRange(session,start,end){
 const response=await fetch('/api/v2/vault/items/'+encodeURIComponent(session.id),{
  credentials:'same-origin',cache:'no-store',signal:session.controller?.signal,headers:{Range:'bytes='+start+'-'+end}
 });
 if(!(response.status===206||response.status===200))throw new Error('vault-range-unavailable');
 return new Uint8Array(await response.arrayBuffer());
}
// The pieces are reassembled in order and the result is authenticated as one
// chunk, so a short or reordered piece fails the tag check exactly as a corrupt
// single response would. Splitting changes only how the bytes are fetched.
async function vaultCipherSplit(session,start,total,ways){
 const width=Math.ceil(total/ways);
 const spans=[];
 for(let offset=0;offset<total;offset+=width)spans.push([start+offset,start+Math.min(total,offset+width)-1]);
 const parts=await Promise.all(spans.map(([from,to])=>vaultCipherRange(session,from,to)));
 const payload=new Uint8Array(total);
 let cursor=0;
 for(const part of parts){
  if(cursor+part.length>total)throw new Error('vault-range-mismatch');
  payload.set(part,cursor);cursor+=part.length;
 }
 if(cursor!==total)throw new Error('vault-range-mismatch');
 return payload;
}
async function vaultChunk(token,session,index,options){
 vaultRequireLive(token,session);
 const key=token+':'+index;
 const shared=vaultPending.get(key);
 if(shared&&shared.session===session)return shared.promise;
 const entry={session,promise:null};
 entry.promise=vaultChunkUnshared(token,session,index,options).finally(()=>{if(vaultPending.get(key)===entry)vaultPending.delete(key)});
 // Do not retain an unbounded promise index; excess reads use the normal path.
 if(vaultPending.size<64)vaultPending.set(key,entry);
 return entry.promise;
}
async function vaultChunkUnshared(token,session,index,options){
 vaultRequireLive(token,session);
 const key=token+':'+index;
 const hit=vaultChunks.get(key);
 if(hit){vaultChunks.delete(key);vaultChunks.set(key,hit);return hit}
 const plainLength=Math.min(session.chunkSize,Math.max(0,session.plaintextSize-index*session.chunkSize));
 const start=index*(session.chunkSize+VAULT_TAG_BYTES);
 const total=plainLength+VAULT_TAG_BYTES;
 const split=options?.split&&total>=VAULT_CHUNK_SPLIT_MIN_BYTES;
 const payload=split
  ?await vaultCipherSplit(session,start,total,VAULT_CHUNK_SPLIT_WAYS)
  :await vaultCipherRange(session,start,start+total-1);
 if(payload.length!==total)throw new Error('vault-range-mismatch');
 vaultRequireLive(token,session);
 const plain=new Uint8Array(await crypto.subtle.decrypt(
  {name:'AES-GCM',iv:payload.subarray(0,12),additionalData:vaultAad(session,index)},
  session.key,payload.subarray(12)
 ));
 vaultRequireLive(token,session);
 vaultCachePut(key,plain);
 return plain;
}
function vaultParseRange(raw,size){
 if(!raw)return {start:0,end:Math.max(0,size-1),partial:false};
 const match=/^bytes=(\d*)-(\d*)$/.exec(String(raw).trim());
 if(!match)return null;
 const left=match[1],right=match[2];
 let start,end;
 if(left){start=Number(left);end=right?Number(right):size-1}
 else if(right){const count=Number(right);if(!count)return null;start=Math.max(0,size-count);end=size-1}
 else return null;
 if(!Number.isFinite(start)||!Number.isFinite(end)||start>end||start>=size)return null;
 return {start,end:Math.min(end,size-1),partial:true};
}
// The body is a stream, not a buffer: a two-hour film must never be assembled in
// memory, and answering a no-Range request with a truncated 206 would be invalid.
// Cancelling the stream (which the element does on every seek) stops the fetching.
//
// Chunks are fetched ahead of the reader rather than one at a time. Pulling
// strictly in sequence made every chunk pay a full request round trip plus its
// decrypt before the next one even started, so start-up and seek latency grew
// with the number of chunks the player asked for. A small window of in-flight
// chunks overlaps those round trips while still bounding memory to that window.
//
// The window opens only after the first chunk lands. Nothing can be handed to the
// player until chunk zero is complete (AES-GCM authenticates a whole chunk), so
// prefetching its successors immediately just makes them compete for the same
// bandwidth and pushes the first frame further out. Measured on a shared-link
// model, a cold open of a 64 MiB item reached its first byte in 3180 ms with the
// window open from the start versus 1114 ms when chunk zero ran alone.
const VAULT_STREAM_READAHEAD=3;
function vaultSpanStream(token,session,start,end){
 let nextIndex=Math.floor(start/session.chunkSize);
 let cursor=start;
 const lastIndex=Math.min(session.chunkCount-1,Math.floor(end/session.chunkSize));
 const inflight=new Map();
 let cancelled=false;
 // Until the first chunk of this span has been delivered, the window is 1: the
 // reader is blocked on that chunk regardless, so sharing the link with its
 // successors only delays it.
 let opened=false;
 const fill=()=>{
  const width=opened?VAULT_STREAM_READAHEAD:1;
  while(!cancelled&&inflight.size<width&&nextIndex+inflight.size<=lastIndex){
   const index=nextIndex+inflight.size;
   // The chunk the reader is waiting on is the only one worth splitting: it is on
   // the critical path, while its successors are prefetch and would just take
   // bandwidth from it.
   const split=!opened&&index===nextIndex;
   // A rejection here is settled when the chunk is consumed, not now, so an
   // unobserved rejection cannot escape while it waits in the window.
   inflight.set(index,vaultChunk(token,session,index,{split}).catch(error=>({__error:error})));
  }
 };
 return new ReadableStream({
  start(){fill()},
  async pull(controller){
   if(cancelled)return;
   if(cursor>end||nextIndex>lastIndex){controller.close();return}
   const index=nextIndex;
   let pending=inflight.get(index);
   if(!pending){fill();pending=inflight.get(index)||vaultChunk(token,session,index,{split:!opened}).catch(error=>({__error:error}))}
   const plain=await pending;
   inflight.delete(index);
   nextIndex=index+1;
   if(cancelled)return;
   if(plain&&plain.__error){controller.error(plain.__error);return}
   if(vaultStreams.get(token)!==session){cancelled=true;inflight.clear();controller.error(new Error('vault-stream-closed'));return}
   const base=index*session.chunkSize;
   const from=Math.max(0,cursor-base);
   const to=Math.min(plain.length,end-base+1);
   if(to>from){controller.enqueue(plain.subarray(from,to));cursor=base+to}
   // The player has bytes now, so widening the window costs it nothing.
   opened=true;
   if(cursor>end||nextIndex>lastIndex){controller.close();return}
   fill();
  },
  cancel(){cancelled=true;inflight.clear()}
 });
}
async function vaultStreamResponse(token,request){
 const session=vaultStreams.get(token);
 if(!session)return new Response('vault-stream-closed',{status:404});
 const size=session.plaintextSize;
 const headers={'content-type':session.mime||'application/octet-stream','accept-ranges':'bytes','cache-control':'no-store'};
 if(request.method==='HEAD')return new Response(null,{status:200,headers:{...headers,'content-length':String(size)}});
 const raw=request.headers.get('range');
 if(size===0)return raw?new Response(null,{status:416,headers:{...headers,'content-range':'bytes */0'}}):new Response(null,{status:200,headers:{...headers,'content-length':'0'}});
 const span=vaultParseRange(raw,size);
 if(!span)return new Response(null,{status:416,headers:{...headers,'content-range':'bytes */'+size}});
 const body=vaultSpanStream(token,session,span.start,span.end);
 const count=span.end-span.start+1;
 if(!raw)return new Response(body,{status:200,headers:{...headers,'content-length':String(size)}});
 return new Response(body,{status:206,headers:{
  ...headers,'content-length':String(count),
  'content-range':'bytes '+span.start+'-'+span.end+'/'+size
 }});
}
self.addEventListener('message',event=>{
 const data=event.data;
 if(data==='SKIP_WAITING'||data?.type==='SKIP_WAITING'){self.skipWaiting();if(typeof event.waitUntil==='function')event.waitUntil(self.skipWaiting());return}
 if(data?.type==='vault-stream-open'){
  const {token,id,key,chunkSize,chunkCount,plaintextSize,mime}=data;
  if(typeof token!=='string'||!token||typeof id!=='string'||!id||!key)return;
  if(!Number.isSafeInteger(chunkSize)||chunkSize<=0||!Number.isSafeInteger(chunkCount)||chunkCount<=0||!Number.isSafeInteger(plaintextSize)||plaintextSize<0)return;
  vaultForget(token);
  vaultStreams.set(token,{id,key,chunkSize,chunkCount,plaintextSize,mime:String(mime||'application/octet-stream'),controller:new AbortController()});
  event.source?.postMessage?.({type:'vault-stream-ready',token});
  return;
 }
 if(data?.type==='vault-stream-close'&&typeof data.token==='string'){vaultForget(data.token);return}
 if(data?.type==='vault-stream-purge'){vaultForgetAll();return}
});
// Web Push. A NAS has to be able to say a disk failed while no tab is open,
// which is the whole reason this handler exists rather than an in-page toast.
self.addEventListener('push',event=>{
 // A push with no readable body still deserves to reach the operator: the
 // alternative is silence, and the point of the alert is that something is
 // wrong. Fall back to a generic title rather than dropping it.
 let title='shNAS',body='',tag='shnas-alert',url='/';
 try{
  const data=event.data?event.data.json():null;
  if(data&&typeof data==='object'){
   if(typeof data.title==='string'&&data.title)title=data.title;
   if(typeof data.body==='string')body=data.body;
   if(typeof data.tag==='string'&&data.tag)tag=data.tag;
   if(typeof data.url==='string'&&data.url.startsWith('/'))url=data.url;
  }
 }catch(_){
  body='';
 }
 event.waitUntil(self.registration.showNotification(title,{
  body,
  tag,
  // Replace rather than stack: a pool that keeps reporting the same state
  // should not bury everything else under duplicates.
  renotify:false,
  icon:'/assets/icon-192.png',
  badge:'/assets/icon-192.png',
  data:{url},
 }));
});
self.addEventListener('notificationclick',event=>{
 event.notification.close();
 const target=event.notification.data&&typeof event.notification.data.url==='string'?event.notification.data.url:'/';
 event.waitUntil((async()=>{
  const clients=await self.clients.matchAll({type:'window',includeUncontrolled:true});
  // Reuse an open tab so clicking an alert does not pile up windows.
  for(const client of clients){
   if(new URL(client.url).origin===location.origin){
    await client.focus();
    if('navigate'in client)await client.navigate(target).catch(()=>{});
    return;
   }
  }
  await self.clients.openWindow(target);
 })());
});
self.addEventListener('fetch',event=>{
 const request=event.request,url=new URL(request.url);
 if(url.origin===location.origin&&url.pathname.startsWith(VAULT_STREAM_PREFIX)){
  if(request.method!=='GET'&&request.method!=='HEAD')return;
  const token=decodeURIComponent(url.pathname.slice(VAULT_STREAM_PREFIX.length));
  event.respondWith(vaultStreamResponse(token,request).catch(()=>new Response('vault-stream-failed',{status:502})));
  return;
 }
 // Keep static navigation shells available when a device goes offline and is
 // reopened. API responses are deliberately never cached here; only these
 // user-data-free HTML shells are used as a fallback.
 if(request.method==='GET'&&request.mode==='navigate'&&url.origin===location.origin){
  event.respondWith((async()=>{
   try{return await fetch(request)}catch(_){
    const cached=await caches.match(request,{ignoreSearch:true})||await caches.match('/');
    return cached||new Response('shNAS is offline',{status:503,headers:{'content-type':'text/plain;charset=utf-8'}});
   }
  })());
  return;
 }
 if(request.method!=='GET'||request.headers.has('Authorization')||url.origin!==location.origin||url.pathname.startsWith('/api/')||(!SHELL.includes(shellKey(url))&&!OPTIONAL_UI.includes(shellKey(url))))return;
 event.respondWith((async()=>{const cache=await caches.open(VERSION),cached=await cache.match(request,{ignoreSearch:false});if(cached)return cached;const response=await fetch(request);if(OPTIONAL_UI.includes(shellKey(url))&&response.ok&&response.type!=='opaque'){const pending=cache.put(request,response.clone()).catch(()=>{});event.waitUntil(pending);}return response;})());
});
// Keep the mobile helper available when the PWA/Android shell is offline. Every URL
// here must exist: cache.addAll rejects on a single 404 and the whole install fails.
const MOBILE_SHELL=[
 '/assets/shnas-mobile-r195.js?v=20261210-r236-clean'
];
self.addEventListener('install',event=>event.waitUntil(caches.open(VERSION).then(cache=>cache.addAll(MOBILE_SHELL))));
self.addEventListener('fetch',event=>{
 const request=event.request,url=new URL(request.url);
 if(request.method!=='GET'||request.headers.has('Authorization')||url.origin!==location.origin||!MOBILE_SHELL.includes(shellKey(url))||SHELL.includes(shellKey(url)))return;
 event.respondWith(caches.match(request,{ignoreSearch:false}).then(cached=>cached||fetch(request)));
});

