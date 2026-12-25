/* Forms and small parts of the administration pages. The lists are drawn by admin-panels-r215.js. */
function ensureOidcAdminSection(){
 if($('#oidcAdminSection'))return;const anchor=$('#poolHeading')?.closest('.admin-section');if(!anchor)return;
 anchor.insertAdjacentHTML('beforebegin',`<section id="oidcAdminSection" class="admin-section hidden" aria-labelledby="oidcAdminHeading"><div class="admin-top"><div><h3 id="oidcAdminHeading" data-i18n="oidc.adminTitle"></h3><p class="muted" data-i18n="oidc.adminSubtitle"></p></div></div><p id="oidcAdminSummary" class="muted"></p><form id="oidcAdminLinkForm" class="filter-bar"><label><span data-i18n="admin.user"></span><select name="user_id" required></select></label><label><span data-i18n="oidc.subject"></span><input name="subject" maxlength="255" autocomplete="off" required></label><button class="lime" data-i18n="oidc.manualLink"></button></form><p id="oidcAdminStatus" class="muted" role="status"></p><div id="oidcAdminLinks" class="lifecycle-list"></div></section>`);applyLocale();
}
async function loadOidcAdmin(...args){return dispatchAdminUI('loadOidcAdmin',args);}
function ensureLdapAdminSection(){
 if($('#ldapAdminSection'))return;const anchor=$('#poolHeading')?.closest('.admin-section');if(!anchor)return;
 anchor.insertAdjacentHTML('beforebegin',`<section id="ldapAdminSection" class="admin-section hidden" aria-labelledby="ldapAdminHeading"><div class="admin-top"><div><h3 id="ldapAdminHeading" data-i18n="ldap.adminTitle"></h3><p class="muted" data-i18n="ldap.adminSubtitle"></p></div></div><p id="ldapAdminSummary" class="muted"></p><form id="ldapAdminLinkForm" class="filter-bar"><label><span data-i18n="admin.user"></span><select name="user_id" required></select></label><label><span data-i18n="ldap.directoryUsername"></span><input name="directory_username" maxlength="256" autocomplete="off" required></label><button class="lime" data-i18n="ldap.manualLink"></button></form><p id="ldapAdminStatus" class="muted" role="status"></p><div id="ldapAdminLinks" class="lifecycle-list"></div></section>`);applyLocale();
}
async function loadLdapAdmin(...args){return dispatchAdminUI('loadLdapAdmin',args);}
let folderPools=[];
async function loadFolders(){
 const status=$('#folderStatus');
 try{
  const d=await json('/api/v2/admin/folders');
  const folders=Array.isArray(d.folders)?d.folders:[];
  // Remembered so the create dialog can offer pool placement without a
  // second round trip.
  folderPools=Array.isArray(d.pools)?d.pools:[];
  rowList('#folderList',folders,f=>`<article class="lifecycle-row"><div><b>${esc(f.name)}</b>`
   +`<small>${esc(t('admin.grantCount',f.grants.length))} · ${esc(folderCapacity(f))}</small></div>`
   +`<button data-grants="${esc(f.id)}">${esc(t('admin.access'))}</button>`
   +`<button data-admin-quota="${esc(f.id)}">${esc(t('folder.limit'))}</button></article>`);
  for(const button of $$('[data-admin-quota]'))button.onclick=()=>{
   const folder=folders.find(f=>f.id===button.dataset.adminQuota);
   if(folder)folderQuotaForm(folder,'/api/v2/admin/folders/quota',loadFolders);
  };
  $('#folderEmpty').classList.toggle('hidden',!!folders.length);
  if(status)status.textContent='';
  $$('[data-grants]').forEach(b=>b.onclick=()=>openFolderGrants(folders.find(f=>f.id===b.dataset.grants)));
 }catch(e){if(status)status.textContent=e.message}
}
function openFolderGrants(folder){
 if(!folder)return;
 const levels=['none','read','write','manage'];
 const current=(kind,id)=>{
  const grant=folder.grants.find(g=>g.subject_kind===kind&&g.subject_id===id);
  return grant?grant.access:'none';
 };
 const row=(kind,id,label,detail)=>`<article class="lifecycle-row"><div><b>${esc(label)}</b><small>${esc(detail)}</small></div>`
  +`<div class="segmented" role="radiogroup" aria-label="${esc(label)}">`
  +levels.map(level=>`<button type="button" role="radio" aria-checked="${current(kind,id)===level}" data-tip="${esc(t('access.hint.'+level))}"`
   +` data-grant-kind="${kind}" data-grant-id="${esc(id)}" data-grant-level="${level}">${esc(t('access.'+level))}</button>`).join('')
  +'</div></article>';
 modal(`<h2 id="modalTitle">${esc(folder.name)}</h2><p class="muted">${esc(t('access.legend'))}</p><div id="grantList" class="lifecycle-list">`
  +adminGroups.map(g=>row('group',g.id,g.name,t('admin.group'))).join('')
  +adminUsers.map(u=>row('user',u.id,u.username,t('admin.user'))).join('')
  +'</div>');
 $$('[data-grant-level]').forEach(b=>b.onclick=async()=>{
  const {grantKind,grantId,grantLevel}=b.dataset;
  try{
   await post('/api/v2/admin/folders/grant',{v:1,folder_id:folder.id,subject_kind:grantKind,subject_id:grantId,access:grantLevel});
   folder.grants=folder.grants.filter(g=>!(g.subject_kind===grantKind&&g.subject_id===grantId));
   if(grantLevel!=='none')folder.grants.push({subject_kind:grantKind,subject_id:grantId,access:grantLevel});
   for(const peer of $$(`[data-grant-kind="${grantKind}"][data-grant-id="${grantId}"]`))
    peer.setAttribute('aria-checked',String(peer===b));
   loadFolders();loadTeamFolders();
  }catch(e){toast(e.message,true)}
 });
}
// A folder's own ceiling, shown next to what it is already holding.
function folderCapacity(folder){
 const used=fmt(folder.usage_bytes||0);
 return folder.quota_bytes?`${used} / ${fmt(folder.quota_bytes)}`:t('folder.unlimitedUsage',used);
}
function folderQuotaForm(folder,endpoint,reload){
 const current=folder.quota_bytes?Math.round(folder.quota_bytes/1024**3*100)/100:0;
 modal(`<h2 id="modalTitle">${esc(folder.name)}</h2>`
  +`<p class="muted">${esc(t('folder.limitHint'))}</p>`
  +`<form id="folderQuotaForm" class="form"><label><span>${esc(t('folder.limitGb'))}</span>`
  +`<input name="gb" type="number" min="0" step="0.01" value="${current}" autofocus></label>`
  +`<p class="muted">${esc(t('folder.currentUsage',fmt(folder.usage_bytes||0)))}</p>`
  +`<button class="lime">${esc(t('action.save'))}</button></form><p id="folderQuotaError" class="error" role="alert"></p>`);
 $('#folderQuotaForm').onsubmit=async event=>{
  event.preventDefault();
  const gb=Number(event.currentTarget.gb.value);
  if(!Number.isFinite(gb)||gb<0){$('#folderQuotaError').textContent=t('error.invalid-folder-quota');return}
  try{
   await post(endpoint,{v:1,folder_id:folder.id,quota_bytes:Math.round(gb*1024**3)});
   $('#modal').close();
   toast(t('settings.saved'));
   reload();
  }catch(e){$('#folderQuotaError').textContent=e.message}
 };
}
function askName(title,submit){
 modal(`<h2 id="modalTitle">${esc(title)}</h2><form id="nameForm" class="form">`
  +`<label>${esc(t('admin.name'))}<input name="name" maxlength="64" required autocomplete="off"></label>`
  +`<button class="lime" type="submit">${esc(t('action.save'))}</button>`
  +`<p id="nameError" class="error" role="alert"></p></form>`);
 $('#nameForm').onsubmit=async event=>{
  event.preventDefault();
  const name=event.currentTarget.name.value.trim();
  if(!name)return;
  try{await submit(name);$('#modal').close()}
  catch(e){$('#nameError').textContent=e.message}
 };
}
$('#createGroup').onclick=()=>askName(t('admin.newGroup'),async name=>{
 await post('/api/v2/admin/groups',{v:1,name});toast(t('admin.groupCreated'));loadGroups();
});
// Team folders can live on the main disk or on an attached pool. The picker is
// only shown when a pool is actually available, so the common case keeps the
// one-field dialog.
function askFolderName(){
 const pools=folderPools||[];
 const options=["<option value=''>"+esc(t('pool.storageTargetMain'))+'</option>']
  .concat(pools.map(p=>'<option value="'+esc(p.id)+'">'+esc(p.name)+' (' +esc(fmt(p.usable_bytes||0))+ ')</option>')).join('');
 modal('<h2 id="modalTitle">'+esc(t('admin.newFolder'))+'</h2><form id="folderForm" class="form">'
  +'<label>'+esc(t('admin.name'))+'<input name="name" maxlength="64" required autocomplete="off" autofocus></label>'
  +(pools.length?'<label>'+esc(t('pool.storageTarget'))+'<select name="pool">'+options+'</select>'
    +'<small class="muted">'+esc(t('pool.storageTargetHint'))+'</small></label>':'')
  +'<button class="lime" type="submit">'+esc(t('action.save'))+'</button>'
  +'<p id="folderFormError" class="error" role="alert"></p></form>');
 const form=$('#folderForm');
 form.onsubmit=async event=>{
  event.preventDefault();
  const name=form.name.value.trim();
  if(!name)return;
  const pool=form.pool?form.pool.value:'';
  try{
   await post('/api/v2/admin/folders',pool?{v:1,name,pool}:{v:1,name});
   $('#modal').close();
   toast(t('admin.folderCreated'));
   loadFolders();loadTeamFolders();
  }catch(e){$('#folderFormError').textContent=e.message}
 };
}
$('#createFolder2').onclick=()=>askFolderName();
const BACKUP_INTERVALS=[[3600,'backup.hourly'],[86400,'backup.daily'],[604800,'backup.weekly'],[2592000,'backup.monthly']];
function ensureRestorePanel(){
 if($('#restoreList'))return;
 const anchor=$('#backupEmpty');
 if(!anchor)return;
 anchor.insertAdjacentHTML('afterend',`<div class="admin-top backup-restore-head"><div><h4 data-i18n="backup.restoreTitle">복구와 점검</h4><p class="muted" data-i18n="backup.restoreSubtitle">외부 백업을 검증하거나 현재 보관함으로 복구합니다.</p></div><button id="requestRestore" data-i18n="backup.restoreAction">복구 요청</button></div><div id="restoreList" class="lifecycle-list" aria-live="polite"></div><div id="restoreEmpty" class="empty hidden"><b data-i18n="backup.restoreEmpty">복구 요청이 없습니다.</b></div><div class="admin-top backup-restore-head"><div><h4 data-i18n="backup.drillTitle">복구 드릴</h4><p class="muted" data-i18n="backup.drillSubtitle">현재 보관함을 건드리지 않고 격리 공간에 실제 복구하여 RPO/RTO를 측정합니다.</p></div><button id="requestDrill" data-i18n="backup.drillAction">복구 드릴 요청</button></div><div id="drillList" class="lifecycle-list" aria-live="polite"></div><div id="drillEmpty" class="empty hidden"><b data-i18n="backup.drillEmpty">복구 드릴 기록이 없습니다.</b></div>`);
 applyLocale();
}
function backupTargetLabel(target){const own=backupTargets.find(x=>x.target===target&&x.label);if(own)return own.label;const m=String(target||'').match(/^rclone:\/\/([^/]+)/);if(!m)return target||'';const row=backupTargets.find(x=>x.name===m[1]);if(!row)return m[1];const kind=row.category==='google_drive'?'Google Drive':row.category==='nas'?'다른 NAS / 서버':row.category==='object'?'S3 / Object Storage':row.category==='local'?'외장·마운트 디스크':'rclone';return `${kind} · ${row.name}`}
function matchesEntireBackupScopeValue(scope){return scope==='system'||scope==='vaults'||scope==='home'||scope==='shared'||String(scope||'').startsWith('team:')}
let backupRefreshTimer=0;
const BACKUP_PROGRESS_REFRESH_MS=5000;
function activeBackupRun(schedule){return (Array.isArray(schedule?.runs)?schedule.runs:[]).find(run=>run.state==='running')||null}
function backupDurationLabel(seconds){if(!Number.isFinite(seconds)||seconds<0)return '';if(seconds>=86400)return `${(seconds/86400).toFixed(1)}일`;if(seconds>=3600)return `${(seconds/3600).toFixed(1)}시간`;if(seconds>=60)return `${Math.max(1,Math.round(seconds/60))}분`;return `${Math.max(1,Math.round(seconds))}초`}
function backupProgressModel(run){
 const p=run?.progress;if(!p)return {known:false,percent:null,fraction:0,label:'진행량 계산 중',metrics:'',eta:''};
 const phase=String(p.phase||''),labels={scanning:'스캔 중',preparing:'백업 준비 중',uploading:'업로드 중',verifying:'검증 중',finalizing:'마무리 중'},label=labels[phase]||'진행 중';
 const filesDone=Math.max(0,Number(p.files_done)||0),filesTotal=p.files_total!==null&&p.files_total!==undefined&&Number.isFinite(Number(p.files_total))?Math.max(0,Number(p.files_total)):null,bytesDone=Math.max(0,Number(p.bytes_done)||0),bytesTotal=p.bytes_total!==null&&p.bytes_total!==undefined&&Number.isFinite(Number(p.bytes_total))?Math.max(0,Number(p.bytes_total)):null;
 let phaseFraction=null,overall=0;
 if(phase==='preparing'){if(bytesTotal!==null)phaseFraction=bytesTotal===0?1:Math.min(1,bytesDone/bytesTotal);else if(filesTotal!==null)phaseFraction=filesTotal===0?1:Math.min(1,filesDone/filesTotal);overall=.05+.20*(phaseFraction??0)}
 else if(phase==='uploading'){if(bytesTotal!==null)phaseFraction=bytesTotal===0?1:Math.min(1,bytesDone/bytesTotal);else if(filesTotal!==null)phaseFraction=filesTotal===0?1:Math.min(1,filesDone/filesTotal);overall=.25+.70*(phaseFraction??0)}
 else if(phase==='verifying')overall=.97;else if(phase==='finalizing')overall=.99;else overall=0;
 const known=phase!=='scanning'&&(phaseFraction!==null||['verifying','finalizing'].includes(phase)),percent=known?Math.max(0,Math.min(99,Math.round(overall*100))):null;
 const pieces=[];if(phase==='uploading'&&bytesTotal!==null)pieces.push(`${fmt(bytesDone)} / ${fmt(bytesTotal)}`);if(filesTotal!==null)pieces.push(`${filesDone.toLocaleString()} / ${filesTotal.toLocaleString()} 파일`);
 let eta='';if(phase==='uploading'&&bytesTotal!==null&&bytesDone>0&&bytesDone<bytesTotal&&Number.isFinite(Number(run.started))){const elapsed=Math.max(1,(Number(p.updated)||Date.now()/1000)-Number(run.started)),speed=bytesDone/elapsed;if(speed>0){eta=backupDurationLabel((bytesTotal-bytesDone)/speed);pieces.push(`${fmt(speed)}/s`);if(eta)pieces.push(`예상 ${eta} 남음`)}}
 return {known,percent,fraction:known?overall:0,label,metrics:pieces.join(' · '),eta};
}
function backupProgressMarkup(run,compact=false){
 const model=backupProgressModel(run),value=model.percent===null?'':` value="${model.percent}"`;return `<div class="backup-progress${compact?' compact':''}" data-phase="${esc(run?.progress?.phase||'unknown')}"><div class="backup-progress-line"><span>${esc(model.label)}${model.percent===null?'':` · ${model.percent}%`}</span>${model.metrics?`<small>${esc(model.metrics)}</small>`:''}</div><progress max="100"${value} aria-label="${esc(model.label)}"></progress></div>`;
}
let recoveryLoadGeneration=0;
async function loadRecoveryEvidence(){
 if(me?.role!=='admin')return;
 const account=me,generation=++recoveryLoadGeneration;
 const current=()=>me===account&&me?.role==='admin'&&generation===recoveryLoadGeneration;
 const list=$('#backupList');if(!list)return;
 let panel=$('#recoveryEvidence');
 if(!panel){
  panel=document.createElement('section');panel.id='recoveryEvidence';panel.className='recovery-evidence';panel.setAttribute('aria-labelledby','recoveryEvidenceHeading');
  const ko=document.documentElement.lang.startsWith('ko');
  panel.innerHTML='<div class="admin-top"><h4 id="recoveryEvidenceHeading">'+(ko?'복구 검증 현황':'Recovery evidence')+'</h4><button type="button" id="refreshRecoveryEvidence">'+(ko?'새로 고침':'Refresh')+'</button></div><div id="recoveryEvidenceBody" aria-live="polite"></div>';
  list.before(panel);$('#refreshRecoveryEvidence').onclick=()=>loadRecoveryEvidence();
 }
 const body=$('#recoveryEvidenceBody');body.setAttribute('aria-busy','true');
 try{
  const value=await json('/api/v2/admin/recovery-evidence');
  if(!current())return;
  body.innerHTML=ShNASRecovery.markup(value,document.documentElement.lang);
 }catch(_){if(current())body.innerHTML=ShNASRecovery.markup(null,document.documentElement.lang);}
 finally{if(current())body.removeAttribute('aria-busy');}
}

