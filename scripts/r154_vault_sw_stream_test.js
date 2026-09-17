// Drives the real sw.js through a real browser: it registers the worker, opens a
// vault stream session with a synthetic AES-GCM item, and reads it back through the
// virtual URL. The range math has its own unit test; what this proves is the plumbing
// (postMessage handshake, Range interception, 206 framing, streamed body, teardown).
const http=require('http');
const fs=require('fs');
const path=require('path');
const os=require('os');
const crypto=require('crypto');
const {spawn}=require('child_process');
const WebSocket=require('/usr/share/nodejs/ws');

const WEB=path.resolve(__dirname,'..','web');
const TYPES={'.html':'text/html; charset=utf-8','.js':'text/javascript; charset=utf-8','.css':'text/css; charset=utf-8'};
// The chunk size is injectable because it selects a code path, not just a size:
// the worker splits a chunk's ciphertext into concurrent sub-ranges only above
// VAULT_CHUNK_SPLIT_MIN_BYTES, so a 1 MiB run never exercises reassembly. Running
// the same checks at 8 MiB -- the size real stored items use -- covers both.
const CHUNK=Number(process.env.SHNAS_TEST_CHUNK_BYTES||String(1<<20));
if(!Number.isSafeInteger(CHUNK)||CHUNK<=0)throw new Error('SHNAS_TEST_CHUNK_BYTES must be a positive integer');
const SIZE=5*CHUNK+12345;
const TAG=28;
let failures=0,checks=0;
function check(name,pass,detail){
 checks++;
 if(pass)return;
 failures++;
 console.log('FAIL '+name+(detail===undefined?'':' :: '+JSON.stringify(detail)));
}

// Build one encrypted item with the exact layout the upload path produces.
const rawKey=crypto.randomBytes(32);
const plain=crypto.randomBytes(SIZE);
const ITEM_ID='probe-item';
const chunkCount=Math.ceil(SIZE/CHUNK);
function seal(){
 const parts=[];
 for(let index=0;index<chunkCount;index++){
  const from=index*CHUNK,to=Math.min(SIZE,from+CHUNK);
  const nonce=crypto.randomBytes(12);
  const aad=Buffer.from('shNAS-vault-v1:part:'+ITEM_ID+':'+index+':'+SIZE);
  const cipher=crypto.createCipheriv('aes-256-gcm',rawKey,nonce);
  cipher.setAAD(aad);
  const body=Buffer.concat([cipher.update(plain.subarray(from,to)),cipher.final()]);
  parts.push(Buffer.concat([nonce,body,cipher.getAuthTag()]));
 }
 return Buffer.concat(parts);
}
const cipherBytes=seal();
let rangeRequests=0;
let upstreamBytes=0;
// Read-ahead is only observable when a request takes time. The delay makes the
// worker's overlap measurable, and peakInflight records it.
let rangeDelayMs=0;
let inflight=0,peakInflight=0;

