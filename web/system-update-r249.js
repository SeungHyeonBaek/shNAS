/* The update button. The host's updater service does the work; this page shows what it reports
   and waits patiently while the server itself is replaced. */
(function(root){
'use strict';
const ERRORS={
 'local-changes':['설치 폴더의 shNAS 파일을 직접 고친 흔적이 있어 멈췄습니다. 고친 내용을 옮기거나 되돌린 뒤 다시 시도하세요.','Files of shNAS were changed in the install folder. Move or undo those changes, then try again.'],
 'no-branch':['설치 폴더가 새 버전을 받을 위치를 모릅니다. 설치 폴더에서 git switch master 를 실행하세요.','The install folder does not know where to get new versions. Run git switch master in it.'],
 offline:['새 버전을 확인할 수 없습니다. NAS의 인터넷 연결을 확인하세요.','Could not look for a new version. Check the internet connection of the NAS.'],
 prebuilt:['이 NAS는 미리 만든 이미지로 설치되어 이 방법으로 업데이트할 수 없습니다.','This NAS was installed from prebuilt images and cannot update this way.'],
 'uploads-active':['지금 파일을 올리는 사람이 있습니다. 업로드가 끝난 뒤 다시 시도하세요.','Someone is uploading files. Try again when the uploads are done.'],
 'no-space':['빈 공간이 부족합니다. 새 버전을 만들려면 8GB 이상이 필요합니다.','Not enough free space. Building the new version needs at least 8 GB.'],
 'plan-changed':['그사이 더 새로운 버전이 나왔습니다. 바뀐 내용을 다시 확인하세요.','An even newer version appeared. Look at the changes again.'],
 'build-failed':['새 버전을 만들지 못했습니다. 바뀐 것은 없고 지금 버전이 그대로 동작합니다.','The new version could not be built. Nothing changed; the current version keeps running.'],
 'rolled-back':['새 버전이 제대로 켜지지 않아 이전 버전으로 되돌렸습니다. 파일과 설정은 그대로입니다.','The new version did not start properly, so the previous one is back. Your files and settings are unchanged.'],
 'update-busy':['이미 확인하거나 업데이트하고 있습니다.','A check or an update is already running.'],
 'update-plan-changed':['그사이 더 새로운 버전이 나왔습니다. 바뀐 내용을 다시 확인하세요.','An even newer version appeared. Look at the changes again.'],
 'update-not-installed':['NAS의 업데이트 서비스가 설치되어 있지 않습니다.','The update service is not installed on the NAS.'],
 failed:['업데이트 중 문제가 생겼습니다.','Something went wrong during the update.']
};
/** What the page should say, from the server's answer alone. */
function phase(view){
 if(!view.supported)return 'hidden';
 if(!view.installed)return 'setup';
 const s=view.status||{};
 if(s.state==='building'||s.state==='switching')return s.state;
 if(view.waiting)return 'waiting';
 if(!s.checked)return 'unknown';
 if(s.error)return 'error';
 return s.count>0?'available':'current';
}
const errorPair=code=>Object.hasOwn(ERRORS,code)?ERRORS[code]:ERRORS.failed;
if(typeof module!=='undefined'){module.exports={phase,errorPair,ERRORS};return;}

const L=(ko,en)=>document.documentElement.lang.startsWith('ko')?ko:en;
const el=(tag,props,...children)=>{const node=Object.assign(document.createElement(tag),props);node.append(...children.filter(Boolean));return node;};
const when=seconds=>new Date(seconds*1000).toLocaleString(document.documentElement.lang,{dateStyle:'medium',timeStyle:'short'});
let timer=0,busySince=0,startedHere=false,last=null;
const section=el('section',{className:'admin-section hidden',id:'systemUpdate'});section.setAttribute('aria-labelledby','updateHeading');
document.getElementById('monitorHeading')?.closest('section')?.before(section);
const visible=()=>!document.getElementById('adminPage')?.classList.contains('hidden')&&!document.hidden;
function plan(ms){clearTimeout(timer);timer=setTimeout(()=>visible()?load():plan(ms),ms);}
function button(text,kind,action){const b=el('button',{type:'button',className:kind,textContent:text});b.onclick=async()=>{b.disabled=true;try{await action();}catch(error){toast(Object.hasOwn(ERRORS,error.code)?L(...errorPair(error.code)):error.message,true);load();}finally{b.disabled=false;}};return b;}
async function send(body){show(await post('/api/v2/admin/system-update',{v:1,...body}));}
const check=()=>send({action:'check'});
async function apply(s){
 if(!await confirmAction(L('새 버전으로 업데이트할까요? 준비하는 동안은 그대로 쓸 수 있고, 마지막에 잠깐 접속이 끊깁니다. 문제가 생기면 지금 버전으로 자동으로 돌아갑니다.','Update to the new version? You can keep using the NAS while it is prepared; the connection drops briefly at the end. If anything goes wrong, the current version comes back by itself.')))return;
 startedHere=true;await send({action:'apply',revision:s.latest});
}
function show(view){
 last=view;const now=phase(view),s=view.status||{};
 section.classList.toggle('hidden',now==='hidden');if(now==='hidden')return;
 const busy=['building','switching','waiting'].includes(now),body=[],actions=[];
 if(!busy)busySince=0;else busySince=busySince||Date.now();
 const line=(text,className='')=>el('p',{className,textContent:text});
 if(now==='setup'){
  body.push(line(L('여기서 버튼으로 업데이트하려면 NAS의 설치 폴더에서 한 번만 실행하세요.','To update with a button here, run this once in the install folder of the NAS.')),el('code',{className:'update-command',textContent:'sudo python3 scripts/install_host_services.py --only updater'}));
 }else if(now==='waiting')body.push(line(L('확인하고 있습니다…','Checking…')));
 else if(now==='building')body.push(line(L('새 버전을 만들고 있습니다. NAS는 그대로 쓸 수 있습니다. 기기에 따라 10~30분 걸립니다.','Preparing the new version. You can keep using the NAS. This takes 10 to 30 minutes depending on the machine.')));
 else if(now==='switching')body.push(line(L('새 버전으로 바꾸고 있습니다. 잠깐 접속이 끊겼다가 자동으로 다시 연결됩니다.','Switching to the new version. The connection drops for a moment and comes back by itself.')));
 else{
  if(s.error){const note=line(L(...errorPair(s.error.code)),'update-error');note.setAttribute('role','alert');body.push(note);if(s.error.detail)body.push(el('details',{},el('summary',{textContent:L('자세한 기록','Details')}),el('pre',{textContent:s.error.detail})));}
  else if(startedHere&&s.updated&&now==='current')body.push(line(L('업데이트를 마쳤습니다. 새 화면을 쓰려면 새로고침하세요.','The update is complete. Reload to use the new version of this page.')));
  if(s.count>0){
   body.push(el('b',{textContent:L('새 버전이 있습니다','A new version is available')+' · '+s.latest_date}));
   body.push(el('details',{},el('summary',{textContent:L('바뀐 내용 '+s.count+'개',s.count+' changes')}),el('ul',{},...s.changes.map(text=>el('li',{textContent:text})))));
   actions.push(button(L('업데이트','Update'),'lime',()=>apply(s)));
  }else if(!s.error)body.push(line(s.checked?L('최신 버전입니다.','shNAS is up to date.'):L('아직 확인하지 않았습니다.','Not checked yet.')));
  if(startedHere&&s.updated&&now==='current')actions.push(button(L('새로고침','Reload'),'lime',()=>location.reload()));
  actions.push(button(L('지금 확인','Check now'),'quiet',check));
 }
 const facts=[view.version&&'shNAS '+view.version,s.current_date&&L('지금 버전 ','This version ')+s.current_date+' ('+String(s.current).slice(0,7)+')',s.checked&&L('마지막 확인 ','Last checked ')+when(s.checked)].filter(Boolean).join(' · ');
 const progress=busy?el('div',{className:'update-progress'}):null;progress?.setAttribute('role','progressbar');progress?.setAttribute('aria-label',L('업데이트 진행 중','Update in progress'));
 const opened=section.querySelector('details[open]')!==null;
 section.replaceChildren(el('div',{className:'admin-top'},el('div',{},el('h3',{id:'updateHeading',textContent:L('shNAS 업데이트','shNAS updates')}),facts?el('p',{className:'muted',textContent:facts}):null),actions.length?el('div',{className:'card-actions'},...actions):null),el('div',{className:'update-body',ariaLive:'polite'},progress,...body));
 if(opened)section.querySelector('details')?.setAttribute('open','');
 if(busy)plan(now==='waiting'?2000:4000);
}
async function load(){
 clearTimeout(timer);
 try{show(await json('/api/v2/admin/system-update'));}
 catch(error){
  // The server is away while it is replaced; anything else means the page may not ask.
  if(busySince&&Date.now()-busySince<4*3600e3){show({supported:true,installed:true,status:{...last?.status,state:'switching'}});return;}
  section.classList.add('hidden');
 }
}
root.shnasSystemUpdate={load};
new MutationObserver(()=>{if(last)show(last);}).observe(document.documentElement,{attributes:true,attributeFilter:['lang']});
})(globalThis);
