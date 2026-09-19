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
  const expected=process.env.QA15_EXPECTED_APP_SHA;
  await viewport(1440,960);await call('Page.navigate',{url:base});
  await until(visible('#login:not(.hidden)'));
  await evaluate(`document.querySelector('#username').value='qa-admin';document.querySelector('#password').value='r203-isolated-test-password';document.querySelector('#loginForm').requestSubmit()`);
  await until(visible('#app:not(.hidden)'));await until('typeof createVaultFromHome==="function"');
  const delivered=await evaluate(`(async()=>{const script=[...document.scripts].find(s=>s.src.includes('/assets/app.js?'));const bytes=await (await fetch(script.src,{cache:'no-store'})).arrayBuffer();return [...new Uint8Array(await crypto.subtle.digest('SHA-256',bytes))].map(b=>b.toString(16).padStart(2,'0')).join('')})()`);
  check('browser-delivered-app-matches-selected-source',!!expected&&delivered===expected,{expected,delivered});
  await evaluate('createVaultFromHome()');await until('!!document.querySelector("#vaultCreateForm")');
  await evaluate(`(()=>{const f=document.querySelector('#vaultCreateForm');f.elements.name.value='QA15 Synthetic';f.elements.passphrase.value='qa15-synthetic-passphrase';f.elements.confirm.value='qa15-synthetic-passphrase';f.requestSubmit()})()`);
  await until('vaultFolders.length===1');await evaluate('openVaultFolder({vault_id:vaultFolders[0].id})');await until('!!document.querySelector("#vaultUnlockForm")');
  await evaluate(`(()=>{const f=document.querySelector('#vaultUnlockForm');f.elements.passphrase.value='qa15-synthetic-passphrase';f.requestSubmit()})()`);
  await until('!!vaultKey&&!!vaultMeta');await until('!!navigator.serviceWorker.controller');
  await evaluate(`(async()=>{await uploadVaultFile(new File(['unchanged sentinel'],'destination/keep.txt'),vaultMeta,vaultKey,{refresh:false,announce:false,throwOnError:true});await uploadVaultFile(new File(['move me safely'],'move-me.txt'),vaultMeta,vaultKey,{refresh:false,announce:false,throwOnError:true});await refreshVault()})()`);
  await until('items.some(x=>x.name==="move-me.txt")&&items.some(x=>x.name==="destination")');
  check('real-encrypted-vault-created-and-uploaded',true);
  await evaluate(`window.qa15DragEvents=[];for(const n of ['dragstart','dragover','drop','dragend'])document.addEventListener(n,e=>{if(window.qa15DragEvents.length<120)window.qa15DragEvents.push({type:n,target:e.target.tagName,classes:e.target.className})},true)`);
  async function drag(from,to){
   const points=await evaluate(`(()=>{const a=[...document.querySelectorAll(${JSON.stringify(from)})].find(e=>e.getClientRects().length),b=[...document.querySelectorAll(${JSON.stringify(to)})].find(e=>e.getClientRects().length);if(!a||!b)throw Error('missing drag target');window.scrollTo({top:0,left:0,behavior:'instant'});const ar=a.getBoundingClientRect(),br=b.getBoundingClientRect();return {ax:ar.x+Math.min(100,ar.width*.45),ay:Math.max(1,ar.y)+Math.min(20,ar.height/2),bx:br.x+br.width*.5,by:br.y+br.height/2}})()`);
   check('drag-targets-in-viewport',await evaluate(`(()=>{const p=${JSON.stringify(points)};return p.ay>0&&p.by>0&&p.ay<innerHeight&&p.by<innerHeight})()`),points);
   await call('Input.dispatchMouseEvent',{type:'mouseMoved',x:points.ax,y:points.ay});
   await call('Input.dispatchMouseEvent',{type:'mousePressed',button:'left',buttons:1,clickCount:1,x:points.ax,y:points.ay});
   for(let k=1;k<=12;k++){await call('Input.dispatchMouseEvent',{type:'mouseMoved',button:'left',buttons:1,x:points.ax+(points.bx-points.ax)*k/12,y:points.ay+(points.by-points.ay)*k/12});await delay(35)}
   // Let Chromium's native drag loop deliver dragover at the final target before release.
   await delay(220);await call('Input.dispatchMouseEvent',{type:'mouseMoved',button:'left',buttons:1,x:points.bx+1,y:points.by});await delay(220);await call('Input.dispatchMouseEvent',{type:'mouseMoved',button:'left',buttons:1,x:points.bx,y:points.by});await delay(120);
   const hit=await evaluate(`(()=>{const p=${JSON.stringify(points)},hit=document.elementFromPoint(p.bx,p.by);return {scroll:scrollY,target:hit?.outerHTML.slice(0,250),crumbs:[...document.querySelectorAll(${JSON.stringify(to)})].map(e=>{const r=e.getBoundingClientRect();return {html:e.outerHTML,x:r.x,y:r.y,w:r.width,h:r.height,visibility:getComputedStyle(e).visibility}})}})()`);console.log('DRAG_HIT',JSON.stringify(hit));
   await call('Input.dispatchMouseEvent',{type:'mouseReleased',button:'left',buttons:0,clickCount:1,x:points.bx,y:points.by});await delay(900);
  }
  const rowSource=await evaluate('".file-row[data-path=\\\""+items.find(x=>x.name==="move-me.txt").path+"\\\"] .file-name"');
  const rowTarget=await evaluate('".file-row[data-path=\\\""+items.find(x=>x.name==="destination").path+"\\\"] .file-name"');
  await drag(rowSource.replaceAll('\\"','"'),rowTarget.replaceAll('\\"','"'));
  check('native-list-name-drag-moves-encrypted-file',await evaluate('[...vaultNames.values()].some(x=>x.name==="destination/move-me.txt")'),await evaluate('window.qa15DragEvents'));
  if(!await evaluate('[...vaultNames.values()].some(x=>x.name==="destination/move-me.txt")'))await evaluate('moveVaultEntriesWithinFolder([items.find(x=>x.name==="move-me.txt")],"destination")');
  const clip=fs.readFileSync(path.join(path.dirname(out),'clip.mp4'));
  await evaluate(`window.qa15Clip=Uint8Array.from(atob(${JSON.stringify(clip.toString('base64'))}),c=>c.charCodeAt(0))`);
  await evaluate(`(async()=>{const original=queueVaultUploadThumbnail;queueVaultUploadThumbnail=()=>{};try{const padding=new Uint8Array(24*1024*1024);new DataView(padding.buffer).setUint32(0,padding.length);padding.set([102,114,101,101],4);await uploadVaultFile(new File([qa15Clip,padding],'destination/movie.mp4',{type:'video/mp4'}),vaultMeta,vaultKey,{refresh:false,announce:false,throwOnError:true})}finally{queueVaultUploadThumbnail=original}await refreshVault();window.qa15Movie=vaultMeta.items.find(x=>vaultNames.get(x.id)?.name==='destination/movie.mp4');if(!qa15Movie){await ensureVaultMoveMetadata(vaultMeta,vaultKey);window.qa15Movie=vaultMeta.items.find(x=>vaultNames.get(x.id)?.name==='destination/movie.mp4')}await claimVaultThumbnail(qa15Movie);window.qa15MovieMeta=vaultNames.get(qa15Movie.id)})()`);
  check('fixture-models-previously-interrupted-thumbnail',await evaluate('!!qa15Movie.thumbnail_attempted&&!qa15Movie.thumbnail'));
  await evaluate(`window.qa15Requests=[];window.qa15RequestOriginal=request;request=async function(url,options){window.qa15Requests.push({url:String(url),method:options?.method||'GET'});return qa15RequestOriginal(url,options)}`);
  const beforeThumb=Date.now();const thumbResult=await evaluate('backfillVaultThumbnail(qa15Movie,qa15MovieMeta)');
  check('missing-previously-attempted-thumbnail-is-retried',thumbResult,{elapsedMs:Date.now()-beforeThumb});
  // Exercise the old repair path too: a skipped retry must not vacuously pass the no-full-download check.
  if(!thumbResult)await evaluate('backfillVaultThumbnail(qa15Movie,qa15MovieMeta,{repair:true})');
  check('generated-thumbnail-has-real-image-content',await evaluate(`(async()=>{const url=vaultThumbnailUrls.get(qa15Movie.id);if(!url)return false;const image=new Image();image.src=url;await image.decode();const c=document.createElement('canvas');c.width=32;c.height=18;const context=c.getContext('2d');context.drawImage(image,0,0,32,18);const pixels=context.getImageData(0,0,32,18).data;let bright=0;for(let i=0;i<pixels.length;i+=4)if(pixels[i]+pixels[i+1]+pixels[i+2]>90)bright++;return image.naturalWidth>0&&bright>50})()`));
  check('video-thumbnail-never-downloads-complete-source',await evaluate('!qa15Requests.some(x=>x.url==="/api/v2/vault/items/"+qa15Movie.id&&x.method==="GET")'),await evaluate('qa15Requests'));
  await evaluate('request=qa15RequestOriginal');
  await evaluate(`path=vaultFolderPath(vaultMeta.id,'destination');gallery=true;grid=false;loadFiles()`);await until('!!document.querySelector(".media-card")');await delay(1800);
  check('gallery-card-supports-native-drag',await evaluate('document.querySelector(".media-card").draggable'));
  await evaluate('window.qa15DragEvents=[]');await drag('.media-card','#crumbs [data-vault-path=""]');
  check('native-gallery-drag-to-parent-breadcrumb',await evaluate('[...vaultNames.values()].some(x=>x.name==="movie.mp4")'),await evaluate('window.qa15DragEvents'));
  await evaluate('if(!document.querySelector("#viewer").classList.contains("hidden"))closeViewer()');
  await evaluate('gallery=false;grid=false;path=vaultFolderPath(vaultMeta.id);loadFiles()');await delay(400);
  await evaluate(`(async()=>{const meta=vaultNames.get(qa15Movie.id);if(meta?.name==='movie.mp4')await moveVaultEntriesWithinFolder([{encrypted_vault_item:true,vault_item_id:qa15Movie.id,vault_id:vaultMeta.id,name:'movie.mp4'}],'destination');path=vaultFolderPath(vaultMeta.id,'destination');gallery=true;await loadFiles();document.documentElement.dataset.customTheme='persona4';syncPersona4Frame()})()`);
  await viewport(1440,1440);await delay(800);
  await drag('.media-card','#p4ConsoleCrumbs [data-vault-path=""]');
  check('persona-breadcrumb-proxy-preserves-native-drop',await evaluate('[...vaultNames.values()].some(x=>x.name==="movie.mp4")'));
  await evaluate('delete document.documentElement.dataset.customTheme;syncPersona4Frame();gallery=false;path=vaultFolderPath(vaultMeta.id);loadFiles()');await viewport(1440,960);await delay(300);
  const start=Date.now();await evaluate(`(async()=>{gallery=false;await ensureVaultMoveMetadata(vaultMeta,vaultKey);window.qa15Entry={name:qa15MovieMeta.name,path:VAULT_HOME_PATH+'/'+vaultMeta.id+'/__item__/'+qa15Movie.id,vault_id:vaultMeta.id,vault_item_id:qa15Movie.id,encrypted_vault_item:true,type:'video/mp4',size:qa15Movie.plaintext_size};await openVaultListItem(qa15Entry)})()`);
  await until('!!document.querySelector("#viewerBody video")');
  await until('document.querySelector("#viewerBody video").readyState>=2',15000);
  check('range-video-first-frame-decodes',true,{elapsedMs:Date.now()-start});
  check('video-is-range-backed',await evaluate('!!vaultViewerUrls.get(qa15Movie.id)?.swToken'));
  check('video-preloads-frame-not-only-metadata',await evaluate('document.querySelector("#viewerBody video").preload==="auto"'));
  const waitState=await evaluate(`(async()=>{const v=document.createElement('video');const c=new AbortController();const p=vaultLoadedMedia(v,'loadedmetadata',{signal:c.signal,timeout:60}).then(()=>({result:'resolved'}),e=>({result:e.name}));c.abort();return Promise.race([p,new Promise(r=>setTimeout(()=>r({result:'hung'}),100))])})()`);
  check('thumbnail-wait-aborts-without-occupying-queue',waitState.result==='AbortError',waitState);
  await screenshot('video-ready');
  await evaluate(`window.qa15OldMedia=document.querySelector('#viewerBody video');window.qa15OldUrl=qa15OldMedia.src;vaultSwStreamClose(vaultViewerUrls.get(qa15Movie.id).swToken)`);await delay(200);
  await evaluate('qa15OldMedia.src=qa15OldUrl+"?qa15=second-load";qa15OldMedia.load()');try{await until('(()=>{const v=document.querySelector("#viewerBody video");return !!v&&v.src!==qa15OldUrl&&!v.error&&v.readyState>=2&&vaultViewerUrls.get(qa15Movie.id)?.recoveryCount===1})()',8000)}catch{}
  check('lost-range-session-recovers-player',await evaluate('(()=>{const v=document.querySelector("#viewerBody video");return !!v&&v.src!==qa15OldUrl&&!v.error&&v.readyState>=2&&vaultViewerUrls.get(qa15Movie.id)?.recoveryCount===1})()'),await evaluate('(()=>{const v=document.querySelector("#viewerBody video"),r=vaultViewerUrls.get(qa15Movie.id);return {newUrl:v?.src!==qa15OldUrl,error:v?.error?.code,message:v?.error?.message,ready:v?.readyState,recovering:r?.recovering,recoveryCount:r?.recoveryCount,hasMetadata:vaultNames.has(qa15Movie.id),currentId:vaultViewerEntry?.vault_item_id===qa15Movie.id,streaming:vaultViewerStreams.has(qa15Movie.id)}})()'));
  await evaluate('lockVault(false)');await delay(150);
  check('locking-closes-viewer-and-clears-decrypted-urls',await evaluate('!vaultKey&&vaultViewerUrls.size===0&&vaultThumbnailUrls.size===0&&document.querySelector("#viewer").classList.contains("hidden")'));

  check('no-unhandled-javascript-exceptions',errors.length===0,errors);
 }catch(error){fatal=error;checks.push({name:'scenario-completes',passed:false,detail:error.message});console.error(error.stack)}finally{
  if(ws){ws.close();for(const p of pending.values()){clearTimeout(p.timer);p.reject(Error('browser closed'))}}
  child.kill('SIGTERM');await delay(500);if(child.exitCode===null)child.kill('SIGKILL');fs.closeSync(log);
  const report={label,checks,errors,passed:checks.length>0&&checks.every(c=>c.passed),timestamp:new Date().toISOString()};fs.writeFileSync(path.join(out,label+'-browser.json'),JSON.stringify(report,null,2));console.log(JSON.stringify(report));
  if(!report.passed&&!label.startsWith('baseline'))process.exitCode=1;
 }
}
main().catch(e=>{console.error(e.stack);process.exitCode=1});
