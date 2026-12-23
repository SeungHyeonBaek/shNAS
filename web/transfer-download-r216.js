/* r216: immutable download intent, cancellable archive preparation, native streaming. */
(()=>{'use strict';if(window.ShNASTransferDownload)return;
const tasks=new Set();let batch=null;const text=(a,b)=>document.documentElement.lang.startsWith('ko')?a:b;
const context=(fileScope=scope)=>({generation:sessionGeneration,owner:me?.id,scope:fileScope});
const current=c=>c.generation===sessionGeneration&&c.owner===me?.id&&!!me;
const assert=c=>{if(!current(c))throw new DOMException('Download session changed','AbortError');};
function native(url,name,c){assert(c);const u=new URL(url,location.origin);if(u.origin!==location.origin||!/^\/d\/(d1|d2|a1)\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$/.test(u.pathname)||u.search||u.hash)throw Error('invalid-download-url');const a=document.createElement('a');a.href=u.pathname;a.download=name||'';a.rel='noopener noreferrer';document.body.append(a);a.click();a.remove();}
// Account holders stream their own files through the authenticated download
// route. Signed tickets carry the antivirus gate meant for guest and public
// bytes, so an owner's unscanned or oversized file would otherwise be refused.
function owned(fileScope,filePath,fileName,c){assert(c);const a=document.createElement('a');a.href='/api/v2/files/download?'+new URLSearchParams({scope:fileScope,path:filePath});a.download=fileName||'';a.rel='noopener noreferrer';document.body.append(a);a.click();a.remove();}
async function file(fileScope,filePath,fileName='',c=context(fileScope)){
 assert(c);if(c.scope!==fileScope)throw Error('download-scope-mismatch');if(me&&!me.guest){owned(fileScope,filePath,fileName,c);return {handedOff:true};}const d=await post('/api/v2/files/download-ticket',{v:1,scope:fileScope,path:filePath},{sessionGeneration:c.generation});assert(c);
 if(!exactDto(d,['url','expires'])||!Number.isSafeInteger(d.expires)||d.expires<=Date.now()/1000)throw Error('invalid-download-ticket');native(d.url,fileName,c);return {handedOff:true};
}
function button(label,fn){const b=document.createElement('button');b.type='button';b.textContent=label;b.onclick=fn;return b;}
function panel(label){const node=document.createElement('section');node.className='ui-action-result';node.setAttribute('role','status');const copy=document.createElement('span');copy.textContent=label;node.append(copy);
 let stack=document.querySelector('.ui-action-stack');if(!stack){stack=document.createElement('div');stack.className='ui-action-stack';document.body.append(stack);}
 stack.append(node);return {node,copy};}
function valid(d){return d&&d.v===1&&typeof d.id==='string'&&/^[A-Za-z0-9_-]{20,128}$/.test(d.id)&&['queued','running','ready','failed'].includes(d.state)&&Number.isSafeInteger(d.expires);}
async function archive(paths,label='shnas',c=context()){
 assert(c);if(!Array.isArray(paths)||!paths.length||paths.length>2000||paths.some(p=>typeof p!=='string'||!p))throw Error('invalid-archive-selection');if(tasks.size>=2)throw Error(text('진행 중인 ZIP 준비를 먼저 완료하거나 취소하세요.','Finish or cancel an existing ZIP preparation first.'));
 const frozen=[...paths],key=crypto.randomUUID(),body={v:1,scope:c.scope,paths:frozen,idempotency_key:key},controller=new AbortController();const view=panel(text('ZIP 준비 요청 중…','Requesting ZIP…'));const task={...view,c,controller,id:'',cancelled:false,handedOff:false};tasks.add(task);
 const cancel=button(text('취소','Cancel'),()=>{task.cancelled=true;controller.abort();void cleanup();});task.node.append(cancel);
 async function cleanup(){
  if(current(c)){try{let id=task.id;if(!id){const d=await json('/api/v2/files/archive-jobs?key='+encodeURIComponent(key),{sessionGeneration:c.generation});if(d.found)id=d.job.id;}if(id)await request('/api/v2/files/archive-jobs/'+id,{method:'DELETE',sessionGeneration:c.generation});}catch{}}
  task.node.remove();tasks.delete(task);
 }
 const alive=()=>{assert(c);if(controller.signal.aborted||task.cancelled)throw new DOMException('Archive cancelled','AbortError');};
 async function call(url,data){alive();const child=new AbortController(),abort=()=>child.abort();controller.signal.addEventListener('abort',abort,{once:true});const timer=setTimeout(abort,30000);try{const opts={signal:child.signal,sessionGeneration:c.generation};const d=data?await post(url,data,opts):await json(url,opts);alive();return d;}finally{clearTimeout(timer);controller.signal.removeEventListener('abort',abort);}}
 try{
  let d;for(let i=0;;i++){try{d=await call('/api/v2/files/archive-jobs',body);break;}catch(e){alive();if(i>=4||!ShNASTransferUpload.pure.transient(e))throw e;view.copy.textContent=text('서버 준비 대기 중…','Waiting for server…');await ShNASTransferUpload.pure.wait(Math.max(1000,ShNASTransferUpload.pure.retryAfter(e.retryAfter)),controller.signal);}}
  if(!valid(d))throw Error('invalid-archive-status');task.id=d.id;
  while(['queued','running'].includes(d.state)){alive();if(d.expires<=Date.now()/1000)throw Error(text('ZIP 준비 시간이 만료되었습니다.','ZIP preparation expired.'));view.copy.textContent=d.state==='queued'?text('ZIP 준비 대기 중 · 파일은 그대로 유지됩니다.','ZIP queued · source files are unchanged.'):text('서버에서 ZIP 준비 중…','Preparing ZIP on the server…');await ShNASTransferUpload.pure.wait(1000,controller.signal);d=await call('/api/v2/files/archive-jobs/'+task.id);if(!valid(d)||d.id!==task.id)throw Error('invalid-archive-status');}
  alive();if(d.state!=='ready')throw Error(d.error||'archive-failed');if(!Number.isSafeInteger(d.size)||d.size<0||typeof d.name!=='string')throw Error('invalid-archive-result');
  view.copy.textContent=text('ZIP 준비 완료 · '+fmt(d.size)+' · 저장 요청은 브라우저/앱이 처리합니다.','ZIP ready · '+fmt(d.size)+' · Your browser/app handles saving.');cancel.textContent=text('준비 파일 지우기','Discard ZIP');
  const save=button(text('ZIP 저장','Save ZIP'),()=>{try{native(d.url,label+'.zip',c);task.handedOff=true;view.copy.textContent=text('다운로드 관리자에 전달했습니다. 완료 상태는 다운로드 목록에서 확인하세요.','Handed to the download manager. Check its list for completion.');}catch(e){view.copy.textContent=e.message;}});task.node.append(save);
  const dismiss=button(text('닫기','Dismiss'),()=>{task.node.remove();tasks.delete(task);});task.node.append(dismiss);
  save.click();const ms=Math.max(0,d.expires*1000-Date.now());task.timer=setTimeout(()=>{task.node.remove();tasks.delete(task);},Math.min(ms,15*60000));return {handedOff:task.handedOff,id:task.id};
 }catch(e){if(task.cancelled||!current(c)){task.node.remove();tasks.delete(task);return;}view.copy.textContent=text('ZIP 준비 실패: ','ZIP preparation failed: ')+e.message;cancel.textContent=text('닫기','Dismiss');task.node.append(button(text('다시 준비','Try again'),()=>{void cleanup().then(()=>archive(frozen,label,c)).catch(error=>toast(error.message,true));}));}
}
async function selectedFiles(entries,c=context()){
 assert(c);if(batch)return;const id=batch={c};const failed=[];let handed=0;
 try{for(const entry of entries){assert(c);try{await file(c.scope,entry.path,entry.name,c);handed++;}catch(e){assert(c);failed.push({entry,error:e.message});}await ShNASTransferUpload.pure.wait(350);}
  assert(c);toast(text(handed+'개 저장 요청을 다운로드 관리자에 전달했습니다.'+(failed.length?' '+failed.length+'개 요청 실패.':''),handed+' save requests handed to the download manager.'+(failed.length?' '+failed.length+' failed.':'')),!!failed.length);
  if(failed.length){const view=panel(text(failed.length+'개 다운로드 요청 실패',''+failed.length+' download requests failed'));const retry=button(text('실패한 항목만 다시 요청','Retry failed requests'),()=>{view.node.remove();void selectedFiles(failed.map(x=>x.entry),c).catch(e=>toast(e.message,true));});view.node.append(retry,button(text('닫기','Dismiss'),()=>view.node.remove()));setTimeout(()=>view.node.remove(),90000);}
 }finally{if(batch===id)batch=null;}
}
function conceal(){for(const task of tasks)task.node.style.display=document.body.classList.contains('viewer-open')?'none':'';}
new MutationObserver(conceal).observe(document.body,{attributes:true,attributeFilter:['class']});
window.ShNASTransferDownload={file,archive,selectedFiles,context,reset(){for(const task of [...tasks]){task.cancelled=true;task.controller.abort();clearTimeout(task.timer);task.node.remove();}tasks.clear();batch=null;},get active(){return tasks.size;}};
})();
