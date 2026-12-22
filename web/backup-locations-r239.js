/* Connect a place to keep backups: an attached disk, another NAS, object storage or
   Google Drive. The server proves each place by writing, reading and deleting a test file;
   secrets are sent once and never come back to the browser. */
(function(root){
'use strict';
const pick=(ko,pair)=>pair[ko?0:1];
const FOLDER={name:'folder',label:['백업 폴더','Backup folder'],value:'shNAS-Backups'};
const USER={name:'user',label:['사용자 이름','User name'],required:true,autocomplete:'off'};
const PASSWORD={name:'password',label:['비밀번호','Password'],type:'password',required:true};
const HOST={name:'host',label:['주소','Address'],required:true,placeholder:'192.168.0.10'};
const PORT=value=>({name:'port',label:['포트','Port'],type:'number',value});
const S3_KEYS=[{name:'bucket',label:['버킷 이름','Bucket name'],required:true},{name:'access_key_id',label:['액세스 키','Access key ID'],required:true,autocomplete:'off'},{name:'secret_access_key',label:['비밀 키','Secret access key'],type:'password',required:true},FOLDER];
const KINDS=[
 {id:'disk',title:['연결된 디스크','Attached disk'],hint:['USB·외장·추가 디스크','USB, external or extra disk']},
 {id:'smb',kind:'smb',title:['다른 NAS (SMB)','Another NAS (SMB)'],hint:['Synology·TrueNAS·Windows 공유 폴더','Synology, TrueNAS or Windows share'],fields:[HOST,{name:'share',label:['공유 폴더 이름','Share name'],required:true},USER,PASSWORD,{name:'domain',label:['도메인 (선택)','Domain (optional)']},PORT(445),FOLDER]},
 {id:'sftp',kind:'sftp',title:['다른 서버 (SFTP)','Another server (SFTP)'],hint:['SSH로 접속하는 NAS·리눅스 서버','NAS or Linux server over SSH'],fields:[HOST,PORT(22),USER,{...PASSWORD,required:false},{name:'private_key',label:['개인 키 (비밀번호 대신 쓸 때)','Private key (instead of a password)'],type:'textarea'},{...FOLDER,note:['로그인한 위치를 기준으로 합니다. Synology는 공유 폴더 이름부터 적으세요. 예: backup/shNAS','Relative to the sign-in folder. On Synology start with the shared folder, e.g. backup/shNAS']}]},
 {id:'webdav',kind:'webdav',title:['WebDAV',"WebDAV"],hint:['다른 shNAS·Nextcloud','Another shNAS or Nextcloud'],fields:[{name:'url',label:['WebDAV 주소','WebDAV address'],type:'url',required:true,placeholder:'https://nas.example.com/dav/',note:['인터넷 주소는 https만 됩니다. http는 집 안 주소에서만 쓸 수 있습니다.','Internet addresses need https. http works only on your private network.']},USER,PASSWORD,FOLDER]},
 {id:'aws',kind:'s3',fixed:{provider:'AWS'},title:['Amazon S3','Amazon S3'],hint:['AWS','AWS'],fields:[{name:'region',label:['리전','Region'],required:true,placeholder:'ap-northeast-2'},...S3_KEYS]},
 {id:'s3',kind:'s3',title:['S3 호환 저장소','S3-compatible storage'],hint:['Backblaze B2·Cloudflare R2·Wasabi·MinIO','Backblaze B2, Cloudflare R2, Wasabi, MinIO'],fields:[{name:'provider',label:['서비스','Service'],options:[['Other',['Backblaze B2 · 기타','Backblaze B2 · other']],['Cloudflare',['Cloudflare R2','Cloudflare R2']],['Wasabi',['Wasabi','Wasabi']],['Minio',['MinIO','MinIO']]]},{name:'endpoint',label:['엔드포인트 주소','Endpoint address'],type:'url',required:true,placeholder:'https://s3.us-west-004.backblazeb2.com'},{name:'region',label:['리전 (필요할 때만)','Region (if required)']},...S3_KEYS]},
 {id:'drive',kind:'drive',title:['Google Drive','Google Drive'],hint:['본인 Google 앱이 필요합니다','Needs your own Google app'],fields:[{name:'client_id',label:['클라이언트 ID','Client ID'],required:true,autocomplete:'off',placeholder:'….apps.googleusercontent.com'},{name:'client_secret',label:['클라이언트 보안 비밀','Client secret'],type:'password',required:true},FOLDER]}
];
const ERRORS={
 'backup-connection-credentials-rejected':['로그인이 거부됐습니다. 사용자 이름, 비밀번호 또는 키를 확인하세요.','Sign-in was refused. Check the user name, password or keys.'],
 'backup-connection-host-unreachable':['서버에 연결할 수 없습니다. 주소와 포트, 방화벽을 확인하세요.','The server cannot be reached. Check the address, port and firewall.'],
 'backup-connection-folder-missing':['버킷이나 공유 폴더를 찾을 수 없습니다. 이름을 확인하세요.','The bucket or share was not found. Check its name.'],
 'backup-connection-write-denied':['이 계정에는 파일을 쓰거나 지울 권한이 없습니다.','This account may not write or delete files there.'],
 'backup-connection-certificate-invalid':['서버의 보안 인증서를 확인할 수 없습니다.','The server certificate could not be verified.'],
 'backup-connection-host-key-changed':['서버 지문이 확인한 값과 다릅니다. 올바른 서버인지 확인하세요.','The server fingerprint is different from the one you confirmed. Check that it is the right server.'],
 'backup-connection-https-required':['인터넷 주소는 https로 시작해야 합니다. 비밀번호가 그대로 노출될 수 있습니다.','Internet addresses must use https; the password would be readable otherwise.'],
 'backup-connection-readback-mismatch':['쓴 파일을 다시 읽었더니 내용이 달랐습니다. 이 위치는 백업에 쓸 수 없습니다.','The test file came back different. This place cannot be used for backups.'],
 'backup-connection-in-use':['이 위치를 쓰는 백업 예약이 있습니다. 예약을 먼저 삭제하세요.','A backup schedule uses this location. Delete the schedule first.'],
 'backup-connection-location-changed':['기존 백업과 이어지려면 저장 위치는 그대로여야 합니다. 다른 곳은 새 위치로 추가하세요.','The storage place must stay the same to keep existing backups. Add a different place as a new location.'],
 'backup-connection-address-invalid':['붙여 넣은 주소가 맞지 않습니다. http://127.0.0.1:53682/ 로 시작하는 주소 전체를 복사하세요.','That address is not right. Copy the whole address that starts with http://127.0.0.1:53682/.'],
 'backup-connection-sign-in-expired':['로그인 시간이 지났습니다. 처음부터 다시 시도하세요.','The sign-in expired. Start again.'],
 'backup-connection-sign-in-cancelled':['Google에서 권한을 허용하지 않았습니다.','Access was not granted at Google.'],
 'backup-connection-limit':['백업 위치를 더 추가할 수 없습니다.','No more backup locations can be added.'],
 'backup-connection-storage-unavailable':['서버가 연결 정보를 저장할 수 없습니다. 데이터 폴더의 .shnas-rclone 권한을 확인하세요.','The server cannot store the connection. Check permissions of .shnas-rclone in the data folder.'],
 'backup-target-quota-exceeded':['저장 공간이 부족합니다.','There is not enough space.'],
 'backup-disk-not-connected':['디스크가 연결돼 있지 않습니다.','The disk is not connected.'],
 'backup-disk-read-only':['읽기 전용 디스크입니다.','This disk is read-only.'],
 'backup-disk-same-as-data':['NAS 데이터와 같은 디스크라 백업이 되지 않습니다.','This is the same disk as the NAS data, so it would not be a backup.'],
 'backup-disk-name-unsupported':['디스크 폴더 이름을 영문과 숫자로 바꾸세요.','Rename the disk folder using letters and numbers.']
};
function errorText(code,ko){
 const value=String(code||''),[base,field]=value.split(':');
 if(Object.hasOwn(ERRORS,base))return pick(ko,ERRORS[base]);
 if(/^backup-connection-field-(invalid|required)$/.test(base)){
  const label=KINDS.flatMap(k=>k.fields||[]).find(f=>f.name===field)?.label,name=label?pick(ko,label):'';
  return ko?(name?`'${name}' 항목을 확인하세요.`:'입력한 내용을 확인하세요.'):(name?`Check "${name}".`:'Check what you entered.');
 }
 return ko?'연결하지 못했습니다. 입력한 내용을 확인하고 다시 시도하세요.':'Could not connect. Check what you entered and try again.';
}
function payload(spec,values){
 const body={v:1,kind:spec.kind,...spec.fixed};
 for(const field of spec.fields){const raw=values[field.name];if(raw==null||raw==='')continue;body[field.name]=field.type==='number'?Number(raw):raw;}
 if(values.label)body.label=values.label;if(values.name)body.name=values.name;
 return body;
}
const size=value=>{if(!Number.isFinite(value))return '';const units=['B','KB','MB','GB','TB','PB'];let n=value,i=0;while(n>=1000&&i<units.length-1){n/=1000;i++;}return (n<10&&i?n.toFixed(1):Math.round(n))+' '+units[i];};
function specFor(row){return row.backend==='s3'?(row.fields?.provider==='AWS'?'aws':'s3'):row.backend;}
if(typeof module!=='undefined'&&module.exports){module.exports={KINDS,errorText,payload,size,specFor};return;}

const isKo=()=>document.documentElement.lang.startsWith('ko'),L=(ko,en)=>isKo()?ko:en,P=pair=>pick(isKo(),pair);
const el=(tag,props={},...children)=>{const node=document.createElement(tag);for(const[key,value]of Object.entries(props)){if(key==='class')node.className=value;else if(key in node)node[key]=value;else node.setAttribute(key,value);}node.append(...children.filter(Boolean));return node;};
async function call(url,options={}){
 const response=await request(url,options),value=await response.json();return value;
}
const send=(url,body)=>call(url,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(body)});
const say=error=>errorText(error?.code||error?.message,isKo());
let dialog=null,title=null,view=null,done=null;
function shell(){
 if(dialog)return;
 title=el('h2',{id:'backupLocationsTitle'});view=el('div',{class:'backup-locations-body'});
 const close=el('button',{type:'button',class:'design-command-close',textContent:'Esc'});close.setAttribute('aria-label',L('닫기','Close'));close.onclick=()=>dialog.close();
 dialog=el('dialog',{id:'backupLocationsDialog',class:'design-command backup-locations'},el('div',{class:'design-command-head'},title,close),view);
 dialog.setAttribute('aria-labelledby','backupLocationsTitle');dialog.addEventListener('close',()=>{view.replaceChildren();const callback=done;done=null;callback?.();});document.body.append(dialog);
}
function show(heading,...nodes){title.textContent=heading;view.replaceChildren(...nodes);view.scrollTop=0;(view.querySelector('[autofocus]')||view.querySelector('input:not([type=hidden]),button'))?.focus();}
function finish(row){
 const nodes=[el('p',{class:'backup-ok',textContent:L('연결됐습니다. 시험 파일을 쓰고, 읽고, 지우는 데 성공했습니다.','Connected. A test file was written, read back and deleted.')})];
 if(row.sign_in_expires_days)nodes.push(el('p',{class:'backup-warn',role:'alert',textContent:L(`Google 앱이 아직 "테스트" 상태라 ${row.sign_in_expires_days}일 뒤 로그인이 풀립니다. Google Cloud의 대상(Audience) 화면에서 앱을 게시한 뒤 다시 연결하세요.`,`Your Google app is still in "Testing", so this sign-in stops working in ${row.sign_in_expires_days} days. Publish the app on the Audience page in Google Cloud, then connect again.`)}));
 const schedule=el('button',{type:'button',class:'lime',textContent:L('백업 예약 만들기','Create a backup schedule')});schedule.onclick=()=>{done=null;dialog.close();loadBackups().then(()=>openBackupWizard(row.target));};
 const back=el('button',{type:'button',textContent:L('위치 목록','Locations')});back.onclick=home;
 show(row.label||L('백업 위치','Backup location'),...nodes,el('div',{class:'backup-actions'},schedule,back));
}
function form(spec,row){
 const error=el('p',{class:'error',role:'alert'}),node=el('form',{class:'form'}),submit=el('button',{type:'submit',class:'lime',textContent:L('연결 확인 후 저장','Test and save')});
 const add=(field,value)=>{
  let input;
  if(field.options)input=el('select',{name:field.name},...field.options.map(([id,label])=>el('option',{value:id,textContent:P(label)})));
  else if(field.type==='textarea')input=el('textarea',{name:field.name,rows:4,spellcheck:false});
  else input=el('input',{name:field.name,type:field.type||'text',spellcheck:false});
  if(field.required)input.required=true;if(field.placeholder)input.placeholder=field.placeholder;input.autocomplete=field.type==='password'?'new-password':field.autocomplete||'off';input.autocapitalize='off';
  const initial=value??field.value;if(initial!=null&&initial!=='')input.value=initial;
  const label=el('label',{},P(field.label),input);if(field.note)label.append(el('small',{class:'muted',textContent:P(field.note)}));node.append(label);return input;
 };
 add({name:'label',label:['표시할 이름','Display name']},row?.label||P(spec.title));
 // Changing where an existing location points would orphan its backups.
 const locked=new Set(row?['folder','share','bucket']:[]);
 for(const field of spec.fields){const input=add(field,field.type==='password'||field.type==='textarea'?null:row?.fields?.[field.name]);if(locked.has(field.name))input.readOnly=true;}
 if(spec.id==='drive')node.prepend(el('p',{class:'muted'},L('Google Cloud에서 "데스크톱 앱" 유형의 OAuth 클라이언트를 만들고 앱을 게시한 뒤 값을 넣으세요. shNAS는 직접 만든 파일에만 접근합니다. ','Create an OAuth client of type "Desktop app" in Google Cloud, publish the app, then enter its values. shNAS can only reach files it creates. '),el('a',{href:'https://console.cloud.google.com/auth/clients',target:'_blank',rel:'noopener noreferrer',textContent:L('Google Cloud 열기','Open Google Cloud')})));
 const values=()=>({...Object.fromEntries(new FormData(node)),name:row?.name||''});
 const busy=on=>{submit.disabled=on;submit.textContent=on?L('확인하는 중…','Testing…'):spec.id==='drive'?L('Google 로그인으로','Continue to Google'):L('연결 확인 후 저장','Test and save');};
 const back=el('button',{type:'button',textContent:L('뒤로','Back')});back.onclick=home;busy(false);
 node.append(el('div',{class:'backup-actions'},submit,back),error);
 node.onsubmit=async event=>{
  event.preventDefault();error.textContent='';busy(true);
  try{
   const body=payload(spec,values());
   if(spec.id==='drive'){const started=await send('/api/v2/admin/backup-connections/google/start',{v:1,client_id:body.client_id,client_secret:body.client_secret});google(started.url,body);return;}
   if(spec.id==='sftp'){if(!body.password&&!body.private_key)throw Object.assign(Error(),{code:'backup-connection-field-required:password'});const key=await send('/api/v2/admin/backup-connections/scan',{v:1,host:body.host,port:body.port});confirmHost(key,body,row?.fields?.fingerprint);return;}
   finish(await send('/api/v2/admin/backup-connections',body));
  }catch(e){error.textContent=say(e);busy(false);}
 };
 show(row?L('다시 연결','Reconnect'):P(spec.title),node);
}
function step(heading,intro,extra,label,run){
 const error=el('p',{class:'error',role:'alert'}),go=el('button',{type:'button',class:'lime',textContent:label}),back=el('button',{type:'button',textContent:L('뒤로','Back')});back.onclick=home;
 go.onclick=async()=>{go.disabled=true;error.textContent='';try{finish(await run());}catch(e){error.textContent=say(e);go.disabled=false;}};
 show(heading,...intro,...extra,el('div',{class:'backup-actions'},go,back),error);
}
function confirmHost(key,body,known){
 const changed=known&&known!==key.fingerprint;
 step(L('서버 확인','Confirm the server'),[el('p',{textContent:L('처음 연결하는 서버입니다. 아래 지문이 그 서버의 것이 맞는지 확인하세요. 다음부터 다른 서버가 응답하면 백업을 멈춥니다.','This is the first connection. Check that this fingerprint belongs to your server. Backups stop if a different server ever answers.')}),changed?el('p',{class:'backup-warn',role:'alert',textContent:L('지문이 전에 저장한 값과 다릅니다. 서버를 새로 설치한 것이 아니라면 진행하지 마세요.','This differs from the saved fingerprint. Do not continue unless you reinstalled the server.')}):null].filter(Boolean),[el('code',{class:'backup-fingerprint',textContent:key.fingerprint})],L('맞습니다, 연결','It matches, connect'),()=>send('/api/v2/admin/backup-connections',{...body,fingerprint:key.fingerprint}));
}
function google(url,body){
 const address=el('input',{type:'text',name:'address',spellcheck:false,autocomplete:'off',placeholder:'http://127.0.0.1:53682/?state=…'});
 const list=el('ol',{class:'backup-steps'},el('li',{},el('a',{href:url,target:'_blank',rel:'noopener noreferrer',textContent:L('Google 로그인 열기','Open Google sign-in')}),L(' 후 백업할 계정으로 허용하세요.',' and allow access with the account to back up to.')),el('li',{textContent:L('마지막에 "사이트에 연결할 수 없음" 화면이 나오면 정상입니다.','A "site can\'t be reached" page at the end is expected.')}),el('li',{textContent:L('그 화면의 주소 전체를 복사해 아래에 붙여 넣으세요.','Copy the whole address of that page and paste it below.')}));
 step('Google Drive',[list],[el('label',{class:'backup-paste'},L('붙여 넣을 주소','Address'),address)],L('연결','Connect'),()=>send('/api/v2/admin/backup-connections/google/finish',{v:1,label:body.label,name:body.name,folder:body.folder,address:address.value}));
}
function disks(rows){
 const back=el('button',{type:'button',textContent:L('뒤로','Back')});back.onclick=home;
 const nodes=rows.map(disk=>{const go=el('button',{type:'button',class:disk.ready?'lime':'',disabled:!disk.ready,textContent:L('선택','Choose')});go.onclick=()=>finish(disk);
  return el('div',{class:'backup-location'},el('div',{},el('b',{textContent:disk.label}),el('small',{class:'muted',textContent:disk.ready?L(`${size(disk.available_bytes)} 남음 / ${size(disk.total_bytes)}`,`${size(disk.available_bytes)} free of ${size(disk.total_bytes)}`):errorText(disk.reason,isKo())})),go);});
 if(!nodes.length)nodes.push(el('p',{class:'muted',textContent:L('연결된 디스크가 없습니다. 서버에 디스크를 꽂고 /mnt 아래에 마운트한 뒤 다시 여세요. 계속 보이지 않으면 .env의 COMPOSE_FILE에 compose.disks.yaml이 있는지 확인하세요.','No attached disk was found. Plug a disk into the server, mount it under /mnt and open this again. If it still does not appear, check that COMPOSE_FILE in .env includes compose.disks.yaml.')}));
 show(L('연결된 디스크','Attached disks'),...nodes,el('div',{class:'backup-actions'},back));
}
async function home(){
 show(L('백업 위치','Backup locations'),el('p',{class:'muted',textContent:L('불러오는 중…','Loading…')}));
 let rows=[];try{const value=await call('/api/v2/admin/backup-targets');rows=Array.isArray(value.targets)?value.targets:[];}catch(e){show(L('백업 위치','Backup locations'),el('p',{class:'error',role:'alert',textContent:say(e)}));return;}
 const managed=rows.filter(r=>r.managed),disk=rows.filter(r=>r.category==='local'&&String(r.name).startsWith('disk:')),nodes=[];
 if(managed.length)nodes.push(el('div',{class:'backup-location-list'},...managed.map(row=>{
  const spec=KINDS.find(k=>k.id===specFor(row)),again=el('button',{type:'button',textContent:L('다시 연결','Reconnect')}),remove=el('button',{type:'button',class:'danger',textContent:L('삭제','Delete')}),note=el('small',{class:'muted',textContent:spec?P(spec.title):row.backend});
  again.onclick=()=>form(spec,row);remove.onclick=async()=>{if(remove.dataset.sure!=='1'){remove.dataset.sure='1';remove.textContent=L('정말 삭제','Confirm delete');return;}remove.disabled=true;try{await call('/api/v2/admin/backup-connections/'+encodeURIComponent(row.name),{method:'DELETE'});home();}catch(e){note.textContent=say(e);note.className='error';note.setAttribute('role','alert');remove.disabled=false;}};
  return el('div',{class:'backup-location'},el('div',{},el('b',{textContent:row.label}),note),spec?again:null,remove);})));
 nodes.push(el('h3',{textContent:L('새 위치 연결','Connect a new location')}),el('div',{class:'backup-kinds'},...KINDS.map(spec=>{const b=el('button',{type:'button',class:'backup-kind'},el('b',{textContent:P(spec.title)}),el('small',{class:'muted',textContent:P(spec.hint)}));b.dataset.kind=spec.id;b.onclick=()=>spec.id==='disk'?disks(disk):form(spec);return b;})));
 show(L('백업 위치','Backup locations'),...nodes);
}
function open(callback){shell();done=callback||null;if(!dialog.open)dialog.showModal();home();}
root.shnasBackupLocations={open};
document.addEventListener('click',event=>{if(event.target.closest?.('#manageBackupLocations'))open(()=>loadBackups());});
})(globalThis);
