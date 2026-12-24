/* Staged namespace relocation. Authentication factors stay in the shared
   step-up component; only its one-action proof enters this module. */
(function () {
'use strict';
const UUID=/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const HASH=/^[0-9a-f]{64}$/;
const API='/api/v2/admin/storage/moves';
const PHASES=['planned','copying','copied','quiescing','frozen','verifying','verified','committing','committed','cancelled','failed'];
const JOBS=['queued','running','succeeded','failed','cancelled'];
const safeId=value=>typeof value==='string'&&/^[A-Za-z0-9_.-]{1,128}$/.test(value)&&value!=='.'&&value!=='..';
const scopeValid=value=>value==='home'||typeof value==='string'&&value.startsWith('team:')&&safeId(value.slice(5));
const relative=value=>typeof value==='string'&&value.length>0&&value.length<=4096&&!/[\x00-\x1f\x7f-\x9f]/.test(value)&&value.split('/').every(part=>part&&part!=='.'&&part!=='..');
const integer=(value,min,max)=>Number.isSafeInteger(value)&&value>=min&&value<=max;
function failure(code){const value=new Error(code);value.code=code;return value;}
function normalizeRequest(input){
 if(!input||input.v!==1||!scopeValid(input.scope)||!['copy','quiesce','commit','activate','cancel'].includes(input.operation)||Object.keys(input).some(key=>!['v','scope','operation','target_id','move_id'].includes(key)))throw failure('namespace-move-request-invalid');
 const value={v:1,scope:input.scope,operation:input.operation,target_id:input.target_id??null,move_id:input.move_id??null};
 if(value.target_id!==null&&!safeId(value.target_id)||value.move_id!==null&&!UUID.test(value.move_id))throw failure('namespace-move-request-invalid');
 const first=value.operation==='copy'&&value.target_id!==null&&value.move_id===null;
 if(!first&&(value.target_id!==null||value.move_id===null))throw failure('namespace-move-request-options-invalid');
 return value;
}
function actions(move){
 if(!move||!PHASES.includes(move.phase)||['queued','running'].includes(move.job_state))return [];
 if(move.phase==='committing')return ['activate'];
 if(['committed','cancelled'].includes(move.phase))return [];
 const result=[];
 if(['planned','copying','copied'].includes(move.phase))result.push('copy');
 if(['copied','quiescing','frozen','verifying','verified'].includes(move.phase))result.push('quiesce');
 if(move.phase==='verified')result.push('commit');
 result.push('cancel');return result;
}
function endpoint(value){
 return value&&['btrfs','zfs'].includes(value.backend)&&typeof value.path==='string'&&value.path.startsWith('/')&&relative(value.path.slice(1))&&typeof value.native_id==='string'&&value.native_id.length>0&&value.native_id.length<=128&&typeof value.filesystem_id==='string'&&value.filesystem_id.length>0&&value.filesystem_id.length<=128&&(value.backend==='btrfs'?value.dataset===null:typeof value.dataset==='string'&&value.dataset.length>0);
}
function checkedPlan(plan,request,user,now=Date.now()){
 const expected=normalizeRequest(request),value=plan?.prepared,binding=value?.binding;
 if(plan?.v!==1||plan.purpose!=='native-storage'||!HASH.test(plan.target||'')||value?.v!==1||value.domain!=='namespace-move'||value.user_id!==user||value.namespace!==(expected.scope==='home'?`home:${user}`:expected.scope)||!UUID.test(value.move_id||'')||!integer(value.source_generation,0,Number.MAX_SAFE_INTEGER-1)||!relative(value.source_relative)||!relative(value.target_relative)||value.source_relative===value.target_relative||!HASH.test(value.policy_sha256||'')||!PHASES.includes(value.phase)||!integer(value.issued,0,Number.MAX_SAFE_INTEGER)||!integer(value.expires,value.issued+1,value.issued+300)||value.issued*1000>now+1000||value.expires*1000<=now||JSON.stringify(normalizeRequest(value.request))!==JSON.stringify(expected))throw failure('namespace-move-review-mismatch');
 if(binding?.namespace!==value.namespace||!safeId(binding.target_id)||!integer(binding.generation,1,Number.MAX_SAFE_INTEGER)||!endpoint(binding.source)||!endpoint(binding.target)||binding.source.backend!==binding.target.backend||binding.source.filesystem_id!==binding.target.filesystem_id||binding.source.path===binding.target.path||!binding.source.path.endsWith('/'+value.source_relative)||!binding.target.path.endsWith('/'+value.target_relative)||binding.external_exports!=='none'||!integer(binding.max_bytes,1,16*1024**4)||!integer(binding.max_entries,1,1000000)||!integer(binding.retention_seconds,86400,10*365*86400)||!integer(binding.deadline_seconds,10,86400))throw failure('namespace-move-review-mismatch');
 if(expected.move_id!==null&&value.move_id!==expected.move_id||expected.target_id!==null&&(binding.target_id!==expected.target_id||value.phase!=='planned')||value.manifest_sha256!==null&&!HASH.test(value.manifest_sha256||'')||value.verification_mac!==null&&!HASH.test(value.verification_mac||''))throw failure('namespace-move-review-mismatch');
 if(!actions({phase:value.phase,job_state:null}).includes(expected.operation))throw failure('namespace-move-review-mismatch');
 if(['commit','activate'].includes(expected.operation)&&(!HASH.test(value.manifest_sha256||'')||!HASH.test(value.verification_mac||'')))throw failure('namespace-move-review-mismatch');
 const copy=JSON.parse(JSON.stringify(plan));
 function freeze(object){if(object&&typeof object==='object'){Object.values(object).forEach(freeze);Object.freeze(object);}return object;}
 return freeze(copy);
}
function checkedReceipt(value,plan){
 if(value?.v!==1||typeof value.job_id!=='string'||!value.job_id.length||value.job_id.length>128||value.move_id!==plan.prepared.move_id||value.namespace!==plan.prepared.namespace||value.operation!==plan.prepared.request.operation||!JOBS.includes(value.state)||value.automatic_retry!==false)throw failure('namespace-move-job-response-invalid');
 return value;
}
async function performAction(client,input){
 const live=()=>{if(!client.stillCurrent())throw failure('namespace-move-session-changed');};live();
 const plan=checkedPlan(await client.prepare(normalizeRequest(input)),input,client.userId);live();
 if(!await client.review(plan))throw new DOMException('Cancelled','AbortError');live();
 checkedPlan(plan,input,client.userId);
 let proof=await client.stepUp(plan.purpose,plan.target);
 try{
  live();checkedPlan(plan,input,client.userId);
  if(typeof proof!=='string'||!/^[A-Za-z0-9_-]{32,128}$/.test(proof))throw failure('step-up-required');
  let result;
  try{result=await client.enqueue({v:1,prepared:plan.prepared,step_up_token:proof});}
  catch(error){
   live();if(!error.networkFailure&&error.name!=='AbortError')throw error;
   try{result=await client.lookup(plan.target);}catch(_){live();throw failure('namespace-move-submission-status-unknown');}
  }
  live();return checkedReceipt(result,plan);
 }finally{proof='';}
}
function checkedStatus(value,scope,user){
 const namespace=scope==='home'?`home:${user}`:scope;
 if(value?.v!==1||value.namespace!==namespace||!Array.isArray(value.targets)||value.targets.length>256||!Array.isArray(value.moves)||value.moves.length>100||value.source_automatic_deletion!==false)throw failure('namespace-move-response-invalid');
 for(const target of value.targets)if(!safeId(target?.target_id)||!['ready','unavailable'].includes(target.state)||!relative(target.source_relative)||!relative(target.target_relative)||!integer(target.observed,0,Number.MAX_SAFE_INTEGER))throw failure('namespace-move-response-invalid');
 for(const move of value.moves)if(!UUID.test(move?.id||'')||move.namespace!==namespace||!PHASES.includes(move.phase)||!relative(move.source_relative)||!relative(move.target_relative)||!integer(move.source_generation,0,Number.MAX_SAFE_INTEGER-1)||move.target_generation!==move.source_generation+1||typeof move.source_frozen!=='boolean'||move.source_deleted!==false||move.job_state!==null&&!JOBS.includes(move.job_state))throw failure('namespace-move-response-invalid');
 if(value.location!==null&&(!value.location||!integer(value.location.generation,1,Number.MAX_SAFE_INTEGER)||!relative(value.location.relative_root)||!['active','activating'].includes(value.location.state)||!UUID.test(value.location.move_id||'')))throw failure('namespace-move-response-invalid');
 return value;
}
if(typeof module!=='undefined'&&module.exports){module.exports={normalizeRequest,checkedPlan,checkedStatus,checkedReceipt,performAction,actions};return;}

const words={
 ko:{title:'폴더 저장 위치 이동',subtitle:'준비된 새 위치로 복사한 뒤 내용을 검증하고 단계별로 전환합니다.',scope:'대상 폴더',home:'내 폴더',refresh:'새로고침',checking:'이동 상태를 확인하고 있습니다.',unavailable:'이동 상태를 확인할 수 없습니다.',none:'이 폴더에 준비된 이동 대상이 없습니다.',contract:'원본은 보관됩니다. 최종 검증 동안 원본 쓰기가 잠기며, 전환 후에는 새 위치에 저장합니다.',targets:'준비된 대상',destination:'새 위치',source:'원래 위치',state:'상태',preflight:'사전 검사 통과 · 내용 검증 전',unready:'아직 준비되지 않음',moves:'이동 내역',empty:'이동 작업이 없습니다.',current:'현재 위치',legacy:'기존 위치',copy:'복사 시작 / 재개',quiesce:'쓰기 잠금 후 검증',commit:'검증한 위치로 전환',activate:'전환 마무리',cancel:'이동 취소 · 원본 쓰기 복구',review:'이동 단계 확인',confirm:'재인증하고 이 단계 실행',dismiss:'돌아가기',operation:'이번 작업',retention:'원본 최소 보관 기간',days:'일',pending:'요청 결과를 확인하고 있습니다.',unknown:'요청 접수 여부를 확인하지 못했습니다. 이동 내역을 새로고침해 확인하세요.',planned:'복사 대기',copying:'복사 중 / 재개 대기',copied:'1차 복사 완료',quiescing:'쓰기 잠금 중',frozen:'원본 쓰기 잠김',verifying:'최종 검증 중 / 재개 대기',verified:'내용 검증 완료',committing:'전환 중 / 마무리 대기',committed:'전환 완료',cancelled:'취소 완료',failed:'결과 확인 필요',queued:'작업 대기',running:'작업 실행 중',succeeded:'단계 완료',sourceFrozen:'원본 쓰기가 잠겨 있습니다.',retained:'원본은 읽기 전용으로 보관됩니다.',details:'검증 결과 보기',retry:'중단 원인을 확인한 후 다음 작업을 선택하세요.',bytes:'복사한 논리 바이트',freezeImpact:'이 단계는 원본 폴더의 쓰기를 잠그고 전체 내용을 검증합니다. 검증을 끝내도 위치는 별도 전환 단계에서 바뀝니다.',commitImpact:'검증된 새 위치를 사용하도록 전환합니다. 이후 쓰기는 새 위치에 저장되며 원본은 읽기 전용으로 남습니다.',cancelImpact:'새 위치로 전환하기 전의 취소입니다. 원본 쓰기를 복구하며 비공개 복사본도 그대로 남깁니다.',copyImpact:'비공개 새 위치에 복사합니다. 원본을 사용하면서 바뀐 내용은 최종 검증 단계에서 다시 반영합니다.',activateImpact:'보관된 검증 결과를 확인하고 중단된 위치 전환을 마무리합니다.',limited:'현재는 같은 파일시스템 또는 풀 안의 준비된 Home·팀 폴더가 대상입니다.'},
 en:{title:'Move folder storage',subtitle:'Copy to a prepared location, verify the contents, and switch in separate stages.',scope:'Target folder',home:'My folder',refresh:'Refresh',checking:'Checking relocation status.',unavailable:'Relocation status is unavailable.',none:'No relocation target is prepared for this folder.',contract:'The original is retained. Final verification locks original writes; after switching, new writes use the new location.',targets:'Prepared targets',destination:'New location',source:'Original location',state:'State',preflight:'Preflight passed · content not yet verified',unready:'Not ready',moves:'Relocation history',empty:'No relocation jobs.',current:'Current location',legacy:'Existing location',copy:'Start / resume copy',quiesce:'Lock writes and verify',commit:'Switch to verified location',activate:'Finish activation',cancel:'Cancel and restore original writes',review:'Review relocation stage',confirm:'Verify identity and run this stage',dismiss:'Go back',operation:'This operation',retention:'Minimum original retention',days:'days',pending:'Resolving the request result.',unknown:'Submission status is unknown. Refresh relocation history before proceeding.',planned:'Waiting to copy',copying:'Copying / awaiting resume',copied:'Initial copy complete',quiescing:'Installing writer barrier',frozen:'Original writes locked',verifying:'Verifying / awaiting resume',verified:'Contents verified',committing:'Activating / awaiting recovery',committed:'Location switched',cancelled:'Cancelled',failed:'Inspect the result',queued:'Queued',running:'Running',succeeded:'Stage completed',sourceFrozen:'Original writes are locked.',retained:'The original is retained read-only.',details:'View verification result',retry:'Inspect the interruption before choosing the next action.',bytes:'Logical bytes copied',freezeImpact:'This stage locks original writes and verifies all contents. A separate stage switches the active location.',commitImpact:'Switch to the verified location. Future writes use it, and the original remains read-only.',cancelImpact:'Cancel before the location switch. Restore original writes and preserve the private staged copy.',copyImpact:'Copy into the private destination. Changes made to the original are reconciled during final verification.',activateImpact:'Check the durable verification and finish an interrupted location switch.',limited:'Current targets are prepared Home and team folders within the same filesystem or pool.'}
};
let section=null,controller=null,epoch=0,principal='',busy=false,timer=null,current=null,reviewClose=null;
const text=key=>(document.documentElement.lang.startsWith('ko')?words.ko:words.en)[key]||key;
function node(tag,value,style){const item=document.createElement(tag);if(value!==undefined)item.textContent=value;if(style)item.className=style;return item;}
function eligible(){return typeof me!=='undefined'&&me?.role==='admin'&&!me.guest&&!document.hidden&&!document.getElementById('app')?.classList.contains('hidden')&&!document.getElementById('adminPage')?.classList.contains('hidden');}
function identity(){return typeof me!=='undefined'&&me?`${me.id}:${typeof sessionGeneration==='number'?sessionGeneration:''}`:'';}
function live(generation){return eligible()&&epoch===generation&&principal===identity();}
function message(value,bad=false){const item=section?.querySelector('[data-move-message]');if(item){item.textContent=value;item.classList.toggle('error',bad);}}
function errorText(error){return error.code==='namespace-move-submission-status-unknown'?text('unknown'):`${text('unavailable')} (${error.code||error.message})`;}
async function get(url,signal){
 let response;try{response=await fetch(url,{credentials:'same-origin',cache:'no-store',signal});}catch(error){error.networkFailure=true;throw error;}
 const value=await response.json().catch(()=>null);if(!response.ok){const error=failure(value?.error?.code||value?.error||`HTTP-${response.status}`);error.status=response.status;throw error;}return value;
}
function setBusy(value){busy=value;if(section)for(const item of section.querySelectorAll('button,select'))item.disabled=value||item.dataset.unavailable==='true';}
function button(label,handler,disabled=false){const item=node('button',label);item.type='button';item.dataset.unavailable=String(disabled);item.disabled=disabled||busy;item.onclick=handler;return item;}
function render(){
 const target=section.querySelector('[data-move-targets]'),history=section.querySelector('[data-move-history]');target.replaceChildren();history.replaceChildren();
 section.querySelector('[data-move-location]').textContent=`${text('current')}: ${current?.location?.relative_root||text('legacy')}${current?.location?.state==='activating'?` · ${text('committing')}`:''}`;
 if(!current)return;
 const active=current.moves.some(move=>!['committed','cancelled'].includes(move.phase));
 if(!current.targets.length)target.append(node('p',text('none'),'muted'));
 for(const value of current.targets){
  const ready=value.state==='ready'&&value.observed*1000<=Date.now()+1000&&value.observed*1000>=Date.now()-300000&&value.preflight?.source_generation===(current.location?.generation??0);
  const row=node('article',undefined,'storage-move-row'),description=node('div');description.append(node('b',value.target_id),node('p',`${value.source_relative} → ${value.target_relative}`),node('small',ready?text('preflight'):`${text('unready')}${value.reason?` · ${value.reason}`:''}`));
  row.append(description,button(text('copy'),()=>submit({v:1,scope:selected(),operation:'copy',target_id:value.target_id}),!ready||active));target.append(row);
 }
 if(!current.moves.length)history.append(node('p',text('empty'),'muted'));
 for(const move of current.moves){
  const row=node('article',undefined,'storage-move-row'),description=node('div');description.append(node('b',text(move.phase)),node('p',`${move.source_relative} → ${move.target_relative}`),node('small',move.id));
  if(move.source_frozen)description.append(node('p',text(move.phase==='committed'?'retained':'sourceFrozen'),move.phase==='committed'?'muted':'warn'));
  if(move.job_state)description.append(node('small',text(move.job_state)));
  if(move.last_error)description.append(node('p',`${text('retry')} (${move.last_error})`,'error'));
  const controls=node('div',undefined,'storage-move-actions');for(const action of actions(move))controls.append(button(text(action),()=>submit({v:1,scope:selected(),operation:action,move_id:move.id})));
  if(move.manifest_sha256){const details=node('details'),summary=node('summary',text('details'));details.append(summary,node('p',`SHA-256: ${move.manifest_sha256}`),node('p',`${text('bytes')}: ${move.copied_bytes}`));description.append(details);}
  row.append(description,controls);history.append(row);
 }
}
function selected(){return section.querySelector('[data-move-scope]').value;}
function review(plan){
 return new Promise(resolve=>{
  const dialog=node('dialog',undefined,'storage-move-review');dialog.setAttribute('aria-labelledby','storageMoveReviewTitle');const title=node('h2',text('review'));title.id='storageMoveReviewTitle';dialog.append(title);
  const facts=node('dl');for(const[key,value]of[['operation',text(plan.prepared.request.operation)],['scope',plan.prepared.request.scope],['source',plan.prepared.source_relative],['destination',plan.prepared.target_relative],['retention',`${Math.ceil(plan.prepared.binding.retention_seconds/86400)} ${text('days')}`]])facts.append(node('dt',text(key)),node('dd',value));dialog.append(facts);
  const impact={copy:'copyImpact',quiesce:'freezeImpact',commit:'commitImpact',cancel:'cancelImpact',activate:'activateImpact'};dialog.append(node('p',text(impact[plan.prepared.request.operation])));
  let settled=false;const done=value=>{if(settled)return;settled=true;if(reviewClose===close)reviewClose=null;dialog.close();dialog.remove();resolve(value);};const close=()=>done(false);reviewClose=close;
  const controls=node('div',undefined,'storage-move-actions'),cancel=button(text('dismiss'),close),confirm=button(text('confirm'),()=>done(true));cancel.disabled=confirm.disabled=false;confirm.classList.add('lime');controls.append(cancel,confirm);dialog.append(controls);dialog.addEventListener('cancel',event=>{event.preventDefault();done(false);});dialog.addEventListener('close',()=>done(false));document.body.append(dialog);dialog.showModal();cancel.focus();
 });
}
async function submit(input){
 if(busy||!eligible())return;const generation=epoch,signal=controller.signal,userId=me.id;setBusy(true);message(text('pending'));
 try{
  const receipt=await performAction({userId,stillCurrent:()=>live(generation),prepare:body=>post(API+'/prepare',body,{signal}),review,stepUp:(purpose,target)=>requestStepUp(purpose,target,{signal,closeOnSuccess:true}),enqueue:body=>post(API+'/jobs',body,{signal}),lookup:target=>get(`${API}/jobs/${encodeURIComponent(target)}`,signal)},input);
  if(live(generation)){message(text(receipt.state));setBusy(false);await refresh();}
 }catch(error){if(live(generation)&&error.name!=='AbortError')message(errorText(error),true);}
 finally{if(live(generation))setBusy(false);}
}
async function refresh(){
 if(!eligible()||busy||!section)return;clearTimeout(timer);controller?.abort();controller=new AbortController();const generation=++epoch,scope=selected(),user=me.id;message(text('checking'));
 try{
  const value=await get(`${API}?scope=${encodeURIComponent(scope)}`,controller.signal);if(!live(generation))return;current=checkedStatus(value,scope,user);render();const empty=!current.targets.length&&!current.moves.length&&!current.location;section.dataset.empty=String(empty);message(text(empty?'none':'contract'));
  if(current.moves.some(move=>['queued','running'].includes(move.job_state)))timer=setTimeout(refresh,2000);
 }catch(error){if(live(generation)&&error.name!=='AbortError'){current=null;render();message(errorText(error),true);}}
}
async function loadScopes(){
 const generation=epoch;try{const data=await get('/api/v2/folders',controller?.signal);if(!live(generation)||data?.v!==1||!Array.isArray(data.folders))return;const select=section.querySelector('[data-move-scope]');for(const folder of data.folders)if(safeId(folder.id)&&typeof folder.name==='string'&&['write','manage'].includes(folder.access)&&![...select.options].some(option=>option.value===`team:${folder.id}`))select.append(new Option(folder.name,`team:${folder.id}`));}catch(_){}
}
function build(){
 const anchor=document.getElementById('retentionHeading')?.closest('section');if(!anchor)return;section=node('section',undefined,'admin-section storage-moves');section.id='storageMoves';section.setAttribute('aria-labelledby','storageMoveHeading');
 const top=node('div',undefined,'admin-top'),titles=node('div'),heading=node('h3',text('title'));heading.id='storageMoveHeading';titles.append(heading,node('p',text('subtitle'),'muted'));top.append(titles,button(text('refresh'),refresh));section.append(top);
 const label=node('label',text('scope')),select=node('select');select.dataset.moveScope='';select.append(new Option(text('home'),'home'));select.onchange=()=>{current=null;render();refresh();};label.append(select);section.append(label,node('p',text('limited'),'muted'));
 const state=node('p','','muted');state.dataset.moveMessage='';state.setAttribute('role','status');section.append(state);const location=node('p');location.dataset.moveLocation='';section.append(location,node('h4',text('targets')));
 const targets=node('div');targets.dataset.moveTargets='';section.append(targets,node('h4',text('moves')));const history=node('div');history.dataset.moveHistory='';section.append(history);anchor.before(section);
}
function pause(){epoch++;controller?.abort();clearTimeout(timer);reviewClose?.();setBusy(false);}
function sync(){
 const value=identity();if(value!==principal){pause();principal=value;current=null;section?.remove();section=null;}
 if(!eligible()){pause();if(section)section.hidden=true;return;}
 if(!section){build();if(section)refresh().then(loadScopes);}else if(section.hidden){section.hidden=false;refresh().then(loadScopes);}
}
function start(){
 const observer=new MutationObserver(sync);for(const id of ['app','adminPage']){const item=document.getElementById(id);if(item)observer.observe(item,{attributes:true,attributeFilter:['class']});}sync();
 document.addEventListener('visibilitychange',sync);window.addEventListener('pagehide',pause);window.addEventListener('focus',()=>{if(eligible())refresh();});
 document.addEventListener('shnas:locale',()=>{pause();section?.remove();section=null;sync();});
}
if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',start,{once:true});else start();
})();
