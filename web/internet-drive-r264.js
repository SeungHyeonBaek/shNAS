/* Internet drive (WebDAV): the same files from anywhere, with a password of its own. */
(function(root){
'use strict';
/** Where a folder is, written the way each system wants it. */
function address(system,origin,path){
 const url=new URL(path,origin).href;
 return system==='linux'?url.replace(/^https:/,'davs:'):url;
}
/** What the section says and offers, from what the server reports. */
function view(d,admin,secure){
 if(!d.enabled)return{text:admin?'offAdmin':'off',actions:admin?['enable']:[]};
 if(!secure)return{text:'plain',actions:d.issued?['revoke']:[]};
 if(!d.issued)return{text:d.account_password?'either':'needed',actions:d.account_password?['how','issue']:['issue']};
 return{text:'issued',actions:['how','issue','revoke']};
}
if(typeof module==='object'&&module.exports){module.exports={address,view};return}

const kit=root.shnasConnectKit;if(!kit||!root.document.querySelector('#internetDrive'))return;
const {L,row}=kit;
const TEXT={
 off:()=>L('관리자가 WebDAV를 켜면 여기서 연결할 수 있습니다.','You can connect here once an administrator turns WebDAV on.'),
 offAdmin:()=>L('꺼져 있습니다. 켜면 이 사이트 주소로 어디서나 연결할 수 있습니다.','It is off. Once on, it answers anywhere at the address of this site.'),
 plain:()=>L('HTTPS 주소로 접속했을 때만 쓸 수 있습니다. 비밀번호가 암호화되지 않은 채 오가지 않게 하기 위해서입니다.','It works only at an HTTPS address, so that passwords never travel unencrypted.'),
 either:()=>L('로그인 비밀번호로도 연결됩니다. 앱에는 따로 만든 비밀번호를 넣는 편이 안전합니다.','Your sign-in password works too. A separate password is safer to hand to an app.'),
 needed:()=>L('2단계 인증을 쓰는 계정은 로그인 비밀번호로 연결되지 않습니다. 연결용 비밀번호를 만드세요.','With two-step sign-in, your sign-in password does not open it. Create a password for connecting.'),
 issued:d=>L(`${new Date(d.created*1000).toLocaleDateString('ko')}에 만든 비밀번호로 연결할 수 있습니다.`,`Connect with the password created on ${new Date(d.created*1000).toLocaleDateString('en')}.`),
};
const ACTIONS={
 enable:{label:()=>L('켜기','Turn on'),primary:true,run:enable},
 how:{label:()=>L('연결 방법','How to connect'),primary:d=>d.issued,run:d=>guide(d,'')},
 issue:{label:d=>d.issued?L('새 비밀번호','New password'):L('비밀번호 만들기','Create password'),primary:d=>!d.issued,run:issue},
 revoke:{label:()=>L('비밀번호 없애기','Remove password'),danger:true,run:revoke},
};
const folderName=folder=>folder.path==='/dav/home/'?L('내 파일','My files'):folder.path==='/dav/shared/'?L('공유 폴더','Shared folder'):folder.name;
const secure=()=>root.location.protocol==='https:';
const drive=kit.section('internetDrive',{api:'/api/v2/me/dav-password',view:(d,admin)=>view(d,admin,secure()),text:TEXT,actions:ACTIONS,folderName,
 title:()=>L('인터넷 드라이브 (WebDAV)','Internet drive (WebDAV)'),
 lead:()=>L('집 밖에서도 앱이나 컴퓨터로 이 NAS의 폴더를 엽니다. 캘린더와 연락처 앱에도 같은 비밀번호를 씁니다.','Open the folders of this NAS from anywhere with an app or a computer. Calendar and contact apps use the same password.')});
async function enable(){await post('/api/v2/admin/features',{name:'webdav',enabled:true});toast(L('WebDAV를 켰습니다.','WebDAV is on.'));await drive.refresh()}
async function issue(){
 const proof=await requestStepUp('dav-password');
 const made=await post('/api/v2/me/dav-password',{step_up_token:proof});
 await drive.refresh();guide(drive.last,made.password);
}
async function revoke(){
 if(!await confirmAction(L('이 비밀번호를 없앨까요? 이 비밀번호를 쓰는 앱은 더 이상 연결되지 않습니다. 파일은 그대로 있습니다.','Remove this password? Apps that use it can no longer connect. Your files stay.')))return;
 await post('/api/v2/me/dav-password',{revoke:true});toast(L('비밀번호를 없앴습니다.','Password removed.'));await drive.refresh();
}
const STEPS={
 windows:()=>[L('파일 탐색기에서 "내 PC"를 오른쪽 클릭하고 "네트워크 드라이브 연결"을 고릅니다.','In File Explorer, right-click "This PC" and choose "Map network drive".'),L('"폴더"에 아래 주소를 넣고 "다른 자격 증명을 사용하여 연결"을 켭니다.','Enter the address below as the folder and tick "Connect using different credentials".'),L('Windows 자체 기능은 50MB보다 큰 파일을 내려받지 못합니다. 큰 파일은 WebDAV를 지원하는 앱으로 옮기세요.','Windows itself cannot download files over 50 MB this way. Use an app that supports WebDAV for large files.')],
 mac:()=>[L('Finder에서 ⌘K를 누르고 아래 주소를 붙여 넣습니다.','Press ⌘K in the Finder and paste the address below.'),L('"등록된 사용자"를 고르고 사용자 이름과 비밀번호를 넣습니다.','Choose "Registered User" and enter the user name and password.')],
 linux:()=>[L('파일 관리자의 "서버에 연결"에 아래 주소를 넣습니다.','Enter the address below under "Connect to server" in your file manager.'),L('사용자 이름과 비밀번호를 넣습니다.','Enter the user name and password.')],
 mobile:()=>[L('WebDAV를 지원하는 파일 앱이나 동영상 플레이어에서 새 연결을 만듭니다.','Add a connection in a file app or video player that supports WebDAV.'),L('아래 주소, 사용자 이름, 비밀번호를 넣습니다.','Enter the address, user name and password below.')],
};
function guide(d,password){
 kit.guide({
  title:password?L('비밀번호를 만들었습니다','Your password is ready'):L('인터넷 드라이브 연결','Connect the internet drive'),
  note:password?L('이 비밀번호는 지금만 볼 수 있습니다. 앱에 저장해 두세요. 이전에 만든 비밀번호는 쓸 수 없게 됩니다.','This password is shown only now. Save it in the app. One created earlier stops working.'):d.issued?L('비밀번호를 잊었다면 새로 만드세요. 이전 것은 바로 쓸 수 없게 됩니다.','Forgot the password? Create a new one; the old one stops working at once.'):L('로그인할 때 쓰는 사용자 이름과 비밀번호를 넣습니다.','Use the user name and password you sign in with.'),
  reach:L('폴더마다 주소가 다릅니다. 연결할 폴더의 주소를 넣으세요.','Each folder has its own address. Enter that of the folder you want.'),
  steps:system=>STEPS[system](),
  // The password first: it is shown once, and the list of folders may be long.
  rows:system=>[...(password?[row(L('비밀번호','Password'),password,true)]:[]),row(L('사용자 이름','User name'),d.username),
   ...d.folders.map(folder=>row(folderName(folder),address(system,root.location.origin,folder.path)))],
 });
}
root.shnasInternetDrive=drive;
})(typeof window==='object'?window:globalThis);