async function loadBackups(...args){return dispatchAdminUI('loadBackups',args);}
document.addEventListener('click',event=>{
 if(event.target.id!=='requestRestore')return;
 modal(`<h2 id="modalTitle">${esc(t('backup.restoreAction'))}</h2><form id="restoreRequestForm" class="form"><label>${esc(t('backup.restoreTarget'))}<input name="target" maxlength="255" required autocomplete="off" placeholder="disk:/backups"></label><label>${esc(t('backup.restoreSnapshot'))}<input name="snapshot_id" maxlength="128" pattern="[A-Za-z0-9._-]+" required autocomplete="off"></label><label>${esc(t('backup.restoreMode'))}<select name="mode"><option value="verify">${esc(t('backup.restoreVerify'))}</option><option value="restore">${esc(t('backup.restoreCommit'))}</option></select></label><p class="muted">${esc(t('backup.restoreVerifyHint'))}</p><button class="lime" type="submit">${esc(t('action.continue'))}</button><p id="restoreRequestError" class="error" role="alert"></p></form>`);
 $('#restoreRequestForm').onsubmit=async formEvent=>{
  formEvent.preventDefault();
  const form=formEvent.currentTarget;
  if(form.mode.value==='restore'&&!await confirmAction(t('backup.restoreConfirm')))return;
  try{await post('/api/v2/admin/backups/restore',{v:1,target:form.target.value.trim(),snapshot_id:form.snapshot_id.value.trim(),mode:form.mode.value});$('#modal').close();toast(t('backup.restoreQueued'));loadBackups()}
  catch(error){$('#restoreRequestError').textContent=error.message}
 };
});
document.addEventListener('click',event=>{
 if(event.target.id!=='requestDrill')return;
 modal(`<h2 id="modalTitle">${esc(t('backup.drillAction'))}</h2><form id="drillRequestForm" class="form"><label>${esc(t('backup.restoreTarget'))}<input name="target" maxlength="255" required autocomplete="off" placeholder="disk:/backups"></label><label>${esc(t('backup.restoreSnapshot'))}<input name="snapshot_id" maxlength="128" pattern="[A-Za-z0-9._-]+" required autocomplete="off"></label><p class="muted">${esc(t('backup.drillSubtitle'))}</p><button class="lime" type="submit">${esc(t('action.continue'))}</button><p id="drillRequestError" class="error" role="alert"></p></form>`);
 $('#drillRequestForm').onsubmit=async formEvent=>{formEvent.preventDefault();const form=formEvent.currentTarget;try{await post('/api/v2/admin/backups/drill',{v:1,target:form.target.value.trim(),snapshot_id:form.snapshot_id.value.trim()});$('#modal').close();toast(t('backup.drillQueued'));loadBackups()}catch(error){$('#drillRequestError').textContent=error.message}};
});
const openBackupLocations=()=>loadTools().then(()=>window.shnasBackupLocations.open(()=>loadBackups())).catch(error=>toast(error.message,true));
$('#manageBackupLocations').onclick=openBackupLocations;
function openBackupWizard(preferred=''){
 if(!backupTargets.some(x=>x.ready!==false))return openBackupLocations();
 const homeScopes=adminUsers.filter(u=>['active','password_change_required'].includes(u.state)).map(u=>['home:'+u.id,`${u.username} · ${t('page.files')}`]);
 const scopes=[['__all__','전체 NAS 보호 · 추천'],['system','shNAS 시스템 설정'],['vaults','보안폴더'],...(homeScopes.length?homeScopes:[['home',t('page.files')]]),['shared',scopeName('shared')],...teamFolders.map(f=>['team:'+f.id,f.name])];
 const direct=target=>backupTargets.some(x=>x.target===target&&(x.managed||x.category==='local'&&String(x.name).startsWith('disk:')));
 const targetOptions=backupTargets.filter(x=>x.ready!==false).map(x=>`<option value="${esc(x.target)}"${x.target===preferred?' selected':''}>${esc(backupTargetLabel(x.target))}</option>`).join('');
 modal(`<h2 id="modalTitle">백업 예약 만들기</h2><form id="backupForm" class="form"><label>백업 위치<select name="targetChoice" required>${targetOptions}</select></label><button id="addBackupLocation" type="button">새 위치 연결</button><label id="backupFolderRow">백업 폴더<input name="remotePath" value="shNAS-Backups" maxlength="240" required></label><label>${esc(t('backup.scope'))}<select name="scope">${scopes.map(([value,label])=>`<option value="${esc(value)}">${esc(label)}</option>`).join('')}</select></label><label>${esc(t('backup.interval'))}<select name="interval">${BACKUP_INTERVALS.map(([value,key])=>`<option value="${value}"${value===86400?' selected':''}>${esc(t(key))}</option>`).join('')}</select></label><label>${esc(t('backup.keepLabel'))}<input name="keep" type="number" min="1" max="365" value="7" required></label><p class="muted">저장하면 연결을 먼저 확인합니다. 백업은 암호화·증분 중복제거 형식이며 복구/검증 기능과 동일하게 연동됩니다.</p><button class="lime" type="submit">연결 확인 후 예약 만들기</button><p id="backupError" class="error" role="alert"></p></form>`);
 const form=$('#backupForm');$('#addBackupLocation').onclick=()=>loadTools().then(()=>{$('#modal').close();return openBackupLocations()}).catch(error=>toast(error.message,true));
 // Locations connected here already include their folder.
 const syncFolder=()=>{$('#backupFolderRow').classList.toggle('hidden',direct(form.targetChoice.value))};form.targetChoice.onchange=syncFolder;syncFolder();
 form.onsubmit=async event=>{event.preventDefault();const created=[];try{if(!form.targetChoice.value)throw new Error('백업 위치를 먼저 연결하세요');let target=form.targetChoice.value;if(!direct(target)){const match=String(target).match(/^rclone:\/\/([^/]+)/);if(!match)throw new Error('지원하지 않는 rclone remote입니다');const path=form.remotePath.value.trim().split('/').filter(Boolean).map(encodeURIComponent).join('/');target=`rclone://${match[1]}/${path}`}await post('/api/v2/admin/backup-targets/probe',{v:1,target});let scopesToCreate=[form.scope.value];if(form.scope.value==='__all__'){scopesToCreate=['system','vaults',...homeScopes.map(([value])=>value),'shared',...teamFolders.map(folder=>'team:'+folder.id)]}for(const backupScope of [...new Set(scopesToCreate)]){const result=await post('/api/v2/admin/backups',{v:1,scope:backupScope,target,interval_seconds:Number(form.interval.value),keep_count:Number(form.keep.value)});if(result?.id)created.push(result.id)}$('#modal').close();toast(form.scope.value==='__all__'?'전체 NAS 보호 예약을 만들었습니다':t('backup.created'));loadBackups()}catch(e){for(const id of created.reverse()){try{await request('/api/v2/admin/backups/'+encodeURIComponent(id),{method:'DELETE'})}catch{}}$('#backupError').textContent=e.message}};
}
$('#createBackup').onclick=async()=>{if(!backupTargets.length)await loadBackups();openBackupWizard()};
async function loadMonitor(...args){return dispatchAdminUI('loadMonitor',args);}
$('#refreshMonitor').onclick=loadMonitor;
// Disks are reported, not managed: partitioning and array rebuilds need host
// tooling and would put a destructive operation behind a web button.

