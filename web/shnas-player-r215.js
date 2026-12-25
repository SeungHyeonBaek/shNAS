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

const PREF_KEY='shnas-player-preferences-v1';
function decodePrefs(raw){let x;try{x=typeof raw==='string'?JSON.parse(raw):raw;}catch{}x=x&&x.v===1?x:{};return {v:1,fit:x.fit==='cover'?'cover':'contain',repeat:['item','list'].includes(x.repeat)?x.repeat:'off',rate:RATES.includes(x.rate)?x.rate:1,resume:x.resume===true,captions:x.captions!==false};}
let preferences=decodePrefs(null);try{preferences=decodePrefs(localStorage.getItem(PREF_KEY));}catch{}
const preferenceApi={read:()=>({...preferences}),save(patch){preferences=decodePrefs({...preferences,...patch,v:1});let saved=true;try{localStorage.setItem(PREF_KEY,JSON.stringify(preferences));}catch{saved=false;}document.dispatchEvent(new CustomEvent('shnas-playback-preference',{detail:{...preferences}}));return saved;}};
window.ShNASPlaybackPreferences=preferenceApi;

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
// Parse user-entered timestamps without accepting signs, Infinity or invalid clocks.
function parseTime(value){
 const text=String(value??'').trim();
 if(!/^\d{1,7}(?::\d{1,2}){0,2}$/.test(text))return null;
 const parts=text.split(':').map(Number);
 if(parts.slice(1).some(n=>n>=60))return null;
 const result=parts.reduce((total,n)=>total*60+n,0);
 return Number.isSafeInteger(result)?result:null;
}
function create(host,options={}){
 const kind=options.kind==='audio'?'audio':'video';
 const ko=document.documentElement.lang.startsWith('ko');
 const extra=ko?{more:'재생 설정',close:'설정 닫기',fit:'화면 비율',contain:'전체 보기',cover:'화면 채움 · 가장자리 잘림',repeat:'반복 재생',jump:'시간으로 이동',go:'이동',invalidTime:'영상 길이 안의 시간을 입력하세요. 예: 1:30',playDenied:'재생 버튼을 눌러 다시 시도해 주세요.',pipUnavailable:'이 환경에서는 작은 창 재생을 사용할 수 없습니다.',seek:'재생 위치'}:{more:'Playback settings',close:'Close settings',fit:'Picture fit',contain:'Fit whole picture',cover:'Fill screen · crops edges',repeat:'Repeat',jump:'Jump to time',go:'Go',invalidTime:'Enter a time within the video, such as 1:30.',playDenied:'Press Play to try playback again.',pipUnavailable:'Picture-in-picture is unavailable here.',seek:'Playback position'};
 const say=key=>String(options.strings?.[key]??extra[key]??key);
 const root=document.createElement('div');
 root.className='sp-player';
 root.dataset.kind=kind;root.tabIndex=-1;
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
 const statusActions=document.createElement('div');statusActions.className='sp-status-actions';
 status.append(statusText,statusBar,statusNote,statusActions);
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
 rate.value=String(preferences.rate);media.playbackRate=preferences.rate;
 rate.setAttribute('aria-label',say('speed'));rate.title=say('speed');
 const pip=iconButton('sp-pip','pip',say('pip'));
 const full=iconButton('sp-full','full',say('fullscreen'));
 const controlsLock=iconButton('sp-lock','lock',say('lockControls'));
 const controlsUnlock=iconButton('sp-unlock','unlock',say('unlockControls'));
 const rotation=iconButton('sp-rotation','rotation',say('lockRotation'));
 const touchMode=coarsePointer(),orientationSupported=kind==='video'&&touchMode&&typeof screen!=='undefined'&&typeof screen.orientation?.lock==='function';
 const more=iconButton('sp-more','',say('more'));more.textContent='⋯';more.setAttribute('aria-expanded','false');
 const settings=document.createElement('section');settings.className='sp-settings';settings.hidden=true;
 settings.setAttribute('aria-label',say('more'));settings.setAttribute('role','region');
 const settingsHead=document.createElement('div');settingsHead.className='sp-settings-head';
 const settingsTitle=document.createElement('strong');settingsTitle.textContent=say('more');
 const settingsClose=iconButton('sp-settings-close','',say('close'));settingsClose.textContent='×';settingsHead.append(settingsTitle,settingsClose);settings.append(settingsHead);
 function field(label,control){const wrap=document.createElement('label');wrap.className='sp-setting';const name=document.createElement('span');name.textContent=label;wrap.append(name,control);settings.append(wrap);}
 field(say('speed'),rate);
 const fitMode=document.createElement('select');fitMode.className='sp-fit';fitMode.setAttribute('aria-label',say('fit'));
 for(const [value,label] of [['contain',say('contain')],['cover',say('cover')]]){const option=document.createElement('option');option.value=value;option.textContent=label;fitMode.append(option);}
 if(kind==='video')field(say('fit'),fitMode);root.dataset.fit=preferences.fit;fitMode.value=preferences.fit;
 const repeat=document.createElement('button');repeat.type='button';repeat.className='sp-repeat';repeat.textContent=document.documentElement.lang.startsWith('ko')?'현재 영상 반복':'Repeat this item';repeat.setAttribute('aria-pressed',String(preferences.repeat==='item'));
 const repeatList=document.createElement('button');repeatList.type='button';repeatList.className='sp-repeat-list';repeatList.textContent=document.documentElement.lang.startsWith('ko')?'현재 목록 반복':'Repeat current list';repeatList.setAttribute('aria-pressed',String(preferences.repeat==='list'));repeatList.hidden=kind!=='video';
 const repeatGroup=document.createElement('div');repeatGroup.className='sp-repeat-group';repeatGroup.append(repeat,repeatList);settings.append(repeatGroup);media.loop=preferences.repeat==='item';root.dataset.repeat=preferences.repeat;
 const cleanups=[];
 const jumpWrap=document.createElement('form');jumpWrap.className='sp-jump';
 const jump=document.createElement('input');jump.type='text';jump.inputMode='text';jump.placeholder='0:00';jump.maxLength=13;jump.setAttribute('aria-label',say('jump'));jump.autocomplete='off';
 const jumpGo=document.createElement('button');jumpGo.type='submit';jumpGo.textContent=say('go');jumpWrap.append(jump,jumpGo);settings.append(jumpWrap);
 const settingsStatus=document.createElement('p');settingsStatus.className='sp-settings-status';settingsStatus.setAttribute('role','status');settingsStatus.hidden=true;settings.append(settingsStatus);
 const secondary=document.createElement('div');secondary.className='sp-secondary';settings.append(secondary);
 row.append(play,back,forward,time,spacer,volumeWrap,more);
 if(kind==='video'){
  secondary.append(controlsLock);controlsLock.title=say('lockControls');
  // Keep the control in the same place on every phone. Unsupported browsers
  // explain the limitation when it is tapped instead of making the layout jump
  // between devices and leaving the feature undiscoverable.
  if(touchMode)secondary.append(rotation);
  if(document.pictureInPictureEnabled&&typeof media.requestPictureInPicture==='function')secondary.append(pip);
  row.append(full);
 }
 chrome.append(scrub,row);
 if(kind==='video')stage.append(controlsUnlock);
 root.append(stage,chrome,settings);

 let stageClickTimer=0,idleTimer=0,scrubbing=false,pointerInChrome=false,destroyed=false,hintTimer=0,lastTap=0,lastTapSide='',controlsLocked=false,orientationLocked=false,wakeSentinel=null,wakeRequest=null,wakeEpoch=0;
 let settingsOpen=false,fullscreenBusy=false,scrubPointer=null,scrubRatio=0;
 const focusedLayout=()=>!!root.closest('.viewer-media-focus');
 const keyboardFocus=()=>root.closest('#viewer')?.dataset.mediaKeyboard==='true'&&!!root.closest('#viewer')?.querySelector(':focus-visible');
 const idleAllowed=()=>kind==='video'&&(focusedLayout()||(!media.paused&&!media.ended))&&!scrubbing&&!pointerInChrome&&!settingsOpen&&!keyboardFocus();
 let settingsReturnFocus=more;
 function notice(key){try{options.onNotice?.(say(key),true)}catch{}settingsStatus.textContent=say(key);settingsStatus.hidden=false;}
 function setSettings(value,focus=true,returnFocus=null){
  if(value)settingsReturnFocus=returnFocus||more;
  settingsOpen=!!value&&!controlsLocked&&!destroyed;settings.hidden=!settingsOpen;
  more.setAttribute('aria-expanded',String(settingsOpen));root.classList.toggle('sp-settings-open',settingsOpen);showChrome();
  root.dispatchEvent(new CustomEvent('shnas-player-settings',{bubbles:true,detail:{open:settingsOpen}}));
  if(focus)(settingsOpen?settingsClose:(settingsReturnFocus?.isConnected?settingsReturnFocus:more)).focus({preventScroll:true});
 }
 more.onclick=()=>setSettings(!settingsOpen);settingsClose.onclick=()=>setSettings(false);
 fitMode.onchange=()=>{root.dataset.fit=fitMode.value==='cover'?'cover':'contain';preferenceApi.save({fit:root.dataset.fit});showChrome();};
 function setRepeat(mode,save=true){root.dataset.repeat=['item','list'].includes(mode)?mode:'off';media.loop=root.dataset.repeat==='item';repeat.setAttribute('aria-pressed',String(media.loop));repeatList.setAttribute('aria-pressed',String(root.dataset.repeat==='list'));if(save)preferenceApi.save({repeat:root.dataset.repeat});}
 repeat.onclick=()=>setRepeat(media.loop?'off':'item');repeatList.onclick=()=>setRepeat(root.dataset.repeat==='list'?'off':'list');
 jumpWrap.onsubmit=event=>{event.preventDefault();const seconds=parseTime(jump.value),total=duration();
  if(seconds===null||!total||seconds>total){jump.setAttribute('aria-invalid','true');notice('invalidTime');return;}
  jump.removeAttribute('aria-invalid');settingsStatus.hidden=true;media.currentTime=Math.min(seconds,Math.max(0,total-.05));setSettings(false);
 };
 root.addEventListener('keydown',event=>{
  if(event.key==='Escape'&&settingsOpen){event.preventDefault();event.stopPropagation();setSettings(false);}
  else if(event.key==='Escape'&&controlsLocked){event.preventDefault();event.stopPropagation();setControlsLocked(false);}
 });
 root.addEventListener('pointerdown',event=>{if(event.target===stage||event.target===media)root.focus({preventScroll:true});},{passive:true});
 const measure=()=>{if(destroyed)return;const compact=root.clientWidth<600;root.dataset.layout=compact?'compact':'wide';if(compact&&volumeWrap.parentElement!==secondary)secondary.prepend(volumeWrap);else if(!compact&&volumeWrap.parentElement!==row)row.insertBefore(volumeWrap,more);};
 const sizeObserver=typeof ResizeObserver==='function'?new ResizeObserver(measure):null;sizeObserver?.observe(root);
 function announceChrome(visible){try{options.onChromeChange?.(visible)}catch{}}
 function showChrome(){
  if(destroyed||controlsLocked)return;
  chrome.inert=settingsOpen&&focusedLayout();
  if(root.classList.contains('sp-idle')){root.classList.remove('sp-idle');announceChrome(true)}
  if(idleTimer)clearTimeout(idleTimer);
  idleTimer=setTimeout(()=>{if(idleAllowed())hideChromeNow()},focusedLayout()?1800:IDLE_MS);
 }
 function hideChromeNow(){
  if(destroyed||kind!=='video'||settingsOpen)return;
  if(idleTimer)clearTimeout(idleTimer);
  chrome.inert=true;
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
  if(scrubbing)return;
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
  if(!coarsePointer()&&!navigator.connection?.saveData)requestPreviewFrame(ratio*total);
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
   if(destroyed||previewFailed||video!==previewVideo)return;
   const total=Number(video.duration)||duration();
   if(!total)return;
   video.currentTime=Math.max(0,Math.min(total-0.05,wanted));
   await new Promise(resolve=>{
    const done=()=>{clearTimeout(timer);video.removeEventListener('seeked',done);resolve()};
    const timer=setTimeout(done,1200);
    video.addEventListener('seeked',done);
   });
   if(destroyed||previewFailed||video!==previewVideo)return;
   const width=video.videoWidth,height=video.videoHeight;
   if(!width||!height)return;
   const ratio=height/width;
   tipShot.width=160;tipShot.height=90;
   const context=tipShot.getContext('2d',{alpha:false});
   if(!context)return;
   const factor=Math.min(160/width,90/height);context.fillStyle='#0b0c09';context.fillRect(0,0,160,90);
   context.drawImage(video,(160-width*factor)/2,(90-height*factor)/2,width*factor,height*factor);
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
  const total=duration();if(!total||!Number.isFinite(seconds))return;
  const target=Math.max(0,(Number(media.currentTime)||0)+seconds);
  try{media.currentTime=total?Math.min(total-0.05,target):target}catch{}
  const node=seconds<0?hintBack:hintForward;
  (seconds<0?hintBackLabel:hintForwardLabel).textContent=(seconds<0?'−':'+')+Math.abs(seconds)+(ko?'초':'s');
  node.classList.remove('sp-hint-on');void node.offsetWidth;
  node.classList.add('sp-hint-on');
  if(hintTimer)clearTimeout(hintTimer);
  hintTimer=setTimeout(()=>{hintBack.classList.remove('sp-hint-on');hintForward.classList.remove('sp-hint-on')},760);
  showChrome();
 }
 function toggle(){
  if(controlsLocked)return;
  if(media.ended){try{media.currentTime=0}catch{}}
  if(media.paused)media.play().catch(()=>{if(!destroyed)notice('playDenied')});else media.pause();
 }
 function cycleRate(step=1){
  const index=RATES.indexOf(media.playbackRate);
  const next=RATES[((index<0?RATES.indexOf(1):index)+step+RATES.length)%RATES.length];
  media.playbackRate=next;preferenceApi.save({rate:next});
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
  if(fullscreenBusy||destroyed)return;fullscreenBusy=true;full.disabled=true;
  try{
   if(typeof options.onFullscreen==='function'){await options.onFullscreen();return;}
   const target=fullscreenTarget();
   if(fullscreenActive()){
    if(document.exitFullscreen)await document.exitFullscreen();else if(document.webkitExitFullscreen)document.webkitExitFullscreen();
   }else{const request=target.requestFullscreen||target.webkitRequestFullscreen;if(request)await request.call(target,{navigationUI:'hide'});else notice('fullscreen');}
  }catch{if(!destroyed)notice('fullscreen');}
  finally{fullscreenBusy=false;if(!destroyed){full.disabled=false;syncFullscreenIcon();}}
 }
 function syncControlsLock(moveFocus=false){
  root.classList.toggle('sp-controls-locked',controlsLocked);
  controlsLock.setAttribute('aria-pressed',String(controlsLocked));
  controlsUnlock.setAttribute('aria-pressed',String(controlsLocked));
  if(controlsLocked){if(moveFocus)controlsUnlock.focus();hideChromeNow()}
  else{showChrome();if(moveFocus)controlsLock.focus()}
 }
 function setControlsLocked(value){if(destroyed)return;setSettings(false,false);controlsLocked=!!value;chrome.inert=controlsLocked;syncControlsLock(true)}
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
 rate.onchange=()=>{media.playbackRate=Number(rate.value);preferenceApi.save({rate:media.playbackRate});showChrome()};
 controlsLock.onclick=()=>setControlsLocked(true);
 controlsUnlock.onclick=event=>{event.stopPropagation();setControlsLocked(false)};
 rotation.onclick=()=>{void toggleOrientation()};
 pip.onclick=async()=>{
  try{if(document.pictureInPictureElement===media)await document.exitPictureInPicture();else await media.requestPictureInPicture()}catch{if(!destroyed)notice('pipUnavailable')}
 };
 full.onclick=()=>{toggleFullscreen()};

 scrub.addEventListener('pointerleave',()=>{root.classList.remove('sp-tip-on')});
 scrub.addEventListener('pointerenter',event=>{
  if(event.pointerType==='touch'||!duration())return;
  root.classList.add('sp-tip-on');
  showTip(ratioFromEvent(event));
 });
 function paintScrub(ratio){
  scrubRatio=ratio;played.style.width=(ratio*100)+'%';knob.style.left=(ratio*100)+'%';timeNow.textContent=clock(ratio*duration());
  scrub.setAttribute('aria-valuenow',String(Math.round(ratio*duration())));scrub.setAttribute('aria-valuetext',clock(ratio*duration()));showTip(ratio);
 }
 scrub.addEventListener('pointerdown',event=>{
  if(!duration()||controlsLocked||scrubbing||(event.pointerType==='mouse'&&event.button!==0))return;
  scrubbing=true;scrubPointer=event.pointerId;root.classList.add('sp-scrubbing');
  try{scrub.setPointerCapture(event.pointerId)}catch{}
  paintScrub(ratioFromEvent(event));showChrome();event.preventDefault();
 });
 scrub.addEventListener('pointermove',event=>{
  if(!duration())return;
  if(scrubbing&&event.pointerId===scrubPointer){paintScrub(ratioFromEvent(event));showChrome();}
  else if(!scrubbing&&event.pointerType!=='touch')showTip(ratioFromEvent(event));
 });
 const endScrub=event=>{
  if(!scrubbing||event.pointerId!==scrubPointer)return;
  // Commit one seek on release. Cancellation restores the original time instead
  // of triggering a storm of remote ranges while a finger is still moving.
  const commit=event.type==='pointerup';scrubbing=false;scrubPointer=null;root.classList.remove('sp-scrubbing','sp-tip-on');
  if(commit)seekToRatio(scrubRatio);
  try{if(scrub.hasPointerCapture(event.pointerId))scrub.releasePointerCapture(event.pointerId)}catch{}
  syncProgress();showChrome();
 };
 scrub.addEventListener('pointerup',endScrub);scrub.addEventListener('pointercancel',endScrub);scrub.addEventListener('lostpointercapture',endScrub);
 scrub.addEventListener('keydown',event=>{
  const total=duration();
  if(!total)return;
  const key=event.key;
  if(key==='ArrowLeft'){event.preventDefault();event.stopPropagation();nudge(-5)}
  else if(key==='ArrowRight'){event.preventDefault();event.stopPropagation();nudge(5)}
  else if(key==='Home'){event.preventDefault();event.stopPropagation();seekToRatio(0)}
  else if(key==='End'){event.preventDefault();event.stopPropagation();seekToRatio(0.999)}
 });

 chrome.addEventListener('pointerenter',event=>{if(event.pointerType!=='touch')pointerInChrome=true;showChrome()});
 chrome.addEventListener('pointerleave',()=>{pointerInChrome=false;showChrome()});
 chrome.addEventListener('focusin',event=>{pointerInChrome=event.target.matches?.(':focus-visible')||false;showChrome()});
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
 // What was said about a failure goes when the film runs again, whoever started it.
 const onReady=()=>{
  if(media.readyState>=2){
   root.classList.remove('sp-loading');
   if(root.classList.contains('sp-failed')&&!media.error){root.classList.remove('sp-failed');status.classList.add('hidden')}
  }
  syncProgress();
 };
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
 media.addEventListener('ended',()=>{syncPlayIcons();showChrome();releaseWakeLock();if(root.dataset.repeat==='list')void window.ShNASMediaNavigation?.navigate(1,{wrap:true,autoplay:true});});
 media.addEventListener('volumechange',syncVolumeIcons);
 media.addEventListener('ratechange',()=>{rate.value=String(media.playbackRate)});
 media.addEventListener('error',()=>{root.classList.remove('sp-loading');root.classList.add('sp-failed')});
 media.addEventListener('enterpictureinpicture',()=>root.classList.add('sp-pip-on'));
 media.addEventListener('leavepictureinpicture',()=>root.classList.remove('sp-pip-on'));
 document.addEventListener('visibilitychange',onVisibilityChange);
 document.addEventListener('fullscreenchange',onFullscreenChange);
 document.addEventListener('webkitfullscreenchange',onFullscreenChange);

 host.append(root);measure();
 syncPlayIcons();syncVolumeIcons();syncProgress();syncFullscreenIcon();syncControlsLock();syncRotation();showChrome();
 if(options.src)media.src=options.src;

 return {
  root,media,
  addCleanup(fn){if(typeof fn==='function')cleanups.push(fn);},
  exportPlayback(){return {rate:media.playbackRate,volume:media.volume,muted:media.muted,fit:root.dataset.fit,repeat:root.dataset.repeat};},
  applyPlayback(value){if(!value)return;media.playbackRate=RATES.includes(value.rate)?value.rate:1;rate.value=String(media.playbackRate);if(Number.isFinite(value.volume))media.volume=Math.max(0,Math.min(1,value.volume));media.muted=!!value.muted;fitMode.value=value.fit==='cover'?'cover':'contain';root.dataset.fit=fitMode.value;setRepeat(value.repeat,false);},
  get controlsLocked(){return controlsLocked;},
  openSettings(returnFocus=null){setSettings(true,true,returnFocus);},
  closeSettings(focus=true){if(!settingsOpen)return false;setSettings(false,focus);return true;},
  showChrome,hideChrome:hideChromeNow,
  syncFullscreen:syncFullscreenIcon,
  toggle,nudge,cycleRate,toggleFullscreen,setControlsLocked,toggleOrientation,
  setSource(src){if(src){releasePreview();media.src=src}},
  status(headline,note,done,total){
   status.classList.remove('hidden');statusActions.replaceChildren();
   statusText.textContent=headline||'';
   statusNote.textContent=note||'';
   statusNote.classList.toggle('hidden',!note);
   if(total>0){statusBar.max=total;statusBar.value=Math.max(0,Math.min(total,done||0));statusBar.classList.remove('hidden')}
   else{statusBar.removeAttribute('value');statusBar.classList.toggle('hidden',!headline)}
  },
  clearStatus(){status.classList.add('hidden')},
  fail(message,note='',actions=[]){
   root.classList.remove('sp-loading');root.classList.add('sp-failed');this.status(message,note,0,0);statusBar.classList.add('hidden');
   for(const [label,run] of actions){const button=document.createElement('button');button.type='button';button.textContent=label;button.onclick=event=>{event.stopPropagation();run()};statusActions.append(button)}
  },
  recover(){root.classList.remove('sp-failed');this.clearStatus()},
  destroy(){
   if(destroyed)return;for(const cleanup of cleanups.splice(0)){try{cleanup();}catch{}}destroyed=true;sizeObserver?.disconnect();settings.hidden=true;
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
window.ShnasPlayer={create,clock,parseTime};
})();
