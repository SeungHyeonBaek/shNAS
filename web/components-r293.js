/* Features of shNAS that are installed when someone wants them. The host's updater service does the
   work; this page shows what it reports and waits patiently while the server restarts. */
(function(root){
'use strict';
const PARTS={
 smb:{name:['네트워크 드라이브 (SMB)','Network drive (SMB)'],about:['Windows 탐색기와 Mac Finder에서 NAS를 내 컴퓨터 폴더처럼 엽니다.','Open the NAS in Windows Explorer and the Mac Finder like a folder of your own.'],opens:['settings','#networkDriveHeading']},
 nfs:{name:['NFS 공유','NFS sharing'],about:['리눅스 서버와 가상 머신이 공유 폴더를 바로 연결합니다.','Linux servers and virtual machines connect shared folders directly.'],opens:['admin','#nfsHeading']},
 sftp:{name:['SFTP','SFTP'],about:['FileZilla, WinSCP, rclone 같은 프로그램과 백업 앱이 암호화된 연결로 파일을 주고받습니다.','Programs such as FileZilla, WinSCP and rclone, and backup apps, exchange files over an encrypted connection.'],opens:['settings','#sftpHeading']},
 tv:{name:['TV로 보기 (DLNA)','Watch on a TV (DLNA)'],about:['집 안의 TV, 셋톱박스, 스피커가 고른 폴더의 사진, 동영상, 음악을 앱 없이 재생합니다.','TVs, set-top boxes and speakers at home play photos, videos and music from the folders you choose, without an app.'],opens:['admin','#tvHeading']},
 antivirus:{loses:['다시 설치할 때까지 새 파일을 검사하지 않고, 보낸 공유 링크와 게스트 업로드가 멈춥니다.','Until it is installed again, new files are not checked, and existing share links and guest uploads stop working.'],name:['백신 (ClamAV)','Virus scanner (ClamAV)'],about:['공유 링크와 Office 편집에 필요합니다. 검사하지 않은 파일은 밖으로 내보내지 않습니다.','Needed for share links and Office editing. Unscanned files are never handed out.']},
 documents:{name:['문서 미리보기와 본문 검색','Document previews and text search'],about:['Office와 한글 문서를 미리 보고, 문서와 스캔한 그림 속 글자를 찾습니다.','Preview Office and Hangul documents, and find words inside documents and scans.']},
 office:{name:['Office 편집 (OnlyOffice)','Office editing (OnlyOffice)'],about:['브라우저에서 Word, Excel, PowerPoint 문서를 함께 고칩니다. 백신도 같이 설치합니다.','Edit Word, Excel and PowerPoint files together in the browser. Brings the virus scanner along.']},
 pdf:{name:['PDF 도구 (Stirling-PDF)','PDF tools (Stirling-PDF)'],about:['PDF를 합치고, 나누고, 압축하고, 암호를 겁니다.','Merge, split, compress and protect PDF files.']},
};
const ERRORS={
 'no-space':['디스크 공간이 부족합니다. 공간을 비운 뒤 다시 시도하세요.','There is not enough free disk space. Make room, then try again.'],
 'no-memory':['메모리가 부족합니다. 쓰지 않는 기능을 제거한 뒤 다시 시도하세요.','There is not enough free memory. Remove a feature you do not use, then try again.'],
 needed:['다른 기능이 쓰고 있어 제거할 수 없습니다. 그 기능을 먼저 제거하세요.','Another feature needs it. Remove that one first.'],
 'build-failed':['설치 파일을 준비하지 못했습니다. 바뀐 것은 없습니다. NAS의 인터넷 연결을 확인하세요.','It could not be prepared, and nothing was changed. Check the internet connection of the NAS.'],
 'rolled-back':['설치한 뒤 서버가 제대로 켜지지 않아 이전 상태로 되돌렸습니다.','The server did not start properly with it, so everything is back as it was.'],
 'update-busy':['다른 설치나 업데이트가 진행 중입니다. 끝난 뒤 다시 시도하세요.','Another installation or update is running. Try again when it is done.'],
 'update-not-installed':['NAS의 설치 서비스가 없습니다. 아래 명령을 한 번 실행하세요.','The NAS has no installer service yet. Run the command below once.'],
 interrupted:['작업이 도중에 끊겼습니다. 다시 시도하세요.','The work was cut off. Try again.'],
 failed:['문제가 생겨 마치지 못했습니다.','Something went wrong.'],
};
const errorPair=code=>Object.hasOwn(ERRORS,code)?ERRORS[code]:ERRORS.failed;
/** An error is history once the feature is the way it was asked to be, by whichever way. */
function trouble(view){
 const {error,name,installed}=view.status||{};
 return error&&view.parts.find(part=>part.name===name)?.installed!==installed?error:null;
}
/** What is going on, from the server's answer alone. */
function phase(view){
 const state=view.status?.state;
 return state==='preparing'||state==='switching'?state:view.waiting?'waiting':'idle';
}
const amount=mb=>mb>=1000?`${(mb/1000).toFixed(mb%1000<50?0:1)}GB`:`${mb}MB`;
/** Everything this part brings that is not there yet, itself included. */
function added(parts,name){
 const found=[],look=name=>{const part=parts.find(part=>part.name===name);if(!part||part.installed||found.includes(part))return;part.needs.forEach(look);found.push(part);};
 look(name);return found;
}
if(typeof module==='object'&&module.exports){module.exports={PARTS,ERRORS,phase,trouble,errorPair,amount,added};return}

// Without the kit nothing can be drawn. Both are fetched again then (app-ui-r217.js).
if(!root.shnasConnectKit)return;
const api='/api/v2/admin/components',{L,element}=root.shnasConnectKit,say=pair=>L(...pair);
const section=element('section',{id:'components',className:'ac-parts',hidden:true});section.setAttribute('aria-labelledby','componentsHeading');
root.document.querySelector('#appCenterTabs').before(section);
let last=null,timer=0,busySince=0,asked=null;
const visible=()=>currentPage==='appcenter'&&!root.document.hidden;
function plan(ms){clearTimeout(timer);timer=setTimeout(()=>{if(currentPage!=='appcenter')return;visible()?void load():plan(ms);},ms);}
function button(text,kind,action){
 const node=element('button',{type:'button',textContent:text,className:kind});
 node.addEventListener('click',async()=>{node.disabled=true;try{await action();}catch(error){if(error.name!=='AbortError')toast(Object.hasOwn(ERRORS,error.code)?say(ERRORS[error.code]):error.message,true);}finally{node.disabled=false;}});
 return node;
}
async function change(part,installed){
 const all=installed?added(last.parts,part.name):[part],sum=key=>amount(all.reduce((total,part)=>total+part[key],0));
 const names=all.map(part=>say(PARTS[part.name].name)).join(', ');
 const question=installed
  ?L(`${names}을(를) 설치할까요? 메모리 약 ${sum('memory_mb')}, 디스크 약 ${sum('disk_mb')}를 씁니다. 준비하는 동안 NAS를 그대로 쓸 수 있고, 마지막에 몇 초 동안 접속이 끊깁니다.`,`Install ${names}? It uses about ${sum('memory_mb')} of memory and ${sum('disk_mb')} of disk space. You can keep using the NAS meanwhile; the connection drops for a few seconds at the end.`)
  :[...PARTS[part.name].loses?[say(PARTS[part.name].loses)]:[],L(`${names}을(를) 제거할까요? 저장한 파일과 설정은 그대로 있어 다시 설치하면 이어서 쓸 수 있습니다. 몇 초 동안 접속이 끊깁니다.`,`Remove ${names}? Stored files and settings stay, so you can install it again later. The connection drops for a few seconds.`)].reverse().join(' ');
 if(!await confirmAction(question))return;
 let view;
 try{view=await post(api,{v:1,name:part.name,installed});}catch(error){void load();throw error;}
 asked={name:part.name,installed};show(view);
}
/** While a request waits, the status still tells of the one before. */
function subject(view,now){return now==='waiting'?asked?.name:view.status?.name;}
function card(part,now){
 const info=PARTS[part.name],working=now!=='idle'&&subject(last,now)===part.name;
 const state=working?L('작업 중','Working'):part.installed?L('설치됨','Installed'):L('설치 안 됨','Not installed'),actions=[];
 if(part.installed&&info.opens)actions.push(button(L('설정 열기','Open settings'),'ac-secondary',()=>{setPage(info.opens[0]);root.shnasGoToSection?.(info.opens[1]);}));
 if(last.supported&&last.installer){
  const act=part.installed?button(L('제거','Remove'),'ac-quiet',()=>change(part,false)):button(L('설치','Install'),'ac-primary',()=>change(part,true));
  act.disabled=now!=='idle';actions.push(act);
 }
 const node=element('article',{className:'ac-card'},
  element('div',{className:'ac-card-top'},element('h3',{textContent:say(info.name)}),element('span',{className:'ac-state'+(part.installed&&!working?' ac-state-running':''),textContent:state})),
  element('p',{className:'ac-summary',textContent:say(info.about)}),
  element('p',{className:'ac-card-meta',textContent:[L(`메모리 약 ${amount(part.memory_mb)}`,`About ${amount(part.memory_mb)} of memory`),...part.disk_mb?[L(`디스크 약 ${amount(part.disk_mb)}`,`${amount(part.disk_mb)} of disk`)]:[]].join(' · ')}));
 node.dataset.part=part.name;node.tabIndex=-1;
 if(actions.length)node.append(element('footer',{className:'ac-card-actions'},...actions));
 return node;
}
const SAID={
 waiting:()=>L('시작하고 있습니다…','Starting…'),
 preparing:()=>L('필요한 파일을 준비하고 있습니다. 크기에 따라 몇 분에서 수십 분 걸립니다. 이 화면을 닫아도 계속됩니다.','Preparing what is needed. This takes a few minutes to half an hour, depending on the size, and goes on when you close this page.'),
 switching:()=>L('적용하고 있습니다. 잠깐 접속이 끊겼다가 자동으로 다시 연결됩니다.','Applying the change. The connection drops for a moment and comes back by itself.'),
};
function show(view){
 last=view;const now=phase(view),error=now==='idle'&&trouble(view);
 if(now==='idle'){
  if(asked&&!error&&view.status?.name===asked.name){toast(asked.installed?L('설치했습니다. 처음 켜질 때 몇 분 걸릴 수 있습니다.','Installed. Its first start can take a few minutes.'):L('제거했습니다.','Removed.'));}
  if(busySince)void refreshCapabilities();
  asked=null;busySince=0;
 }else busySince=busySince||Date.now();
 const doing=now==='idle'?view.status?.name:subject(view,now),about=PARTS[doing]?say(PARTS[doing].name)+': ':'',status=element('p',{id:'componentsStatus',className:error?'update-error':'muted',textContent:error?about+say(errorPair(error.code)):now==='idle'?'':about+SAID[now]()});
 status.setAttribute('role',error?'alert':'status');status.hidden=!status.textContent;
 const notes=[];
 if(now!=='idle'){const bar=element('div',{className:'update-progress'});bar.setAttribute('role','progressbar');bar.setAttribute('aria-labelledby','componentsStatus');notes.push(bar);}
 if(error?.detail)notes.push(element('details',{},element('summary',{textContent:L('자세한 기록','Details')}),element('pre',{textContent:error.detail})));
 if(!view.supported||!view.installer)notes.push(element('p',{className:'muted',textContent:L('여기서 버튼으로 설치하려면 NAS의 설치 폴더에서 한 번만 실행하세요.','To install features with a button here, run this once in the install folder of the NAS.')}),element('code',{className:'update-command',textContent:'sudo python3 scripts/install_host_services.py --only updater'}));
 const held=root.document.activeElement?.closest('#components [data-part]')?.dataset.part;
 section.replaceChildren(
  element('h2',{id:'componentsHeading',textContent:L('shNAS 기능','Features of shNAS')}),
  status,...notes,element('div',{className:'ac-grid'},...view.parts.filter(part=>PARTS[part.name]).map(part=>card(part,now))));
 section.hidden=false;if(held)find(held)?.focus({preventScroll:true});
 if(now!=='idle')plan(2500);
}
/** The page hides what the server cannot do; ask again after a change. */
async function refreshCapabilities(){try{const d=await json('/api/v2/me');pdfToolsInstalled=d.pdf_tools!==false;applyCapabilities(d.capabilities);}catch{/* the next page asks as well */}}
async function load(){
 clearTimeout(timer);
 if(me?.role!=='admin'){section.hidden=true;return;}
 try{const view=await json(api);if(currentPage==='appcenter')show(view);}
 catch(error){
  if(error.name==='AbortError')return;
  // The server is away while it restarts; anything else means there is nothing to show.
  if(last&&busySince&&Date.now()-busySince<3*3600e3){plan(2500);return;}
  // A new NAS asks its administrator for two-step sign-in first. An empty page would say nothing.
  section.replaceChildren(element('h2',{id:'componentsHeading',textContent:L('shNAS 기능','Features of shNAS')}),element('p',{className:'muted',textContent:error.message}));
  if(error.code==='admin-mfa-required')section.append(element('div',{},button(L('2단계 인증 설정하기','Set up two-step sign-in'),'ac-primary',()=>root.shnasGoToSection?.('#securityHeading'))));
  section.hidden=false;
 }
}
const find=name=>section.querySelector(`[data-part="${CSS.escape(name)}"]`);
/** Leads to one feature, from a place that needs it. */
async function offer(name){
 $('#modal').open&&$('#modal').close();setPage('appcenter');await load();
 const node=find(name)||section;section.tabIndex=-1;node.scrollIntoView({block:'center'});node.focus({preventScroll:true});
}
root.shnasComponents={load,offer};
new MutationObserver(()=>{if(last&&!section.hidden)show(last);}).observe(root.document.documentElement,{attributes:true,attributeFilter:['lang']});
})(typeof window==='object'?window:globalThis);
