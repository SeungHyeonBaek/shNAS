/* Operational warnings are isolated from the legacy application bundle. */
(function(root){
'use strict';
const labels={
 'backup-restore-not-tested':'최신 백업의 실제 복원 검증 기록이 없습니다.',
 'recovery-evidence-incomplete':'복구 검증 현황 일부만 확인했습니다.',
 'backup-failed':'최근 예약 백업이 실패했습니다.',
 'backup-recovery-point-stale':'최근 복구 지점이 오래되었습니다.',
 'operator-notifications-unconfigured':'관리자 알림 채널이 설정되지 않았습니다.',
 'notification-delivery-failed':'운영 알림 전송이 실패했습니다.',
 'jobs-not-progressing':'오랫동안 진행되지 않은 작업이 있습니다.',
 'disk-space-low':'저장 공간 사용률이 높습니다.',
 'disk-status-unavailable':'저장 공간 상태를 확인하지 못했습니다.'
};
// Each warning names where it is fixed. Targets are headings that already exist.
const fixes={
 'backup-restore-not-tested':['#backupHeading','복원 검증 실행'],
 'recovery-evidence-incomplete':['#backupHeading','백업 확인'],
 'backup-failed':['#backupHeading','백업 예약 확인'],
 'backup-recovery-point-stale':['#backupHeading','백업 예약 확인'],
 'operator-notifications-unconfigured':['#notificationCard h3','알림 설정'],
 'notification-delivery-failed':['#notificationCard h3','알림 설정'],
 'jobs-not-progressing':['#monitorHeading','시스템 상태 보기'],
 'disk-space-low':['#diskHeading','디스크 보기'],
 'disk-status-unavailable':['#diskHeading','디스크 보기']
};
// Job kind to the compose service that claims it.
const workerFor={'catalog.reconcile':'catalog-worker','quota.observe':'catalog-worker','fulltext.extract':'catalog-worker','media.derivative':'media-worker','media.index':'media-worker','antivirus.scan':'catalog-worker','archive.dedup':'archive-dedup-worker'};
function warningItems(value){
 if(!value||value.v!==1||!Array.isArray(value.warnings))return [];
 const seen=new Set(),items=[];
 for(const code of value.warnings){if(!Object.hasOwn(labels,code)||seen.has(labels[code]))continue;seen.add(labels[code]);items.push({code,text:labels[code],target:fixes[code]?.[0]||'',action:fixes[code]?.[1]||''});}
 const kinds=value.stale_job_kinds&&typeof value.stale_job_kinds==='object'?Object.entries(value.stale_job_kinds).filter(([k,n])=>/^[a-z0-9._-]{1,64}$/.test(k)&&Number.isInteger(n)&&n>0):[];
 const jobs=items.find(item=>item.code==='jobs-not-progressing');
 if(jobs&&kinds.length){
  const workers=[...new Set(kinds.map(([k])=>workerFor[k]||'worker'))];
  jobs.text+=' '+kinds.map(([k,n])=>k+' '+n+'건').join(', ')+'. '+workers.join(', ')+' 컨테이너가 실행 중인지 확인하세요.';
 }
 return items;
}
function warningText(value){
 if(!value||value.v!==1||!Array.isArray(value.warnings))return '';
 const messages=warningItems(value).map(item=>item.text);
 return messages.length?'운영 점검 필요: '+messages.join(' '):'';
}
if(typeof module!=='undefined'&&module.exports){module.exports={warningText,warningItems};return;}
let element=null,lastCheck=0,activeRequest=null,epoch=0,wasEligible=false;
function eligible(){const app=document.getElementById('app'),admin=document.getElementById('adminNav');return !!app&&!app.classList.contains('hidden')&&!!admin&&!admin.classList.contains('hidden');}
function hide(){if(element){element.remove();element=null;}document.getElementById('adminNav')?.removeAttribute('data-ops-warning');}
function invalidate(){epoch++;activeRequest?.abort();activeRequest=null;lastCheck=0;hide();}
async function refresh(force){
 if(!eligible()){invalidate();return;}
 if(activeRequest||document.hidden||(!force&&Date.now()-lastCheck<60000))return;
 const controller=new AbortController(),requestEpoch=epoch;activeRequest=controller;lastCheck=Date.now();
 const timer=setTimeout(()=>controller.abort(),8000);
 try{
  const response=await fetch('/api/v2/admin/readiness',{credentials:'same-origin',cache:'no-store',signal:controller.signal});
  if(!eligible()||requestEpoch!==epoch)return;
  if([401,403,404].includes(response.status)){hide();return;}
  if(!response.ok)return;
  const value=await response.json(),text=warningText(value);
  if(!eligible()||requestEpoch!==epoch)return;
  if(!text){hide();return;}
  const host=document.getElementById('adminPage');if(!host)return;
  if(!element){element=document.createElement('aside');element.id='shnas-operations-warning';element.setAttribute('role','status');element.setAttribute('aria-live','polite');host.prepend(element);}
  element.textContent=text;
  if(typeof element.replaceChildren==='function'){
   // Built from fixed strings above; server codes only select which ones appear.
   const title=document.createElement('b');title.className='ops-warning-title';title.textContent='운영 점검 필요';
   const list=document.createElement('ul');list.className='ops-warning-list';
   for(const item of warningItems(value)){const li=document.createElement('li'),span=document.createElement('span');span.textContent=item.text;li.append(span);
    if(item.target){const b=document.createElement('button');b.type='button';b.className='ops-warning-fix';b.dataset.opsTarget=item.target;b.textContent=item.action;li.append(b);}list.append(li);}
   element.replaceChildren(title,list);
  }
  document.getElementById('adminNav')?.setAttribute('data-ops-warning','1');
 }catch(_){/* A network error must not erase an authenticated known warning. */}
 finally{clearTimeout(timer);if(activeRequest===controller)activeRequest=null;}
}
function syncSession(){const next=eligible();if(next!==wasEligible){wasEligible=next;invalidate();if(next)refresh(true);}}
function start(){
 const observer=new MutationObserver(syncSession);
 for(const id of ['app','adminNav']){const target=document.getElementById(id);if(target)observer.observe(target,{attributes:true,attributeFilter:['class']});}
 syncSession();
}
document.addEventListener('visibilitychange',()=>{if(!document.hidden)refresh(false);});
window.addEventListener('focus',()=>refresh(false));
document.addEventListener('click',event=>{
 if(!event.target.closest)return;
 if(event.target.closest('#accountSignOut,#logout,[data-action="logout"]')){invalidate();return;}
 const fix=event.target.closest('.ops-warning-fix');if(fix&&typeof root.shnasGoToSection==='function')root.shnasGoToSection(fix.dataset.opsTarget);
});
setInterval(()=>refresh(false),60000);
if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',start,{once:true});else start();
})(globalThis);
