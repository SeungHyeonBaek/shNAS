"use strict";
// The recovery kit from the admin page: ask for a password, prove who is asking, save the file.
// Loaded by app-ui (loadUIFeature('kit')). The server makes the file (rust/src/recovery_kit.rs)
// and keeps neither the file nor the password.
(()=>{
Object.assign(STRINGS.ko,{
 'error.recovery-kit-password-short':'비밀번호는 12자 이상이어야 합니다.','error.recovery-kit-service-unavailable':'백업 서비스가 응답하지 않습니다. 잠시 뒤 다시 시도하세요. 계속되면 서버에서 maintenance-controller 컨테이너가 켜져 있는지 확인하세요.',
 'error.recovery-kit-keys-missing':'서버 설정에 백업 키가 없습니다. .env의 NAS_BACKUP_KEK와 NAS_BACKUP_KEYRING을 확인하세요.','error.recovery-kit-connection-missing':'백업 위치의 로그인 정보가 없습니다. 백업 위치에서 다시 연결한 뒤 만드세요.',
 'error.recovery-kit-pool-key-missing':'암호화한 저장소 풀의 키를 읽을 수 없습니다. 30초 뒤 다시 시도하세요. 계속되면 서버의 shnas-storage-pool 서비스를 확인하세요.',
 'error.recovery-kit-setting-unusable':'서버 설정값에 따옴표나 줄바꿈이 있어 웹에서 만들 수 없습니다. 서버에서 sudo python3 scripts/recovery_kit.py save my-nas.kit 을 실행하세요.',
 'kit.title':'복구 파일 만들기','kit.lead':'이 서버가 고장 나거나 사라지면 백업을 여는 데 꼭 필요한 파일입니다. 백업 키와 백업 위치의 로그인 정보가 들어 있고, 사용자 파일은 들어 있지 않습니다.',
 'kit.password':'이 파일의 비밀번호','kit.again':'한 번 더','kit.hint':'12자 이상. 로그인 비밀번호와 다르게 정하세요. 서버에는 저장하지 않으므로 잊으면 아무도 열 수 없습니다.','kit.differ':'두 비밀번호가 다릅니다.','kit.make':'만들기','kit.making':'만드는 중…',
 'kit.done':'복구 파일을 내려받았습니다','kit.keep':'파일과 비밀번호를 이 서버가 아닌 곳에 따로 보관하세요. 다른 컴퓨터, 클라우드, USB 어디든 좋습니다.',
 'kit.use':'서버를 잃으면 새 서버에 shNAS를 받고 아래 명령을 실행합니다. 계정, 설정, 파일이 백업에서 돌아옵니다.','kit.none':'아직 전체 NAS 백업이 없습니다. 백업을 켠 뒤 복구 파일을 다시 만드세요.','kit.again.save':'다시 내려받기',
});
Object.assign(STRINGS.en,{
 'error.recovery-kit-password-short':'Use at least 12 characters.','error.recovery-kit-service-unavailable':'The backup service is not answering. Try again in a moment. If it keeps happening, check that the maintenance-controller container is running.',
 'error.recovery-kit-keys-missing':'The server settings have no backup keys. Check NAS_BACKUP_KEK and NAS_BACKUP_KEYRING in .env.','error.recovery-kit-connection-missing':'The sign-in of a backup location is missing. Connect it again under Backup locations first.',
 'error.recovery-kit-pool-key-missing':'The key of an encrypted storage pool cannot be read. Try again in 30 seconds. If it keeps happening, check the shnas-storage-pool service on the server.',
 'error.recovery-kit-setting-unusable':'A server setting contains a quote or line break, so the web page cannot write this file. On the server, run sudo python3 scripts/recovery_kit.py save my-nas.kit.',
 'kit.title':'Make a recovery kit','kit.lead':'If this server breaks or disappears, this file is what opens the backups. It holds the backup keys and the sign-ins to the backup locations, and none of your files.',
 'kit.password':'Password for this file','kit.again':'Once more','kit.hint':'At least 12 characters, and not your sign-in password. The server does not keep it: if you forget it, nobody can open the file.','kit.differ':'The passwords differ.','kit.make':'Make it','kit.making':'Making it…',
 'kit.done':'Recovery kit downloaded','kit.keep':'Keep the file and its password somewhere other than this server: another computer, a cloud drive or a USB stick.',
 'kit.use':'If you lose this server, get shNAS on a new one and run the command below. Accounts, settings and files come back from the backup.','kit.none':'There is no backup of the whole NAS yet. Turn it on, then make a new kit.','kit.again.save':'Download again',
});
const save=(text,name)=>shnasSaveFile(new Blob([text],{type:'application/octet-stream'}),name);
function open(problem=''){
 modal(`<h2 id="modalTitle">${esc(t('kit.title'))}</h2><p class="muted">${esc(t('kit.lead'))}</p><form id="kitForm" class="form">
  <label>${esc(t('kit.password'))}<input name="password" type="password" minlength="12" maxlength="256" required autofocus autocomplete="new-password"></label>
  <label>${esc(t('kit.again'))}<input name="again" type="password" maxlength="256" required autocomplete="new-password"></label>
  <p class="muted">${esc(t('kit.hint'))}</p><p id="kitError" class="bad" role="alert">${esc(problem)}</p>
  <div class="card-actions"><button type="submit" class="lime">${esc(t('kit.make'))}</button></div></form>`);
 const form=$('#kitForm');
 form.onsubmit=async event=>{
  event.preventDefault();const password=form.password.value;
  if(password!==form.again.value){$('#kitError').textContent=t('kit.differ');return}
  try{
   // Before it is made: the server counts a kit as made and stops reminding.
   shnasSaveFile.ready();
   const proof=await requestStepUp('recovery-kit');
   modal(`<h2 id="modalTitle">${esc(t('kit.title'))}</h2><p role="status">${esc(t('kit.making'))}</p>`);
   await done(await post('/api/v2/admin/recovery-kit',{v:1,password,step_up_token:proof}));
  }catch(error){if(error.name!=='AbortError')open(error.message)}
 };
}
async function done(made){
 const name=`shnas-recovery-${localDate()}.kit`;
 await save(made.kit,name);
 modal(`<h2 id="modalTitle">${esc(t('kit.done'))}</h2><p><b>${esc(name)}</b></p><p>${esc(t('kit.keep'))}</p>${made.locations?'':`<p class="notice">${esc(t('kit.none'))}</p>`}
  <p class="muted">${esc(t('kit.use'))}</p><pre class="kit-command">python3 scripts/setup.py --recover ${esc(name)}</pre>
  <div class="card-actions"><button type="button" id="kitSave">${esc(t('kit.again.save'))}</button></div>`);
 $('#kitSave').onclick=()=>save(made.kit,name).catch(error=>toast(error.message,true));
 loadAdvisor();
}
function localDate(){const now=new Date(),two=value=>String(value).padStart(2,'0');return `${now.getFullYear()}-${two(now.getMonth()+1)}-${two(now.getDate())}`}
window.ShNASRecoveryKit=Object.freeze({open:()=>open()});
})();
