/* r213. Mobile media surface: two header actions, one-line playback, on-demand sheets.
 * Reuses existing file actions and player controls. No network or persistent storage.
 */
(()=>{
'use strict';
const viewer=document.getElementById('viewer');
if(!viewer||window.ShNASMediaFocus)return;
const $=selector=>viewer.querySelector(selector);
const touch=matchMedia('(any-pointer:coarse), (max-width:600px)');
const shell=$('.viewer-shell'),head=$('.viewer-head'),body=$('#viewerBody');
const more=document.createElement('button');more.id='viewerMore';more.className='icon-button mf-more';more.type='button';
more.setAttribute('aria-haspopup','dialog');more.setAttribute('aria-expanded','false');
more.innerHTML='<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="5" r="1.7" fill="currentColor"/><circle cx="12" cy="12" r="1.7" fill="currentColor"/><circle cx="12" cy="19" r="1.7" fill="currentColor"/></svg>';
$('.viewer-controls').append(more);
let key='',surface=null,enabled=false,timer=0,raf=0,panel=null,backdrop=null,inertNodes=[],keyboard=false,resetting=false,menuKey='',lastVisible=false;
const ko=()=>document.documentElement.lang.startsWith('ko');
const label=(a,b)=>ko()?a:b;
const player=()=>typeof viewerPlayer==='undefined'?null:viewerPlayer;
const identity=()=>[typeof sessionGeneration==='undefined'?0:sessionGeneration,typeof scope==='undefined'?'':scope,typeof viewerPath==='undefined'?'':viewerPath].join('\u0000');
const visible=()=>!viewer.classList.contains('hidden');
const isMedia=()=>!viewer.classList.contains('viewer-details')&&!!$('.sp-player[data-kind="video"],.siv-viewport');
function flag(node,name,value){if(node&&node.classList.contains(name)!==value)node.classList.toggle(name,value);}
function clearTimer(){if(timer)clearTimeout(timer);timer=0;}
function queueSync(){if(!raf)raf=requestAnimationFrame(()=>{raf=0;sync();});}
function activity(){if(!enabled||panel||resetting)return;clearTimer();timer=setTimeout(()=>{
 timer=0;if(!visible()||!enabled||panel||keyboard&&viewer.contains(document.activeElement))return;
 const p=player();if(p&&!p.media.paused)return; // The player owns the playing timer.
 hide();
},1800);}
function show(){if(!enabled)return;head.inert=false;flag(viewer,'viewer-chrome-on',true);flag(viewer,'viewer-chrome-hidden',false);player()?.showChrome();activity();}
function hide(){
 if(!enabled||panel||resetting)return;clearTimer();
 player()?.hideChrome();flag(viewer,'viewer-chrome-on',false);flag(viewer,'viewer-chrome-hidden',true);head.inert=true;lastVisible=false;
}
function focusRoot(){viewer.tabIndex=-1;viewer.focus({preventScroll:true});}
function savedInert(node){if(!node)return;inertNodes.push([node,node.inert]);node.inert=true;}
function clearMenu(restoreFocus=false){
 if(!panel)return false;
 const old=panel;panel=null;menuKey='';backdrop?.remove();backdrop=null;
 for(const [node,value]of inertNodes){if(node.isConnected)node.inert=value;}inertNodes=[];
 more.setAttribute('aria-expanded','false');more.removeAttribute('aria-controls');flag(viewer,'viewer-focus-menu-open',false);
 if(old.classList.contains('sp-settings')){
  old.classList.remove('mf-panel');old.removeAttribute('aria-modal');old.setAttribute('role','region');
  old.querySelector('.mf-file-actions')?.remove();old.querySelector('.mf-navigation-settings')?.remove();
 }else old.remove();
 if(!resetting&&old.classList.contains('sp-settings')&&old.hidden)player()?.showChrome();
 if(restoreFocus&&enabled&&visible()){show();more.focus({preventScroll:true});}
 return true;
}
function closeMenu(restoreFocus=true){
 if(!panel)return false;
 if(panel.classList.contains('sp-settings')){
  const p=player();if(p?.closeSettings){p.closeSettings(restoreFocus);if(panel)clearMenu(restoreFocus);}
  else clearMenu(restoreFocus);
 }else clearMenu(restoreFocus);
 return true;
}
function action(parent,name,text,run,disabled=false){
 const b=document.createElement('button');b.type='button';b.dataset.focusAction=name;b.className='mf-action';b.textContent=text;b.disabled=disabled;
 b.addEventListener('click',()=>{if(!enabled||!visible()||identity()!==menuKey||key!==menuKey){reset();return;}run();});parent.append(b);return b;
}
function activate(selector){const b=$(selector);if(b&&!b.disabled&&!b.classList.contains('hidden'))b.click();}
function fileActions(target){
 const content=document.createElement('div');content.className='mf-file-actions';
 const title=document.createElement('p');title.className='mf-filename';title.textContent=$('#viewerTitle')?.textContent||'';content.append(title);
 const fileRow=document.createElement('div');fileRow.className='mf-pair';content.append(fileRow);
 action(fileRow,'details',label('파일 정보','File information'),()=>{closeMenu(false);const info=$('#viewerInfo');if(info)info.click();else activate('[data-viewer-tab="details"]');queueSync();});
 action(fileRow,'download',label('다운로드','Download'),()=>{closeMenu(true);activate('#viewerDownload');},!!$('#viewerDownload')?.disabled);
 const files=window.ShNASViewerActions;
 if(files?.file()){
  // After this click has finished, or it would count as a click outside the new menu.
  action(fileRow,'file-menu',label('이름 변경·이동·공유…','Rename, move, share…'),()=>{closeMenu(false);setTimeout(()=>files.open(more),0);});
  if(files.writable())action(fileRow,'delete',label('삭제','Delete'),()=>{closeMenu(true);void files.remove();}).classList.add('mf-danger');
 }
 if(target.classList.contains('sp-settings'))target.querySelector('.sp-settings-head').after(content);else target.append(content);
 return content;
}
function beginMenu(target){
 if(!enabled||!visible()||player()?.controlsLocked)return;
 if(panel===target)return;
 clearMenu(false);clearTimer();menuKey=key;panel=target;
 panel.classList.add('mf-panel');panel.id=panel.id||'viewerFocusPanel';panel.setAttribute('role','dialog');panel.setAttribute('aria-modal','true');
 more.setAttribute('aria-controls',panel.id);more.setAttribute('aria-expanded','true');
 flag(viewer,'viewer-focus-menu-open',true);
 backdrop=document.createElement('div');backdrop.className='mf-backdrop';backdrop.setAttribute('aria-hidden','true');
 backdrop.addEventListener('pointerdown',e=>{e.preventDefault();e.stopPropagation();closeMenu(true);});
 target.before(backdrop);
 savedInert($('.mf-navigation'));savedInert(head);savedInert($('.sp-stage'));savedInert($('.sp-chrome'));savedInert($('.siv-viewport'));savedInert($('#viewerPrev'));savedInert($('#viewerNext'));
 fileActions(target);window.ShNASMediaNavigation?.mountSettings(target);
}
function openMenu(){
 sync();if(!enabled||!visible()||player()?.controlsLocked)return;
 if(panel){closeMenu(true);return;}
 show();clearTimer();
 const p=player();
 if(p?.media?.tagName==='VIDEO'){
  if(p.openSettings)p.openSettings(more);else $('.sp-more')?.click();
  const settings=$('.sp-settings');if(settings&&!settings.hidden)beginMenu(settings);
  return;
 }
 const sheet=document.createElement('section');sheet.className='mf-image-sheet';sheet.setAttribute('aria-label',label('사진 도구','Photo tools'));
 const top=document.createElement('div');top.className='mf-sheet-head';
 const title=document.createElement('strong');title.textContent=label('사진 도구','Photo tools');
 const close=document.createElement('button');close.type='button';close.className='mf-sheet-close';close.textContent='×';close.setAttribute('aria-label',label('메뉴 닫기','Close menu'));close.onclick=()=>closeMenu(true);
 top.append(title,close);sheet.append(top);shell.append(sheet);beginMenu(sheet);
 const tools=document.createElement('div');tools.className='mf-image-actions';sheet.append(tools);
 for(const [name,a,b]of [['fit','화면 맞춤','Fit to screen'],['actual','원본 크기','Actual size'],['out','축소 −','Zoom out −'],['in','확대 +','Zoom in +'],['rotate','90° 회전','Rotate 90°']]){
  const source=$('[data-image-action="'+name+'"]');
  action(tools,name,label(a,b),()=>{source?.click();closeMenu(true);},!source||source.disabled);
 }
 action(tools,'fullscreen',label('전체 화면','Fullscreen'),()=>{closeMenu(true);activate('#viewerFullscreen');});
 close.focus({preventScroll:true});
}
more.onclick=e=>{e.stopPropagation();openMenu();};
function reset({preserveNavigation=false}={}){
 if(resetting)return;resetting=true;if(!preserveNavigation)window.ShNASMediaNavigation?.reset();clearTimer();closeMenu(false);clearMenu(false);key='';surface=null;enabled=false;
 flag(viewer,'viewer-media-focus',false);flag(viewer,'viewer-focus-menu-open',false);head.inert=false;more.setAttribute('aria-expanded','false');lastVisible=false;resetting=false;
}
function sync(){
 if(resetting)return;
 const nextEnabled=touch.matches&&visible()&&isMedia();
 const nextSurface=$('.sp-player[data-kind="video"],.siv-viewport');
 const nextKey=identity();
 if(!nextEnabled){if(enabled||panel)reset({preserveNavigation:visible()&&body.classList.contains('viewer-media-loading')});return;}
 const fresh=!enabled||nextKey!==key||nextSurface!==surface;
 if(fresh)closeMenu(false);
 enabled=true;key=nextKey;surface=nextSurface;flag(viewer,'viewer-media-focus',true);
 more.setAttribute('aria-label',label('미디어 더보기','More media options'));more.title=label('더보기','More');
 viewer.dataset.mediaKeyboard=String(keyboard);
 if(fresh){if(!keyboard)focusRoot();hide();}
 const isVisible=viewer.classList.contains('viewer-chrome-on');
 if(!panel)head.inert=!isVisible;
 if(isVisible&&!lastVisible)activity();lastVisible=isVisible;window.ShNASMediaNavigation?.sync();
}
viewer.addEventListener('shnas-player-settings',event=>{
 const settings=event.target.querySelector('.sp-settings');
 if(event.detail?.open){sync();if(enabled&&settings)beginMenu(settings);}
 else if(panel===settings)clearMenu(false);
});
// Pointer focus must not reveal the chrome before the same tap toggles it.
// Keyboard focus still announces controls and suspends auto-hide.
viewer.addEventListener('focusin',event=>{
 if(panel&&panel.contains(event.target)){event.stopImmediatePropagation();return;}
 if(enabled&&!keyboard&&(event.target===viewer||event.target.matches?.('.siv-viewport,.sp-player')))event.stopImmediatePropagation();
},true);
viewer.addEventListener('pointerdown',event=>{
 if(!enabled)return;keyboard=false;viewer.dataset.mediaKeyboard='false';
 if(!panel&&!event.target.closest('button,input,select,textarea')){focusRoot();activity();}
},{capture:true,passive:true});
viewer.addEventListener('pointerup',()=>{if(enabled&&!panel)activity();},{passive:true});
document.addEventListener('keydown',event=>{
 if(!enabled||!visible())return;
 if(event.key==='Tab'){
  keyboard=true;viewer.dataset.mediaKeyboard='true';clearTimer();if(!panel)show();
  const area=panel||viewer;
  const candidates=[...area.querySelectorAll('button:not(:disabled),input:not(:disabled),select:not(:disabled),[tabindex="0"]')].filter(n=>!n.closest('[inert]')&&n.getClientRects().length&&getComputedStyle(n).visibility!=='hidden');
  if(candidates.length){const index=candidates.indexOf(document.activeElement);if(index<0||event.shiftKey&&index===0||!event.shiftKey&&index===candidates.length-1){event.preventDefault();candidates[event.shiftKey?candidates.length-1:0].focus();}}
  event.stopImmediatePropagation();return;
 }
 if(panel){
  if(event.key==='Escape'){event.preventDefault();closeMenu(true);}
  event.stopImmediatePropagation();
 }
},true);
const priorBack=window.shnasHandleMediaBack;
window.shnasHandleMediaBack=()=>{
 if(document.getElementById('rowMenu')){closeRowMenu();return true;}
 if(panel){closeMenu(true);return true;}
 if(visible()&&player()?.closeSettings?.())return true;
 if(typeof priorBack==='function')return priorBack();
 if(!visible())return false;
 if(player()?.controlsLocked){player().setControlsLocked(false);return true;}
 if(typeof viewerFullscreenActive==='function'&&viewerFullscreenActive()){void toggleViewerFullscreen();return true;}
 if(typeof closeViewer==='function'){closeViewer();return true;}return false;
};
new MutationObserver(queueSync).observe(viewer,{attributes:true,attributeFilter:['class']});
new MutationObserver(records=>{if(records.some(r=>r.target===body||[...r.addedNodes,...r.removedNodes].some(n=>n.nodeType===1&&n.matches?.('.sp-player,.siv-viewport'))))queueSync();}).observe(body,{childList:true,subtree:true});
touch.addEventListener?.('change',queueSync);
window.addEventListener('resize',queueSync,{passive:true});
document.addEventListener('visibilitychange',()=>{if(document.hidden)clearTimer();else queueSync();});
window.ShNASMediaFocus={reset,activity,openMenu,closeMenu,beforeRender(){if(panel)closeMenu(false);queueSync();},sync};
sync();
})();
