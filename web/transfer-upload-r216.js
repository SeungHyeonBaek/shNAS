/* r216 normal-file transfers. Durable receipt != bytes sent. No change to Vault encryption. */
(function(global){'use strict';
const MiB=1048576,TRANSIENT=new Set([408,425,429,500,502,503,504,520,521,522,523,524]);
function retryAfter(value,now=Date.now()){if(value==null)return 0;const raw=String(value).trim();const ms=/^\d+(\.\d+)?$/.test(raw)?Number(raw)*1000:Date.parse(raw)-now;return Number.isFinite(ms)?Math.max(0,Math.min(ms,60000)):0;}
function transient(e){return e?.networkFailure===true||e?.name==='TimeoutError'||TRANSIENT.has(Number(e?.status))||['upload-part-busy','upload-lease-conflict','upload-session-not-ready'].includes(e?.code);}
function delay(attempt,e){return Math.max(retryAfter(e?.retryAfter),Math.min(12000,500*2**attempt)*(0.8+Math.random()*.4));}
function wait(ms,signal){return new Promise((resolve,reject)=>{let timer;const abort=()=>{clearTimeout(timer);signal?.removeEventListener('abort',abort);reject(new DOMException('Transfer cancelled','AbortError'));};if(signal?.aborted)return abort();timer=setTimeout(()=>{signal?.removeEventListener('abort',abort);resolve();},ms);signal?.addEventListener('abort',abort,{once:true});});}
function bounded(work,signal,ms){return new Promise((resolve,reject)=>{let done=false;const finish=(fn,v)=>{if(done)return;done=true;clearTimeout(timer);signal?.removeEventListener('abort',abort);fn(v);};const abort=()=>finish(reject,new DOMException('Transfer cancelled','AbortError'));const timer=setTimeout(()=>finish(reject,Object.assign(Error('파일을 읽는 시간이 초과되었습니다.'),{name:'TimeoutError'})),ms);if(signal?.aborted)return abort();signal?.addEventListener('abort',abort,{once:true});Promise.resolve(work).then(v=>finish(resolve,v),e=>finish(reject,e));});}
function validParts(d,size){
 if(!Number.isSafeInteger(size)||size<0||!Number.isSafeInteger(d?.received_bytes)||d.received_bytes<0||d.received_bytes>size)return false;
 if(!Object.hasOwn(d,'part_size'))return true;
 if(!Number.isSafeInteger(d.part_size)||d.part_size<0||d.part_size>64*MiB||!Array.isArray(d.received_parts))return false;
 if(!d.part_size)return d.received_parts.length===0;
 const count=Math.ceil(size/d.part_size),set=new Set();let bytes=0;
 for(const index of d.received_parts){if(!Number.isSafeInteger(index)||index<0||index>=count||set.has(index))return false;set.add(index);bytes+=Math.min(d.part_size,size-index*d.part_size);}
 return d.state==='complete'||bytes===d.received_bytes;
}
const DIRECT_MAX=8*MiB,MEDIA_SUFFIX=/\.(jpe?g|png|webp|hei[cf]|dng|mp4|mov|m4v|3gpp?|webm|mkv)$/i;
function directFits(u,guest,media){return !!u&&u.kind!=='vault'&&!guest&&u.scope!=='shared'&&typeof u.key==='string'&&u.key.length>0&&u.key.length<=128&&Number.isSafeInteger(u.size)&&u.size>=0&&u.size<=DIRECT_MAX&&!(media&&MEDIA_SUFFIX.test(String(u.name||'')));}
const pure={retryAfter,transient,validParts,wait,directFits,DIRECT_MAX};if(typeof module==='object'&&module.exports)module.exports=pure;
if(typeof document==='undefined')return;if(global.ShNASTransferUpload)return;
let activeBytes=0,activeParts=0;const queue=[],runs=new Set();
function budget(){const mem=Number(navigator.deviceMemory)||8,slow=navigator.connection?.saveData||['slow-2g','2g'].includes(navigator.connection?.effectiveType);return {bytes:(slow||mem<=4?64:96)*MiB,parts:slow?2:mem<=4?3:6};}
function drain(){const b=budget();for(let i=0;i<queue.length;){const task=queue[i];if(task.signal.aborted){queue.splice(i,1);task.abort();continue;}if(activeParts>=b.parts||activeBytes+task.bytes>b.bytes){i++;continue;}queue.splice(i,1);task.signal.removeEventListener('abort',task.abort);activeParts++;activeBytes+=task.bytes;let used=false;task.resolve(()=>{if(used)return;used=true;activeParts--;activeBytes-=task.bytes;drain();});}}
function permit(bytes,signal){return new Promise((resolve,reject)=>{if(signal.aborted)return reject(new DOMException('Cancelled','AbortError'));const task={bytes,signal,resolve,abort:()=>{const i=queue.indexOf(task);if(i>=0)queue.splice(i,1);signal.removeEventListener('abort',task.abort);reject(new DOMException('Cancelled','AbortError'));}};signal.addEventListener('abort',task.abort,{once:true});queue.push(task);drain();});}
function ownerCurrent(run){return run.generation===sessionGeneration&&run.owner===me?.id&&run.u._transferRun===run;}
function check(run){if(!ownerCurrent(run)||run.controller.signal.aborted||run.u.canceling||run.u.terminal)throw new DOMException('Transfer context expired','AbortError');}
function update(run){if(!ownerCurrent(run))return;const u=run.u;u.inFlightBytes=[...run.flight.values()].reduce((a,b)=>a+b,0);u.percent=u.status==='done'?100:Math.min(99,Math.floor((u.offset+u.inFlightBytes)/Math.max(1,u.size)*100));refreshUploadProgress(u);}
function noteRetry(run,attempt){check(run);run.u.status='retrying';run.u.error=t('upload.err.retrying',attempt+1);renderUploads();}
async function retry(run,fn,max=6){for(let i=0;;i++){check(run);try{const value=await fn();check(run);return value;}catch(e){check(run);if(i>=max||!transient(e))throw e;noteRetry(run,i);await wait(delay(i,e),run.controller.signal);check(run);run.u.status='uploading';run.u.error='';renderUploads();}}}
async function control(run,url,body,extra){
 check(run);const controller=new AbortController(),abort=()=>controller.abort();run.controller.signal.addEventListener('abort',abort,{once:true});let expired=false;const timer=setTimeout(()=>{expired=true;controller.abort();},45000);
 try{const opts={...(extra||{}),signal:controller.signal,sessionGeneration:run.generation};const value=body===undefined?await uploadJson(url,opts):await uploadPost(url,body,opts);check(run);return value;}
 catch(e){check(run);if(expired)throw Object.assign(Error(t('upload.err.network')),{name:'TimeoutError',networkFailure:true});throw e;}
 finally{clearTimeout(timer);run.controller.signal.removeEventListener('abort',abort);}
}
async function readBytes(run,file,start,end){
 const deadline=Date.now()+180000;let attempt=0;
 for(;;){check(run);try{const buffer=await bounded(file.slice(start,end).arrayBuffer(),run.controller.signal,Math.max(1,deadline-Date.now()));check(run);if(buffer.byteLength===end-start)return buffer;}catch(e){check(run);if(!['NotReadableError','NotFoundError','SecurityError'].includes(e.name))throw e;}
  if(Date.now()>=deadline)throw Error(t('upload.err.icloudTimeout'));run.u.status='fetching';run.u.error=t('upload.err.icloud');renderUploads();await wait(Math.min(3000,350*1.6**attempt++),run.controller.signal);
 }
}
async function status(run){const u=run.u,d=await control(run,uploadStatusUrl(u.id,!!u.partSize));if(!uploadStatusDto(d,u)||!validParts(d,u.size))throw Object.assign(Error(t('upload.err.badStatus')),{code:'invalid-upload-status'});u.expires=d.expires;if(Object.hasOwn(d,'part_size'))u.partSize=d.part_size;u.receivedParts=d.received_parts||[];return d;}
function xhrPart(run,url,buffer,index,start,end){
 check(run);const target=new URL(url,location.origin);if(target.origin!==location.origin||!/^\/api\/v2\/uploads\/resumable\/[A-Za-z0-9_-]{20,128}$/.test(target.pathname))return Promise.reject(Error('invalid-upload-url'));
 return new Promise((resolve,reject)=>{
  const xhr=new XMLHttpRequest();let done=false,idle=0,loaded=0,lastAt=performance.now(),lastLoaded=0;const begin=lastAt;
  const finish=(error,value)=>{if(done)return;done=true;clearTimeout(idle);run.controller.signal.removeEventListener('abort',abort);run.flight.delete(index);update(run);if(error)reject(error);else resolve(value);};
  const abort=()=>{xhr.abort();finish(new DOMException('Upload cancelled','AbortError'));};
  const timeout=()=>{const e=Object.assign(Error(t('upload.err.network')),{name:'TimeoutError',networkFailure:true});finish(e);xhr.abort();};
  const touch=()=>{clearTimeout(idle);idle=setTimeout(timeout,90000);};
  xhr.upload.addEventListener('progress',event=>{if(done||!ownerCurrent(run))return;loaded=Math.min(buffer.byteLength,event.loaded);run.flight.set(index,loaded);touch();const now=performance.now();if(now-lastAt>=200){const instant=Math.max(0,loaded-lastLoaded)/((now-lastAt)/1000);run.partSpeeds.set(index,instant);run.u.speedBps=[...run.partSpeeds.values()].reduce((a,b)=>a+b,0);run.u.speedUpdatedAt=Date.now();lastAt=now;lastLoaded=loaded;update(run);}else if(event.lengthComputable&&event.loaded===event.total){update(run);}});
  xhr.upload.addEventListener('load',()=>{if(ownerCurrent(run)){run.flight.set(index,buffer.byteLength);update(run);}touch();});xhr.addEventListener('progress',()=>{touch();if(xhr.responseText?.length>65536){finish(Error('invalid-upload-response'));xhr.abort();}});
  xhr.addEventListener('error',()=>finish(Object.assign(Error(t('upload.err.network')),{networkFailure:true})));xhr.addEventListener('abort',()=>finish(new DOMException('Upload cancelled','AbortError')));xhr.addEventListener('timeout',timeout);
  xhr.addEventListener('load',()=>{try{check(run);if(xhr.responseText.length>65536)throw Error('invalid-upload-response');let d;try{d=JSON.parse(xhr.responseText);}catch{throw Object.assign(Error(t('upload.err.badOffset')),{status:xhr.status});}
   if(xhr.status<200||xhr.status>=300){const info=errorInfo(d);throw Object.assign(Error(info.message),info,{status:xhr.status,retryAfter:xhr.getResponseHeader('Retry-After')});}
   const expected=end-start;if(index>=0){if(d?.v!==1||d.id!==run.u.id||d.part!==index||d.size!==expected)throw Object.assign(Error(t('upload.err.badOffset')),{code:'invalid-part-receipt'});}else if(!uploadStatusDto(d,run.u)||d.received_bytes!==end)throw Object.assign(Error(t('upload.err.badOffset')),{code:'invalid-part-receipt'});
   run.partSpeeds.set(index,expected/Math.max(.05,(performance.now()-begin)/1000));finish(null,d);
  }catch(e){finish(e);}});
  xhr.open('PUT',target.pathname+target.search,true);xhr.timeout=10*60*1000;xhr.withCredentials=true;
  xhr.setRequestHeader('Content-Type','application/octet-stream');xhr.setRequestHeader('Content-Range',`bytes ${start}-${end-1}/${run.u.size}`);xhr.setRequestHeader('X-CSRF-Token',csrf);const instance=clientInstanceId();if(instance)xhr.setRequestHeader('X-NAS-Client-Instance',instance);
  run.controller.signal.addEventListener('abort',abort,{once:true});touch();try{check(run);xhr.send(buffer);}catch(e){finish(e);}
 });
}
// The server gave the half-sent parts up, but the page still has the file: it starts again under a new key.
function startAgain(u){
 if(!u.file||(u.restarts||0)>=2)return false;
 forgetUpload(u);
 Object.assign(u,{restarts:(u.restarts||0)+1,key:crypto.randomUUID(),id:'',url:'',expires:0,partSize:0,receivedParts:[],offset:0,percent:0,completionPending:false,status:'queued',error:''});
 persistUpload(u);saveQueue();return true;
}
function ended(u,state){if(state!=='expired'||!startAgain(u))terminalUpload(u,state);}
function notEnded(d){if(['expired','revoked'].includes(d.state))throw Object.assign(Error('upload-ended'),{ended:d.state});return d;}
async function pieces(run,d){
 const u=run.u,part=d.part_size||CHUNK_BYTES;const received=new Set(d.received_parts||[]);u.offset=d.received_bytes;let next=0,failed=null;
 const total=Math.ceil(u.size/part),parallel=d.part_size?Math.min(3,u.partParallel||2):1;
 async function worker(){while(!failed){check(run);let index=next++;if(index>=total)return;if(d.part_size&&received.has(index))continue;
  let start=d.part_size?index*part:u.offset;if(start>=u.size)return;const end=Math.min(u.size,start+part),tag=d.part_size?index:-1;
  const release=await permit(end-start,run.controller.signal);
  try{check(run);const buffer=await readBytes(run,u.file,start,end);check(run);
   await retry(run,async()=>{
    try{await xhrPart(run,u.url+(d.part_size?'?part='+index:''),buffer,tag,start,end);}
    catch(e){check(run);if(!transient(e)&&!['content-range-conflict','upload-offset-conflict'].includes(e.code))throw e;
     const saved=notEnded(await status(run));check(run);const durable=d.part_size?saved.received_parts.includes(index):saved.received_bytes>=end;if(durable)return;throw e;
    }
   });check(run);received.add(index);u.offset+=end-start;u.status='uploading';u.error='';run.partSpeeds.delete(tag);update(run);saveQueue();
  }catch(e){if(!failed){failed=e;run.controller.abort();}throw e;}finally{run.partSpeeds.delete(tag);release();}
 }}
 const results=await Promise.allSettled(Array.from({length:parallel},worker));if(failed)throw failed;const rejected=results.find(x=>x.status==='rejected');if(rejected)throw rejected.reason;
}
// A file that fits in one part goes up in a single PUT. The resumable session
// costs four round trips and several commits per file, which dominates small
// files. The client key makes a retried PUT replay the first result. Shared
// uploads (expiry, guest passwords) and indexed media keep the session path.
function directEligible(u){return directFits(u,!!me?.guest,!!capabilities?.media);}
async function direct(run){
 const u=run.u,buffer=await readBytes(run,u.file,0,u.size);check(run);const begin=performance.now();
 const query=new URLSearchParams({scope:u.scope,path:u.path,name:u.name,idempotency_key:u.key});
 const d=await retry(run,()=>control(run,'/api/v2/files/upload?'+query,undefined,{method:'PUT',body:buffer,headers:{'Content-Type':'application/octet-stream'}}));
 if(!d||d.directory!==false||typeof d.path!=='string'||d.size!==u.size)throw Error(t('upload.err.badComplete'));
 u.completedPath=d.path;u.speedBps=u.size/Math.max(.05,(performance.now()-begin)/1000);completeUpload(u);
}
function start(u){
 if(!u||u.generation!==sessionGeneration||u.terminal||u.canceling)return Promise.resolve();
 if(u._transferRun)return u._transferRun.promise;
 if(!navigator.onLine){u.status='offline';u.error=t('upload.err.offline');renderUploads();return Promise.resolve();}
 const run={u,generation:u.generation,owner:me?.id,controller:new AbortController(),flight:new Map(),partSpeeds:new Map(),promise:null};u._transferRun=run;u.controller=run.controller;u.paused=false;u.status='uploading';u.error='';u.inFlightBytes=0;u.speedBps=0;runs.add(run);renderUploads();
 run.promise=(async()=>{
  try{
   if(!u.id){if(!u.file){u.status='needsFile';u.needsFile=true;u.error=t('upload.err.noHandle');return;}
    await readBytes(run,u.file,0,Math.min(1,u.file.size));check(run);if(u.size!==u.file.size){u.size=u.file.size;u.offset=0;}u.status='uploading';u.error='';if(directEligible(u)){await direct(run);return;}const plan=uploadTransportPlan(u.file);u.partSize=plan.partSize;u.partParallel=plan.parallel;u.key||=crypto.randomUUID();
    const body={v:1,scope:u.scope,path:u.path,name:u.name,total_bytes:u.size,idempotency_key:u.key,part_size:u.partSize};if(u.scope==='shared'&&u.retain)body.retain_seconds=u.retain;if(me?.guest&&u.scope==='shared')body.guest_file_password=u.guestFilePassword;
    const d=await retry(run,()=>control(run,'/api/v2/uploads/resumable',body));if(!exactDto(d,['id','expires','upload_url'])||typeof d.id!=='string'||!Number.isSafeInteger(d.expires)||!routeUrl(d.upload_url,/^\/api\/v2\/uploads\/resumable\/[A-Za-z0-9_-]{20,128}$/))throw Error(t('upload.err.badCreate'));
    u.id=d.id;u.url=d.upload_url;u.expires=d.expires;saveQueue();
   }
   let d=await retry(run,()=>status(run));check(run);u.offset=d.received_bytes;
   notEnded(d);if(d.state==='complete'){completeUpload(u);return;}
   if(u.offset<u.size){if(!u.file){u.status='needsFile';u.needsFile=true;u.error=t('upload.err.noHandle');return;}if(u.file.size!==u.size)throw Error(t('upload.err.unreadable'));await pieces(run,d);d=notEnded(await retry(run,()=>status(run)));u.offset=d.received_bytes;}
   check(run);if(u.offset!==u.size)throw Error(t('upload.err.notComplete'));u.status='verifying';u.percent=99;u.inFlightBytes=0;u.speedBps=0;renderUploads();
   try{const done=await retry(run,()=>control(run,'/api/v2/uploads/resumable/complete',{v:1,id:u.id}),3);if(!exactDto(done,['id','state','path'])||done.id!==u.id||done.state!=='complete'||typeof done.path!=='string')throw Error(t('upload.err.badComplete'));u.completedPath=done.path;}
   catch(e){check(run);const latest=await status(run).catch(()=>null);check(run);if(latest?.state!=='complete'){pendingCompletion(u,t('upload.err.checkResult'));return;}}
   check(run);completeUpload(u);
  }catch(e){if(!ownerCurrent(run))return;if(u.status==='queued')return;if(e.ended&&!u.canceling){ended(u,e.ended);return;}
   if(u.canceling){u.status='cleanup';u.error='';}else if(u.paused){u.status='paused';u.error='';}else if(!navigator.onLine){u.status='offline';u.error=t('upload.err.offline');}else{u.status='failed';u.lostConnection=transient(e);u.error=e.message+(e.requestId?` (${e.requestId})`:'');}
  }finally{runs.delete(run);if(u._transferRun===run){u._transferRun=null;if(u.controller===run.controller)u.controller=null;u.inFlightBytes=0;u.speedBps=0;if(run.generation===sessionGeneration&&run.owner===me?.id){renderUploads();pumpUploads();}}}
 })();return run.promise;
}
global.ShNASTransferUpload={start,pure,directEligible,reset(){for(const run of runs)run.controller.abort();},get metrics(){return {activeParts,activeBytes,waiting:queue.length};}};
})(typeof window==='undefined'?globalThis:window);