function serve(){
 return new Promise(resolve=>{
  const server=http.createServer((request,response)=>{
   const url=new URL(request.url,'http://x');
   let name=decodeURIComponent(url.pathname);
   // The worker must be served from the scope it claims, exactly as production does.
   if(name==='/sw.js'||name==='/assets/sw.js'){
    response.writeHead(200,{'content-type':TYPES['.js'],'service-worker-allowed':'/','cache-control':'no-cache'});
    fs.createReadStream(path.join(WEB,'sw.js')).pipe(response);
    return;
   }
   if(name==='/__probe_counter__'){
    response.writeHead(200,{'content-type':'application/json','cache-control':'no-store'});
    response.end(JSON.stringify({count:rangeRequests,bytes:upstreamBytes,peak:peakInflight}));
    return;
   }
   if(name==='/__probe_delay__'){
    rangeDelayMs=Number(url.searchParams.get('ms'))||0;
    peakInflight=0;inflight=0;
    response.writeHead(200,{'content-type':'application/json','cache-control':'no-store'});
    response.end(JSON.stringify({delay:rangeDelayMs}));
    return;
   }
   if(name==='/__probe.html'){
    response.writeHead(200,{'content-type':TYPES['.html']});
    fs.createReadStream(path.join(__dirname,'r154_vault_sw_probe.html')).pipe(response);
    return;
   }
   // Stands in for /api/v2/vault/items/{id}: ciphertext with Range support.
   if(name.startsWith('/api/v2/vault/items/')){
    const raw=request.headers.range;
    if(!raw){
     upstreamBytes+=cipherBytes.length;
     response.writeHead(200,{'content-type':'application/octet-stream','accept-ranges':'bytes','content-length':String(cipherBytes.length)});
     response.end(cipherBytes);
     return;
    }
    rangeRequests++;
    const match=/^bytes=(\d+)-(\d+)$/.exec(raw);
    if(!match){response.writeHead(416);response.end();return}
    const start=Number(match[1]),end=Math.min(Number(match[2]),cipherBytes.length-1);
    if(start>end||start>=cipherBytes.length){response.writeHead(416);response.end();return}
    const slice=cipherBytes.subarray(start,end+1);
    upstreamBytes+=slice.length;
    inflight++;if(inflight>peakInflight)peakInflight=inflight;
    const send=()=>{
     inflight--;
     response.writeHead(206,{
      'content-type':'application/octet-stream','accept-ranges':'bytes',
      'content-length':String(slice.length),
      'content-range':'bytes '+start+'-'+end+'/'+cipherBytes.length
     });
     response.end(slice);
    };
    if(rangeDelayMs)setTimeout(send,rangeDelayMs);else send();
    return;
   }
   // Keep this tiny test server in sync with the extensionless navigation routes
   // that production exposes and the service worker pre-caches. Returning 404 for
   // even one of these makes cache.addAll() reject, leaving serviceWorker.ready
   // pending forever and orphaning Chromium when an outer timeout kills Node.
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
function availablePort(){
 return new Promise((resolve,reject)=>{
  const probe=http.createServer();
  probe.once('error',reject);
  probe.listen(0,'127.0.0.1',()=>{
   const address=probe.address();
   const port=address&&typeof address==='object'?address.port:0;
   probe.close(error=>error?reject(error):resolve(port));
  });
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
 const port=await availablePort();
 const profile=fs.mkdtempSync(path.join(os.tmpdir(),'r154-vault-sw-'));
 const chrome=spawn('/snap/bin/chromium',['--headless=new','--no-sandbox','--disable-gpu','--disable-dev-shm-usage',
  '--remote-debugging-port='+port,'--user-data-dir='+profile,'--window-size=1024,768','about:blank'],{stdio:'ignore'});
 let socket;
 let cleaned=false;
 const cleanup=()=>{
  if(cleaned)return;
  cleaned=true;
  try{socket?.close()}catch{}
  try{chrome.kill('SIGKILL')}catch{}
  try{server.close()}catch{}
  try{fs.rmSync(profile,{recursive:true,force:true})}catch{}
 };
 const onTerm=()=>{cleanup();process.exit(143)};
 const onInterrupt=()=>{cleanup();process.exit(130)};
 process.once('SIGTERM',onTerm);
 process.once('SIGINT',onInterrupt);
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
  await send('Runtime.enable');
  await send('Page.enable');
  const evaluate=async expression=>{
   const bounded='Promise.race([Promise.resolve().then(()=>('+expression+')),new Promise((_,reject)=>setTimeout(()=>reject(new Error("probe-evaluation-timeout")),30000))])';
   const result=await send('Runtime.evaluate',{expression:bounded,awaitPromise:true,returnByValue:true});
   if(result.exceptionDetails)throw new Error((result.exceptionDetails.exception?.description||'evaluate-failed').slice(0,400));
   return result.result.value;
  };
  await send('Page.navigate',{url:origin+'/__probe.html'});
  await new Promise(r=>setTimeout(r,1200));

  const ready=await evaluate('window.registerWorker()');
  check('worker-controls-page',ready===true,ready);

  const opened=await evaluate('window.openStream('+JSON.stringify({
   id:ITEM_ID,rawKey:rawKey.toString('base64'),chunkSize:CHUNK,chunkCount,plaintextSize:SIZE,mime:'video/mp4'
  })+')');
  check('handshake-acknowledged',opened===true,opened);

  // A no-Range read must be a complete, valid 200: an element that cannot do ranges
  // still has to play.
  const whole=await evaluate('window.readAll()');
  check('full-read-status',whole&&whole.status===200,whole&&whole.status);
  check('full-read-length',whole&&whole.length===SIZE,whole&&whole.length);
  check('full-read-digest',whole&&whole.digest===crypto.createHash('sha256').update(plain).digest('hex'),whole&&whole.digest);
  check('full-read-mime',whole&&whole.type==='video/mp4',whole&&whole.type);
  check('accept-ranges-advertised',whole&&whole.acceptRanges==='bytes',whole&&whole.acceptRanges);

  // Spot ranges: chunk boundaries and a mid-chunk seek are what a scrub produces.
  const spans=[[0,1023],[CHUNK-1,CHUNK+1023],[CHUNK,CHUNK],[3*CHUNK+7,3*CHUNK+40000],[SIZE-5,SIZE-1],[SIZE-1,SIZE-1]];
  for(const [from,to] of spans){
   const got=await evaluate('window.readRange('+from+','+to+')');
   const want=plain.subarray(from,to+1);
   check('range-'+from+'-'+to+'-status',got&&got.status===206,got&&got.status);
   check('range-'+from+'-'+to+'-header',got&&got.contentRange==='bytes '+from+'-'+to+'/'+SIZE,got&&got.contentRange);
   check('range-'+from+'-'+to+'-bytes',got&&got.digest===crypto.createHash('sha256').update(want).digest('hex'),got&&{len:got.length,want:want.length});
  }

  // An open-ended range is what a media element sends first.
  const openEnded=await evaluate('window.readOpen('+(2*CHUNK)+')');
  check('open-range-status',openEnded&&openEnded.status===206,openEnded&&openEnded.status);
  check('open-range-length',openEnded&&openEnded.length===SIZE-2*CHUNK,openEnded&&openEnded.length);
  check('open-range-digest',openEnded&&openEnded.digest===crypto.createHash('sha256').update(plain.subarray(2*CHUNK)).digest('hex'),openEnded&&openEnded.length);

  // A range past the end must be refused, not silently clamped to nothing.
  const bad=await evaluate('window.readRawRange("bytes=99999999-")');
  check('unsatisfiable-range',bad&&bad.status===416,bad&&bad.status);
  const malformed=await evaluate('window.readRawRange("items=0-10")');
  check('malformed-range',malformed&&malformed.status===416,malformed&&malformed.status);

  // Only the covering chunks may be fetched; fetching the whole file would be the
  // very regression this change removes.
  const narrow=await evaluate('window.countedRead('+(3*CHUNK)+','+(3*CHUNK+10)+')');
  check('narrow-read-ok',narrow&&narrow.status===206,narrow&&narrow.status);
  check('narrow-read-upstream-bytes',narrow&&narrow.upstream<=CHUNK+TAG,narrow);

  // Splitting the critical chunk into concurrent sub-ranges is what keeps start-up
  // latency off the size of a stored chunk. Whether it engages depends on the chunk
  // size, so assert the behaviour that matches this run rather than assuming one:
  // above the threshold the covering chunk must arrive as several requests, below it
  // as exactly one. Without this, a reassembly bug passes unnoticed -- reversing the
  // pieces left the 1 MiB run green because the path never ran.
  const SPLIT_MIN=2*1024*1024,SPLIT_WAYS=4;
  const splitExpected=CHUNK+TAG>=SPLIT_MIN;
  const counted=await evaluate('window.countedRead(0,1023)');
  const requests=counted&&counted.requests;
  check('first-chunk-bytes-intact',counted&&counted.status===206&&counted.length===1024,counted);
  if(splitExpected)check('critical-chunk-split',requests===SPLIT_WAYS,{requests,expected:SPLIT_WAYS,chunk:CHUNK});
  else check('small-chunk-not-split',requests===1,{requests,chunk:CHUNK});

  // Start-up and seek latency: with a slow upstream, chunks have to overlap.
  // Pulling one at a time made every chunk pay a full round trip in sequence,
  // which is what made a large secure-folder video feel like it never buffered.
  const DELAY=60;
  await evaluate('fetch(\'/__probe_delay__?ms='+DELAY+'\').then(r=>r.json())');
  const spanChunks=4;
  const timed=await evaluate('window.timedRead(0,'+(spanChunks*CHUNK-1)+')');
  const counters=await evaluate('fetch(\'/__probe_counter__\',{cache:\'no-store\'}).then(r=>r.json())');
  await evaluate('fetch(\'/__probe_delay__?ms=0\').then(r=>r.json())');
  check('readahead-bytes-correct',timed&&timed.digest===crypto.createHash('sha256').update(plain.subarray(0,spanChunks*CHUNK)).digest('hex'),timed&&timed.length);
  check('readahead-overlaps-requests',counters&&counters.peak>=2,counters);
  console.log('READAHEAD peak='+(counters&&counters.peak)+' ms='+(timed&&timed.ms)+' serialFloor='+(DELAY*spanChunks));
  // Fully serial would cost at least spanChunks round trips; overlapping keeps the
  // round-trip part below that. The comparison is only about round trips, so the
  // work that does not overlap has to be allowed for: transferring and decrypting
  // spanChunks*CHUNK is real and grows with the chunk size, which is why a bound of
  // DELAY*spanChunks alone fails at 8 MiB whether or not chunks are split. Measured
  // here: ~10 ms to decrypt 8 MiB, plus the transfer itself.
  const transferAllowanceMs=Math.round(spanChunks*CHUNK/(1024*1024)*30);
  const latencyBound=DELAY*spanChunks+transferAllowanceMs;
  check('readahead-beats-serial-latency',timed&&timed.ms<latencyBound,{ms:timed&&timed.ms,bound:latencyBound,serialFloor:DELAY*spanChunks,transferAllowanceMs,peak:counters&&counters.peak});

  // Closing the session must make the virtual URL dead, so a locked vault cannot be
  // read through a stale URL.
  const closed=await evaluate('window.closeStream()');
  check('closed-session-404',closed&&closed.status===404,closed&&closed.status);
 }finally{
  process.removeListener('SIGTERM',onTerm);
  process.removeListener('SIGINT',onInterrupt);
  cleanup();
 }
 console.log((failures?'VAULT_SW_FAIL ':'VAULT_SW_OK ')+(checks-failures)+'/'+checks+' checks');
 process.exit(failures?1:0);
})().catch(error=>{console.log('VAULT_SW_ERROR '+error.message);process.exit(1)});
