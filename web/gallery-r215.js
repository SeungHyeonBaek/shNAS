/* r215: cursor-based gallery. DOM is appended, never rebuilt on media close.
 * All requests and publication are tied to one principal/scope/folder epoch. */
(()=>{'use strict';if(window.ShNASGallery)return;
let state=null,serial=0;
const text=(ko,en)=>document.documentElement.lang.startsWith('ko')?ko:en;
const viewerClosed=()=>document.getElementById('viewer')?.classList.contains('hidden');
function live(s){return !!s&&state===s&&!s.abort.signal.aborted&&s.generation===sessionGeneration&&s.owner===me?.id&&s.scope===scope&&s.path===path&&gallery&&currentPage==='files';}
function reset(){serial++;if(state){state.abort.abort();state.observer?.disconnect();state.moreObserver?.disconnect();state.queue.length=0;state.pager?.remove();}state=null;}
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
 s.status.textContent=s.error?text('다음 항목을 불러오지 못했습니다. 현재 목록은 유지됩니다.','Could not load more. Your current list is preserved.'):s.loading?text('다음 항목을 불러오는 중','Loading more items'):s.cursor?text(s.rows.length+'개 표시 중',s.rows.length+' items loaded'):text(s.rows.length+'개 · 마지막 항목',s.rows.length+' items · End of list');
 document.getElementById('count').textContent=t('gallery.count',s.rows.length);
 window.ShNASMediaNavigation?.sync();
}
function append(s,rows){
 const host=document.getElementById('fileList'),fragment=document.createDocumentFragment();
 for(const row of rows){
  if(s.ids.has(row.id)||s.paths.has(row.path))continue;
  s.ids.add(row.id);s.paths.add(row.path);
  const entry={name:row.path.split('/').pop(),path:row.path,directory:false,size:row.size,modified:row.modified,revision:String(row.modified||0),mediaGalleryUrl:row.url,type:row.kind==='video'?'video/mp4':row.kind==='audio'?'audio/mpeg':'image/'+(row.path.toLowerCase().endsWith('.png')?'png':'jpeg')};s.rows.push(entry);
  const card=document.createElement('button');card.type='button';card.className='media-card';card.dataset.mediaPath=entry.path;card.dataset.mediaKind=row.kind;card.setAttribute('aria-label',t('item.open',entry.name));
  const loading=document.createElement('span');loading.className='media-loading';loading.setAttribute('role','status');loading.setAttribute('aria-label',t('gallery.preparing'));card.append(loading);
  card.addEventListener('click',()=>{if(live(s))openViewer(entry,'preview',context(s));});fragment.append(card);
  s.entries.set(card,entry);
 }
 host.append(fragment);
 for(const [card,entry] of s.entries){if(card.dataset.observed)continue;card.dataset.observed='1';if(s.observer)s.observer.observe(card);else if(s.queue.length+s.active<24)queueThumb(s,card,entry);}
 document.getElementById('empty').classList.toggle('hidden',s.rows.length>0);
}
async function loadMore(){
 const s=state;if(!live(s))return false;if(s.pending)return s.pending;if(s.loaded&&!s.cursor)return false;
 const cursor=s.cursor;
 s.loading=true;s.error=false;renderPager(s);
 const task=(async()=>{
  try{
   const params=new URLSearchParams({scope:s.scope,limit:'100'});if(cursor)params.set('cursor',cursor);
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
async function open(){
 reset();const host=document.getElementById('fileList');host.className='file-list media-gallery';host.replaceChildren();document.getElementById('listHeader').hidden=true;document.getElementById('listError').classList.add('hidden');document.getElementById('empty').classList.add('hidden');
 const s=state={epoch:++serial,generation:sessionGeneration,owner:me?.id,scope,path,abort:new AbortController(),rows:[],ids:new Set(),paths:new Set(),entries:new Map(),cursors:new Set(),cursor:'',loaded:false,loading:false,error:false,pending:null,active:0,queue:[]};
 const pager=document.createElement('div');pager.className='gallery-pager';pager.dataset.galleryPager='true';const status=document.createElement('p');status.className='muted';status.setAttribute('role','status');const more=document.createElement('button');more.type='button';more.dataset.galleryMore='true';more.addEventListener('click',()=>{if(live(s))void loadMore();});pager.append(status,more);host.after(pager);Object.assign(s,{pager,status,more});
 if(typeof IntersectionObserver==='function'){
  s.observer=new IntersectionObserver(events=>{for(const item of events)if(item.isIntersecting){s.observer.unobserve(item.target);queueThumb(s,item.target,s.entries.get(item.target));}},{rootMargin:'180px 0px'});
  s.moreObserver=new IntersectionObserver(events=>{if(events.some(x=>x.isIntersecting)&&live(s)&&viewerClosed()&&!searchActive&&s.cursor&&!s.error&&!s.loading)void loadMore();},{rootMargin:'100px 0px'});s.moreObserver.observe(pager);
 }
 return loadMore();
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
window.ShNASGallery={open,reset,current,loadMore,ensureNeighbour,setSearching,hasMore:()=>live(state)&&!!state.cursor,get rows(){return state?.rows||[];}};
})();
