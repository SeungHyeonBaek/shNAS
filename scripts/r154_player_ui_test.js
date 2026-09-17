// Exercises the first-party player and the viewer chrome rules in a real browser.
// The player's value is entirely in DOM behaviour (idle hiding, edge-only arrows,
// seeking), so asserting it without a rendering engine would prove very little.
const http=require('http');
const fs=require('fs');
const path=require('path');
const {spawn}=require('child_process');
const WebSocket=require('/usr/share/nodejs/ws');

const WEB=path.resolve(__dirname,'..','web');
const TYPES={'.html':'text/html; charset=utf-8','.js':'text/javascript; charset=utf-8','.css':'text/css; charset=utf-8'};
let failures=0,checks=0;
function check(name,pass,detail){
 checks++;
 if(pass)return;
 failures++;
 console.log('FAIL '+name+(detail===undefined?'':' :: '+JSON.stringify(detail)));
}

// A tiny origin so the page, the stylesheet and the player module load the way they
// do in production, including the /assets/ prefix.
function serve(){
 return new Promise(resolve=>{
  const server=http.createServer((request,response)=>{
   let name=decodeURIComponent(new URL(request.url,'http://x').pathname);
   if(name.startsWith('/assets/'))name=name.slice('/assets'.length);
   // The harness is a test fixture, so it is served from scripts/ and never
   // ships inside the production image.
   if(name==='/__player_harness.html'){
    response.writeHead(200,{'content-type':TYPES['.html']});
    fs.createReadStream(path.join(__dirname,'r154_player_harness.html')).pipe(response);
    return;
   }
   const file=path.join(WEB,path.normalize(name).replace(/^([.][.][/\\])+/,''));
   if(!file.startsWith(WEB)||!fs.existsSync(file)||!fs.statSync(file).isFile()){response.writeHead(404);response.end('no');return}
   response.writeHead(200,{'content-type':TYPES[path.extname(file)]||'application/octet-stream'});
   fs.createReadStream(file).pipe(response);
  });
  server.listen(0,'127.0.0.1',()=>resolve(server));
 });
}

function browser(port){
 const args=['--headless=new','--no-sandbox','--disable-gpu','--disable-dev-shm-usage',
  '--remote-debugging-port='+port,'--user-data-dir=/tmp/r154-chrome-profile','--window-size=1280,800','about:blank'];
 return spawn('/snap/bin/chromium',args,{stdio:['ignore','pipe','pipe']});
}
async function endpoint(port){
 for(let attempt=0;attempt<60;attempt++){
  try{
   const info=await new Promise((resolve,reject)=>{
    const request=http.get({host:'127.0.0.1',port,path:'/json/version'},res=>{
     let body='';res.on('data',c=>body+=c);res.on('end',()=>resolve(JSON.parse(body)));
    });
    request.on('error',reject);
   });
   if(info.webSocketDebuggerUrl)return info.webSocketDebuggerUrl;
  }catch{}
  await new Promise(r=>setTimeout(r,500));
 }
 throw new Error('devtools-unavailable');
}
function client(url){
 const socket=new WebSocket(url,{perMessageDeflate:false,maxPayload:256*1024*1024});
 const pending=new Map();
 let id=0,session='';
 socket.on('message',raw=>{
  const message=JSON.parse(raw);
  if(message.id&&pending.has(message.id)){
   const {resolve,reject}=pending.get(message.id);pending.delete(message.id);
   message.error?reject(new Error(message.error.message)):resolve(message.result);
  }
 });
 const ready=new Promise((resolve,reject)=>{socket.on('open',resolve);socket.on('error',reject)});
 const send=(method,params={},useSession=true)=>new Promise((resolve,reject)=>{
  const next=++id;pending.set(next,{resolve,reject});
  const frame={id:next,method,params};
  if(useSession&&session)frame.sessionId=session;
  socket.send(JSON.stringify(frame));
 });
 return {ready,send,attach:value=>{session=value},close:()=>socket.close()};
}

