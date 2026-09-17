// Does splitting the critical chunk into concurrent sub-ranges actually shorten
// time-to-first-byte? The r160 bench cannot answer that: it divides one fixed
// budget evenly among in-flight responses, so by construction N parallel ranges
// each run at 1/N and splitting is exactly break-even. That models a link already
// saturated by a single response.
//
// Real links are usually not: one HTTP/1.1 response is bounded by a single
// connection's window and pacing, which is why browsers open several. This bench
// models both regimes -- a per-connection ceiling below the link, and a link one
// response can saturate -- so the honest conclusion is visible either way.
//
// A treatment with no control proves nothing, so the number of ways is injected:
// the worker source is served with VAULT_CHUNK_SPLIT_WAYS rewritten, and running
// the bench at 1 way gives the unsplit baseline in the very same harness.
//
// Run: SHNAS_SPLIT_WAYS=1 node scripts/r162_vault_stream_split_bench.js
//      SHNAS_SPLIT_WAYS=4 node scripts/r162_vault_stream_split_bench.js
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
const CHUNK=8*1024*1024;
const TICK_MS=10;
const LINK_BYTES_PER_MS=8*1024;
const PER_CONNECTION_BYTES_PER_MS=2*1024;
const SPLIT_WAYS=Number(process.env.SHNAS_SPLIT_WAYS||'4');
if(!Number.isInteger(SPLIT_WAYS)||SPLIT_WAYS<1)throw new Error('SHNAS_SPLIT_WAYS must be a positive integer');
// Rewriting the constant is only meaningful if it is actually there; a silent
// no-op would make the control and the treatment identical and look like "no effect".
function workerSource(){
 const raw=fs.readFileSync(path.join(WEB,'sw.js'),'utf8');
 const pattern=/const VAULT_CHUNK_SPLIT_WAYS=\d+;/;
 if(!pattern.test(raw))throw new Error('VAULT_CHUNK_SPLIT_WAYS not found in sw.js');
 return raw.replace(pattern,'const VAULT_CHUNK_SPLIT_WAYS='+SPLIT_WAYS+';');
}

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
let perConnectionCap=PER_CONNECTION_BYTES_PER_MS;
const inflightBodies=[];
let pumpTimer=null;
let requestCount=0;
let upstreamBytes=0;
function tick(){
 if(!inflightBodies.length){clearInterval(pumpTimer);pumpTimer=null;return}
 // Each response may take up to its own ceiling; the link caps the sum. With a
 // ceiling below the link, one response cannot use the whole pipe.
 let budget=LINK_BYTES_PER_MS*TICK_MS;
 const ceiling=perConnectionCap*TICK_MS;
 for(const entry of [...inflightBodies]){
  if(budget<=0)break;
  const allowance=Math.min(ceiling,budget);
  const piece=entry.slice.subarray(entry.offset,Math.min(entry.slice.length,entry.offset+allowance));
  entry.offset+=piece.length;
  budget-=piece.length;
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
    response.end(workerSource());
    return;
   }
   if(name==='/__probe.html'){
    response.writeHead(200,{'content-type':TYPES['.html']});
    fs.createReadStream(path.join(__dirname,'r154_vault_sw_probe.html')).pipe(response);
    return;
   }
   if(name==='/__probe_counter__'){
    response.writeHead(200,{'content-type':'application/json'});
    response.end(JSON.stringify({count:requestCount,bytes:upstreamBytes}));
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
    requestCount++;
    const slice=cipher.subarray(start,end+1);
    upstreamBytes+=slice.length;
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
 const port=Number(process.env.SHNAS_BENCH_PORT||'9373');
 const chrome=spawn('/snap/bin/chromium',['--headless=new','--no-sandbox','--disable-gpu','--disable-dev-shm-usage',
  '--remote-debugging-port='+port,'--user-data-dir=/tmp/r162-split-bench-'+SPLIT_WAYS,'--window-size=1024,768','about:blank'],{stdio:'ignore'});
 let socket;
 const results=[];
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

  active=seal(CHUNK);
  for(const regime of [{name:'single-response-saturates-link',cap:LINK_BYTES_PER_MS},
                       {name:'per-connection-ceiling',cap:PER_CONNECTION_BYTES_PER_MS}]){
   perConnectionCap=regime.cap;
   const opened=await evaluate('window.openStream('+JSON.stringify({
    id:ITEM_ID,rawKey:rawKey.toString('base64'),chunkSize:CHUNK,chunkCount:active.count,plaintextSize:SIZE,mime:'video/mp4'
   })+')');
   if(opened!==true)throw new Error('handshake-failed');
   const before=requestCount,beforeBytes=upstreamBytes;
   const got=await evaluate('window.timedFirstByte(0,'+(SIZE-1)+')');
   const requests=requestCount-before,bytes=upstreamBytes-beforeBytes;
   results.push({regime:regime.name,firstByteMs:got.firstByteMs,requests,bytes,length:got.length});
   console.log('ways='+SPLIT_WAYS+' '+regime.name+': firstByteMs='+got.firstByteMs+' upstreamRequests='+requests+' upstreamBytes='+bytes);
  }
 }finally{
  try{socket?.close()}catch{}
  try{chrome.kill('SIGKILL')}catch{}
  server.close();
 }
 const expected=SIZE+active.count*TAG;
 for(const row of results){
  if(row.length!==SIZE)throw new Error('short read in '+row.regime+': '+row.length);
  if(row.bytes>expected)throw new Error('over-fetch in '+row.regime+': '+row.bytes+' > '+expected);
 }
 console.log('SPLIT_BENCH_DONE');
})().catch(error=>{console.log('BENCH_FAIL '+error.message);process.exit(1)});
