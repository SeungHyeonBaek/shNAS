/* SFTP: files over SSH for programs such as FileZilla, WinSCP, rclone and restic. Turn it on, get a
   password for it or let SSH keys in, and see how to connect. The password is made by the server and
   shown once. */
(function(root){
'use strict';
/** What to type for programs without windows. The password is put in by hand: what is copied from here
    ends up in the history of a shell. */
const command={
 rclone:(host,port,user,withKey)=>[`rclone config create nas sftp host=${host} port=${port} user=${user} ${withKey?'key_file=~/.ssh/id_ed25519 ':''}shell_type=none`,...(withKey?[]:['rclone config password nas pass PASSWORD']),'rclone copy ./photos nas:photos --progress'],
 rsync:(host,port,user,deletes)=>[`rsync -a -e 'ssh -p ${port}' ./photos/ ${user}@${host.includes(':')?`[${host}]`:host}::home/photos/`,...(deletes?[`rsync -a --delete -e 'ssh -p ${port}' ./photos/ ${user}@${host.includes(':')?`[${host}]`:host}::home/photos/`]:[])],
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
 if(!d.issued)return{text:'ready',actions:['issue','keys']};
 return{text:!d.listening?'starting':d.addresses.length?'issued':'noAddress',actions:['how','issue','keys','revoke']};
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
 ready:()=>L('연결용 비밀번호를 만들거나 SSH 키를 추가하면 바로 쓸 수 있습니다. 로그인 비밀번호와는 다른 것입니다.','Create a password for it or add an SSH key to start. The password is separate from your sign-in password.'),
 starting:()=>L('시작하는 중입니다. 몇 초 뒤에 연결할 수 있습니다.','Starting. You can connect in a few seconds.'),
 issued:d=>(d.password&&d.keys.length?L(`${day(d)}에 만든 비밀번호나 SSH 키 ${d.keys.length}개로 연결할 수 있습니다.`,`Connect with the password created on ${day(d)}, or with an SSH key (${d.keys.length} added).`):d.password?L(`${day(d)}에 만든 비밀번호로 연결할 수 있습니다.`,`Connect with the password created on ${day(d)}.`):L(`SSH 키 ${d.keys.length}개로만 연결할 수 있습니다.`,`Only SSH keys can connect (${d.keys.length} added).`))+(d.keep_deleted?'':' '+L('내 폴더에서 지운 파일은 바로 없어집니다.','Files deleted in your own folder are gone at once.')),
 noAddress:()=>L('이 서버에서 집 안 네트워크 주소를 찾지 못했습니다. 클라우드 서버라면 VPN(예: Tailscale)으로 연결하세요.','This server has no home network address. On a cloud server, connect through a VPN such as Tailscale.'),
};
const ACTIONS={
 add:{label:()=>L('설치하러 가기','Go to install'),primary:true,run:()=>root.shnasComponents.offer('sftp')},
 enable:{label:()=>L('켜기','Turn on'),primary:true,run:enable},
 issue:{label:d=>d.password?L('새 비밀번호','New password'):L('비밀번호 만들기','Create password'),primary:d=>!d.issued,run:ask},
 keys:{label:d=>d.keys.length?L(`SSH 키 ${d.keys.length}개`,`SSH keys (${d.keys.length})`):L('SSH 키','SSH keys'),run:()=>keys()},
 how:{label:()=>L('연결 방법','How to connect'),primary:true,run:d=>guide(d,'')},
 revoke:{label:()=>L('연결 끊기','Disconnect'),danger:true,run:revoke},
};
const folderName=folder=>({home:L('내 파일','My files'),shared:L('공유 폴더','Shared folder')})[folder.name]||folder.name;
const section=kit.section('sftp',{api:'/api/v2/me/sftp',view,text:TEXT,actions:ACTIONS,folderName,
 title:()=>L('SFTP','SFTP'),
 lead:()=>L('FileZilla, WinSCP, rclone, rsync 같은 프로그램과 백업 앱이 암호화된 연결로 파일을 주고받습니다.','Programs such as FileZilla, WinSCP, rclone and rsync, and backup apps, exchange files over an encrypted connection.')});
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
 page.querySelector('#sftpNote').textContent=section.last.keys.length?L('SSH 키로 연결하는 프로그램에도 아래의 선택이 적용됩니다. 쓰던 비밀번호가 있다면 이 계정의 연결은 모두 끊기고, 키로는 다시 연결할 수 있습니다.','The choice below also applies to programs that connect with an SSH key. If there is a password already, all connections of this account are cut off; those with a key can connect again.'):L('한 계정에는 비밀번호가 하나입니다. 새로 만들면 이전 것으로 연결된 곳은 끊깁니다.','An account has one password. A new one cuts off whatever used the old one.');
 page.querySelector('.sftp-choices').append(
  choice(true,L('내가 쓸 프로그램','Programs I use myself'),L('FileZilla, WinSCP, 휴대폰 앱. 지운 파일은 그 폴더의 "#recycle"에 남습니다.','FileZilla, WinSCP, phone apps. Deleted files stay in "#recycle" of that folder.')),
  choice(false,L('백업 프로그램','A backup program'),L('restic처럼 스스로 오래된 백업을 정리하는 프로그램. 내 파일에서 지운 것은 바로 없어져서 공간이 돌아옵니다.','Programs such as restic that tidy up old backups themselves. What they delete in your files is gone at once, which frees the space.')));
}
async function issue(keep){
 const proof=await requestStepUp('sftp-login');
 const before=section.last,made=await post('/api/v2/me/sftp',{step_up_token:proof,keep_deleted:keep});
 // The password is shown only now, also when the connection is lost for a moment.
 await section.refresh();guide(section.last.error?{...before,password:true}:section.last,made.password);await settled();
}
/** What is on the clipboard by mistake must not even leave this device. */
const isPrivate=text=>/PRIVATE KEY|^\s*PuTTY-User-Key-File/.test(text);
/** The keys that may sign in, and a place for one more. */
function keys(note=''){
 const d=section.last,page=root.document;
 if(d.error){page.querySelector('#modal').close();throw Error(d.error)}
 modal('<h2 id="modalTitle"></h2><p class="muted" id="sftpNote"></p><ul class="sftp-keys"></ul><form class="form" id="sftpKeyForm"></form><p class="error" id="sftpKeyError" role="alert"></p><div class="sftp-only"></div>');
 page.querySelector('#modalTitle').textContent=L('SSH 키','SSH keys');
 page.querySelector('#sftpNote').textContent=note||L('키가 있는 기기는 비밀번호 없이 연결합니다. 여기에는 공개 키만 넣습니다.','A device that has the key connects without a password. Only the public key goes here.');
 const problem=page.querySelector('#sftpKeyError'),attempt=async work=>{problem.textContent='';try{await work()}catch(error){if(error.name!=='AbortError'){if(problem.isConnected)problem.textContent=error.message;else toast(error.message,true)}}};
 const take=async(body,question)=>{if(!await confirmAction(question))return;await post('/api/v2/me/sftp',body);await section.refresh();keys()};
 page.querySelector('.sftp-keys').append(...d.keys.map(key=>{
  const gone=element('button',{type:'button',className:'danger',textContent:L('지우기','Remove')}),name=key.name||L('이름 없는 키','Unnamed key');
  gone.setAttribute('aria-label',`${name} ${L('지우기','remove')}`);
  gone.addEventListener('click',()=>attempt(()=>take({remove_key:key.sha256},L(`"${name}" 키를 지울까요? 이 계정으로 연결된 프로그램은 모두 끊기고, 남은 키나 비밀번호로 다시 연결합니다.`,`Remove the key "${name}"? All programs connected with this account are cut off and connect again with what is left.`))));
  return element('li',{},element('div',{},element('b',{textContent:name}),element('small',{textContent:`${key.type} · ${day(key)}`}),element('code',{textContent:`SHA256:${key.sha256}`})),gone);
 }));
 const form=page.querySelector('#sftpKeyForm'),text=element('textarea',{name:'key',rows:3,required:true,spellcheck:false,autocomplete:'off',placeholder:'ssh-ed25519 AAAA…'}),label=element('input',{name:'name',maxLength:64,autocomplete:'off',placeholder:L('예: 내 노트북','For example: my laptop')});
 const deleted=element('select',{name:'deleted'},element('option',{value:'keep',textContent:L('#recycle에 남기기 (내가 쓸 프로그램)','Stay in #recycle (programs I use)')}),element('option',{value:'gone',textContent:L('바로 없애기 (백업 프로그램)','Gone at once (a backup program)')}));
 form.append(element('label',{},L('공개 키','Public key'),text),element('small',{className:'muted',textContent:L('이름이 .pub으로 끝나는 파일의 내용 한 줄입니다. 키가 없다면 그 기기에서 ssh-keygen -t ed25519를 실행해 만드세요.','The one line in the file whose name ends with .pub. No key yet? Run ssh-keygen -t ed25519 on that device.')}),
  element('label',{},L('이름','Name'),label),...(d.issued?[]:[element('label',{},L('내 파일에서 지운 것은','What is deleted in my files'),deleted)]),element('button',{className:'lime',textContent:L('키 추가','Add key')}));
 form.addEventListener('submit',event=>{event.preventDefault();attempt(async()=>{
  if(isPrivate(text.value)){text.value='';throw Error(t('error.ssh-key-private'))}
  const body={key:text.value,name:label.value,keep_deleted:deleted.value==='keep'},first=!d.issued;
  body.step_up_token=await requestStepUp('sftp-login');
  try{await post('/api/v2/me/sftp',body)}catch(error){keys();page.querySelector('#sftpKeyError').textContent=error.message;page.querySelector('#sftpKeyForm [name=key]').value=body.key;page.querySelector('#sftpKeyForm [name=name]').value=body.name;const choice=page.querySelector('#sftpKeyForm [name=deleted]');if(choice)choice.value=body.keep_deleted?'keep':'gone';return}
  await section.refresh();keys(L('키를 추가했습니다. 이제 그 기기에서 연결할 수 있습니다.','Key added. That device can connect now.'));if(first)await settled();
 })});
 if(d.password&&d.keys.length){
  const only=element('button',{type:'button',textContent:L('비밀번호 없애고 키만 쓰기','Remove the password, use keys only')});
  only.addEventListener('click',()=>attempt(()=>take({remove_password:true},L('SFTP 비밀번호를 없앨까요? 이 계정으로 연결된 프로그램은 모두 끊기고, 키가 있는 프로그램만 다시 연결할 수 있습니다.','Remove the SFTP password? All programs connected with this account are cut off, and only those with a key can connect again.'))));
  page.querySelector('.sftp-only').append(only);
 }
}
async function revoke(){
 if(!await confirmAction(L('SFTP 비밀번호와 SSH 키를 모두 없앨까요? 연결된 프로그램은 몇 초 안에 끊깁니다. 파일은 그대로 있습니다.','Remove the SFTP password and all SSH keys? Connected programs are cut off within seconds. Your files stay.')))return;
 await post('/api/v2/me/sftp',{revoke:true});toast(L('연결을 끊었습니다.','Disconnected.'));await section.refresh();
}
const compare=()=>L('처음 연결할 때 서버 지문을 물으면 아래의 것과 같은지 봅니다.','When asked about the fingerprint of the server the first time, compare it with the one below.');
const byKey=d=>!d.password;
const STEPS={
 apps:d=>[L('FileZilla는 "사이트 관리자", WinSCP는 "새 사이트"를 열고 프로토콜을 SFTP로 고릅니다.','Open the Site Manager in FileZilla, or New Site in WinSCP, and choose SFTP as the protocol.'),byKey(d)?L('아래 주소, 포트, 사용자 이름을 넣고, 비밀번호 대신 키 파일을 고릅니다. FileZilla는 로그온 유형 "키 파일", WinSCP는 "고급 > SSH > 인증"에 있습니다.','Enter the address, port and user name below, and choose your key file instead of a password. In FileZilla it is the logon type "Key file", in WinSCP it is under Advanced > SSH > Authentication.'):L('아래 주소, 포트, 사용자 이름, 비밀번호를 넣습니다.','Enter the address, port, user name and password below.'),compare()],
 phone:()=>[L('SFTP를 지원하는 파일 앱이나 사진 백업 앱에서 새 연결을 만듭니다.','Add a connection in a file app or photo backup app that supports SFTP.'),L('아래 값을 넣습니다. 폴더를 묻는 앱에는 /home 아래의 폴더를 적습니다.','Enter the values below. Where the app asks for a folder, use one below /home.'),compare()],
 rclone:d=>[byKey(d)?L('아래 명령을 차례로 실행합니다. 키 파일이 다른 곳에 있다면 key_file을 바꿉니다. 암호가 걸린 키는 ssh-agent에 넣고 key_file 대신 key_use_agent=true를 씁니다.','Run the commands below in order. Change key_file if your key is elsewhere. Add a key with a passphrase to ssh-agent and use key_use_agent=true instead of key_file.'):L('아래 명령을 차례로 실행합니다. 두 번째 명령의 PASSWORD 자리에 연결용 비밀번호를 넣으면 rclone이 저장합니다.','Run the commands below in order. Put your password in place of PASSWORD in the second one; rclone saves it.'),L('"nas:" 뒤의 이름은 내 파일 안의 폴더입니다. 공유 폴더는 "nas:/shared"입니다.','The name after "nas:" is a folder in your files. The shared folder is "nas:/shared".')],
 restic:d=>[...(d.keep_deleted?[L(`지금 설정으로는 restic이 지운 오래된 백업이 "#recycle"에 남아 공간이 바로 돌아오지 않습니다. "${byKey(d)?'비밀번호 만들기':'새 비밀번호'}"에서 "백업 프로그램"을 고르세요. 다른 프로그램도 쓰고 있다면 백업용 계정을 따로 만드는 편이 좋습니다.`,`With the present setting, old backups that restic deletes stay in "#recycle" and the space does not come back at once. Choose "A backup program" under "${byKey(d)?'Create password':'New password'}". If you use other programs as well, an account of its own for backups is better.`)]:[]),L('먼저 옆의 rclone에서 "nas" 연결을 만듭니다. restic이 그 연결을 씁니다.','First set up the connection "nas" as shown under rclone. restic uses it.'),L('첫 명령은 백업 저장소를 만들고, 그다음부터는 두 번째 명령만 실행합니다.','The first command makes the place for backups; from then on only the second is needed.')],
 rsync:d=>[...(d.rsync==='kernel'?[L('이 서버의 리눅스가 오래되어 rsync를 쓸 수 없습니다. 6.2 이상이어야 합니다. 다른 프로그램은 그대로 됩니다.','The Linux of this server is too old for rsync; it needs 6.2 or later. Other programs work as they are.')]:[L('맨 위 폴더는 미리 있어야 합니다. 아래 명령을 쓰려면 내 파일에 "photos" 폴더를 먼저 만드세요.','The top folder must exist. For the command below, first make a folder "photos" in your files.'),L('사용자 이름과 주소 뒤에 쌍점을 두 개 쓰고 폴더를 적습니다. "home"은 내 파일, "shared"는 공유 폴더입니다.','Write two colons after the name and address, then the folder. "home" is your files, "shared" the shared folder.'),d.keep_deleted?L('지운 파일을 남기는 설정이라 --delete는 되지 않습니다. 쓰려면 "백업 프로그램"용으로 비밀번호를 새로 만드세요.','Deleted files are kept with the present setting, so --delete is refused. To use it, create a new password for "A backup program".'):L('두 번째 명령은 원본에서 지운 파일을 NAS에서도 바로 없앱니다.','The second command also removes from the NAS, for good, what you deleted at the source.')])],
};
function guide(d,password){
 const hosts=order(d.addresses,root.location.hostname),host=hosts[0]||'NAS',print=d.host_keys.map(key=>`${key.type} SHA256:${key.sha256}`);
 const lines=list=>list.map((text,index)=>row(L(`명령 ${index+1}`,`Command ${index+1}`),text));
 const secret=password?[row(L('비밀번호','Password'),password,true)]:[];
 kit.guide({
  title:password?L('비밀번호를 만들었습니다','Your password is ready'):L('SFTP 연결','Connect with SFTP'),
  note:byKey(d)&&!password?L('SSH 키를 추가한 기기에서 연결합니다.','Connect from a device whose SSH key you added.'):password?L('이 비밀번호는 지금만 볼 수 있습니다. 프로그램에 저장해 두세요.','This password is shown only now. Save it in your program.'):L('비밀번호를 잊었다면 새로 만드세요. 이전 것은 바로 쓸 수 없게 됩니다.','Forgot the password? Create a new one; the old one stops working at once.'),
  reach:hosts.length?L('같은 집 네트워크나 VPN에 연결된 기기에서만 열립니다. 다른 NAS가 이곳에 백업하게 하려면 그 NAS를 위한 계정을 따로 만드세요.','It opens only on devices in the same home network or VPN. To let another NAS back up here, make an account for it.'):TEXT.noAddress(),
  tabs:[['apps',L('PC 앱','Computer')],['phone',L('휴대폰','Phone')],['rclone','rclone'],['restic','restic'],...(d.rsync==='missing'?[]:[['rsync','rsync']])],
  steps:program=>STEPS[program](d),
  rows:program=>program==='rsync'?d.rsync==='kernel'?[]:[...secret,...lines(command.rsync(host,d.port,d.username,!d.keep_deleted))]:program==='rclone'?[...secret,...lines(command.rclone(host,d.port,d.username,byKey(d)&&!password))]:program==='restic'?[...secret,...lines(command.restic())]:
   [...secret,...(hosts.length?hosts.slice(0,3):[host]).map((host,index)=>row(index?L('다른 주소','Other address'):L('주소','Address'),host)),row(L('포트','Port'),String(d.port)),row(L('사용자 이름','User name'),d.username),
    ...print.map((text,index)=>row(index?L('다른 지문','Other fingerprint'):L('서버 지문','Fingerprint'),text))],
 });
}
root.shnasSftp=section;
})(typeof window==='object'?window:globalThis);