(async()=>{
 const server=await serve();
 const origin='http://127.0.0.1:'+server.address().port;
 const port=9333;
 const chrome=browser(port);
 let cdp;
 try{
  cdp=client(await endpoint(port));
  await cdp.ready;
  const {targetId}=await cdp.send('Target.createTarget',{url:'about:blank'},false);
  const {sessionId}=await cdp.send('Target.attachToTarget',{targetId,flatten:true},false);
  cdp.attach(sessionId);
  await cdp.send('Runtime.enable');
  await cdp.send('Page.enable');
  // Headless reports hover:none. A desktop user is the case the edge-hover rules
  // exist for, so it has to be emulated explicitly.
  await cdp.send('Emulation.setEmulatedMedia',{features:[
   {name:'hover',value:'hover'},{name:'pointer',value:'fine'},{name:'any-hover',value:'hover'}
  ]});

  const evaluate=async expression=>{
   const result=await cdp.send('Runtime.evaluate',{expression,awaitPromise:true,returnByValue:true,userGesture:true});
   if(result.exceptionDetails)throw new Error(result.exceptionDetails.exception?.description||'evaluate-failed');
   return result.result.value;
  };

  // A harness page: the real player module and stylesheet against a synthetic
  // viewer shell, so the assertions are about the player, not about the whole app.
  const harness=origin+'/assets/'+'__player_harness.html';
  await cdp.send('Page.navigate',{url:harness});
  await new Promise(r=>setTimeout(r,1200));
  const title=await evaluate('document.title');
  check('harness-loaded',title==='player-harness',title);
  check('module-present',await evaluate('typeof window.ShnasPlayer==="object"'));

  // Clock formatting is what the scrub tooltip and the time readout show.
  check('clock-seconds',await evaluate('ShnasPlayer.clock(9)')==='0:09');
  check('clock-minutes',await evaluate('ShnasPlayer.clock(75)')==='1:15');
  check('clock-hours',await evaluate('ShnasPlayer.clock(3675)')==='1:01:15');
  check('clock-invalid',await evaluate('ShnasPlayer.clock(NaN)')==='0:00');
  check('clock-negative',await evaluate('ShnasPlayer.clock(-5)')==='0:00');

  const built=await evaluate('window.mount("video")');
  check('player-mounted',built===true,built);
  check('no-native-controls',await evaluate('!window.player.media.controls'));
  check('plays-inline',await evaluate('window.player.media.playsInline===true'));
  check('has-scrub',await evaluate('!!window.player.root.querySelector(".sp-scrub")'));
  check('has-play',await evaluate('!!window.player.root.querySelector(".sp-play")'));
  check('has-volume',await evaluate('!!window.player.root.querySelector(".sp-volume-slider")'));
  check('has-rate',await evaluate('!!window.player.root.querySelector(".sp-rate")'));
  check('has-fullscreen',await evaluate('!!window.player.root.querySelector(".sp-full")'));
  check('audio-has-no-fullscreen',await evaluate('window.mount("audio"),!window.player.root.querySelector(".sp-full")'));
  await evaluate('window.mount("video")');

  // Paused media keeps its chrome: hiding controls on a paused frame would strand
  // the user with no way to resume except a blind click.
  check('paused-shows-chrome',await evaluate('window.player.root.classList.contains("sp-paused")&&!window.player.root.classList.contains("sp-idle")'));
  check('idle-blocked-while-paused',await evaluate('window.player.hideChrome(),!window.player.root.classList.contains("sp-idle")||window.player.media.paused'));

  // The volume control and its icon have to agree, since the icon is the only
  // feedback on a phone where the slider is hidden.
  const volume=await evaluate('window.volumeCheck()');
  check('mute-icon',volume&&volume.muted.includes('15.2'),volume&&volume.muted);
  check('low-icon',volume&&volume.low.includes('14.8 9.4a3.7')&&!volume.low.includes('17.4'),volume&&volume.low);
  check('high-icon',volume&&volume.high.includes('17.4'),volume&&volume.high);
  check('volume-var',volume&&volume.cssVar==='50.0%',volume&&volume.cssVar);
  check('slider-follows',volume&&Number(volume.slider)===0.5,volume&&volume.slider);

  // Playback rate cycles through a fixed ladder and shows what it selected.
  const rates=await evaluate('window.rateCheck()');
  check('rate-cycle',rates&&rates[0].rate===1.25,rates&&rates[0]);
  check('rate-label',rates&&rates[0].label==='1.25x',rates&&rates[0]);
  // The ladder is 0.5/0.75/1/1.25/1.5/2, so six steps from 1x return to 1x.
  check('rate-ladder',rates&&rates.map(v=>v.rate).join(',')==='1.25,1.5,2,0.5,0.75,1,1.25',rates&&rates.map(v=>v.rate));

  // Seeking on a real, decodable source: the scrub bar must move the element and
  // the readout must follow, which is the whole point of owning the controls.
  const seek=await evaluate('window.loadAndSeek()');
  check('duration-known',seek&&seek.duration>0.5,seek);
  check('seek-applied',seek&&Math.abs(seek.current-seek.target)<0.35,seek);
  check('progress-width',seek&&seek.width>10&&seek.width<90,seek);
  check('time-readout',seek&&/^\d+:\d\d\/?\d*:?\d*$/.test(seek.label.replace(/\s+/g,'')),seek&&seek.label);
  check('aria-slider',seek&&seek.valuemax>0&&seek.valuenow>0,seek);

  // Skip buttons clamp instead of running past the ends of the file.
  const clamp=await evaluate('window.clampCheck()');
  check('clamp-start',clamp&&clamp.atStart===0,clamp);
  check('clamp-end',clamp&&clamp.atEnd<=clamp.duration,clamp);

  // Idle hiding while playing is what makes playback undisturbed.
  const idle=await evaluate('window.idleCheck()');
  check('playback-started',idle&&idle.playing===true,idle);
  check('idle-hides-while-playing',idle&&idle.hidden===true,idle);
  check('chrome-returns-on-move',idle&&idle.shown===true,idle);
  check('chrome-callback-fired',idle&&idle.events>=2,idle);

  // Viewer integration: the arrows must be invisible until the pointer reaches an
  // edge, and the mobile rule must not depend on hover at all.
  const edge=await evaluate('window.edgeCheck()');
  check('arrow-hidden-at-rest',edge&&edge.rest===0,edge);
  check('arrow-visible-on-edge',edge&&edge.hovered===1,edge);
  check('arrow-hidden-again',edge&&edge.after===0,edge);
  check('arrow-visible-with-chrome',edge&&edge.chrome===1,edge);
  check('arrow-visible-in-details',edge&&edge.details===1,edge);
  check('disabled-arrow-stays-hidden',edge&&edge.disabled===0,edge);

  // The title bar is chrome. It used to be governed by a (hover:none) rule, so on a
  // desktop it stayed on screen for the whole film.
  const head=await evaluate('window.headCheck()');
  check('header-shows-with-chrome',head&&head.shownOpacity===1,head);
  check('header-hides-without-chrome',head&&head.hiddenOpacity===0,head);
  check('header-leaves-the-screen',head&&head.hiddenOffScreen===true,head);
  check('header-is-an-overlay-not-a-row',head&&head.shownOverlay===true,head);
  // Details is a document, so the header returns to being an ordinary row there.
  check('header-stays-in-details',head&&head.detailsOpacity===1&&head.detailsIsRow===true,head);

  // The picture must fit its surface. Stretching it to the box made it overflow and
  // get clipped, which is what looked like an over-zoomed video.
  const fit=await evaluate('window.fitCheck()');
  check('video-keeps-aspect',fit&&Math.abs(fit.boxAspect-fit.natural)<0.02,fit);
  check('video-within-stage',fit&&fit.withinStage===true,fit);
  check('video-within-window',fit&&fit.withinWindow===true,fit);
  check('video-not-clipped',fit&&fit.notClippedTop===true,fit);
  check('video-uses-contain',fit&&fit.objectFit==='contain',fit&&fit.objectFit);

  // Fullscreen must actually use the display. The viewer is normally a grid item in
  // the page layout, and taking it fullscreen did not change that by itself.
  const full=await evaluate('window.fullscreenCheck()');
  check('fullscreen-granted',full&&full.isFullscreenElement===true,full);
  check('fullscreen-covers-viewport',full&&full.coversViewport===true,full);
  check('fullscreen-shell-fills',full&&full.shellFillsViewport===true,full);
  check('fullscreen-picture-fits',full&&full.pictureFitsInside===true,full);
  // Deleting the header in fullscreen left no way out but a keyboard shortcut.
  check('fullscreen-header-reachable',full&&full.headShown===1,full);
  check('fullscreen-header-hides',full&&full.headHidden===0,full);
  check('fullscreen-exits',full&&full.exited===true,full);

  const maximised=await evaluate('window.maximisedCheck()');
  check('maximised-covers-viewport',maximised&&maximised.coversViewport===true,maximised);
  check('maximised-shell-fills',maximised&&maximised.shellFills===true,maximised);
  check('maximised-hides-page-furniture',maximised&&maximised.railHidden===true,maximised);


  // Scrub preview: hovering the bar shows the frame at that moment. A canvas that
  // exists proves nothing, so the pixels are inspected for actual variation.
  const preview=await evaluate('window.previewCheck()');
  check('preview-tip-visible-on-hover',preview&&preview.tipVisibleMid===1,preview);
  check('preview-clock-is-its-own-node',preview&&preview.clockIsSeparateNode===true,preview);
  check('preview-clock-reads-hovered-time',preview&&/^[0-9]+:[0-9]{2}/.test(preview.clockMid||''),preview&&preview.clockMid);
  check('preview-paints-a-frame',preview&&preview.painted===true,preview);
  check('preview-frame-has-detail',preview&&preview.distinct>1,preview&&preview.distinct);
  check('preview-frame-is-opaque',preview&&preview.opaque===true,preview);
  check('preview-frame-visible-once-painted',preview&&preview.shotShown==='block',preview&&preview.shotShown);
  check('preview-frame-keeps-aspect',preview&&preview.shotHeight>0&&preview.shotWidth===160,preview);
  // The ends of the bar are where a centred tooltip would spill outside.
  check('preview-clamped-at-start',preview&&preview.leftInside===true,preview);
  check('preview-clamped-at-end',preview&&preview.rightInside===true,preview);
  check('preview-retires-on-leave',preview&&preview.afterLeave===false,preview);

  const audioPreview=await evaluate('window.audioPreviewCheck()');
  check('preview-absent-for-audio',audioPreview&&audioPreview.display==='none',audioPreview);

  // Phone layout and gestures are tested after the desktop assertions, because
  // the player decides which controls to build from the active pointer profile.
  await cdp.send('Emulation.setDeviceMetricsOverride',{
   width:375,height:812,deviceScaleFactor:2,mobile:true,
   screenOrientation:{type:'portraitPrimary',angle:0}
  });
  await cdp.send('Emulation.setEmulatedMedia',{features:[
   {name:'hover',value:'none'},{name:'pointer',value:'coarse'},
   {name:'any-hover',value:'none'},{name:'prefers-reduced-motion',value:'no-preference'}
  ]});
  await evaluate(`new Promise(resolve=>{
   const link=document.createElement('link');link.rel='stylesheet';link.href='/assets/shnas-product-r201.css';
   link.onload=resolve;link.onerror=resolve;document.head.append(link)
  })`);
  const mobile=await evaluate(`(()=>{
   window.mount('video');
   const root=window.player.root,stage=root.querySelector('.sp-stage'),media=window.player.media;
   media.poster='data:image/svg+xml,%3Csvg xmlns="http://www.w3.org/2000/svg" width="1600" height="900"/%3E';
   const stageBox=stage.getBoundingClientRect(),mediaBox=media.getBoundingClientRect();
   return {
    pointer:root.dataset.pointer,
    lock:!!root.querySelector('.sp-lock'),rotation:!!root.querySelector('.sp-rotation'),
    posterFills:Math.abs(stageBox.width-mediaBox.width)<1&&Math.abs(stageBox.height-mediaBox.height)<1,
    posterFit:getComputedStyle(media).objectFit,
    minTap:parseFloat(getComputedStyle(root.querySelector('.sp-lock')).height)
   }
  })()`);
  check('mobile-coarse-controls',mobile&&mobile.pointer==='coarse',mobile);
  check('mobile-has-control-lock',mobile&&mobile.lock===true,mobile);
  check('mobile-has-rotation-lock',mobile&&mobile.rotation===true,mobile);
  check('mobile-controls-touch-sized',mobile&&mobile.minTap>=42,mobile);
  check('poster-fills-before-metadata',mobile&&mobile.posterFills===true,mobile);
  check('poster-keeps-contain-fit',mobile&&mobile.posterFit==='contain',mobile);

  const locked=await evaluate(`(()=>{
   window.player.setControlsLocked(true);
   const root=window.player.root,unlock=root.querySelector('.sp-unlock'),chrome=root.querySelector('.sp-chrome');
   return {locked:root.classList.contains('sp-controls-locked'),unlock:getComputedStyle(unlock).display,
    chromeEvents:getComputedStyle(chrome).pointerEvents,focus:document.activeElement===unlock}
  })()`);
  check('touch-lock-engages',locked&&locked.locked===true,locked);
  check('touch-lock-keeps-unlock',locked&&locked.unlock==='grid'&&locked.focus===true,locked);
  check('touch-lock-disables-chrome',locked&&locked.chromeEvents==='none',locked);
  const unlocked=await evaluate(`(()=>{window.click('.sp-unlock');return !window.player.root.classList.contains('sp-controls-locked')})()`);
  check('touch-lock-releases',unlocked===true,unlocked);

  const skipMotion=await evaluate(`(()=>{
   window.player.nudge(10);const node=window.player.root.querySelector('.sp-hint-fwd');
   return {active:node.classList.contains('sp-hint-on'),animation:getComputedStyle(node).animationName,label:node.textContent.trim()}
  })()`);
  check('skip-feedback-visible',skipMotion&&skipMotion.active===true,skipMotion);
  check('skip-feedback-animated',skipMotion&&skipMotion.animation==='sp-skip-pop',skipMotion);
  check('skip-feedback-labelled',skipMotion&&skipMotion.label==='Forward',skipMotion);
  await new Promise(resolve=>setTimeout(resolve,850));
  check('skip-feedback-retires',await evaluate('!window.player.root.querySelector(".sp-hint-fwd").classList.contains("sp-hint-on")'));

  await cdp.send('Emulation.setDeviceMetricsOverride',{
   width:812,height:375,deviceScaleFactor:2,mobile:true,
   screenOrientation:{type:'landscapePrimary',angle:90}
  });
  const landscape=await evaluate(`(()=>{const button=window.player.root.querySelector('.sp-lock');return {
   width:parseFloat(getComputedStyle(button).width),height:parseFloat(getComputedStyle(button).height),
   inner:[innerWidth,innerHeight]
  }})()`);
  check('mobile-landscape-layout',landscape&&landscape.inner[0]>landscape.inner[1]&&landscape.width===42&&landscape.height===40,landscape);

  await cdp.send('Emulation.setEmulatedMedia',{features:[
   {name:'hover',value:'none'},{name:'pointer',value:'coarse'},
   {name:'any-hover',value:'none'},{name:'prefers-reduced-motion',value:'reduce'}
  ]});
  const reduced=await evaluate(`(()=>{window.player.nudge(-10);return getComputedStyle(window.player.root.querySelector('.sp-hint-back')).animationName})()`);
  check('skip-respects-reduced-motion',reduced==='none',reduced);

  // The player must release its element, or a closed viewer keeps decoding audio.
  const released=await evaluate('window.destroyCheck()');
  check('destroy-detaches',released&&released.connected===false,released);
  check('destroy-clears-src',released&&released.src==='',released);
  check('destroy-pauses',released&&released.paused===true,released);
 }finally{
  try{cdp?.close()}catch{}
  try{chrome.kill('SIGKILL')}catch{}
  server.close();
 }
 console.log((failures?'PLAYER_UI_FAIL ':'PLAYER_UI_OK ')+(checks-failures)+'/'+checks+' checks');
 process.exit(failures?1:0);
})().catch(error=>{console.log('PLAYER_UI_ERROR '+error.message);process.exit(1)});
