/* r213: current-list navigation, deliberate one-finger swipes and a bottom-left pair.
 * Only two device-local boolean preferences persist. No media paths, URLs, tokens or cross-scope enumeration.
 */
(function(global){
'use strict';
function swipeDirection(g){
 if(!g||g.cancelled||g.multitouch||!Number.isFinite(g.width)||g.width<=0||!Number.isFinite(g.elapsed)||g.elapsed<0||g.elapsed>1800)return 0;
 const dx=g.dx,dy=g.dy;
 if(!Number.isFinite(dx)||!Number.isFinite(dy)||Math.abs(dx)<Math.max(64,Math.min(160,g.width*.18))||Math.abs(dy)>Math.abs(dx)*.5)return 0;
 return dx<0?1:-1;
}
function adjacentIndex(rows,index,direction,kind,kindOf){
 if(!Array.isArray(rows)||!Number.isInteger(index)||index<0||index>=rows.length||![-1,1].includes(direction))return -1;
 for(let i=index+direction;i>=0&&i<rows.length;i+=direction)if(kindOf(rows[i])===kind)return i;
 return -1;
}
const PREFERENCE_KEY='shnas-media-navigation-v1';
function decodePreferences(raw){
 // Buttons default on: on a PC the arrow keys seek, so without them a video has no visible way to the next one.
 const fallback={buttons:true,swipe:true};
 if(typeof raw!=='string'||raw.length>512)return fallback;
 try{const data=JSON.parse(raw);if(!data||Array.isArray(data)||data.v!==1)return fallback;
  return {buttons:typeof data.buttons==='boolean'?data.buttons:true,swipe:typeof data.swipe==='boolean'?data.swipe:true};
 }catch{return fallback;}
}
const math={swipeDirection,adjacentIndex,decodePreferences};
if(typeof module==='object'&&module.exports){module.exports=math;return;}
const viewer=document.getElementById('viewer');if(!viewer||global.ShNASMediaNavigation)return;
const select=s=>viewer.querySelector(s),shell=select('.viewer-shell'),body=select('#viewerBody');
const group=document.createElement('div');group.className='mf-navigation';group.setAttribute('role','group');
const previous=document.createElement('button'),next=document.createElement('button');
for(const [button,id,direction]of [[previous,'mediaPrevious',-1],[next,'mediaNext',1]]){
 button.type='button';button.id=id;button.className='mf-nav-button';button.dataset.mediaDirection=String(direction);
 const path=direction<0?'M6 5v14M18 6l-9 6 9 6z':'M18 5v14M6 6l9 6-9 6z';
 button.innerHTML='<svg viewBox="0 0 24 24" aria-hidden="true"><path d="'+path+'" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>';
 button.addEventListener('click',e=>{e.stopPropagation();if(preferences.buttons&&!group.hidden)void navigate(direction);});group.append(button);
}
const announcement=document.createElement('span');announcement.className='mf-navigation-announcement';announcement.setAttribute('role','status');announcement.setAttribute('aria-live','polite');shell.append(announcement);
let pending=null,epoch=0,frame=0,gesture=null,pressed=new Set(),suppressClickUntil=0;
let preferences=decodePreferences(null);
try{preferences=decodePreferences(localStorage.getItem(PREFERENCE_KEY));}catch{}
function savePreference(name,value){
 if(!['buttons','swipe'].includes(name)||typeof value!=='boolean')return false;
 preferences={...preferences,[name]:value};clearGesture();sync();
 try{localStorage.setItem(PREFERENCE_KEY,JSON.stringify({v:1,buttons:preferences.buttons,swipe:preferences.swipe}));return true;}catch{return false;}
}
function mountSettings(target){
 if(!active()||p()?.media?.tagName!=='VIDEO'||!target||target.querySelector('.mf-navigation-settings'))return;
 const bound=stamp(),section=document.createElement('fieldset');section.className='mf-navigation-settings';
 const legend=document.createElement('legend');legend.textContent=text('영상 이동','Video navigation');section.append(legend);
 const status=document.createElement('p');status.className='mf-preference-status';status.setAttribute('role','status');
 for(const [key,ko,en,detailKo,detailEn]of [
  ['buttons','이전·다음 버튼 표시','Show Previous / Next buttons','켰을 때만 왼쪽 아래에 표시됩니다.','Shown at the lower left only when enabled.'],
  ['swipe','화면 스와이프로 영상 넘기기','Swipe to change videos','좌우로 밀어 같은 목록의 이전·다음 영상으로 이동합니다.','Swipe left or right to the next or previous video in this list.']]){
  const row=document.createElement('label');row.className='mf-preference';
  const input=document.createElement('input');input.type='checkbox';input.checked=preferences[key];input.dataset.mediaPreference=key;
  const words=document.createElement('span'),title=document.createElement('strong'),hint=document.createElement('small');
  title.textContent=text(ko,en);hint.textContent=text(detailKo,detailEn);words.append(title,hint);row.append(words,input);section.append(row);
  input.addEventListener('change',()=>{
   if(!target.isConnected||target.hidden||target!==select('.sp-settings')||bound!==stamp()||!active()||p()?.controlsLocked){input.checked=preferences[key];return;}
   const saved=savePreference(key,input.checked);status.textContent=saved?text('이 기기에 저장했습니다.','Saved on this device.'):text('저장소를 사용할 수 없어 이 창에서만 적용됩니다.','Storage is unavailable; applied for this window only.');
  });
 }
 section.append(status);const head=target.querySelector('.sp-settings-head');if(head)head.after(section);else target.prepend(section);
}
const p=()=>typeof viewerPlayer==='undefined'?null:viewerPlayer;
const stamp=()=>[typeof sessionGeneration==='undefined'?0:sessionGeneration,typeof scope==='undefined'?'':scope,typeof viewerPath==='undefined'?'':viewerPath].join('\u0000');
const account=()=>[typeof sessionGeneration==='undefined'?0:sessionGeneration,typeof scope==='undefined'?'':scope].join('\u0000');
const active=()=>!viewer.classList.contains('hidden')&&!viewer.classList.contains('viewer-details')&&!!select('.sp-player[data-kind="video"],.siv-viewport');
const allowed=()=>active()&&!viewer.classList.contains('viewer-focus-menu-open')&&!p()?.root.classList.contains('sp-settings-open')&&!p()?.controlsLocked;
const text=(a,b)=>document.documentElement.lang.startsWith('ko')?a:b;
function candidates(direction){
 if(!active()||typeof viewerNeighbours!=='function'||typeof mediaKind!=='function')return null;
 const {rows,index}=viewerNeighbours();
 // Photos and videos share one sequence, so a video never strands the viewer.
 const visual=x=>['image','video'].includes(mediaKind(x))?'visual':'';
 const target=adjacentIndex(rows,index,direction,'visual',visual);
 return target<0?null:{entry:rows[target],offset:target-index,kind:mediaKind(rows[target])};
}
function sync(){
 if(!active()){group.remove();group.inert=true;return;}
 const player=p(),video=player?.media?.tagName==='VIDEO';
 const target=video?select(viewer.classList.contains('viewer-media-focus')?'.sp-chrome':'.sp-row'):shell;if(!target)return;
 if(group.parentElement!==target)target.prepend(group);
 const a=candidates(-1),b=candidates(1),disabled=!!pending||!allowed();
 const more=!!(typeof mediaGalleryViewer!=='undefined'&&mediaGalleryViewer?.source==='gallery'&&window.ShNASGallery?.hasMore());previous.disabled=disabled||!a;next.disabled=disabled||!b&&!more;
 group.hidden=!video||!preferences.buttons||!a&&!b&&!more;group.inert=group.hidden||disabled||viewer.classList.contains('viewer-chrome-hidden');
 group.setAttribute('aria-label',video?text('영상 이동','Video navigation'):text('사진 이동','Photo navigation'));
 previous.setAttribute('aria-label',video?text('이전 영상','Previous video'):text('이전 사진','Previous photo'));
 next.setAttribute('aria-label',video?text('다음 영상','Next video'):text('다음 사진','Next photo'));
 if(player)player.root.classList.toggle('mf-has-neighbours',video&&preferences.buttons&&!!(a||b||more));
}
function queue(){if(!frame)frame=requestAnimationFrame(()=>{frame=0;sync();});}
// Secure media has a real loading surface between players. Finish the handoff
// when the destination mounts, not when its asynchronous decryption starts.
function waitForTarget(request){
 return new Promise(resolve=>{
  const observer=new MutationObserver(check);
  function finish(value){observer.disconnect();request.cancel=null;resolve(value);}
  function check(){
   if(pending!==request||epoch!==request.epoch||account()!==request.account||viewer.classList.contains('hidden')||viewerPath!==request.target||body.classList.contains('viewer-media-error')){finish(false);return;}
   if(active())finish(true);
  }
  request.cancel=()=>finish(false);
  observer.observe(viewer,{childList:true,subtree:true,attributes:true,attributeFilter:['class']});check();
 });
}
async function navigate(direction,options={}){
 if(!allowed()||pending||![-1,1].includes(direction))return false;
 const old=p(),sourcePlaying=!!(p()?.media&&!p().media.paused&&!p().media.ended),request={epoch:++epoch,account:account(),source:stamp()};pending=request;sync();
 try{
  let target=candidates(direction);
  if(!target&&direction>0&&typeof mediaGalleryViewer!=='undefined'&&mediaGalleryViewer?.source==='gallery'){
   announcement.textContent=text('다음 영상을 불러오는 중','Loading next video');
   await window.ShNASGallery?.ensureNeighbour(1,old?.media?.tagName==='VIDEO'?'video':'image');
   if(pending!==request||epoch!==request.epoch||account()!==request.account||stamp()!==request.source||!allowed())return false;target=candidates(direction);
  }
  if(!target&&options.wrap&&!window.ShNASGallery?.hasMore()){
   const {rows,index}=viewerNeighbours(),kind=old?.media?.tagName==='VIDEO'?'video':'image';const to=rows.findIndex(x=>['image','video'].includes(mediaKind(x)));
   if(to>=0&&index>=0)target={entry:rows[to],offset:to-index,kind:mediaKind(rows[to])};
  }
  if(!target){announcement.textContent=direction>0?text('마지막 항목입니다.','Last item.'):text('첫 번째 항목입니다.','First item.');return false;}
  const wasPlaying=options.autoplay||old?.media&&!old.media.paused&&!old.media.ended;
  const playback=old?.exportPlayback?.()||(old?{rate:old.media.playbackRate,muted:old.media.muted,volume:old.media.volume,fit:old.root.dataset.fit,repeat:old.media.loop?'item':'off'}:null);
  if(wasPlaying)old?.media.pause();
  request.target=target.entry.path;
  if(target.offset===0&&old){old.media.currentTime=0;}else await stepViewer(target.offset);
  if(!await waitForTarget(request))return false;
  const current=p();
  if(target.kind==='video'&&current){if(playback)current.applyPlayback?.(playback);if(wasPlaying)current.media.play().catch(()=>{if(p()===current&&active())current.showChrome();});}
  announcement.textContent=direction>0?text('다음 항목','Next item'):text('이전 항목','Previous item');return true;
 }catch{
  if(pending===request&&account()===request.account&&stamp()===request.source){if(sourcePlaying&&p()===old)old.media.play().catch(()=>old.showChrome());announcement.textContent=text('항목을 열지 못했습니다. 다시 시도하세요.','Could not open this item. Try again.');}return false;
 }finally{if(pending===request){pending=null;sync();}}
}
function clearGesture(){
 const old=gesture;gesture=null;pressed.clear();
 if(old)try{if(old.stage.hasPointerCapture(old.id))old.stage.releasePointerCapture(old.id);}catch{}
}
function reset(){epoch++;pending?.cancel?.();pending=null;clearGesture();suppressClickUntil=0;group.remove();announcement.textContent='';}
viewer.addEventListener('pointerdown',e=>{
 if(e.pointerType!=='touch')return;
 if(gesture){pressed.add(e.pointerId);gesture.multitouch=true;return;}
 if(!preferences.swipe||!allowed()||pending||p()?.media?.tagName!=='VIDEO'||!e.target.closest('.sp-stage')||e.target.closest('button,input,select,textarea,[role="slider"]')||(global.visualViewport?.scale||1)>1.05)return;
 const stage=select('.sp-stage'),box=stage.getBoundingClientRect();
 if(e.clientX<box.left+24||e.clientX>box.right-24||e.clientY<box.top+24||e.clientY>box.bottom-24)return;
 pressed.add(e.pointerId);gesture={id:e.pointerId,stage,source:stamp(),epoch,width:box.width,x:e.clientX,y:e.clientY,dx:0,dy:0,started:performance.now(),multitouch:false,rejected:false,moved:false};
},{capture:true,passive:true});
viewer.addEventListener('pointermove',e=>{
 const g=gesture;if(!g||g.id!==e.pointerId)return;
 g.dx=e.clientX-g.x;g.dy=e.clientY-g.y;
 if(Math.hypot(g.dx,g.dy)>12)g.moved=true;
 if(Math.abs(g.dy)>24&&Math.abs(g.dy)>Math.abs(g.dx))g.rejected=true;
 if(g.moved&&!g.rejected&&!g.multitouch&&Math.abs(g.dx)>Math.abs(g.dy)*1.5){
  try{g.stage.setPointerCapture(e.pointerId);}catch{}
  e.preventDefault();
 }
},{capture:true,passive:false});
function end(e){
 const g=gesture;pressed.delete(e.pointerId);if(!g)return;
 if(g.id!==e.pointerId)return;
 g.dx=e.clientX-g.x;g.dy=e.clientY-g.y;
 const direction=swipeDirection({width:g.width,dx:g.dx,dy:g.dy,elapsed:performance.now()-g.started,cancelled:!preferences.swipe||e.type!=='pointerup'||g.rejected||g.source!==stamp()||g.epoch!==epoch||!allowed(),multitouch:g.multitouch});
 const moved=g.moved;clearGesture();
 if(moved){suppressClickUntil=performance.now()+600;e.preventDefault();}
 if(direction){e.stopImmediatePropagation();void navigate(direction);}
}
document.addEventListener('pointerup',end,{capture:true,passive:false});
document.addEventListener('pointercancel',end,{capture:true,passive:false});
viewer.addEventListener('lostpointercapture',e=>{if(gesture?.id===e.pointerId&&e.target===gesture.stage&&!gesture.stage.hasPointerCapture(e.pointerId)){gesture.rejected=true;clearGesture();}},{capture:true});
for(const event of ['click','dblclick'])viewer.addEventListener(event,e=>{
 if(performance.now()<suppressClickUntil&&!e.target.closest('button,input,select,textarea')){e.preventDefault();e.stopImmediatePropagation();}
},{capture:true});
document.addEventListener('keydown',e=>{
 if(!allowed()||e.defaultPrevented||e.ctrlKey||e.metaKey||e.altKey||e.target.closest('input,textarea,select,[contenteditable="true"]'))return;
 if(e.key==='['||e.key===']'){e.preventDefault();e.stopImmediatePropagation();void navigate(e.key==='['?-1:1);}
},true);
new MutationObserver(queue).observe(viewer,{attributes:true,attributeFilter:['class']});
new MutationObserver(rows=>{if(rows.some(r=>r.target===body))queue();}).observe(body,{childList:true});
document.addEventListener('visibilitychange',()=>{if(document.hidden)clearGesture();});
viewer.addEventListener('shnas-player-settings',event=>{if(event.detail?.open&&active())mountSettings(event.target.querySelector('.sp-settings'));});
global.ShNASMediaNavigation={navigate,sync,reset,math,mountSettings,get preferences(){return {...preferences};}};sync();
})(typeof window==='undefined'?globalThis:window);
