import { chooseSaveTarget } from '/assets/editor-picker.js?v=20261226-r312-editors';
import { folderUrl } from '/assets/editor-page.js?v=20261226-r312-editors';

// The editor page. It is deliberately separate from app.js: this page is the only
// one allowed to load the document server's script, so it carries nothing else.
const STRINGS={
 ko:{'office.loading':'편집기를 준비하는 중입니다.','office.back':'보관함으로',
     'office.edit':'편집','office.view':'읽기',
     'office.missing':'열 파일을 찾을 수 없습니다.',
     'office.disabled':'문서 편집이 꺼져 있습니다.',
     'office.repairUnavailable':'이 PPTX 파일을 편집용으로 준비할 수 없습니다.',
     'office.repairFailed':'PPTX 파일 구조를 편집용으로 변환하지 못했습니다.',
     'office.failed':'편집기를 불러오지 못했습니다.',
     'office.saved':'저장했습니다.','office.saving':'저장 중입니다.',
     'office.saveAsPrompt':'다른 이름으로 저장','office.saveAsSaving':'복사본을 저장하는 중입니다.',
     'office.saveAsDone':name=>`복사본을 저장했습니다: ${name}`,
     'office.copied':name=>`이 파일이 다른 곳에서 바뀌어, 편집한 내용은 "${name}"에 저장합니다.`,
     'office.badScript':'편집기 스크립트를 불러오지 못했습니다.'},
 en:{'office.loading':'Preparing the editor.','office.back':'Back to files',
     'office.edit':'Editing','office.view':'Read only',
     'office.missing':'The file to open was not found.',
     'office.disabled':'Document editing is turned off.',
     'office.repairUnavailable':'This PPTX could not be prepared for editing.',
     'office.repairFailed':'The PPTX structure could not be converted for editing.',
     'office.failed':'The editor could not be loaded.',
     'office.saved':'Saved.','office.saving':'Saving.',
     'office.saveAsPrompt':'Save a copy as','office.saveAsSaving':'Saving a copy.',
     'office.saveAsDone':name=>`Saved a copy: ${name}`,
     'office.copied':name=>`This file was changed elsewhere, so your edits are saved to "${name}".`,
     'office.badScript':'The editor script could not be loaded.'}};
