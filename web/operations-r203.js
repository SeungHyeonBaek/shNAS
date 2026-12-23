/* Operational warnings are isolated from the legacy application bundle. */
(function(root){
'use strict';
const labels={
 'backup-restore-not-tested':['최신 백업의 실제 복원 검증 기록이 없습니다.','No restore of the latest backup has been tested.'],
 'recovery-evidence-incomplete':['복구 검증 현황 일부만 확인했습니다.','Only part of the recovery checks could be read.'],
 'backup-failed':['최근 예약 백업이 실패했습니다.','A recent scheduled backup failed.'],
 'backup-recovery-point-stale':['최근 복구 지점이 오래되었습니다.','The latest recovery point is old.'],
 'operator-notifications-unconfigured':['관리자 알림 채널이 설정되지 않았습니다.','No notification channel is set up for administrators.'],
 'notification-delivery-failed':['운영 알림 전송이 실패했습니다.','Sending an alert failed.'],
 'jobs-not-progressing':['오랫동안 진행되지 않은 작업이 있습니다.','Some jobs have made no progress for a long time.'],
 'disk-space-low':['저장 공간 사용률이 높습니다.','Storage is almost full.'],
 'disk-status-unavailable':['저장 공간 상태를 확인하지 못했습니다.','The storage status could not be read.']
};
// Each warning names where it is fixed. Targets are headings that already exist.
const fixes={
 'backup-restore-not-tested':['#backupHeading','복원 검증 실행','Test a restore'],
 'recovery-evidence-incomplete':['#backupHeading','백업 확인','Check backups'],
 'backup-failed':['#backupHeading','백업 예약 확인','Check schedules'],
 'backup-recovery-point-stale':['#backupHeading','백업 예약 확인','Check schedules'],
 'operator-notifications-unconfigured':['#notificationCard h3','알림 설정','Set up notifications'],
 'notification-delivery-failed':['#notificationCard h3','알림 설정','Set up notifications'],
 'jobs-not-progressing':['#monitorHeading','시스템 상태 보기','Show system status'],
 'disk-space-low':['#diskHeading','디스크 보기','Show disks'],
 'disk-status-unavailable':['#diskHeading','디스크 보기','Show disks']
};
// Job kind to the compose service that claims it.
const workerFor={'catalog.reconcile':'catalog-worker','quota.observe':'catalog-worker','fulltext.extract':'catalog-worker','media.derivative':'media-worker','media.index':'media-worker','antivirus.scan':'catalog-worker','archive.dedup':'archive-dedup-worker'};
function warningItems(value,korean=true){
 if(!value||value.v!==1||!Array.isArray(value.warnings))return [];
 const seen=new Set(),items=[];
 for(const code of value.warnings){if(!Object.hasOwn(labels,code)||seen.has(code))continue;seen.add(code);items.push({code,text:labels[code][korean?0:1],target:fixes[code]?.[0]||'',action:fixes[code]?.[korean?1:2]||''});}
 const kinds=value.stale_job_kinds&&typeof value.stale_job_kinds==='object'?Object.entries(value.stale_job_kinds).filter(([k,n])=>/^[a-z0-9._-]{1,64}$/.test(k)&&Number.isInteger(n)&&n>0):[];
 const jobs=items.find(item=>item.code==='jobs-not-progressing');
 if(jobs&&kinds.length){
  const workers=[...new Set(kinds.map(([k])=>workerFor[k]||'worker'))];
  const list=kinds.map(([k,n])=>k+' '+n+(korean?'건':'')).join(', ')+'. ',names=workers.join(', ');
  jobs.text+=' '+list+(korean?names+' 컨테이너가 실행 중인지 확인하세요.':'Check that these containers are running: '+names+'.');
 }
 return items;
}
function warningText(value,korean=true){
 if(!value||value.v!==1||!Array.isArray(value.warnings))return '';
 const messages=warningItems(value,korean).map(item=>item.text);
 return messages.length?(korean?'운영 점검 필요: ':'Needs attention: ')+messages.join(' '):'';
}
// A backup that has produced nothing for days is a data-loss risk, so it is shown on the
// first screen instead of only inside the admin page.
const BACKUP_GRACE=3*86400;
const reasons={
 'backup-target-authentication-required':['백업 저장소 로그인이 만료됐습니다. 저장소 계정을 다시 연결하세요.','The backup storage sign-in has expired. Reconnect the storage account.'],
 'backup-target-quota-exceeded':['백업 저장소의 공간이 부족합니다.','The backup storage is out of space.'],
 'backup-target-forbidden':['백업 저장소에 쓸 권한이 없습니다.','shNAS may not write to the backup storage.'],
 'backup-target-timeout':['백업 저장소가 응답하지 않습니다.','The backup storage is not responding.'],
 'backup-target-unavailable':['백업 저장소에 연결할 수 없습니다.','The backup storage cannot be reached.'],
 'backup-rclone-config-missing':['백업 저장소 연결 설정이 없습니다.','The backup storage connection is not configured.']
};
function backupAlert(value,now,korean){
 const b=value&&value.v===1?value.backups:null;
 if(!b||!(b.active>0)||!(b.failed>0))return null;
 const last=Number.isFinite(b.last_success)&&b.last_success>0?b.last_success:null;
 if(last&&now-last<BACKUP_GRACE)return null;
 const days=last?Math.floor((now-last)/86400):null,pick=korean?0:1,reason=Object.hasOwn(reasons,b.last_error)?reasons[b.last_error][pick]:'';
 const title=korean?(days?days+'일째 백업이 되지 않고 있습니다':'백업이 아직 한 번도 성공하지 못했습니다'):(days?'No successful backup for '+days+' days':'No backup has succeeded yet');
 return {title,text:reason||(korean?'백업 화면에서 실패 내용을 확인하세요.':'Check the failure on the backup screen.'),action:korean?'백업 확인':'Open backups',later:korean?'내일 다시 알림':'Remind me tomorrow'};
}
if(typeof module!=='undefined'&&module.exports){module.exports={warningText,warningItems,backupAlert};return;}
let alertElement=null;
const SNOOZE='shnas.backup-alert.snooze';
function snoozed(){try{return Number(localStorage.getItem(SNOOZE))>Date.now();}catch(_){return false;}}
function hideAlert(){alertElement?.remove();alertElement=null;}
function showAlert(value){
 const host=document.getElementById('filesPage');
 const info=host&&!snoozed()?backupAlert(value,Date.now()/1000,document.documentElement.lang.startsWith('ko')):null;
 if(!info){hideAlert();return;}
 if(!alertElement){alertElement=document.createElement('aside');alertElement.id='shnas-backup-alert';alertElement.setAttribute('role','alert');}
 if(alertElement.dataset.shown===info.title+info.text&&alertElement.isConnected)return;
 alertElement.dataset.shown=info.title+info.text;
 const words=document.createElement('div'),title=document.createElement('b'),text=document.createElement('span');title.textContent=info.title;text.textContent=info.text;words.append(title,text);
 const open=document.createElement('button');open.type='button';open.className='ops-warning-fix';open.dataset.opsTarget='#backupHeading';open.textContent=info.action;
 const later=document.createElement('button');later.type='button';later.className='backup-alert-later';later.textContent=info.later;
 later.addEventListener('click',()=>{try{localStorage.setItem(SNOOZE,String(Date.now()+86400000));}catch(_){}hideAlert();});
 alertElement.replaceChildren(words,open,later);
 if(!alertElement.isConnected)host.prepend(alertElement);
}
let element=null,lastCheck=0,activeRequest=null,epoch=0,wasEligible=false;
function eligible(){const app=document.getElementById('app'),admin=document.getElementById('adminNav');return !!app&&!app.classList.contains('hidden')&&!!admin&&!admin.classList.contains('hidden');}
function hide(){hideAlert();if(element){element.remove();element=null;}document.getElementById('adminNav')?.removeAttribute('data-ops-warning');}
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
  const value=await response.json(),korean=document.documentElement.lang.startsWith('ko'),text=warningText(value,korean);
  if(!eligible()||requestEpoch!==epoch)return;
  if(!text){hide();return;}
  const host=document.getElementById('adminPage');if(!host)return;
  if(!element){element=document.createElement('aside');element.id='shnas-operations-warning';element.setAttribute('role','status');element.setAttribute('aria-live','polite');host.prepend(element);}
  element.textContent=text;
  if(typeof element.replaceChildren==='function'){
   // Built from fixed strings above; server codes only select which ones appear.
   const title=document.createElement('b');title.className='ops-warning-title';title.textContent=korean?'운영 점검 필요':'Needs attention';
   const list=document.createElement('ul');list.className='ops-warning-list';
   for(const item of warningItems(value,korean)){const li=document.createElement('li'),span=document.createElement('span');span.textContent=item.text;li.append(span);
    if(item.target){const b=document.createElement('button');b.type='button';b.className='ops-warning-fix';b.dataset.opsTarget=item.target;b.textContent=item.action;li.append(b);}list.append(li);}
   element.replaceChildren(title,list);
  }
  document.getElementById('adminNav')?.setAttribute('data-ops-warning','1');
  showAlert(value);
 }catch(_){/* A network error must not erase an authenticated known warning. */}
 finally{clearTimeout(timer);if(activeRequest===controller)activeRequest=null;}
}
function syncSession(){const next=eligible();if(next!==wasEligible){wasEligible=next;invalidate();if(next)refresh(true);}}
function start(){
 new MutationObserver(()=>refresh(true)).observe(document.documentElement,{attributes:true,attributeFilter:['lang']});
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
