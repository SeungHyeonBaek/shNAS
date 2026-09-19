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
  const baseline=label.startsWith('baseline');
  await viewport(1440,960);await call('Page.navigate',{url:base});
  await until(visible('#login:not(.hidden)'));
  await evaluate(`(()=>{document.querySelector('#username').value='qa-admin';document.querySelector('#password').value='r203-isolated-test-password';document.querySelector('#loginForm').requestSubmit()})()`);
  await until(visible('#app:not(.hidden)'));await until("document.querySelectorAll('#fileList .file-row').length>=7");
  await evaluate('document.fonts.ready.then(()=>true)');await delay(900);
  check('actual-app-login-and-fixture-list',true);
  const views=[['desktop',1440,960,'light',''],['desktop-dark',1440,960,'dark',''],['mobile',390,844,'light',''],['mobile-dark',390,844,'dark',''],['compact',320,740,'light',''],['tablet',768,960,'light',''],['persona',1440,960,'light','persona4'],['persona-mobile',390,844,'dark','persona4']];
  const snapshots={};
  for(const [name,w,h,theme,custom] of views){
   await viewport(w,h,w<769);
   await evaluate(`(()=>{const r=document.documentElement;r.dataset.theme=${JSON.stringify(theme)};if(${JSON.stringify(custom)})r.dataset.customTheme=${JSON.stringify(custom)};else delete r.dataset.customTheme;document.activeElement?.blur();window.scrollTo(0,0)})()`);
   await delay(850);
   check('no-horizontal-overflow-'+name,await evaluate('document.documentElement.scrollWidth<=innerWidth+1'));
   snapshots[name]=await evaluate(`(()=>{const props=['display','position','width','height','padding','margin','gap','color','backgroundColor','borderColor','borderWidth','borderRadius','boxShadow','fontFamily','fontSize','fontWeight','lineHeight','letterSpacing','opacity','transform'];return Array.from(document.querySelectorAll('#app>.rail,main>header,#filesPage,#scopeTabs,#fileList,#fileList .file-row,.archive,#menu,#accountMenu,#mobileUpload,.bottom')).filter(e=>e.getClientRects().length).map(e=>{const s=getComputedStyle(e),r=e.getBoundingClientRect();return {key:e.id||e.className,rect:[r.x,r.y,r.width,r.height].map(v=>Math.round(v*100)/100),style:Object.fromEntries(props.map(p=>[p,s[p]]))}})})()`);
   await screenshot(name);
  }
  fs.writeFileSync(path.join(out,label+'-styles.json'),JSON.stringify(snapshots,null,2));
  await viewport(1440,960);await evaluate("delete document.documentElement.dataset.customTheme;document.documentElement.dataset.theme='light';window.scrollTo(0,0)");await delay(400);
  await click('#newFolder');await until(visible('#modal[open]'));await delay(100);
  const initialFocus=await evaluate("document.activeElement===document.querySelector('#modalBody input')");
  check('dialog-prefers-name-input',initialFocus);
  const rect=await evaluate("(()=>{const r=document.querySelector('#modal').getBoundingClientRect();return {x:r.x,y:r.y,right:r.right,bottom:r.bottom}})()");
  async function point(x,y){await call('Input.dispatchMouseEvent',{type:'mousePressed',button:'left',clickCount:1,x,y});await call('Input.dispatchMouseEvent',{type:'mouseReleased',button:'left',clickCount:1,x,y});await delay(100)}
  await point(rect.x+4,rect.y+4);
  check('dialog-inner-padding-does-not-dismiss',await evaluate("document.querySelector('#modal').open"));
  if(!await evaluate("document.querySelector('#modal').open"))await click('#newFolder');
  await point(Math.max(1,rect.x-12),Math.max(1,rect.y-12));
  check('genuine-backdrop-click-dismisses',!await evaluate("document.querySelector('#modal').open"));
  await click('#newFolder');await until(visible('#modal[open]'));
  await call('Input.dispatchKeyEvent',{type:'keyDown',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});await call('Input.dispatchKeyEvent',{type:'keyUp',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});await delay(100);
  check('escape-closes-modal-and-restores-trigger',await evaluate("!document.querySelector('#modal').open&&document.activeElement.id==='newFolder'"));
  await evaluate("modal('<h2 id=modalTitle>One</h2><input id=oldInput>');document.querySelector('#modal').close();modal('<h2 id=modalTitle>Two</h2><input id=newInput>')");await delay(100);
  check('reopened-modal-keeps-new-input-focus',await evaluate("document.querySelector('#modal').open&&document.activeElement.id==='newInput'"));
  await evaluate("document.querySelector('#modal').close()");await delay(100);
  if(!baseline){
   check('behavior-module-is-integrated',await evaluate("typeof ShNASUX==='object'"));
   await until('!!navigator.serviceWorker.controller');
   const cached=await evaluate(`(async()=>{const c=await caches.open('shnas-shell-v205-qa14-style-preserved');const values={};for(const name of ['app.js','behavior-r205.js']){const r=await c.match('/assets/'+name+'?v=20260919-qa14-style-preserved');if(!r){values[name]=null;continue}const h=await crypto.subtle.digest('SHA-256',await r.arrayBuffer());values[name]=Array.from(new Uint8Array(h),x=>x.toString(16).padStart(2,'0')).join('')}return values})()`);
   const crypto=require('crypto'),repo=path.resolve(__dirname,'..');
   for(const name of ['app.js','behavior-r205.js'])check('worker-cached-exact-'+name,cached[name]===crypto.createHash('sha256').update(fs.readFileSync(path.join(repo,'web',name))).digest('hex'));
   const notify=await evaluate("(()=>{ShNASUX.clearNotifications();for(let i=0;i<20;i++)toast('same message');const a=document.querySelectorAll('#toast .toast');return {count:a.length,text:a[0].textContent,tag:a[0].tagName,children:a[0].children.length,cls:a[0].className}})()");
   check('toast-collapse-duplicates',notify.count===1&&notify.text==='same message ×20');
   check('toast-original-element-and-class',notify.tag==='DIV'&&notify.children===0&&notify.cls==='toast');
   check('toast-count-bounded',await evaluate("(()=>{for(let i=0;i<20;i++)toast('message '+i);return document.querySelectorAll('#toast .toast').length===5})()"));
   check('toast-html-is-inert-text',await evaluate("(()=>{ShNASUX.clearNotifications();toast('<img src=x onerror=alert(1)>',true);const n=document.querySelector('#toast .toast');return n.children.length===0&&n.className==='toast bad'&&n.textContent.startsWith('<img')})()"));
   await evaluate("ShNASUX.clearNotifications();toast('focus paused');document.querySelector('#toast .toast').focus()");await delay(4150);
   check('focused-toast-survives-original-four-second-timeout',await evaluate("document.querySelectorAll('#toast .toast').length===1"));
   await call('Input.dispatchKeyEvent',{type:'keyDown',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});await call('Input.dispatchKeyEvent',{type:'keyUp',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
   check('escape-dismisses-focused-toast',await evaluate("document.querySelectorAll('#toast .toast').length===0"));
   const leases=await evaluate("(()=>{const n=document.querySelector('#fileList'),old=n.getBoundingClientRect().toJSON(),a=ShNASUX.beginLoading(n),b=ShNASUX.beginLoading(n);a.finish();const held=n.inert&&n.getAttribute('aria-busy')==='true';b.finish();return {held,restored:!n.inert&&!n.hasAttribute('aria-busy'),geometry:JSON.stringify(old)===JSON.stringify(n.getBoundingClientRect().toJSON())}})()");
   check('stale-loading-lease-cannot-release-newer-lease',leases.held);check('loading-restores-state-and-preserves-geometry',leases.restored&&leases.geometry);
   // Exercise the actual integrated loadFiles(), not an extracted model. All network
   // delays below are confined to this disposable local browser session.
   await evaluate("(()=>{scope='shared';path='';window.qaFetch=window.fetch;window.qaPending=[];window.fetch=(u,o)=>String(u).startsWith('/api/v2/files/list?')?new Promise(resolve=>qaPending.push(resolve)):qaFetch(u,o);window.qaFirst=loadFiles();window.qaSecond=loadFiles()})()");
   await until('qaPending.length===2');
   await evaluate("qaPending[0](new Response(JSON.stringify({items:[],total:0,folders:0,next_cursor:''}),{status:200,headers:{'Content-Type':'application/json'}}));qaFirst");
   check('actual-obsolete-list-request-does-not-unlock-current-list',await evaluate("document.querySelector('#fileList').inert&&document.querySelector('#fileList').getAttribute('aria-busy')==='true'"));
   await evaluate("qaPending[1](new Response(JSON.stringify({items:[],total:0,folders:0,next_cursor:''}),{status:200,headers:{'Content-Type':'application/json'}}));qaSecond");
   check('actual-current-list-request-restores-interaction',await evaluate("!document.querySelector('#fileList').inert"));
   await evaluate("window.fetch=qaFetch;scope='home';path='';loadFiles()");
   await evaluate("window.qaExternal=document.querySelector('#filesPage').animate([{opacity:.98},{opacity:1}],{duration:1000});window.qaSkipped=ShNASUX.enter(document.querySelector('#filesPage'))");
   check('external-theme-animation-takes-precedence',await evaluate('qaSkipped===null&&qaExternal.playState!==\'idle\''));
   await evaluate('qaExternal.cancel()');
   await call('Emulation.setEmulatedMedia',{features:[{name:'prefers-reduced-motion',value:'reduce'}]});
   check('reduced-motion-does-not-add-animation',await evaluate("ShNASUX.enter(document.querySelector('#filesPage'))===null&&ShNASUX.diagnostics().animations===0"));
   await call('Emulation.setEmulatedMedia',{features:[{name:'prefers-reduced-motion',value:'no-preference'}]});
   await evaluate("for(let i=0;i<100;i++)ShNASUX.enter(document.querySelector('#filesPage'))");
   check('rapid-navigation-effect-count-bounded',await evaluate('ShNASUX.diagnostics().animations<=1'));
   await delay(250);check('finished-effects-are-released',await evaluate('ShNASUX.diagnostics().animations===0'));
   await evaluate("toast('clear at signout');ShNASUX.beginLoading(document.querySelector('#fileList'));showLogin()");
   check('real-session-reset-clears-notices-loading-effects',await evaluate("JSON.stringify(ShNASUX.diagnostics())===JSON.stringify({animations:0,loads:0,notices:0})&&!document.querySelector('#fileList').inert&&document.querySelector('#toast').children.length===0"));
  }
  check('no-unhandled-javascript-exceptions',errors.length===0,errors);
 }catch(error){fatal=error;checks.push({name:'scenario-completes',passed:false,detail:error.message});console.error(error.stack)}finally{
  if(ws){ws.close();for(const p of pending.values()){clearTimeout(p.timer);p.reject(Error('browser closed'))}}
  child.kill('SIGTERM');await delay(500);if(child.exitCode===null)child.kill('SIGKILL');fs.closeSync(log);
  const report={label,checks,errors,passed:checks.length>0&&checks.every(c=>c.passed),timestamp:new Date().toISOString()};fs.writeFileSync(path.join(out,label+'-browser.json'),JSON.stringify(report,null,2));console.log(JSON.stringify(report));
  if(!report.passed&&!label.startsWith('baseline'))process.exitCode=1;
 }
}
main().catch(e=>{console.error(e.stack);process.exitCode=1});
