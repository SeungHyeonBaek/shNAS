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
function warningText(value){
 if(!value||value.v!==1||!Array.isArray(value.warnings))return '';
 const messages=[...new Set(value.warnings.filter(code=>Object.hasOwn(labels,code)).map(code=>labels[code]))];
 return messages.length?'운영 점검 필요: '+messages.join(' '):'';
}
if(typeof module!=='undefined'&&module.exports){module.exports={warningText};return;}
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
  const text=warningText(await response.json());
  if(!eligible()||requestEpoch!==epoch)return;
  if(!text){hide();return;}
  const host=document.getElementById('adminPage');if(!host)return;
  if(!element){element=document.createElement('aside');element.id='shnas-operations-warning';element.setAttribute('role','status');element.setAttribute('aria-live','polite');host.prepend(element);}
  element.textContent=text;document.getElementById('adminNav')?.setAttribute('data-ops-warning','1');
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
document.addEventListener('click',event=>{if(event.target.closest&&event.target.closest('#accountSignOut,#logout,[data-action="logout"]'))invalidate();});
setInterval(()=>refresh(false),60000);
if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',start,{once:true});else start();
})(globalThis);
