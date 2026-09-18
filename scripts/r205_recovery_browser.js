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
  if(process.env.QA10_APP_HASH){
   await until('!!navigator.serviceWorker.controller');
   check('current-service-worker-controls-app-page',true);
   const cached=await evaluate(`(async()=>{const cache=await caches.open('shnas-shell-v205-quality-qa11');const response=await cache.match('/assets/app.js?v=20260918-r205-qa11');if(!response)return {exists:false};const bytes=await response.arrayBuffer();const digest=await crypto.subtle.digest('SHA-256',bytes);return {exists:true,sha256:[...new Uint8Array(digest)].map(v=>v.toString(16).padStart(2,'0')).join('')}})()`);
   check('current-app-version-is-precached',cached.exists);
   check('cached-app-matches-tested-source',cached.sha256===process.env.QA10_APP_HASH);
  }

  await click('.rail [data-page="admin"]');await until(visible('#adminPage:not(.hidden)'));
  await until("document.querySelectorAll('[data-app-install]').length>=4");
  check('app-center-renders-permission-controls',await evaluate("document.querySelectorAll('.app-permissions').length>=4"));
  const targetForm='[data-app-install="rhwp"]';
  check('new-app-permissions-not-preselected',await evaluate(`document.querySelectorAll('${targetForm} input[name="capability"]:checked').length===0`));
  await evaluate(`document.querySelector('${targetForm} input[name="endpoint"]').value='renderer:8090'`);
  await click(targetForm+' button[type="submit"]');
  await until("document.querySelector('#appsStatus').textContent.length>0");
  check('empty-permission-selection-is-rejected',await evaluate("json('/api/v2/apps').then(d=>d.apps.find(x=>x.id==='rhwp').installed===false)"));
  let reviewMessage='';
  const dialogs=e=>{let m;try{m=JSON.parse(String(e.data))}catch{return}if(m.method==='Page.javascriptDialogOpening'){reviewMessage=m.params.message;call('Page.handleJavaScriptDialog',{accept:true}).catch(()=>{});}};
  ws.addEventListener('message',dialogs);
  await click(targetForm+' input[value="documents.preview"]');
  await click(targetForm+' button[type="submit"]');
  await until("json('/api/v2/apps').then(d=>d.apps.find(x=>x.id==='rhwp').installed===true)");
  check('native-permission-review-dialog-shown',reviewMessage.length>0&&reviewMessage.includes('1.0.0'));
  check('browser-installs-only-selected-permission',await evaluate("json('/api/v2/apps').then(d=>JSON.stringify(d.apps.find(x=>x.id==='rhwp').granted)==='[\"documents.preview\"]')"));
  await until(`document.querySelector('${targetForm} input[value="documents.preview"]').checked`);
  check('update-keeps-previous-permission-selection',await evaluate(`!document.querySelector('${targetForm} input[value="documents.convert"]').checked`));
  await screenshot('app-permissions-desktop');
  await viewport(390,844,true);await evaluate("document.querySelector('#appsSection').scrollIntoView({block:'start'})");
  check('app-permission-mobile-no-overflow',await evaluate('document.documentElement.scrollWidth<=innerWidth+1'));
  check('app-permission-mobile-target-height',await evaluate("[...document.querySelectorAll('.app-permission')].every(e=>e.getBoundingClientRect().height>=44)"));
  await screenshot('app-permissions-mobile');await viewport(1440,960,false);
  const planBeforeInstall=await evaluate(`(()=>{const f=document.querySelector('${targetForm}');return {checks:f.querySelectorAll('input[name="capability"]:checked').length}})()`);
  check('app-selection-survives-responsive-layout',planBeforeInstall.checks===1);
  await click('[data-app-state="rhwp"]');await until("json('/api/v2/apps').then(d=>d.apps.find(x=>x.id==='rhwp').state==='disabled')");
  check('browser-disables-app',true);
  await click('[data-app-remove="rhwp"]');await until("json('/api/v2/apps').then(d=>d.apps.find(x=>x.id==='rhwp').installed===false)");
  check('browser-uninstalls-app',true);
  ws.removeEventListener('message',dialogs);
  await click('.rail [data-page="files"]');await until(visible('#filesPage:not(.hidden)'));

  await click('.rail [data-page="admin"]');await until(visible('#adminPage:not(.hidden)'));
  await evaluate('loadRecoveryEvidence()');await until("document.querySelectorAll('#recoveryEvidence .recovery-card').length===2");
  check('recovery-panel-shows-both-schedules',true);
  check('recovery-panel-distinguishes-missing-backup',await evaluate("!!document.querySelector('#recoveryEvidence [data-recovery-status=\"no-retained-backup\"]')"));
  check('recovery-panel-shows-tested-snapshot',await evaluate("!!document.querySelector('#recoveryEvidence [data-recovery-status=\"evidence-current\"]')"));
  const recovery=await evaluate("json('/api/v2/admin/recovery-evidence')");
  check('recovery-report-does-not-claim-live-remote-check',recovery.remote_checked===false&&recovery.summary.active===2&&recovery.summary.latest_tested===1);
  await evaluate("document.querySelector('#recoveryEvidence').scrollIntoView({block:'start'})");await screenshot('recovery-desktop');
  await viewport(390,844,true);await evaluate("document.querySelector('#recoveryEvidence').scrollIntoView({block:'start'})");
  check('recovery-panel-mobile-no-overflow',await evaluate('document.documentElement.scrollWidth<=innerWidth+1'));
  check('recovery-refresh-touch-target',await evaluate("document.querySelector('#refreshRecoveryEvidence').getBoundingClientRect().height>=44"));
  await screenshot('recovery-mobile');await click('#refreshRecoveryEvidence');await until("!document.querySelector('#recoveryEvidenceBody').hasAttribute('aria-busy')");
  check('recovery-manual-refresh-completes',true);
  await viewport(1440,960);await click('.rail [data-page="files"]');await until(visible('#filesPage:not(.hidden)'));
  const fixtureCapabilities=await evaluate("({...capabilities})");
  fs.writeFileSync(path.join(out,label+'-initial-capabilities.json'),JSON.stringify(fixtureCapabilities,null,2));
  if(!fixtureCapabilities.resumable_upload){
   await evaluate("post('/api/v2/admin/features',{name:'resumable_upload',enabled:true})");
   await call('Page.reload');await until(visible('#app:not(.hidden)'));await until("capabilities.resumable_upload&&document.querySelectorAll('#fileList .file-row').length>0");
  }
  check('isolated-fixture-upload-feature-enabled',await evaluate("capabilities.resumable_upload===true"));
  await delay(500);await screenshot('files-desktop');
  const metrics=await evaluate(`(()=>{const sels=['main>header','.rail','.toolbar','.archive','.file-row','.file-name','.bottom','#fileList'];return Object.fromEntries(sels.map(s=>{const e=document.querySelector(s);if(!e)return [s,null];const c=getComputedStyle(e),r=e.getBoundingClientRect();return [s,{x:r.x,y:r.y,w:r.width,h:r.height,color:c.color,background:c.backgroundColor,font:c.fontSize,columns:c.gridTemplateColumns}]}))})()`);
  fs.writeFileSync(path.join(out,label+'-metrics.json'),JSON.stringify(metrics,null,2));
  check('desktop-no-horizontal-overflow',await evaluate('document.documentElement.scrollWidth<=innerWidth+1'));
  await click('#viewToggle');check('grid-toggle',await evaluate("document.querySelector('#fileList').classList.contains('grid')"));await click('#viewToggle');
  await click('#newFolder');await until("document.querySelector('#modal').open");
  const modalInfo=await evaluate("({text:document.querySelector('#modal').innerText,inputs:[...document.querySelectorAll('#modal input')].map(e=>({id:e.id,name:e.name,type:e.type}))})");
  fs.writeFileSync(path.join(out,label+'-modal.json'),JSON.stringify(modalInfo,null,2));
  check('new-folder-dialog-opens',true);await screenshot('folder-dialog');
  await evaluate("(()=>{const e=document.querySelector('#modal input');e.value='화면 검증 폴더';e.dispatchEvent(new Event('input',{bubbles:true}))})()");
  await click('#modal button:not(#closeModal)');await until("!document.querySelector('#modal').open");
  await until("document.querySelector('#fileList').innerText.includes('화면 검증 폴더')");check('browser-creates-folder',true);
  await evaluate("(()=>{const e=[...document.querySelectorAll('#fileList .file-name')].find(e=>e.innerText.includes('화면 검증 폴더'));if(!e)throw Error('new folder missing');e.dataset.qaTarget='folder'})()");
  await click('[data-qa-target="folder"]');await until("document.querySelector('#crumbs').innerText.includes('화면 검증 폴더')");check('browser-opens-folder',true);
  await click('#crumbs button');await until("!document.querySelector('#crumbs').innerText.includes('화면 검증 폴더')");
  const uploadFixture=path.join(out,'qa-browser-upload.txt');fs.writeFileSync(uploadFixture,'Browser-created upload fixture.\n');
  const doc=await call('DOM.getDocument'),input=await call('DOM.querySelector',{nodeId:doc.root.nodeId,selector:'#fileInput'});
  if(!input.nodeId)throw Error('file-picker input unavailable');
  await call('DOM.setFileInputFiles',{nodeId:input.nodeId,files:[uploadFixture]});
  try{await until("document.querySelector('#fileList').innerText.includes('qa-browser-upload.txt')",30000);}
  catch(error){const detail=await evaluate("({capabilities,scope,path,toast:document.querySelector('#toast')?.innerText,queue:document.querySelector('#uploadQueue')?.innerText,modal:document.querySelector('#modal')?.innerText,fileCount:document.querySelector('#fileInput')?.files?.length})");fs.writeFileSync(path.join(out,label+'-upload-diagnostic.json'),JSON.stringify(detail,null,2));await screenshot('upload-failure');throw error;}
  check('browser-file-picker-upload',true);
  await evaluate("(()=>{const e=[...document.querySelectorAll('#fileList .file-name')].find(e=>e.innerText.includes('qa-browser-upload.txt'));e.dataset.qaTarget='preview'})()");
  await click('[data-qa-target="preview"]');await until(visible('#viewer:not(.hidden)'));await until("document.querySelector('#viewer').innerText.includes('Browser-created upload fixture.')");check('browser-text-preview-opens-and-matches-upload',true);await screenshot('text-preview');await click('#viewerClose');
  await screenshot('files-desktop');
  await click('.rail [data-page="settings"]');await until(visible('#settingsPage:not(.hidden)'));await screenshot('settings-desktop');
  await click('.rail [data-page="files"]');await until(visible('#filesPage:not(.hidden)'));
  await viewport(390,844,true);await delay(400);await screenshot('files-mobile');
  check('mobile-no-horizontal-overflow',await evaluate('document.documentElement.scrollWidth<=innerWidth+1'));
  const actionRects=await evaluate("['menu','mobileUpload','accountMenu'].map(id=>{const e=document.getElementById(id),r=e.getBoundingClientRect();return {id,visible:!!e.getClientRects().length,w:r.width,h:r.height,x:r.x,right:r.right}})");fs.writeFileSync(path.join(out,label+'-mobile-actions.json'),JSON.stringify(actionRects,null,2));check('mobile-visible-main-actions-fit',actionRects.filter(r=>r.visible).every(r=>r.w>=24&&r.h>=24&&r.x>=0&&r.right<=390+1),actionRects);
  await click('#menu');check('mobile-drawer-opens',await evaluate("document.getElementById('menu').getAttribute('aria-expanded')==='true'"));await screenshot('drawer-mobile');await call('Input.dispatchKeyEvent',{type:'keyDown',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});await call('Input.dispatchKeyEvent',{type:'keyUp',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});await delay(100);
  check('escape-closes-drawer',await evaluate("document.getElementById('menu').getAttribute('aria-expanded')==='false'"));
  for(const width of [320,768]){await viewport(width,844,width<768);check('layout-no-horizontal-overflow-'+width,await evaluate('document.documentElement.scrollWidth<=innerWidth+1'));}
  await viewport(1440,960);await evaluate("setTheme('dark')");await delay(200);await screenshot('files-dark');
  await evaluate("setTheme('light')");
  await evaluate("document.querySelector('.skip-link').focus()");await call('Input.dispatchKeyEvent',{type:'keyDown',key:'Enter',code:'Enter',windowsVirtualKeyCode:13});await call('Input.dispatchKeyEvent',{type:'keyUp',key:'Enter',code:'Enter',windowsVirtualKeyCode:13});
  check('skip-link-focuses-current-main-content',await evaluate("document.activeElement.id==='mainContent'"));
  // Keep the original assertion, then check navigation and tab order.
  for(const page of ['settings','trash','admin']){
   await click('.rail [data-page="'+page+'"]');await until(visible('#'+page+'Page:not(.hidden)'));
   await evaluate("document.querySelector('.skip-link').focus()");
   await call('Input.dispatchKeyEvent',{type:'keyDown',key:'Enter',code:'Enter',windowsVirtualKeyCode:13});
   await call('Input.dispatchKeyEvent',{type:'keyUp',key:'Enter',code:'Enter',windowsVirtualKeyCode:13});
   check('skip-link-preserves-'+page+'-page',await evaluate("document.activeElement.id==='mainContent'&&currentPage==="+JSON.stringify(page)));
   await call('Input.dispatchKeyEvent',{type:'keyDown',key:'Tab',code:'Tab',windowsVirtualKeyCode:9});
   await call('Input.dispatchKeyEvent',{type:'keyUp',key:'Tab',code:'Tab',windowsVirtualKeyCode:9});
   check('tab-after-skip-stays-in-'+page+'-main',await evaluate("document.querySelector('#mainContent').contains(document.activeElement)"));
  }
  await click('.rail [data-page="files"]');await until(visible('#filesPage:not(.hidden)'));
  await call('Emulation.setEmulatedMedia',{features:[{name:'prefers-reduced-motion',value:'reduce'}]});check('reduced-motion-disables-transition',await evaluate("getComputedStyle(document.querySelector('#menu')).transitionDuration.split(',').every(v=>parseFloat(v)===0)"));
  await evaluate("window.scrollTo(0,0)");await click('#accountMenu');await until(visible('#accountSignOut'));await click('#accountSignOut');await until(visible('#login:not(.hidden)'));
  check('real-browser-signout',true);check('no-unhandled-javascript-exceptions',errors.length===0,errors);
 }catch(error){fatal=error;checks.push({name:'scenario-completes',passed:false,detail:error.message});throw error;}finally{
  if(ws){ws.close();for(const p of pending.values()){clearTimeout(p.timer);p.reject(Error('browser closed'))}}
  child.kill('SIGTERM');await delay(500);if(child.exitCode===null)child.kill('SIGKILL');fs.closeSync(log);
  const report={label,checks,errors,passed:checks.length>0&&checks.every(c=>c.passed),timestamp:new Date().toISOString()};fs.writeFileSync(path.join(out,label+'-browser.json'),JSON.stringify(report,null,2));console.log(JSON.stringify(report));if(!report.passed)process.exitCode=1;
 }
}
main().catch(e=>{console.error(e.stack);process.exitCode=1});
