/* r215: cursor-based gallery. DOM is appended, never rebuilt on media close.
 * All requests and publication are tied to one principal/scope/folder epoch. */
(()=>{'use strict';if(window.ShNASGallery)return;
const library=window.ShNASPhotoLibrary;
let state=null,serial=0,shown={scope:'',album:'',place:null}; // the album or place stays open when the list is loaded again
const text=(ko,en)=>document.documentElement.lang.startsWith('ko')?ko:en;
const viewerClosed=()=>document.getElementById('viewer')?.classList.contains('hidden');
function live(s){return !!s&&state===s&&!s.abort.signal.aborted&&s.generation===sessionGeneration&&s.owner===me?.id&&s.scope===scope&&s.path===path&&gallery&&currentPage==='files';}
function reset(){serial++;if(state){state.abort.abort();state.observer?.disconnect();state.moreObserver?.disconnect();state.queue.length=0;state.bar?.remove();state.pager?.remove();}state=null;}
function context(s){return {source:'gallery',generation:s.generation,scope:s.scope,owner:s.owner,rows:s.rows,galleryEpoch:s.epoch};}
function current(c){return live(state)&&c.galleryEpoch===state.epoch;}
function sleep(ms,signal){return new Promise((resolve,reject)=>{const abort=()=>{clearTimeout(timer);reject(new DOMException('Cancelled','AbortError'));};const timer=setTimeout(()=>{signal.removeEventListener('abort',abort);resolve();},ms);if(signal.aborted)return abort();signal.addEventListener('abort',abort,{once:true});});}
async function thumbnail(s,entry){
 const signal=s.abort.signal,opts={signal,sessionGeneration:s.generation};
 if(!live(s))throw new DOMException('Cancelled','AbortError');
 const created=await post('/api/v2/media/derivatives',{v:1,scope:s.scope,path:entry.path,preset:'thumbnail'},opts);
 if(!live(s))throw new DOMException('Cancelled','AbortError');
 if(!exactDto(created,['state','derivative_id','poll_url'])||created.state!=='queued'||typeof created.derivative_id!=='string')throw Error('invalid-thumbnail-job');
 const poll=routeUrl(created.poll_url,/^\/api\/v2\/media\/derivatives\/[A-Za-z0-9_-]{20,128}$/);if(!poll||!poll.endsWith('/'+created.derivative_id))throw Error('invalid-thumbnail-url');
 for(let i=0;i<30;i++){
  if(!live(s))throw new DOMException('Cancelled','AbortError');const result=await json(poll,opts);if(!live(s))throw new DOMException('Cancelled','AbortError');
  const checked=mediaResult(result,created.derivative_id);if(checked.state==='succeeded')return checked.artifact_url;if(checked.state==='failed'||checked.state==='cancelled')throw Error('thumbnail-failed');
  await sleep(1000,signal);
 }
 throw Error('thumbnail-timeout');
}
function pump(s){
 if(!live(s)||!viewerClosed()||searchActive)return;
 while(s.active<4&&s.queue.length){
  const {entry,card}=s.queue.shift();if(!card.isConnected)continue;s.active++;
  thumbnail(s,entry).then(url=>{if(!live(s)||!card.isConnected)return;const image=new Image();image.alt='';image.decoding='async';image.loading='lazy';image.src=url;card.querySelector('.media-loading')?.replaceWith(image);}).catch(error=>{if(!live(s)||!card.isConnected||error.name==='AbortError')return;const loading=card.querySelector('.media-loading');if(loading){loading.className='media-error';loading.textContent=text('미리보기 없음','No preview');}}).finally(()=>{s.active--;pump(s);});
 }
}
function queueThumb(s,card,entry){if(!live(s)||card.dataset.mediaLoaded)return;card.dataset.mediaLoaded='1';s.queue.push({card,entry});pump(s);}
function setSearching(value){if(!live(state))return;state.pager.hidden=!!value;if(!value){renderPager(state);pump(state);}}
function renderPager(s){
 if(!live(s))return;
 s.more.disabled=s.loading;s.more.hidden=!s.cursor&&!s.error;s.more.textContent=s.loading?text('불러오는 중…','Loading…'):s.error?text('다시 시도','Retry'):text('더 보기','Load more');
 s.status.textContent=s.error?text('다음 항목을 불러오지 못했습니다. 현재 목록은 유지됩니다.','Could not load more. Your current list is preserved.'):s.loading?text('다음 항목을 불러오는 중','Loading more items'):s.cursor?text(s.rows.length+'개 표시 중',s.rows.length+' items loaded'):(s.rows.length?text(s.rows.length+'개 · 마지막 항목',s.rows.length+' items · End of list')+(s.others?' ·':''):text('이 폴더에는 사진이나 동영상이 없습니다.','No photos or videos in this folder.'))+(s.others?text(' 사진이 아닌 파일 '+s.others+'개는 목록 보기에서 볼 수 있습니다.',' '+s.others+' other files are in the list view.'):'');
 document.getElementById('count').textContent=t('gallery.count',s.rows.length);
 window.ShNASMediaNavigation?.sync();
}
// The folder view lists exactly what the normal view lists: same folder, same order.
function appendListing(s,items){
 const media=[],folders=document.createDocumentFragment();
 for(const item of items){
  if(s.paths.has(item.path))continue;
  if(item.directory){
   s.paths.add(item.path);s.folders++;
   const card=document.createElement('button');card.type='button';card.className='media-card media-folder';card.dataset.folderPath=item.path;card.setAttribute('aria-label',t('item.open',item.name));
   card.innerHTML='<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#'+(item.encrypted_vault?'i-folder-lock':'i-folder')+'"></use></svg>';
   const name=document.createElement('span');name.textContent=item.name;card.append(name);
   card.addEventListener('click',()=>{if(live(s))openItem(item);});shnasItemMenu.set(card,item);folders.append(card);
  }else if(['image','video'].includes(mediaKind(item)))media.push(item);
  else{s.paths.add(item.path);s.others++;}
 }
 // Folders come first in the listing, so they are complete before the first photo.
 document.getElementById('fileList').append(folders);
 addCards(s,media,item=>item);
}
function append(s,rows){addCards(s,rows,row=>({taken:row.captured_at??row.created,name:row.path.split('/').pop(),path:row.path,directory:false,size:row.size,modified:row.modified,revision:String(row.modified||0),mediaGalleryUrl:row.url,type:row.kind==='video'?'video/mp4':row.kind==='audio'?'audio/mpeg':'image/'+(row.path.toLowerCase().endsWith('.png')?'png':'jpeg')}));}
function addCards(s,rows,toEntry){
 const host=document.getElementById('fileList'),fragment=document.createDocumentFragment();
 for(const row of rows){
  if(s.paths.has(row.path))continue;
  s.paths.add(row.path);const entry=toEntry(row);s.rows.push(entry);
  if(s.deep&&s.day!==library.day(entry.taken)){s.day=library.day(entry.taken);const head=document.createElement('h3');head.className='gallery-day';head.textContent=library.dayTitle(entry.taken);fragment.append(head);}
  const card=document.createElement('button');card.type='button';card.className='media-card';card.dataset.mediaPath=entry.path;card.dataset.mediaKind=row.kind||mediaKind(entry);card.setAttribute('aria-label',t('item.open',entry.name));
  const loading=document.createElement('span');loading.className='media-loading';loading.setAttribute('role','status');loading.setAttribute('aria-label',t('gallery.preparing'));card.append(loading);
  card.addEventListener('click',()=>{if(!live(s))return;if(s.picker?.on)s.picker.toggle(entry);else openViewer(entry,'preview',context(s));});fragment.append(card);
  s.entries.set(card,entry);shnasItemMenu.set(card,entry);
 }
 host.append(fragment);s.picker?.added();
 for(const [card,entry] of s.entries){if(card.dataset.observed)continue;card.dataset.observed='1';if(s.observer)s.observer.observe(card);else if(s.queue.length+s.active<24)queueThumb(s,card,entry);}
 document.getElementById('empty').classList.toggle('hidden',s.rows.length+s.folders+s.others>0);
}
async function loadListing(s,cursor){
 const before=s.rows.length;
 // A folder of documents must not need one click per page to reach its first photo.
 for(let page=0;page<10;page++){
  const params=new URLSearchParams({scope:s.scope,path:s.path,paged:'1',limit:'200',sort:sortKey,ascending:ascending?'1':'0'});if(cursor)params.set('cursor',cursor);
  const vaults=!cursor&&s.scope==='home'&&!s.path&&!me?.guest?loadVaultSummary({summary:true}).catch(()=>null):null;
  const d=await json('/api/v2/files/list?'+params,{signal:s.abort.signal,sessionGeneration:s.generation}),secure=await vaults;if(!live(s))return false;
  if(!Array.isArray(d.items))throw Error('invalid-gallery-page');
  const next=typeof d.next_cursor==='string'?d.next_cursor:'';
  if(next&&(next===cursor||s.cursors.has(next)))throw Error('repeated-gallery-cursor');
  if(cursor)s.cursors.add(cursor);
  appendListing(s,(secure?.vaults||[]).map(vaultHomeItem).concat(d.items));s.cursor=cursor=next;s.loaded=true;
  if(!next||s.rows.length>before)break;
 }
 return true;
}
async function loadMore(){
 const s=state;if(!live(s))return false;if(s.pending)return s.pending;if(s.loaded&&!s.cursor)return false;
 const cursor=s.cursor;
 s.loading=true;s.error=false;renderPager(s);
 const task=(async()=>{
  try{
   if(!s.deep)return await loadListing(s,cursor);
   const params=new URLSearchParams({scope:s.scope,path:s.path,limit:'100',...(s.album?{album:s.album}:s.place?{place:String(s.place.id)}:{})});if(cursor)params.set('cursor',cursor);else if(s.month)params.set('before',String(library.endOf(s.month)));
   const d=await json('/api/v2/media/gallery?'+params,{signal:s.abort.signal,sessionGeneration:s.generation});if(!live(s))return false;
   if(!exactDto(d,['items','next_cursor'])||!Array.isArray(d.items)||d.items.length>100||!(d.next_cursor===null||typeof d.next_cursor==='string'&&d.next_cursor.length<=8192))throw Error('invalid-gallery-page');
   if(!d.items.every(x=>x&&['id','path','kind','size','modified','created','url'].every(k=>Object.hasOwn(x,k))&&typeof x.id==='string'&&typeof x.path==='string'&&typeof x.kind==='string'&&routeUrl(x.url,/^\/api\/v2\/media\/assets\/[a-f0-9]{64}$/)))throw Error('invalid-gallery-entry');
   if(d.next_cursor&&(d.next_cursor===cursor||s.cursors.has(d.next_cursor)))throw Error('repeated-gallery-cursor');
   if(cursor)s.cursors.add(cursor);
   append(s,d.items);s.cursor=d.next_cursor||'';s.loaded=true;return true;
  }catch(error){if(live(s)&&error.name!=='AbortError'){s.error=true;return false;}return false;}
  finally{if(live(s)){s.loading=false;s.pending=null;renderPager(s);}}
 })();s.pending=task;return task;
}
async function open(month='',album=shown.scope===scope?shown.album:'',place=shown.scope===scope?shown.place:null){
 reset();const host=document.getElementById('fileList');host.className='file-list media-gallery';host.replaceChildren();document.getElementById('listHeader').hidden=true;document.getElementById('listError').classList.add('hidden');document.getElementById('empty').classList.add('hidden');
 // Only the photo library looks into other folders, and only until another place is opened.
 const deep=!path&&library.active();if(!deep){galleryLibrary='';album='';place=null;}shown={scope,album,place};
 const s=state={epoch:++serial,generation:sessionGeneration,owner:me?.id,scope,path,deep,month:deep?month:'',album,place,day:'',folders:0,others:0,abort:new AbortController(),rows:[],paths:new Set(),entries:new Map(),cursors:new Set(),cursor:'',loaded:false,loading:false,error:false,pending:null,active:0,queue:[]};
 if(deep){const options={signal:s.abort.signal,sessionGeneration:s.generation},go=(next,which,where=null)=>{if(live(s))void open(next,which,where);},bar=library.bar(s.month,next=>go(next,album,place));s.bar=document.createElement('div');s.bar.className='gallery-top';s.bar.append(bar.node,ShNASPhotoAlbums.row(album,place,(id,where)=>go('',id,where),options));s.picker=ShNASPhotoAlbums.picker({bar:bar.node,entries:()=>s.entries,album,refresh:()=>go(s.month,album,place)});host.before(s.bar);void bar.fill(options,{album,place}).catch(()=>{});}
 const pager=document.createElement('div');pager.className='gallery-pager';pager.dataset.galleryPager='true';const status=document.createElement('p');status.className='muted';status.setAttribute('role','status');const more=document.createElement('button');more.type='button';more.dataset.galleryMore='true';more.addEventListener('click',()=>{if(live(s))void loadMore();});pager.append(status,more);host.after(pager);Object.assign(s,{pager,status,more});
 if(typeof IntersectionObserver==='function'){
  s.observer=new IntersectionObserver(events=>{for(const item of events)if(item.isIntersecting){s.observer.unobserve(item.target);queueThumb(s,item.target,s.entries.get(item.target));}},{rootMargin:'180px 0px'});
  s.moreObserver=new IntersectionObserver(events=>{if(events.some(x=>x.isIntersecting)&&live(s)&&viewerClosed()&&!searchActive&&s.cursor&&!s.error&&!s.loading)void loadMore();},{rootMargin:'100px 0px'});s.moreObserver.observe(pager);
 }
 return loadMore();
}
const has=filePath=>live(state)&&state.rows.some(row=>row.path===filePath);
function cardOf(s,filePath){for(const [card,entry] of s.entries)if(entry.path===filePath)return card;return null;}
function remove(filePath){
 const s=state;if(!has(filePath))return false;
 const card=cardOf(s,filePath),index=s.rows.findIndex(row=>row.path===filePath),[gone]=s.rows.splice(index,1),entryOf=s.entries.get(card);
 // The library continues after the last photo it was given, so that must be one that still exists.
 if(s.deep&&s.cursor&&gone.mediaGalleryUrl?.endsWith('/'+s.cursor))s.cursor=s.rows.at(-1)?.mediaGalleryUrl?.split('/').pop()||'';
 s.queue=s.queue.filter(job=>job.card!==card);s.entries.delete(card);s.paths.delete(filePath);s.picker?.forget(entryOf);
 const head=card?.previousElementSibling;if(head?.classList.contains('gallery-day')&&!card.nextElementSibling?.classList.contains('media-card'))head.remove();
 card?.remove();
 document.getElementById('empty').classList.toggle('hidden',s.rows.length+s.folders+s.others>0);renderPager(s);return true;
}
function rename(from,to,name){
 const s=state;if(!has(from))return false;
 const card=cardOf(s,from),entry=s.rows.find(row=>row.path===from);entry.path=to;entry.name=name;delete entry.mediaGalleryUrl;s.paths.delete(from);s.paths.add(to);
 if(card){card.dataset.mediaPath=to;card.setAttribute('aria-label',t('item.open',name));}return true;
}
async function ensureNeighbour(direction,kind){
 if(direction<0||!live(state))return false;const s=state;
 // Bound a single gesture to eight pages. A manual Load more remains available.
 for(let i=0;i<8&&live(s);i++){
  const index=s.rows.findIndex(x=>x.path===viewerPath);if(index<0)return false;
  if(s.rows.slice(index+1).some(x=>mediaKind(x)===kind))return true;
  if(!s.cursor||!await loadMore())return false;
 }
 return false;
}
new MutationObserver(()=>{if(live(state)&&viewerClosed())pump(state);}).observe(document.getElementById('viewer'),{attributes:true,attributeFilter:['class']});
window.ShNASGallery={open:()=>open(),showAll(){shown={scope:'',album:'',place:null};},has,remove,rename,reset,current,loadMore,ensureNeighbour,setSearching,hasMore:()=>live(state)&&!!state.cursor,get rows(){return state?.rows||[];}};
})();
