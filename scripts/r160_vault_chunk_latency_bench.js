// Measures what a media element waits for before frame one: the time until the
// first bytes of an open-ended Range arrive through the vault stream. The chunk
// size is the variable, because AES-GCM authenticates a whole chunk, so no part of
// a chunk can be released before all of it has arrived and been decrypted.
//
// Run: node scripts/r160_vault_chunk_latency_bench.js
const http=require('http');
const fs=require('fs');
const path=require('path');
const crypto=require('crypto');
const {spawn}=require('child_process');
const WebSocket=require('/usr/share/nodejs/ws');

const WEB=path.resolve(__dirname,'..','web');
const TYPES={'.html':'text/html; charset=utf-8','.js':'text/javascript; charset=utf-8','.css':'text/css; charset=utf-8'};
const TAG=28;
const SIZE=64*1024*1024;
// Emulated link speed, shared across every in-flight response the way a real
// connection is. Modelling it per-response would give each parallel range its own
// private pipe, which hides the cost of fetching several chunks at once.
const LINK_BYTES_PER_MS=8*1024;
const TICK_MS=10;

const rawKey=crypto.randomBytes(32);
const plain=crypto.randomBytes(SIZE);
const ITEM_ID='bench-item';

function seal(chunkSize){
 const count=Math.ceil(SIZE/chunkSize);
 const parts=[];
 for(let index=0;index<count;index++){
  const from=index*chunkSize,to=Math.min(SIZE,from+chunkSize);
  const nonce=crypto.randomBytes(12);
  const aad=Buffer.from('shNAS-vault-v1:part:'+ITEM_ID+':'+index+':'+SIZE);
  const cipher=crypto.createCipheriv('aes-256-gcm',rawKey,nonce);
  cipher.setAAD(aad);
  const body=Buffer.concat([cipher.update(plain.subarray(from,to)),cipher.final()]);
  parts.push(Buffer.concat([nonce,body,cipher.getAuthTag()]));
 }
 return {cipher:Buffer.concat(parts),count};
}

let active=null;
// One shared pipe: every tick the budget is split evenly between the responses
// still sending, so N concurrent ranges each advance at 1/N of the link.
const inflightBodies=[];
let pumpTimer=null;
function tick(){
 if(!inflightBodies.length){clearInterval(pumpTimer);pumpTimer=null;return}
 const share=Math.max(1,Math.floor(LINK_BYTES_PER_MS*TICK_MS/inflightBodies.length));
 for(const entry of [...inflightBodies]){
  const piece=entry.slice.subarray(entry.offset,Math.min(entry.slice.length,entry.offset+share));
  entry.offset+=piece.length;
  if(piece.length)entry.response.write(piece);
  if(entry.offset>=entry.slice.length){
   entry.response.end();
   const at=inflightBodies.indexOf(entry);
   if(at>=0)inflightBodies.splice(at,1);
  }
 }
}
function pace(response,slice){
 inflightBodies.push({response,slice,offset:0});
 if(!pumpTimer)pumpTimer=setInterval(tick,TICK_MS);
}
function serve(){
 return new Promise(resolve=>{
  const server=http.createServer((request,response)=>{
   const url=new URL(request.url,'http://x');
   let name=decodeURIComponent(url.pathname);
   if(name==='/sw.js'||name==='/assets/sw.js'){
    response.writeHead(200,{'content-type':TYPES['.js'],'service-worker-allowed':'/','cache-control':'no-cache'});
    fs.createReadStream(path.join(WEB,'sw.js')).pipe(response);
    return;
   }
   if(name==='/__probe.html'){
    response.writeHead(200,{'content-type':TYPES['.html']});
    fs.createReadStream(path.join(__dirname,'r154_vault_sw_probe.html')).pipe(response);
    return;
   }
   if(name.startsWith('/api/v2/vault/items/')){
    const raw=request.headers.range;
    const cipher=active.cipher;
    let start=0,end=cipher.length-1,code=200;
    if(raw){
     const match=/^bytes=(\d+)-(\d+)?$/.exec(raw);
     if(!match){response.writeHead(416);response.end();return}
     start=Number(match[1]);
     end=match[2]===undefined?cipher.length-1:Math.min(Number(match[2]),cipher.length-1);
     if(start>end||start>=cipher.length){response.writeHead(416);response.end();return}
     code=206;
    }
    const slice=cipher.subarray(start,end+1);
    const headers={'content-type':'application/octet-stream','accept-ranges':'bytes','content-length':String(slice.length)};
    if(code===206)headers['content-range']='bytes '+start+'-'+end+'/'+cipher.length;
    response.writeHead(code,headers);
    pace(response,slice);
    return;
   }
   const shellRoutes={'/':'index.html','/office':'office.html','/text':'text.html','/hwp':'hwp.html'};
   if(shellRoutes[name])name='/'+shellRoutes[name];
   if(name.startsWith('/assets/'))name=name.slice('/assets'.length);
   const file=path.join(WEB,path.normalize(name).replace(/^([.][.][/\\])+/,''));
   if(!file.startsWith(WEB)||!fs.existsSync(file)||!fs.statSync(file).isFile()){response.writeHead(404);response.end('no');return}
   response.writeHead(200,{'content-type':TYPES[path.extname(file)]||'application/octet-stream'});
   fs.createReadStream(file).pipe(response);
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
 const port=9371;
 const chrome=spawn('/snap/bin/chromium',['--headless=new','--no-sandbox','--disable-gpu','--disable-dev-shm-usage',
  '--remote-debugging-port='+port,'--user-data-dir=/tmp/r160-chunk-bench','--window-size=1024,768','about:blank'],{stdio:'ignore'});
 const rows=[];
 let socket;
 try{
  const url=await endpoint(port);
  socket=new WebSocket(url,{perMessageDeflate:false,maxPayload:256*1024*1024});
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
  await send('Page.navigate',{url:origin+'/__probe.html'});
  await new Promise(r=>setTimeout(r,1200));
  const ready=await evaluate('window.registerWorker()');
  if(ready!==true)throw new Error('worker-not-controlling');

  for(const chunkSize of [8*1024*1024,4*1024*1024,2*1024*1024,1024*1024,512*1024]){
   active=seal(chunkSize);
   const opened=await evaluate('window.openStream('+JSON.stringify({
    id:ITEM_ID,rawKey:rawKey.toString('base64'),chunkSize,chunkCount:active.count,plaintextSize:SIZE,mime:'video/mp4'
   })+')');
   if(opened!==true)throw new Error('handshake-failed at '+chunkSize);
   // An element opens with "bytes=0-" and starts as soon as it has enough data.
   const got=await evaluate('window.timedFirstByte(0,'+(SIZE-1)+')');
   rows.push({chunkKiB:chunkSize/1024,firstByteMs:got.firstByteMs,chunks:active.count});
   console.log('chunk='+(chunkSize/1024)+'KiB chunks='+active.count+' firstByteMs='+got.firstByteMs);
  }
 }finally{
  try{socket?.close()}catch{}
  try{chrome.kill('SIGKILL')}catch{}
  server.close();
 }
 const base=rows.find(r=>r.chunkKiB===8192);
 for(const row of rows){
  if(!base||row===base)continue;
  console.log('speedup vs 8MiB at '+row.chunkKiB+'KiB: '+(base.firstByteMs/row.firstByteMs).toFixed(2)+'x');
 }
 console.log('CHUNK_LATENCY_DONE');
})().catch(error=>{console.log('BENCH_FAIL '+error.message);process.exit(1)});
