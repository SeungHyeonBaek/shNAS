/* Namespace-bound native storage controls. The shared account dialog performs
   step-up; this module never collects or stores authentication factors. */
(function(root){
'use strict';
const UUID=/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const OPS=new Set(['snapshot','clone','restore-clone','scrub','quota','send','receive','resume']);
function error(code){const value=new Error(code);value.code=code;return value;}
function normalizeRequest(input){
 if(!input||input.v!==1||typeof input.scope!=='string'||!(/^(?:home|shared|team:[A-Za-z0-9_.-]{1,128})$/).test(input.scope)||!OPS.has(input.operation)||Object.keys(input).some(key=>!['v','scope','operation','label','snapshot_id','stream_id','receive_id','quota_bytes'].includes(key)))throw error('storage-request-invalid');
 const request={v:1,scope:input.scope,operation:input.operation,label:input.label===undefined?'':input.label,snapshot_id:input.snapshot_id??null,stream_id:input.stream_id??null,receive_id:input.receive_id??null,quota_bytes:input.quota_bytes??null};
 if(typeof request.label!=='string'||[...request.label].length>120||/[\x00-\x1f\x7f-\x9f]/.test(request.label))throw error('storage-request-invalid');
 for(const name of ['snapshot_id','stream_id','receive_id'])if(request[name]!==null&&!UUID.test(request[name]))throw error('storage-id-invalid');
 if(request.quota_bytes!==null&&(!Number.isSafeInteger(request.quota_bytes)||request.quota_bytes<1))throw error('storage-quota-required');
 const fields={clone:'snapshot_id','restore-clone':'snapshot_id',send:'snapshot_id',receive:'stream_id',resume:'receive_id',quota:'quota_bytes'};
 if(['snapshot_id','stream_id','receive_id','quota_bytes'].some(name=>(request[name]!==null)!==(fields[request.operation]===name))||(request.operation!=='snapshot'&&request.label!==''))throw error('storage-request-options-invalid');
 return request;
}
function identityNumber(value){return typeof value==='string'&&/^(0|[1-9][0-9]{0,19})$/.test(value)&&(value.length<20||value<='18446744073709551615');}
function checkedIdentity(identity){
 return identity&&['zfs','btrfs'].includes(identity.backend)&&typeof identity.path==='string'&&identity.path.startsWith('/')&&identity.path.length<=4096&&identityNumber(identity.device)&&identityNumber(identity.inode)&&identityNumber(identity.mount?.mount_id)&&typeof identity.native_id==='string'&&identity.native_id.length>0&&identity.native_id.length<=128&&typeof identity.filesystem_id==='string'&&identity.filesystem_id.length>0&&(identity.dataset===null||typeof identity.dataset==='string');
}
function checkedPlan(plan,input,userId,now=Date.now()){
 const wanted=normalizeRequest(input),prepared=plan?.prepared;
 if(plan?.v!==1||plan.purpose!=='native-storage'||!/^[0-9a-f]{64}$/.test(plan.target||'')||prepared?.v!==1||prepared.user_id!==userId||prepared.namespace!==(wanted.scope==='home'?`home:${userId}`:wanted.scope)||!UUID.test(prepared.resource_id||'')||!Number.isSafeInteger(prepared.generation)||prepared.generation<1||!/^[0-9a-f]{64}$/.test(prepared.policy_sha256||'')||!checkedIdentity(prepared.identity)||!Number.isSafeInteger(prepared.issued)||prepared.issued*1000>now+1000||!Number.isSafeInteger(prepared.expires)||prepared.expires<=prepared.issued||prepared.expires-prepared.issued>300||prepared.expires*1000<=now||prepared.expires*1000>now+300000||JSON.stringify(normalizeRequest(prepared.request))!==JSON.stringify(wanted))throw error('storage-review-mismatch');
 const copy=JSON.parse(JSON.stringify(plan));
 function freeze(value){if(value&&typeof value==='object'){Object.values(value).forEach(freeze);Object.freeze(value);}return value;}
 return freeze(copy);
}
function checkedJob(job,plan){
 if(job?.v!==1||typeof job.job_id!=='string'||job.job_id.length>128||job.resource_id!==plan.prepared.resource_id||job.namespace!==plan.prepared.namespace||job.operation!==plan.prepared.request.operation||!['queued','running','succeeded','failed','cancelled'].includes(job.state))throw error('storage-job-response-invalid');
 return job;
}
async function performAction(client,input){
 const live=()=>{if(!client.stillCurrent())throw error('storage-session-changed');};live();
 const plan=checkedPlan(await client.prepare(normalizeRequest(input)),input,client.userId);live();
 if(!await client.review(plan))throw new DOMException('Cancelled','AbortError');live();
 let token=await client.stepUp(plan.purpose,plan.target);
 try{
  live();
  if(typeof token!=='string'||!/^[A-Za-z0-9_-]{32,128}$/.test(token))throw error('step-up-required');
  let job;
  try{job=await client.enqueue({v:1,prepared:plan.prepared,step_up_token:token});}
  catch(failure){
   live();
   // A lost HTTP acknowledgement may follow a committed request. Resolve its
   // immutable action target; never replay a privileged POST automatically.
   if(!failure.networkFailure&&failure.name!=='AbortError')throw failure;
   try{job=await client.lookup(plan.target);}catch(_){live();throw error('storage-submission-status-unknown');}
  }
  live();return checkedJob(job,plan);
 }finally{token='';}
}
function featureState(feature,fresh){
 if(!feature||typeof feature.potential!=='boolean')return 'unknown';
 if(!feature.potential)return 'unsupported';
 if(!feature.implemented)return 'unimplemented';
 if(!fresh||!feature.configured)return 'unconfigured';
 if(feature.available===true&&feature.active===true&&feature.verified===true)return 'verified';
 if(feature.active===true)return 'active-unverified';
 return 'unverified';
}
if(typeof module!=='undefined'&&module.exports){module.exports={normalizeRequest,checkedPlan,performAction,featureState};return;}
const words={
 ko:{title:'파일시스템 스냅샷',subtitle:'Btrfs나 ZFS 디스크에 있는 폴더의 스냅샷과 복구 사본을 관리합니다.',scope:'대상 폴더',home:'내 폴더',shared:'공유 파일',unsupported_here:'이 폴더에는 설정되지 않았습니다. Btrfs나 ZFS 디스크와 서버의 정책 파일(/etc/shnas/native-storage.json)이 있어야 합니다. 보통은 설정 > 저장소의 스냅샷으로 충분합니다.',refresh:'새로고침',checking:'저장소 상태를 확인하고 있습니다.',unavailable:'이 폴더의 파일시스템 스냅샷을 쓸 수 없습니다.',contract:'파일시스템 스냅샷은 파일시스템 시점을 보관합니다. 계정·공유 권한 DB의 같은 시점 복구와 다른 장비의 백업은 별도입니다.',operation:'작업',snapshot:'스냅샷 만들기',clone:'복구 사본 만들기','restore-clone':'새 대상으로 복원',scrub:'무결성 검사',quota:'파일시스템 용량 제한',send:'복제 스트림 만들기',receive:'스트림에서 복구 사본 만들기',resume:'중단된 복제 재개',label:'스냅샷 이름',snapshot_id:'원본 스냅샷',stream_id:'복제 스트림 ID',receive_id:'중단된 복구 작업 ID',quota_bytes:'용량 상한 (GiB)',review:'대상과 작업 확인',confirm:'재인증하고 실행',cancel:'취소',pending:'작업을 제출하고 있습니다.',queued:'대기 중',running:'실행 중',succeeded:'완료',failed:'실패 · 결과 확인 필요',cancelled:'취소됨',inventory:'파일시스템 스냅샷',none:'아직 생성된 파일시스템 스냅샷이 없습니다.',feature:'기능',state:'현재 상태',potential:'파일시스템 지원 가능',implemented:'구현',configured:'설정',verified:'실제 검증',yes:'예',no:'아니요',unknown:'알 수 없음',unsupported:'파일시스템 미지원',unimplemented:'어댑터 미구현',unconfigured:'준비되지 않음',unverified:'아직 실행 검증 없음','active-unverified':'적용됨 · 추가 검증 필요',observed:'실행 검증 확인',scopeReview:'대상',dataset:'데이터셋 / 서브볼륨',newTarget:'복구 사본은 새 비공개 대상에 만들어집니다. 운영 폴더를 교체하지 않습니다.',scrubScope:'무결성 검사는 해당 풀 또는 파일시스템 전체에 적용됩니다.',job:'작업 상태',inspect:'중단된 작업은 실제 저장소 상태를 확인한 후 다시 실행하세요.',unknownSubmission:'서버가 요청을 받았는지 확인하지 못했습니다. 스냅샷 목록과 작업 상태를 확인한 뒤 진행하세요.',details:'결과 자세히 보기',copy:'ID 복사',choose:'선택하세요',native_snapshot:'파일시스템 스냅샷',native_checksum:'데이터 체크섬',native_scrub:'무결성 검사',native_quota:'커널 용량 제한',send_receive:'파일시스템 복제',reflink:'파일 공유 복사',self_healing:'중복 사본에서 자동 복구'},
 en:{title:'Filesystem snapshots',subtitle:'Manage snapshots and recovery copies of folders on Btrfs or ZFS disks.',unsupported_here:'Not set up for this folder. It needs a Btrfs or ZFS disk and a policy file on the server (/etc/shnas/native-storage.json). The snapshots under Settings > Storage are enough for most people.',scope:'Target folder',home:'My folder',shared:'Shared',refresh:'Refresh',checking:'Checking storage status.',unavailable:'Native storage is not ready for this folder.',contract:'Native snapshots preserve a filesystem point in time. Matching account and sharing metadata, and backups on another device, require separate recovery verification.',operation:'Operation',snapshot:'Create snapshot',clone:'Create recovery copy','restore-clone':'Restore to new target',scrub:'Scrub filesystem',quota:'Set native quota',send:'Create replication stream',receive:'Recover from stream',resume:'Resume interrupted receive',label:'Snapshot label',snapshot_id:'Source snapshot',stream_id:'Replication stream ID',receive_id:'Interrupted receive ID',quota_bytes:'Quota (GiB)',review:'Review target and operation',confirm:'Verify identity and run',cancel:'Cancel',pending:'Submitting operation.',queued:'Queued',running:'Running',succeeded:'Completed',failed:'Failed · inspect storage',cancelled:'Cancelled',inventory:'Native snapshots',none:'No native snapshots have been created.',feature:'Feature',state:'Current state',potential:'Filesystem potential',implemented:'Implemented',configured:'Configured',verified:'Verified',yes:'Yes',no:'No',unknown:'Unknown',unsupported:'Filesystem unsupported',unimplemented:'Adapter not implemented',unconfigured:'Not configured',unverified:'Execution not yet verified','active-unverified':'Applied · further verification needed',observed:'Execution verified',scopeReview:'Target',dataset:'Dataset / subvolume',newTarget:'Recovery creates a new private target. It does not replace the live folder.',scrubScope:'A scrub applies to the whole pool or filesystem.',job:'Job status',inspect:'Inspect the actual storage state before retrying an interrupted operation.',unknownSubmission:'The submission result is unknown. Check snapshots and job status before proceeding.',details:'View result details',copy:'Copy ID',choose:'Choose',native_snapshot:'Native snapshot',native_checksum:'Data checksums',native_scrub:'Native scrub',native_quota:'Kernel quota',send_receive:'Native replication',reflink:'Reflink copy',self_healing:'Repair from redundant copy'}
};
let section=null,epoch=0,principal='',controller=null,busy=false,actionGeneration=0,stepUpAction=null,timer=null,loaded=null,snapshots=[],currentJob=null;
const tr=key=>(document.documentElement.lang.startsWith('ko')?words.ko:words.en)[key]||key;
function node(tag,text,className){const item=document.createElement(tag);if(text!==undefined)item.textContent=text;if(className)item.className=className;return item;}
function eligible(){return typeof me!=='undefined'&&me?.role==='admin'&&!me.guest&&!document.getElementById('app')?.classList.contains('hidden')&&!document.getElementById('adminPage')?.classList.contains('hidden');}
function currentPrincipal(){return typeof me!=='undefined'&&me?`${me.id}:${typeof sessionGeneration==='number'?sessionGeneration:''}`:'';}
function live(generation){return eligible()&&generation===epoch&&principal===currentPrincipal();}
function message(text,bad=false){if(!section)return;const target=section.querySelector('[data-native-message]');target.textContent=text;target.classList.toggle('error',bad);}
function messageFor(failure){if(failure.code==='storage-submission-status-unknown')return tr('unknownSubmission');if(String(failure.code||'').startsWith('storage-')||String(failure.code||'').startsWith('step-up-'))return `${tr('unavailable')} (${failure.code})`;return failure.message||tr('unavailable');}
async function getJSON(url,signal){
 let response;try{response=await fetch(url,{credentials:'same-origin',cache:'no-store',signal});}catch(failure){failure.networkFailure=true;throw failure;}
 const value=await response.json().catch(()=>null);
 if(!response.ok){const failure=error(value?.error?.code||value?.error||`HTTP-${response.status}`);failure.status=response.status;throw failure;}
 if(!value||value.v!==1)throw error('storage-response-invalid');return value;
}
function freshStatus(value){return value?.state==='configured'&&Number.isSafeInteger(value.host_observed_at)&&value.host_observed_at*1000<=Date.now()+1000&&value.host_observed_at*1000>=Date.now()-300000;}
function renderFeatures(){
 const table=section.querySelector('[data-native-features]');table.replaceChildren();
 const head=node('thead'),row=node('tr');for(const key of ['feature','state'])row.append(node('th',tr(key)));head.append(row);table.append(head);
 const body=node('tbody'),fresh=freshStatus(loaded);
 for(const name of ['native_snapshot','native_checksum','native_scrub','native_quota','send_receive','reflink','self_healing']){
  const feature=loaded?.profile?.features?.[name],state=featureState(feature,fresh),row=node('tr');row.append(node('th',tr(name)));row.append(node('td',tr(state==='verified'?'observed':state)));
  body.append(row);
 }table.append(body);
}
function operationFields(){
 const form=section.querySelector('form'),operation=form.elements.operation.value;
 section.querySelector('[data-native-scope]').disabled=busy;
 for(const field of ['label','snapshot_id','stream_id','receive_id','quota_bytes']){
  const visible=field==='label'?operation==='snapshot':field==='snapshot_id'?['clone','restore-clone','send'].includes(operation):field==='stream_id'?operation==='receive':field==='receive_id'?operation==='resume':operation==='quota';
  const input=form.elements[field];input.closest('label').hidden=!visible;input.disabled=!visible;input.required=visible&&field!=='label';
 }
 form.querySelector('button[type="submit"]').disabled=busy||!freshStatus(loaded)||!OPS.has(operation);
}
function updateOperations(){
 const form=section.querySelector('form'),select=form.elements.operation,previous=select.value;select.replaceChildren();
 for(const operation of (Array.isArray(loaded?.allowed_operations)?loaded.allowed_operations:[]).filter(operation=>OPS.has(operation)))select.append(new Option(tr(operation),operation));
 if([...select.options].some(option=>option.value===previous))select.value=previous;
 const choices=form.elements.snapshot_id,old=choices.value;choices.replaceChildren(new Option(tr('choose'),''));
 for(const snapshot of snapshots)if(snapshot.state==='ready'&&UUID.test(snapshot.id))choices.append(new Option(snapshot.label||snapshot.id,snapshot.id));
 if([...choices.options].some(option=>option.value===old))choices.value=old;
 operationFields();
}
function renderSnapshots(){
 const list=section.querySelector('[data-native-snapshots]');list.replaceChildren();
 if(!snapshots.length){list.append(node('p',tr('none'),'muted'));return;}
 for(const snapshot of snapshots.slice(0,100)){
  if(!UUID.test(snapshot?.id||''))continue;
  const article=node('article',undefined,'lifecycle-row'),text=node('div');text.append(node('b',snapshot.label||snapshot.id));text.append(node('small',`${tr(snapshot.state)} · ${snapshot.backend||''} · ${snapshot.id}`));article.append(text);
  const copy=node('button',tr('copy'));copy.type='button';copy.onclick=()=>navigator.clipboard?.writeText(snapshot.id);article.append(copy);list.append(article);
 }
}
function review(plan){
 return new Promise(resolve=>{
  const dialog=node('dialog',undefined,'native-storage-review');dialog.setAttribute('aria-labelledby','native-storage-review-title');
  const heading=node('h2',tr('review'));heading.id='native-storage-review-title';dialog.append(heading);
  const facts=node('dl');for(const [label,value]of[[tr('operation'),tr(plan.prepared.request.operation)],[tr('scopeReview'),plan.prepared.request.scope],[tr('dataset'),plan.prepared.identity.dataset||plan.prepared.identity.native_id],[tr('label'),plan.prepared.request.label],[tr('snapshot_id'),plan.prepared.request.snapshot_id],[tr('stream_id'),plan.prepared.request.stream_id],[tr('receive_id'),plan.prepared.request.receive_id],[tr('quota_bytes'),plan.prepared.request.quota_bytes===null?null:String(plan.prepared.request.quota_bytes/1073741824)]])if(value){facts.append(node('dt',label),node('dd',String(value)));}dialog.append(facts,node('p',tr('contract'),'muted'));
  if(['clone','restore-clone','receive','resume'].includes(plan.prepared.request.operation))dialog.append(node('p',tr('newTarget')));
  if(plan.prepared.request.operation==='scrub')dialog.append(node('p',tr('scrubScope')));
  const actions=node('div',undefined,'card-actions'),cancel=node('button',tr('cancel')),confirm=node('button',tr('confirm'),'lime');cancel.type=confirm.type='button';actions.append(cancel,confirm);dialog.append(actions);
  let settled=false;const finish=value=>{if(settled)return;settled=true;dialog.close();dialog.remove();resolve(value);};cancel.onclick=()=>finish(false);confirm.onclick=()=>finish(true);dialog.addEventListener('cancel',event=>{event.preventDefault();finish(false);});dialog.addEventListener('close',()=>finish(false));document.body.append(dialog);dialog.showModal();confirm.focus();
 });
}
function renderJob(){
 const target=section.querySelector('[data-native-job]');target.replaceChildren();if(!currentJob)return;
 target.append(node('h4',tr('job')),node('p',`${tr(currentJob.operation)} · ${tr(currentJob.state)}`));
 const id=node('p',currentJob.job_id,'native-storage-id');target.append(id);
 if(currentJob.state==='failed')target.append(node('p',tr('inspect'),'error'));
 if(currentJob.result){const details=node('details'),summary=node('summary',tr('details')),pre=node('pre',JSON.stringify(currentJob.result,null,2));details.append(summary,pre);target.append(details);}
}
async function pollJob(generation){
 if(!live(generation)||!currentJob||!['queued','running'].includes(currentJob.state))return;
 try{const job=await getJSON(`/api/v2/admin/storage/native/jobs/${encodeURIComponent(currentJob.job_id)}`,controller.signal);if(!live(generation))return;currentJob=job;renderJob();if(['queued','running'].includes(job.state))timer=setTimeout(()=>pollJob(generation),2000);else refresh();}catch(failure){if(live(generation)&&failure.name!=='AbortError')message(messageFor(failure),true);}
}
async function submit(event){
 event.preventDefault();if(busy||!eligible())return;const generation=epoch,userId=me.id,form=event.currentTarget;
 const request={v:1,scope:section.querySelector('[data-native-scope]').value,operation:form.elements.operation.value};
 for(const field of ['label','snapshot_id','stream_id','receive_id'])if(!form.elements[field].disabled&&form.elements[field].value)request[field]=form.elements[field].value.trim();
 if(!form.elements.quota_bytes.disabled)request.quota_bytes=Math.round(Number(form.elements.quota_bytes.value)*1073741824);
 const action=++actionGeneration;busy=true;operationFields();message(tr('pending'));
 try{
  const job=await performAction({userId,stillCurrent:()=>live(generation),prepare:body=>post('/api/v2/admin/storage/native/prepare',body,{signal:controller.signal}),review,stepUp:async(purpose,target)=>{stepUpAction=action;try{return await requestStepUp(purpose,target,{signal:controller.signal,closeOnSuccess:true});}finally{if(stepUpAction===action)stepUpAction=null;}},enqueue:body=>post('/api/v2/admin/storage/native/jobs',body,{signal:controller.signal}),lookup:target=>getJSON(`/api/v2/admin/storage/native/jobs/${encodeURIComponent(target)}`,controller.signal)},request);
  if(!live(generation))return;currentJob=job;renderJob();message(tr(job.state));timer=setTimeout(()=>pollJob(generation),1000);
 }catch(failure){if(live(generation)&&failure.name!=='AbortError')message(messageFor(failure),true);}
 finally{if(action===actionGeneration){busy=false;if(live(generation))operationFields();}}
}
async function refresh(){
 if(!eligible()||busy)return;clearTimeout(timer);controller?.abort();controller=new AbortController();const generation=++epoch;const selected=section.querySelector('[data-native-scope]').value;message(tr('checking'));
 try{
  const [state,inventory]=await Promise.all([getJSON(`/api/v2/admin/storage/native?scope=${encodeURIComponent(selected)}`,controller.signal),getJSON(`/api/v2/admin/storage/native/snapshots?scope=${encodeURIComponent(selected)}`,controller.signal)]);
  if(!live(generation))return;loaded=state;snapshots=Array.isArray(inventory.items)?inventory.items:[];renderFeatures();renderSnapshots();updateOperations();const unset=!freshStatus(state)&&!snapshots.length&&!currentJob&&state.reason==='storage-namespace-not-configured';section.dataset.empty=String(unset);message(freshStatus(state)?tr('contract'):unset?tr('unsupported_here'):`${tr('unavailable')} ${state.reason||''}`);if(currentJob)timer=setTimeout(()=>pollJob(generation),1000);
 }catch(failure){if(live(generation)&&failure.name!=='AbortError'){loaded=null;snapshots=[];section.dataset.empty=String(!currentJob);renderFeatures();renderSnapshots();updateOperations();message(messageFor(failure),true);}}
}
function build(){
 const anchor=document.getElementById('retentionHeading')?.closest('section');if(!anchor)return;
 section=node('section',undefined,'admin-section native-storage');section.id='nativeStorage';section.setAttribute('aria-labelledby','nativeStorageHeading');
 const top=node('div',undefined,'admin-top'),titles=node('div'),heading=node('h3',tr('title'));heading.id='nativeStorageHeading';titles.append(heading,node('p',tr('subtitle'),'muted'));const refreshButton=node('button',tr('refresh'));refreshButton.type='button';refreshButton.onclick=refresh;top.append(titles,refreshButton);section.append(top);
 const scopeLabel=node('label',tr('scope')),select=node('select');select.dataset.nativeScope='';select.append(new Option(tr('home'),'home'),new Option(tr('shared'),'shared'));
 if(typeof teamFolders!=='undefined')for(const folder of teamFolders)if(typeof folder.id==='string'&&folder.id.length<128)select.append(new Option(folder.name||folder.id,`team:${folder.id}`));
 select.value='shared';select.onchange=()=>{currentJob=null;renderJob();refresh();};scopeLabel.append(select);section.append(scopeLabel);
 const status=node('p','','muted');status.dataset.nativeMessage='';status.setAttribute('role','status');section.append(status);
 const wrap=node('div',undefined,'native-storage-table'),table=node('table');wrap.tabIndex=0;wrap.setAttribute('role','region');wrap.setAttribute('aria-label',tr('title'));table.dataset.nativeFeatures='';wrap.append(table);section.append(wrap);
 const form=node('form',undefined,'filter-bar'),operationLabel=node('label',tr('operation')),operations=node('select');operations.name='operation';operations.onchange=operationFields;operationLabel.append(operations);form.append(operationLabel);
 for(const field of ['label','snapshot_id','stream_id','receive_id','quota_bytes']){const label=node('label',tr(field)),input=node(field==='snapshot_id'?'select':'input');input.name=field;if(field!=='snapshot_id'){input.type=field==='quota_bytes'?'number':'text';input.autocomplete='off';if(field==='quota_bytes'){input.min='0.000001';input.step='any';}else input.maxLength=field==='label'?120:36;}label.append(input);form.append(label);}
 const submit=node('button',tr('review'),'lime');submit.type='submit';form.append(submit);form.addEventListener('submit',event=>submitAction(event));section.append(form);
 const job=node('div');job.dataset.nativeJob='';section.append(job);section.append(node('h4',tr('inventory')));const inventory=node('div',undefined,'lifecycle-list');inventory.dataset.nativeSnapshots='';section.append(inventory);anchor.before(section);renderFeatures();operationFields();
}
const submitAction=submit;
function sync(){
 const next=currentPrincipal();if(next!==principal){pause();principal=next;loaded=null;snapshots=[];currentJob=null;section?.remove();section=null;}
 if(!eligible()){pause();if(section)section.hidden=true;return;}
 if(!section){build();if(section)refresh();}else if(section.hidden){section.hidden=false;refresh();}
}
function pause(){epoch++;controller?.abort();clearTimeout(timer);document.querySelector('.native-storage-review')?.close();stepUpAction=null;actionGeneration++;busy=false;}
function start(){
 const observer=new MutationObserver(sync);for(const id of ['app','adminNav','adminPage']){const element=document.getElementById(id);if(element)observer.observe(element,{attributes:true,attributeFilter:['class']});}sync();
 document.addEventListener('visibilitychange',()=>{if(document.hidden)pause();else if(eligible())refresh();});
 window.addEventListener('pagehide',pause);
 window.addEventListener('focus',()=>{if(eligible())refresh();});
}
if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',start,{once:true});else start();
})(globalThis);
