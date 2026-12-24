/* r288: folders for Linux computers over NFS, on the admin page. NFS asks nobody to sign in, so the
   form names the computers, and sharing needs the administrator to prove who is asking. */
(root=>{'use strict';
/** What someone typed as addresses: separated by spaces, commas or lines. */
const split=text=>[...new Set(text.split(/[\s,;]+/).filter(Boolean))];
/** The command for each system. The port is given because this server needs no port mapper. */
function command(system,host,mount){
 const at=(host.includes(':')?`[${host}]`:host)+':'+mount;
 return system==='mac'?`sudo mount -t nfs -o vers=3,tcp,port=2049,mountport=2049,resvport,nolocks,locallocks,nfc '${at}' ~/nas`
  :`sudo mount -t nfs -o vers=3,tcp,port=2049,mountport=2049,nolock '${at}' /mnt/nas`;
}
/** The line for /etc/fstab. A space cannot be in a mount name, the server sees to that. */
const fstab=(host,mount)=>`${host.includes(':')?`[${host}]`:host}:${mount} /mnt/nas nfs vers=3,tcp,port=2049,mountport=2049,nolock,_netdev,nofail 0 0`;
/** What the section says. */
function view(d){
 if(d.installed===false)return'missing';
 if(!d.enabled)return'off';
 if(!d.running)return'notRunning';
 if(d.problem)return d.problem==='port-in-use'?'portInUse':'portUnavailable';
 if(!d.folders.some(folder=>folder.shared))return'nothing';
 return!d.listening?'starting':d.addresses.length?'on':'noAddress';
}
if(typeof module==='object'&&module.exports){module.exports={split,command,fstab,view};return}

const {L,element,row,guide}=root.shnasConnectKit,api='/api/v2/admin/nfs';
Object.assign(STRINGS.ko,{
 'error.invalid-nfs-client':'주소를 192.168.0.10 또는 192.168.0.0/24 형식으로 입력하세요. 집 안 네트워크와 VPN 주소만 쓸 수 있고, 32개까지 넣을 수 있습니다.',
 'error.invalid-nfs-share':'공유 폴더와 팀 폴더만 공유할 수 있습니다. 새로고침한 뒤 다시 시도하세요.',
});
Object.assign(STRINGS.en,{
 'error.invalid-nfs-client':'Enter addresses like 192.168.0.10 or 192.168.0.0/24. Only addresses of a home network or VPN work, 32 at most.',
 'error.invalid-nfs-share':'Only Shared and team folders can be shared. Refresh the page, then try again.',
});
const TEXT={
 missing:()=>L('이 기능은 아직 설치되지 않았습니다. 앱 센터에서 설치한 뒤 켤 수 있습니다.','This feature is not installed yet. Install it in the App Center, then turn it on here.'),
 off:()=>L('꺼져 있습니다. 켜도 아래에서 고른 폴더와 컴퓨터에만 열립니다.','It is off. Once on, only the folders and computers chosen below get in.'),
 notRunning:()=>L('NFS 서비스가 응답하지 않습니다. 켠 직후라면 잠시 뒤 새로고침하세요. 계속되면 서버에서 docker compose up -d를 실행하세요.','The NFS service is not answering. If it was just turned on, refresh in a moment. If it keeps happening, run docker compose up -d on the server.'),
 portInUse:()=>L('이 서버의 다른 프로그램이 NFS 포트(2049)를 쓰고 있어 열 수 없습니다. 서버의 nfs-kernel-server를 끄세요.','Another program on this server uses the NFS port (2049). Turn off nfs-kernel-server on the server.'),
 portUnavailable:()=>L('NFS 포트(2049)를 열 수 없습니다. 서버에서 docker logs shnas-nfs로 이유를 확인하세요.','The NFS port (2049) cannot be opened. Run docker logs shnas-nfs on the server to see why.'),
 nothing:()=>L('켜져 있지만 공유한 폴더가 없습니다. 폴더 옆의 "공유"를 누르세요.','It is on, but no folder is shared yet. Press "Share" next to a folder.'),
 starting:()=>L('여는 중입니다. 몇 초 뒤 연결할 수 있습니다.','Starting. Computers can connect in a few seconds.'),
 on:()=>L('켜져 있습니다. 바꾼 설정은 10초쯤 뒤에 적용됩니다.','It is on. Changes take about 10 seconds.'),
 noAddress:()=>L('이 서버에서 집 안 네트워크 주소를 찾지 못했습니다. 클라우드 서버라면 VPN(예: Tailscale)으로 연결하세요.','This server has no home network address. On a cloud server, connect through a VPN such as Tailscale.'),
};
// The common folder has a fixed name in the file system; people know it by another.
const called=folder=>folder.scope==='shared'?L('공유 파일','Shared files'):folder.name;
const rights=folder=>folder.write?L('읽기·쓰기','Read and write'):L('읽기 전용','Read only');
let last=null;

function button(text,action,primary=false){
 const node=element('button',{type:'button',textContent:text,className:primary?'lime':''});
 node.addEventListener('click',()=>{node.disabled=true;Promise.resolve(action()).catch(error=>{if(error.name!=='AbortError')toast(error.message,true)}).finally(()=>{node.disabled=false})});
 return node;
}
function draw(){
 if(!last)return;
 $('#nfsStatus').textContent=last.error||TEXT[view(last)]();
 $('#nfsActions').replaceChildren(...(last.error?[]:[last.installed===false?button(L('설치하러 가기','Go to install'),()=>root.shnasComponents.offer('nfs'),true):last.enabled?button(L('끄기','Turn off'),()=>turn(false)):button(L('켜기','Turn on'),()=>turn(true),true)]));
 $('#nfsList').replaceChildren(...(last.enabled&&!last.error&&last.installed!==false?last.folders:[]).map(folder=>{
  const about=!folder.shared?L('공유 안 함','Not shared'):!folder.available?L('폴더를 찾을 수 없습니다','The folder is missing'):[rights(folder),...folder.clients].join(' · ');
  return element('article',{className:'lifecycle-row'},element('div',{},element('b',{textContent:called(folder)}),element('small',{textContent:about})),
   ...(folder.shared&&last.addresses.length?[button(L('연결 방법','How to connect'),()=>how(folder))]:[]),
   button(folder.shared?L('설정','Settings'):L('공유','Share'),()=>edit(folder),!folder.shared));
 }));
}
async function load(){
 try{last=await json(api,{sessionGeneration})}catch(error){if(error.name==='AbortError')return;last={error:error.message}}
 draw();
}
/** The server opens its port and reads new settings within about ten seconds. */
async function settle(){for(let turn=0;turn<7&&['starting','notRunning'].includes(view(last));turn++){await new Promise(done=>setTimeout(done,2000));if(currentPage!=='admin')return;await load();if(last.error)return}}
async function turn(enabled){
 if(!enabled&&last.folders.some(folder=>folder.shared)&&!await confirmAction(L('NFS를 끌까요? 연결된 컴퓨터는 몇 초 안에 끊깁니다. 파일과 공유 설정은 그대로 있습니다.','Turn NFS off? Connected computers are cut off within seconds. Files and settings stay.')))return;
 await post('/api/v2/admin/features',{v:1,name:'nfs',enabled});
 await load();loadFeatures();
 if(enabled)await settle();
}
async function save(body,message){
 last=await post(api,body);draw();
 if($('#modal').open)$('#modal').close();
 toast(message);await settle();
}
function edit(folder,typed=null,problem=''){
 const now=typed||{clients:folder.clients,write:folder.shared?folder.write:true,any_port:folder.any_port};
 modal('<h2 id="modalTitle"></h2><p class="muted" id="nfsNote"></p><form class="form" id="nfsForm"><label><span></span><textarea name="clients" rows="3" required autofocus autocapitalize="none" autocomplete="off" spellcheck="false" placeholder="192.168.0.10"></textarea></label><p class="muted" id="nfsHint"></p><label class="check"><input name="write" type="checkbox"> <span></span></label><label class="check"><input name="any_port" type="checkbox"> <span></span></label><p class="error" role="alert"></p><div class="modal-actions"></div></form>');
 const form=$('#nfsForm'),[who,write,port]=form.querySelectorAll('label span'),actions=form.querySelector('.modal-actions');
 $('#modalTitle').textContent=L(`"${called(folder)}" NFS 공유`,`Share "${called(folder)}" over NFS`);
 $('#nfsNote').textContent=L('NFS에는 로그인이 없습니다. 아래 컴퓨터를 쓰는 사람은 누구나 이 폴더의 모든 파일을 열 수 있습니다.','NFS has no sign-in. Everybody who uses a computer named here can open every file in this folder.');
 who.textContent=L('컴퓨터 주소','Addresses of the computers');
 $('#nfsHint').textContent=L('한 줄에 하나씩 넣으세요. 192.168.0.0/24처럼 네트워크 전체도 됩니다. 주소가 바뀌지 않도록 공유기에서 고정하세요.','One per line. A whole network such as 192.168.0.0/24 works too. Give the computers fixed addresses in your router.');
 write.textContent=L('파일을 만들고 고칠 수 있음','May create and change files');
 port.textContent=L('일반 프로그램의 연결도 허용 (Kodi, VLC 같은 플레이어에 필요)','Allow ordinary programs too (needed by players such as Kodi and VLC)');
 form.clients.value=now.clients.join('\n');form.write.checked=now.write;form.any_port.checked=now.any_port;form.querySelector('.error').textContent=problem;
 actions.append(element('button',{type:'submit',className:'lime',textContent:folder.shared?L('저장','Save'):L('공유','Share')}));
 if(folder.shared)actions.append(button(L('공유 끝내기','Stop sharing'),()=>stop(folder)));
 form.addEventListener('submit',async event=>{
  event.preventDefault();
  const asked={clients:split(form.clients.value),write:form.write.checked,any_port:form.any_port.checked};
  try{
   const proof=await requestStepUp('nfs-share');
   await save({v:1,scope:folder.scope,...asked,step_up_token:proof},L('공유했습니다.','Shared.'));
  }catch(error){if(error.name!=='AbortError')edit(folder,asked,error.message)}
 });
}
async function stop(folder){
 if(!await confirmAction(L(`"${called(folder)}" NFS 공유를 끝낼까요? 연결된 컴퓨터는 몇 초 안에 끊깁니다. 파일은 그대로 있습니다.`,`Stop sharing "${called(folder)}" over NFS? Connected computers are cut off within seconds. Files stay.`)))return;
 await save({v:1,scope:folder.scope,remove:true},L('공유를 끝냈습니다.','No longer shared.'));
}
const STEPS={
 linux:()=>[L('NFS 도구를 설치합니다. Debian·Ubuntu는 sudo apt install nfs-common, Fedora는 sudo dnf install nfs-utils입니다.','Install the NFS tools: sudo apt install nfs-common on Debian and Ubuntu, sudo dnf install nfs-utils on Fedora.'),L('sudo mkdir -p /mnt/nas 로 빈 폴더를 만든 뒤 아래 명령을 실행합니다.','Make an empty folder with sudo mkdir -p /mnt/nas, then run the command below.'),L('컴퓨터를 켤 때마다 연결하려면 아래 줄을 /etc/fstab에 추가합니다.','To connect at every start, add the line below to /etc/fstab.')],
 mac:()=>[L('터미널에서 mkdir ~/nas 로 빈 폴더를 만든 뒤 아래 명령을 실행합니다.','In Terminal, make an empty folder with mkdir ~/nas, then run the command below.'),L('Mac만 쓴다면 설정의 네트워크 드라이브가 더 편합니다.','For a Mac alone, the network drive under Settings is easier.')],
 windows:()=>[L('Windows에서는 설정의 네트워크 드라이브를 쓰세요. 더 빠르고 사람마다 권한이 다릅니다.','On Windows, use the network drive under Settings. It is faster, and everybody has rights of their own.')],
 mobile:()=>[L('플레이어의 NFS 메뉴에 아래 서버와 경로를 넣습니다.','Enter the server and path below in the NFS menu of the player.'),L('이 폴더의 설정에서 "일반 프로그램의 연결도 허용"을 켜 두어야 합니다.','"Allow ordinary programs too" has to be on in the settings of this folder.')],
};
function how(folder){
 const here=root.location.hostname,rank=value=>value===here?0:value.includes(':')?3:value.startsWith('100.')?2:1;
 const host=[...last.addresses].sort((a,b)=>rank(a)-rank(b))[0];
 guide({title:L(`"${called(folder)}" 연결`,`Connect "${called(folder)}"`),
  note:L(`연결할 수 있는 컴퓨터: ${folder.clients.join(', ')}`,`Computers that may connect: ${folder.clients.join(', ')}`),
  reach:L('같은 집 네트워크나 VPN에서만 열립니다. 여기서 지운 파일은 그 폴더의 "#recycle"에 남습니다.','It opens only in the same home network or VPN. Files deleted there stay in "#recycle" of that folder.'),
  steps:system=>STEPS[system](),
  rows:system=>system==='windows'?[]:system==='mobile'?[row(L('서버','Server'),host),row(L('경로','Path'),folder.mount)]
   :[row(L('명령','Command'),command(system,host,folder.mount)),...(system==='linux'?[row('/etc/fstab',fstab(host,folder.mount))]:[])]});
}
new MutationObserver(draw).observe(document.documentElement,{attributes:true,attributeFilter:['lang']});
root.ShNASNfs=Object.freeze({load});
})(typeof window==='object'?window:globalThis);