const LOCALES=['ko','en'];
function systemLocale(){
 for(const tag of (navigator.languages?.length?navigator.languages:[navigator.language||'en'])){
  const base=String(tag).toLowerCase().split('-')[0];
  if(LOCALES.includes(base))return base;
 }
 return 'en';
}
let preference=localStorage.getItem('shnas-locale')||'';
if(!LOCALES.includes(preference))preference='';
const locale=preference||systemLocale();
function t(key,...args){const value=STRINGS[locale]?.[key]??STRINGS.en[key]??key;return typeof value==='function'?value(...args):value}
const THEMES=['system','light','dark'];
const theme=localStorage.getItem('shnas-theme')||'system';
document.documentElement.dataset.theme=THEMES.includes(theme)?theme:'system';
document.documentElement.lang=locale;
const $=selector=>document.querySelector(selector);
const params=new URLSearchParams(location.search);
const scope=params.get('scope')||'home';
const path=params.get('path')||'';
const mode=params.get('mode')==='view'?'view':'edit';
const fragment=new URLSearchParams(location.hash.slice(1));
const guestEditGrant=fragment.get('guest-edit')||'';
if(location.hash)history.replaceState(null,'',location.pathname+location.search);
$('#officeBack').textContent=t('office.back');
$('#officeTitle').textContent=path.split('/').pop()||'';
$('#officeStatus').textContent=t('office.loading');
$('#officeBack').onclick=()=>{location.href=folderUrl(scope,path)};
// The last words are still on their way to the document server.
let sending=false;
window.addEventListener('beforeunload',event=>{if(sending)event.preventDefault()});
function fail(message){
 $('#officeStatus').textContent=message;
 $('#officeStatus').classList.add('error');
}
const OFFICE_IMAGE_FORMATS=new Set(['bmp','gif','jpg','png']);
// The document server script is same-origin only in the sense that the browser
// loads it from the configured server; a load failure must say so rather than
// leaving a blank page.
function loadEditorScript(server){
 return new Promise((resolve,reject)=>{
  const script=document.createElement('script');
  script.src=server+'/web-apps/apps/api/documents/api.js';
  script.onload=resolve;
  script.onerror=()=>reject(new Error(t('office.badScript')));
  document.head.append(script);
 });
}
async function start(){
 if(!path)return fail(t('office.missing'));
 let session;
 try{
  const response=await fetch('/api/v2/files/office-session',{
   method:'POST',credentials:'include',
   headers:{'Content-Type':'application/json','X-CSRF-Token':readCsrf()},
   body:JSON.stringify({v:1,scope,path,mode,lang:locale,guest_edit_grant:guestEditGrant})});
  const body=await response.json().catch(()=>({}));
  if(!response.ok){
   const code=body?.error?.code||'';
   return fail(code==='office-disabled'?t('office.disabled')
    :code==='not-found'?t('office.missing')
    :code==='office-repair-unavailable'||code==='office-repair-source-too-large'?t('office.repairUnavailable')
    :code==='office-repair-failed'||code==='office-repair-empty'||code==='office-repair-result-too-large'?t('office.repairFailed')
    :body?.error?.message||t('office.failed'));
  }
  session=body;
 }catch(error){return fail(t('office.failed'))}
 $('#officeMode').textContent=t(session.mode==='edit'?'office.edit':'office.view');
 try{await loadEditorScript(session.server)}
 catch(error){return fail(error.message)}
 if(typeof DocsAPI==='undefined')return fail(t('office.badScript'));
 const saveAs=async (event,forcedFormat='')=>{
 const title=event?.data?.title||path.split('/').pop()||'';
  const fileType=String(forcedFormat||event?.data?.fileType||title.split('.').pop()||'').toLowerCase().replace(/^\./,'');
  const baseTitle=title.replace(/\.[^.]+$/,'');
  const targetTitle=fileType&&fileType!==title.split('.').pop()?.toLowerCase()?`${baseTitle}.${fileType}`:title;
  const target=await chooseSaveTarget({
   scope,initialPath:path,initialName:targetTitle,
   suffix:fileType?`.${fileType}`:'',title:t('office.saveAsPrompt')});
  if(!target)return;
  $('#officeStatus').textContent=t('office.saveAsSaving');
  const response=await fetch(session.save_as_url,{method:'POST',credentials:'include',
   headers:{'Content-Type':'application/json','X-CSRF-Token':readCsrf()},
   body:JSON.stringify({v:1,source_url:event?.data?.url||'',name:target.name,directory:target.directory,file_type:fileType})});
  const body=await response.json().catch(()=>({}));
  if(!response.ok)throw Error(body?.error?.message||body?.error?.code||t('office.failed'));
 $('#officeStatus').textContent=t('office.saveAsDone',body.path||target.name);
 };
 const saveImageAs=async (event,format)=>{
  const title=path.split('/').pop()||'document';
  const baseTitle=title.replace(/\.[^.]+$/,'');
  const target=await chooseSaveTarget({scope,initialPath:path,initialName:`${baseTitle}.${format}`,suffix:`.${format}`,title:t('office.saveAsPrompt')});
  if(!target)return;
  $('#officeStatus').textContent=t('office.saveAsSaving');
  const response=await fetch(session.convert_save_url,{method:'POST',credentials:'include',
   headers:{'Content-Type':'application/json','X-CSRF-Token':readCsrf()},
   body:JSON.stringify({v:1,source_url:event?.data?.url||'',source_type:event?.data?.fileType||'pdf',name:target.name,directory:target.directory,file_type:format})});
  const body=await response.json().catch(()=>({}));
  if(!response.ok)throw Error(body?.error?.message||body?.error?.code||t('office.failed'));
  $('#officeStatus').textContent=t('office.saveAsDone',body.path||target.name);
 };
 const browserDownload=event=>{
  const url=event?.data?.url;
  if(!url)return fail(t('office.failed'));
  const link=document.createElement('a');
  link.href=url;link.download=event?.data?.fileType?`${path.split('/').pop()?.replace(/\.[^.]+$/,'')}.${event.data.fileType}`:'';
  link.rel='noopener';document.body.append(link);link.click();link.remove();
 };
 const exportEvent=event=>{
  const requested=String(event?.data?.fileType||'').toLowerCase().replace(/^\./,'');
  if(mode==='edit'){
   const task=requested&&OFFICE_IMAGE_FORMATS.has(requested)?saveImageAs(event,requested):saveAs(event,requested);
   task.catch(error=>fail(error.message||t('office.failed')));
  }
  else browserDownload(event);
 };
 let docEditor;
 const config={...session.config,
  width:'100%',height:'100%',
  events:{
   onDocumentStateChange:event=>{
    sending=!!event?.data;
    $('#officeStatus').textContent=place!==opened?t('office.copied',place.split('/').pop()):event?.data?t('office.saving'):t('office.saved');
   },
   onRequestSaveAs:exportEvent,
   onDownloadAs:exportEvent,
   onError:()=>fail(t('office.failed'))}};
 docEditor=new DocsAPI.DocEditor('officeHost',config);
 // The server never overwrites what somebody saved meanwhile; it tells here where the edits go.
 let opened,place;
 const look=async()=>{
  const response=await fetch('/api/v2/files/office-place?'+new URLSearchParams({scope,key:session.key}),{credentials:'include'}).catch(()=>null);
  const now=response?.ok?(await response.json()).path:null;
  if(!now||now===place)return;
  opened??=now;place=now;
  if(place!==opened)$('#officeStatus').textContent=t('office.copied',place.split('/').pop());
 };
 if(session.mode==='edit'){void look();setInterval(()=>{if(!document.hidden)void look();},15000);}
}
function readCsrf(){
 const match=document.cookie.match(/(?:^|;\s*)nas_csrf=([^;]+)/);
 return match?decodeURIComponent(match[1]):'';
}
start();