// Storage pools live in storage-pools-r266.js.
async function loadPools(...args){return dispatchUI('pools','ShNASPools','loadPools',args);}

async function loadDisks(...args){return dispatchAdminUI('loadDisks',args);}
$('#refreshDisks').onclick=loadDisks;
// Observing needs the SMART feature on; the button says so rather than failing quietly.
$('#observeDisks')?.addEventListener('click',async()=>{
 const status=$('#diskStatus');
 try{
  const d=await post('/api/v2/admin/disks/observe',{v:1});
  const devices=Array.isArray(d.devices)?d.devices:[];
  toast(devices.length?t('disk.observed',devices.length):t('disk.observedNone'));
  loadDisks();
 }catch(e){
  if(status)status.textContent=e.message;
  toast(e.message,true);
 }
});
$('#refreshFeatures').onclick=loadFeatures;
// Retention keeps the appliance budget honest: without it, deleted files and old
// versions quietly consume the quota forever.
async function loadSharedQuota(...args){return dispatchAdminUI('loadSharedQuota',args);}
$('#sharedQuotaForm').onsubmit=async event=>{event.preventDefault();const form=event.currentTarget,gb=Number(String(form.quota_gb.value??'').trim()),status=$('#sharedQuotaStatus'),submit=form.querySelector('button[type="submit"]');if(!Number.isFinite(gb)||gb<0){status.textContent=t('sharedQuota.invalid');return}const bytes=gb===0?0:Math.round(gb*BYTES_PER_GB/1024)*1024;if(!Number.isSafeInteger(bytes)||bytes>(2**50)){status.textContent=t('sharedQuota.invalid');return}submit.disabled=true;try{await post('/api/v2/admin/shared-quota',{v:1,quota_bytes:bytes});await loadSharedQuota();if(scope==='shared')void loadQuota();toast(t('sharedQuota.saved'))}catch(e){status.textContent=e.message}finally{submit.disabled=false}};

