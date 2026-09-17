/* Operational warnings are isolated from the legacy application bundle. */
(function(root){
'use strict';
const labels={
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
let pending=false,element=null,lastCheck=0;
function hide(){if(element){element.remove();element=null;}}
async function refresh(force){
 if(pending||document.hidden||(!force&&Date.now()-lastCheck<60000))return;
 pending=true;lastCheck=Date.now();
 const controller=new AbortController();const timer=setTimeout(()=>controller.abort(),8000);
 try{
  const response=await fetch('/api/v2/admin/readiness',{credentials:'same-origin',cache:'no-store',signal:controller.signal});
  if([401,403,404].includes(response.status)){hide();return;}
  if(!response.ok)return;
  const text=warningText(await response.json());
  if(!text){hide();return;}
  if(!element){element=document.createElement('aside');element.id='shnas-operations-warning';element.setAttribute('role','status');element.setAttribute('aria-live','polite');document.body.prepend(element);}
  element.textContent=text;
 }catch(_){/* A network error must not erase a previously known warning. */}
 finally{clearTimeout(timer);pending=false;}
}
document.addEventListener('visibilitychange',()=>{if(!document.hidden)refresh(false);});
window.addEventListener('focus',()=>refresh(false));
document.addEventListener('submit',()=>{hide();setTimeout(()=>refresh(true),1500);});
document.addEventListener('click',event=>{if(event.target.closest&&event.target.closest('#logout,[data-action="logout"]'))hide();});
setInterval(()=>refresh(false),60000);
if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',()=>refresh(true),{once:true});else refresh(true);
})(globalThis);
