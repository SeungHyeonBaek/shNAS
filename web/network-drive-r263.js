/* Network drive (SMB): turn it on, get a password for this, and see how to connect.
   The password is made by the server and shown once. */
(function(root){
'use strict';
const SYSTEMS=['windows','mac','linux','mobile'];
/** Where the folder is, written the way each system wants it. */
function address(system,host,share){
 if(host.includes(':'))host=system==='windows'?host.replace(/:/g,'-')+'.ipv6-literal.net':`[${host}]`;
 return system==='windows'?`\\\\${host}\\${share}`:`smb://${host}/${encodeURIComponent(share)}`;
}
function guess(agent){return /android|iphone|ipad/i.test(agent)?'mobile':/windows/i.test(agent)?'windows':/mac os/i.test(agent)?'mac':/linux|cros/i.test(agent)?'linux':'windows'}
/** Which address to show first: that of the page when it is one of them, else IPv4 in the home network before a VPN. */
function order(addresses,here){
 const rank=value=>value===here?0:value.includes(':')?3:value.startsWith('100.')?2:1;
 return [...addresses].sort((a,b)=>rank(a)-rank(b));
}
/** What the section says and offers, from what the server reports. */
function view(d,admin){
 if(!d.enabled)return{text:admin?'offAdmin':'off',actions:admin?['enable']:[]};
 if(!d.running)return{text:'notRunning',actions:d.issued?['revoke']:[]};
 if(!d.issued)return{text:'ready',actions:['issue']};
 return{text:d.addresses.length?'issued':'noAddress',actions:['how','issue','revoke']};
}
if(typeof module==='object'&&module.exports){module.exports={address,guess,order,view,SYSTEMS};return}

const page=root.document,$=selector=>page.querySelector(selector);
const section=$('#networkDrive');if(!section)return;
const L=(ko,en)=>page.documentElement.lang.startsWith('ko')?ko:en;
const TEXT={
 off:()=>L('관리자가 네트워크 드라이브를 켜면 여기서 연결할 수 있습니다.','You can connect here once an administrator turns the network drive on.'),
 offAdmin:()=>L('꺼져 있습니다. 켜면 집 안 네트워크와 VPN에서만 접속할 수 있고, 인터넷에는 열리지 않습니다.','It is off. Once on, it answers in your home network and VPN only, never on the internet.'),
 notRunning:()=>L('네트워크 드라이브 서비스가 응답하지 않습니다. 켠 직후라면 잠시 뒤 새로고침하세요.','The network drive service is not answering. If it was just turned on, refresh in a moment.'),
 ready:()=>L('연결용 비밀번호를 만들면 바로 쓸 수 있습니다. 로그인 비밀번호와는 다른 것입니다.','Create a password for it to start. It is separate from your sign-in password.'),
 issued:d=>L(`${new Date(d.created*1000).toLocaleDateString('ko')}에 만든 비밀번호로 연결할 수 있습니다.`,`Connect with the password created on ${new Date(d.created*1000).toLocaleDateString('en')}.`),
 noAddress:()=>L('이 서버에서 집 안 네트워크 주소를 찾지 못했습니다. 클라우드 서버라면 VPN(예: Tailscale)으로 연결하세요.','This server has no home network address. On a cloud server, connect through a VPN such as Tailscale.'),
};
const ACTIONS={
 enable:{label:()=>L('켜기','Turn on'),primary:true,run:enable},
 issue:{label:d=>d.issued?L('새 비밀번호','New password'):L('비밀번호 만들기','Create password'),primary:d=>!d.issued,run:issue},
 how:{label:()=>L('연결 방법','How to connect'),primary:true,run:d=>guide(d,'')},
 revoke:{label:()=>L('연결 끊기','Disconnect'),danger:true,run:revoke},
};
let last=null;
function element(tag,properties={},...children){const node=Object.assign(page.createElement(tag),properties);node.append(...children);return node}
function draw(){
 $('#networkDriveHeading').textContent=L('네트워크 드라이브','Network drive');
 $('#networkDriveLead').textContent=L('Windows 탐색기나 Mac Finder에서 이 NAS의 폴더를 내 컴퓨터 폴더처럼 엽니다.','Open the folders of this NAS in Windows Explorer or the Mac Finder like your own.');
 const status=$('#networkDriveStatus'),actions=$('#networkDriveActions'),folders=$('#networkDriveFolders');
 actions.replaceChildren();folders.replaceChildren();
 if(!last){status.textContent=L('상태를 불러오는 중입니다.','Loading.');return}
 if(last.error){status.textContent=last.error;return}
 const shown=view(last,me?.role==='admin');
 status.textContent=TEXT[shown.text](last);
 for(const name of shown.actions){
  const action=ACTIONS[name],button=element('button',{type:'button',textContent:action.label(last)});
  if(typeof action.primary==='function'?action.primary(last):action.primary)button.className='lime';
  if(action.danger)button.className='danger';
  button.addEventListener('click',async()=>{button.disabled=true;try{await action.run(last)}catch(error){if(error.name!=='AbortError')toast(error.message,true)}finally{button.disabled=false}});
  actions.append(button);
 }
 if(last.enabled&&last.issued)for(const folder of last.folders)folders.append(element('li',{},element('b',{textContent:folder.name}),element('small',{textContent:folder.write?L('읽기·쓰기','Read and write'):L('읽기 전용','Read only')})));
}
async function refresh(){try{last=await json('/api/v2/me/network-drive')}catch(error){last={error:error.message}}draw()}
async function enable(){
 await post('/api/v2/admin/features',{name:'network_drive',enabled:true});
 toast(L('네트워크 드라이브를 켰습니다.','The network drive is on.'));
 await refresh();
 // The service opens its port within a few seconds.
 for(let turn=0;turn<6&&!last.addresses?.length;turn++){await new Promise(done=>setTimeout(done,2000));await refresh()}
}
async function issue(){
 const proof=await requestStepUp('network-drive-password');
 const made=await post('/api/v2/me/network-drive',{step_up_token:proof});
 await refresh();guide(last,made.password);
}
async function revoke(){
 if(!await confirmAction(L('네트워크 드라이브 비밀번호를 없앨까요? 연결된 컴퓨터는 몇 초 안에 끊깁니다. 파일은 그대로 있습니다.','Remove the network drive password? Connected computers are cut off within seconds. Your files stay.')))return;
 await post('/api/v2/me/network-drive',{revoke:true});toast(L('연결을 끊었습니다.','Disconnected.'));await refresh();
}
const STEPS={
 windows:()=>[L('파일 탐색기를 열고 위쪽 주소창에 아래 주소를 붙여 넣습니다.','Open File Explorer and paste the address below into the address bar.'),L('사용자 이름과 비밀번호를 넣고 "내 자격 증명 기억"을 켭니다.','Enter the user name and password and tick "Remember my credentials".'),L('폴더를 오른쪽 클릭해 "네트워크 드라이브 연결"을 고르면 드라이브 문자로 계속 쓸 수 있습니다.','Right-click a folder and choose "Map network drive" to keep it as a drive letter.')],
 mac:()=>[L('Finder에서 ⌘K를 누르고 아래 주소를 붙여 넣습니다.','Press ⌘K in the Finder and paste the address below.'),L('"등록된 사용자"를 고르고 사용자 이름과 비밀번호를 넣습니다.','Choose "Registered User" and enter the user name and password.')],
 linux:()=>[L('파일 관리자의 주소창이나 "서버에 연결"에 아래 주소를 넣습니다.','Enter the address below in the location bar or "Connect to server" of your file manager.'),L('사용자 이름과 비밀번호를 넣습니다. 도메인은 그대로 둡니다.','Enter the user name and password. Leave the domain as it is.')],
 mobile:()=>[L('iPhone·iPad: "파일" 앱 → … → "서버에 연결"에 아래 주소를 넣습니다.','iPhone and iPad: Files app → … → "Connect to Server" and enter the address below.'),L('Android·TV: SMB를 지원하는 파일 앱이나 플레이어에서 서버 주소, 사용자 이름, 비밀번호를 넣습니다.','Android and TV: enter the server, user name and password in a file app or player that supports SMB.')],
};
const NAMES={windows:()=>'Windows',mac:()=>'Mac',linux:()=>'Linux',mobile:()=>L('휴대폰·TV','Phone, TV')};
function guide(d,password){
 const hosts=order(d.addresses,root.location.hostname),folder=d.folders.find(row=>row.name===d.username)||d.folders.find(row=>row.write)||d.folders[0];
 let system=guess(root.navigator.userAgent);
 modal(`<h2 id="modalTitle"></h2><p class="muted" id="driveNote"></p><div class="choice drive-systems" role="group"></div><ol class="drive-steps"></ol><div class="drive-values"></div><p class="muted" id="driveReach"></p>`);
 const body=$('#modalBody');
 $('#modalTitle').textContent=password?L('비밀번호를 만들었습니다','Your password is ready'):L('네트워크 드라이브 연결','Connect the network drive');
 $('#driveNote').textContent=password?L('이 비밀번호는 지금만 볼 수 있습니다. 컴퓨터에 저장해 두면 다시 입력할 일이 없습니다. 이전 비밀번호로 연결된 곳은 끊깁니다.','This password is shown only now. Let your computer remember it. Whatever used an earlier password is cut off.'):L('비밀번호를 잊었다면 새로 만드세요. 이전 것은 바로 쓸 수 없게 됩니다.','Forgot the password? Create a new one; the old one stops working at once.');
 $('#driveReach').textContent=hosts.length?L('같은 집 네트워크나 VPN에 연결된 기기에서만 열립니다. 네트워크 드라이브에서 지운 파일은 그 폴더의 "#recycle"에 남습니다.','It opens only on devices in the same home network or VPN. Files deleted there stay in "#recycle" of that folder.'):TEXT.noAddress();
 const value=(label,text,secret)=>{
  const copy=element('button',{type:'button',textContent:L('복사','Copy')});copy.setAttribute('aria-label',`${label} ${L('복사','copy')}`);
  copy.addEventListener('click',async()=>{try{await root.navigator.clipboard.writeText(text);toast(L('복사했습니다.','Copied.'))}catch{const range=page.createRange();range.selectNodeContents(code);const chosen=root.getSelection();chosen.removeAllRanges();chosen.addRange(range)}});
  const code=element('code',{textContent:text,className:secret?'drive-secret':''});
  return element('div',{className:'drive-value'},element('span',{textContent:label}),code,copy);
 };
 const show=()=>{
  body.querySelector('.drive-systems').replaceChildren(...SYSTEMS.map(name=>{const tab=element('button',{type:'button',textContent:NAMES[name]()});tab.setAttribute('aria-pressed',String(name===system));tab.classList.toggle('active',name===system);tab.addEventListener('click',()=>{system=name;show();body.querySelector('.drive-systems [aria-pressed="true"]').focus()});return tab}));
  body.querySelector('.drive-steps').replaceChildren(...STEPS[system]().map(text=>element('li',{textContent:text})));
  body.querySelector('.drive-values').replaceChildren(
   ...hosts.slice(0,3).map((host,index)=>value(index?L('다른 주소','Other address'):L('주소','Address'),address(system,host,folder?.name||''))),
   value(L('사용자 이름','User name'),d.username),...(password?[value(L('비밀번호','Password'),password,true)]:[]));
 };
 show();
}
new MutationObserver(draw).observe(page.documentElement,{attributes:true,attributeFilter:['lang']});
root.shnasNetworkDrive={refresh};
draw();
})(typeof window==='object'?window:globalThis);