// What the last look at the policy found: whether it runs by itself and what it would take now.
let retentionState={automatic:false,overdue:''};
async function loadRetention(...args){return dispatchAdminUI('loadRetention',args);}
$('#retentionForm').onsubmit=async event=>{
 event.preventDefault();
 const form=event.currentTarget;
 try{
  const automatic=form.automatic.checked;
  if(automatic&&!retentionState.automatic&&retentionState.overdue){
   if(!await confirmAction(t('retention.confirmAuto',retentionState.overdue)))return;
  }
  await post('/api/v2/admin/retention',{v:1,automatic,
   trash_days:Number(form.trash_days.value),
   version_keep:Number(form.version_keep.value),
   version_days:Number(form.version_days.value)});
  toast(t('settings.saved'));
  loadRetention();loadRetentionChoice();
 }catch(e){toast(e.message,true)}
};
$('#retentionRun').onclick=async()=>{
 if(!await confirmAction(t('retention.confirmRun',retentionState.overdue)))return;
 try{
  const d=await post('/api/v2/admin/retention/run',{v:1});
  toast(t('retention.swept',d.trash_removed,d.versions_removed,d.shared_removed)+(d.failed?' '+t('retention.failed',d.failed):''),Boolean(d.failed));
  loadRetention();loadQuota();
 }catch(e){toast(e.message,true)}
};
// The advisor states a finding and where to fix it; it never changes settings on
// its own, because every remedy has a tradeoff the operator should choose.
async function loadAdvisor(...args){return dispatchAdminUI('loadAdvisor',args);}
function advisorDetail(finding){
 const d=finding.detail||{};
 const parts=[];
 if(Array.isArray(d.accounts)&&d.accounts.length)parts.push(d.accounts.join(', '));
 else if(typeof d.accounts==='number')parts.push(t('advisor.accountCount',d.accounts));
 if(typeof d.count==='number'&&!Array.isArray(d.accounts))parts.push(t('advisor.itemCount',d.count));
 if(typeof d.days==='number')parts.push(t('advisor.days',d.days));
 return parts.length?' · '+esc(parts.join(' · ')):'';
}
$('#refreshAdvisor').onclick=loadAdvisor;
function openRecoveryKit(){return dispatchUI('kit','ShNASRecoveryKit','open',[]);}
$('#makeRecoveryKit').onclick=openRecoveryKit;
async function loadGuestAccess(...args){return dispatchAdminUI('loadGuestAccess',args);}
function applyGuestButton(enabled){
 const button=$('#guestToggle');
 setSwitch(button,enabled,t('guest.title'));
}
$('#guestToggle').onclick=async()=>{
 const next=$('#guestToggle').getAttribute('aria-checked')!=='true';
 if(next&&!await confirmAction(t('guest.confirmEnable')))return;
 try{
  await post('/api/v2/admin/guest',{v:1,enabled:next});
  applyGuestButton(next);
  toast(t(next?'guest.enabled':'guest.disabled'));
 }catch(e){toast(e.message,true)}
};
function userState(state){return ['active','disabled','password_change_required'].includes(state)?t('user.state.'+state):state}
function userActions(u){const self=u.id===me?.id;modal(`<h2 id="modalTitle">${esc(u.username)}</h2><form id="quotaForm" class="form"><label>${esc(t('admin.quotaBytes'))}<input name="quota" type="number" min="0.01" step="0.01" inputmode="decimal" value="${esc(quotaBytesToGb(u.quota_bytes))}" required></label><p class="muted">${esc(t('admin.quotaGbHint'))}</p><p id="quotaError" class="error" role="alert"></p><button class="lime" type="submit">${esc(t('admin.saveQuota'))}</button></form>${self?'':`<form id="stateForm" class="form"><label>${esc(t('admin.state'))}<select name="state"><option value="active">${esc(t('user.state.active'))}</option><option value="disabled">${esc(t('user.state.disabled'))}</option></select></label><button>${esc(t('admin.changeState'))}</button></form><button id="retire" class="danger">${esc(t('admin.retire'))}</button><button id="purge" class="danger">${esc(t('admin.purge'))}</button>`}<p class="muted">${esc(t('admin.userId'))}: <code>${esc(u.id)}</code></p>`);$('#quotaForm').onsubmit=async e=>{e.preventDefault();const bytes=quotaGbToBytes(e.target.quota.value),error=$('#quotaError'),submit=e.currentTarget.querySelector('button[type="submit"]');if(!bytes){error.textContent=t('admin.quotaInvalid');return}error.textContent='';submit.disabled=true;try{await post(`/api/v2/admin/users/${u.id}/quota`,{quota_bytes:bytes});loadUsers();toast(t('admin.quotaSaved'))}catch(err){error.textContent=err.message}finally{submit.disabled=false}};if(!self){$('#stateForm').state.value=['active','disabled'].includes(u.state)?u.state:'disabled';$('#stateForm').onsubmit=async e=>{e.preventDefault();try{await post(`/api/v2/admin/users/${u.id}/state`,{state:e.target.state.value});$('#modal').close();loadUsers();toast(t('admin.stateChanged'))}catch(err){toast(err.message,true)}};$('#retire').onclick=async()=>{if(await confirmAction(t('admin.confirmRetire')))try{await request(`/api/v2/admin/users/${u.id}`,{method:'DELETE'});$('#modal').close();loadUsers()}catch(e){toast(e.message,true)}}}
 if($('#purge'))$('#purge').onclick=()=>{modal(`<h2 id="modalTitle">${esc(t('admin.purge'))}</h2>`+`<p>${esc(t('admin.purgeWarning',u.username))}</p>`+`<form id="purgeForm" class="form"><label>${esc(t('admin.purgeConfirm'))}`+`<input name="confirm" autocomplete="off" required></label>`+`<button class="danger" type="submit">${esc(t('admin.purge'))}</button>`+`<p id="purgeError" class="error" role="alert"></p></form>`);$('#purgeForm').onsubmit=async event=>{event.preventDefault();if(event.currentTarget.confirm.value.trim()!==u.username){$('#purgeError').textContent=t('admin.purgeMismatch');return}try{await request('/api/v2/admin/users/'+encodeURIComponent(u.id)+'/purge',{method:'DELETE'});$('#modal').close();toast(t('admin.purged'));loadUsers();loadGroups();loadFolders()}catch(error){$('#purgeError').textContent=error.message}};};
 if(!u||me?.role!=='admin')return;
 if(u.id!==me?.id){
  const button=document.createElement('button');
  button.id='resetTotp';button.className='danger';button.textContent=t('admin.totpReset');
  $('#modalBody')?.append(button);
  button.onclick=async()=>{if(!await confirmAction(t('admin.confirmTotpReset',u.username)))return;button.disabled=true;try{const proof=await requestStepUp('admin-totp-reset',u.id);await post(`/api/v2/admin/users/${encodeURIComponent(u.id)}/totp/reset`,{step_up_token:proof});$('#modal').close();loadUsers();toast(t('admin.totpResetDone'))}catch(error){button.disabled=false;if(error.name!=='AbortError')toast(error.message,true)}};
 }
 const ko=locale==='ko',button=document.createElement('button');
 button.type='button';button.id='revokeUserSessions';button.className='danger';
 button.textContent=ko?'모든 기기에서 로그아웃':'Sign out everywhere';
 $('#modalBody')?.append(button);
 button.onclick=async()=>{
  const self=u.id===me?.id;
  if(!await confirmAction(ko?(self?'이 기기를 포함해 내 모든 세션을 끊습니다.':u.username+' 님의 모든 세션을 끊습니다.'):(self?'End every session, including this one?':'End every session for '+u.username+'?')))return;
  button.disabled=true;
  try{const d=await post('/api/v2/admin/users/'+encodeURIComponent(u.id)+'/sessions/revoke',{v:1});$('#modal').close();toast(ko?'세션 '+Number(d.revoked||0)+'개를 끊었습니다.':'Ended '+Number(d.revoked||0)+' session(s).');if(self)showLogin();else loadUsers()}
  catch(failure){button.disabled=false;toast(failure.message,true)}
 };
}
$('#createUser').onclick=()=>{modal(`<h2 id="modalTitle">${esc(t('admin.createUser'))}</h2><form id="createForm" class="form"><label>${esc(t('field.username'))}<input name="username" required></label><label>${esc(t('admin.tempPassword'))}<input name="password" type="password" minlength="8" required></label><label>${esc(t('admin.role'))}<select name="role"><option value="user">user</option><option value="admin">admin</option></select></label><label>${esc(t('admin.quotaBytes'))}<input name="quota" type="number" min="0.01" step="0.01" inputmode="decimal" value="100" required></label><p class="muted">${esc(t('admin.quotaGbHint'))}</p><p id="quotaError" class="error" role="alert"></p><button class="lime" type="submit">${esc(t('admin.create'))}</button></form>`);$('#createForm').onsubmit=async e=>{e.preventDefault();const f=e.target,bytes=quotaGbToBytes(f.quota.value),error=$('#quotaError'),submit=e.currentTarget.querySelector('button[type="submit"]');if(!bytes){error.textContent=t('admin.quotaInvalid');return}error.textContent='';submit.disabled=true;try{await post('/api/v2/admin/users',{username:f.username.value,password:f.password.value,role:f.role.value,quota_bytes:bytes});$('#modal').close();loadUsers();toast(t('admin.userCreated'))}catch(err){error.textContent=err.message}finally{submit.disabled=false}}};
// Feature flags decide whether uploads, the gallery and WebDAV are reachable.
async function loadFeatures(...args){return dispatchAdminUI('loadFeatures',args);}
async function loadDashboard(...args){return dispatchAdminUI('loadDashboard',args);}
async function loadAudit(...args){return dispatchAdminUI('loadAudit',args);}$('#exportAudit').onclick=()=>{location.href='/api/v2/audit.csv?limit=100'};

