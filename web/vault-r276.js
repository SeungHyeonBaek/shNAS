/* r276: the secure folder. Names and contents are encrypted and decrypted here, in the browser; the
   server gets neither the passphrase nor the key. Loaded when a secure folder is opened or made.
   app-ui keeps what every page needs: whether the open path is a secure folder, the tile in the list,
   the key and lockVault(). The key only comes from here, so whoever holds it has this file. */
(()=>{'use strict';
const vaultEncoder=new TextEncoder(),vaultDecoder=new TextDecoder();
function vaultInitialPageLimit(){return matchMedia('(max-width:768px)').matches?VAULT_INITIAL_PAGE_LIMIT_MOBILE:VAULT_INITIAL_PAGE_LIMIT_DESKTOP}
function cancelVaultBrowse(){const demand=vaultBrowseDemand;vaultBrowseDemand=null;vaultBrowseCompletion=null;demand?.cancel?.()}
function requestVaultBrowseMore(){const demand=vaultBrowseDemand;if(!demand?.paused)return false;return demand.requestMore?.()===true}
function completeVaultBrowse(){const demand=vaultBrowseDemand;if(!demand)return false;return demand.complete?.()===true}
let vaultMetadataCacheSaveTimers=new Map();
function cancelVaultMetadataCacheSaves(vaultId=''){
 for(const [id,timer] of vaultMetadataCacheSaveTimers){if(vaultId&&id!==vaultId)continue;clearTimeout(timer);vaultMetadataCacheSaveTimers.delete(id)}
}
function vaultMetadataCacheKey(vaultId){return `shnas:vault-meta:${vaultId}`}
function vaultMetadataItemFingerprint(item){return [item?.id||'',item?.plaintext_size||0,item?.chunk_count||0,item?.name_nonce||'',item?.name_ciphertext||''].join('|')}
async function vaultMetadataRevision(folder){
 // Thumbnail generation updates the server's `modified` timestamp but does
 // not change encrypted name/type/path metadata. Keep that unrelated update
 // out of the cache fingerprint so a thumbnail refresh does not force every
 // name to be decrypted again.
 const source=(folder?.items||[]).map(vaultMetadataItemFingerprint).join('\n');
 const digest=await crypto.subtle.digest('SHA-256',vaultEncoder.encode(source));
 return bytesHex(new Uint8Array(digest));
}
function safeVaultMetadataCacheRead(vaultId){
 try{const raw=localStorage.getItem(vaultMetadataCacheKey(vaultId));return raw?JSON.parse(raw):null}catch{return null}
}
function safeVaultMetadataCacheWrite(vaultId,value){
 try{localStorage.setItem(vaultMetadataCacheKey(vaultId),JSON.stringify(value));return true}catch{return false}
}
function safeVaultMetadataCacheDelete(vaultId){try{localStorage.removeItem(vaultMetadataCacheKey(vaultId))}catch{}}
async function restoreVaultMetadataCache(folder,key){
 if(!folder?.id||!key)return {revision:'',complete:false,count:0};
 const generation=vaultMetadataRestoreGeneration,active=()=>vaultKey===key&&generation===vaultMetadataRestoreGeneration;
 let revision;try{revision=await vaultMetadataRevision(folder)}catch{return {revision:'',complete:false,count:0}}
 if(!active())return {revision,complete:false,count:0};
 const record=safeVaultMetadataCacheRead(folder.id);
 const partial=folder.paged===true;
 if(!record||record.v!==VAULT_METADATA_CACHE_VERSION||(!partial&&record.revision!==revision)||typeof record.payload!=='string'){
  if(record)safeVaultMetadataCacheDelete(folder.id);
  return {revision,complete:false,count:0};
 }
 try{
  const decoded=JSON.parse(vaultDecoder.decode(await vaultDecrypt(key,b64Bytes(record.payload),`metadata-index:${folder.id}`)));
  if(!active())return {revision,complete:false,count:0};
  if(decoded?.v!==VAULT_METADATA_CACHE_VERSION||!decoded.items||typeof decoded.items!=='object')throw Error('invalid-vault-metadata-cache');
  const valid=new Map((folder.items||[]).map(item=>[item.id,item]));let count=0;vaultMetadataCacheRecords.clear();
  for(const [id,value] of Object.entries(decoded.items)){
   if(!active())return {revision,complete:false,count:0};
   if(!value||typeof value!=='object'||typeof value._fingerprint!=='string')continue;
   const cached={...value};delete cached._fingerprint;const normalized=normalizeVaultMetadata(cached,{id});vaultMetadataCacheRecords.set(id,{fingerprint:value._fingerprint,value:normalized});
   const item=valid.get(id);if(!item||value._fingerprint!==vaultMetadataItemFingerprint(item))continue;
   vaultNames.set(id,normalized);count++;
  }
  const expected=Number(folder.item_count)||valid.size;return {revision,complete:record.complete===true&&count===expected,count};
 }catch{
  safeVaultMetadataCacheDelete(folder.id);return {revision,complete:false,count:0};
 }
}
function scheduleVaultMetadataCacheRestore(folder,key){
 if(!folder?.id||!key||vaultKey!==key||vaultMetadataRestorePending||vaultMetadataRestoreStarted)return;
 // Start immediately, but do not await it here. The first secure-folder
 // viewport can then reuse the encrypted index while the rest of the page is
 // being prepared. Deferring this until an idle callback made a cold browse
 // decrypt the same visible metadata one item at a time before the cache was
 // available.
 startVaultMetadataCacheRestore(folder,key);
}
function startVaultMetadataCacheRestore(folder,key){
 if(!folder?.id||!key||vaultKey!==key)return null;
 if(vaultMetadataRestorePending)return vaultMetadataRestorePending;
 if(vaultMetadataRestoreStarted)return null;
 vaultMetadataRestoreStarted=true;
 const pending=restoreVaultMetadataCache(folder,key).catch(()=>({revision:'',complete:false,count:0}));
 vaultMetadataRestorePending=pending;
 pending.then(()=>{if(vaultMetadataRestorePending===pending)vaultMetadataRestorePending=null});
 return pending;
}
async function persistVaultMetadataCache(folder,key,complete=true){
 if(!folder?.id||!key)return false;
 try{
  const revision=await vaultMetadataRevision(folder),items={};
  // A paged browse may stop after the first viewport. Do not replace a
  // previously complete/partial cache with only that page: nested secure
  // folders still need the cached names from older pages to avoid decrypting
  // them again on the next visit. Current page values win so renamed or
  // relabelled items replace stale cached values immediately.
  for(const [id,record] of vaultMetadataCacheRecords){
   if(!record?.value||typeof record.fingerprint!=='string')continue;
   items[id]={...record.value,_fingerprint:record.fingerprint};
  }
  for(const item of folder.items||[]){const value=vaultNames.get(item.id);if(value)items[item.id]={...value,_fingerprint:vaultMetadataItemFingerprint(item)}}
  const plain=vaultEncoder.encode(JSON.stringify({v:VAULT_METADATA_CACHE_VERSION,items})),payload=await vaultEncrypt(key,plain,`metadata-index:${folder.id}`);
  if(vaultKey!==key)return false;
  return safeVaultMetadataCacheWrite(folder.id,{v:VAULT_METADATA_CACHE_VERSION,revision,complete:!!complete,payload:bytesB64(payload),saved:Date.now()});
 }catch{return false}
}
function scheduleVaultMetadataCacheSave(folder,key,complete=false){
 if(!folder?.id||!key||vaultKey!==key)return;
 const vaultId=folder.id;if(vaultMetadataCacheSaveTimers.has(vaultId))return;
 const timer=setTimeout(()=>{
  vaultMetadataCacheSaveTimers.delete(vaultId);
  if(vaultKey!==key)return;
  void persistVaultMetadataCache(folder,key,complete).catch(()=>{});
 },complete?0:350);
 vaultMetadataCacheSaveTimers.set(vaultId,timer);
}
function bytesB64(bytes){let binary='';const data=bytes instanceof Uint8Array?bytes:new Uint8Array(bytes);for(let index=0;index<data.length;index+=0x8000)binary+=String.fromCharCode(...data.subarray(index,index+0x8000));return btoa(binary)}
function b64Bytes(value){const binary=atob(value);const bytes=new Uint8Array(binary.length);for(let index=0;index<binary.length;index++)bytes[index]=binary.charCodeAt(index);return bytes}
function bytesHex(bytes){return [...(bytes instanceof Uint8Array?bytes:new Uint8Array(bytes))].map(value=>value.toString(16).padStart(2,'0')).join('')}
function vaultAad(value){return vaultEncoder.encode('shNAS-vault-v1:'+value)}
async function deriveVaultKey(passphrase,salt,iterations){
 const material=await crypto.subtle.importKey('raw',vaultEncoder.encode(passphrase),{name:'PBKDF2'},false,['deriveKey']);
 return crypto.subtle.deriveKey({name:'PBKDF2',salt,iterations,hash:'SHA-256'},material,{name:'AES-GCM',length:256},false,['encrypt','decrypt']);
}
async function importVaultDataKey(raw){
 return crypto.subtle.importKey('raw',raw,{name:'AES-GCM',length:256},false,['encrypt','decrypt']);
}
async function unlockVaultKey(folder,passphrase){
 const passwordKey=await deriveVaultKey(passphrase,b64Bytes(folder.salt),Number(folder.iterations));
 const check=await vaultDecrypt(passwordKey,new Uint8Array([...b64Bytes(folder.check_nonce),...b64Bytes(folder.check_ciphertext)]),'check');
 if(vaultDecoder.decode(check)!==VAULT_CHECK_TEXT)throw Error('wrong');
 if(Number(folder.crypto_version||1)<2)return passwordKey;
 if(!folder.key_nonce||!folder.key_ciphertext)throw Error('vault-key-missing');
 const raw=await vaultDecrypt(passwordKey,new Uint8Array([...b64Bytes(folder.key_nonce),...b64Bytes(folder.key_ciphertext)]),'keywrap');
 if(raw.length!==32)throw Error('vault-key-invalid');
 // The phone app uploads in the background and encrypts there, so it needs the key as well.
 try{window.ShNASAndroid?.prepareVault?.(String(folder.id),bytesB64(raw))}catch{}
 try{return await importVaultDataKey(raw)}finally{raw.fill(0)}
}
async function vaultEncrypt(key,plain,aad){
 const nonce=crypto.getRandomValues(new Uint8Array(12));const encrypted=await crypto.subtle.encrypt({name:'AES-GCM',iv:nonce,additionalData:vaultAad(aad)},key,plain);const payload=new Uint8Array(nonce.length+encrypted.byteLength);payload.set(nonce);payload.set(new Uint8Array(encrypted),nonce.length);return payload;
}
async function vaultDecrypt(key,payload,aad){
 const bytes=payload instanceof Uint8Array?payload:new Uint8Array(payload);if(bytes.length<28)throw Error('vault-ciphertext-short');
 return new Uint8Array(await crypto.subtle.decrypt({name:'AES-GCM',iv:bytes.slice(0,12),additionalData:vaultAad(aad)},key,bytes.slice(12)));
}
const VAULT_THUMB_EDGE=320;
const VAULT_THUMB_IMAGE_EXTENSIONS=new Set(['jpg','jpeg','png','webp','gif','bmp','avif']);
const VAULT_THUMB_VIDEO_EXTENSIONS=new Set(['mp4','webm','mov','m4v','avi','mkv']);
const VAULT_MIME_BY_EXTENSION={
 jpg:'image/jpeg',jpeg:'image/jpeg',png:'image/png',gif:'image/gif',webp:'image/webp',avif:'image/avif',bmp:'image/bmp',svg:'image/svg+xml',
 mp4:'video/mp4',m4v:'video/mp4',webm:'video/webm',mov:'video/quicktime',mkv:'video/x-matroska',avi:'video/x-msvideo',
 mp3:'audio/mpeg',m4a:'audio/mp4',wav:'audio/wav',ogg:'audio/ogg',oga:'audio/ogg',opus:'audio/ogg',flac:'audio/flac',aac:'audio/aac',
 pdf:'application/pdf',pptx:'application/vnd.openxmlformats-officedocument.presentationml.presentation'
};
function vaultMimeType(name,type=''){
 const supplied=String(type||'').toLowerCase();
 if(supplied&&supplied!=='application/octet-stream'&&supplied!=='binary/octet-stream')return supplied;
 const suffix=String(name||'').toLowerCase().split('.').pop();
 return VAULT_MIME_BY_EXTENSION[suffix]||supplied||'application/octet-stream';
}
function vaultThumbnailKind(file){
 const suffix=String(file?.name||'').toLowerCase().split('.').pop();
 const type=String(file?.type||'').toLowerCase();
 if(type==='image/svg+xml'||suffix==='svg')return '';
 if(type.startsWith('image/')||VAULT_THUMB_IMAGE_EXTENSIONS.has(suffix))return 'image';
 if(type.startsWith('video/')||VAULT_THUMB_VIDEO_EXTENSIONS.has(suffix))return 'video';
 return '';
}
// Waiting for metadata is not waiting for a decoded video frame. Every wait is
// cancellable and bounded so one corrupt/unsupported movie cannot hold the queue.
function vaultLoadedMedia(element,eventName,{signal,timeout=15000}={}){
 return new Promise((resolve,reject)=>{
  if(signal?.aborted){reject(new DOMException('Aborted','AbortError'));return}
  let settled=false,timer=0;
  const events=eventName==='seeked'?['seeked','loadeddata','canplay']:[eventName];
  const cleanup=()=>{clearTimeout(timer);for(const name of events)element.removeEventListener(name,done);element.removeEventListener('error',fail);signal?.removeEventListener('abort',abort)};
  const finish=error=>{if(settled)return;settled=true;cleanup();error?reject(error):resolve()};
  const ready=()=>eventName==='load'?element.complete&&element.naturalWidth>0:eventName==='loadedmetadata'?element.readyState>=1:element.readyState>=2&&!element.seeking;
  const done=()=>{if(ready())finish()};
  const fail=()=>finish(Error('vault-thumbnail-decode-failed'));
  const abort=()=>finish(new DOMException('Aborted','AbortError'));
  for(const name of events)element.addEventListener(name,done);
  element.addEventListener('error',fail,{once:true});signal?.addEventListener('abort',abort,{once:true});
  timer=setTimeout(()=>finish(Error('vault-thumbnail-timeout')),Math.max(1,timeout));
  if(element.error)fail();else done();
 });
}
async function vaultThumbnailFrame(video,signal){
 await vaultLoadedMedia(video,'loadedmetadata',{signal});
 const duration=Number(video.duration);
 if(Number.isFinite(duration)&&duration>0){
  const target=Math.min(3,duration/10);
  if(Math.abs(video.currentTime-target)>.01)video.currentTime=target;
 }
 // A timeout must reject, never authorize drawImage on an undecoded black frame.
 await vaultLoadedMedia(video,'seeked',{signal});
}
async function createVaultThumbnail(file,{signal}={}){
 const kind=vaultThumbnailKind(file);if(!kind||signal?.aborted)return null;
 // A local File URL can seek even a large video without copying it into memory.
 if(kind==='image'&&file.size>128*1024*1024)return null;
 const sourceUrl=URL.createObjectURL(file);let source=null,closeSource=false;
 try{
  if(kind==='image'){
   if(typeof createImageBitmap==='function'){source=await createImageBitmap(file);closeSource=true}
   else{source=new Image();source.decoding='async';source.src=sourceUrl;await vaultLoadedMedia(source,'load',{signal})}
  }else{
   source=document.createElement('video');source.preload='auto';source.muted=true;source.playsInline=true;source.src=sourceUrl;
   await vaultThumbnailFrame(source,signal);
  }
  if(signal?.aborted)return null;
  const width=source.videoWidth||source.naturalWidth||source.width,height=source.videoHeight||source.naturalHeight||source.height;
  if(!width||!height)return null;
  const scale=Math.min(1,VAULT_THUMB_EDGE/width,VAULT_THUMB_EDGE/height),canvas=document.createElement('canvas');canvas.width=Math.max(1,Math.round(width*scale));canvas.height=Math.max(1,Math.round(height*scale));
  const context=canvas.getContext('2d',{alpha:false});if(!context)return null;context.drawImage(source,0,0,canvas.width,canvas.height);
  return await new Promise(resolve=>canvas.toBlob(resolve,'image/jpeg',0.82));
 }catch{return null}
 finally{if(closeSource)source?.close();if(kind==='video'&&source){try{source.pause();source.removeAttribute('src');source.load()}catch{}}URL.revokeObjectURL(sourceUrl)}
}
const vaultThumbnailRetries=new Map(),vaultThumbnailLoadControllers=new Map();
function vaultThumbnailCanRetry(item,meta){
 if(!vaultThumbnailKind({name:meta?.name,type:meta?.type}))return false;
 const attempt=vaultThumbnailRetries.get(item.id);
 return !attempt||attempt.key!==vaultKey||(attempt.count<3&&Date.now()>=attempt.nextAt);
}
function clearVaultThumbnailUrls(){for(const controller of vaultThumbnailLoadControllers.values())controller.abort();vaultThumbnailLoadControllers.clear();vaultThumbnailRetries.clear();if(vaultBrowsePath())renderedListSignature='';vaultThumbnailObserver?.disconnect();vaultThumbnailObserver=null;vaultThumbnailObserverGeneration++;for(const url of vaultThumbnailUrls.values())URL.revokeObjectURL(url);vaultThumbnailUrls.clear();vaultThumbnailLoads.clear();vaultThumbnailRepairCandidates.clear();vaultThumbnailRepairAttempted.clear()}
// A mounted thumbnail is either the node itself, because the gallery replaces
// its placeholder outright, or the node's only child, because a file row keeps
// its icon frame. Both spellings have to count as shown, otherwise a rebuild
// either re-creates a picture that is already there or leaves a card blank.
function vaultThumbnailShown(host,url){
 if(host.tagName==='IMG')return host.src===url;
 const child=host.firstElementChild;
 return child?.tagName==='IMG'&&child.src===url;
}
function vaultThumbnailHosts(id){return $$('.vault-file-thumb,[data-vault-list-thumb],[data-vault-gallery-thumb]').filter(node=>node.dataset.vaultThumb===id||node.dataset.vaultListThumb===id||node.dataset.vaultGalleryThumb===id)}
function mountVaultThumbnail(id,url){
 for(const host of vaultThumbnailHosts(id)){
  if(vaultThumbnailShown(host,url))continue;
  const image=document.createElement('img');image.src=url;image.alt='';image.draggable=false;image.loading='eager';image.decoding='async';
  // A gallery card's slot is a centred status box with padding, so putting the
  // picture inside it would shrink the picture to a fraction of the card. The
  // slot is replaced there, matching how the server-backed gallery swaps its
  // own placeholder. A file row's slot is the icon frame and stays put.
  if(host.classList.contains('media-loading')||host.classList.contains('media-error')){
   image.dataset.vaultGalleryThumb=id;host.replaceWith(image);continue;
  }
  // A decrypted row thumbnail is a picture, not a lock icon. Keeping the old
  // vault-lock class left theme overlays above a successfully loaded image.
  host.classList.add('thumb','has-thumb');host.classList.remove('vault-lock');host.removeAttribute?.('aria-label');host.setAttribute('aria-hidden','true');
  host.replaceChildren(image);
 }
}
// Re-attach every thumbnail this session already decrypted. Rendering is
// destructive -- a streaming vault listing rebuilds its rows several times
// while metadata is still being scanned -- and without this the pictures
// blink out on each pass and wait on the viewport observer to fetch them
// again. The URLs are already in memory, so this costs nothing.
function remountVaultThumbnails(){
 if(!vaultThumbnailUrls.size)return;
 // Walk the slots once and look each one up in the cache. Asking
 // mountVaultThumbnail for every cached id instead would run a whole-document
 // selector query per id -- with several hundred decrypted pictures and a
 // virtualised view that rebuilds on every scroll step, that is the difference
 // between one pass over the visible nodes and hundreds of passes over the
 // document.
 for(const host of $$('.vault-file-thumb,[data-vault-list-thumb],[data-vault-gallery-thumb]')){
  const id=host.dataset.vaultThumb||host.dataset.vaultListThumb||host.dataset.vaultGalleryThumb;
  if(!id)continue;
  const url=vaultThumbnailUrls.get(id);
  if(!url||vaultThumbnailShown(host,url))continue;
  const image=document.createElement('img');image.src=url;image.alt='';image.draggable=false;image.loading='eager';image.decoding='async';
  if(host.classList.contains('media-loading')||host.classList.contains('media-error')){
   image.dataset.vaultGalleryThumb=id;host.replaceWith(image);continue;
  }
  host.classList.add('thumb','has-thumb');host.classList.remove('vault-lock');host.removeAttribute?.('aria-label');host.setAttribute('aria-hidden','true');
  host.replaceChildren(image);
 }
}
function verifyVaultPassphrase(folder){
 return new Promise(resolve=>{
  if(!folder){resolve(false);return}
  const folderName=folder.name||t('vault.title');
  modal(`<h2 id="modalTitle">${esc(t('vault.deletePasswordTitle'))}</h2><p class="muted">${esc(t('vault.deletePasswordHint',folderName))}</p><form id="vaultDeleteAuthForm" class="form"><label>${esc(t('vault.passphrase'))}<input name="passphrase" type="password" autocomplete="current-password" required autofocus></label><p id="vaultDeleteAuthStatus" class="error" role="alert"></p><div class="modal-actions"><button type="button" id="vaultDeleteAuthCancel">${esc(t('action.cancel'))}</button><button class="danger" type="submit">${esc(t('vault.deletePasswordAction'))}</button></div></form>`);
  const dialog=$('#modal'),form=$('#vaultDeleteAuthForm'),status=$('#vaultDeleteAuthStatus'),input=form?.elements.passphrase;
  let settled=false;
  const onClose=()=>finish(false);
  const finish=value=>{if(settled)return;settled=true;dialog.removeEventListener('close',onClose);if(dialog.open)dialog.close();resolve(value)};
  dialog.addEventListener('close',onClose);
  $('#vaultDeleteAuthCancel').onclick=()=>finish(false);
  form.onsubmit=async event=>{
   event.preventDefault();
   const submit=form.querySelector('button[type="submit"]');submit.disabled=true;
   try{
    await unlockVaultKey(folder,input.value);
    finish(true);
   }catch{
    status.textContent=t('vault.wrongPassphrase');input.value='';input.focus();submit.disabled=false;
   }
  };
 });
}
async function fetchVaultListing(){
 const data=await json('/api/v2/vault');
 if(data.v!==1||!Array.isArray(data.vaults))throw Error(t('error.badResponse',t('vault.title')));
 return data;
}
async function fetchVaultListingPage(vaultId,cursor='',limit=VAULT_PAGE_LIMIT){
 const query=new URLSearchParams({paged:'1',vault_id:String(vaultId||''),limit:String(limit)});if(cursor)query.set('cursor',cursor);
 const data=await json(`/api/v2/vault?${query}`);
 const folder=data.vaults?.find(value=>value.id===vaultId);
 if(data.v!==1||!folder||!Array.isArray(folder.items))throw Error(t('error.badResponse',t('vault.title')));
 return {data,folder};
}
async function fetchVaultFirstPage(folder){
 const vaultId=String(folder?.id||'');if(!vaultId)throw Error(t('error.vault-not-found'));
 try{return await fetchVaultListingPage(vaultId,'',vaultInitialPageLimit())}
 catch(error){
  // Verify the passphrase before reaching this function. A slow or stale
  // listing request must never make a valid password look invalid.
  const status=Number(error?.status||0),retryable=!!error?.networkFailure||[408,425,429,500,502,503,504].includes(status);
  if(retryable){await new Promise(resolve=>setTimeout(resolve,180));try{return await fetchVaultListingPage(vaultId,'',vaultInitialPageLimit())}catch(retryError){error=retryError}}
  if(['authentication-required','password-change-required','password_change_required','csrf-invalid'].includes(error?.code))throw error;
  // Keep clients usable during a rolling update where the new paged endpoint
  // is not available yet. This is an emergency compatibility path; normal
  // unlocks still use the small first page.
  const data=await fetchVaultListing(),legacy=data.vaults?.find(value=>value.id===vaultId);
  if(!legacy||!Array.isArray(legacy.items))throw error;
  return {data:{...data,next_cursor:'',item_count:legacy.items.length},folder:legacy};
 }
}
function setVaultPageState(folder,nextCursor='',total=0){
 if(!folder?.id)return null;
 const state=vaultPageStates.get(folder.id)||{nextCursor:'',total:0,loading:null};state.nextCursor=String(nextCursor||'');state.total=Math.max(0,Number(total)||Number(folder.item_count)||0);state.loaded=Array.isArray(folder.items)?folder.items.length:0;vaultPageStates.set(folder.id,state);return state;
}
function mergeVaultPage(folder,pageFolder,data){
 if(!folder||!pageFolder)return folder;
 const existing=new Map((folder.items||[]).map(item=>[item.id,item]));for(const item of pageFolder.items||[])existing.set(item.id,item);
 folder.items=[...existing.values()];folder.item_count=Number(data.item_count)||Number(pageFolder.item_count)||folder.items.length;folder.summary=false;folder.paged=true;
 setVaultPageState(folder,data.next_cursor,folder.item_count);return folder;
}
async function loadNextVaultPage(folder){
 const state=vaultPageStates.get(folder?.id);if(!folder||!state||!state.nextCursor)return false;
 if(state.loading)return state.loading;
 const cursor=state.nextCursor;
 state.loading=(async()=>{const page=await fetchVaultListingPage(folder.id,cursor,VAULT_PAGE_LIMIT);mergeVaultPage(folder,page.folder,page.data);return true})().finally(()=>{if(state.loading)state.loading=null});
 return state.loading;
}
async function ensureVaultAllItems(folder){
 const state=vaultPageStates.get(folder?.id),activeKey=vaultKey;if(!folder||!state)return folder;
 while(state.nextCursor){if(vaultKey!==activeKey)break;const before=state.nextCursor,loaded=await loadNextVaultPage(folder);if(!loaded||state.nextCursor===before)break}
 return folder;
}
async function loadVaultFull(vaultId){
 const data=await fetchVaultListing();
 const folder=data.vaults.find(value=>value.id===vaultId);
 if(!folder)throw Error(t('error.vault-not-found'));
 vaultPageStates.delete(vaultId);
 vaultFolders=data.vaults;vaultMeta=folder;vaultSummaryState();syncVaultHomeAction();return folder;
}
// A mutation refresh must not fall back to the legacy full listing. Keep the
// locked/home summary cheap, and when the active secure folder is open fetch
// only the first viewport-sized ciphertext page; the browse scanner will fetch
// later pages again only when its list sentinel requests them.
async function refreshVaultBrowseFolder(vaultId){
 cancelVaultMetadataCacheSaves(vaultId);
 const data=await loadVaultSummary({summary:true}),summary=data?.vaults?.find(folder=>folder.id===vaultId);
 if(!summary)throw Error(t('error.vault-not-found'));
 if(!vaultKey)return summary;
 const page=await fetchVaultListingPage(vaultId,'',vaultInitialPageLimit());
 const folder={...summary,...page.folder,items:[...(page.folder.items||[])],summary:false,paged:true};
 vaultPageStates.delete(vaultId);setVaultPageState(folder,page.data.next_cursor,folder.item_count);
 const index=vaultFolders.findIndex(value=>value.id===vaultId);
 vaultFolders=index<0?[...vaultFolders,folder]:vaultFolders.map((value,position)=>position===index?folder:value);
 if(vaultSessionId===vaultId||vaultMeta?.id===vaultId)vaultMeta=folder;
 vaultSummaryState();syncVaultHomeAction();return folder;
}
let vaultModalItems=[],vaultModalRendered=0,vaultModalNextCursor='',vaultModalPageLoading=false,vaultModalRenderObserver=null,vaultModalScrollHandler=null,vaultModalRenderToken=0;
function clearVaultModalRender(){
 vaultModalRenderObserver?.disconnect();vaultModalRenderObserver=null;
 const list=$('#vaultFileList');if(list&&vaultModalScrollHandler)list.removeEventListener('scroll',vaultModalScrollHandler);
 vaultModalScrollHandler=null;vaultModalItems=[];vaultModalRendered=0;vaultModalNextCursor='';vaultModalPageLoading=false;vaultModalRenderToken++;
}
function vaultModalRowHtml(item){
 const known=vaultNames.get(item.id),modified=vaultTimestamp(known?.modified||item.modified||item.created);
 return `<article class="vault-file-row" data-vault-id="${esc(item.id)}"><div class="vault-file-main"><span class="vault-file-thumb" data-vault-thumb="${esc(item.id)}">${item.thumbnail?fileIconSvg('file'):''}</span><span class="vault-file-copy"><b data-vault-name>${esc(known?.name||t('label.unknown'))}</b><small data-vault-meta>${esc(fmt(item.plaintext_size))} · ${esc(dateTime(modified))}</small></span></div><div class="vault-file-actions"><button type="button" data-vault-download="${esc(item.id)}">${esc(t('vault.download'))}</button><button type="button" class="danger" data-vault-delete="${esc(item.id)}">${esc(t('vault.delete'))}</button></div></article>`;
}
function bindVaultModalRows(nodes){
 for(const row of nodes){
  const id=row.dataset.vaultId,current=()=>vaultMeta?.items?.find(item=>item.id===id);
  row.querySelector('[data-vault-download]')?.addEventListener('click',()=>{const item=current();if(item)downloadVaultItem(item)});
  row.querySelector('[data-vault-delete]')?.addEventListener('click',()=>{const item=current();if(item)deleteVaultItem(item)});
 }
}
function armVaultModalRows(token){
 const list=$('#vaultFileList');if(!list||token!==vaultModalRenderToken||(vaultModalRendered>=vaultModalItems.length&&!vaultModalNextCursor))return;
 const sentinel=document.createElement('div');sentinel.className='vault-render-sentinel';sentinel.setAttribute('aria-hidden','true');list.append(sentinel);
 const append=async()=>{
  if(token!==vaultModalRenderToken){sentinel.remove();return}
  sentinel.remove();vaultModalRenderObserver?.disconnect();vaultModalRenderObserver=null;
  if(vaultModalScrollHandler){list.removeEventListener('scroll',vaultModalScrollHandler);vaultModalScrollHandler=null}
  if(vaultModalRendered<vaultModalItems.length){renderVaultModalRows(token);return}
  if(!vaultModalNextCursor||vaultModalPageLoading)return;
  const cursor=vaultModalNextCursor;vaultModalPageLoading=true;
  try{
   const page=await fetchVaultListingPage(vaultMeta?.id,cursor,VAULT_PAGE_LIMIT);
   if(token!==vaultModalRenderToken||!vaultMeta?.id)return;
   mergeVaultPage(vaultMeta,page.folder,page.data);vaultModalItems=(vaultMeta.items||[]).slice();vaultModalNextCursor=String(page.data.next_cursor||'');renderVaultModalRows(token);
  }catch(error){if(token===vaultModalRenderToken)setVaultStatus(error?.message||t('error.operation-failed'),true)}
  finally{if(token===vaultModalRenderToken)vaultModalPageLoading=false}
 };
 if(typeof IntersectionObserver==='function'){
  const observer=new IntersectionObserver(entries=>{if(entries.some(entry=>entry.isIntersecting))void append()},{root:list,rootMargin:'320px 0px',threshold:0});
  vaultModalRenderObserver=observer;observer.observe(sentinel);return;
 }
 vaultModalScrollHandler=()=>{if(list.scrollTop+list.clientHeight>=list.scrollHeight-240)void append()};list.addEventListener('scroll',vaultModalScrollHandler,{passive:true});
}
function renderVaultModalRows(token=vaultModalRenderToken){
 const list=$('#vaultFileList');if(!list||token!==vaultModalRenderToken)return;
 vaultModalRenderObserver?.disconnect();vaultModalRenderObserver=null;
 if(vaultModalScrollHandler){list.removeEventListener('scroll',vaultModalScrollHandler);vaultModalScrollHandler=null}
 list.querySelector('.vault-render-sentinel')?.remove();
 if(!vaultModalItems.length){list.replaceChildren(Object.assign(document.createElement('p'),{className:'empty-inline',textContent:t('vault.empty')}));return}
 const visibleHeight=list.clientHeight||Math.round((window.innerHeight||720)*.48),rowHeight=matchMedia('(max-width:600px)').matches?96:68,batchSize=Math.max(12,Math.min(32,Math.ceil(visibleHeight/rowHeight)+6)),batch=vaultModalItems.slice(vaultModalRendered,vaultModalRendered+batchSize),template=document.createElement('template');
 template.innerHTML=batch.map(vaultModalRowHtml).join('');const nodes=[...template.content.querySelectorAll('.vault-file-row')];list.append(template.content);vaultModalRendered+=batch.length;bindVaultModalRows(nodes);
 if(vaultModalRendered<vaultModalItems.length||vaultModalNextCursor)armVaultModalRows(token);
 void resolveVaultNames(batch).catch(()=>{});
 loadVaultListThumbnails();
}
function renderVaultModal(){
 if(!vaultMeta){
  clearVaultModalRender();
  modal(`<h2 id="modalTitle">${esc(t('vault.create'))}</h2><p class="muted">${esc(t('vault.passphraseHint'))}</p><form id="vaultCreateForm" class="form"><label>${esc(t('vault.folderName'))}<input name="name" type="text" maxlength="255" autocomplete="off" required></label><label>${esc(t('vault.passphrase'))}<input name="passphrase" type="password" autocomplete="new-password" minlength="${VAULT_MIN_PASSPHRASE}" required></label><label>${esc(t('vault.confirmPassphrase'))}<input name="confirm" type="password" autocomplete="new-password" minlength="${VAULT_MIN_PASSPHRASE}" required></label><p id="vaultModalStatus" class="error" role="alert"></p><button class="lime">${esc(t('vault.createAction'))}</button></form>`);
  $('#vaultCreateForm').onsubmit=async event=>{event.preventDefault();const form=event.currentTarget,status=$('#vaultModalStatus'),folderName=form.elements.name.value.trim(),passphrase=form.elements.passphrase.value,confirmation=form.elements.confirm.value;if(!folderName){status.textContent=t('vault.folderName');return}if(passphrase!==confirmation){status.textContent=t('vault.confirmPassphrase');return}if(passphrase.length<VAULT_MIN_PASSPHRASE){status.textContent=t('vault.passphraseHint');return}try{const salt=crypto.getRandomValues(new Uint8Array(16)),iterations=VAULT_DEFAULT_ITERATIONS,passwordKey=await deriveVaultKey(passphrase,salt,iterations),dataKeyMaterial=crypto.getRandomValues(new Uint8Array(32)),wrapped=await vaultEncrypt(passwordKey,dataKeyMaterial,'keywrap'),check=await vaultEncrypt(passwordKey,vaultEncoder.encode(VAULT_CHECK_TEXT),'check');dataKeyMaterial.fill(0);await post('/api/v2/vault',{v:1,name:folderName,salt:bytesB64(salt),iterations,crypto_version:2,check_nonce:bytesB64(check.slice(0,12)),check_ciphertext:bytesB64(check.slice(12)),key_nonce:bytesB64(wrapped.slice(0,12)),key_ciphertext:bytesB64(wrapped.slice(12))});vaultMeta=null;vaultSessionId='';vaultKey=null;clearVaultMetadataMemory();vaultDialogSession=false;$('#modal').close();toast(t('vault.created'));await loadVaultSummary({summary:true});if(currentPage==='files'&&scope==='home'&&!path)loadFiles()}catch(error){status.textContent=error.message}};
  return;
 }
 if(!vaultKey){
  clearVaultModalRender();
  modal(`<h2 id="modalTitle">${esc(t('vault.unlock'))}</h2><p class="muted">${esc(t('vault.passphraseHint'))}</p><form id="vaultUnlockForm" class="form"><label>${esc(t('vault.passphrase'))}<input name="passphrase" type="password" autocomplete="current-password" required autofocus></label><p id="vaultModalStatus" class="error" role="alert"></p><button class="lime" type="submit">${esc(t('vault.unlockAction'))}</button></form>`);
  // The dialog knows its folder: an answer to an earlier address may take the page's own away meanwhile.
  const asked=vaultMeta,generation=sessionGeneration;
  $('#vaultUnlockForm').onsubmit=async event=>{event.preventDefault();const form=event.currentTarget,status=$('#vaultModalStatus'),submit=form.querySelector('button[type="submit"]')||form.querySelector('button');let folder=vaultFolders.find(value=>value.id===asked.id)||asked;const summaryFolder=folder.summary===true?folder:null,locks=vaultLocks;if(submit)submit.disabled=true;status.classList.remove('error');status.textContent=t('vault.unlocking');let key=null;try{
   // Derive and verify the key first. The old order started the listing
   // request before password verification, so a stale session or slow page
   // could strand a valid unlock attempt in this dialog.
   key=await unlockVaultKey(folder,form.passphrase.value);
   // Closed, signed out or locked while the key was made, as when the screen goes off.
   if(locks!==vaultLocks||generation!==sessionGeneration||!form.isConnected||!$('#modal').open){status.textContent='';form.reset();if(submit)submit.disabled=false;return}
   // A valid passphrase enters the secure folder immediately. Listing hydration
   // and upload recovery are follow-up work and must never block navigation.
   vaultKey=key;key=null;vaultMeta=folder;vaultSessionId=folder.id;clearVaultMetadataMemory();vaultDialogSession=false;$('#modal').close();path=vaultFolderPath(vaultMeta.id);syncRoute(true);
   const enterUnlockedFolder=async()=>{try{await loadFiles()}catch(error){toast(error?.message||t('error.operation-failed'),true)}};
   void enterUnlockedFolder();
   if(summaryFolder){
    void fetchVaultFirstPage(summaryFolder).then(async page=>{
     if(!page?.folder||vaultSessionId!==summaryFolder.id||!vaultKey)return;
     folder={...summaryFolder,...page.folder,items:[...(page.folder.items||[])],summary:false,paged:true};setVaultPageState(folder,page.data.next_cursor,folder.item_count);const index=vaultFolders.findIndex(value=>value.id===folder.id);vaultFolders=index<0?[...vaultFolders,folder]:vaultFolders.map((value,position)=>position===index?folder:value);vaultMeta=folder;vaultSummaryState();syncVaultHomeAction();scheduleVaultMetadataCacheRestore(vaultMeta,vaultKey);await enterUnlockedFolder();
    }).catch(error=>toast(error?.message||t('error.operation-failed'),true));
   }else scheduleVaultMetadataCacheRestore(vaultMeta,vaultKey);
   void bindVaultQueuedUploads(vaultMeta,vaultKey).catch(error=>console.warn('vault queued upload recovery failed',error));
  }catch(error){status.classList.add('error');status.textContent=error?.message==='wrong'?t('vault.wrongPassphrase'):(error?.message||t('error.operation-failed'));if(submit)submit.disabled=false;form.elements.passphrase.select()}};
  return;
 }
 const modalItems=(vaultMeta.items||[]).slice();clearVaultModalRender();vaultModalItems=modalItems;vaultModalNextCursor=String(vaultPageStates.get(vaultMeta.id)?.nextCursor||'');
  modal(`<h2 id="modalTitle">${esc(vaultMeta.name||t('vault.title'))}</h2><p class="muted">${esc(t('vault.subtitle'))}</p><div class="modal-actions vault-toolbar"><label class="button-link lime">${esc(t('vault.upload'))}<input id="vaultFileInput" type="file" multiple hidden></label><label class="button-link">${esc(t('vault.uploadFolder'))}<input id="vaultFolderInput" type="file" webkitdirectory directory multiple hidden></label><button type="button" id="vaultLock">${esc(t('vault.lock'))}</button></div><p id="vaultModalStatus" class="muted" role="status"></p><div id="vaultFileList" class="vault-file-list"></div>`);
 $('#vaultFileInput').onchange=secureFileUpload;
 $('#vaultFolderInput').onchange=secureFileUpload;
 $('#vaultFileInput').onclick=event=>armUploadInput(event.currentTarget,true);
 $('#vaultFolderInput').onclick=event=>armUploadInput(event.currentTarget,true);
 const vaultFolderLabel=$('#vaultFolderInput')?.closest('label');
 vaultFolderLabel?.addEventListener('click',event=>{
  if(event.target instanceof HTMLInputElement)return;
  event.preventDefault();event.stopPropagation();openFolderUploadChooser(true);
 });
 $('#vaultLock').onclick=()=>lockVault(true);
 syncVaultUploadProgress();
 renderVaultModalRows();
}
async function loadVaultThumbnail(item,meta){
 if(!item.thumbnail||!vaultKey)return false;
 const cached=vaultThumbnailUrls.get(item.id);if(cached){mountVaultThumbnail(item.id,cached);return true}
 const ongoing=vaultThumbnailLoads.get(item.id);if(ongoing)return ongoing;
 const activeKey=vaultKey,controller=new AbortController();vaultThumbnailLoadControllers.set(item.id,controller);const promise=(async()=>{let fetched=false;try{
  const fileKey=await vaultItemKey(item,meta,activeKey),response=await request(`/api/v2/vault/items/${encodeURIComponent(item.id)}/thumbnail`,{signal:controller.signal}),payload=new Uint8Array(await response.arrayBuffer());fetched=true;
  let plain,legacyKey=false;
  try{plain=await vaultDecrypt(fileKey,payload,`thumb:${item.id}`)}
  catch(primaryError){if(fileKey===activeKey)throw primaryError;plain=await vaultDecrypt(activeKey,payload,`thumb:${item.id}`);legacyKey=true}
  if(vaultKey!==activeKey||!vaultMeta?.items?.some(value=>value.id===item.id))return false;
  const url=URL.createObjectURL(new Blob([plain],{type:'image/jpeg'}));
  try{const image=new Image();image.src=url;await vaultLoadedMedia(image,'load',{signal:controller.signal});}
  catch(error){URL.revokeObjectURL(url);throw error;}
  if(controller.signal.aborted||vaultKey!==activeKey){URL.revokeObjectURL(url);return false;}
  const old=vaultThumbnailUrls.get(item.id);if(old)URL.revokeObjectURL(old);vaultThumbnailUrls.set(item.id,url);vaultThumbnailRepairCandidates.delete(item.id);mountVaultThumbnail(item.id,url);
  // Older thumbnails used the vault key. They are still authenticated, so show
  // them immediately and migrate only the tiny thumbnail ciphertext in place.
  if(legacyKey)void vaultEncrypt(fileKey,plain,`thumb:${item.id}`).then(body=>request(`/api/v2/vault/items/${encodeURIComponent(item.id)}/thumbnail`,{method:'PUT',body,headers:{'Content-Type':'application/octet-stream'}})).catch(()=>{});
  return true;
 }catch{if(fetched&&vaultKey===activeKey&&!controller.signal.aborted)vaultThumbnailRepairCandidates.add(item.id);return false}})();vaultThumbnailLoads.set(item.id,promise);try{return await promise}finally{if(vaultThumbnailLoads.get(item.id)===promise)vaultThumbnailLoads.delete(item.id);if(vaultThumbnailLoadControllers.get(item.id)===controller)vaultThumbnailLoadControllers.delete(item.id)}
}
function observeVaultThumbnailJobs(jobs,{root=null,allowBackfill=false,modalMode=false,activeKey=vaultKey,activeVaultId=vaultMeta?.id,onLoaded=null}={}){
 const key=[modalMode?'m':(onLoaded?'g':'l'),allowBackfill?'b':'-',String(activeVaultId||''),String(sessionGeneration)].join('\u0000');
 let session=vaultThumbnailSession;
 if(!session||session.key!==key||session.root!==root||session.activeKey!==activeKey){
  vaultThumbnailObserver?.disconnect();vaultThumbnailObserver=null;vaultThumbnailObserverGeneration++;
  const generation=vaultThumbnailObserverGeneration,activeSessionGeneration=sessionGeneration,observers=new Map();
  session={key,root,activeKey,modalMode,observers,jobMap:new Map(),hosts:new Map(),
   normalQueue:[],backfillQueue:[],normalActive:0,backfillActive:0,fallbackLoaded:0,onLoaded,retryTimers:new Map(),fetchAttempts:new Map()};
  session.isCurrent=()=>generation===vaultThumbnailObserverGeneration&&sessionGeneration===activeSessionGeneration&&vaultKey===activeKey&&
   (!activeVaultId||modalMode||vaultFolderId()===activeVaultId);
  session.pump=()=>{
   if(!session.isCurrent()){session.normalQueue.length=0;session.backfillQueue.length=0;for(const timer of session.retryTimers.values())clearTimeout(timer);session.retryTimers.clear();return}
   while(session.normalActive<VAULT_THUMBNAIL_FETCH_PARALLEL&&session.normalQueue.length){
    const job=session.normalQueue.shift(),id=job.item.id,attempt=(session.fetchAttempts.get(id)||0)+1;
    session.fetchAttempts.set(id,attempt);session.normalActive++;
    Promise.resolve(loadVaultThumbnail(job.item,job.meta)).then(loaded=>{
     if(!session.isCurrent())return;
     if(!loaded&&!vaultThumbnailRepairCandidates.has(id)&&attempt<3){
      session.retryTimers.set(id,setTimeout(()=>{session.retryTimers.delete(id);if(!session.isCurrent())return;session.normalQueue.push(job);session.pump()},500*attempt));
     }else if(!loaded&&allowBackfill&&vaultThumbnailRepairCandidates.has(id)&&!vaultThumbnailRepairAttempted.has(id)){
      vaultThumbnailRepairAttempted.add(id);session.backfillQueue.push({...job,repair:true});
     }else session.onLoaded?.({...job,loaded:!!loaded});
    }).finally(()=>{session.normalActive--;session.pump()});
   }
   while(!vaultPlaybackBusy()&&session.backfillActive<VAULT_THUMBNAIL_BACKFILL_PARALLEL&&session.backfillQueue.length){const job=session.backfillQueue.shift();session.backfillActive++;Promise.resolve(backfillVaultThumbnail(job.item,job.meta,{repair:!!job.repair})).then(loaded=>{
    if(!session.isCurrent())return;session.onLoaded?.({...job,loaded:!!loaded});
    const attempt=vaultThumbnailRetries.get(job.item.id);
    if(!loaded&&!job.item.thumbnail&&attempt?.key===activeKey&&attempt.count<3&&!session.retryTimers.has(job.item.id)){
     session.retryTimers.set(job.item.id,setTimeout(()=>{session.retryTimers.delete(job.item.id);if(!session.isCurrent())return;session.backfillQueue.push(job);session.pump()},Math.max(250,attempt.nextAt-Date.now())));
    }
   }).finally(()=>{session.backfillActive--;session.pump()})}
  };
  session.schedule=id=>{
   const job=session.jobMap.get(id);if(!job||!session.isCurrent())return;
   session.jobMap.delete(id);
   if(job.item.thumbnail)session.normalQueue.push(job);
   else if(allowBackfill)session.backfillQueue.push(job);
   session.pump();
  };
  // Existing encrypted thumbnails are cheap to fetch slightly ahead of the
  // viewport, but generating a missing one decrypts the whole source file.
  // That backfill stays viewport-only so opening a large secure folder never
  // starts work for hidden rows.
  session.observe=(host,rootMargin)=>{
   let observer=observers.get(rootMargin);
   if(observer===undefined){
    observer=typeof IntersectionObserver==='function'?new IntersectionObserver(entries=>{
     for(const entry of entries){if(!entry.isIntersecting)continue;observer.unobserve(entry.target);session.schedule(entry.target.dataset.vaultThumb||entry.target.dataset.vaultListThumb||entry.target.dataset.vaultGalleryThumb)}
    },{root,rootMargin,threshold:0.01}):null;
    observers.set(rootMargin,observer);
   }
   if(observer){observer.observe(host);return}
   // Very old WebViews may not expose IntersectionObserver. Keep the fallback
   // bounded so an old client still never decrypts hundreds of hidden files.
   const bounds=root?.getBoundingClientRect()||{top:0,bottom:window.innerHeight||720},margin=Number.parseInt(rootMargin,10)||0,rect=host.getBoundingClientRect();
   if(rect.bottom<bounds.top-margin||rect.top>bounds.bottom+margin||session.fallbackLoaded>=24)return;
   session.fallbackLoaded++;session.schedule(host.dataset.vaultThumb||host.dataset.vaultListThumb||host.dataset.vaultGalleryThumb);
  };
  vaultThumbnailSession=session;
  vaultThumbnailObserver={disconnect:()=>{session.normalQueue.length=0;session.backfillQueue.length=0;for(const timer of session.retryTimers.values())clearTimeout(timer);session.retryTimers.clear();for(const observer of observers.values())observer?.disconnect();observers.clear();if(vaultThumbnailSession===session)vaultThumbnailSession=null}};
 }
 if(onLoaded)session.onLoaded=onLoaded;
 if(!jobs.length)return;
 const selector=modalMode?'.vault-file-thumb':'[data-vault-list-thumb],[data-vault-gallery-thumb]';
 const hostMap=new Map();
 for(const host of (root?root.querySelectorAll(selector):document.querySelectorAll(selector))){const id=host.dataset.vaultThumb||host.dataset.vaultListThumb||host.dataset.vaultGalleryThumb;if(id&&!hostMap.has(id))hostMap.set(id,host)}
 for(const job of jobs){
  const id=job.item.id,host=hostMap.get(id);
  if(!host)continue;
  // A cached thumbnail only counts as handled while its picture is actually on
  // screen. Virtualised views rebuild their nodes, so the same id can need
  // mounting again against a fresh host.
  const cached=vaultThumbnailUrls.get(id);
  if(cached){if(!vaultThumbnailShown(host,cached))mountVaultThumbnail(id,cached);continue}
  if(session.hosts.get(id)===host)continue;
  session.hosts.set(id,host);session.jobMap.set(id,job);
  // The encrypted thumbnails are only a few KiB each and decrypt independently
  // from their large source files. Once the stable secure list exists, fetch all
  // stored thumbnails with the bounded queue so scrolling never reveals blanks.
  // Missing thumbnails still stay viewport-only because creating one may read a
  // large encrypted original.
  if(job.item.thumbnail&&!modalMode)session.schedule(id);else session.observe(host,job.item.thumbnail?'120px 0px':'0px');
 }
 session.pump();
}
async function loadVaultListThumbnails(){
 const modalMode=!!$('#vaultFileList');
 if((!vaultBrowsePath()&&!modalMode)||!vaultKey||privacyMode||!vaultMeta?.items)return;
 const activeKey=vaultKey,activeVaultId=vaultMeta.id,allowBackfill=!vaultUploadPending(activeVaultId);
 // The item metadata may describe hundreds of files, but thumbnail work is
 // scheduled only when a row enters the viewport (plus a small look-ahead).
 const jobs=vaultMeta.items.map(item=>({item,meta:vaultNames.get(item.id)})).filter(value=>value.meta&&
  (value.item.thumbnail||vaultThumbnailCanRetry(value.item,value.meta)));
 observeVaultThumbnailJobs(jobs,{root:modalMode?$('#vaultFileList'):null,allowBackfill:!modalMode&&allowBackfill,modalMode,activeKey,activeVaultId});
}
async function resolveVaultNames(requestedItems=null){
 if(!vaultKey||!vaultMeta?.items)return;
 const activeKey=vaultKey,source=(Array.isArray(requestedItems)?requestedItems:vaultMeta.items).slice(),modalList=$('#vaultFileList');
 const rowMap=new Map([...(modalList?.querySelectorAll('.vault-file-row')||[])].map(row=>[row.dataset.vaultId,row]));
 const metadataParallel=matchMedia('(max-width:768px)').matches?6:12;
 const resolveBatch=async batch=>{
  let cursor=0;
  const metadataWorker=async()=>{for(;;){const item=batch[cursor++];if(!item)return;if(vaultKey!==activeKey)return;try{
    const cached=vaultNames.get(item.id),data=cached||normalizeVaultMetadata(JSON.parse(vaultDecoder.decode(await vaultDecrypt(activeKey,new Uint8Array([...b64Bytes(item.name_nonce),...b64Bytes(item.name_ciphertext)]),'meta:'+item.id))),item);
    if(vaultKey!==activeKey)return;
    if(typeof data.name==='string')vaultNames.set(item.id,data);
    const row=rowMap.get(item.id),name=row?.querySelector('[data-vault-name]'),meta=row?.querySelector('[data-vault-meta]');
    if(name)name.textContent=data.name;if(meta)meta.textContent=`${fmt(item.plaintext_size)} · ${dateTime(vaultTimestamp(data.modified||item.modified||item.created))}`;
   }catch{}}};
  await Promise.all(Array.from({length:Math.min(metadataParallel,Math.max(1,batch.length))},()=>metadataWorker()));
 };
 // The secure browse route must inspect every encrypted name to discover which
 // items belong to a nested path. The modal, however, only requests the rows
 // that were just mounted; more rows are resolved when the user scrolls.
 const fullScan=!Array.isArray(requestedItems),firstCount=modalList?Math.min(source.length,Math.max(24,Math.ceil((modalList.clientHeight||440)/68)+12)):source.length;
 const backgroundBatchSize=fullScan&&modalList?96:source.length;
 for(let start=0;start<source.length;){
  if(vaultKey!==activeKey)return;
  const size=fullScan&&start===0&&modalList?firstCount:backgroundBatchSize;
  await resolveBatch(source.slice(start,start+size));
  await loadVaultListThumbnails();
  start+=size;
  if(start<source.length)await new Promise(resolve=>requestAnimationFrame(resolve));
 }
 if(fullScan)await persistVaultMetadataCache(vaultMeta,activeKey,true);
}
async function createVaultFromHome(){
 if(!crypto?.subtle){toast(t('vault.invalidCrypto'),true);return}
 if(!me||me.guest||scope!=='home'||path)return;
 vaultSessionId='';vaultMeta=null;lockVault(false);
 await loadVaultSummary({summary:true});
 renderVaultModal();vaultDialogSession=true;
}
async function openVaultFolder(vault){
 if(!crypto?.subtle){toast(t('vault.invalidCrypto'),true);return}
 if(!vault?.vault_id)return;
 lockVault(false);vaultSessionId=vault.vault_id;vaultMeta=null;
 const cached=vaultFolders.find(folder=>folder.id===vaultSessionId);
 if(cached){
  vaultMeta=cached;renderVaultModal();vaultDialogSession=true;return;
 }
 const data=await loadVaultSummary({summary:true});
 vaultMeta=data?.vaults?.find(folder=>folder.id===vaultSessionId)||null;
 if(!vaultMeta){vaultSessionId='';syncVaultHomeAction();return}
 renderVaultModal();vaultDialogSession=true;
}
// Kept as a compatibility alias for older in-page callers; entering the folder
// always starts from the locked state and therefore asks for the passphrase.
function openVaultModal(){return openVaultFolder(vaultFolders[0]?{vault_id:vaultFolders[0].id}:null)}
async function refreshVault(){
 const activeId=vaultFolderId()||vaultSessionId||vaultMeta?.id||'';
 if(vaultKey&&activeId)await refreshVaultBrowseFolder(activeId);else{
  const data=await loadVaultSummary({summary:true});
  vaultMeta=data?.vaults?.find(folder=>folder.id===vaultSessionId)||vaultMeta;
 }
 if($('#modal').open&&vaultKey)renderVaultModal();
 if(vaultKey&&vaultBrowsePath())await loadFiles();
}
function setVaultStatus(message,bad=false){const node=$('#vaultModalStatus');if(node){node.textContent=message;node.classList.toggle('error',bad)}syncVaultUploadProgress()}
function vaultUploadPending(vaultId){
 return uploads.some(job=>job.kind==='vault'&&(job.vaultId||job.targetFolder?.id)===vaultId&&['queued','uploading','retrying','verifying'].includes(job.status));
}
function cancelVaultThumbnailBackfills(vaultId=''){
 for(const entry of vaultThumbnailBackfills.values())if(!vaultId||entry.vaultId===vaultId)entry.controller.abort();
}
async function claimVaultThumbnail(item,signal){if(!item||item.thumbnail||item.thumbnail_attempted)return false;try{const result=await uploadPost(`/api/v2/vault/items/${encodeURIComponent(item.id)}/thumbnail/claim`,{v:1},{signal});item.thumbnail_attempted=true;return result?.claimed===true}catch(error){if(error?.name==='AbortError')throw error;return false}}
function vaultUploadTransportPlan(file){
 const mobile=!!navigator.userAgentData?.mobile||matchMedia('(max-width:768px)').matches,memory=Number(navigator.deviceMemory)||0,saveData=!!navigator.connection?.saveData;
 const sourceName=file?.vaultName||file?.webkitRelativePath||file?.name||'',video=mediaKind({name:sourceName,type:file?.type})==='video';
 const chunkSize=video?(mobile?VAULT_VIDEO_MOBILE_CHUNK:VAULT_VIDEO_CHUNK):(!mobile&&!saveData&&(memory===0||memory>=4)?VAULT_DESKTOP_CHUNK:VAULT_CLIENT_CHUNK);
 return {chunkSize,partParallel:VAULT_UPLOAD_PARALLEL};
}
function scheduleVaultBatchRefresh(vaultId='',immediate=false){
 if(vaultId)vaultBatchRefreshFolders.add(vaultId);
 if(vaultBatchRefreshTimer&&!immediate)return;
 if(vaultBatchRefreshTimer)clearTimeout(vaultBatchRefreshTimer);
 vaultBatchRefreshTimer=setTimeout(flushVaultBatchRefresh,immediate?100:VAULT_BATCH_REFRESH_MS);
}
async function flushVaultBatchRefresh(){
 vaultBatchRefreshTimer=0;if(!vaultBatchRefreshFolders.size)return;
 const folders=new Set(vaultBatchRefreshFolders);vaultBatchRefreshFolders.clear();
 try{
  const activeId=vaultFolderId();
  if(vaultKey&&activeId&&folders.has(activeId))await refreshVaultBrowseFolder(activeId);
  else await loadVaultSummary({summary:true});
  if(vaultKey&&vaultBrowsePath()&&activeId&&folders.has(activeId))await loadFiles();
  loadQuota();
 }catch{}
 finally{if(vaultBatchRefreshFolders.size&&!vaultUploadQueueBusy())scheduleVaultBatchRefresh('',true)}
}
function queueVaultUploadThumbnail(file,itemId,fileKey,vaultId,logicalName,type){
 const kind=vaultThumbnailKind({name:logicalName,type});if(!kind)return;
 vaultUploadThumbnailQueue.push({file,itemId,fileKey,vaultId,logicalName,type,kind,controller:null});startVaultUploadThumbnailDrain();
}
function cancelVaultUploadThumbnailWork(vaultId=''){
 if(vaultUploadThumbnailActive&&(!vaultId||vaultUploadThumbnailActive.vaultId===vaultId))vaultUploadThumbnailActive.controller?.abort();
 vaultUploadThumbnailQueue=vaultUploadThumbnailQueue.filter(task=>{const drop=!vaultId||task.vaultId===vaultId;if(drop){task.file=null;task.fileKey=null}return !drop});
}
function startVaultUploadThumbnailDrain(){
 if(vaultUploadThumbnailWorker||vaultUploadQueueBusy()||vaultPlaybackBusy()||!vaultUploadThumbnailQueue.length)return;
 vaultUploadThumbnailWorker=(async()=>{
  while(vaultUploadThumbnailQueue.length&&!vaultUploadQueueBusy()&&!vaultPlaybackBusy()){
   const task=vaultUploadThumbnailQueue.shift(),controller=task.controller=new AbortController();vaultUploadThumbnailActive=task;
   try{
    const thumbnail=task.file?await createVaultThumbnail(task.file,{signal:controller.signal}):null;
    if(controller.signal.aborted)throw Object.assign(Error('aborted'),{name:'AbortError'});
    if(thumbnail){const payload=await vaultEncrypt(task.fileKey,new Uint8Array(await thumbnail.arrayBuffer()),`thumb:${task.itemId}`);await uploadRequest(`/api/v2/vault/items/${encodeURIComponent(task.itemId)}/thumbnail`,{method:'PUT',body:payload,signal:controller.signal,headers:{'Content-Type':'application/octet-stream'}})}
    // A failed or skipped thumbnail remains eligible for a bounded retry on browse.
   }catch(error){if(error?.name!=='AbortError')console.warn('vault thumbnail deferred',error?.message||error)}
   finally{task.file=null;task.fileKey=null;if(vaultUploadThumbnailActive===task)vaultUploadThumbnailActive=null}
  }
 })().finally(()=>{vaultUploadThumbnailWorker=null;if(vaultUploadThumbnailQueue.length&&!vaultUploadQueueBusy())startVaultUploadThumbnailDrain()});
}
const VAULT_TRANSIENT_HTTP_STATUS=new Set([408,409,425,429,499,500,502,503,504,520,521,522,523,524]);
function vaultUploadRetryable(error){
 const status=Number(error?.status||0);
 const transientStatus=status===409?!error?.code:VAULT_TRANSIENT_HTTP_STATUS.has(status);
 return error?.networkFailure||!navigator.onLine||transientStatus||
  (status===400&&error?.responseEmpty)||['network-request-failed','vault-storage-invalid','vault-publish-failed','vault-part-busy'].includes(error?.code);
}
function vaultUploadWait(ms,signal){
 return new Promise((resolve,reject)=>{
  const timer=setTimeout(done,ms);
  function done(){signal?.removeEventListener('abort',abort);resolve()}
  function abort(){clearTimeout(timer);signal?.removeEventListener('abort',abort);reject(Object.assign(Error('aborted'),{name:'AbortError'}))}
  if(signal?.aborted){abort();return}
  signal?.addEventListener('abort',abort,{once:true});
 });
}
function updateVaultUploadJob(job,status,error=''){
 if(!job)return;
 job.status=status;job.error=error;
 renderUploads();syncVaultUploadProgress();
}
async function vaultUploadStatus(itemId,signal){
 const d=await uploadJson(`/api/v2/vault/items/${encodeURIComponent(itemId)}/upload-status`,{signal});
 if(!d||d.v!==1||d.id!==itemId||!['uploading','complete'].includes(d.state)||typeof d.vault_id!=='string'||!Number.isSafeInteger(d.plaintext_size)||!Number.isSafeInteger(d.chunk_size)||!Number.isSafeInteger(d.chunk_count)||!Array.isArray(d.received_parts)||d.received_parts.some(index=>!Number.isSafeInteger(index)||index<0||index>=d.chunk_count)||typeof d.name_nonce!=='string'||typeof d.name_ciphertext!=='string')throw Error(t('upload.err.badStatus'));
 return d;
}
function vaultConfirmedBytes(size,chunkSize,parts){
 let bytes=0;
 for(const index of parts){const start=index*chunkSize;if(start<size)bytes+=Math.min(chunkSize,size-start)}
 return Math.min(size,bytes);
}
async function uploadVaultFile(file,targetFolder=vaultMeta,targetKey=vaultKey,{refresh=true,announce=true,throwOnError=false,job=null,signal=null}={}){
 const logicalName=vaultLogicalPath(file.vaultName||file.webkitRelativePath||file.name||'secure-file')||'secure-file',idHint=logicalName||file.name;
 let created=null,fileKey=null,metadata=null,thumbnail=null;
 try{
  if(signal?.aborted)throw Object.assign(Error('aborted'),{name:'AbortError'});
  if(!targetFolder?.id||!targetKey)throw Error(t('upload.err.vaultLocked'));
  updateVaultUploadJob(job,'uploading');setVaultStatus(t('vault.uploading'));
  if(job?.itemId){
   try{created=await vaultUploadStatus(job.itemId,signal)}
   catch(error){
    if(error?.code==='vault-item-expired')try{await request(`/api/v2/vault/items/${encodeURIComponent(job.itemId)}`,{method:'DELETE',signal})}catch{}
    if(['vault-item-not-found','vault-item-expired'].includes(error?.code)){forgetUpload(job);job.itemId='';created=null;saveQueue()}
    else throw error
   }
  }
  if(created?.state==='complete'){
   if(job){job.offset=job.size;job.percent=100;job.status='done';job.error='';job.file=null;job.speedBps=0;job.speedUpdatedAt=0;forgetUpload(job);renderUploads()}
   if(announce)toast(t('vault.uploaded'));if(refresh)scheduleVaultBatchRefresh(targetFolder.id,true);return created;
  }
  if(created){
   const resumeChunk=Number(created.chunk_size),expectedCount=resumeChunk>0?Math.max(1,Math.ceil(file.size/resumeChunk)):0;
   if(created.vault_id!==targetFolder.id||created.plaintext_size!==file.size||resumeChunk<1024*1024||resumeChunk>VAULT_MAX_CHUNK||created.chunk_count!==expectedCount)throw Error(t('upload.err.badStatus'));
   metadata=await vaultItemMetadata(created,targetKey);fileKey=await vaultItemKey(created,metadata,targetKey);
  }else{
   const itemId=crypto.randomUUID(),fileKeyMaterial=crypto.getRandomValues(new Uint8Array(32));fileKey=await importVaultDataKey(fileKeyMaterial);
   const wrappedFileKey=await vaultEncrypt(targetKey,fileKeyMaterial,'filekey:'+itemId);fileKeyMaterial.fill(0);
   metadata={name:logicalName,type:vaultMimeType(logicalName,file.type),modified:vaultTimestamp(file.lastModified||0),tags:[],favorite:false,file_key:bytesB64(wrappedFileKey)};
   const plan=vaultUploadTransportPlan(file),chunkSize=plan.chunkSize,meta=await vaultEncrypt(targetKey,vaultEncoder.encode(JSON.stringify(metadata)),'meta:'+itemId),chunkCount=Math.max(1,Math.ceil(file.size/chunkSize));
   if(job){job.itemId=itemId;job.vaultId=targetFolder.id;job.chunkSize=chunkSize;job.partParallel=plan.partParallel;job.chunkCount=chunkCount;persistUpload(job);saveQueue()}
   let response;
   try{response=await uploadPost('/api/v2/vault/items',{v:1,id:itemId,vault_id:targetFolder.id,name_nonce:bytesB64(meta.slice(0,12)),name_ciphertext:bytesB64(meta.slice(12)),plaintext_size:file.size,chunk_size:chunkSize,chunk_count:chunkCount},{signal})}
   catch(error){if(error?.code==='vault-item-conflict')response=await vaultUploadStatus(itemId,signal);else throw error}
   created={...response,name_nonce:bytesB64(meta.slice(0,12)),name_ciphertext:bytesB64(meta.slice(12)),received_parts:response.received_parts||[]};
   if(job){job.expires=response.expires||0;persistUpload(job);saveQueue()}
  }
  if(targetFolder.id===vaultMeta?.id&&targetKey===vaultKey)vaultNames.set(created.id,metadata);
  const chunkSize=created.chunk_size||VAULT_CLIENT_CHUNK,chunkCount=created.chunk_count||Math.max(1,Math.ceil(file.size/chunkSize)),received=new Set(created.received_parts||[]);
  let completedBytes=vaultConfirmedBytes(file.size,chunkSize,received),cursor=0;
  const startBytes=completedBytes,startAt=performance.now(),missing=[];
  for(let index=0;index<chunkCount;index++)if(!received.has(index))missing.push(index);
  function noteVaultPart(index){
   received.add(index);completedBytes=vaultConfirmedBytes(file.size,chunkSize,received);
   if(job){const elapsed=Math.max(.05,(performance.now()-startAt)/1000),moved=Math.max(0,completedBytes-startBytes);job.speedBps=moved/elapsed;job.speedUpdatedAt=Date.now();job.offset=completedBytes;job.percent=file.size?Math.floor(completedBytes/file.size*100):100;job.status='uploading';job.error='';refreshUploadProgress(job)}
   setVaultStatus(`${t('vault.uploading')} ${received.size}/${chunkCount}`);
  }
  if(job){job.offset=completedBytes;job.percent=file.size?Math.floor(completedBytes/file.size*100):100;job.status='uploading';job.error='';refreshUploadProgress(job)}
  async function uploadPart(index){
   if(signal?.aborted)throw Object.assign(Error('aborted'),{name:'AbortError'});
   const start=index*chunkSize,end=Math.min(file.size,start+chunkSize),plain=await file.slice(start,end).arrayBuffer(),payload=await vaultEncrypt(fileKey,plain,`part:${created.id}:${index}:${file.size}`),hash=bytesHex(new Uint8Array(await crypto.subtle.digest('SHA-256',payload)));
   let attempt=0;
   for(;;){
    try{
     await uploadRequest(`/api/v2/vault/items/${encodeURIComponent(created.id)}?part=${index}`,{method:'PUT',body:payload,signal,headers:{'Content-Type':'application/octet-stream','X-SHNAS-Vault-Part-SHA256':hash}});
     noteVaultPart(index);return;
    }catch(error){
     if(error?.name==='AbortError')throw error;
     attempt++;if(attempt>VAULT_UPLOAD_RETRY_LIMIT||!vaultUploadRetryable(error))throw error;
     // The origin may have committed a part just before the tunnel lost the
     // response.  Reconcile markers before sending the same ciphertext again.
     try{
      const status=await vaultUploadStatus(created.id,signal);
      for(const part of status.received_parts)received.add(part);
      if(status.state==='complete'||received.has(index)){noteVaultPart(index);return}
     }catch(statusError){
      if(statusError?.name==='AbortError')throw statusError;
      if(['vault-item-not-found','vault-item-expired'].includes(statusError?.code))throw statusError;
     }
     updateVaultUploadJob(job,'retrying',t('upload.err.retrying',attempt));await vaultUploadWait(Math.min(15000,750*2**(attempt-1)),signal);updateVaultUploadJob(job,'uploading');
    }
   }
  }
  async function worker(){for(;;){const position=cursor++;if(position>=missing.length)return;await uploadPart(missing[position])}}
  await Promise.all(Array.from({length:Math.min(Math.max(1,job?.partParallel||VAULT_UPLOAD_PARALLEL),missing.length)},()=>worker()));
  updateVaultUploadJob(job,'verifying');await uploadPost(`/api/v2/vault/items/${encodeURIComponent(created.id)}/complete`,{v:1},{signal});
  // Thumbnail decoding is not part of the upload critical path. Keep only the
  // File handle and CryptoKey, then generate one thumbnail at a time after all
  // secure uploads are idle. Native clients can use the same server protocol.
  queueVaultUploadThumbnail(file,created.id,fileKey,targetFolder.id,logicalName,file.type);
  if(job){job.offset=job.size;job.percent=100;job.speedBps=0;job.speedUpdatedAt=0;job.status='done';job.error='';job.file=null;forgetUpload(job);renderUploads()}
  if(announce)toast(t('vault.uploaded'));if(refresh)scheduleVaultBatchRefresh(targetFolder.id,true);return created;
 }catch(error){
  if(job){job.speedBps=0;job.speedUpdatedAt=0;job.status=error?.name==='AbortError'?(job.canceling?'cleanup':job.terminal?'revoked':'paused'):(!navigator.onLine?'offline':'failed');job.lostConnection=job.status==='failed'&&!!vaultUploadRetryable(error);job.error=job.canceling?'':error?.name==='AbortError'?'':error.message;persistUpload(job);saveQueue();renderUploads()}
  setVaultStatus(`${t('vault.fileFailed',idHint)} ${error.message||''}`,true);if(throwOnError)throw error;return null;
 }
}
async function vaultFileFingerprint(file){
 const edge=64*1024,head=new Uint8Array(await file.slice(0,Math.min(edge,file.size)).arrayBuffer()),tailStart=Math.max(0,file.size-edge),tail=new Uint8Array(await file.slice(tailStart,file.size).arrayBuffer()),meta=vaultEncoder.encode(`${file.size}:${file.lastModified||0}:`),bytes=new Uint8Array(meta.length+head.length+tail.length);bytes.set(meta);bytes.set(head,meta.length);bytes.set(tail,meta.length+head.length);return bytesHex(new Uint8Array(await crypto.subtle.digest('SHA-256',bytes)));
}
async function prepareVaultUpload(files,targetFolder,targetKey,context=null){
 const target=context||vaultUploadContext(targetFolder,targetKey);
 const current=()=>vaultUploadContextCurrent(target)&&target.folder.id===targetFolder?.id&&target.key===targetKey;
 if(!current())return null;
 const existing=new Map(),entries=[];
 try{
  toast(t('upload.duplicateChecking'));
  await ensureVaultAllItems(targetFolder);
  if(!current())return null;
  for(const item of targetFolder.items||[]){
   let meta=vaultNames.get(item.id);
   if(!meta){meta=await vaultItemMetadata(item,targetKey);if(!current())return null;vaultNames.set(item.id,meta)}
   const logical=vaultLogicalPath(meta?.name||'');if(!logical)continue;
   const parts=logical.split('/');existing.set(logical,{path:parts.slice(0,-1).join('/'),name:parts[parts.length-1],kind:'file',itemId:item.id});
  }
  for(const file of files){
   const logical=vaultLogicalPath(file.vaultName||file.webkitRelativePath||file.name||'secure-file')||'secure-file',parts=logical.split('/');
   entries.push({file,logical,path:parts.slice(0,-1).join('/'),name:parts[parts.length-1]});
  }
 }catch(error){if(current())toast(error.message||t('upload.duplicateFailed'),true);return null}
 const conflicts=entries.map(entry=>{const item=existing.get(entry.logical);return item?{...item,file:entry.file,logical:entry.logical}:null}).filter(Boolean);
 if(!conflicts.length)return {files:entries.map(entry=>entry.file)};
 const policy=await chooseUploadConflictPolicy(conflicts,!me.guest);
 if(!current()||!['skip','overwrite'].includes(policy))return null;
 const conflictNames=new Set(conflicts.map(item=>item.logical));
 if(policy==='skip'){
  const remaining=entries.filter(entry=>!conflictNames.has(entry.logical)).map(entry=>entry.file);
  toast(t('upload.skipped',files.length-remaining.length));return remaining.length?{files:remaining}:null;
 }
 try{
  for(const item of new Map(conflicts.map(value=>[value.itemId,value])).values()){
   if(!current())return null;
   await request(`/api/v2/vault/items/${encodeURIComponent(item.itemId)}`,{method:'DELETE',sessionGeneration:target.generation});
   if(!current())return null;
   if(targetFolder.items)targetFolder.items=targetFolder.items.filter(value=>value.id!==item.itemId);
   vaultNames.delete(item.itemId);
  }
 }catch(error){if(current())toast(error.message||t('upload.overwriteFailed'),true);return null}
 return {files:entries.map(entry=>entry.file)};
}
async function bindVaultQueuedUploads(folder,key){
 const jobs=uploads.filter(job=>job.kind==='vault'&&(job.vaultId||job.targetFolder?.id)===folder.id&&!UPLOAD_SETTLED.has(job.status));
 for(const job of jobs){job.targetFolder=folder;job.targetKey=key;job.vaultId=folder.id;if(job.file&&job.status==='paused'){job.status='queued';job.error=''}}
 renderUploads();pumpUploads();
}
async function queueVaultUploads(files,targetFolder=vaultMeta,targetKey=vaultKey,context=null){
 const target=context||vaultUploadContext(targetFolder,targetKey);
 const current=()=>vaultUploadContextCurrent(target)&&target.folder.id===targetFolder?.id&&target.key===targetKey;
 if(!files.length||!current())return [];
 const prepared=await prepareVaultUpload([...files],targetFolder,targetKey,target);
 if(!current()||!prepared?.files?.length)return [];
 // Complete asynchronous fingerprints before publishing any queue changes.
 const staged=[];
 for(const file of prepared.files){
  const name=vaultLogicalPath(file.vaultName||file.webkitRelativePath||file.name||'secure-file')||'secure-file';
  const fingerprint=await vaultFileFingerprint(file);
  if(!current())return [];
  staged.push({file,name,fingerprint});
 }
 cancelVaultThumbnailBackfills(targetFolder.id);setUploadPanelDismissed(false);
 const wasEmpty=!uploads.length,added=[],newJobs=[],included=new Set(),queueIndex=new Map();
 const queueKey=(name,size,fingerprint)=>`${name}\u0000${size}\u0000${fingerprint}`;
 for(const job of uploads){if(job.kind==='vault'&&job.generation===target.generation&&!UPLOAD_SETTLED.has(job.status)&&(job.vaultId||job.targetFolder?.id)===targetFolder.id)queueIndex.set(queueKey(job.name,job.size,job.fingerprint),job);}
 for(const {file,name,fingerprint} of staged){
  // Equal contents under distinct logical names are distinct user files.
  const key=queueKey(name,file.size,fingerprint),existing=queueIndex.get(key);
  if(existing){
   if(!['uploading','retrying','verifying'].includes(existing.status))Object.assign(existing,{file,name,type:file.type,lastModified:file.lastModified||0,targetFolder,targetKey,vaultId:targetFolder.id,needsFile:false,status:'queued',error:''});
   if(!included.has(existing)){included.add(existing);added.push(existing)}continue;
  }
  const job={kind:'vault',file,name,size:file.size,type:file.type,scope:'vault',path:vaultFolderPath(targetFolder.id),generation:target.generation,ownerId:target.ownerId,targetFolder,targetKey,vaultId:targetFolder.id,itemId:'',key:crypto.randomUUID(),fingerprint,lastModified:file.lastModified||0,offset:0,percent:0,speedBps:0,speedUpdatedAt:0,status:'queued',error:'',controller:null,terminal:false,needsFile:false};
  queueIndex.set(key,job);included.add(job);added.push(job);newJobs.push(job);
 }
 for(const job of newJobs)uploads.push(job);
 if(wasEmpty)setUploadPanelExpanded(true);renderUploads();pumpUploads();return added;
}
async function startVaultUploadJob(job){
 if(!job||job.kind!=='vault'||job.generation!==sessionGeneration||job.terminal||['uploading','retrying','verifying','done'].includes(job.status))return;
 if(!job.file){job.status='needsFile';job.error=t('upload.err.vaultLocked');renderUploads();return}
 if(!job.targetFolder||!job.targetKey){job.status='paused';job.error=t('upload.err.vaultLocked');renderUploads();return}
 if(!navigator.onLine){job.status='offline';job.error=t('upload.err.offline');renderUploads();return}
 cancelVaultThumbnailBackfills(job.vaultId||job.targetFolder.id);
 const targetFolderId=job.vaultId||job.targetFolder.id;job.controller?.abort();job.controller=new AbortController();job.status='uploading';job.error='';job.speedBps=0;job.speedUpdatedAt=0;renderUploads();
 try{
  if(job.status==='done')return;
  const result=await uploadVaultFile(job.file,job.targetFolder,job.targetKey,{refresh:false,announce:false,throwOnError:true,job,signal:job.controller.signal});
  if(result){forgetUpload(job);toast(t('vault.uploaded'));scheduleVaultBatchRefresh(targetFolderId);job.targetKey=null;job.targetFolder=null}
 }catch{}finally{job.controller=null;renderUploads();pumpUploads();if(!vaultUploadQueueBusy()){scheduleVaultBatchRefresh(targetFolderId,true);startVaultUploadThumbnailDrain()}syncVaultUploadProgress()}
}
async function uploadVaultFiles(files){return queueVaultUploads([...files],vaultMeta,vaultKey)}
function vaultCopyName(name){
 const value=String(name||'secure-file'),slash=Math.max(value.lastIndexOf('/'),value.lastIndexOf('\\')),prefix=slash<0?'':value.slice(0,slash+1),leaf=slash<0?value:value.slice(slash+1),dot=leaf.lastIndexOf('.');
 return `${prefix}${dot>0?leaf.slice(0,dot):leaf} (copy)${dot>0?leaf.slice(dot):''}`;
}
async function vaultTransferPartWithRetry(itemId,index,payload){
 const hash=bytesHex(new Uint8Array(await crypto.subtle.digest('SHA-256',payload)));let attempt=0;
 for(;;){
  try{return await uploadRequest(`/api/v2/vault/items/${encodeURIComponent(itemId)}?part=${index}`,{method:'PUT',body:payload,headers:{'Content-Type':'application/octet-stream','X-SHNAS-Vault-Part-SHA256':hash}})}
  catch(error){if(error?.name==='AbortError')throw error;if(++attempt>VAULT_UPLOAD_RETRY_LIMIT||!vaultUploadRetryable(error))throw error;await vaultUploadWait(Math.min(15000,750*2**(attempt-1)))}
 }
}
async function transferVaultItemStreaming(sourceItem,sourceMeta,sourceKey,targetFolder,targetKey,logicalName){
 const sourceFileKey=await vaultItemKey(sourceItem,sourceMeta,sourceKey),itemId=crypto.randomUUID(),fileKeyMaterial=crypto.getRandomValues(new Uint8Array(32)),targetFileKey=await importVaultDataKey(fileKeyMaterial),wrappedFileKey=await vaultEncrypt(targetKey,fileKeyMaterial,'filekey:'+itemId);fileKeyMaterial.fill(0);
 const metadata={...sourceMeta,name:logicalName,file_key:bytesB64(wrappedFileKey)},meta=await vaultEncrypt(targetKey,vaultEncoder.encode(JSON.stringify(metadata)),'meta:'+itemId),chunkSize=Number(sourceItem.chunk_size),chunkCount=Number(sourceItem.chunk_count),size=Number(sourceItem.plaintext_size);
 let created=null;
 try{
  try{created=await uploadPost('/api/v2/vault/items',{v:1,id:itemId,vault_id:targetFolder.id,name_nonce:bytesB64(meta.slice(0,12)),name_ciphertext:bytesB64(meta.slice(12)),plaintext_size:size,chunk_size:chunkSize,chunk_count:chunkCount})}
  catch(error){if(error?.code==='vault-item-conflict')created=await vaultUploadStatus(itemId);else throw error}
  let cursor=0;
  async function worker(){
   for(;;){
    const index=cursor++;if(index>=chunkCount)return;
    const plainLength=Math.max(0,Math.min(chunkSize,size-index*chunkSize)),cipherLength=plainLength+28,cipherOffset=index*(chunkSize+28),response=await request(`/api/v2/vault/items/${encodeURIComponent(sourceItem.id)}`,{headers:{Range:`bytes=${cipherOffset}-${cipherOffset+cipherLength-1}`}}),sourcePayload=new Uint8Array(await response.arrayBuffer());
    if(sourcePayload.length!==cipherLength)throw Error('vault-ciphertext-size');
    const plain=await vaultDecrypt(sourceFileKey,sourcePayload,`part:${sourceItem.id}:${index}:${size}`),targetPayload=await vaultEncrypt(targetFileKey,plain,`part:${itemId}:${index}:${size}`);
    await vaultTransferPartWithRetry(itemId,index,targetPayload);
   }
  }
  await Promise.all(Array.from({length:Math.min(VAULT_UPLOAD_PARALLEL,chunkCount)},()=>worker()));
  await uploadPost(`/api/v2/vault/items/${encodeURIComponent(itemId)}/complete`,{v:1});
  if(sourceItem.thumbnail){
   try{const response=await request(`/api/v2/vault/items/${encodeURIComponent(sourceItem.id)}/thumbnail`),sourceThumb=new Uint8Array(await response.arrayBuffer()),plainThumb=await vaultDecrypt(sourceFileKey,sourceThumb,`thumb:${sourceItem.id}`),targetThumb=await vaultEncrypt(targetFileKey,plainThumb,`thumb:${itemId}`);await uploadRequest(`/api/v2/vault/items/${encodeURIComponent(itemId)}/thumbnail`,{method:'PUT',body:targetThumb,headers:{'Content-Type':'application/octet-stream'}})}catch{}
  }
  return {id:itemId,metadata};
 }catch(error){if(created?.id)try{await request(`/api/v2/vault/items/${encodeURIComponent(created.id)}`,{method:'DELETE'})}catch{}throw error}
}
// Per-file-key (v2) items can be moved by renaming their encrypted payload on
// the server. Only the small metadata envelope and file-key wrapper cross the
// browser; legacy v1 items intentionally return false and keep the streamed
// decrypt/re-encrypt fallback below.
async function moveVaultItemAtomic(sourceItem,sourceMeta,sourceKey,targetFolder,targetKey,logicalName){
 if(typeof sourceMeta?.file_key!=='string'||!sourceMeta.file_key)return false;
 const raw=await vaultDecrypt(sourceKey,b64Bytes(sourceMeta.file_key),'filekey:'+sourceItem.id);
 if(raw.length!==32)throw Error('vault-file-key-invalid');
 try{
  const wrapped=await vaultEncrypt(targetKey,raw,'filekey:'+sourceItem.id);
  const metadata={...sourceMeta,name:logicalName,file_key:bytesB64(wrapped)};
  const encrypted=await vaultEncrypt(targetKey,vaultEncoder.encode(JSON.stringify(metadata)),'meta:'+sourceItem.id);
  await post(`/api/v2/vault/items/${encodeURIComponent(sourceItem.id)}/move`,{v:1,target_vault_id:targetFolder.id,name_nonce:bytesB64(encrypted.slice(0,12)),name_ciphertext:bytesB64(encrypted.slice(12))});
  return true;
 }finally{raw.fill(0)}
}
function vaultMoveTargetPath(value){
 const raw=String(value||'').replace(/\\/g,'/').trim();if(raw.length>1024)throw Error(t('error.invalid-vault-item-name'));
 const parts=raw?raw.split('/').map(part=>part.trim()).filter(Boolean):[];
 if(parts.some(part=>part==='.'||part==='..'||part.length>255||[...part].some(char=>{const code=char.charCodeAt(0);return code<0x20||code===0x7f})))throw Error(t('error.invalid-vault-item-name'));
 return parts.join('/');
}
function vaultLeafName(value){const parts=vaultLogicalPath(value).split('/').filter(Boolean);return parts.at(-1)||'secure-file'}
function vaultJoinMovePath(folder,name){const clean=vaultMoveTargetPath(folder),leaf=vaultLeafName(name);return clean?`${clean}/${leaf}`:leaf}
function vaultKnownSubpaths(){const paths=new Set();for(const meta of vaultNames.values()){const parts=vaultLogicalPath(meta?.name||'').split('/').filter(Boolean);for(let i=1;i<parts.length;i++)paths.add(parts.slice(0,i).join('/'))}return [...paths].sort((a,b)=>a.localeCompare(b))}
async function ensureVaultMoveMetadata(folder,key){
 if(!folder||!key||vaultKey!==key)throw Error(t('error.vault-not-found'));
 if(vaultMetadataRestorePending)try{await vaultMetadataRestorePending}catch{}
 await ensureVaultAllItems(folder);
 if(vaultKey!==key)throw Error('vault-locked');
 const source=folder.items||[];let cursor=0;
 async function worker(){
  for(;;){
   const item=source[cursor++];if(!item)return;
   if(vaultNames.has(item.id))continue;
   const cached=vaultMetadataCacheRecords.get(item.id);
   if(cached?.fingerprint===vaultMetadataItemFingerprint(item)&&cached.value){vaultNames.set(item.id,cached.value);continue}
   const meta=await vaultItemMetadata(item,key);if(vaultKey!==key)throw Error('vault-locked');vaultNames.set(item.id,meta);
  }
 }
 await Promise.all(Array.from({length:Math.min(8,Math.max(1,source.length))},()=>worker()));
 if(vaultKey!==key)throw Error('vault-locked');
 return source;
}
function vaultLogicalMoveConflict(a,b){return a===b||a.startsWith(b+'/')||b.startsWith(a+'/')}
function vaultPlanLogicalMove(entries,itemNames,targetPath){
 const cleanTarget=vaultMoveTargetPath(targetPath),rows=(itemNames||[]).map(row=>({id:String(row.id||''),name:vaultLogicalPath(row.name||'')})).filter(row=>row.id&&row.name),nameById=new Map(rows.map(row=>[row.id,row.name]));
 const rawFolders=entries.filter(entry=>entry?.encrypted_vault_folder).map(entry=>vaultLogicalPath(vaultFolderSubpath(entry.path||''))).filter(Boolean).sort((a,b)=>a.length-b.length||a.localeCompare(b)),folderSources=[];
 for(const source of rawFolders)if(!folderSources.some(parent=>source===parent||source.startsWith(parent+'/')))folderSources.push(source);
 for(const source of folderSources)if(cleanTarget===source||cleanTarget.startsWith(source+'/'))throw Error(t('vault.dragInvalid'));
 const folderMoves=folderSources.map(source=>({source,target:vaultJoinMovePath(cleanTarget,source)})).filter(move=>move.target!==move.source),folderTargets=new Set();
 for(const move of folderMoves){if(folderTargets.has(move.target))throw Error(t('error.vault-item-conflict'));folderTargets.add(move.target)}
 const moves=new Map();
 for(const move of folderMoves){for(const row of rows)if(row.name===move.source||row.name.startsWith(move.source+'/'))moves.set(row.id,{id:row.id,name:move.target+row.name.slice(move.source.length)})}
 for(const entry of entries.filter(entry=>entry?.encrypted_vault_item)){
  const id=String(entry.vault_item_id||''),oldName=nameById.get(id);if(!oldName)throw Error(t('error.vault-item-not-found'));
  if(folderSources.some(source=>oldName===source||oldName.startsWith(source+'/')))continue;
  const name=vaultJoinMovePath(cleanTarget,oldName);if(name!==oldName)moves.set(id,{id,name});
 }
 const plan=[...moves.values()].map(move=>({...move,name:vaultMoveTargetPath(move.name)}));if(plan.length>VAULT_METADATA_BATCH_MAX)throw Error(t('vault.moveTooMany',VAULT_METADATA_BATCH_MAX));
 const movingIds=new Set(plan.map(move=>move.id)),stationary=rows.filter(row=>!movingIds.has(row.id));
 for(const target of folderTargets)for(const row of stationary)if(row.name===target||row.name.startsWith(target+'/')||target.startsWith(row.name+'/'))throw Error(t('error.vault-item-conflict'));
 for(const move of plan)for(const row of stationary)if(vaultLogicalMoveConflict(move.name,row.name))throw Error(t('error.vault-item-conflict'));
 for(let i=0;i<plan.length;i++)for(let j=i+1;j<plan.length;j++)if(vaultLogicalMoveConflict(plan[i].name,plan[j].name))throw Error(t('error.vault-item-conflict'));
 return {cleanTarget,moves:plan,folderMoves};
}
async function moveVaultEntriesWithinFolder(entries,targetPath){
 const folder=vaultMeta,key=vaultKey;if(!folder||!key)throw Error(t('error.vault-not-found'));
 if(!entries.length||entries.some(entry=>entry?.vault_id!==folder.id||(!entry?.encrypted_vault_item&&!entry?.encrypted_vault_folder)))throw Error(t('vault.moveUnavailable'));
 await ensureVaultMoveMetadata(folder,key);
 const itemNames=(folder.items||[]).map(item=>({id:item.id,name:vaultNames.get(item.id)?.name||''})),plan=vaultPlanLogicalMove(entries,itemNames,targetPath);
 if(!plan.moves.length)throw Error(t('vault.sameFolder'));
 const updates=[],cache=[];
 for(const move of plan.moves){const item=folder.items?.find(value=>value.id===move.id),meta=item&&vaultNames.get(item.id);if(!item||!meta)throw Error(t('error.vault-item-not-found'));const next={...meta,name:move.name},payload=await vaultEncrypt(key,vaultEncoder.encode(JSON.stringify(next)),'meta:'+item.id),nonce=bytesB64(payload.slice(0,12)),ciphertext=bytesB64(payload.slice(12));updates.push({id:item.id,name_nonce:nonce,name_ciphertext:ciphertext});cache.push({item,next,nonce,ciphertext})}
 if(vaultKey!==key||vaultMeta?.id!==folder.id)throw Error('vault-locked');
 const saved=await post('/api/v2/vault/items/metadata-batch',{v:1,vault_id:folder.id,items:updates}),updated=Number(saved?.updated)||Math.floor(Date.now()/1000);
 if(vaultKey!==key||vaultMeta?.id!==folder.id)return;
 for(const row of cache){row.item.name_nonce=row.nonce;row.item.name_ciphertext=row.ciphertext;row.item.modified=updated;vaultNames.set(row.item.id,row.next)}
 for(const entry of entries)selected.delete(entry.path);
 safeVaultMetadataCacheDelete(folder.id);vaultMetadataCacheRecords.clear();
 if(vaultKey&&vaultBrowsePath())await refreshVault();else await loadVaultSummary({summary:true});
 toast(t('vault.moved',updates.length));
}
async function transferVaultItems(mode,entries,targetId,targetPath=''){
 const sourceFolder=vaultMeta,sourceKey=vaultKey,targetFolder=vaultFolders.find(folder=>folder.id===targetId),cleanTarget=vaultMoveTargetPath(targetPath);
 if(!sourceFolder||!sourceKey||!targetFolder)throw Error(t('error.vault-not-found'));
 if(mode==='move'&&targetFolder.id===sourceFolder.id)return moveVaultEntriesWithinFolder(entries,cleanTarget);
 const targetKey=targetFolder.id===sourceFolder.id?sourceKey:await requestVaultKey(targetFolder);if(!targetKey)return;
 // A copy gets another name only where its own is taken already.
 const plan=[],taken=new Set(targetFolder.id===sourceFolder.id?[...vaultNames.values()].map(meta=>vaultLogicalPath(meta.name)):[]);
 for(const entry of entries){const sourceItem=sourceFolder.items?.find(item=>item.id===entry.vault_item_id);if(!sourceItem)throw Error(t('error.vault-item-not-found'));const meta=vaultNames.get(sourceItem.id)||await vaultItemMetadata(sourceItem,sourceKey),leaf=vaultLeafName(meta.name);let logicalName=vaultJoinMovePath(cleanTarget,leaf);while(taken.has(logicalName))logicalName=vaultCopyName(logicalName);taken.add(logicalName);plan.push({entry,sourceItem,meta,logicalName})}
 if(mode==='move'&&targetFolder.id!==sourceFolder.id){
  const failed=[],stream=[];
  for(const row of plan){
   try{if(await moveVaultItemAtomic(row.sourceItem,row.meta,sourceKey,targetFolder,targetKey,row.logicalName)){vaultNames.delete(row.sourceItem.id);selected.delete(row.entry.path);continue}}catch(error){failed.push(`${row.entry.name}: ${error.message}`);continue}
   stream.push(row);
  }
  const staged=[];
  for(const row of stream){try{const created=await transferVaultItemStreaming(row.sourceItem,row.meta,sourceKey,targetFolder,targetKey,row.logicalName);staged.push({...row,targetId:created.id})}catch(error){failed.push(`${row.entry.name}: ${error.message}`)}}
  for(const row of staged){try{await request(`/api/v2/vault/items/${encodeURIComponent(row.sourceItem.id)}`,{method:'DELETE'});vaultNames.delete(row.sourceItem.id);selected.delete(row.entry.path)}catch(error){failed.push(`${row.entry.name}: ${error.message}`)}}
  if(vaultKey&&vaultBrowsePath())await refreshVault();else await loadVaultSummary({summary:true});
  const completed=plan.length-failed.length;toast(failed.length?t('toast.partial',completed,failed.length):t('vault.moved',completed),!!failed.length);return;
 }
 const staged=[];
 try{for(const row of plan){const created=await transferVaultItemStreaming(row.sourceItem,row.meta,sourceKey,targetFolder,targetKey,row.logicalName);staged.push({...row,targetId:created.id})}}
 catch(error){for(const row of staged.reverse()){try{await request(`/api/v2/vault/items/${encodeURIComponent(row.targetId)}`,{method:'DELETE'})}catch{}}throw error}
 const failed=[];
 if(mode==='move'){for(const row of staged){try{await request(`/api/v2/vault/items/${encodeURIComponent(row.sourceItem.id)}`,{method:'DELETE'});vaultNames.delete(row.sourceItem.id);selected.delete(row.entry.path)}catch(error){failed.push(`${row.entry.name}: ${error.message}`)}}}
 if(vaultKey&&vaultBrowsePath())await refreshVault();else await loadVaultSummary({summary:true});
 const completed=staged.length-failed.length;toast(failed.length?t('toast.partial',completed,failed.length):t(mode==='move'?'vault.moved':'vault.copied',staged.length),!!failed.length);
}
function vaultTargetPicker(mode,entries){
 if(!entries.length)return;
 closeRowMenu();
 const current=vaultMeta?.id||'',containsFolder=entries.some(entry=>entry?.encrypted_vault_folder),folders=vaultFolders.filter(folder=>folder?.id&&(!containsFolder||folder.id===current)),subpaths=vaultKnownSubpaths();
 if(containsFolder&&mode!=='move'){toast(t('vault.moveUnavailable'),true);return}
 if(!folders.length){toast(t('error.vault-not-found'),true);return}
 modal(`<h2 id="modalTitle">${esc(t(mode==='move'?'vault.moveTitle':'vault.copyTitle'))}</h2><p class="muted">${esc(t('vault.targetHint',entries.length))}</p><form id="vaultTargetForm" class="form"><label>${esc(t('vault.targetFolder'))}<select name="target">${folders.map(folder=>`<option value="${esc(folder.id)}"${folder.id===current?' selected':''}>${esc(folder.name)}</option>`).join('')}</select></label><label>${esc(t('vault.targetPath'))}<input name="subpath" list="vaultTargetPaths" maxlength="1024" autocomplete="off" placeholder="${esc(t('vault.targetPathHint'))}"><datalist id="vaultTargetPaths">${subpaths.map(value=>`<option value="${esc(value)}"></option>`).join('')}</datalist></label><p class="muted">${esc(t('vault.targetPathHint'))}</p><p id="vaultTargetStatus" class="error" role="alert"></p><div class="modal-actions"><button type="button" id="vaultTargetCancel">${esc(t('action.cancel'))}</button><button class="lime" type="submit">${esc(t('action.confirm'))}</button></div></form>`);
 const dialog=$('#modal'),form=$('#vaultTargetForm');$('#vaultTargetCancel').onclick=()=>dialog.close();form.onsubmit=async event=>{event.preventDefault();const submit=form.querySelector('button[type="submit"]');submit.disabled=true;try{const target=form.elements.target.value,subpath=form.elements.subpath.value;dialog.close();await transferVaultItems(mode,entries,target,subpath)}catch(error){toast(error.message,true);submit.disabled=false}};
}
function vaultTimestamp(value){const number=Number(value)||0;return number>100000000000?Math.floor(number/1000):Math.max(0,Math.floor(number))}
function normalizeVaultMetadata(data,item=null){
 const value=data&&typeof data==='object'&&!Array.isArray(data)?{...data}:{};
 value.name=typeof value.name==='string'&&value.name?value.name:(item?.id||'secure-file');
 value.type=vaultMimeType(value.name,value.type||'');
 value.modified=vaultTimestamp(value.modified);
 value.tags=Array.isArray(value.tags)?[...new Set(value.tags.filter(tag=>typeof tag==='string').map(tag=>tag.trim()).filter(Boolean))].slice(0,20):[];
 value.favorite=!!value.favorite;
 return value;
}
async function vaultItemMetadata(item,key=vaultKey){
 const payload=new Uint8Array([...b64Bytes(item.name_nonce),...b64Bytes(item.name_ciphertext)]);
 return normalizeVaultMetadata(JSON.parse(vaultDecoder.decode(await vaultDecrypt(key,payload,'meta:'+item.id))),item);
}
function secureItemName(value){
 const name=String(value||'').trim();
 if(!name||name==='.'||name==='..'||name.length>255||/[\\/\0]/.test(name)||[...name].some(char=>{const code=char.charCodeAt(0);return code<0x20||code===0x7f}))throw Error(t('error.invalid-vault-item-name'));
 return name;
}
function secureRenamedLogicalName(oldName,newName){
 const slash=Math.max(String(oldName||'').lastIndexOf('/'),String(oldName||'').lastIndexOf('\\'));
 const leaf=secureItemName(newName);
 return slash<0?leaf:`${String(oldName).slice(0,slash+1).replace(/\\/g,'/')}${leaf}`;
}
function normalizeVaultTags(tags){
 if(!Array.isArray(tags)||tags.length>20||tags.some(tag=>typeof tag!=='string'||tag.trim().length>64))throw Error(t('error.invalid-tags'));
 return [...new Set(tags.map(tag=>tag.trim()).filter(Boolean))];
}
async function saveVaultItemMetadata(item,metadata){
 if(!item||!vaultKey)throw Error('vault-locked');
 const value=normalizeVaultMetadata(metadata,item),encrypted=await vaultEncrypt(vaultKey,vaultEncoder.encode(JSON.stringify(value)),'meta:'+item.id);
 const saved=await request(`/api/v2/vault/items/${encodeURIComponent(item.id)}/metadata`,{method:'PATCH',headers:{'Content-Type':'application/json'},body:JSON.stringify({v:1,name_nonce:bytesB64(encrypted.slice(0,12)),name_ciphertext:bytesB64(encrypted.slice(12))})});
 item.name_nonce=bytesB64(encrypted.slice(0,12));item.name_ciphertext=bytesB64(encrypted.slice(12));item.modified=Number(saved.updated)||Math.floor(Date.now()/1000);
 vaultNames.set(item.id,value);
 return value;
}
async function renameVaultItem(entry,name){
 const item=vaultMeta?.items?.find(value=>value.id===entry?.vault_item_id);if(!item)throw Error(t('error.vault-item-not-found'));
 const current=vaultNames.get(item.id)||await vaultItemMetadata(item),next={...current,name:secureRenamedLogicalName(current.name,name)};
 await saveVaultItemMetadata(item,next);entry.name=next.name;entry.modified=item.modified;entry.revision=`vault-item-${item.id}-${item.modified}`;
 if(viewerOpen()&&viewerPath===entry.path)$('#viewerTitle').textContent=entry.name;
 toast(t('vault.itemRenamed'));await loadFiles();
}
async function saveVaultItemLabels(entry,tags,favorite){
 const item=vaultMeta?.items?.find(value=>value.id===entry?.vault_item_id);if(!item)throw Error(t('error.vault-item-not-found'));
 const current=vaultNames.get(item.id)||await vaultItemMetadata(item),next={...current,tags:normalizeVaultTags(tags),favorite:!!favorite};
 await saveVaultItemMetadata(item,next);entry.tags=next.tags;entry.favorite=next.favorite;entry.modified=item.modified;entry.revision=`vault-item-${item.id}-${item.modified}`;
 toast(t('toast.metadataSaved'));await loadFiles();
}
async function vaultItemKey(item,meta,key=vaultKey){
 if(typeof meta.file_key!=='string'||!meta.file_key)return key;
 const raw=await vaultDecrypt(key,b64Bytes(meta.file_key),'filekey:'+item.id);
 if(raw.length!==32)throw Error('vault-file-key-invalid');
 return importVaultDataKey(raw);
}
async function readVaultPlainFile(item,meta,key=vaultKey,options={}){
 const fileKey=options?.fileKey||await vaultItemKey(item,meta,key),response=options?.response||await request(`/api/v2/vault/items/${encodeURIComponent(item.id)}`,{signal:options?.signal}),state=options?.streamState||{controller:{signal:options?.signal},doneBytes:0,cipherBytes:0},plain=[];
 if(options?.firstChunk){plain.push(options.firstChunk);options?.onProgress?.(state.doneBytes,Number(item.plaintext_size)||0)}
 const stream=options?.chunkStream||vaultReadEncryptedChunks(response,item,fileKey,state);
 for await(const decrypted of stream){plain.push(decrypted);options?.onProgress?.(state.doneBytes,Number(item.plaintext_size)||0)}
 return {fileKey,blob:new Blob(plain,{type:vaultMimeType(meta.name,meta.type)})};
}
function vaultStreamStatus(id,message,done=0,total=0){
 const node=$$('[data-vault-stream-status]').find(value=>value.dataset.vaultStreamStatus===id);if(!node)return;
 node.textContent=message;
 const bar=$$('[data-vault-stream-progress]').find(value=>value.dataset.vaultStreamProgress===id);if(bar){bar.max=Math.max(1,total||1);bar.value=Math.max(0,Math.min(total||1,done||0));bar.hidden=!(total>0)}
}
function vaultStreamIsCurrent(id,state){return vaultViewerStreams.get(id)===state&&vaultKey===state.key&&vaultViewerEntry?.vault_item_id===id&&!$('#viewer').classList.contains('hidden')}
const VAULT_MSE_MAX_BUFFER_AHEAD=45,VAULT_MSE_BUFFER_WAKE_MS=250;
function vaultMediaBufferedAhead(media){
 if(!media?.buffered?.length)return 0;
 const current=Math.max(0,Number(media.currentTime)||0);
 for(let index=0;index<media.buffered.length;index++){
  try{const start=media.buffered.start(index),end=media.buffered.end(index);if(current>=start-.25&&current<=end+.25)return Math.max(0,end-current)}catch{return 0}
 }
 return 0;
}
async function vaultWaitForBufferRoom(state,sourceBuffer,signal){
 const media=state.media;if(!media||!sourceBuffer)return;
 while(!signal?.aborted&&media.isConnected&&vaultMediaBufferedAhead(media)>VAULT_MSE_MAX_BUFFER_AHEAD){
  await new Promise((resolve,reject)=>{
   let timer=0;const events=['timeupdate','playing','progress','seeking','canplay'];
   const cleanup=()=>{if(timer)clearTimeout(timer);for(const name of events)media.removeEventListener(name,wake);signal?.removeEventListener('abort',abort)};
   const wake=()=>{cleanup();resolve()};const abort=()=>{cleanup();reject(new DOMException('Aborted','AbortError'))};
   for(const name of events)media.addEventListener(name,wake,{once:true});signal?.addEventListener('abort',abort,{once:true});timer=setTimeout(wake,VAULT_MSE_BUFFER_WAKE_MS);
  });
 }
 if(signal?.aborted)throw new DOMException('Aborted','AbortError');
}
function vaultMediaSourceOpen(mediaSource,signal){return new Promise((resolve,reject)=>{
 const done=()=>{cleanup();resolve()};const fail=()=>{cleanup();reject(Error('vault-media-source-failed'))};const abort=()=>{cleanup();reject(new DOMException('Aborted','AbortError'))};const cleanup=()=>{mediaSource.removeEventListener('sourceopen',done);mediaSource.removeEventListener('error',fail);signal?.removeEventListener('abort',abort)};
 if(mediaSource.readyState==='open'){resolve();return}mediaSource.addEventListener('sourceopen',done,{once:true});mediaSource.addEventListener('error',fail,{once:true});signal?.addEventListener('abort',abort,{once:true});
 })}
function vaultAppendBuffer(sourceBuffer,bytes,signal){return new Promise((resolve,reject)=>{
 let started=false,waitingAppend=null;const done=()=>{if(!started)return;cleanup();resolve()};const fail=()=>{cleanup();reject(Error('vault-media-append-failed'))};const abort=()=>{cleanup();reject(new DOMException('Aborted','AbortError'))};const cleanup=()=>{sourceBuffer.removeEventListener('updateend',done);sourceBuffer.removeEventListener('error',fail);sourceBuffer.removeEventListener('abort',fail);if(waitingAppend)sourceBuffer.removeEventListener('updateend',waitingAppend);signal?.removeEventListener('abort',abort)};const append=()=>{waitingAppend=null;try{sourceBuffer.appendBuffer(bytes);started=true}catch(error){cleanup();reject(error)}};
 sourceBuffer.addEventListener('updateend',done);sourceBuffer.addEventListener('error',fail,{once:true});sourceBuffer.addEventListener('abort',fail,{once:true});signal?.addEventListener('abort',abort,{once:true});if(sourceBuffer.updating){waitingAppend=append;sourceBuffer.addEventListener('updateend',waitingAppend,{once:true})}else append();
 })}
async function* vaultReadEncryptedChunks(response,item,fileKey,state){
 const reader=response.body?.getReader();if(!reader)throw Error('vault-stream-unavailable');state.reader=reader;const pieces=[],totalCiphertext=Number(response.headers.get('content-length'))||0,expectedCiphertext=Number(item.plaintext_size||0)+Number(item.chunk_count||0)*28;let available=0;
 if(totalCiphertext&&totalCiphertext!==expectedCiphertext)throw Error('vault-ciphertext-size');
 const reportCipherProgress=bytes=>{
  if(!bytes)return;
  state.cipherBytes=Math.max(0,Number(state.cipherBytes)||0)+bytes;
  const plainTotal=Math.max(0,Number(item.plaintext_size)||0),cipherTotal=Math.max(1,totalCiphertext||expectedCiphertext),estimated=Math.min(plainTotal,Math.floor(state.cipherBytes*plainTotal/cipherTotal));
  state.onCipherProgress?.(estimated,plainTotal);
 };
 const readChunk=async expected=>{while(available<expected){const next=await reader.read();if(next.done)throw Error('vault-ciphertext-short');const value=new Uint8Array(next.value);if(value.length){pieces.push(value);available+=value.length;reportCipherProgress(value.length)}}
  const output=new Uint8Array(expected);let offset=0;while(offset<expected){const head=pieces[0],take=Math.min(head.length,expected-offset);output.set(head.subarray(0,take),offset);offset+=take;available-=take;if(take===head.length)pieces.shift();else pieces[0]=head.subarray(take)}return output};
 let plainBytes=0;
 for(let index=0;index<item.chunk_count;index++){
  if(state.controller?.signal?.aborted)throw new DOMException('Aborted','AbortError');const plainLength=Math.min(item.chunk_size,Math.max(0,item.plaintext_size-index*item.chunk_size)),payload=await readChunk(plainLength+28),decrypted=await vaultDecrypt(fileKey,payload,`part:${item.id}:${index}:${item.plaintext_size}`);plainBytes+=decrypted.length;state.doneBytes=plainBytes;state.onProgress?.(plainBytes,Math.max(0,Number(item.plaintext_size)||0));yield decrypted;
 }
 if(available!==0)throw Error('vault-ciphertext-size');
}
async function vaultVideoBlobFallback(item,meta,state,source={}){
 state.fallback=true;if(!source.chunkStream&&!source.firstChunk)state.doneBytes=0;vaultStreamStatus(item.id,source.firstChunk?t('vault.videoBuffering',state.doneBytes,Number(item.plaintext_size)||0):t('vault.videoPreparing'),state.doneBytes,Number(item.plaintext_size)||0);
 try{
  const data=await readVaultPlainFile(item,meta,state.key,{signal:state.controller.signal,response:source.response,fileKey:source.fileKey,chunkStream:source.chunkStream,firstChunk:source.firstChunk,streamState:state,onProgress:(done,total)=>{state.doneBytes=done;vaultStreamStatus(item.id,t('vault.videoBuffering',done,total),done,total)}});
  if(!vaultStreamIsCurrent(item.id,state))return;
  const old=vaultViewerUrls.get(item.id);if(old)URL.revokeObjectURL(old.url);const url=URL.createObjectURL(data.blob);vaultViewerUrls.set(item.id,{url,blob:data.blob});vaultViewerStreams.delete(item.id);vaultStreamStatus(item.id,t('vault.videoReady'),Number(item.plaintext_size)||0,Number(item.plaintext_size)||0);renderViewer();
 }catch(error){if(error?.name==='AbortError')return;if(vaultStreamIsCurrent(item.id,state)){vaultViewerStreams.delete(item.id);vaultStreamStatus(item.id,t('vault.videoFailed'));const host=$('#viewerBody');host.classList.remove('viewer-media-loading');host.classList.add('viewer-media-error')}}
}
async function streamVaultMedia(item,meta){
 const id=item.id,existing=vaultViewerStreams.get(id);existing?.controller.abort();
 const state={key:vaultKey,controller:new AbortController(),doneBytes:0,cipherBytes:0,fallback:true,reader:null};
 state.onCipherProgress=(done,total)=>{if(vaultStreamIsCurrent(id,state))vaultStreamStatus(id,t('vault.fileBuffering',done,total),done,total)};
 vaultViewerStreams.set(id,state);
 try{
  vaultStreamStatus(id,t('vault.filePreparing'),0,Number(item.plaintext_size)||0);
  const data=await readVaultPlainFile(item,meta,state.key,{signal:state.controller.signal,streamState:state,onProgress:(done,total)=>{state.doneBytes=done;if(vaultStreamIsCurrent(id,state))vaultStreamStatus(id,t('vault.fileBuffering',done,total),done,total)}});
  if(!vaultStreamIsCurrent(id,state))return;
  const old=vaultViewerUrls.get(id);if(old)URL.revokeObjectURL(old.url);
  vaultViewerUrls.set(id,{url:URL.createObjectURL(data.blob),blob:data.blob});
  vaultViewerStreams.delete(id);renderViewer();
 }catch(error){
  if(error?.name==='AbortError')return;
  state.error=true;
  if(vaultStreamIsCurrent(id,state)){vaultStreamStatus(id,t('vault.mediaFailed'));const host=$('#viewerBody');host.classList.remove('viewer-media-loading');host.classList.add('viewer-media-error')}
 }
}
function vaultBytesContain(bytes,needle){
 const source=bytes instanceof Uint8Array?bytes:new Uint8Array(bytes),target=needle instanceof Uint8Array?needle:new Uint8Array(needle);
 if(!target.length||target.length>source.length)return false;
 outer:for(let index=0;index<=source.length-target.length;index++){for(let offset=0;offset<target.length;offset++)if(source[index+offset]!==target[offset])continue outer;return true}
 return false;
}
function vaultLikelyMseStream(mime,bytes){
 const base=String(mime||'').toLowerCase().split(';',1)[0];
 // MSE does not accept an arbitrary ordinary MP4/MOV file. It needs an
 // initialization segment and media segments; these signatures let us avoid
 // feeding a normal moov/mdat file into SourceBuffer and then falling back
 // only after a long, silent failure.
 if(base==='video/mp4')return vaultBytesContain(bytes,[0x6d,0x6f,0x6f,0x66]);
 if(base==='video/webm')return vaultBytesContain(bytes,[0x1f,0x43,0xb6,0x75]);
 return false;
}
// Secure-folder video used to be fully downloaded and decrypted before playback,
// because MediaSource rejects a plain (non-fragmented) MP4. The service worker can
// instead answer Range requests for a virtual URL by decrypting only the chunks a
// span covers, so the element streams and seeks like any ordinary file. The chunk
// layout is deterministic (chunk_size plaintext + 28 bytes of nonce/tag), which is
// what makes a plaintext offset map onto an exact ciphertext offset.
const VAULT_SW_STREAM_MIN_BYTES=6*1024*1024;
function vaultSwController(){
 const controller=navigator.serviceWorker?.controller;
 return controller&&controller.state==='activated'?controller:navigator.serviceWorker?.controller||null;
}
// A freshly loaded document is not controlled by the worker yet: registration is
// asynchronous, and a page that loaded before the first worker activated stays
// uncontrolled until it claims the client. Treating that instant as "no worker"
// made every secure-folder video on a cold load fall back to downloading and
// decrypting the whole file before frame one, which is exactly the symptom of a
// large video appearing to buffer forever. Waiting briefly for the controller
// keeps the streaming path available instead.
const VAULT_SW_CONTROLLER_WAIT_MS=3000;
let vaultSwControllerWait=null;
function vaultSwControllerReady(){
 const existing=vaultSwController();
 if(existing)return Promise.resolve(existing);
 if(!('serviceWorker'in navigator))return Promise.resolve(null);
 if(vaultSwControllerWait)return vaultSwControllerWait;
 vaultSwControllerWait=new Promise(resolve=>{
  let settled=false;
  const finish=()=>{if(settled)return;settled=true;cleanup();resolve(vaultSwController())};
  const cleanup=()=>{clearTimeout(timer);navigator.serviceWorker.removeEventListener('controllerchange',finish)};
  const timer=setTimeout(finish,VAULT_SW_CONTROLLER_WAIT_MS);
  navigator.serviceWorker.addEventListener('controllerchange',finish);
  // `ready` resolves once a worker owns the scope; the controller usually appears
  // with it, and the timeout covers the case where it does not.
  navigator.serviceWorker.ready.then(()=>{if(vaultSwController())finish()}).catch(()=>{});
 }).finally(()=>{vaultSwControllerWait=null});
 return vaultSwControllerWait;
}
function vaultSwStreamable(item,mime){
 const size=Number(item?.plaintext_size)||0,chunkSize=Number(item?.chunk_size)||0,chunkCount=Number(item?.chunk_count)||0;
 if(!size||!chunkSize||!chunkCount)return false;
 if(size<VAULT_SW_STREAM_MIN_BYTES)return false;
 if(Math.ceil(size/chunkSize)!==chunkCount)return false;
 const base=String(mime||'').toLowerCase().split(';',1)[0];
 return base.startsWith('video/')||base.startsWith('audio/');
}
// Layout and type say whether an item *can* stream; the worker only decides
// whether it can right now. Keeping the two apart lets the caller await the
// controller instead of silently choosing the whole-file path.
async function vaultSwStreamReady(item,mime){
 if(!vaultSwStreamable(item,mime))return false;
 return !!await vaultSwControllerReady();
}
function vaultSwStreamClose(token){
 if(!token)return;
 try{vaultSwController()?.postMessage({type:'vault-stream-close',token})}catch{}
}
async function vaultSwStreamOpen(item,meta,key,mime,{signal}={}){
 const controller=vaultSwController();if(!controller)throw Error('vault-stream-unavailable');
 if(signal?.aborted)throw new DOMException('Aborted','AbortError');
 const wrapped=typeof meta.file_key==='string'&&meta.file_key
  ?await crypto.subtle.importKey('raw',await vaultDecrypt(key,b64Bytes(meta.file_key),'filekey:'+item.id),{name:'AES-GCM',length:256},false,['decrypt']):key;
 if(signal?.aborted)throw new DOMException('Aborted','AbortError');
 // A per-document counter collides when two tabs open the same vault item.
 const token='v'+crypto.randomUUID();
 await new Promise((resolve,reject)=>{
  let settled=false,timer=0;
  const cleanup=()=>{clearTimeout(timer);navigator.serviceWorker.removeEventListener('message',onMessage);signal?.removeEventListener('abort',abort)};
  const finish=error=>{if(settled)return;settled=true;cleanup();if(error){try{controller.postMessage({type:'vault-stream-close',token})}catch{}reject(error)}else resolve()};
  const abort=()=>finish(new DOMException('Aborted','AbortError'));
  const onMessage=event=>{if(event.source&&event.source!==controller)return;if(event.data?.type==='vault-stream-ready'&&event.data.token===token)finish()};
  navigator.serviceWorker.addEventListener('message',onMessage);signal?.addEventListener('abort',abort,{once:true});
  timer=setTimeout(()=>finish(Error('vault-stream-timeout')),4000);
  try{controller.postMessage({type:'vault-stream-open',token,id:item.id,key:wrapped,chunkSize:Number(item.chunk_size),chunkCount:Number(item.chunk_count),plaintextSize:Number(item.plaintext_size),mime})}catch(error){finish(error)}
 });
 return {token,url:'/__shnas_vault_stream__/'+encodeURIComponent(token)};
}
async function streamVaultRange(item,meta,{recoveryCount=0,resume=null}={}){
 const id=item.id,existing=vaultViewerStreams.get(id);stopVaultViewerStream(existing);
 const mime=vaultMimeType(meta.name,meta.type),state={id,key:vaultKey,controller:new AbortController(),doneBytes:0,cipherBytes:0,fallback:false,reader:null,media:null,swStream:true};
 vaultViewerStreams.set(id,state);
 try{
  const opened=await vaultSwStreamOpen(item,meta,state.key,mime,{signal:state.controller.signal});
  if(!vaultStreamIsCurrent(id,state)){vaultSwStreamClose(opened.token);return true}
  state.swToken=opened.token;
  const old=vaultViewerUrls.get(id);if(old)releaseVaultViewerUrl(old);
  vaultViewerUrls.set(id,{url:opened.url,swToken:opened.token,range:true,recoveryCount,resume});
  vaultViewerStreams.delete(id);renderViewer();return true;
 }catch(error){
  if(vaultViewerStreams.get(id)===state)vaultViewerStreams.delete(id);
  if(error?.name==='AbortError'||state.controller.signal.aborted)return true;
  return false;
 }
}
async function recoverVaultRangePlayer(x,host,player,record){
 const key=vaultKey;
 const current=()=>!!key&&vaultKey===key&&vaultViewerEntry?.vault_item_id===x.vault_item_id&&vaultViewerUrls.get(x.vault_item_id)===record&&host.contains(player.media);
 if(!current()||record.recovering)return;
 const fail=()=>{if(current()){host.classList.add('viewer-media-error');player.fail(t('vault.mediaFailed'))}};
 if((record.recoveryCount||0)>=1){fail();return}
 record.recovering=true;player.status(t('vault.videoPreparing'),'',0,0);
 const item=vaultMeta?.items?.find(value=>value.id===x.vault_item_id),meta=item&&vaultNames.get(item.id);
 if(!item||!meta){fail();return}
 const resume={time:Math.max(0,player.media.currentTime||0),playing:!!record.playing,muted:player.media.muted,volume:player.media.volume,rate:player.media.playbackRate};
 try{
  const ready=await vaultSwStreamReady(item,vaultMimeType(meta.name,meta.type));if(!current())return;
  if(ready&&await streamVaultRange(item,meta,{recoveryCount:1,resume}))return;
 }catch{}
 fail();
}
async function streamVaultVideo(item,meta){
 const id=item.id,existing=vaultViewerStreams.get(id);existing?.controller.abort();const state={id,key:vaultKey,controller:new AbortController(),doneBytes:0,cipherBytes:0,fallback:false,reader:null,media:null,mediaSource:null};state.onCipherProgress=(done,total)=>{if(vaultStreamIsCurrent(id,state))vaultStreamStatus(id,t('vault.videoBuffering',done,total),done,total)};vaultViewerStreams.set(id,state);const activeKey=state.key;
 try{
  const mime=vaultMimeType(meta.name,meta.type),response=await request(`/api/v2/vault/items/${encodeURIComponent(id)}`,{signal:state.controller.signal}),fileKey=await vaultItemKey(item,meta,activeKey),chunks=vaultReadEncryptedChunks(response,item,fileKey,state),first=await chunks.next();
  if(first.done){await vaultVideoBlobFallback(item,meta,state);return}
  if(!(typeof MediaSource!=='undefined'&&typeof MediaSource.isTypeSupported==='function'&&MediaSource.isTypeSupported(mime)&&vaultLikelyMseStream(mime,first.value))){
   await vaultVideoBlobFallback(item,meta,state,{response,fileKey,chunkStream:chunks,firstChunk:first.value});return
  }
  const mediaSource=new MediaSource();state.mediaSource=mediaSource;const url=URL.createObjectURL(mediaSource);state.url=url;const old=vaultViewerUrls.get(id);if(old)URL.revokeObjectURL(old.url);vaultViewerUrls.set(id,{url,mediaSource});if(vaultStreamIsCurrent(id,state))renderViewer();await vaultMediaSourceOpen(mediaSource,state.controller.signal);if(!vaultStreamIsCurrent(id,state))return;
  const sourceBuffer=mediaSource.addSourceBuffer(mime);state.sourceBuffer=sourceBuffer;await vaultAppendBuffer(sourceBuffer,first.value,state.controller.signal);vaultStreamStatus(id,t('vault.videoBuffering',state.doneBytes,Number(item.plaintext_size)||0),state.doneBytes,Number(item.plaintext_size)||0);for await(const decrypted of chunks){if(!vaultStreamIsCurrent(id,state))return;await vaultWaitForBufferRoom(state,sourceBuffer,state.controller.signal);await vaultAppendBuffer(sourceBuffer,decrypted,state.controller.signal);vaultStreamStatus(id,t('vault.videoBuffering',state.doneBytes,Number(item.plaintext_size)||0),state.doneBytes,Number(item.plaintext_size)||0)}
  if(mediaSource.readyState==='open')mediaSource.endOfStream();if(!vaultStreamIsCurrent(id,state))return;state.complete=true;vaultStreamStatus(id,t('vault.videoReady'),Number(item.plaintext_size)||0,Number(item.plaintext_size)||0);
 }catch(error){
  if(error?.name==='AbortError'||state.controller.signal.aborted)return;if(vaultStreamIsCurrent(id,state)){const old=vaultViewerUrls.get(id);if(old)URL.revokeObjectURL(old.url);vaultViewerUrls.delete(id);renderViewer();await vaultVideoBlobFallback(item,meta,state)}
 }
}
const VAULT_EXTRACT_MAX_ENTRIES=20000,VAULT_EXTRACT_MAX_BYTES=20*1024**3,VAULT_EXTRACT_MAX_RATIO=200;
function vaultZipSafeName(raw){
 const value=String(raw||'').replace(/\\/g,'/');
 if(!value||value.startsWith('/')||/^[A-Za-z]:/.test(value))throw Error('invalid-archive-member');
 const parts=value.split('/').filter(Boolean);
 if(!parts.length||parts.some(part=>part==='..'||part.startsWith('.')))throw Error('invalid-archive-member');
 return parts.join('/');
}
function vaultZipText(bytes){return vaultDecoder.decode(bytes)}
async function readVaultZipEntries(blob){
 const tailLength=Math.min(blob.size,65557),tail=new Uint8Array(await blob.slice(blob.size-tailLength).arrayBuffer());let end=-1;
 for(let index=tail.length-22;index>=0;index--)if(new DataView(tail.buffer,index,4).getUint32(0,true)===0x06054b50){end=index;break}
 if(end<0)throw Error('invalid-archive');
 const footer=new DataView(tail.buffer,end),disk=footer.getUint16(4,true),centralDisk=footer.getUint16(6,true),entriesDisk=footer.getUint16(8,true),entriesTotal=footer.getUint16(10,true),centralSize=footer.getUint32(12,true),centralOffset=footer.getUint32(16,true);
 if(disk!==0||centralDisk!==0||entriesDisk!==entriesTotal||entriesTotal===0xffff||centralSize===0xffffffff||centralOffset===0xffffffff)throw Error('unsupported-archive');
 if(centralOffset+centralSize>blob.size)throw Error('invalid-archive');
 const central=new Uint8Array(await blob.slice(centralOffset,centralOffset+centralSize).arrayBuffer()),entries=[];let offset=0,totalBytes=0,compressedBytes=0;
 for(let index=0;index<entriesTotal;index++){
  if(offset+46>central.length||new DataView(central.buffer,offset,4).getUint32(0,true)!==0x02014b50)throw Error('invalid-archive');
  const view=new DataView(central.buffer,offset),flags=view.getUint16(8,true),method=view.getUint16(10,true),compressedSize=view.getUint32(20,true),size=view.getUint32(24,true),nameLength=view.getUint16(28,true),extraLength=view.getUint16(30,true),commentLength=view.getUint16(32,true),localOffset=view.getUint32(42,true),endOffset=offset+46+nameLength+extraLength+commentLength;
  if(endOffset>central.length||compressedSize===0xffffffff||size===0xffffffff||localOffset===0xffffffff)throw Error('unsupported-archive');
  const rawName=central.subarray(offset+46,offset+46+nameLength),decodedName=vaultZipText(rawName),directory=decodedName.endsWith('/')||decodedName.endsWith('\\'),name=vaultZipSafeName(decodedName);
  if(flags&1)throw Error('archive-encrypted');
  if(method!==0&&method!==8)throw Error('unsupported-archive');
  if(!directory){totalBytes+=size;compressedBytes+=compressedSize;entries.push({name,method,compressedSize,size,localOffset})}
  offset=endOffset;
  if(entries.length>VAULT_EXTRACT_MAX_ENTRIES||totalBytes>VAULT_EXTRACT_MAX_BYTES)throw Error(entries.length>VAULT_EXTRACT_MAX_ENTRIES?'archive-too-many-entries':'archive-too-large');
 }
 if(compressedBytes&&totalBytes>64*1024*1024&&totalBytes/compressedBytes>VAULT_EXTRACT_MAX_RATIO)throw Error('archive-ratio-suspicious');
 return {entries,totalBytes};
}
async function readVaultZipEntry(blob,entry){
 const headerBytes=new Uint8Array(await blob.slice(entry.localOffset,entry.localOffset+30).arrayBuffer());
 if(headerBytes.length!==30||new DataView(headerBytes.buffer).getUint32(0,true)!==0x04034b50)throw Error('invalid-archive');
 const header=new DataView(headerBytes.buffer),nameLength=header.getUint16(26,true),extraLength=header.getUint16(28,true),dataStart=entry.localOffset+30+nameLength+extraLength;
 if(dataStart+entry.compressedSize>blob.size)throw Error('invalid-archive');
 const compressed=blob.slice(dataStart,dataStart+entry.compressedSize);
 if(entry.method===0){if(compressed.size!==entry.size)throw Error('archive-member-size-mismatch');return compressed}
 if(typeof DecompressionStream!=='function')throw Error('vault-extract-unsupported-browser');
 const stream=compressed.stream().pipeThrough(new DecompressionStream('deflate-raw')),plain=await new Response(stream).blob();
 if(plain.size!==entry.size)throw Error('archive-member-size-mismatch');
 return plain;
}
function vaultArchiveError(error){
 const code=String(error?.message||'invalid-archive');if(code==='vault-locked')return t('vault.lockedToast');
 const key=code==='vault-extract-unsupported-browser'?'vault.extractUnsupported':'error.'+code,result=t(key);
 return result===key?t('error.invalid-archive'):result;
}
async function extractVaultArchive(item,entry){
 if(!item||!vaultKey)return;
 closeRowMenu();toast(t('extract.running'));
 try{
  const activeKey=vaultKey,meta=vaultNames.get(item.id)||await vaultItemMetadata(item);if(vaultKey!==activeKey)throw Error('vault-locked');
  const archive=(await readVaultPlainFile(item,meta)).blob,parsed=await readVaultZipEntries(archive);
  if(!parsed.entries.length){toast(t('preview.archiveEmpty'),true);return}
  const archiveBase=(meta.name||entry.name||'archive').split(/[\\/]/).pop().replace(/\.zip$/i,'')||'archive',files=[];
  for(const zipEntry of parsed.entries){
   if(vaultKey!==activeKey)throw Error('vault-locked');
   const content=await readVaultZipEntry(archive,zipEntry),relative=`${archiveBase}/${zipEntry.name}`,parts=relative.split('/'),file=new File([content],parts[parts.length-1],{type:vaultMimeType(relative,'')});
   Object.defineProperty(file,'vaultName',{value:relative,configurable:true});files.push(file);
  }
  await uploadVaultFiles(files);toast(t('extract.done',files.length));await refreshVault();
 }catch(error){toast(vaultArchiveError(error),true)}
}
async function vaultStreamThumbnail(item,meta,key,signal){
 const mime=vaultMimeType(meta.name,meta.type);if(!mime.startsWith('video/')||signal?.aborted)return null;
 let opened=null,video=null;
 try{
  const fileKey=await vaultItemKey(item,meta,key);
  opened=await vaultSwStreamOpen(item,meta,key,mime,{signal});
  if(signal?.aborted)return null;
  video=document.createElement('video');video.preload='auto';video.muted=true;video.playsInline=true;video.src=opened.url;
  await vaultThumbnailFrame(video,signal);
  if(signal?.aborted)return null;
  const width=video.videoWidth,height=video.videoHeight;if(!width||!height)return null;
  const scale=Math.min(1,VAULT_THUMB_EDGE/width,VAULT_THUMB_EDGE/height),canvas=document.createElement('canvas');
  canvas.width=Math.max(1,Math.round(width*scale));canvas.height=Math.max(1,Math.round(height*scale));
  const context=canvas.getContext('2d',{alpha:false});if(!context)return null;
  context.drawImage(video,0,0,canvas.width,canvas.height);
  const blob=await new Promise(resolve=>canvas.toBlob(resolve,'image/jpeg',.82));return blob?{blob,fileKey}:null;
 }catch{return null}
 finally{if(video){try{video.pause();video.removeAttribute('src');video.load()}catch{}}if(opened)vaultSwStreamClose(opened.token)}
}
function backfillVaultThumbnail(item,meta,{repair=false}={}){
 const vaultId=item?.vault_id||vaultMeta?.id,size=Math.max(0,Number(item?.plaintext_size)||0);
 if(!vaultId||!vaultKey||(!repair&&item.thumbnail)||!vaultThumbnailCanRetry(item,meta)||vaultUploadPending(vaultId)||vaultPlaybackBusy())return Promise.resolve(false);
 const existing=vaultThumbnailBackfills.get(item.id);if(existing&&!existing.controller.signal.aborted)return existing.promise;
 const activeKey=vaultKey,prior=vaultThumbnailRetries.get(item.id),attempt={key:activeKey,count:prior?.key===activeKey?prior.count+1:1,nextAt:0};
 vaultThumbnailRetries.set(item.id,attempt);
 const controller=new AbortController(),entry={vaultId,controller,promise:null};
 const current=()=>!controller.signal.aborted&&vaultKey===activeKey&&vaultMeta?.id===vaultId;
 entry.promise=(async()=>{try{
  const mime=vaultMimeType(meta.name,meta.type),streamable=await vaultSwStreamReady(item,mime);
  if(!current())return false;
  if(size>VAULT_THUMBNAIL_BACKFILL_MAX&&!streamable)return false;
  // The durable claim is not a permanent failure flag. Old interrupted claims
  // may retry three times per unlock, only while their row is visible.
  if(!repair&&!item.thumbnail_attempted)await claimVaultThumbnail(item,controller.signal);
  if(!current())return false;
  let fileKey,thumbnail;
  if(streamable&&mime.startsWith('video/')){
   const framed=await vaultStreamThumbnail(item,meta,activeKey,controller.signal);
   if(!framed)return false;fileKey=framed.fileKey;thumbnail=framed.blob;
  }else{
   const data=await readVaultPlainFile(item,meta,activeKey,{signal:controller.signal});if(!current())return false;
   fileKey=data.fileKey;
   thumbnail=await createVaultThumbnail(new File([data.blob],meta.name||'secure-file',{type:mime}),{signal:controller.signal});
  }
  if(!thumbnail||!current()||vaultUploadPending(vaultId))return false;
  const payload=await vaultEncrypt(fileKey,new Uint8Array(await thumbnail.arrayBuffer()),`thumb:${item.id}`);
  if(!current())return false;
  await request(`/api/v2/vault/items/${encodeURIComponent(item.id)}/thumbnail`,{method:'PUT',body:payload,signal:controller.signal,headers:{'Content-Type':'application/octet-stream'}});
  if(!current())return false;
  item.thumbnail=true;item.thumbnail_attempted=true;
  const url=URL.createObjectURL(thumbnail),old=vaultThumbnailUrls.get(item.id);if(old)URL.revokeObjectURL(old);
  vaultThumbnailUrls.set(item.id,url);vaultThumbnailRepairCandidates.delete(item.id);mountVaultThumbnail(item.id,url);return true;
 }catch{return false}finally{
  if(vaultThumbnailRetries.get(item.id)===attempt){if(controller.signal.aborted)attempt.count=Math.max(0,attempt.count-1);attempt.nextAt=Date.now()+(controller.signal.aborted?250:attempt.count*5000)}
  if(vaultThumbnailBackfills.get(item.id)===entry)vaultThumbnailBackfills.delete(item.id);
 }})();
 vaultThumbnailBackfills.set(item.id,entry);return entry.promise;
}
async function downloadVaultItem(item,{key=vaultKey,silent=false}={}){
 if(!item||!key)return false;
 try{
  const meta=await vaultItemMetadata(item,key),data=await readVaultPlainFile(item,meta,key);await shnasSaveFile(data.blob,meta.name||'secure-file');await new Promise(resolve=>setTimeout(resolve,350));return true;
 }catch(error){if(!silent)toast(error.message,true);return false}
}
function requestVaultKey(folder){
 return new Promise(resolve=>{
  if(!folder){resolve(null);return}
  modal(`<h2 id="modalTitle">${esc(t('vault.unlock'))}</h2><p class="muted">${esc(t('vault.passphraseHint'))}</p><form id="vaultOperationUnlockForm" class="form"><label>${esc(t('vault.passphrase'))}<input name="passphrase" type="password" autocomplete="current-password" required autofocus></label><p id="vaultOperationUnlockStatus" class="error" role="alert"></p><div class="modal-actions"><button type="button" id="vaultOperationUnlockCancel">${esc(t('action.cancel'))}</button><button class="lime" type="submit">${esc(t('vault.unlockAction'))}</button></div></form>`);
  const dialog=$('#modal'),form=$('#vaultOperationUnlockForm'),status=$('#vaultOperationUnlockStatus'),input=form?.elements.passphrase;let settled=false;
  const finish=value=>{if(settled)return;settled=true;dialog.removeEventListener('close',onClose);if(dialog.open)dialog.close();resolve(value)};
  const onClose=()=>finish(null);dialog.addEventListener('close',onClose);$('#vaultOperationUnlockCancel').onclick=()=>finish(null);
  form.onsubmit=async event=>{event.preventDefault();const submit=form.querySelector('button[type="submit"]');submit.disabled=true;try{finish(await unlockVaultKey(folder,input.value))}catch{status.textContent=t('vault.wrongPassphrase');submit.disabled=false;input.select()}};
  input.focus();
 });
}
function vaultArchiveOutputName(raw,fallback='secure-file'){
 const parts=String(raw||'').replace(/\\/g,'/').split('/').filter(part=>part&&part!=='.'&&part!=='..');
 return parts.length?parts.join('/'):fallback;
}
let vaultCrcTable=null;
function vaultCrc32(bytes){
 if(!vaultCrcTable){vaultCrcTable=new Uint32Array(256);for(let index=0;index<256;index++){let value=index;for(let bit=0;bit<8;bit++)value=value&1?0xedb88320^(value>>>1):value>>>1;vaultCrcTable[index]=value>>>0}}
 let crc=0xffffffff;for(const byte of bytes)crc=vaultCrcTable[(crc^byte)&255]^(crc>>>8);return (crc^0xffffffff)>>>0;
}
function vaultZipHeader(central,nameLength,crc,size,offset=0){
 const bytes=new Uint8Array(central?46:30),view=new DataView(bytes.buffer);view.setUint32(0,central?0x02014b50:0x04034b50,true);
 if(central){view.setUint16(4,20,true);view.setUint16(6,20,true);view.setUint16(8,0x800,true);view.setUint16(10,0,true);view.setUint32(16,crc,true);view.setUint32(20,size,true);view.setUint32(24,size,true);view.setUint16(28,nameLength,true);view.setUint32(42,offset,true)}
 else{view.setUint16(4,20,true);view.setUint16(6,0x800,true);view.setUint16(8,0,true);view.setUint32(14,crc,true);view.setUint32(18,size,true);view.setUint32(22,size,true);view.setUint16(26,nameLength,true)}
 return bytes;
}
async function createVaultStoredZip(entries){
 const local=[],central=[];let offset=0;
 for(const entry of entries){const name=vaultEncoder.encode(entry.name),bytes=new Uint8Array(await entry.blob.arrayBuffer()),size=bytes.byteLength;if(size>0xffffffff||offset>0xffffffff)throw Error('vault-download-too-large');const crc=vaultCrc32(bytes);local.push(vaultZipHeader(false,name.length,crc,size),name,bytes);central.push(vaultZipHeader(true,name.length,crc,size,offset),name);offset+=30+name.length+size}
 const centralSize=central.reduce((sum,part)=>sum+part.byteLength,0);if(offset>0xffffffff||centralSize>0xffffffff)throw Error('vault-download-too-large');const footer=new Uint8Array(22),view=new DataView(footer.buffer);view.setUint32(0,0x06054b50,true);view.setUint16(8,entries.length,true);view.setUint16(10,entries.length,true);view.setUint32(12,centralSize,true);view.setUint32(16,offset,true);return new Blob([...local,...central,footer],{type:'application/zip'});
}
const VAULT_DOWNLOAD_ARCHIVE_MAX=1024*1024*1024;
async function downloadVaultFolder(folder,key=vaultKey){
 if(!folder||!key)return false;
 const activeKey=key,entries=[],used=new Map();let total=0;
 try{
  for(const item of folder.items||[]){
   if(key!==activeKey)throw Error('vault-locked');
   const meta=await vaultItemMetadata(item,key),data=await readVaultPlainFile(item,meta,key);total+=data.blob.size;
   if(total>VAULT_DOWNLOAD_ARCHIVE_MAX)throw Error('vault-download-too-large');
   const base=vaultArchiveOutputName(meta.name,`secure-${item.id}`),count=used.get(base)||0;used.set(base,count+1);const dot=base.lastIndexOf('.'),name=count?`${dot>0?base.slice(0,dot):base} (${count})${dot>0?base.slice(dot):''}`:base;entries.push({name,blob:data.blob});
  }
  if(!entries.length)return false;
  await shnasSaveFile(await createVaultStoredZip(entries),`${vaultArchiveOutputName(folder.name,'secure-folder')}.zip`);return true;
 }catch(error){if(error.message==='vault-download-too-large')toast(t('vault.downloadFolderTooLarge'),true);else toast(error.message,true);return false}
}
async function deleteVaultItem(item){
 if(!item||!vaultKey||!await confirmAction(t('vault.confirmDelete',vaultNames.get(item.id)?.name||t('label.unknown'))))return;
 const row=$$('.vault-file-row').find(node=>node.dataset.vaultId===item.id),button=row?.querySelector('[data-vault-delete]');
 if(row){row.dataset.state='deleting';row.setAttribute('aria-busy','true')}
 if(button){button.disabled=true;button.textContent=t('vault.deleting')}
 setVaultStatus(t('vault.deleting'));
 try{
  await request(`/api/v2/vault/items/${encodeURIComponent(item.id)}`,{method:'DELETE'});
  vaultNames.delete(item.id);
  const thumbnailUrl=vaultThumbnailUrls.get(item.id);if(thumbnailUrl)URL.revokeObjectURL(thumbnailUrl);vaultThumbnailUrls.delete(item.id);vaultThumbnailLoads.delete(item.id);
  if(vaultMeta?.items)vaultMeta.items=vaultMeta.items.filter(value=>value.id!==item.id);
  selected.delete(vaultItemPath(item.vault_id||vaultMeta?.id,item.id));
  const listEntry=items.find(value=>value.encrypted_vault_item&&value.vault_item_id===item.id);
  if(listEntry)applyLocalDelete(listEntry);else if($('#modal').open&&vaultKey)renderVaultModal();
  toast(t('vault.itemDeleted'));
  void refreshVault().catch(()=>{});
  void loadQuota();
 }catch(error){
  if(row){delete row.dataset.state;row.removeAttribute('aria-busy')}
  if(button){button.disabled=false;button.textContent=t('vault.delete')}
  setVaultStatus(error.message,true);toast(error.message,true)
 }
}
let vaultThumbnailUrls=new Map();
let vaultThumbnailLoads=new Map();
let vaultThumbnailRepairCandidates=new Set(),vaultThumbnailRepairAttempted=new Set();
const VAULT_THUMBNAIL_FETCH_PARALLEL=8,VAULT_THUMBNAIL_BACKFILL_PARALLEL=2,VAULT_THUMBNAIL_BACKFILL_MAX=64*1024*1024;
let vaultThumbnailBackfills=new Map();
let vaultGalleryUrls=new Map();
function stopVaultViewerStream(stream){if(!stream)return;stream.controller?.abort();if(stream.swToken)vaultSwStreamClose(stream.swToken);try{const cancelled=stream.reader?.cancel?.();cancelled?.catch?.(()=>{})}catch{}}
function releaseVaultViewerUrl(entry){if(!entry)return;if(entry.swToken){vaultSwStreamClose(entry.swToken);return}URL.revokeObjectURL(entry.url)}
function clearVaultViewerUrls(){for(const stream of vaultViewerStreams.values())stopVaultViewerStream(stream);vaultViewerStreams.clear();for(const entry of vaultViewerUrls.values())releaseVaultViewerUrl(entry);vaultViewerUrls.clear();vaultViewerEntry=null}
function cancelVaultViewerStreamsExcept(keep=''){for(const [id,entry] of vaultViewerUrls){if(id!==keep){releaseVaultViewerUrl(entry);vaultViewerUrls.delete(id)}}for(const [id,state] of vaultViewerStreams){if(id===keep)continue;stopVaultViewerStream(state);vaultViewerStreams.delete(id);const entry=vaultViewerUrls.get(id);if(entry){releaseVaultViewerUrl(entry);vaultViewerUrls.delete(id)}}}
function clearVaultGalleryVirtualizer(){
 const state=vaultGalleryVirtualState;
 if(state?.frame){clearTimeout(state.frame);state.frame=0}
 if(state?.scrollHandler){window.removeEventListener('scroll',state.scrollHandler);$('#mainContent')?.removeEventListener('scroll',state.scrollHandler);window.removeEventListener('resize',state.scrollHandler);window.visualViewport?.removeEventListener('scroll',state.scrollHandler)}
 if(state?.visibilityHandler)document.removeEventListener('visibilitychange',state.visibilityHandler);
 vaultGalleryVirtualState=null;vaultGalleryVirtualToken++;
}
function clearVaultGalleryUrls(){clearVaultGalleryVirtualizer();for(const url of vaultGalleryUrls.values())URL.revokeObjectURL(url);vaultGalleryUrls.clear()}
function secureFileRowHeight(){
 const measured=$('#fileList>.file-row')?.getBoundingClientRect().height;if(measured&&measured>=44)return Math.ceil(measured);
 const root=document.documentElement,mobile=matchMedia('(max-width:768px)').matches,density=root.dataset.density||'cozy';
 return mobile?({compact:48,cozy:60,roomy:80}[density]||60):({compact:48,cozy:62,roomy:96}[density]||62);
}
function secureFileVirtualWindow(token,force=false){
 if(document.body.classList.contains('viewer-open'))return;
 if(token!==fileRenderToken||!secureFileVirtualMode())return;
 const host=$('#fileList');if(!host)return;
 host.classList.add('file-list-virtual');
 const total=fileRenderRows.length,rowHeight=secureFileRowHeight(),metrics=window.ShNASBrowsePosition.metrics(host);
 const {viewportHeight,viewportTop}=metrics,overscan=Math.max(6,Math.ceil(viewportHeight/rowHeight));
 let start=Math.max(0,Math.floor(viewportTop/rowHeight)-overscan),end=Math.min(total,Math.ceil((viewportTop+viewportHeight)/rowHeight)+overscan);
 if(total&&!end)end=Math.min(total,Math.max(1,start+1));
 const sameRange=fileVirtualToken===token&&fileVirtualRange.start===start&&fileVirtualRange.end===end&&fileVirtualRange.total===total;
 if(!force&&sameRange)return;
 if(draggedVaultPaths.length)return;
 // Rows already on screen are reused by path. A secure folder republishes its
 // listing while encrypted names are still being decrypted, and a freshly
 // discovered item sorts into the middle of the list, so comparing positions
 // was not enough: a plain rebuild threw away rows the user was already
 // reading and dropped the thumbnails decrypted for them. Matching on row
 // identity keeps every surviving row, and its picture, untouched.
 const spacers=host.querySelectorAll(':scope>.file-virtual-spacer');
 const wanted=fileRenderRows.slice(start,end);
 if(fileVirtualToken===token&&spacers.length===2){
  const existing=new Map();
  for(const node of host.querySelectorAll(':scope>.file-row'))if(!existing.has(node.dataset.path))existing.set(node.dataset.path,node);
  const missing=wanted.filter(row=>!existing.has(row.path));
  let fresh=[];
  if(missing.length){
   const template=document.createElement('template');template.innerHTML=missing.map(fileRowHtml).join('');
   fresh=[...template.content.querySelectorAll('.file-row')];
   for(const node of fresh)existing.set(node.dataset.path,node);
  }
  const ordered=wanted.map(row=>existing.get(row.path));
  if(ordered.every(Boolean)){
   clearFileRenderObserver();host.querySelector('.file-render-sentinel')?.remove();
   spacers[0].style.height=`${start*rowHeight}px`;
   spacers[1].style.height=`${Math.max(0,total-end)*rowHeight}px`;
   host.replaceChildren(spacers[0],...ordered,spacers[1]);
   fileVirtualRange={start,end,total};fileRenderCount=total;
   if(fresh.length){bindFileRows(fresh);loadThumbnails()}
   syncSelectionUi();remountVaultThumbnails();loadVaultListThumbnails();
   armFileRenderSentinel(token);
   return;
  }
 }
 clearFileRenderObserver();host.querySelector('.file-render-sentinel')?.remove();
 const fragment=document.createDocumentFragment(),top=document.createElement('div'),bottom=document.createElement('div');
 top.className='file-virtual-spacer';top.setAttribute('aria-hidden','true');top.style.height=`${start*rowHeight}px`;
 bottom.className='file-virtual-spacer';bottom.setAttribute('aria-hidden','true');bottom.style.height=`${Math.max(0,total-end)*rowHeight}px`;
 fragment.append(top);
 if(wanted.length){const template=document.createElement('template');template.innerHTML=wanted.map(fileRowHtml).join('');fragment.append(template.content)}
 fragment.append(bottom);host.replaceChildren(fragment);
 fileVirtualRange={start,end,total};fileVirtualToken=token;fileRenderCount=total;
 const nodes=[...host.querySelectorAll('.file-row')];bindFileRows(nodes);syncSelectionUi();remountVaultThumbnails();loadThumbnails();loadVaultListThumbnails();
 armFileRenderSentinel(token);
 if(!fileVirtualScrollHandler){
  const schedule=()=>{
   if(fileVirtualScrollFrame||fileVirtualToken!==token)return;
   // A backgrounded Android WebView may throttle requestAnimationFrame until
   // the page is visible again. A short timer must still release the scroll
   // range so the next visible frame cannot remain stuck on the old window.
   fileVirtualScrollFrame=setTimeout(()=>{fileVirtualScrollFrame=0;secureFileVirtualWindow(token)},16);
  };
  fileVirtualScrollHandler=schedule;fileVirtualToken=token;
  window.addEventListener('scroll',schedule,{passive:true});$('#mainContent')?.addEventListener('scroll',schedule,{passive:true});window.addEventListener('resize',schedule,{passive:true});window.visualViewport?.addEventListener('scroll',schedule,{passive:true});
  const wake=()=>{if(document.visibilityState!=='visible')return;if(fileVirtualScrollFrame){clearTimeout(fileVirtualScrollFrame);fileVirtualScrollFrame=0}secureFileVirtualWindow(token,true)};
  fileVirtualVisibilityHandler=wake;document.addEventListener('visibilitychange',wake);
 }
}
function vaultGalleryMetrics(host){
 const style=getComputedStyle(host),paddingLeft=Number.parseFloat(style.paddingLeft)||0,paddingRight=Number.parseFloat(style.paddingRight)||0;
 const width=Math.max(1,host.clientWidth-paddingLeft-paddingRight),gap=Math.max(0,Number.parseFloat(style.columnGap||style.gap)||6),narrow=matchMedia('(max-width:600px)').matches;
 const columns=narrow&&width>=240?2:Math.max(1,Math.floor((width+gap)/(240+gap))),cardWidth=Math.max(1,(width-gap*(columns-1))/columns),cardHeight=Math.ceil(cardWidth);
 return {width,gap,columns,cardWidth,cardHeight,rowHeight:cardHeight+gap,paddingTop:Number.parseFloat(style.paddingTop)||0};
}
function vaultGalleryCardHtml(entry){
 if(entry.encrypted_vault_folder)return `<button class="media-card media-folder" data-folder-path="${esc(entry.path)}" aria-label="${esc(t('item.open',entry.name))}"><svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-folder"></use></svg><span>${esc(entry.name)}</span></button>`;
 return `<button class="media-card" draggable="true" data-vault-gallery="${esc(entry.vault_item_id)}" aria-label="${esc(t('item.open',entry.name))}"><span class="media-loading" data-vault-gallery-thumb="${esc(entry.vault_item_id)}" role="status" aria-label="${esc(t('gallery.preparing'))}"></span></button>`;
}
function renderVaultGalleryWindow(state,force=false){
 if(document.body.classList.contains('viewer-open'))return;
 const host=$('#fileList');if(!host||vaultGalleryVirtualState!==state||!gallery||draggedVaultPaths.length)return;
 const total=state.rows.length;if(!total){host.replaceChildren();if(secureBrowseScanPending())requestVaultBrowseMore();return}
 const metrics=vaultGalleryMetrics(host),totalRows=Math.ceil(total/metrics.columns),viewport=window.ShNASBrowsePosition.metrics(host);
 const viewportTop=Math.max(0,viewport.viewportTop-metrics.paddingTop),viewportHeight=viewport.viewportHeight;
 const overscan=Math.max(2,Math.ceil(viewportHeight/metrics.rowHeight)+2),startRow=Math.max(0,Math.floor(viewportTop/metrics.rowHeight)-overscan),endRow=Math.min(totalRows,Math.ceil((viewportTop+viewportHeight)/metrics.rowHeight)+overscan);
 const start=Math.min(total,startRow*metrics.columns),end=Math.min(total,Math.max(start+1,endRow*metrics.columns));
 const same=!force&&state.range?.start===start&&state.range?.end===end&&state.range?.total===total&&state.range?.columns===metrics.columns&&state.range?.width===metrics.width;
 if(same)return;
 const track=document.createElement('div');track.className='media-gallery-track';track.style.height=`${Math.max(0,totalRows*metrics.rowHeight-metrics.gap)}px`;
 const fragment=document.createDocumentFragment(),template=document.createElement('template');template.innerHTML=state.rows.slice(start,end).map(vaultGalleryCardHtml).join('');
 const cards=[...template.content.querySelectorAll('.media-card')];cards.forEach((card,index)=>{
  const absolute=start+index,row=Math.floor(absolute/metrics.columns),column=absolute%metrics.columns;
  card.style.left=`${Math.round(column*(metrics.cardWidth+metrics.gap))}px`;card.style.top=`${Math.round(row*metrics.rowHeight)}px`;card.style.width=`${Math.floor(metrics.cardWidth)}px`;card.style.height=`${metrics.cardHeight}px`;
  const entry=state.rows[absolute];card.onclick=()=>openItem(entry);shnasItemMenu.set(card,entry);bindVaultRowDrag(card,entry);fragment.append(card);
 });
 track.append(fragment);host.classList.add('media-gallery-virtual');host.replaceChildren(track);
 // Every card in the window was just built from markup, so any thumbnail this
 // session already decrypted has to be put back. Without this the new nodes
 // keep their "preparing" placeholder forever, because the observer below
 // treats a cached item as done and never schedules it again.
 remountVaultThumbnails();
 state.range={start,end,total,columns:metrics.columns,width:metrics.width};
 const jobs=state.rows.slice(start,end).map(entry=>({entry,item:state.itemMap.get(entry.vault_item_id),meta:vaultNames.get(entry.vault_item_id)})).filter(value=>value.item&&value.meta&&
  (value.item.thumbnail||vaultThumbnailCanRetry(value.item,value.meta)));
 observeVaultThumbnailJobs(jobs.map(value=>({item:value.item,meta:value.meta})),{root:null,allowBackfill:!vaultUploadPending(state.activeVaultId),activeKey:state.activeKey,activeVaultId:state.activeVaultId,onLoaded:job=>{
  if(sessionGeneration!==state.generation||vaultKey!==state.activeKey||!gallery)return;
  const hostNode=[...host.querySelectorAll('[data-vault-gallery-thumb]')].find(node=>node.dataset.vaultGalleryThumb===job.item.id);
  if(!hostNode)return;
  if(!job.loaded&&hostNode.tagName!=='IMG'){hostNode.className='media-error';hostNode.textContent=t('gallery.previewFailed')}
 }});
 if(end>=total&&secureBrowseScanPending())requestVaultBrowseMore();
 if(!state.scrollHandler){
  const schedule=()=>{if(state.frame||vaultGalleryVirtualState!==state)return;state.frame=setTimeout(()=>{state.frame=0;renderVaultGalleryWindow(state)},16)};
  state.scrollHandler=schedule;window.addEventListener('scroll',schedule,{passive:true});$('#mainContent')?.addEventListener('scroll',schedule,{passive:true});window.addEventListener('resize',schedule,{passive:true});window.visualViewport?.addEventListener('scroll',schedule,{passive:true});
  const wake=()=>{if(document.visibilityState!=='visible'||vaultGalleryVirtualState!==state)return;if(state.frame){clearTimeout(state.frame);state.frame=0}renderVaultGalleryWindow(state,true)};
  state.visibilityHandler=wake;document.addEventListener('visibilitychange',wake);
 }
}
async function loadVaultGallery(){
 // The same folders and order as the list, like the gallery of ordinary folders.
 const generation=sessionGeneration,activeKey=vaultKey,rows=sortedItems().filter(entry=>entry.encrypted_vault_folder||entry.encrypted_vault_item&&['image','video'].includes(mediaKind(entry)));
 clearFileRenderObserver();clearFileVirtualizer();mediaGalleryObserver?.disconnect();mediaGalleryObserver=null;
 clearVaultGalleryUrls();$('#count').textContent=t('gallery.count',rows.filter(entry=>!entry.encrypted_vault_folder).length);$('#empty').classList.toggle('hidden',!!items.length||secureBrowseScanPending());$('#fileList').className='file-list media-gallery';
 const state={generation,activeKey,activeVaultId:vaultMeta?.id||'',rows,itemMap:new Map((vaultMeta?.items||[]).map(item=>[item.id,item])),range:null,scrollHandler:null,visibilityHandler:null,frame:0};vaultGalleryVirtualState=state;renderVaultGalleryWindow(state,true);
}
async function vaultBrowseItems(folder,subpath='',onRows=null,onProgress=null){
 cancelVaultBrowse();
 const activeKey=vaultKey;
 // The encrypted metadata index can be large. Let the first viewport scan run
 // immediately and restore the cache in parallel; restored names are reused by
 // the workers below as soon as they become available.
 const cacheRestore=vaultMetadataRestorePending;
 if(cacheRestore&&!vaultMetadataCacheRecords.size){
  // A short warm-up avoids decrypting the same first-page names individually
  // when a local encrypted index is already available, while still guaranteeing
  // that a slow/large cache can never block the first viewport indefinitely.
  await Promise.race([cacheRestore,new Promise(resolve=>setTimeout(resolve,50))]);
 }
 if(vaultKey!==activeKey)return [];
 const activeVaultId=folder?.id,prefix=vaultLogicalPath(subpath),prefixParts=prefix?prefix.split('/'):[],directories=new Map(),rows=[];
 const source=[],sourceIds=new Set();let sourceCursor=0,scanned=0,lastProgress=0,lastProgressAt=0,lastEmit=0,pendingEmit=0,hasEmitted=false,pageLoad=null;
 const rowHeight=matchMedia('(max-width:768px)').matches?62:54;
 const firstPaintTarget=Math.max(8,Math.min(16,Math.ceil((window.innerHeight||720)/rowHeight)+2));
 const browseBatchSize=()=>Math.max(16,Math.min(64,Math.ceil((window.innerHeight||720)/rowHeight)+8));
 const firstPaintScanLimit=firstPaintTarget+8,firstPaintAt=performance.now();
 // Resolve the complete encrypted index after unlock. The previous viewport
 // gate resumed only when a bottom sentinel became visible, so the list grew
 // underneath an active scroll and appeared to jump back. A bounded worker pool
 // still limits crypto work, but scrolling is no longer a data-loading trigger.
 let paused=false,cancelled=false,gatePromise=null,gateResolve=null,pauseAt=Number.POSITIVE_INFINITY;
 const demand={activeVaultId,subpath,paused:false,requestMore:()=>{
  if(cancelled||!paused)return false;
  pauseAt=Math.max(firstPaintTarget,directRowCount()+browseBatchSize());paused=false;demand.paused=false;
  const resolve=gateResolve;gateResolve=null;gatePromise=null;resolve?.();return true;
 },complete:()=>{
  if(cancelled)return false;
  pauseAt=Number.POSITIVE_INFINITY;
  if(paused){paused=false;demand.paused=false;const resolve=gateResolve;gateResolve=null;gatePromise=null;resolve?.()}
  return true;
 },cancel:()=>{
  cancelled=true;paused=false;demand.paused=false;
  const resolve=gateResolve;gateResolve=null;gatePromise=null;resolve?.();
 }};
 vaultBrowseDemand=demand;
 const addSourceItems=items=>{for(const item of items||[]){if(!item?.id||sourceIds.has(item.id))continue;sourceIds.add(item.id);source.push(item)}};
 addSourceItems(folder?.items||[]);
 const pageState=vaultPageStates.get(activeVaultId);let nextCursor=pageState?.nextCursor||'';const totalItems=Math.max(Number(folder?.item_count)||0,source.length);
 const loadNextPage=async()=>{
  if(!nextCursor)return false;
  if(!pageLoad){const cursor=nextCursor;pageLoad=(async()=>{const page=await fetchVaultListingPage(activeVaultId,cursor,VAULT_PAGE_LIMIT);if(vaultKey!==activeKey||vaultFolderId()!==activeVaultId)return false;addSourceItems(page.folder.items);nextCursor=String(page.data.next_cursor||'');const state=vaultPageStates.get(activeVaultId);if(state){state.nextCursor=nextCursor;state.total=Number(page.data.item_count)||state.total;state.loaded=source.length}folder.items=source.slice();folder.item_count=Number(page.data.item_count)||folder.item_count;return source.length>0})().finally(()=>{pageLoad=null})}
  return pageLoad;
 };
 let scannedTotal=Math.max(totalItems,source.length);
 const directRowCount=()=>directories.size+rows.length;
 const pauseScan=()=>{
  if(paused||cancelled)return;
  paused=true;demand.paused=true;gatePromise=new Promise(resolve=>{gateResolve=resolve});
  // Persist the metadata already decrypted for the first viewport. The cache
  // is itself encrypted with the vault key, so a later visit can reuse this
  // work without exposing filenames to localStorage. A partial record is
  // deliberately allowed; the server page fingerprint still decides whether
  // each cached item is usable.
  scheduleVaultMetadataCacheSave(folder,activeKey,false);
  emit(true);
 };
 const waitForDemand=async()=>{
  while(paused&&!cancelled){const pending=gatePromise;if(pending)await pending;else await Promise.resolve()}
 };
 const reportProgress=(force=false)=>{if(!onProgress)return;const now=performance.now();if(!force&&scanned<scannedTotal&&scanned-lastProgress<24&&now-lastProgressAt<100)return;lastProgress=scanned;lastProgressAt=now;onProgress(scanned,scannedTotal)};
 const snapshot=()=>[...directories.values(),...rows];
 const emit=(force=false)=>{
  if(!onRows||!pendingEmit&&!force)return;
  const now=performance.now();
  // Metadata is encrypted, so the browser must inspect items to discover the
  // current folder. Stop after a viewport-sized batch instead of eagerly
  // decrypting every page; the file-list sentinel resumes this scan on demand.
  if(!force&&!hasEmitted&&(pendingEmit<firstPaintTarget&&scanned<firstPaintScanLimit&&now-firstPaintAt<150))return;
  if(!force&&hasEmitted&&pendingEmit<96&&now-lastEmit<120)return;
  pendingEmit=0;lastEmit=now;hasEmitted=true;onRows(snapshot());
 };
 const add=(item,meta)=>{
  const logical=vaultLogicalPath(meta?.name||t('label.unknown')),parts=logical?logical.split('/'):[],modified=vaultTimestamp(meta?.modified||item.modified||item.created),samePrefix=prefixParts.every((part,index)=>parts[index]===part);
  if(!samePrefix||parts.length<=prefixParts.length)return;
  const rest=parts.slice(prefixParts.length);
  if(rest.length>1){
   const name=rest[0],key=[...prefixParts,name].join('/'),current=directories.get(key);
   directories.set(key,{name,path:vaultFolderPath(folder.id,key),directory:true,size:0,modified:Math.max(current?.modified||0,modified),entries:(current?.entries||0)+1,encrypted_vault_folder:true,vault_id:folder.id});
  }else rows.push({name:parts[parts.length-1]||t('label.unknown'),path:vaultItemPath(folder.id,item.id),directory:false,
   size:Number(item.plaintext_size)||0,modified,
   revision:`vault-item-${item.id}-${modified}`,type:vaultMimeType(meta?.name||'',meta?.type||''),tags:meta?.tags||[],favorite:!!meta?.favorite,
   encrypted_vault_item:true,vault_id:folder.id,vault_item_id:item.id,thumbnail:!!item.thumbnail});
  pendingEmit++;emit();if(!paused&&directRowCount()>=pauseAt)pauseScan();
 };
 const worker=async()=>{
  for(;;){
   await waitForDemand();
   if(cancelled||vaultKey!==activeKey||vaultFolderId()!==activeVaultId)return;
   if(sourceCursor>=source.length){const loaded=await loadNextPage();if(!loaded)return;scannedTotal=Math.max(scannedTotal,Number(folder.item_count)||source.length);if(sourceCursor>=source.length)continue}
   const item=source[sourceCursor++];if(!item)continue;
   scanned++;reportProgress();
   if(cancelled||vaultKey!==activeKey||vaultFolderId()!==activeVaultId)return;
   let meta=vaultNames.get(item.id)||null;
   if(!meta){const cached=vaultMetadataCacheRecords.get(item.id);if(cached?.fingerprint===vaultMetadataItemFingerprint(item)){meta=cached.value;vaultNames.set(item.id,meta)}}
   if(!meta){try{meta=await vaultItemMetadata(item);if(typeof meta.name==='string')vaultNames.set(item.id,meta)}catch{}}
   add(item,meta);
  }
 };
 const metadataParallel=matchMedia('(max-width:768px)').matches?6:12;
 try{
  await Promise.all(Array.from({length:Math.min(metadataParallel,Math.max(1,source.length))},()=>worker()));
  reportProgress(true);
  if(cancelled||vaultKey!==activeKey||vaultFolderId()!==activeVaultId)return [];
  emit(true);
  cancelVaultMetadataCacheSaves(activeVaultId);
  void persistVaultMetadataCache(folder,activeKey,!nextCursor).catch(()=>{});
  return snapshot();
 }finally{if(vaultBrowseDemand===demand)vaultBrowseDemand=null}
}
async function openVaultArchiveViewer(item,entry,meta,archiveBlob=null){
 try{
  const archive=archiveBlob||((await readVaultPlainFile(item,meta)).blob),parsed=await readVaultZipEntries(archive);vaultArchiveState={item,entry,archive,entries:parsed.entries};
  modal(`<h2 id="modalTitle">${esc(meta.name)}</h2><p class="muted">${esc(t('preview.archiveCount',parsed.entries.length))}</p><div id="vaultArchiveEntries" class="archive-preview"></div><div class="modal-actions"><button id="vaultArchiveDownload" class="lime" type="button">${esc(t('menu.download'))}</button></div>`);
  const list=$('#vaultArchiveEntries');list.innerHTML=parsed.entries.map((zipEntry,index)=>`<button type="button" class="archive-entry" data-vault-archive-member="${index}"><span class="type ${zipEntry.name.endsWith('/')?'folder':(mediaKind({name:zipEntry.name,type:vaultMimeType(zipEntry.name,'')})||'file')}" aria-hidden="true">${fileIconSvg(zipEntry.name.endsWith('/')?'folder':'file')}</span><b>${esc(zipEntry.name)}</b><small>${esc(fmt(zipEntry.size))}</small></button>`).join('')||`<p class="empty-inline">${esc(t('preview.archiveEmpty'))}</p>`;
  $('#vaultArchiveDownload').onclick=()=>downloadVaultItem(item);
  for(const button of $$('[data-vault-archive-member]'))button.onclick=async()=>{
   const index=Number(button.dataset.vaultArchiveMember),zipEntry=vaultArchiveState?.entries?.[index];if(!zipEntry)return;
   try{
    const content=await readVaultZipEntry(vaultArchiveState.archive,zipEntry);if(/\.zip$/i.test(zipEntry.name)){await openVaultArchiveViewer(item,{...entry,name:zipEntry.name},normalizeVaultMetadata({...meta,name:zipEntry.name},item),content);return}const syntheticId=`${item.id}-archive-${index}`,old=vaultViewerUrls.get(syntheticId);if(old)releaseVaultViewerUrl(old);vaultViewerUrls.set(syntheticId,{url:URL.createObjectURL(content),blob:content});
    openViewer({name:zipEntry.name,path:`${entry.path}::archive::${index}`,directory:false,size:zipEntry.size,modified:entry.modified||0,type:vaultMimeType(zipEntry.name,''),encrypted_vault_item:true,encrypted_vault_archive_member:true,vault_id:entry.vault_id,vault_item_id:syntheticId});
   }catch(error){toast(vaultArchiveError(error),true)}
  };
 }catch(error){toast(vaultArchiveError(error),true)}
}
async function openVaultListItem(entry){
 const opening=++vaultViewerOpenSequence,activeKey=vaultKey;
 const stillOpening=()=>opening===vaultViewerOpenSequence&&activeKey===vaultKey;
 const item=vaultMeta?.items?.find(value=>value.id===entry?.vault_item_id);
 if(!item||!vaultKey)return;
 try{
  cancelVaultViewerStreamsExcept(item.id);
  const meta=vaultNames.get(item.id)||await vaultItemMetadata(item,activeKey);
  if(!stillOpening())return;
  if(typeof meta.name==='string')vaultNames.set(item.id,meta);
  const previewEntry={...entry,name:meta.name||entry.name,type:vaultMimeType(meta.name||entry.name,meta.type||entry.type),size:Number(item.plaintext_size)||entry.size};
  if(/\.zip$/i.test(previewEntry.name)){await openVaultArchiveViewer(item,previewEntry,meta);return}
  if(mediaKind(previewEntry)){
   // Open the viewer before decrypting. Videos stream progressively; images and
   // audio still need a complete plaintext Blob for browser decoding, but the
   // user sees the decryption progress immediately instead of a silent wait.
   vaultViewerEntry=previewEntry;openViewer(previewEntry);
   if(vaultPlaybackBusy()){cancelVaultThumbnailBackfills(vaultMeta.id);vaultUploadThumbnailActive?.controller?.abort()}
   const previewKind=mediaKind(previewEntry);
   if(previewKind==='video'||previewKind==='audio'){
    // Range streaming is the fast path; a browser without an active worker, or an
    // item whose layout does not match, still gets the previous behaviour.
    const ready=await vaultSwStreamReady(item,previewEntry.type);
    if(!stillOpening()||$('#viewer').classList.contains('hidden')||vaultViewerEntry?.vault_item_id!==item.id)return;
    if(ready&&await streamVaultRange(item,meta))return;
    if(!stillOpening())return;
    if(previewKind==='video')streamVaultVideo(item,meta);else streamVaultMedia(item,meta);
   }
   else streamVaultMedia(item,meta);
   return;
  }
  // Documents without a browser-safe preview are still available, but opening
  // the row must never silently trigger a download.
  if(!mediaKind(previewEntry)&&!pdfViewable(previewEntry)&&!textViewable(previewEntry)&&!securePptxViewable(previewEntry)){
   modal(`<h2 id="modalTitle">${esc(previewEntry.name)}</h2><p class="muted">${esc(t('vault.previewUnavailable'))}</p><div class="modal-actions"><button id="vaultDownloadOnly" class="lime" type="button">${esc(t('vault.download'))}</button></div>`);
   $('#vaultDownloadOnly').onclick=()=>downloadVaultItem(item);
   return;
  }
  // Documents use the same immediate-viewer path as media. The document
  // renderer still needs a complete plaintext Blob, but the user gets a
  // visible decrypting state instead of a silent wait while a large PDF or
  // presentation is being assembled.
  vaultViewerEntry=previewEntry;
  openViewer(previewEntry);
  streamVaultMedia(item,meta);
 }catch(error){toast(error.message,true)}
}
function releaseVaultPptx(){
 vaultPptxToken++;
 const session=vaultPptxSession;vaultPptxSession=null;
 try{session?.preview?.destroy()}catch{}
}
function vaultPptxLibrary(){
 if(window.pptxPreview?.init)return Promise.resolve(window.pptxPreview);
 if(vaultPptxLibraryPromise)return vaultPptxLibraryPromise;
 vaultPptxLibraryPromise=new Promise((resolve,reject)=>{
  const script=document.createElement('script');script.src='/assets/vendor/pptx-preview/pptx-preview.umd.js?v=1';script.async=true;
  script.onload=()=>window.pptxPreview?.init?resolve(window.pptxPreview):reject(Error('pptx-preview-unavailable'));
  script.onerror=()=>reject(Error('pptx-preview-unavailable'));document.head.append(script);
 }).catch(error=>{vaultPptxLibraryPromise=null;throw error});
 return vaultPptxLibraryPromise;
}
async function loadVaultPptxPreview(x,host){
 releaseVaultPptx();
 const token=++vaultPptxToken,generation=sessionGeneration;
 host.classList.add('viewer-pptx-stage');
 host.innerHTML=`<p class="viewer-text-status muted">${esc(t('preview.loadingText'))}</p>`;
 try{
  const library=await vaultPptxLibrary(),cached=vaultViewerUrls.get(x.vault_item_id);
  if(!cached?.blob)throw Error(t('preview.cannotRender'));
  const bytes=await cached.blob.arrayBuffer();
  if(token!==vaultPptxToken||generation!==sessionGeneration)return;
  const wrapper=document.createElement('div');wrapper.className='pptx-preview-host';host.replaceChildren(wrapper);
  const width=Math.max(280,Math.min(1100,host.clientWidth-28)),height=Math.max(220,Math.round(width*9/16));
  const preview=library.init(wrapper,{width,height,mode:'list'});
  await preview.preview(bytes);
  if(token!==vaultPptxToken||generation!==sessionGeneration){try{preview.destroy()}catch{};return}
  vaultPptxSession={entry:x,preview,host};
 }catch(error){
  if(token!==vaultPptxToken||generation!==sessionGeneration)return;
  host.innerHTML=`<p class="viewer-text-status error">${esc(error.message||t('preview.cannotRender'))}</p>`;
 }
}
function renderVaultMedia(x,host){
 const url=previewUrl(x),kind=mediaKind(x),stream=x.encrypted_vault_item?vaultViewerStreams.get(x.vault_item_id):null;
 host.classList.add('viewer-media-stage');
 host.classList.remove('viewer-media-error');
 if(!url||!kind){
  releaseViewerPlayer();
  if(x.encrypted_vault_item&&kind){
   const state=vaultViewerStreams.get(x.vault_item_id),video=kind==='video';
   if(state?.error){host.classList.add('viewer-media-error');host.classList.remove('viewer-media-loading');host.innerHTML=`<p class="viewer-text-status error">${esc(t('vault.mediaFailed'))}</p>`;return}
   const preparing=video?t('vault.videoPreparing'):t('vault.filePreparing');
   const buffering=video?(state?.doneBytes?t('vault.videoBuffering',state.doneBytes,Number(x.size)||0):preparing):(state?.doneBytes?t('vault.fileBuffering',state.doneBytes,Number(x.size)||0):preparing);
   const thumbnail=vaultThumbnailUrls.get(x.vault_item_id)||'';host.style.backgroundImage=thumbnail?`url("${thumbnail}")`:'';host.classList.add('viewer-media-loading');host.innerHTML=`<div class="vault-video-buffering"><strong>${esc(preparing)}</strong><progress data-vault-stream-progress="${esc(x.vault_item_id)}" max="${Math.max(1,Number(x.size)||1)}" value="${Math.max(0,Number(state?.doneBytes)||0)}"></progress><small data-vault-stream-status="${esc(x.vault_item_id)}">${esc(buffering)}</small></div>`;return;
  }
  host.innerHTML=`<p class="viewer-text-status error">${esc(t('preview.cannotRender'))}</p>`;return
 }
 if(kind==='image'){
  releaseViewerPlayer();
  if(viewerImage?.image.getAttribute('src')===url&&viewerImage.viewport.isConnected){mountViewerImage(host,viewerImage.image);return}
  const media=new Image();
  media.alt=x.name;
  media.className='viewer-image';
  host.classList.add('viewer-media-loading');
  const ready=()=>{if(!host.isConnected||!host.contains(media))return;host.classList.remove('viewer-media-loading','viewer-media-error')};
  const failed=()=>{if(!host.isConnected||!host.contains(media))return;host.classList.remove('viewer-media-loading');host.classList.add('viewer-media-error')};
  media.addEventListener('load',ready,{once:true});
  media.addEventListener('error',failed,{once:true});
  media.src=url;
  host.style.backgroundImage='';
  host.replaceChildren(media);
  mountViewerImage(host,media);
  if(media.complete&&media.naturalWidth)ready();
  return;
 }
 // A range-backed stream behaves like an ordinary file, so the player can seek it
 // and no progress overlay is needed. A blob or MediaSource stream still reports.
 const ranged=!!vaultViewerUrls.get(x.vault_item_id)?.swToken;
 host.style.backgroundImage='';
 host.classList.remove('viewer-media-loading');
 const poster=kind==='video'?vaultThumbnailUrls.get(x.vault_item_id)||'':'';
 const player=mountViewerPlayer(host,kind,url,x,{preload:(ranged||stream)?'auto':'metadata',poster});
 if(kind==='audio')host.classList.remove('viewer-media-stage');
 if(stream){
  stream.media=player.media;
  player.status(t('vault.videoPreparing'),'',Math.max(0,stream.doneBytes||0),Math.max(1,Number(x.size)||1));
  // The overlay describes decryption, not playback, so it retires as soon as the
  // element has enough data to play.
  player.media.addEventListener('canplay',()=>player.clearStatus(),{once:true});
 }else if(ranged){
  const record=vaultViewerUrls.get(x.vault_item_id),media=player.media;
  if(media.readyState<2)player.status(t(kind==='video'?'vault.videoPreparing':'vault.filePreparing'),'',0,0);else player.clearStatus();
  if(!record.bound){
   record.bound=true;
   const ready=()=>{if(host.contains(media)&&media.readyState>=2)player.clearStatus()};
   media.addEventListener('loadeddata',ready);media.addEventListener('canplay',ready);
   media.addEventListener('play',()=>{record.playing=true});media.addEventListener('pause',()=>{record.playing=false});
   if(record.resume){
    const resume=record.resume;record.resume=null;
    const restore=()=>{if(!host.contains(media))return;media.muted=resume.muted;media.volume=resume.volume;media.playbackRate=resume.rate;if(resume.time>0)media.currentTime=Number.isFinite(media.duration)?Math.min(resume.time,Math.max(0,media.duration-.05)):resume.time;if(resume.playing)media.play().catch(()=>{})};
    if(media.readyState>=1)restore();else media.addEventListener('loadedmetadata',restore,{once:true});
   }
   media.addEventListener('error',()=>{void recoverVaultRangePlayer(x,host,player,record)},{once:true});
  }
 }else player.clearStatus();
 if(!ranged)player.media.addEventListener('error',()=>{host.classList.add('viewer-media-error');player.fail(t('vault.mediaFailed'))},{once:true});
}
function restoreVaultDraggedPaths(event){
 if(draggedVaultPaths.length)return;
 try{const values=JSON.parse(event.dataTransfer?.getData('application/x-shnas-vault-entries')||'[]');if(Array.isArray(values))draggedVaultPaths=values.filter(value=>typeof value==='string')}
 catch{}
}
function vaultDraggedEntries(){
 return draggedVaultPaths.map(value=>items.find(item=>item.path===value)).filter(entry=>entry&&(entry.encrypted_vault_item||entry.encrypted_vault_folder));
}
function bindVaultRowDrag(row,entry){
 row.addEventListener('dragstart',event=>{
  const candidates=selected.has(entry.path)?[...selected].map(value=>items.find(item=>item.path===value)).filter(Boolean):[entry];
  if(!candidates.length||candidates.some(value=>!(value.encrypted_vault_item||value.encrypted_vault_folder)||value.vault_id!==entry.vault_id)){event.preventDefault();return}
  draggedVaultPaths=candidates.map(value=>value.path);vaultDragBrowsePath=path;
  event.dataTransfer.effectAllowed='move';
  event.dataTransfer.setData('application/x-shnas-vault-entries',JSON.stringify(draggedVaultPaths));
  event.dataTransfer.setData('text/plain',entry.name);
  row.classList.add('dragging');
 });
 row.addEventListener('dragend',()=>{row.classList.remove('dragging');clearDropTargets();draggedVaultPaths=[];if(vaultDragRenderPending){vaultDragRenderPending=false;renderFiles()}else if(gallery&&vaultGalleryVirtualState)renderVaultGalleryWindow(vaultGalleryVirtualState,true);else if(secureFileVirtualMode())secureFileVirtualWindow(fileRenderToken,true)});
 if(!entry.encrypted_vault_folder)return;
 const destination=vaultFolderSubpath(entry.path);
 row.addEventListener('dragover',event=>{
  if(!isVaultInternalDrag(event)||!canDropVaultInto(destination))return;
  event.preventDefault();event.stopPropagation();event.dataTransfer.dropEffect='move';row.classList.add('drop-target');
 });
 row.addEventListener('dragleave',()=>row.classList.remove('drop-target'));
 row.addEventListener('drop',event=>{
  restoreVaultDraggedPaths(event);if(!isVaultInternalDrag(event)||!canDropVaultInto(destination))return;
  event.preventDefault();event.stopPropagation();row.classList.remove('drop-target');void moveVaultDragged(destination);
 });
}
function canDropVaultInto(destination){
 const clean=vaultLogicalPath(destination),entries=vaultDraggedEntries();if(!entries.length||!vaultMeta||entries.some(entry=>entry.vault_id!==vaultMeta.id))return false;
 let changed=false;
 for(const entry of entries){
  if(entry.encrypted_vault_folder){const source=vaultLogicalPath(vaultFolderSubpath(entry.path));if(!source||clean===source||clean.startsWith(source+'/'))return false;if(vaultJoinMovePath(clean,source)!==source)changed=true;continue}
  const meta=vaultNames.get(entry.vault_item_id),name=vaultLogicalPath(meta?.name||'');if(!name){changed=true;continue}const slash=name.lastIndexOf('/'),parent=slash<0?'':name.slice(0,slash);if(parent!==clean)changed=true;
 }
 return changed;
}
async function moveVaultDragged(destination){
 const paths=[...draggedVaultPaths];draggedVaultPaths=[];if(!paths.length)return;
 const entries=paths.map(value=>items.find(item=>item.path===value)).filter(entry=>entry&&(entry.encrypted_vault_item||entry.encrypted_vault_folder));if(!entries.length)return;
 try{await moveVaultEntriesWithinFolder(entries,destination);selected.clear();syncSelectionUi()}
 catch(error){toast(error.message,true)}
 finally{clearDropTargets()}
}
function vaultSubfolderItemIds(entry){
 const prefix=vaultLogicalPath(vaultFolderSubpath(entry?.path||''));
 return (vaultMeta?.items||[]).filter(item=>{
  const name=vaultLogicalPath(vaultNames.get(item.id)?.name||'');
  return name===prefix||name.startsWith(prefix+'/');
 }).map(item=>item.id);
}
function applyLocalVaultSubfolderDelete(entry,deletedIds=[]){
 const ids=new Set(deletedIds),prefix=vaultLogicalPath(vaultFolderSubpath(entry?.path||''));
 if(vaultMeta?.items)vaultMeta.items=vaultMeta.items.filter(item=>!ids.has(item.id));
 for(const id of ids){vaultNames.delete(id);selected.delete(vaultItemPath(entry.vault_id,id))}
 const remaining=vaultSubfolderItemIds(entry).length>0;
 items=items.filter(item=>{
  if(item.encrypted_vault_item&&ids.has(item.vault_item_id))return false;
  return !(item.encrypted_vault_folder&&item.path===entry.path&&!remaining);
 });
 selected.delete(entry.path);
 renderFiles();
}
async function renameVaultFolder(entry,name){
 try{await post(`/api/v2/vault/${encodeURIComponent(entry.vault_id)}/rename`,{v:1,name});closeRowMenu();toast(t('vault.renamed'));await loadVaultSummary({summary:true});loadFiles()}
 catch(error){toast(error.message,true)}
}
async function deleteVaultFolder(entry){
 if(!await confirmAction(t('vault.confirmFolderDelete',entry.name)))return;
 closeRowMenu();
 const folder=vaultFolders.find(value=>value.id===entry.vault_id);
 if(!await verifyVaultPassphrase(folder)){toast(t('vault.deletePasswordCancelled'),true);return}
 try{
  await request(`/api/v2/vault/${encodeURIComponent(entry.vault_id)}`,{method:'DELETE'});
  applyLocalDelete(entry);
  const active=vaultSessionId===entry.vault_id;
  if(active){vaultKey=null;vaultMeta=null;vaultSessionId='';clearVaultMetadataMemory();vaultPageStates.delete(entry.vault_id);path='';syncRoute(true);}
  toast(t('vault.deleted'));await loadVaultSummary({summary:true});await loadFiles();await loadQuota();
 }
 catch(error){toast(error.message,true)}
}
async function deleteVaultSubfolder(entry){
 if(!entry?.encrypted_vault_folder||!vaultKey||!vaultMeta)return;
 const ids=new Set(vaultSubfolderItemIds(entry)),itemsToDelete=(vaultMeta.items||[]).filter(item=>ids.has(item.id));
 if(!itemsToDelete.length){applyLocalVaultSubfolderDelete(entry,[]);toast(t('vault.empty'));return}
 if(!await confirmAction(t('vault.confirmSubfolderDelete',entry.name,itemsToDelete.length)))return;
 closeRowMenu();toast(t('vault.deleting'));
 let failed=0,deleted=[];
 for(const item of itemsToDelete){
  try{await request(`/api/v2/vault/items/${encodeURIComponent(item.id)}`,{method:'DELETE'});deleted.push(item.id)}
  catch{failed++}
 }
 applyLocalVaultSubfolderDelete(entry,deleted);
 await refreshVault();await loadQuota();
 toast(failed?t('toast.partial',itemsToDelete.length-failed,failed):t('vault.subfolderDeleted',itemsToDelete.length),!!failed);
}
function syncVaultMobileProgress(){
 $('#secureUploadProgress')?.classList.add('hidden');
}
function syncVaultUploadProgress(){
 const jobs=uploads.filter(u=>u.kind==='vault'),activeJob=jobs.find(u=>['uploading','retrying','verifying'].includes(u.status))||jobs.find(u=>!UPLOAD_SETTLED.has(u.status));
 const total=jobs.length,completed=jobs.filter(u=>u.status==='done').length,current=activeJob?.percent||0,metrics=uploadQueueMetrics(jobs,'vault');
 vaultUploadProgress={active:!!activeJob,total,completed,current,currentName:activeJob?.name||''};
 $('#vaultUploadProgress')?.classList.add('hidden');
 $('#secureUploadProgress')?.classList.add('hidden');
 syncMobileUploadStatus();
}
function vaultUploadContext(folder,key){return {kind:'vault',folder,key,generation:sessionGeneration,ownerId:me?.id||''}}
function secureFileUpload(e){const intent=takeUploadIntent(e.target,true),files=[...e.target.files];e.target.value='';uploadSelectedFiles(files,true,intent)}
function loadVaultSearch(params={},kind='search'){
 invalidateSearch();$('#searchIndexReport')?.remove();
 const status=$('#searchStatus');searchActive=true;$('#fileList').classList.add('hidden');$('#empty').classList.add('hidden');$('#searchResults').classList.remove('hidden');$('#searchEmpty').classList.add('hidden');
 const term=String(params.q||'').trim().toLocaleLowerCase(locale==='ko'?'ko-KR':'en-US'),tag=String(params.tag||'').trim(),favorite=!!params.favorite;
 let rows=items.filter(entry=>entry.encrypted_vault_item&&(!term||`${entry.name} ${(entry.tags||[]).join(' ')}`.toLocaleLowerCase(locale==='ko'?'ko-KR':'en-US').includes(term))&&(!tag||(entry.tags||[]).includes(tag))&&(!favorite||entry.favorite));
 if(kind==='recent')rows=rows.slice().sort((a,b)=>(Number(b.modified)||0)-(Number(a.modified)||0));
 if(kind==='favorites')rows=rows.filter(entry=>entry.favorite);
 rowList('#searchResults',rows,entry=>`<article class="lifecycle-row search-result-row"><span class="search-result-icon type ${kindKey(entry)}" aria-hidden="true">${fileIconSvg(kindKey(entry)==='other'?'file':kindKey(entry))}</span><div><b>${esc(entry.name||t('label.noName'))}</b><small>${esc((entry.tags||[]).join(', ')||t('label.noPath'))} · ${esc(fmt(entry.size||0))}</small></div><button data-search-vault="${esc(entry.vault_item_id)}">${esc(t('action.open'))}</button></article>`);
 $('#searchEmpty').classList.toggle('hidden',!!rows.length);status.textContent=rows.length?t('search.resultCount',rows.length):t('search.emptyTitle');
 for(const button of $$('[data-search-vault]'))button.onclick=()=>{const entry=rows.find(value=>value.vault_item_id===button.dataset.searchVault);if(entry)openVaultListItem(entry)};
}
// Duplicate finder: the scan is server-side because hashing in the browser would
// mean downloading every candidate first.
async function showVaultDuplicates(){
 modal(`<h2 id="modalTitle">${esc(t('dup.title'))}</h2><p id="dupStatus" class="muted" role="status">${esc(t('dup.scanning'))}</p><div id="dupList" class="lifecycle-list"></div>`);
 try{
  const groups=new Map();
  for(const entry of items.filter(value=>value.encrypted_vault_item)){
   const item=vaultMeta?.items?.find(value=>value.id===entry.vault_item_id),meta=vaultNames.get(item?.id);if(!item||!meta)continue;
   const data=await readVaultPlainFile(item,meta),digest=bytesHex(new Uint8Array(await crypto.subtle.digest('SHA-256',await data.blob.arrayBuffer())));if(!groups.has(digest))groups.set(digest,[]);groups.get(digest).push({entry,item,meta});
  }
  const duplicateGroups=[...groups.values()].filter(group=>group.length>1),status=$('#dupStatus');if(status)status.textContent=duplicateGroups.length?t('dup.summary',duplicateGroups.length,fmt(duplicateGroups.reduce((sum,group)=>sum+(group.length-1)*(group[0].entry.size||0),0))):t('dup.none');
  $('#dupList').innerHTML=duplicateGroups.map((group,index)=>`<article class="lifecycle-row"><div><b>${esc(group[0].entry.name)}</b><small>${esc(t('dup.copies',group.length))} · ${esc(fmt(group[0].entry.size||0))}</small><small class="muted">${group.map(value=>esc(value.entry.name)).join(' · ')}</small></div><button class="quiet danger" data-vault-dup-group="${index}">${esc(t('dup.keepOldest'))}</button></article>`).join('');
  $$('[data-vault-dup-group]').forEach(button=>button.onclick=async()=>{const group=duplicateGroups[Number(button.dataset.vaultDupGroup)];if(!group||!await confirmAction(t('dup.confirm',group.length-1)))return;button.disabled=true;for(const value of group.slice().sort((a,b)=>(a.item.created||0)-(b.item.created||0)).slice(1)){try{await request(`/api/v2/vault/items/${encodeURIComponent(value.item.id)}`,{method:'DELETE'});vaultNames.delete(value.item.id)}catch(error){toast(error.message,true);break}}await refreshVault();loadFiles();showVaultDuplicates()});
 }catch(error){const status=$('#dupStatus');if(status)status.textContent=error.message}
}
window.ShNASVault=Object.freeze({cancelVaultBrowse,requestVaultBrowseMore,completeVaultBrowse,cancelVaultMetadataCacheSaves,scheduleVaultMetadataCacheRestore,clearVaultThumbnailUrls,remountVaultThumbnails,verifyVaultPassphrase,clearVaultModalRender,loadVaultListThumbnails,createVaultFromHome,openVaultFolder,cancelVaultThumbnailBackfills,scheduleVaultBatchRefresh,cancelVaultUploadThumbnailWork,startVaultUploadThumbnailDrain,queueVaultUploads,startVaultUploadJob,vaultTargetPicker,renameVaultItem,saveVaultItemLabels,extractVaultArchive,downloadVaultItem,requestVaultKey,downloadVaultFolder,deleteVaultItem,stopVaultViewerStream,releaseVaultViewerUrl,clearVaultViewerUrls,clearVaultGalleryVirtualizer,clearVaultGalleryUrls,secureFileRowHeight,secureFileVirtualWindow,vaultGalleryMetrics,renderVaultGalleryWindow,loadVaultGallery,vaultBrowseItems,openVaultListItem,releaseVaultPptx,loadVaultPptxPreview,renderVaultMedia,restoreVaultDraggedPaths,bindVaultRowDrag,canDropVaultInto,moveVaultDragged,vaultSubfolderItemIds,applyLocalVaultSubfolderDelete,renameVaultFolder,deleteVaultFolder,deleteVaultSubfolder,syncVaultUploadProgress,loadVaultSearch,showVaultDuplicates});
})();
