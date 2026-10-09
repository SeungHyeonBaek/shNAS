'use strict';
// Browser QA using the installed Chromium and Node's installed undici transport.
// No production URL, credentials, or file tree is accepted by this harness.
const fs=require('fs'),os=require('os'),path=require('path'),cp=require('child_process');
const {WebSocket}=require('undici');
const delay=ms=>new Promise(r=>setTimeout(r,ms));
async function main(){
 const [base,out,label='before']=process.argv.slice(2);const url=new URL(base);
 if(url.hostname!=='127.0.0.1'||url.protocol!=='http:')throw Error('loopback fixture required');
 fs.mkdirSync(out,{recursive:true});
 let fatal=null;
 const profile=fs.mkdtempSync(path.join(out,'chromium-profile-'));
 const log=fs.openSync(path.join(out,label+'-chromium.log'),'w');
 const child=cp.spawn('/snap/bin/chromium',['--headless=new','--disable-gpu','--no-first-run','--no-default-browser-check','--remote-debugging-address=127.0.0.1','--remote-debugging-port=0','--user-data-dir='+profile,'about:blank'],{stdio:['ignore',log,log]});
 let ws;const checks=[],errors=[];let i=0;const pending=new Map();
 function check(name,condition,detail){checks.push({name,passed:!!condition,detail});if(!condition)console.log('FAIL '+name+' '+JSON.stringify(detail));}
 try{
  const portfile=path.join(profile,'DevToolsActivePort');
  for(let k=0;!fs.existsSync(portfile)&&k<150;k++){if(child.exitCode!==null)throw Error('chromium exited');await delay(100);}
  const port=fs.readFileSync(portfile,'utf8').split('\n')[0];
  const target=await (await fetch('http://127.0.0.1:'+port+'/json/new?about:blank',{method:'PUT'})).json();
  ws=new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve,reject)=>{ws.addEventListener('open',resolve,{once:true});ws.addEventListener('error',reject,{once:true});});
  ws.addEventListener('message',e=>{let m;try{m=JSON.parse(String(e.data))}catch(_){return}if(m.id&&pending.has(m.id)){const p=pending.get(m.id);pending.delete(m.id);clearTimeout(p.timer);m.error?p.reject(Error(JSON.stringify(m.error))):p.resolve(m.result)}else if(m.method==='Runtime.exceptionThrown')errors.push(m.params.exceptionDetails.text+':'+(m.params.exceptionDetails.exception?.description||''));});
  async function call(method,params={}){return new Promise((resolve,reject)=>{const id=++i;const timer=setTimeout(()=>{pending.delete(id);reject(Error('CDP timeout '+method))},20000);pending.set(id,{resolve,reject,timer});ws.send(JSON.stringify({id,method,params}));});}
  async function evaluate(expression){const r=await call('Runtime.evaluate',{expression,awaitPromise:true,returnByValue:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description||r.exceptionDetails.text);return r.result.value;}
  async function until(expression,ms=15000){let v;const start=Date.now();do{v=await evaluate(expression);if(v)return v;await delay(100)}while(Date.now()-start<ms);throw Error('condition timed out: '+expression.slice(0,160));}
  async function click(selector){const p=await evaluate(`(()=>{const e=document.querySelector(${JSON.stringify(selector)});if(!e)throw Error('missing target');e.scrollIntoView({block:'nearest'});const r=e.getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()`);await call('Input.dispatchMouseEvent',{type:'mousePressed',button:'left',clickCount:1,...p});await call('Input.dispatchMouseEvent',{type:'mouseReleased',button:'left',clickCount:1,...p});await delay(150);}
  async function screenshot(name){const r=await call('Page.captureScreenshot',{format:'png',captureBeyondViewport:false});fs.writeFileSync(path.join(out,label+'-'+name+'.png'),Buffer.from(r.data,'base64'));}
  async function viewport(width,height,mobile=false){await call('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile});await delay(300);}
  const visible=s=>`(()=>{const e=document.querySelector(${JSON.stringify(s)});return !!e&&!!e.getClientRects().length&&getComputedStyle(e).visibility!=='hidden'})()`;
  await call('Page.enable');await call('Runtime.enable');await call('Network.enable');
  await viewport(1440,960);await call('Page.navigate',{url:base});
  await until(visible('#login:not(.hidden)'));await screenshot('login-desktop');
  await evaluate(`(()=>{document.querySelector('#username').value='qa-admin';document.querySelector('#password').value='r203-isolated-test-password';document.querySelector('#loginForm').requestSubmit()})()`);
  await until(visible('#app:not(.hidden)'));await until(`document.querySelectorAll('#fileList .file-row').length>0`);
  check('real-browser-login-and-list',true);
  await until("typeof items!=='undefined'&&items.some(x=>x.name==='r208-landscape.png')");
  const metrics=()=>evaluate(`(()=>{const i=document.querySelector('#viewerBody img.viewer-image'),v=document.querySelector('.siv-viewport')||document.querySelector('#viewerBody');const r=i.getBoundingClientRect(),b=v.getBoundingClientRect();return {w:r.width,h:r.height,left:r.left,top:r.top,nw:i.naturalWidth,nh:i.naturalHeight,vw:b.width,vh:b.height,vx:b.x,vy:b.y,scale:Number(v.dataset.scale)||0,fit:Number(v.dataset.fit)||0,path:viewerPath}})()`);
  async function openImage(name){await evaluate('openViewer(items.find(x=>x.name==='+JSON.stringify(name)+'))');await until("!!document.querySelector('#viewerBody img.viewer-image')?.naturalWidth");await delay(180);}
  async function key(key,code='',vk=0){const e={key,code,windowsVirtualKeyCode:vk};await call('Input.dispatchKeyEvent',{type:'keyDown',...e});await call('Input.dispatchKeyEvent',{type:'keyUp',...e});await delay(120);}
  async function doubleAt(x,y){await call('Input.dispatchMouseEvent',{type:'mouseMoved',x,y});for(const clickCount of [1,2]){await call('Input.dispatchMouseEvent',{type:'mousePressed',button:'left',x,y,clickCount});await call('Input.dispatchMouseEvent',{type:'mouseReleased',button:'left',x,y,clickCount});await delay(55);}await delay(400);}
  await openImage('r208-landscape.png');let a=await metrics();
  if(label==='baseline'){
   check('original-has-no-image-zoom-control',await evaluate("!document.querySelector('[data-image-action=in]')"));
   await doubleAt(a.vx+a.vw/2,a.vy+a.vh/2);let b=await metrics();
   check('original-double-click-does-not-enlarge',Math.abs(b.w-a.w)<1,{before:a.w,after:b.w});
   await call('Input.dispatchMouseEvent',{type:'mouseWheel',x:a.vx+a.vw/2,y:a.vy+a.vh/2,deltaX:0,deltaY:-240});await delay(180);b=await metrics();
   check('original-wheel-does-not-enlarge',Math.abs(b.w-a.w)<1,{before:a.w,after:b.w});await screenshot('image-baseline');
  }else{
   check('image-fits-with-correct-aspect',a.w<=a.vw+1&&a.h<=a.vh+1&&Math.abs(a.w/a.h-a.nw/a.nh)<0.001,a);
   await click('[data-image-action=in]');let b=await metrics();
   check('zoom-button-enlarges-real-image',b.w>a.w*1.2,{before:a.w,after:b.w});
   await click('[data-image-action=fit]');a=await metrics();
   await call('Input.dispatchMouseEvent',{type:'mouseWheel',x:a.vx+a.vw/2+20,y:a.vy+a.vh/2,deltaX:0,deltaY:-240});await delay(180);b=await metrics();
   check('wheel-enlarges-real-image',b.w>a.w*1.4,{before:a.w,after:b.w});
   const sample=a.vx+a.vw/2+20;check('wheel-keeps-pointer-anchor',Math.abs((sample-a.left)/a.scale-(sample-b.left)/b.scale)<2);
   await click('[data-image-action=fit]');a=await metrics();await doubleAt(a.vx+a.vw/2,a.vy+a.vh/2);b=await metrics();
   check('double-click-enlarges',b.w>a.w*1.8);await doubleAt(a.vx+a.vw/2,a.vy+a.vh/2);b=await metrics();
   check('double-click-again-resets-fit',Math.abs(b.scale-b.fit)<0.0001);
   await click('[data-image-action=actual]');a=await metrics();check('actual-size-is-native-pixels',Math.abs(a.w-a.nw)<1,a);
   const cx=a.vx+a.vw/2,cy=a.vy+a.vh/2;
   await call('Input.dispatchMouseEvent',{type:'mousePressed',button:'left',clickCount:1,x:cx,y:cy});
   await call('Input.dispatchMouseEvent',{type:'mouseMoved',button:'left',buttons:1,x:cx+55,y:cy+40});
   await call('Input.dispatchMouseEvent',{type:'mouseReleased',button:'left',clickCount:1,x:cx+55,y:cy+40});await delay(150);b=await metrics();
   check('drag-pans-without-changing-file',Math.abs(b.left-a.left)>20&&b.path===a.path,{before:a.left,after:b.left});
   await key('ArrowRight','ArrowRight',39);let c=await metrics();check('zoomed-arrow-pans-not-next-file',c.path===b.path&&Math.abs(c.left-b.left)>20);
   await key('0','Digit0',48);a=await metrics();check('keyboard-zero-fits',Math.abs(a.scale-a.fit)<0.0001);
   await key('+','Equal',187);b=await metrics();check('keyboard-plus-enlarges',b.scale>a.scale*1.2);
   await evaluate("window.r208ImageInstance=viewerImage;renderViewer()");await delay(150);c=await metrics();
   check('same-image-rerender-preserves-zoom',Math.abs(c.scale-b.scale)<0.0001&&await evaluate('viewerImage===window.r208ImageInstance'));
   await evaluate("for(let i=0;i<40;i++)document.querySelector('[data-image-action=in]').click()");await delay(150);b=await metrics();
   check('maximum-zoom-is-bounded',Math.abs(b.scale-8)<0.001&&await evaluate("document.querySelector('[data-image-action=in]').disabled"));
   await evaluate("for(let i=0;i<70;i++)document.querySelector('[data-image-action=out]').click()");await delay(150);b=await metrics();
   check('minimum-zoom-is-bounded',b.scale>0&&b.scale<=0.10001);
   await click('[data-image-action=fit]');await click('[data-image-action=in]');await screenshot('desktop-zoom');
   await openImage('r208-portrait.png');b=await metrics();check('next-image-resets-fit-and-aspect',Math.abs(b.scale-b.fit)<0.0001&&Math.abs(b.w/b.h-0.5)<0.001);
   await click('[data-viewer-tab=details]');check('details-releases-image-controller',await evaluate('viewerImage===null&&!document.querySelector(".siv-viewport")'));
   await click('[data-viewer-tab=preview]');await until("!!document.querySelector('.siv-viewport')");
   await click('#viewerFullscreen');await delay(200);b=await metrics();check('fullscreen-image-refits',Math.abs(b.scale-b.fit)<0.0001&&b.w<=b.vw+1&&b.h<=b.vh+1);
   await click('#viewerFullscreen');await click('#viewerClose');
   check('close-releases-image-and-scroll-lock',await evaluate('viewerImage===null&&!document.body.classList.contains("viewer-open")'));
   await openImage('r208-small.png');b=await metrics();check('small-image-not-upscaled-at-fit',Math.abs(b.w-64)<1);
   await evaluate("(async()=>{const entry=items.find(x=>x.name==='r208-landscape.png');const blob=await fetch(previewUrl(entry)).then(r=>r.blob());closeViewer();vaultViewerUrls.set('r208-fixture',{url:URL.createObjectURL(blob)});openViewer({path:'r208-vault-fixture.png',name:'r208-vault-fixture.png',type:'image/png',size:blob.size,encrypted_vault_item:true,vault_item_id:'r208-fixture'})})()");
   await until("!!document.querySelector('.siv-viewport img')?.naturalWidth");await delay(200);a=await metrics();await click('[data-image-action=in]');b=await metrics();
   check('decrypted-blob-renderer-supports-zoom',b.w>a.w*1.2);
   await evaluate('renderViewer()');await delay(150);c=await metrics();check('decrypted-blob-rerender-preserves-zoom',Math.abs(c.scale-b.scale)<0.0001);
   await click('#viewerClose');check('secure-image-close-releases-blob-record',await evaluate("!vaultViewerUrls.has('r208-fixture')&&viewerImage===null"));
   await openImage('r208-small.png');
   await click('#viewerClose');await viewport(390,844,true);await call('Emulation.setTouchEmulationEnabled',{enabled:true,maxTouchPoints:2});
   await openImage('r208-landscape.png');a=await metrics();
   check('mobile-touch-targets-44px',await evaluate("[...document.querySelectorAll('.siv-btn')].every(b=>{const r=b.getBoundingClientRect();return r.width>=43.99&&r.height>=43.99})"),await evaluate("[...document.querySelectorAll('.siv-btn')].map(b=>{const r=b.getBoundingClientRect(),s=getComputedStyle(b);return {w:r.width,h:r.height,minH:s.minHeight,transform:s.transform}})"));
   check('mobile-toolbar-fits-screen',await evaluate("document.querySelector('.siv-row').getBoundingClientRect().width<=innerWidth"),await evaluate("({innerWidth,clientWidth:document.documentElement.clientWidth,visualWidth:visualViewport.width,scale:visualViewport.scale,stage:document.querySelector('.siv-viewport').getBoundingClientRect().toJSON(),toolbar:document.querySelector('.siv-tools').getBoundingClientRect().toJSON()})"));
   check('mobile-stage-is-fully-onscreen',a.vx>=-1&&a.vx+a.vw<=391,{left:a.vx,width:a.vw});
   const tx=a.vx+a.vw/2,ty=a.vy+a.vh/2;
   const touch=(id,x,y)=>({id,x,y,radiusX:4,radiusY:4,force:1});
   await call('Input.dispatchTouchEvent',{type:'touchStart',touchPoints:[touch(1,tx-35,ty),touch(2,tx+35,ty)]});
   for(const d of [45,60,80,105]){await call('Input.dispatchTouchEvent',{type:'touchMove',touchPoints:[touch(1,tx-d,ty),touch(2,tx+d,ty)]});await delay(35)}
   await call('Input.dispatchTouchEvent',{type:'touchEnd',touchPoints:[]});await delay(150);b=await metrics();
   check('real-two-finger-pinch-enlarges',b.w>a.w*2&&b.path===a.path,{before:a.w,after:b.w});
   check('pinch-release-clears-drag-state',await evaluate("!document.querySelector('.siv-viewport').classList.contains('siv-dragging')"));
   await click('[data-image-action=fit]');
   for(let j=0;j<2;j++){await call('Input.dispatchTouchEvent',{type:'touchStart',touchPoints:[touch(1,tx,ty)]});await delay(35);await call('Input.dispatchTouchEvent',{type:'touchEnd',touchPoints:[]});await delay(70)}
   await delay(180);b=await metrics();check('real-mobile-double-tap-enlarges',b.scale>b.fit*1.8,{scale:b.scale,fit:b.fit});
   await screenshot('mobile-zoom');await click('[data-image-action=fit]');await viewport(844,390,true);await delay(200);b=await metrics();
   check('rotation-refits-image',b.w<=b.vw+1&&b.h<=b.vh+1&&Math.abs(b.scale-b.fit)<0.0001);
   await click('#viewerClose');await call('Emulation.setTouchEmulationEnabled',{enabled:false});await viewport(1440,960,false);
   await evaluate("openViewer(items.find(x=>x.name==='r208-video.webm'))");await until('viewerPlayer?.media.readyState>=2&&viewerPlayer.media.duration>20');
   check('video-uses-eight-direct-speed-choices',await evaluate("document.querySelector('select.sp-rate')?.options.length===8"));
   await evaluate("const r=document.querySelector('select.sp-rate');r.value='1.75';r.dispatchEvent(new Event('change',{bubbles:true}))");
   check('speed-selection-updates-media',await evaluate('viewerPlayer.media.playbackRate===1.75'));
   await evaluate('viewerPlayer.media.currentTime=3');await delay(150);await click('.sp-fwd');
   check('video-forward-ten-seconds',await evaluate('Math.abs(viewerPlayer.media.currentTime-13)<0.4'));
   await click('.sp-back');check('video-back-ten-seconds',await evaluate('Math.abs(viewerPlayer.media.currentTime-3)<0.4'));
   await click('.sp-play');await delay(600);check('video-really-plays',await evaluate('!viewerPlayer.media.paused&&viewerPlayer.media.currentTime>3.5'));
   await click('.sp-play');await evaluate("document.querySelector('.sp-play').focus()");await key(' ','Space',32);await delay(150);
   check('focused-play-button-space-toggles-once',await evaluate('!viewerPlayer.media.paused'));await click('.sp-play');
   await evaluate("window.r208PlayEvents=0;viewerPlayer.media.addEventListener('play',()=>window.r208PlayEvents++);document.querySelector('#viewerClose').focus()");
   const stage=await evaluate("(()=>{const r=document.querySelector('.sp-stage').getBoundingClientRect();return {x:r.x+r.width*.5,y:r.y+r.height*.2}})()");
   await doubleAt(stage.x,stage.y);
   check('video-double-click-fullscreen-without-playback-flutter',await evaluate('viewerFullscreenActive()&&viewerPlayer.media.paused&&window.r208PlayEvents===0'),await evaluate('({full:viewerFullscreenActive(),paused:viewerPlayer.media.paused,plays:window.r208PlayEvents,coarse:matchMedia("(hover:none)").matches})'));
   await click('#viewerFullscreen');await screenshot('video-desktop');
   await viewport(390,844,true);await call('Emulation.setTouchEmulationEnabled',{enabled:true,maxTouchPoints:2});
   await evaluate("closeViewer();openViewer(items.find(x=>x.name==='r208-video.webm'))");await until('viewerPlayer?.media.readyState>=2');
   check('mobile-video-controls-stay-on-screen',await evaluate("[...document.querySelectorAll('.sp-row button,.sp-row select')].filter(e=>e.getClientRects().length&&getComputedStyle(e).display!=='none').every(e=>{const r=e.getBoundingClientRect();return r.left>=-1&&r.right<=innerWidth+1})"));
   await screenshot('video-mobile');await evaluate('window.r208OldMedia=viewerPlayer.media;closeViewer()');
   check('closing-video-stops-and-releases-source',await evaluate('window.r208OldMedia.paused&&!window.r208OldMedia.hasAttribute("src")&&viewerPlayer===null'));
  }
  check('no-unhandled-javascript-exceptions',errors.length===0,errors);
 }catch(error){fatal=error;checks.push({name:'scenario-completes',passed:false,detail:error.message});throw error;}finally{
  if(ws){ws.close();for(const p of pending.values()){clearTimeout(p.timer);p.reject(Error('browser closed'))}}
  child.kill('SIGTERM');await delay(500);if(child.exitCode===null)child.kill('SIGKILL');fs.closeSync(log);
  const report={label,checks,errors,passed:checks.length>0&&checks.every(c=>c.passed),timestamp:new Date().toISOString()};fs.writeFileSync(path.join(out,label+'-browser.json'),JSON.stringify(report,null,2));console.log(JSON.stringify(report));if(!report.passed)process.exitCode=1;
 }
}
main().catch(e=>{console.error(e.stack);process.exitCode=1});