// ---------------------------------------------------------------------------
// App store and antivirus.
//
// The core ships files, sharing, WebDAV and recovery. Editors, viewers and the
// virus scanner are apps: an operator installs one, points it at a sidecar and
// grants only the capabilities that app declared. Nothing here loads code into
// the browser or the server; it only records where a sidecar lives.

function ensureAppsSection(){
 if($('#appsSection'))return true;
 const anchor=$('#auditHeading')?.closest('.admin-section');
 if(!anchor)return false;
 anchor.insertAdjacentHTML('beforebegin',
  '<section id="appsSection" class="admin-section" aria-labelledby="appsHeading">'+
  '<div class="admin-top"><div><h3 id="appsHeading" data-i18n="apps.title"></h3>'+
  '<p class="muted" data-i18n="apps.subtitle"></p></div>'+
  '<button id="refreshApps" data-i18n="action.retry"></button></div>'+
  '<p id="appsStatus" class="muted" role="status"></p>'+
  '<div id="appsList" class="app-grid"></div></section>'+
  '<section id="avSection" class="admin-section" aria-labelledby="avHeading">'+
  '<div class="admin-top"><div><h3 id="avHeading" data-i18n="av.title"></h3>'+
  '<p class="muted" data-i18n="av.subtitle"></p></div></div>'+
  '<p id="avStatus" class="muted" role="status"></p>'+
  '<form id="avRescanForm" class="filter-bar"><label><span data-i18n="av.rescanScope"></span>'+
  '<input name="namespace" maxlength="128" placeholder="home:USERID" required></label>'+
  '<button data-i18n="av.rescan"></button></form>'+
  '<div id="avList" class="lifecycle-list"></div>'+
  '<p id="avEmpty" class="muted hidden" data-i18n="av.none"></p></section>');
 applyLocale();
 $('#refreshApps').onclick=()=>{loadApps();loadAntivirus()};
 $('#avRescanForm').onsubmit=async event=>{
  event.preventDefault();
  const form=event.currentTarget,submit=form.querySelector('button');
  submit.disabled=true;
  try{
   const result=await post('/api/v2/admin/antivirus/rescan',{v:1,namespace:form.namespace.value.trim()});
   toast(t('av.rescanQueued',Number(result?.queued)||0));
   loadAntivirus();
  }catch(failure){$('#avStatus').textContent=failure.message}
  finally{submit.disabled=false}
 };
 return true;
}

