// A first-party media player. The browser's native controls cannot be styled,
// differ per engine, and their own fullscreen button competes with the viewer's
// fullscreen state; owning the chrome is what lets idle auto-hide, edge-only
// navigation and vault streaming behave the same way on every platform.
(function(){
const SVG_NS='http://www.w3.org/2000/svg';
const ICONS={
 play:[{d:'M8 5.5v13l11-6.5z',f:1}],
 pause:[{d:'M7.5 5.5h3.4v13H7.5zM13.1 5.5h3.4v13h-3.4z',f:1}],
 replay:[{d:'M12 6.2V3.1L7.2 7.9 12 12.7V9.6a4.4 4.4 0 1 1-4.4 4.4H5.4A6.6 6.6 0 1 0 12 6.2z',f:1}],
 back:[{d:'M11.4 17.4V6.6L3.2 12zM20.4 17.4V6.6L12.2 12z',f:1}],
 fwd:[{d:'M12.6 6.6v10.8L20.8 12zM3.6 6.6v10.8L11.8 12z',f:1}],
 volHigh:[{d:'M4.6 9.4h2.9L11.4 6v12L7.5 14.6H4.6z',f:1},{d:'M14.8 9.4a3.7 3.7 0 0 1 0 5.2M17.4 6.9a7.2 7.2 0 0 1 0 10.2',s:1}],
 volLow:[{d:'M4.6 9.4h2.9L11.4 6v12L7.5 14.6H4.6z',f:1},{d:'M14.8 9.4a3.7 3.7 0 0 1 0 5.2',s:1}],
 volMute:[{d:'M4.6 9.4h2.9L11.4 6v12L7.5 14.6H4.6z',f:1},{d:'M15.2 9.6l4.8 4.8m0-4.8l-4.8 4.8',s:1}],
 pip:[{d:'M3.7 5.3h16.6v13.4H3.7z',s:1},{d:'M12.5 12.3h6.5v5h-6.5z',f:1}],
 full:[{d:'M9.2 4.4H4.4v4.8M14.8 4.4h4.8v4.8M14.8 19.6h4.8v-4.8M9.2 19.6H4.4v-4.8',s:1}],
 exitFull:[{d:'M4.4 9.2h4.8V4.4M19.6 9.2h-4.8V4.4M19.6 14.8h-4.8v4.8M4.4 14.8h4.8v4.8',s:1}],
 lock:[{d:'M7.1 10V7.8a4.9 4.9 0 0 1 9.8 0V10M5.5 10h13v10h-13z',s:1},{d:'M12 14v2.8',s:1}],
 unlock:[{d:'M16.9 10V7.8a4.9 4.9 0 0 0-9.1-2.5M5.5 10h13v10h-13z',s:1},{d:'M12 14v2.8',s:1}],
 rotation:[{d:'M7.2 5.6A8.1 8.1 0 0 1 19 9.3M16.6 5.7L19 9.3l-4.2.8M16.8 18.4A8.1 8.1 0 0 1 5 14.7M7.4 18.3L5 14.7l4.2-.8',s:1}],
 rotationLock:[{d:'M7.2 5.6A8.1 8.1 0 0 1 19 9.3M16.6 5.7L19 9.3l-4.2.8M7.5 14.1h7v5.3h-7zM9 14.1v-1a2 2 0 0 1 4 0v1',s:1}]
};
const RATES=[0.25,0.5,0.75,1,1.25,1.5,1.75,2];
const IDLE_MS=2600;
const SKIP_SECONDS=10;
function coarsePointer(){try{return matchMedia('(hover:none)').matches}catch{return false}}
function icon(name){
 const svg=document.createElementNS(SVG_NS,'svg');
 svg.setAttribute('viewBox','0 0 24 24');svg.setAttribute('aria-hidden','true');
 for(const spec of ICONS[name]||[]){
  const path=document.createElementNS(SVG_NS,'path');
  path.setAttribute('d',spec.d);
  if(spec.f)path.setAttribute('fill','currentColor');
  else{path.setAttribute('fill','none');path.setAttribute('stroke','currentColor');path.setAttribute('stroke-width','1.9');path.setAttribute('stroke-linecap','round');path.setAttribute('stroke-linejoin','round')}
  svg.append(path);
 }
 return svg;
}
function setIconOf(button,name){
 const next=icon(name);
 const current=button.querySelector('svg');
 if(current)current.replaceWith(next);else button.prepend(next);
}
function iconButton(cls,name,label){
 const el=document.createElement('button');
 el.type='button';el.className='sp-btn '+cls;el.tabIndex=0;
 el.append(icon(name));
 if(label){el.setAttribute('aria-label',label);el.title=label}
 return el;
}
function clock(value){
 const seconds=Number.isFinite(value)&&value>0?Math.floor(value):0;
 const hours=Math.floor(seconds/3600),minutes=Math.floor(seconds%3600/60),rest=seconds%60;
 const pad=n=>String(n).padStart(2,'0');
 return hours?hours+':'+pad(minutes)+':'+pad(rest):minutes+':'+pad(rest);
}
function create(host,options={}){
 const kind=options.kind==='audio'?'audio':'video';
 const say=key=>String(options.strings?.[key]??key);
 const root=document.createElement('div');
 root.className='sp-player';
 root.dataset.kind=kind;
 root.dataset.pointer=coarsePointer()?'coarse':'fine';
 const stage=document.createElement('div');stage.className='sp-stage';
 const media=document.createElement(kind);
 media.className='sp-media';
 media.controls=false;
 media.preload=options.preload||'metadata';
 if(kind==='video'){media.playsInline=true;media.setAttribute('playsinline','');media.setAttribute('webkit-playsinline','')}
 if(options.label)media.setAttribute('aria-label',options.label);
 if(options.poster&&kind==='video')media.poster=options.poster;
 const spinner=document.createElement('div');spinner.className='sp-spinner';spinner.setAttribute('aria-hidden','true');
 const bigPlay=iconButton('sp-bigplay','play',say('play'));
 const hintBack=document.createElement('div');hintBack.className='sp-hint sp-hint-back';hintBack.setAttribute('aria-hidden','true');
 const hintForward=document.createElement('div');hintForward.className='sp-hint sp-hint-fwd';hintForward.setAttribute('aria-hidden','true');
 const hintBackLabel=document.createElement('strong');hintBackLabel.textContent=say('back10');hintBack.append(icon('back'),hintBackLabel);
 const hintForwardLabel=document.createElement('strong');hintForwardLabel.textContent=say('forward10');hintForward.append(icon('fwd'),hintForwardLabel);
 const status=document.createElement('div');status.className='sp-status hidden';status.setAttribute('role','status');status.setAttribute('aria-live','polite');
 const statusText=document.createElement('strong');
 const statusBar=document.createElement('progress');statusBar.max=1;statusBar.removeAttribute('value');
 const statusNote=document.createElement('small');
 status.append(statusText,statusBar,statusNote);
 stage.append(media,spinner,hintBack,hintForward,status);
 if(kind==='video')stage.append(bigPlay);
 const chrome=document.createElement('div');chrome.className='sp-chrome';
 const scrub=document.createElement('div');
 scrub.className='sp-scrub';scrub.tabIndex=0;
 scrub.setAttribute('role','slider');scrub.setAttribute('aria-label',say('seek'));
 scrub.setAttribute('aria-valuemin','0');scrub.setAttribute('aria-valuemax','0');scrub.setAttribute('aria-valuenow','0');
 const track=document.createElement('div');track.className='sp-track';
 const buffered=document.createElement('div');buffered.className='sp-buffered';
 const played=document.createElement('div');played.className='sp-played';
 const knob=document.createElement('div');knob.className='sp-knob';
 track.append(buffered,played,knob);
 const tip=document.createElement('div');tip.className='sp-tip';
 // The tip carries a frame as well as a clock. A canvas is used rather than a
 // second visible video so the preview cannot make its own network requests or
 // flash a half-decoded picture while seeking.
 const tipShot=document.createElement('canvas');tipShot.className='sp-tip-shot';tipShot.width=160;tipShot.height=90;
 const tipClock=document.createElement('span');tipClock.className='sp-tip-clock';
 tip.append(tipShot,tipClock);
 scrub.append(track,tip);
 const row=document.createElement('div');row.className='sp-row';
 const play=iconButton('sp-play','play',say('play'));
 const back=iconButton('sp-back','back',say('back10'));
 const forward=iconButton('sp-fwd','fwd',say('forward10'));
 const volumeWrap=document.createElement('div');volumeWrap.className='sp-volume';
 const mute=iconButton('sp-mute','volHigh',say('mute'));
 const volume=document.createElement('input');
 volume.type='range';volume.className='sp-volume-slider';volume.min='0';volume.max='1';volume.step='0.02';volume.value='1';
 volume.setAttribute('aria-label',say('volume'));
 volumeWrap.append(mute,volume);
 const time=document.createElement('span');time.className='sp-time';
 const timeNow=document.createElement('span');timeNow.className='sp-time-now';timeNow.textContent='0:00';
 const timeSep=document.createElement('span');timeSep.className='sp-time-sep';timeSep.textContent='/';
 const timeTotal=document.createElement('span');timeTotal.className='sp-time-total';timeTotal.textContent='0:00';
 time.append(timeNow,timeSep,timeTotal);
 const spacer=document.createElement('span');spacer.className='sp-spacer';
 const rate=document.createElement('select');
 rate.className='sp-btn sp-rate';
 for(const value of RATES){const item=document.createElement('option');item.value=String(value);item.textContent=value+'×';rate.append(item)}
 rate.value='1';
 rate.setAttribute('aria-label',say('speed'));rate.title=say('speed');
 const pip=iconButton('sp-pip','pip',say('pip'));
 const full=iconButton('sp-full','full',say('fullscreen'));
 const controlsLock=iconButton('sp-lock','lock',say('lockControls'));
 const controlsUnlock=iconButton('sp-unlock','unlock',say('unlockControls'));
 const rotation=iconButton('sp-rotation','rotation',say('lockRotation'));
 const touchMode=coarsePointer(),orientationSupported=kind==='video'&&touchMode&&typeof screen!=='undefined'&&typeof screen.orientation?.lock==='function';
 row.append(play,back,forward,volumeWrap,time,spacer,rate);
 if(kind==='video'){
  if(touchMode)row.append(controlsLock);
  // Keep the control in the same place on every phone. Unsupported browsers
  // explain the limitation when it is tapped instead of making the layout jump
  // between devices and leaving the feature undiscoverable.
  if(touchMode)row.append(rotation);
  if(document.pictureInPictureEnabled)row.append(pip);
  row.append(full);
 }
 chrome.append(scrub,row);
 if(kind==='video'&&touchMode)stage.append(controlsUnlock);
 root.append(stage,chrome);

 let stageClickTimer=0,idleTimer=0,scrubbing=false,pointerInChrome=false,destroyed=false,hintTimer=0,lastTap=0,lastTapSide='',controlsLocked=false,orientationLocked=false,wakeSentinel=null,wakeRequest=null,wakeEpoch=0;
 const idleAllowed=()=>kind==='video'&&!media.paused&&!media.ended&&!scrubbing&&!pointerInChrome;
 function announceChrome(visible){try{options.onChromeChange?.(visible)}catch{}}
 function showChrome(){
  if(destroyed||controlsLocked)return;
  if(root.classList.contains('sp-idle')){root.classList.remove('sp-idle');announceChrome(true)}
  if(idleTimer)clearTimeout(idleTimer);
  idleTimer=setTimeout(()=>{if(idleAllowed()){root.classList.add('sp-idle');announceChrome(false)}},IDLE_MS);
 }
 function hideChromeNow(){
  if(destroyed||kind!=='video')return;
  if(idleTimer)clearTimeout(idleTimer);
  if(!root.classList.contains('sp-idle')){root.classList.add('sp-idle');announceChrome(false)}
 }
 function duration(){const value=Number(media.duration);return Number.isFinite(value)&&value>0?value:0}
 function syncPlayIcons(){
  const paused=media.paused||media.ended;
  const name=media.ended?'replay':paused?'play':'pause';
  setIconOf(play,name);setIconOf(bigPlay,name);
  const label=media.ended?say('replay'):paused?say('play'):say('pause');
  for(const button of [play,bigPlay]){button.setAttribute('aria-label',label);button.title=label}
  root.classList.toggle('sp-paused',paused);
  if(paused)showChrome();
 }
 function syncVolumeIcons(){
  const level=media.muted?0:media.volume;
  setIconOf(mute,level<=0?'volMute':level<0.5?'volLow':'volHigh');
  const label=media.muted||level<=0?say('unmute'):say('mute');
  mute.setAttribute('aria-label',label);mute.title=label;
  mute.setAttribute('aria-pressed',String(media.muted||level<=0));
  volume.value=String(level);
  root.style.setProperty('--sp-volume',(level*100).toFixed(1)+'%');
 }
 function syncBuffered(){
  const total=duration();
  buffered.replaceChildren();
  if(!total||!media.buffered?.length)return;
  for(let index=0;index<media.buffered.length;index++){
   let start,end;
   try{start=media.buffered.start(index);end=media.buffered.end(index)}catch{continue}
   const segment=document.createElement('span');
   segment.style.left=(Math.max(0,start)/total*100).toFixed(3)+'%';
   segment.style.width=(Math.max(0,end-start)/total*100).toFixed(3)+'%';
   buffered.append(segment);
  }
 }
 function syncProgress(){
  const total=duration(),current=Math.max(0,Number(media.currentTime)||0);
  const ratio=total?Math.min(1,current/total):0;
  played.style.width=(ratio*100).toFixed(3)+'%';
  knob.style.left=(ratio*100).toFixed(3)+'%';
  timeNow.textContent=clock(current);
  timeTotal.textContent=clock(total);
  scrub.setAttribute('aria-valuemax',String(Math.round(total)));
  scrub.setAttribute('aria-valuenow',String(Math.round(current)));
  scrub.setAttribute('aria-valuetext',clock(current));
  root.classList.toggle('sp-unseekable',!total);
  syncBuffered();
 }
 function ratioFromEvent(event){
  const box=track.getBoundingClientRect();
  if(box.width<=0)return 0;
  return Math.max(0,Math.min(1,(event.clientX-box.left)/box.width));
 }
 function seekToRatio(ratio){
  const total=duration();
  if(!total)return;
  try{media.currentTime=Math.max(0,Math.min(total-0.05,ratio*total))}catch{}
 }
 function showTip(ratio){
  const total=duration();
  tipClock.textContent=clock(ratio*total);
  // Keep the tip inside the bar. Without this the preview is cut off at both
  // ends of a video, which is exactly where people scrub most.
  const box=track.getBoundingClientRect(),half=tip.offsetWidth/2;
  const pixels=ratio*box.width;
  const clamped=box.width>0&&half>0?Math.max(half,Math.min(box.width-half,pixels)):pixels;
  tip.style.left=(box.width>0?(clamped/box.width)*100:ratio*100).toFixed(3)+'%';
  requestPreviewFrame(ratio*total);
 }
 // Frame preview. One detached decoder is reused for every hover; it shares the
 // media URL, so for vault items it rides the same worker stream and asks for
 // Range bytes instead of the whole file. Seeks are coalesced: while one is in
 // flight the newest requested time is remembered and run next, so dragging the
 // pointer does not queue dozens of decodes.
 let previewVideo=null,previewBusy=false,previewWanted=-1,previewReady=false,previewFailed=false;
 function previewSource(){return media.currentSrc||media.src||''}
 function ensurePreviewVideo(){
  if(previewFailed||kind!=='video')return null;
  const source=previewSource();
  if(!source)return null;
  if(previewVideo&&previewVideo.dataset.source===source)return previewVideo;
  if(previewVideo){try{previewVideo.removeAttribute('src');previewVideo.load()}catch{}}
  previewReady=false;
  const video=document.createElement('video');
  video.muted=true;video.playsInline=true;video.preload='metadata';video.crossOrigin=media.crossOrigin;
  video.dataset.source=source;
  video.addEventListener('loadeddata',()=>{previewReady=true},{once:true});
  video.addEventListener('error',()=>{previewFailed=true;root.classList.remove('sp-tip-ready')},{once:true});
  video.src=source;
  previewVideo=video;
  return video;
 }
 function requestPreviewFrame(seconds){
  if(!Number.isFinite(seconds))return;
  previewWanted=seconds;
  drawPreviewFrame();
 }
 async function drawPreviewFrame(){
  if(previewBusy||previewWanted<0)return;
  const video=ensurePreviewVideo();
  if(!video)return;
  const wanted=previewWanted;previewWanted=-1;previewBusy=true;
  try{
   if(!previewReady)await new Promise(resolve=>{
    if(previewReady||video.readyState>=2){resolve();return}
    const done=()=>{clearTimeout(timer);video.removeEventListener('loadeddata',done);resolve()};
    const timer=setTimeout(done,3000);
    video.addEventListener('loadeddata',done);
   });
   if(destroyed||previewFailed)return;
   const total=Number(video.duration)||duration();
   if(!total)return;
   video.currentTime=Math.max(0,Math.min(total-0.05,wanted));
   await new Promise(resolve=>{
    const done=()=>{clearTimeout(timer);video.removeEventListener('seeked',done);resolve()};
    const timer=setTimeout(done,1200);
    video.addEventListener('seeked',done);
   });
   if(destroyed||previewFailed)return;
   const width=video.videoWidth,height=video.videoHeight;
   if(!width||!height)return;
   const ratio=height/width;
   tipShot.width=160;tipShot.height=Math.max(48,Math.round(160*ratio));
   const context=tipShot.getContext('2d',{alpha:false});
   if(!context)return;
   context.drawImage(video,0,0,tipShot.width,tipShot.height);
   root.classList.add('sp-tip-ready');
  }catch{}
  finally{
   previewBusy=false;
   if(previewWanted>=0&&!destroyed)drawPreviewFrame();
  }
 }
 function releasePreview(){
  previewWanted=-1;previewReady=false;
  if(previewVideo){try{previewVideo.removeAttribute('src');previewVideo.load()}catch{}previewVideo=null}
  root.classList.remove('sp-tip-ready');
 }
 function nudge(seconds){
  if(controlsLocked)return;
  const total=duration();
  const target=Math.max(0,(Number(media.currentTime)||0)+seconds);
  try{media.currentTime=total?Math.min(total-0.05,target):target}catch{}
  const node=seconds<0?hintBack:hintForward;
  (seconds<0?hintBackLabel:hintForwardLabel).textContent=say(seconds<0?'back10':'forward10');
  node.classList.remove('sp-hint-on');void node.offsetWidth;
  node.classList.add('sp-hint-on');
  if(hintTimer)clearTimeout(hintTimer);
  hintTimer=setTimeout(()=>{hintBack.classList.remove('sp-hint-on');hintForward.classList.remove('sp-hint-on')},760);
  showChrome();
 }
 function toggle(){
  if(controlsLocked)return;
  if(media.ended){try{media.currentTime=0}catch{}}
  if(media.paused)media.play().catch(()=>{});else media.pause();
 }
 function cycleRate(step=1){
  const index=RATES.indexOf(media.playbackRate);
  const next=RATES[((index<0?RATES.indexOf(1):index)+step+RATES.length)%RATES.length];
  media.playbackRate=next;
  rate.value=String(next);
  showChrome();
 }
 function fullscreenTarget(){return options.fullscreenTarget?.()||root}
 function fullscreenActive(){
  if(typeof options.isFullscreen==='function')return !!options.isFullscreen();
  return !!(document.fullscreenElement||document.webkitFullscreenElement);
 }
 function syncFullscreenIcon(){
  const active=fullscreenActive();
  setIconOf(full,active?'exitFull':'full');
  const label=active?say('exitFullscreen'):say('fullscreen');
  full.setAttribute('aria-label',label);full.title=label;
  full.setAttribute('aria-pressed',String(active));
  root.classList.toggle('sp-fullscreen',active);
  if(!active&&orientationLocked)releaseOrientation();
 }
 async function toggleFullscreen(){
  if(typeof options.onFullscreen==='function'){await options.onFullscreen();syncFullscreenIcon();return}
  const target=fullscreenTarget();
  try{
   if(fullscreenActive()){await (document.exitFullscreen?.()||Promise.resolve())}
   else{const request=target.requestFullscreen||target.webkitRequestFullscreen;if(request)await request.call(target,{navigationUI:'hide'})}
  }catch{}
  syncFullscreenIcon();
 }
 function syncControlsLock(moveFocus=false){
  root.classList.toggle('sp-controls-locked',controlsLocked);
  controlsLock.setAttribute('aria-pressed',String(controlsLocked));
  controlsUnlock.setAttribute('aria-pressed',String(controlsLocked));
  if(controlsLocked){if(moveFocus)controlsUnlock.focus();hideChromeNow()}
  else{showChrome();if(moveFocus)controlsLock.focus()}
 }
 function setControlsLocked(value){controlsLocked=!!value;syncControlsLock(true)}
 function syncRotation(){
  setIconOf(rotation,orientationLocked?'rotationLock':'rotation');
  const label=say(orientationLocked?'unlockRotation':'lockRotation');rotation.setAttribute('aria-label',label);rotation.title=label;rotation.setAttribute('aria-pressed',String(orientationLocked));
  rotation.dataset.supported=String(orientationSupported);
 }
 function releaseOrientation(){
  if(!orientationLocked)return;
  try{screen.orientation?.unlock?.()}catch{}
  orientationLocked=false;syncRotation();
 }
 async function toggleOrientation(){
  if(!orientationSupported){try{options.onNotice?.(say('rotationUnavailable'),true)}catch{}return}
  if(orientationLocked){releaseOrientation();showChrome();return}
  try{
   if(!fullscreenActive())await toggleFullscreen();
   const landscape=(Number(media.videoWidth)||0)>=(Number(media.videoHeight)||1);
   await screen.orientation.lock(landscape?'landscape':'portrait');orientationLocked=true;syncRotation();showChrome();
  }catch{try{options.onNotice?.(say('rotationUnavailable'),true)}catch{}syncRotation()}
 }
 function releaseWakeLock(){
  wakeEpoch++;
  const sentinel=wakeSentinel;wakeSentinel=null;wakeRequest=null;
  if(sentinel&&!sentinel.released)try{sentinel.release().catch(()=>{})}catch{}
 }
 function acquireWakeLock(){
  if(kind!=='video'||destroyed||media.paused||media.ended||document.visibilityState!=='visible'||!navigator.wakeLock?.request||wakeSentinel||wakeRequest)return;
  const epoch=wakeEpoch;
  wakeRequest=navigator.wakeLock.request('screen').then(sentinel=>{
   wakeRequest=null;if(epoch!==wakeEpoch||destroyed||media.paused||media.ended||document.visibilityState!=='visible'){try{sentinel.release().catch(()=>{})}catch{}return}
   wakeSentinel=sentinel;sentinel.addEventListener?.('release',()=>{if(wakeSentinel===sentinel)wakeSentinel=null},{once:true});
  }).catch(()=>{wakeRequest=null});
 }
 const onVisibilityChange=()=>{if(document.visibilityState==='visible')acquireWakeLock();else releaseWakeLock()};
 const onFullscreenChange=()=>{if(!fullscreenActive())releaseOrientation();syncFullscreenIcon()};

 play.onclick=()=>{toggle();showChrome()};
 bigPlay.onclick=event=>{event.stopPropagation();toggle();showChrome()};
 back.onclick=()=>nudge(-SKIP_SECONDS);
 forward.onclick=()=>nudge(SKIP_SECONDS);
 mute.onclick=()=>{media.muted=!media.muted;if(!media.muted&&media.volume<=0)media.volume=0.5;showChrome()};
 volume.oninput=()=>{media.volume=Number(volume.value);media.muted=media.volume<=0;showChrome()};
 rate.onchange=()=>{media.playbackRate=Number(rate.value);showChrome()};
 controlsLock.onclick=()=>setControlsLocked(true);
 controlsUnlock.onclick=event=>{event.stopPropagation();setControlsLocked(false)};
 rotation.onclick=()=>{void toggleOrientation()};
 pip.onclick=async()=>{
  try{if(document.pictureInPictureElement===media)await document.exitPictureInPicture();else await media.requestPictureInPicture()}catch{}
 };
 full.onclick=()=>{toggleFullscreen()};

 scrub.addEventListener('pointerleave',()=>{root.classList.remove('sp-tip-on')});
 scrub.addEventListener('pointerenter',event=>{
  if(event.pointerType==='touch'||!duration())return;
  root.classList.add('sp-tip-on');
  showTip(ratioFromEvent(event));
 });
 scrub.addEventListener('pointerdown',event=>{
  if(!duration())return;
  scrubbing=true;root.classList.add('sp-scrubbing');
  try{scrub.setPointerCapture(event.pointerId)}catch{}
  const ratio=ratioFromEvent(event);seekToRatio(ratio);showTip(ratio);showChrome();
  event.preventDefault();
 });
 scrub.addEventListener('pointermove',event=>{
  if(!duration())return;
  const ratio=ratioFromEvent(event);showTip(ratio);
  if(scrubbing){seekToRatio(ratio);showChrome()}
 });
 const endScrub=event=>{
  if(!scrubbing)return;
  scrubbing=false;root.classList.remove('sp-scrubbing');
  try{scrub.releasePointerCapture(event.pointerId)}catch{}
  showChrome();
 };
 scrub.addEventListener('pointerup',endScrub);
 scrub.addEventListener('pointercancel',endScrub);
 scrub.addEventListener('keydown',event=>{
  const total=duration();
  if(!total)return;
  const key=event.key;
  if(key==='ArrowLeft'){event.preventDefault();event.stopPropagation();nudge(-5)}
  else if(key==='ArrowRight'){event.preventDefault();event.stopPropagation();nudge(5)}
  else if(key==='Home'){event.preventDefault();event.stopPropagation();seekToRatio(0)}
  else if(key==='End'){event.preventDefault();event.stopPropagation();seekToRatio(0.999)}
 });

 chrome.addEventListener('pointerenter',()=>{pointerInChrome=true;showChrome()});
 chrome.addEventListener('pointerleave',()=>{pointerInChrome=false;showChrome()});
 chrome.addEventListener('focusin',()=>{pointerInChrome=true;showChrome()});
 chrome.addEventListener('focusout',()=>{pointerInChrome=false;showChrome()});
 root.addEventListener('pointermove',event=>{if(event.pointerType!=='touch')showChrome()},{passive:true});

 // A tap in the middle asks for the chrome; a double tap near an edge seeks, the
 // way a phone video app behaves. A desktop click just toggles playback.
 stage.addEventListener('click',event=>{
  if(event.target.closest('.sp-bigplay'))return;
  if(kind!=='video')return;
  if(controlsLocked)return;
  const box=stage.getBoundingClientRect();
  if(box.width<=0)return;
  const offset=(event.clientX-box.left)/box.width;
  const touchLike=event.sourceCapabilities?event.sourceCapabilities.firesTouchEvents:(event.pointerType?event.pointerType==='touch':coarsePointer());
  const side=offset<0.3?'left':offset>0.7?'right':'center';
  const now=Date.now();
  if(touchLike&&side!=='center'&&now-lastTap<380&&lastTapSide===side){
   lastTap=0;lastTapSide='';
   nudge(side==='left'?-SKIP_SECONDS:SKIP_SECONDS);
   return;
  }
  lastTap=now;lastTapSide=side;
  if(!touchLike){
   clearTimeout(stageClickTimer);stageClickTimer=0;
   if(event.detail>1)return;
   stageClickTimer=setTimeout(()=>{stageClickTimer=0;if(!destroyed){toggle();showChrome()}},300);
   return;
  }
  const hidden=root.classList.contains('sp-idle');
  if(hidden)showChrome();else hideChromeNow();
  try{options.onCenterTap?.(hidden)}catch{}
 });
 stage.addEventListener('dblclick',event=>{
  if(kind!=='video'||event.sourceCapabilities?.firesTouchEvents||controlsLocked||event.target.closest('button,input,select'))return;
  clearTimeout(stageClickTimer);stageClickTimer=0;
  event.preventDefault();
  toggleFullscreen();
 });

 const onWaiting=()=>{root.classList.add('sp-loading')};
 const onReady=()=>{if(media.readyState>=2)root.classList.remove('sp-loading','sp-failed');syncProgress()};
 media.addEventListener('loadstart',onWaiting);
 media.addEventListener('waiting',onWaiting);
 media.addEventListener('stalled',onWaiting);
 media.addEventListener('seeking',onWaiting);
 media.addEventListener('canplay',onReady);
 media.addEventListener('playing',onReady);
 media.addEventListener('seeked',onReady);
 media.addEventListener('loadedmetadata',syncProgress);
 media.addEventListener('loadeddata',onReady);
 media.addEventListener('durationchange',syncProgress);
 media.addEventListener('timeupdate',syncProgress);
 media.addEventListener('progress',syncBuffered);
 media.addEventListener('play',()=>{syncPlayIcons();showChrome();acquireWakeLock()});
 media.addEventListener('pause',()=>{syncPlayIcons();releaseWakeLock()});
 media.addEventListener('ended',()=>{syncPlayIcons();showChrome();releaseWakeLock()});
 media.addEventListener('volumechange',syncVolumeIcons);
 media.addEventListener('ratechange',()=>{rate.value=String(media.playbackRate)});
 media.addEventListener('error',()=>{root.classList.remove('sp-loading');root.classList.add('sp-failed')});
 media.addEventListener('enterpictureinpicture',()=>root.classList.add('sp-pip-on'));
 media.addEventListener('leavepictureinpicture',()=>root.classList.remove('sp-pip-on'));
 document.addEventListener('visibilitychange',onVisibilityChange);
 document.addEventListener('fullscreenchange',onFullscreenChange);
 document.addEventListener('webkitfullscreenchange',onFullscreenChange);

 host.append(root);
 syncPlayIcons();syncVolumeIcons();syncProgress();syncFullscreenIcon();syncControlsLock();syncRotation();showChrome();
 if(options.src)media.src=options.src;

 return {
  root,media,
  showChrome,hideChrome:hideChromeNow,
  syncFullscreen:syncFullscreenIcon,
  toggle,nudge,cycleRate,toggleFullscreen,setControlsLocked,toggleOrientation,
  setSource(src){if(src){releasePreview();media.src=src}},
  status(headline,note,done,total){
   status.classList.remove('hidden');
   statusText.textContent=headline||'';
   statusNote.textContent=note||'';
   statusNote.classList.toggle('hidden',!note);
   if(total>0){statusBar.max=total;statusBar.value=Math.max(0,Math.min(total,done||0));statusBar.classList.remove('hidden')}
   else{statusBar.removeAttribute('value');statusBar.classList.toggle('hidden',!headline)}
  },
  clearStatus(){status.classList.add('hidden')},
  fail(message){root.classList.remove('sp-loading');root.classList.add('sp-failed');this.status(message,'',0,0);statusBar.classList.add('hidden')},
  destroy(){
   destroyed=true;
   if(stageClickTimer)clearTimeout(stageClickTimer);
   if(idleTimer)clearTimeout(idleTimer);
   if(hintTimer)clearTimeout(hintTimer);
   releaseWakeLock();releaseOrientation();
   document.removeEventListener('visibilitychange',onVisibilityChange);
   document.removeEventListener('fullscreenchange',onFullscreenChange);
   document.removeEventListener('webkitfullscreenchange',onFullscreenChange);
   try{media.pause()}catch{}
   try{if(document.pictureInPictureElement===media)document.exitPictureInPicture().catch(()=>{})}catch{}
   releasePreview();
   try{media.removeAttribute('src');media.load()}catch{}
   root.remove();
  }
 };
}
window.ShnasPlayer={create,clock};
})();
