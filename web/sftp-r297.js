/* SFTP: files over SSH for programs such as FileZilla, WinSCP, rclone and restic. Turn it on, get a
   password for it, and see how to connect. The password is made by the server and shown once. */
(function(root){
'use strict';
/** What to type for programs without windows. The password is put in by hand: what is copied from here
    ends up in the history of a shell. */
const command={
 rclone:(host,port,user)=>[`rclone config create nas sftp host=${host} port=${port} user=${user} shell_type=none`,'rclone config password nas pass PASSWORD','rclone copy ./photos nas:photos --progress'],
 restic:()=>['restic -r rclone:nas:restic init','restic -r rclone:nas:restic backup ./photos'],
};
/** What the section says and offers, from what the server reports. */
function view(d,admin){
 const back=d.issued?['revoke']:[];
 if(d.installed===false)return{text:admin?'missingAdmin':'off',actions:admin?['add']:[]};
 if(!d.enabled)return{text:admin?'offAdmin':'off',actions:admin?['enable']:[]};
 if(!d.usable)return{text:'name',actions:[]};
 if(!d.running)return{text:'notRunning',actions:back};
 if(d.problem)return{text:d.problem==='port-in-use'?'portInUse':'broken',actions:back};
 if(!d.issued)return{text:'ready',actions:['issue']};
 return{text:!d.listening?'starting':d.addresses.length?'issued':'noAddress',actions:['how','issue','revoke']};
}
if(typeof module==='object'&&module.exports){module.exports={command,view};return}

const kit=root.shnasConnectKit;if(!kit||!root.document.querySelector('#sftp'))return;
const {L,row,element}=kit,order=root.shnasNetworkDrive.order;
const day=d=>new Date(d.created*1000).toLocaleDateString(L('ko','en'));
const TEXT={
 off:()=>L('관리자가 SFTP를 켜면 여기서 연결할 수 있습니다.','You can connect here once an administrator turns SFTP on.'),
 offAdmin:()=>L('꺼져 있습니다. 켜면 집 안 네트워크와 VPN에서만 접속할 수 있고, 인터넷에는 열리지 않습니다.','It is off. Once on, it answers in your home network and VPN only, never on the internet.'),
 missingAdmin:()=>L('이 기능은 아직 설치되지 않았습니다. 앱 센터에서 설치한 뒤 켤 수 있습니다.','This feature is not installed yet. Install it in the App Center, then turn it on here.'),
 name:()=>L('"sshd"라는 이름의 계정은 SFTP를 쓸 수 없습니다. 다른 이름의 계정을 만들어 쓰세요.','An account named "sshd" cannot use SFTP. Use an account with another name.'),
 notRunning:()=>L('SFTP 서비스가 응답하지 않습니다. 켠 직후라면 잠시 뒤 새로고침하세요.','The SFTP service is not answering. If it was just turned on, refresh in a moment.'),
 portInUse:d=>L(`이 NAS의 다른 프로그램이 ${d.port}번 포트를 쓰고 있습니다. .env 파일의 NAS_SFTP_PORT에 1024 이상의 다른 번호를 넣고 설치 폴더에서 docker compose up -d를 실행하세요.`,`Another program on this NAS uses port ${d.port}. Set NAS_SFTP_PORT in the .env file to another number from 1024 up, then run docker compose up -d in the install folder.`),
 broken:()=>L('SFTP 서비스를 시작하지 못했습니다. 컨테이너 shnas-sftp의 기록에 이유가 있습니다.','The SFTP service could not start. The log of the container shnas-sftp says why.'),
 ready:()=>L('연결용 비밀번호를 만들면 바로 쓸 수 있습니다. 로그인 비밀번호와는 다른 것입니다.','Create a password for it to start. It is separate from your sign-in password.'),
 starting:()=>L('시작하는 중입니다. 몇 초 뒤에 연결할 수 있습니다.','Starting. You can connect in a few seconds.'),
 issued:d=>L(`${day(d)}에 만든 비밀번호로 연결할 수 있습니다.`,`Connect with the password created on ${day(d)}.`)+(d.keep_deleted?'':' '+L('내 폴더에서 지운 파일은 바로 없어집니다.','Files deleted in your own folder are gone at once.')),
 noAddress:()=>L('이 서버에서 집 안 네트워크 주소를 찾지 못했습니다. 클라우드 서버라면 VPN(예: Tailscale)으로 연결하세요.','This server has no home network address. On a cloud server, connect through a VPN such as Tailscale.'),
};
const ACTIONS={
 add:{label:()=>L('설치하러 가기','Go to install'),primary:true,run:()=>root.shnasComponents.offer('sftp')},
 enable:{label:()=>L('켜기','Turn on'),primary:true,run:enable},
 issue:{label:d=>d.issued?L('새 비밀번호','New password'):L('비밀번호 만들기','Create password'),primary:d=>!d.issued,run:ask},
 how:{label:()=>L('연결 방법','How to connect'),primary:true,run:d=>guide(d,'')},
 revoke:{label:()=>L('연결 끊기','Disconnect'),danger:true,run:revoke},
};
const folderName=folder=>({home:L('내 파일','My files'),shared:L('공유 폴더','Shared folder')})[folder.name]||folder.name;
const section=kit.section('sftp',{api:'/api/v2/me/sftp',view,text:TEXT,actions:ACTIONS,folderName,
 title:()=>L('SFTP','SFTP'),
 lead:()=>L('FileZilla, WinSCP, rclone 같은 프로그램과 백업 앱이 암호화된 연결로 파일을 주고받습니다.','Programs such as FileZilla, WinSCP and rclone, and backup apps, exchange files over an encrypted connection.')});
async function enable(){
 await post('/api/v2/admin/features',{name:'sftp',enabled:true});
 toast(L('SFTP를 켰습니다.','SFTP is on.'));await section.refresh();await settled();
}
/** The port opens within a few seconds. */
async function settled(){for(let turn=0;turn<6&&section.last?.issued&&!section.last.listening&&!section.last.problem;turn++){await new Promise(done=>setTimeout(done,2000));await section.refresh()}}
/** What the password is for decides one thing: whether deleted files are kept. */
async function ask(){
 const choice=(keep,name,about)=>{const node=element('button',{type:'button',className:'sftp-choice'},element('b',{textContent:name}),element('small',{textContent:about}));node.addEventListener('click',()=>issue(keep).catch(error=>{if(error.name!=='AbortError')toast(error.message,true)}));return node};
 modal('<h2 id="modalTitle"></h2><p class="muted" id="sftpNote"></p><div class="sftp-choices"></div>');
 const page=root.document;
 page.querySelector('#modalTitle').textContent=L('어디에 쓸 비밀번호인가요?','What is the password for?');
 page.querySelector('#sftpNote').textContent=L('한 계정에는 비밀번호가 하나입니다. 새로 만들면 이전 것으로 연결된 곳은 끊깁니다.','An account has one password. A new one cuts off whatever used the old one.');
 page.querySelector('.sftp-choices').append(
  choice(true,L('내가 쓸 프로그램','Programs I use myself'),L('FileZilla, WinSCP, 휴대폰 앱. 지운 파일은 그 폴더의 "#recycle"에 남습니다.','FileZilla, WinSCP, phone apps. Deleted files stay in "#recycle" of that folder.')),
  choice(false,L('백업 프로그램','A backup program'),L('restic처럼 스스로 오래된 백업을 정리하는 프로그램. 내 파일에서 지운 것은 바로 없어져서 공간이 돌아옵니다.','Programs such as restic that tidy up old backups themselves. What they delete in your files is gone at once, which frees the space.')));
}
async function issue(keep){
 const proof=await requestStepUp('sftp-login');
 const made=await post('/api/v2/me/sftp',{step_up_token:proof,keep_deleted:keep});
 await section.refresh();guide(section.last,made.password);await settled();
}
async function revoke(){
 if(!await confirmAction(L('SFTP 비밀번호를 없앨까요? 연결된 프로그램은 몇 초 안에 끊깁니다. 파일은 그대로 있습니다.','Remove the SFTP password? Connected programs are cut off within seconds. Your files stay.')))return;
 await post('/api/v2/me/sftp',{revoke:true});toast(L('연결을 끊었습니다.','Disconnected.'));await section.refresh();
}
const compare=()=>L('처음 연결할 때 서버 지문을 물으면 아래의 것과 같은지 봅니다.','When asked about the fingerprint of the server the first time, compare it with the one below.');
const STEPS={
 apps:()=>[L('FileZilla는 "사이트 관리자", WinSCP는 "새 사이트"를 열고 프로토콜을 SFTP로 고릅니다.','Open the Site Manager in FileZilla, or New Site in WinSCP, and choose SFTP as the protocol.'),L('아래 주소, 포트, 사용자 이름, 비밀번호를 넣습니다.','Enter the address, port, user name and password below.'),compare()],
 phone:()=>[L('SFTP를 지원하는 파일 앱이나 사진 백업 앱에서 새 연결을 만듭니다.','Add a connection in a file app or photo backup app that supports SFTP.'),L('아래 값을 넣습니다. 폴더를 묻는 앱에는 /home 아래의 폴더를 적습니다.','Enter the values below. Where the app asks for a folder, use one below /home.'),compare()],
 rclone:()=>[L('아래 명령을 차례로 실행합니다. 두 번째 명령의 PASSWORD 자리에 연결용 비밀번호를 넣으면 rclone이 저장합니다.','Run the commands below in order. Put your password in place of PASSWORD in the second one; rclone saves it.'),L('"nas:" 뒤의 이름은 내 파일 안의 폴더입니다. 공유 폴더는 "nas:/shared"입니다.','The name after "nas:" is a folder in your files. The shared folder is "nas:/shared".')],
 restic:d=>[...(d.keep_deleted?[L('지금 비밀번호로는 restic이 지운 오래된 백업이 "#recycle"에 남아 공간이 바로 돌아오지 않습니다. "새 비밀번호"에서 "백업 프로그램"을 고르세요. 다른 프로그램도 쓰고 있다면 백업용 계정을 따로 만드는 편이 좋습니다.','With the present password, old backups that restic deletes stay in "#recycle" and the space does not come back at once. Choose "A backup program" under "New password". If you use other programs as well, an account of its own for backups is better.')]:[]),L('먼저 옆의 rclone에서 "nas" 연결을 만듭니다. restic이 그 연결을 씁니다.','First set up the connection "nas" as shown under rclone. restic uses it.'),L('첫 명령은 백업 저장소를 만들고, 그다음부터는 두 번째 명령만 실행합니다.','The first command makes the place for backups; from then on only the second is needed.')],
};
function guide(d,password){
 const hosts=order(d.addresses,root.location.hostname),host=hosts[0]||'NAS',print=d.host_keys.map(key=>`${key.type} SHA256:${key.sha256}`);
 const lines=list=>list.map((text,index)=>row(L(`명령 ${index+1}`,`Command ${index+1}`),text));
 const secret=password?[row(L('비밀번호','Password'),password,true)]:[];
 kit.guide({
  title:password?L('비밀번호를 만들었습니다','Your password is ready'):L('SFTP 연결','Connect with SFTP'),
  note:password?L('이 비밀번호는 지금만 볼 수 있습니다. 프로그램에 저장해 두세요.','This password is shown only now. Save it in your program.'):L('비밀번호를 잊었다면 새로 만드세요. 이전 것은 바로 쓸 수 없게 됩니다.','Forgot the password? Create a new one; the old one stops working at once.'),
  reach:hosts.length?L('같은 집 네트워크나 VPN에 연결된 기기에서만 열립니다. 다른 NAS가 이곳에 백업하게 하려면 그 NAS를 위한 계정을 따로 만드세요.','It opens only on devices in the same home network or VPN. To let another NAS back up here, make an account for it.'):TEXT.noAddress(),
  tabs:[['apps',L('PC 앱','Computer')],['phone',L('휴대폰','Phone')],['rclone','rclone'],['restic','restic']],
  steps:program=>STEPS[program](d),
  rows:program=>program==='rclone'?[...secret,...lines(command.rclone(host,d.port,d.username))]:program==='restic'?[...secret,...lines(command.restic())]:
   [...secret,...(hosts.length?hosts.slice(0,3):[host]).map((host,index)=>row(index?L('다른 주소','Other address'):L('주소','Address'),host)),row(L('포트','Port'),String(d.port)),row(L('사용자 이름','User name'),d.username),
    ...print.map((text,index)=>row(index?L('다른 지문','Other fingerprint'):L('서버 지문','Fingerprint'),text))],
 });
}
root.shnasSftp=section;
})(typeof window==='object'?window:globalThis);