function capabilityChips(list){
 if(!Array.isArray(list)||!list.length)return '';
 return '<div class="app-caps">'+list.map(cap=>'<span class="app-cap">'+esc(t('apps.cap.'+cap)||cap)+'</span>').join('')+'</div>';
}

function appPermissionControls(app){
 const selected=new Set(app.installed&&Array.isArray(app.granted)?app.granted:[]);
 const caps=Array.isArray(app.capabilities)?app.capabilities:[];
 return '<fieldset class="app-permissions"><legend>'+esc(t('apps.grants'))+'</legend><p class="muted">'+esc(t('apps.grantsHint'))+'</p>'+caps.map(cap=>'<label class="app-permission"><input type="checkbox" name="capability" value="'+esc(cap)+'"'+(selected.has(cap)?' checked':'')+'><span>'+esc(t('apps.cap.'+cap)||cap)+'</span></label>').join('')+'</fieldset>';
}
let appsLoadGeneration=0;
async function loadApps(...args){return dispatchAdminUI('loadApps',args);}

async function loadAntivirus(...args){return dispatchAdminUI('loadAntivirus',args);}

// Media player strings. The player is first-party, so its controls need labels in
// both languages rather than relying on the browser's own localised chrome.

// Clear privileged recovery evidence before a logout transition; late responses are account-fenced.
document.addEventListener('click',event=>{if(event.target.closest?.('#accountSignOut,#logout,[data-action="logout"]')){recoveryLoadGeneration++;document.getElementById('recoveryEvidence')?.remove();}});
