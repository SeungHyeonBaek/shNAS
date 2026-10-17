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
  await until(visible('#login:not(.hidden)'));await screenshot('login');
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
  await until('!!navigator.serviceWorker.controller');
  check('new-stylesheet-cached',await evaluate("(async()=>{const c=await caches.open('shnas-shell-v209-clean-ui-20261012');return !!await c.match('/assets/shnas-clean-r209.css?v=20261012-r209-clean-ui')})()"));
  const rows=[];
  for(const density of ['compact','cozy','roomy']){
   await click('[data-density='+density+']');await delay(250);
   rows.push(await evaluate("document.querySelector('#fileList .file-row').getBoundingClientRect().height"));
  }
  check('density-still-changes-row-height',rows[0]<rows[1]&&rows[1]<rows[2],rows);
  await click('[data-density=cozy]');
  for(const theme of ['light','dark']){
   await evaluate("document.documentElement.dataset.theme="+JSON.stringify(theme));
   const tokens=await evaluate("(()=>{const s=getComputedStyle(document.documentElement);return ['--ink','--muted','--panel','--paper'].map(p=>s.getPropertyValue(p).trim())})()");
   const lum=h=>{const x=h.slice(1).match(/../g).map(v=>parseInt(v,16)/255).map(v=>v<=.04045?v/12.92:((v+.055)/1.055)**2.4);return x[0]*.2126+x[1]*.7152+x[2]*.0722};
   const contrast=(a,b)=>{const x=lum(a),y=lum(b);return (Math.max(x,y)+.05)/(Math.min(x,y)+.05)};
   check('text-contrast-'+theme,contrast(tokens[0],tokens[2])>=4.5&&contrast(tokens[1],tokens[2])>=4.5&&contrast(tokens[1],tokens[3])>=4.5,tokens);
   check('no-stacked-button-shadows-'+theme,await evaluate("['#accountMenu','#viewToggle','#newFolder'].every(s=>getComputedStyle(document.querySelector(s)).boxShadow==='none')"));
  }
  await evaluate("document.documentElement.dataset.theme='light'");
  await viewport(390,844,true);
  check('mobile-primary-controls-touch-size',await evaluate("['#menu','#accountMenu','#toolsMenu','.toolbar .upload.lime','.bottom button'].every(s=>{const r=document.querySelector(s).getBoundingClientRect();return r.width>=44&&r.height>=44})"));
  await call('Emulation.setEmulatedMedia',{features:[{name:'prefers-reduced-motion',value:'reduce'}]});
  await delay(200);
  check('reduced-motion-buttons',await evaluate("getComputedStyle(document.querySelector('#accountMenu')).transitionDuration==='0s'"));
  await call('Emulation.setEmulatedMedia',{features:[{name:'prefers-reduced-motion',value:'no-preference'}]});
  await viewport(1440,960);await click('#viewToggle');await delay(250);check('grid-view-opens',await evaluate("document.querySelector('#fileList').classList.contains('grid')"));await screenshot('grid');await click('#viewToggle');
  await click('.rail [data-page=settings]');await until(visible('#settingsPage:not(.hidden)'));await screenshot('settings');
  await viewport(390,844,true);check('settings-mobile-no-overflow',await evaluate('document.documentElement.scrollWidth<=innerWidth+1'));await screenshot('settings-mobile');
  await click('.bottom [data-page=trash]');await until(visible('#trashPage:not(.hidden)'));check('trash-mobile-no-overflow',await evaluate('document.documentElement.scrollWidth<=innerWidth+1'));
  await evaluate('showLogin()');await viewport(390,844,true);await screenshot('login-mobile');
  check('login-mobile-no-overflow',await evaluate('document.documentElement.scrollWidth<=innerWidth+1'));
  await viewport(1440,960);await evaluate("document.documentElement.dataset.theme='light'");await screenshot('login-light');
  await evaluate("document.documentElement.dataset.theme='dark'");await screenshot('login-dark');
  check('no-unhandled-javascript-exceptions',errors.length===0,errors);
 }catch(error){fatal=error;checks.push({name:'scenario-completes',passed:false,detail:error.message});console.error(error.stack)}finally{
  if(ws){ws.close();for(const p of pending.values()){clearTimeout(p.timer);p.reject(Error('browser closed'))}}
  child.kill('SIGTERM');await delay(500);if(child.exitCode===null)child.kill('SIGKILL');fs.closeSync(log);
  const report={label,checks,errors,passed:checks.length>0&&checks.every(c=>c.passed),timestamp:new Date().toISOString()};fs.writeFileSync(path.join(out,label+'-browser.json'),JSON.stringify(report,null,2));console.log(JSON.stringify(report));
  if(!report.passed&&!label.startsWith('baseline'))process.exitCode=1;
 }
}
main().catch(e=>{console.error(e.stack);process.exitCode=1});
