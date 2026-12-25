/* Internet drive (WebDAV): the same files from anywhere, with a password of its own. Calendar and
   contact apps (CalDAV, CardDAV) sign in with the same one. */
(function(root){
'use strict';
/** Where a folder is, written the way each system wants it. */
function address(system,origin,path){
 const url=new URL(path,origin).href;
 return system==='linux'?url.replace(/^https:/,'davs:'):url;
}
/** What the section says and offers, from what the server reports. */
function view(d,admin,secure){
 // A password that is left can always go, whatever has been turned off since.
 const left=d.issued?['revoke']:[],enable=!d.enabled&&admin?['enable']:[];
 if(!d.enabled&&!d.pim)return{text:admin?'offAdmin':'off',actions:[...enable,...left]};
 if(!secure)return{text:'plain',actions:[...enable,...left]};
 const how=[...(d.enabled?['how']:[]),...(d.pim?['calendars']:[])];
 if(!d.issued)return{text:d.account_password?'either':'needed',actions:[...(d.account_password?how:[]),'issue',...enable]};
 return{text:'issued',actions:[...how,'issue',...enable,...left]};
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
 enable:{label:d=>d.pim?L('파일도 연결 (WebDAV 켜기)','Connect files too (turn on WebDAV)'):L('켜기','Turn on'),primary:d=>!d.pim,run:enable},
 how:{label:()=>L('파일 연결 방법','Connect files'),primary:d=>d.issued,run:d=>guide(d,'')},
 calendars:{label:()=>L('캘린더·연락처 연결 방법','Connect calendars and contacts'),run:d=>calendars(d,'')},
 issue:{label:d=>d.issued?L('새 비밀번호','New password'):L('비밀번호 만들기','Create password'),primary:d=>!d.issued,run:()=>issue()},
 revoke:{label:()=>L('비밀번호 없애기','Remove password'),danger:true,run:revoke},
};
const folderName=folder=>folder.path==='/dav/home/'?L('내 파일','My files'):folder.path==='/dav/shared/'?L('공유 폴더','Shared folder'):folder.name;
const secure=()=>root.location.protocol==='https:';
const drive=kit.section('internetDrive',{api:'/api/v2/me/dav-password',view:(d,admin)=>view(d,admin,secure()),text:TEXT,actions:ACTIONS,folderName,
 title:()=>L('인터넷 드라이브와 캘린더 앱','Internet drive and calendar apps'),
 lead:()=>L('집 밖에서도 앱이나 컴퓨터로 이 NAS의 폴더(WebDAV), 캘린더(CalDAV), 연락처(CardDAV)를 엽니다. 비밀번호 하나로 모두 연결됩니다.','Open the folders (WebDAV), calendars (CalDAV) and contacts (CardDAV) of this NAS from anywhere with an app or a computer. One password connects them all.')});
async function enable(){await post('/api/v2/admin/features',{name:'webdav',enabled:true});toast(L('WebDAV를 켰습니다.','WebDAV is on.'));await drive.refresh()}
async function issue(show=drive.last?.enabled?guide:calendars){
 const proof=await requestStepUp('dav-password');
 const made=await post('/api/v2/me/dav-password',{step_up_token:proof});
 await drive.refresh();show(drive.last,made.password);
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
const NOTE={
 fresh:()=>L('이 비밀번호는 지금만 볼 수 있습니다. 앱에 저장해 두세요. 이전에 만든 비밀번호는 쓸 수 없게 됩니다.','This password is shown only now. Save it in the app. One created earlier stops working.'),
 issued:()=>L('전에 만든 연결용 비밀번호를 넣습니다. 잊었다면 새로 만드세요. 이전 것은 바로 쓸 수 없게 됩니다.','Use the password you created for connecting. Forgot it? Create a new one; the old one stops working at once.'),
 either:()=>L('로그인할 때 쓰는 사용자 이름과 비밀번호로 연결됩니다. 앱에는 따로 만든 비밀번호를 넣는 편이 안전합니다.','The user name and password you sign in with work. A separate password is safer to hand to an app.'),
 needed:()=>L('2단계 인증을 쓰는 계정은 로그인 비밀번호로 연결되지 않습니다. 먼저 연결용 비밀번호를 만드세요.','With two-step sign-in, your sign-in password does not open it. Create a password for connecting first.'),
};
const CALENDAR_STEPS={
 iphone:()=>[L('설정 → 앱 → 캘린더 → 캘린더 계정 → 계정 추가 → 기타 → CalDAV 계정 추가를 누릅니다. 다른 메뉴에서 추가하면 켜지지 않을 수 있습니다.','Open Settings → Apps → Calendar → Calendar Accounts → Add Account → Other → Add CalDAV Account. Added from elsewhere it may stay inactive.'),L('아래 서버, 사용자 이름, 비밀번호를 넣고 "다음"을 누릅니다.','Enter the server, user name and password below and tap Next.'),L('연락처는 설정 → 앱 → 연락처 → 연락처 계정에서 "CardDAV 계정 추가"로 같은 값을 넣습니다.','For contacts, use Settings → Apps → Contacts → Contacts Accounts and "Add CardDAV Account" with the same values.')],
 android:()=>[L('DAVx⁵ 앱을 설치하고 계정 추가에서 "URL과 사용자 이름으로 로그인"을 고릅니다.','Install the DAVx⁵ app, add an account and choose "Login with URL and user name".'),L('아래 주소, 사용자 이름, 비밀번호를 넣습니다. 캘린더와 연락처를 한 번에 찾습니다.','Enter the address, user name and password below. It finds calendars and contacts at once.'),L('동기화할 캘린더와 주소록을 켜면 휴대폰의 기본 앱에 나타납니다.','Turn on the ones to sync; they appear in the apps of the phone.')],
 mac:()=>[L('캘린더 앱에서 캘린더 → 계정 추가 → 기타 CalDAV 계정을 고릅니다.','In the Calendar app choose Calendar → Add Account → Other CalDAV Account.'),L('계정 유형을 "수동"으로 바꾸고 아래 값을 넣습니다.','Set the account type to Manual and enter the values below.'),L('연락처는 연락처 앱에서 "기타 연락처 계정"으로 추가합니다.','For contacts, add an "Other Contacts Account" in the Contacts app.')],
 thunderbird:()=>[L('캘린더에서 새 캘린더 → 네트워크를 고르고 사용자 이름과 캘린더 주소를 넣습니다.','Under Calendar choose New Calendar → On the Network and enter the user name and the calendar address.'),L('주소록에서 새 주소록 → CardDAV 주소록 추가를 고르고 연락처 주소를 넣습니다.','In the Address Book choose New Address Book → Add CardDAV Address Book and enter the contacts address.')],
};
/** How a phone or a mail program gets the calendars and contacts. */
function calendars(d,password){
 const origin=root.location.origin,said=password?'fresh':d.issued?'issued':d.account_password?'either':'needed',agent=root.navigator.userAgent;
 kit.guide({
  title:L('캘린더와 연락처를 다른 기기에 연결','Calendars and contacts on another device'),note:NOTE[said](),
  reach:L('인증서가 올바른 HTTPS 주소에서만 연결됩니다.','It connects only at an HTTPS address with a valid certificate.'),
  tabs:[['iphone','iPhone, iPad'],['android','Android'],['mac','Mac'],['thunderbird','Thunderbird']],own:/android/i.test(agent)?'android':/mac os x/i.test(agent)&&!/iphone|ipad/i.test(agent)&&!(root.navigator.maxTouchPoints>1)?'mac':/windows|linux/i.test(agent)?'android':'iphone',
  steps:system=>CALENDAR_STEPS[system](),
  rows:system=>[...(password?[row(L('비밀번호','Password'),password,true)]:[]),row(L('사용자 이름','User name'),d.username),
   ...(system==='android'?[row(L('주소','Address'),origin+'/')]:system==='thunderbird'?[row(L('캘린더 주소','Calendar address'),origin+'/caldav/'),row(L('연락처 주소','Contacts address'),origin+'/carddav/')]:[row(L('서버','Server'),root.location.host)])],
  action:password?null:{label:d.issued?L('새 비밀번호 만들기','Create a new password'):L('연결용 비밀번호 만들기','Create a password for connecting'),run:()=>issue(calendars)},
 });
}
/** From the calendar and the address book, without going through the settings. */
drive.connectCalendars=async()=>{
 await drive.refresh();const d=drive.last;if(d.error)throw Error(d.error);
 if(!secure())return toast(TEXT.plain(),true);
 calendars(d,'');
};
root.shnasInternetDrive=drive;
})(typeof window==='object'?window:globalThis);
