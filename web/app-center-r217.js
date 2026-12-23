/* App Center: curated installs, explicit permission review, principal-fenced polling. */
(()=>{'use strict';
const $=s=>document.querySelector(s),page=$('#appcenterPage');if(!page)return;
const ko=()=>!document.documentElement.lang.startsWith('en'),tr=(a,b)=>ko()?a:b;
let data=null,sequence=0,controller=null,timer=0,filter='all',category='all',query='',dialog=null,mutation=false;
const icons={media:'♫',productivity:'✎',knowledge:'▤',sharing:'⇄',developer:'{ }',builtin:'▦'};
const names={all:['전체','All'],media:['미디어','Media'],productivity:['생산성','Productivity'],knowledge:['지식 관리','Knowledge'],sharing:['공유·동기화','Sharing'],developer:['개발 도구','Developer'],builtin:['기본 기능','Built-in']};
const states={available:['설치 가능','Available'],removed:['데이터 보존됨','Data retained'],running:['실행 중','Running'],stopped:['중지됨','Stopped'],error:['확인 필요','Needs attention'],installing:['설치 중','Installing'],starting:['시작 중','Starting'],stopping:['중지 중','Stopping'],updating:['업데이트 중','Updating'],removing:['삭제 중','Removing'],['backing-up']:['백업 중','Backing up']};
const actionNames={install:['설치','Install'],start:['시작','Start'],stop:['중지','Stop'],restart:['재시작','Restart'],update:['구성·업데이트','Configure / update'],backup:['데이터 백업','Back up data'],remove:['앱 삭제','Uninstall']};
const errors={
 'reauthentication-required':['로그인 상태를 다시 확인하세요.','Sign in again.'],'forbidden':['이 작업은 관리자만 실행할 수 있습니다.','Administrator access is required.'],
 'app-busy':['이 앱의 다른 작업이 진행 중입니다.','Another operation is running.'],'plan-changed':['설정이 변경됐습니다. 새로고침 후 다시 검토하세요.','The plan changed. Refresh and review again.'],
 'app-command-failed':['실행을 완료하지 못했습니다. 앱 상태와 실행 구성을 확인하세요.','The operation failed. Check the app state and recipe.'],
 'app-health-failed':['앱이 정상 응답하지 않아 시작을 중단했습니다. 데이터는 보존됩니다.','The app did not become ready. Data is retained.'],
 'insufficient-disk':['설치·백업에 필요한 디스크 여유 공간이 부족합니다.','Not enough free disk space.'],'insufficient-memory':['다른 앱을 중지한 뒤 다시 시도하세요. 메모리 여유가 부족합니다.','Stop another app to free memory.'],
 'image-pull-failed':['고정된 설치 이미지를 가져오지 못했습니다. 네트워크를 확인하세요.','Could not retrieve the pinned image.'],
 'gateway-not-configured':['외부 접속용 별도 도메인이 아직 연결되지 않았습니다. 접속 안내를 확인하세요.','A separate public app domain is not configured.'],
 'unsupported-platform':['이 서버에서 검증된 설치 패키지가 없습니다.','No verified package is available for this server.'],
 'service-restarted':['작업 중 서비스가 재시작되었습니다. 현재 상태를 확인하세요.','The service restarted during this operation.'],
 'not-managed-container':['동일 이름의 다른 컨테이너가 있어 변경하지 않았습니다.','A container owned by another service was not modified.'],
 'backup-too-large':['현재 앱 데이터 백업 한도(4 GiB 또는 10만 파일)를 넘었습니다.','App backup exceeds the 4 GiB / 100,000-file limit.'],
 'queue-full':['처리 대기 중인 작업이 많습니다. 잠시 후 다시 시도하세요.','The operation queue is full.'],
 'invalid-manifest':['명세의 필수 항목·버전·이미지 해시·실행 권한을 확인하세요.','Check required fields, version, image digest and permissions.'],'addon-conflict':['기본 앱과 같은 ID는 사용할 수 없습니다.','Choose an ID different from bundled apps.'],'version-not-newer':['기존보다 높은 1.2.3 형식의 버전이 필요합니다.','Use a higher version in 1.2.3 format.'],'addon-storage-changed':['업데이트에서 실행 사용자와 데이터 경로는 유지해야 합니다.','Keep the same runtime user and data paths.'],'addon-limit':['로컬 애드온은 최대 20개까지 등록할 수 있습니다.','Up to 20 local addons can be registered.'],
 'not-found':['앱 센터가 아직 설치되지 않았습니다. 서버에서 sudo python3 scripts/install_host_services.py --only app-center 를 실행하세요.','App Center is not installed yet. Run sudo python3 scripts/install_host_services.py --only app-center on the server.'],'service-unavailable':['앱 센터 서비스에 연결할 수 없습니다. 잠시 후 다시 시도하세요.','App Center is temporarily unavailable.'],'network-error':['서버에 연결하지 못했습니다. 네트워크를 확인하세요.','Could not reach the server.'],
 'csrf-invalid':['인증 정보가 바뀌었습니다. 화면을 새로고침하세요.','Refresh your session.'],
};
const translate=(table,key)=>table[key]?tr(...table[key]):key;
const failure=status=>status===404?'not-found':status>=500?'service-unavailable':'app-command-failed';
function el(tag,cls,text){const e=document.createElement(tag);if(cls)e.className=cls;if(text!==undefined)e.textContent=text;return e;}
function button(text,fn,cls=''){const b=el('button',cls,text);b.type='button';b.onclick=fn;return b;}
function capture(){return {account:me,generation:sessionGeneration};}
function current(c){return !!c.account&&me===c.account&&sessionGeneration===c.generation&&!me.guest;}
function visible(){return currentPage==='appcenter'&&!page.classList.contains('hidden')&&!document.hidden;}
function notice(message,error=false){const n=$('#appCenterStatus');n.textContent=message;n.classList.toggle('error',error);}
function describe(error){const code=error?.code||(error?.status?failure(error.status):error instanceof TypeError?'network-error':'app-command-failed');return errors[code]?translate(errors,code):tr(...errors['app-command-failed']);}
async function api(tail,body,c,signal){
 if(!current(c))throw new DOMException('Session changed','AbortError');
 const options={credentials:'same-origin',cache:'no-store',redirect:'error',signal,headers:{'Accept':'application/json'}};
 const instance=typeof clientInstanceId==='function'?clientInstanceId():'';if(instance)options.headers['X-NAS-Client-Instance']=instance;
 if(body){options.method='POST';options.headers['Content-Type']='application/json';options.headers['X-CSRF-Token']=csrf;options.body=JSON.stringify(body);}
 const r=await fetch('/api/v2/app-center/'+tail,options);const value=await r.json().catch(()=>null);if(!current(c))throw new DOMException('Session changed','AbortError');
 if(!r.ok||!value)throw Object.assign(Error(value?.error?.code||failure(r.status)),{code:value?.error?.code||(r.ok?'service-unavailable':failure(r.status)),status:r.status});return value;
}
function schedule(){clearTimeout(timer);if(visible())timer=setTimeout(()=>load(false),data?.jobs?.some(j=>['running','queued'].includes(j.state))?1800:12000);}
async function load(manual=true){
 if(!me||me.guest)return;controller?.abort();controller=new AbortController();const c=capture(),seq=++sequence;
 if(manual)notice(tr('앱 목록을 확인하고 있습니다.','Loading apps…'));
 try{
  const value=await api('catalog',null,c,controller.signal);if(seq!==sequence)return;
  if(value?.v!==1||!Array.isArray(value.apps)||value.apps.length>100||!Array.isArray(value.jobs))throw Error('app-command-failed');
  data=value;notice('');render();
 }catch(e){if(e.name!=='AbortError'&&seq===sequence)notice(describe(e),true);}
 finally{if(seq===sequence)schedule();}
}
function reset(){sequence++;controller?.abort();controller=null;clearTimeout(timer);data=null;closeDialog();mutation=false;query='';filter='all';category='all';$('#appCenterSearch').value='';$('#appCenterGrid').replaceChildren();$('#appCenterJobs').replaceChildren();notice('');}
function closeDialog(){if(dialog){const d=dialog;dialog=null;for(const input of d.querySelectorAll('input[readonly]'))input.value='';d.close();d.remove();}}
function modal(title){
 closeDialog();const d=el('dialog','ac-dialog'),head=el('header','ac-dialog-head'),h=el('h2','',title),close=button('×',closeDialog,'ac-close');close.setAttribute('aria-label',tr('닫기','Close'));h.id='appCenterDialogTitle';d.setAttribute('aria-labelledby',h.id);head.append(h,close);d.append(head);const body=el('div','ac-dialog-body');d.append(body);document.body.append(d);dialog=d;
 d.addEventListener('cancel',()=>{dialog=null;d.remove();});d.addEventListener('click',e=>{if(e.target===d){const r=d.getBoundingClientRect();if(e.clientX<r.left||e.clientX>r.right||e.clientY<r.top||e.clientY>r.bottom)closeDialog();}});d.showModal();return {d,body};
}
function labelled(label,value){const div=el('div','ac-fact'),key=el('dt','',label),val=el('dd','',value);div.append(key,val);return div;}
function checkbox(text,checked){const label=el('label','ac-permission'),input=document.createElement('input');input.type='checkbox';input.checked=checked;label.append(input,el('span','',text));return {label,input};}
function downloadManifest(value){const blob=new Blob([JSON.stringify(value,null,2)+'\n'],{type:'application/json'}),url=URL.createObjectURL(blob),a=el('a');a.href=url;a.download=value.id+'-'+value.version+'.shnas.json';a.click();setTimeout(()=>URL.revokeObjectURL(url),1000);}
async function importAddon(){
 if(!data?.can_manage||mutation)return;
 const c=capture(),{d,body}=modal(tr('로컬 애드온 가져오기','Import a local addon'));
 body.append(el('p','ac-note',tr('이 NAS에만 등록합니다. 새 버전도 같은 ID의 명세를 가져오세요. 등록 후 설치·업데이트를 별도로 확인합니다.','Register on this NAS only. Import the same ID with a newer version to update. Installation requires a separate review.')));
 const tools=el('div','ac-detail-actions'),file=el('input');file.type='file';file.accept='.json,application/json';file.id='addonFile';const label=el('label','ac-help',tr('명세 파일 (.shnas.json)','Manifest file (.shnas.json)'));label.htmlFor=file.id;
 const source=el('textarea','ac-manifest');source.id='addonSource';source.rows=8;source.maxLength=24576;source.spellcheck=false;const sourceLabel=el('label','ac-help',tr('또는 JSON 명세 붙여넣기','Or paste the JSON manifest'));sourceLabel.htmlFor=source.id;
 const status=el('p','ac-error');status.id='addonError';status.setAttribute('role','alert');status.tabIndex=-1;source.setAttribute('aria-describedby',status.id);file.setAttribute('aria-describedby',status.id);
 const preview=el('div','ac-addon-preview'),actions=el('footer','ac-dialog-actions'),next=button(tr('명세 검토','Review manifest'),null,'ac-primary');let plan=null,seq=0;
 const invalidate=()=>{seq++;plan=null;preview.replaceChildren();status.textContent='';source.removeAttribute('aria-invalid');next.textContent=tr('명세 검토','Review manifest');};source.oninput=invalidate;
 const error=e=>{status.textContent=describe(e);source.setAttribute('aria-invalid','true');status.focus();};
 file.onchange=async()=>{invalidate();const own=seq,f=file.files[0];if(!f)return;if(f.size>24576){error(Error('invalid-manifest'));return;}try{const text=await f.text();if(dialog===d&&current(c)&&seq===own){source.value=text;source.focus();}}catch{error(Error('invalid-manifest'));}};
 tools.append(button(tr('예제 명세 다운로드','Download example'),async()=>{try{const v=await api('addons/template',null,c);if(dialog===d)downloadManifest(v);}catch(e){if(dialog===d)error(e);}}));
 body.append(tools,label,file,sourceLabel,source,status,preview);actions.append(button(tr('취소','Cancel'),closeDialog),next);body.append(actions);
 next.onclick=async()=>{
  if(mutation)return;const own=seq;next.disabled=true;
  try{
   if(!plan){let m;try{m=JSON.parse(source.value);}catch{throw Error('invalid-manifest');}const v=await api('addons/preview',{v:1,manifest:m},c);if(dialog!==d||seq!==own)return;plan=v;
    const facts=el('dl','ac-facts');facts.append(labelled(tr('애드온','Addon'),v.manifest.name),labelled(tr('버전','Version'),(v.previous_version?v.previous_version+' → ':'')+v.manifest.version),labelled(tr('메모리 · CPU','Memory · CPU'),v.manifest.memory_mb+' MiB · '+v.manifest.cpu),labelled(tr('데이터 경로','Data paths'),Object.values(v.manifest.volumes).join(', ')||tr('없음','None')));preview.append(facts,permissions(v.permissions),el('code','ac-path',v.manifest.image),el('p','ac-help',tr('변경 항목: ','Changed fields: ')+v.changes.join(', ')),el('p','ac-note',v.manifest.release_notes),el('p','ac-warning',tr('사용자 제작 애드온입니다. 명세 검증은 앱의 안전성 보증이 아닙니다. 관리자·호스트 파일 접근은 차단하고 인터넷은 기본 차단합니다.','User-authored addon. Manifest validation does not certify its code. Root and host-file access are blocked; internet is off by default.')));next.textContent=tr('이 NAS에 등록','Register on this NAS');preview.scrollIntoView({block:'nearest'});
   }else{mutation=true;await api('addons/register',{v:1,manifest:plan.manifest,expected_plan:plan.plan_id},c);if(dialog===d&&current(c)){closeDialog();await load(false);notice(tr('등록했습니다. 애드온 카드에서 설치 또는 업데이트를 진행하세요.','Registered. Use the addon card to install or update.'));}}
  }catch(e){if(dialog===d&&current(c))error(e);}finally{mutation=false;if(dialog===d)next.disabled=false;}
 };source.focus();
}
function permissions(p){
 const list=el('ul','ac-perms');list.setAttribute('aria-label',tr('부여 권한','Granted permissions'));if(!p)return list;
 const row=(level,title,detail)=>{const li=el('li','ac-perm');li.dataset.level=level;li.append(el('span','ac-perm-dot'),el('strong','',title),el('span','ac-perm-detail',detail));list.append(li);};
 row(p.network==='internet'?'warn':'ok',tr('네트워크','Network'),p.network==='internet'?tr('인터넷 허용 · 내부망(LAN) 차단','Internet allowed · LAN blocked'):tr('외부 통신 없음','No outbound network'));
 row('ok',tr('노출','Exposure'),tr('호스트 포트 없음 · 인증 게이트웨이로만 접속','No host ports · gateway only'));
 row(p.volumes.length?'info':'ok',tr('데이터','Data'),p.volumes.length?p.volumes.map(v=>v.path+' (rw)').join(', ')+tr(' · 앱 전용',' · app-private'):tr('저장 공간 없음','No storage'));
 if(p.library)row('info',tr('미디어','Media'),p.library.path+tr(' (읽기 전용)',' (read-only)'));
 row(p.rootfs==='readonly'?'ok':'warn',tr('실행 환경','Runtime'),(p.rootfs==='readonly'?tr('읽기 전용 루트','Read-only root'):tr('쓰기 가능 루트','Writable root'))+tr(' · 커널 권한 0개 · 사용자 ',' · 0 capabilities · user ')+p.user);
 row('ok',tr('호스트','Host'),tr('Docker 제어·홈·보안 폴더 접근 없음','No Docker, home or Vault access'));
 if(p.env_count||p.generated_secret)row('info',tr('설정값','Settings'),tr('환경 변수 ','Env vars ')+p.env_count+(p.generated_secret?tr(' · 초기 비밀번호 자동 생성',' · generated initial password'):''));
 return list;
}
async function review(app,action){
 if(mutation||!data?.can_manage)return;const c=capture(),{d,body}=modal(app.name+' · '+translate(actionNames,action));
 body.append(el('p','ac-note',action==='remove'?tr('앱 실행 환경만 삭제합니다. 데이터·설정·라이브러리는 보존되며 재설치할 수 있습니다.','Only the app runtime is removed. Data and libraries are retained.'):app.setup||''));
 const options={internet:!!app.options?.internet,library:!!app.options?.library};
 const internet=checkbox(tr('앱의 인터넷 접속 허용','Allow app internet access'),options.internet),library=checkbox(tr('앱 전용 미디어 폴더를 읽기 전용으로 연결','Connect the app media folder read-only'),options.library);
 if(['install','update'].includes(action)){
  body.append(internet.label,el('p','ac-help',app.internet_reason||''));
  if(app.supports_library)body.append(library.label,el('code','ac-path',app.library_path));
  body.append(el('p','ac-help',tr('개인 홈·보안 폴더·다른 앱 데이터·Docker 제어 권한은 제공하지 않습니다.','No home folders, Vault keys, other app data or Docker control access are granted.')));
 }
 const facts=el('dl','ac-facts');facts.append(labelled(tr('메모리 상한','Memory limit'),app.memory_mb+' MiB'),labelled('CPU',String(app.cpu)),labelled(tr('서버 구조','Architecture'),data.architecture));body.append(facts);
 if(action==='update')body.append(el('p','ac-help',tr('검토한 버전의 고정 이미지로 업데이트합니다. 새 애드온 버전은 명세를 가져온 뒤 선택할 수 있습니다.','Updates use the reviewed pinned catalogue, not an unchecked latest tag.')), el('p','ac-warning',tr('기존 앱을 중지하고 데이터를 백업한 뒤 적용합니다. 새 버전의 데이터 변경은 자동 되돌리기를 보장하지 않습니다.','The app stops and its data is backed up first. Automatic data rollback is not guaranteed.')));
 if(!data.access.configured&&action==='install')body.append(el('p','ac-warning',tr('앱 도메인을 설정하기 전에는 NAS 기기 안에서만 열립니다. 설치한 뒤 접속 안내에서 방법을 볼 수 있습니다.','Until an app domain is set up, the app opens only on the NAS itself. Access shows how after installing.')));
 const status=el('p','ac-error');status.setAttribute('role','status');body.append(status);const footer=el('footer','ac-dialog-actions'),cancel=button(tr('취소','Cancel'),closeDialog),next=button(tr('설치 계획 확인','Review plan'),null,'ac-primary');footer.append(cancel,next);body.append(footer);
 let plan=null,phase=0,reviewSequence=0,requestId=crypto.randomUUID();
 function invalidate(){reviewSequence++;requestId=crypto.randomUUID();phase=0;plan=null;next.textContent=tr('변경 계획 확인','Review plan');status.textContent='';}
 internet.input.onchange=library.input.onchange=invalidate;
 next.onclick=async()=>{
  if(!current(c)||dialog!==d)return;next.disabled=true;cancel.disabled=true;
  try{
   const opts=['install','update'].includes(action)?{internet:internet.input.checked,library:app.supports_library&&library.input.checked}:options;
   if(phase===0){
    const review=reviewSequence;
    plan=await api('plan',{v:1,id:app.id,action,options:opts},c);
    if(dialog!==d||!current(c)||review!==reviewSequence){plan=null;return;}if(!/^[0-9a-f]{64}$/.test(plan.plan_id))throw Error('app-command-failed');
    facts.append(labelled(tr('고정 이미지','Pinned image'),String(plan.image)),labelled(tr('앱 삭제 시','On uninstall'),tr('데이터 보존','Keep data')));if(['install','update'].includes(action))facts.after(permissions(plan.permissions));
    phase=1;next.textContent=translate(actionNames,action)+tr(' 확인',' — confirm');status.textContent=tr('위 권한과 자원 사용량을 검토한 뒤 확인하세요.','Confirm the permissions and resource limits above.');
   }else{
    mutation=true;const job=await api('execute',{v:1,id:app.id,action,options:plan.options,expected_plan:plan.plan_id,request_id:requestId},c);
    if(dialog===d)closeDialog();if(current(c)){notice(tr('작업을 시작했습니다. 진행 상태는 작업 목록에 표시됩니다.','Operation queued. Progress appears below.'));await load(false);}
   }
  }catch(e){if(dialog===d&&current(c))status.textContent=describe(e);}
  finally{mutation=false;next.disabled=false;cancel.disabled=false;}
 };
 cancel.focus();
}
function dnsHelp(){
 const box=el('div','ac-warning');
 box.append(el('p','',tr('이 이름을 아직 찾을 수 없습니다. 도메인을 관리하는 곳에서 아래 DNS 레코드를 NAS와 같은 주소로 추가하세요.','This name cannot be found yet. Where you manage your domain, add this DNS record with the same address as the NAS.')),el('code','ac-path','*.'+data.access.public_base));
 return box;
}
function access(app){
 const {body}=modal(app.name+' · '+tr('접속 안내','Access')),open=data.access.configured;
 if(open){
  body.append(el('p','ac-help',tr('앱 주소','App address')),el('code','ac-path','https://'+app.id+'.'+data.access.public_base));
  if(data.access.resolves===false)body.append(dnsHelp());
  body.append(el('p','ac-note',tr('앱 센터의 열기를 누르면 관리자 확인 후 이 주소로 이동합니다. 주소를 직접 입력하면 열리지 않습니다. 앱 자체 계정은 앱 안에서 따로 설정합니다.','Open in the App Center checks that you are an administrator and continues to this address. Typing the address does not open the app. The app keeps its own accounts.')));
 }else{
  body.append(el('p','ac-note',tr('이 앱은 지금 NAS 기기 안에서만 열립니다. 어디서나 열려면 앱 전용 도메인을 한 번 설정하세요.','This app currently opens only on the NAS itself. Set up an app domain once to open apps from anywhere.')));
  const named=location.protocol==='https:'&&/\.[a-z]/i.test(location.hostname),domain='apps.'+(named?location.hostname:tr('<NAS 주소>','<NAS address>')),steps=el('ol','ac-steps');
  const step=(text,code)=>{const li=el('li','',text);li.append(el('code','ac-path',code));steps.append(li);};
  step(tr('도메인을 관리하는 곳에서 이 DNS 레코드를 NAS와 같은 주소로 추가합니다.','Where you manage your domain, add this DNS record with the same address as the NAS.'),'*.'+domain);
  step(tr('NAS 설치 폴더의 .env 파일에 이 줄을 적고, COMPOSE_FILE 줄 끝에는 :compose.apps.yaml을 붙입니다.','In .env in the NAS install folder, set this line and add :compose.apps.yaml to the end of the COMPOSE_FILE line.'),'NAS_APP_DOMAIN='+domain);
  step(tr('설치 폴더에서 실행합니다.','Run these in the install folder.'),'sudo python3 scripts/install_host_services.py --only app-center\ndocker compose up -d');
  body.append(steps,el('p','ac-help',tr('인증서는 앱을 처음 열 때 자동으로 발급됩니다. 프록시를 직접 운영한다면 설치 문서의 앱 센터 항목을 보세요.','The certificate is issued automatically when an app is first opened. If you run your own proxy, see the App Center page of the documentation.')));
  if(app.local_port)body.append(el('p','ac-help',tr('설정하기 전에 잠깐 열어 보려면 내 PC에서 아래 명령을 실행하고 http://127.0.0.1:','To try the app before that, run this on your PC and open http://127.0.0.1:')+app.local_port+tr(' 을 엽니다. 계정은 NAS 기기의 계정입니다.','. Use an account of the NAS machine.')),el('code','ac-path','ssh -N -L '+app.local_port+':127.0.0.1:'+app.local_port+' <'+tr('계정','account')+'>@'+location.hostname));
 }
 body.append(el('p','ac-note',app.setup||''));
 if(app.library_path)body.append(el('p','ac-help',tr('허용한 경우 연결되는 미디어 폴더','Media folder when permission is granted')),el('code','ac-path',app.library_path));
 const url=app.docs||app.homepage;
 try{const u=new URL(url);if(u.protocol==='https:'){const a=el('a','ac-doc-link',tr('공식 설치·사용 문서 ↗','Official documentation ↗'));a.href=u.href;a.target='_blank';a.rel='noopener noreferrer';body.append(a);}}catch{}
}
async function launch(app){
 if(!data.access.configured){access(app);return;}
 // The mobile app has a single window and hands other addresses to the browser.
 const c=capture(),phone=!!window.ShNASAndroid,win=phone?null:window.open('about:blank','_blank');
 if(win)win.opener=null;
 try{
  const value=await api('launch',{v:1,id:app.id},c),u=new URL(value.url);
  if(u.protocol!=='https:'||u.hostname!==app.id+'.'+data.access.public_base||u.pathname!=='/_shnas_launch')throw Error('app-command-failed');
  if(!current(c)){win?.close();return;}if(win)win.location.replace(u.href);else if(phone)location.href=u.href;else{const {body}=modal(tr('앱 열기','Launch'));const a=el('a','ac-doc-link',tr('새 창에서 열기','Open in a new window'));a.href=u.href;a.target='_blank';a.rel='noopener noreferrer';body.append(a);}
 }catch(e){win?.close();if(current(c))notice(describe(e),true);}
}
async function credentials(app){
 const c=capture(),{d,body}=modal(app.name+' · '+tr('초기 로그인 정보','Initial login'));
 body.append(el('p','ac-note',tr('첫 로그인 후 앱 안에서 비밀번호를 변경하세요. 이 정보는 카탈로그나 로그에 저장하지 않습니다.','Change this password in the app after signing in.')));
 const user=el('p','', 'admin'),input=document.createElement('input');input.type='password';input.readOnly=true;input.autocomplete='off';input.setAttribute('aria-label',tr('초기 비밀번호','Initial password'));body.append(user,input);
 const show=button(tr('비밀번호 확인','Reveal password'),async()=>{show.disabled=true;try{const v=await api('credentials',{v:1,id:app.id},c);if(dialog===d&&current(c)){input.value=v.password;input.type='text';setTimeout(()=>{input.value='';input.type='password';},15000);}}catch(e){if(dialog===d)body.append(el('p','ac-error',describe(e)));}finally{show.disabled=false;}});body.append(show);
}
const builtin=[
 ['photos','사진·영상','Photos & video','media','갤러리, 전체화면 재생, 자막과 이어보기','Gallery, full-screen playback, subtitles and resume','files'],
 ['files','파일 보관함','File Station','sharing','폴더·태그·검색·공유·휴지통과 전송','Folders, search, sharing, trash and transfers','files'],
 ['calendar','캘린더','Calendar','productivity','일정, 반복 일정과 CalDAV 연동','Events, recurrence and CalDAV','calendar'],
 ['contacts','주소록','Contacts','productivity','연락처와 CardDAV 동기화','Contacts and CardDAV sync','contacts'],
 ['documents','문서 편집','Document editors','productivity','Office·HWP·텍스트 편집과 미리보기','Office, HWP and text editing','files'],
 ['vault','보안 폴더','Private Vault','sharing','클라이언트 암호화와 잠금 관리','Client-side encryption and locking','files'],
 ['backup','백업·복원','Backup & restore','sharing','백업 일정과 복원 검증 관리','Scheduled backups and restore verification','admin'],
 ['security','계정 보안','Account security','productivity','패스키·다중 인증·장치와 세션','Passkeys, MFA, devices and sessions','settings'],
];
function builtinCard(app){const [id,kr,en,cat,desc,enDesc,target]=app;const card=el('article','ac-card'),top=el('div','ac-card-top'),icon=el('span','ac-icon ac-'+cat,icons[cat]);top.append(icon,el('span','ac-state',tr('내장','Built-in')));card.append(top,el('h3','',tr(kr,en)),el('p','ac-summary',tr(desc,enDesc)));const footer=el('footer','ac-card-actions');const allowed=(target!=='admin'||me?.role==='admin')&&(id!=='calendar'||capabilities.calendar)&&(id!=='contacts'||capabilities.contacts);
 const open=button(tr('열기','Open'),()=>{setPage(target);if(id==='photos'&&capabilities.media){path='';if(vaultKey)lockVault(false);galleryLibrary=me.id+'\u0000'+scope;syncRoute(true);if(!gallery)$('#galleryToggle')?.click();else void loadFiles();}},'ac-secondary');open.disabled=!allowed;footer.append(open);card.append(footer);return card;}
function card(app){
 const article=el('article','ac-card');article.dataset.appId=app.id;const top=el('div','ac-card-top');top.append(el('span','ac-icon ac-'+app.category,icons[app.category]||'▦'),el('span','ac-state ac-state-'+app.state,translate(states,app.state)));article.append(top,el('h3','',app.name),el('p','ac-summary',app.summary||''));
 const facts=el('p','ac-card-meta',app.memory_mb+' MiB · '+(app.version||app.upstream_version||'').slice(0,32)+' · '+(app.validation==='runtime-tested'?tr('실행 검증','Runtime tested'):app.source==='local-addon'?tr('로컬 애드온','Local addon'):tr('호환성 확인 중','Compatibility review')));article.append(facts);
 if(app.error)article.append(el('p','ac-error',describe({code:app.error})));
 const controls=el('footer','ac-card-actions'),busy=['installing','starting','stopping','updating','removing','backing-up'].includes(app.state);
 if(data.can_manage&&app.installed&&app.state==='running')controls.append(button(data.access.configured?tr('열기 ↗','Open ↗'):tr('접속 안내','Access'),()=>launch(app),'ac-primary'));
 if(data.can_manage&&app.update_available)controls.append(button(tr('새 버전 업데이트','Update available'),()=>review(app,'update'),'ac-secondary'));
 if(data.can_manage){
  const action=!app.installed?'install':app.state==='running'?'stop':'start';const b=button(translate(actionNames,action),()=>review(app,action),!app.installed?'ac-primary':'ac-secondary');b.disabled=busy||(!app.installed&&!app.available);controls.append(b);
 }
 const more=button(tr('상세','Details'),()=>details(app),'ac-quiet');controls.append(more);article.append(controls);return article;
}
function details(app){
 const {body}=modal(app.name);body.append(el('p','ac-note',app.summary||''),el('p','ac-help',app.setup||''));const facts=el('dl','ac-facts');facts.append(labelled(tr('실행 상태','State'),translate(states,app.state)),labelled(tr('응답 상태','Health'),app.health||'—'),labelled(tr('메모리 상한','Memory limit'),app.memory_mb+' MiB'),labelled(tr('파일시스템','Root filesystem'),app.readonly?tr('읽기 전용','Read-only'):tr('앱 실행 공간만 쓰기 가능','Writable app layer')));body.append(facts);
 if(app.image_digest)body.append(el('code','ac-path',app.publisher_image+'@'+app.image_digest));
 if(app.source==='local-addon'&&data.can_manage){body.append(el('p','ac-note',app.release_notes||''),button(tr('명세 내보내기','Export manifest'),async()=>{try{downloadManifest(await api('addons/'+app.id,null,capture()));}catch(e){notice(describe(e),true);}}));}
 if(app.backup)body.append(el('p','ac-help',tr('최근 앱 데이터 백업: ','Latest app data backup: ')+app.backup));
 if(data.can_manage&&app.installed){const tools=el('div','ac-detail-actions');for(const a of ['restart','backup','update','remove'])tools.append(button(translate(actionNames,a),()=>review(app,a),a==='remove'?'ac-danger':'ac-secondary'));body.append(tools);if(app.has_initial_password)body.append(button(tr('초기 로그인 정보','Initial login'),()=>credentials(app)));}
 body.append(button(tr('접속·사용 안내','Access & setup'),()=>access(app),'ac-doc-link'));
}
function render(){
 if(!data)return;$('#appCenterImport').hidden=!data.can_manage;$('#appCenterCount').textContent=tr(data.apps.length+'개 설치 패키지 · '+data.apps.filter(a=>a.installed).length+'개 설치됨',data.apps.length+' packages · '+data.apps.filter(a=>a.installed).length+' installed');
 const banner=$('#appCenterAccess');banner.replaceChildren(el('strong','',data.access.configured?data.can_manage&&data.access.resolves===false?tr('앱을 열려면 DNS 레코드가 하나 더 필요합니다','One more DNS record is needed to open apps'):tr('어디서나 앱 열기 켜짐','Apps open from anywhere'):tr('앱이 NAS 안에서만 열림','Apps open only on the NAS')),el('p','',data.access.configured?tr('앱마다 https://앱이름.','Each app opens at https://<app>.')+data.access.public_base+tr(' 주소로 열립니다.','.'):tr('설치와 백업은 바로 쓸 수 있습니다. 어디서나 열려면 앱 도메인을 한 번 설정하세요. 설치한 앱의 접속 안내에 방법이 있습니다.','Installing and backup work now. To open apps from anywhere, set up an app domain once; Access on an installed app shows how.')));
 if(data.can_manage&&data.access.configured&&data.access.resolves===false)banner.append(dnsHelp());
 if(!data.can_manage)banner.append(el('p','',tr('앱 설치와 관리에는 관리자 권한이 필요합니다.','Administrator access is required to manage apps.')));
 const grid=$('#appCenterGrid');grid.replaceChildren();const match=(name,desc,cat)=> (category==='all'||category===cat)&&(name+' '+desc).toLocaleLowerCase().includes(query.toLocaleLowerCase());
 if(filter==='builtin')for(const app of builtin){if(match(app[1]+app[2],app[4]+app[5],app[3]))grid.append(builtinCard(app));}
 else for(const app of data.apps){if(filter==='installed'&&!app.installed||filter==='updates'&&!app.update_available)continue;if(match(app.name,app.summary||'',app.category))grid.append(card(app));}
 if(!grid.childElementCount)grid.append(el('p','ac-empty',tr('조건에 맞는 앱이 없습니다.','No matching apps.')));
 const jobs=$('#appCenterJobs');jobs.replaceChildren();if(data.jobs.length){jobs.append(el('h2','',tr('최근 작업','Recent activity')));const labels={waiting:['대기','Queued'],download:['이미지 다운로드','Downloading image'],create:['실행 공간 생성','Creating runtime'],starting:['앱 시작','Starting'],['health-check']:['응답 확인','Checking readiness'],backup:['데이터 백업','Backing up'],stopping:['중지','Stopping'],removing:['앱 삭제','Removing'],complete:['완료','Complete'],failed:['실패','Failed']};for(const job of data.jobs.slice(0,8)){const row=el('article','ac-job');row.append(el('b','',(data.apps.find(a=>a.id===job.app_id)?.name||job.app_id)+' · '+translate(actionNames,job.action)),el('span','',translate(labels,job.stage)),el('small','',job.error?describe({code:job.error}):new Date(job.updated*1000).toLocaleTimeString()));jobs.append(row);}}
 $('#appCenterHeading').textContent=tr('필요한 기능을, 내 NAS에.','Your NAS. Your apps.');$('#appCenterSubtitle').textContent=tr('기본 패키지와 나만의 애드온. 권한을 확인하고 이 NAS에 설치하세요.','Bundled packages and your own addons. Review permissions and install on this NAS.');
}
function setup(){
 const actions=el('div','ac-detail-actions'),refresh=$('#appCenterRefresh'),add=button(tr('애드온 가져오기','Import addon'),importAddon,'ac-primary');add.id='appCenterImport';add.hidden=true;refresh.before(actions);actions.append(add,refresh);
 const tabs=$('#appCenterTabs');for(const [id,kr,en] of [['all','둘러보기','Discover'],['installed','설치됨','Installed'],['updates','업데이트','Updates'],['builtin','기본 기능','Built-in']]){const b=button(tr(kr,en),()=>{filter=id;tabs.querySelectorAll('button').forEach(e=>e.setAttribute('aria-pressed',String(e===b)));render();},'ac-tab');b.dataset.filter=id;b.setAttribute('aria-pressed',String(id===filter));tabs.append(b);}
 const categories=$('#appCenterCategories');for(const id of Object.keys(names).filter(x=>x!=='builtin')){const b=button(translate(names,id),()=>{category=id;categories.querySelectorAll('button').forEach(e=>e.setAttribute('aria-pressed',String(e===b)));render();},'ac-chip');b.dataset.category=id;b.setAttribute('aria-pressed',String(id===category));categories.append(b);}
 $('#appCenterSearch').oninput=e=>{query=e.target.value.slice(0,100);render();};$('#appCenterRefresh').onclick=()=>load();
 document.addEventListener('visibilitychange',()=>{if(document.hidden){clearTimeout(timer);closeDialog();}else if(visible())load(false);});window.addEventListener('pagehide',reset);
}
const priorBack=window.shnasHandleMediaBack;window.shnasHandleMediaBack=()=>{if(dialog){closeDialog();return true;}return typeof priorBack==='function'?priorBack():false;};
setup();window.ShNASAppCenter={load,reset,leave(){clearTimeout(timer);controller?.abort();closeDialog();},render};if(visible()&&me&&!me.guest)void load(false);
})();
