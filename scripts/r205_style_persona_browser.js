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
  await viewport(1440,960);await evaluate("document.documentElement.dataset.theme='light';document.documentElement.dataset.customTheme='persona4';document.activeElement?.blur();window.scrollTo(0,0)");await delay(900);
  const samples=[];
  for(let j=0;j<3;j++){
   samples.push(await evaluate(`(()=>{const rect=e=>{const r=e.getBoundingClientRect();return [r.x,r.y,r.width,r.height]};return {text:document.body.innerText,animations:document.getAnimations().map(a=>({name:a.animationName,currentTime:a.currentTime,playState:a.playState,target:a.effect?.target?.className,rect:a.effect?.target?rect(a.effect.target):null})),elements:[...document.querySelectorAll('#app *')].filter(e=>{const r=e.getBoundingClientRect();return r.y>=680&&r.y<860&&r.width>0&&r.height>0}).map(e=>({tag:e.tagName,id:e.id,cls:e.className,text:e.children.length?'':e.textContent,rect:rect(e)}))}})()`));
   await screenshot('persona-'+j);await delay(900);
  }
  await evaluate(`(async()=>{await document.fonts.ready;for(const a of document.getAnimations()){a.pause();const end=a.effect?.getComputedTiming().endTime;a.currentTime=Number.isFinite(end)?end:0;}await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))})()`);
  await screenshot('persona-synchronized');
  fs.writeFileSync(path.join(out,label+'-persona-probe.json'),JSON.stringify(samples,null,2));check('recorded-original-theme-frames',true);
 }catch(error){fatal=error;checks.push({name:'scenario-completes',passed:false,detail:error.message});console.error(error.stack)}finally{
  if(ws){ws.close();for(const p of pending.values()){clearTimeout(p.timer);p.reject(Error('browser closed'))}}
  child.kill('SIGTERM');await delay(500);if(child.exitCode===null)child.kill('SIGKILL');fs.closeSync(log);
  const report={label,checks,errors,passed:checks.length>0&&checks.every(c=>c.passed),timestamp:new Date().toISOString()};fs.writeFileSync(path.join(out,label+'-browser.json'),JSON.stringify(report,null,2));console.log(JSON.stringify(report));
  if(!report.passed&&!label.startsWith('baseline'))process.exitCode=1;
 }
}
main().catch(e=>{console.error(e.stack);process.exitCode=1});
