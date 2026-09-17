// The r162 fix is a timing fix, so it needs a timing test: a page that loads BEFORE
// any worker has activated. The previous code asked for navigator.serviceWorker.controller
// once, found null, and chose the whole-file path for the rest of that page's life.
//
// The check is the gate itself, driven in a real browser on a first-ever visit to a
// fresh profile: vaultSwStreamReady must resolve true even though the controller was
// null when the call was made.
//
// Run: node scripts/r162_vault_sw_gate_test.js
const http=require('http');
const fs=require('fs');
const path=require('path');
const {spawn}=require('child_process');
const WebSocket=require('/usr/share/nodejs/ws');

const WEB=path.resolve(__dirname,'..','web');
let failures=0,checks=0;
function check(name,pass,detail){
 checks++;
 if(pass)return;
 failures++;
 console.log('FAIL '+name+(detail===undefined?'':' :: '+JSON.stringify(detail)));
}
// Only the gate is under test, so the page carries just those functions rather than
// booting the whole app, which would need a session, a vault key and a real item.
function gateSource(){
 const raw=fs.readFileSync(path.join(WEB,'app.js'),'utf8');
 const from=raw.indexOf('const VAULT_SW_STREAM_MIN_BYTES=');
 const to=raw.indexOf('function vaultSwStreamClose(');
 if(from<0||to<0||to<=from)throw new Error('gate block not found in app.js');
 return raw.slice(from,to);
}
// Registration is kicked off inside the probe, so at the moment the gate is consulted
// the page is not controlled: exactly the state a cold load is in.
const PROBE=[
 'window.__probe=async function(){',
 ' const before=!!navigator.serviceWorker.controller;',
 ' navigator.serviceWorker.register("/sw.js",{scope:"/",updateViaCache:"none"});',
 ' const item={plaintext_size:64*1024*1024,chunk_size:8*1024*1024,chunk_count:8};',
 ' const layout=vaultSwStreamable(item,"video/mp4");',
 ' const ready=await vaultSwStreamReady(item,"video/mp4");',
 ' const after=!!navigator.serviceWorker.controller;',
 ' const small=await vaultSwStreamReady({plaintext_size:1024,chunk_size:1024,chunk_count:1},"video/mp4");',
 ' const wrongType=await vaultSwStreamReady(item,"application/pdf");',
 ' return {before,after,layout,ready,small,wrongType};',
 '};'
].join('');
function page(){
 return '<!doctype html><html><head><meta charset="utf-8"><title>gate</title></head><body><script>'+gateSource()+PROBE+'</script></body></html>';
}
function serve(){
 return new Promise(resolve=>{
  const server=http.createServer((request,response)=>{
   const url=new URL(request.url,'http://x');
   const name=decodeURIComponent(url.pathname);
   if(name==='/sw.js'){
    response.writeHead(200,{'content-type':'text/javascript; charset=utf-8','service-worker-allowed':'/','cache-control':'no-cache'});
    fs.createReadStream(path.join(WEB,'sw.js')).pipe(response);
    return;
   }
   if(name==='/'){
    response.writeHead(200,{'content-type':'text/html; charset=utf-8','cache-control':'no-store'});
    response.end(page());
    return;
   }
   const shellRoutes={'/office':'office.html','/text':'text.html','/hwp':'hwp.html'};
   if(shellRoutes[name]){
    const file=path.join(WEB,shellRoutes[name]);
    response.writeHead(200,{'content-type':'text/html; charset=utf-8','cache-control':'no-cache'});
    fs.createReadStream(file).pipe(response);
    return;
   }
   // The worker's install step is `cache.addAll(SHELL)`, and addAll is atomic: a single
   // 404 rejects it, the worker never installs, and no controller ever appears. Serving
   // the shell assets is therefore part of reproducing a real first load, not a
   // convenience -- without it this harness measures its own missing files.
   if(name.startsWith('/assets/')){
    const file=path.join(WEB,path.normalize(name.slice('/assets'.length)).replace(/^([.][.][/\\])+/,''));
    if(file.startsWith(WEB)&&fs.existsSync(file)&&fs.statSync(file).isFile()){
     response.writeHead(200,{'content-type':'application/octet-stream','cache-control':'no-cache'});
     fs.createReadStream(file).pipe(response);
     return;
    }
   }
   response.writeHead(404);response.end('no');
  });
  server.listen(0,'127.0.0.1',()=>resolve(server));
 });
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
(async()=>{
 const server=await serve();
 const origin='http://127.0.0.1:'+server.address().port;
 const port=Number(process.env.SHNAS_GATE_PORT||'9377');
 const profile='/tmp/r162-gate-profile-'+process.pid;
 const chrome=spawn('/snap/bin/chromium',['--headless=new','--no-sandbox','--disable-gpu','--disable-dev-shm-usage',
  '--remote-debugging-port='+port,'--user-data-dir='+profile,'--window-size=1024,768','about:blank'],{stdio:'ignore'});
 let socket;
 try{
  const url=await endpoint(port);
  socket=new WebSocket(url,{perMessageDeflate:false,maxPayload:64*1024*1024});
  const pending=new Map();let id=0,session='';
  socket.on('message',raw=>{
   const message=JSON.parse(raw);
   if(message.id&&pending.has(message.id)){
    const entry=pending.get(message.id);pending.delete(message.id);
    message.error?entry.reject(new Error(message.error.message)):entry.resolve(message.result);
   }
  });
  await new Promise((resolve,reject)=>{socket.on('open',resolve);socket.on('error',reject)});
  const send=(method,params={},useSession=true)=>new Promise((resolve,reject)=>{
   const next=++id;pending.set(next,{resolve,reject});
   const frame={id:next,method,params};
   if(useSession&&session)frame.sessionId=session;
   socket.send(JSON.stringify(frame));
  });
  const {targetId}=await send('Target.createTarget',{url:'about:blank'},false);
  const {sessionId}=await send('Target.attachToTarget',{targetId,flatten:true},false);
  session=sessionId;
  await send('Runtime.enable');await send('Page.enable');
  const evaluate=async expression=>{
   const result=await send('Runtime.evaluate',{expression,awaitPromise:true,returnByValue:true});
   if(result.exceptionDetails)throw new Error((result.exceptionDetails.exception?.description||'evaluate-failed').slice(0,400));
   return result.result.value;
  };
  await send('Page.navigate',{url:origin+'/'});
  await new Promise(r=>setTimeout(r,900));
  const got=await evaluate('window.__probe()');
  console.log('GATE '+JSON.stringify(got));
  // The premise: the page really was uncontrolled when the gate was consulted. If a
  // controller already existed the run proves nothing, so this is asserted, not assumed.
  check('page-started-uncontrolled',got&&got.before===false,got&&got.before);
  check('layout-says-streamable',got&&got.layout===true,got&&got.layout);
  check('gate-waits-for-controller',got&&got.ready===true,got&&got.ready);
  check('controller-arrived',got&&got.after===true,got&&got.after);
  // The wait must not turn the gate into a yes for everything.
  check('small-item-still-rejected',got&&got.small===false,got&&got.small);
  check('non-media-still-rejected',got&&got.wrongType===false,got&&got.wrongType);
 }finally{
  try{socket?.close()}catch{}
  try{chrome.kill('SIGKILL')}catch{}
  server.close();
 }
 console.log((failures?'VAULT_GATE_FAIL ':'VAULT_GATE_OK ')+(checks-failures)+'/'+checks+' checks');
 if(failures)process.exit(1);
})().catch(error=>{console.log('VAULT_GATE_ERROR '+error.message);process.exit(1)});
