(()=>{'use strict';if(window.ShNASAdminPanels)return;
/* Loaded on demand. Original async administration implementations; server permissions remain authoritative. */
async function loadOidcAdmin(){
 ensureOidcAdminSection();const section=$('#oidcAdminSection');if(!section)return;
 try{
  const [data,users]=await Promise.all([json('/api/v2/admin/oidc'),adminUsers.length?Promise.resolve({users:adminUsers}):json('/api/v2/admin/users')]);if(data?.v!==1||typeof data.enabled!=='boolean'||!Array.isArray(data.links))throw Error(t('error.badResponse',t('oidc.adminTitle')));
  section.classList.toggle('hidden',!data.enabled);if(!data.enabled)return;adminUsers=Array.isArray(users.users)?users.users:adminUsers;
  $('#oidcAdminSummary').textContent=`${data.issuer} · ${t('oidc.autoProvision')}: ${data.auto_provision?t('feature.on'):t('feature.off')}${data.required_group?` · ${t('oidc.requiredGroup')}: ${data.required_group}`:''}`;
  const form=$('#oidcAdminLinkForm');form.user_id.innerHTML=adminUsers.filter(user=>user.guest!==true&&user.state==='active').map(user=>`<option value="${esc(user.id)}">${esc(user.username)}</option>`).join('');
  rowList('#oidcAdminLinks',data.links,link=>`<article class="lifecycle-row"><div><b>${esc(link.username)}</b><small>${esc(link.subject_hint)}${link.email?` · ${esc(link.email)}`:''}${link.last_login?` · ${esc(t('oidc.lastLogin',dateTime(link.last_login)))}`:''}</small></div><button class="danger" data-oidc-unlink="${esc(link.user_id)}" data-oidc-name="${esc(link.username)}">${esc(t('oidc.unlink'))}</button></article>`);
  for(const button of $$('[data-oidc-unlink]'))button.onclick=async()=>{if(!await confirmAction(t('oidc.unlinkConfirm',button.dataset.oidcName)))return;button.disabled=true;try{await request(`/api/v2/admin/oidc/links/${encodeURIComponent(button.dataset.oidcUnlink)}`,{method:'DELETE'});toast(t('oidc.unlinked'));loadOidcAdmin()}catch(error){button.disabled=false;$('#oidcAdminStatus').textContent=error.message}};
  form.onsubmit=async event=>{event.preventDefault();const submit=form.querySelector('button[type="submit"]');submit.disabled=true;try{await post('/api/v2/admin/oidc/links',{v:1,user_id:form.user_id.value,subject:form.subject.value.trim()});form.subject.value='';toast(t('oidc.saved'));loadOidcAdmin()}catch(error){$('#oidcAdminStatus').textContent=error.message}finally{submit.disabled=false}};
 }catch(error){section.classList.remove('hidden');$('#oidcAdminStatus').textContent=error.message}
}

async function loadLdapAdmin(){
 ensureLdapAdminSection();const section=$('#ldapAdminSection');if(!section)return;
 try{const [data,users]=await Promise.all([json('/api/v2/admin/ldap'),adminUsers.length?Promise.resolve({users:adminUsers}):json('/api/v2/admin/users')]);if(data?.v!==1||typeof data.enabled!=='boolean'||!Array.isArray(data.links))throw Error(t('error.badResponse',t('ldap.adminTitle')));section.classList.toggle('hidden',!data.enabled);if(!data.enabled)return;adminUsers=Array.isArray(users.users)?users.users:adminUsers;$('#ldapAdminSummary').textContent=`${data.label} · ${data.directory_id} · ${t('ldap.autoProvision')}: ${data.auto_provision?t('feature.on'):t('feature.off')}${data.required_group?` · ${t('ldap.requiredGroup')}: ${data.required_group}`:''}`;const form=$('#ldapAdminLinkForm');form.user_id.innerHTML=adminUsers.filter(user=>user.guest!==true&&user.state==='active').map(user=>`<option value="${esc(user.id)}">${esc(user.username)}</option>`).join('');rowList('#ldapAdminLinks',data.links,link=>`<article class="lifecycle-row"><div><b>${esc(link.username)}</b><small>${esc(link.directory_username)} · ${esc(link.subject_hint)}${link.email?` · ${esc(link.email)}`:''}${link.last_verified?` · ${esc(t('ldap.lastLogin',dateTime(link.last_verified)))}`:''}</small></div><button class="danger" data-ldap-unlink="${esc(link.user_id)}" data-ldap-name="${esc(link.username)}">${esc(t('ldap.unlink'))}</button></article>`);for(const button of $$('[data-ldap-unlink]'))button.onclick=async()=>{if(!await confirmAction(t('ldap.unlinkConfirm',button.dataset.ldapName)))return;button.disabled=true;try{await request(`/api/v2/admin/ldap/links/${encodeURIComponent(button.dataset.ldapUnlink)}`,{method:'DELETE'});toast(t('ldap.unlinked'));loadLdapAdmin()}catch(error){button.disabled=false;$('#ldapAdminStatus').textContent=error.message}};form.onsubmit=async event=>{event.preventDefault();const submit=form.querySelector('button[type="submit"]');submit.disabled=true;try{await post('/api/v2/admin/ldap/links',{v:1,user_id:form.user_id.value,directory_username:form.directory_username.value.trim()});form.directory_username.value='';toast(t('ldap.saved'));loadLdapAdmin()}catch(error){$('#ldapAdminStatus').textContent=error.message}finally{submit.disabled=false}}
 }catch(error){section.classList.remove('hidden');$('#ldapAdminStatus').textContent=error.message}
}

async function loadUsers(){const generation=sessionGeneration;try{const d=await json('/api/v2/admin/users',{sessionGeneration:generation});if(generation!==sessionGeneration||$('#adminPage').classList.contains('hidden'))return;const users=d.users||[];$('#users').innerHTML=users.length?users.map(u=>`<article class="user"><div><b>${esc(u.username)}</b><small>${esc(u.id)}</small>${userBadges(u)}</div><div>${esc(u.role)}</div><div>${esc(quotaBytesToGb(u.quota_bytes))} GB</div><div>${esc(u.state)}</div><button data-user="${esc(u.id)}">${esc(t('admin.manage'))}</button></article>`).join(''):`<div class="empty">${esc(t('admin.noUsers'))}</div>`;$$('[data-user]').forEach(b=>b.onclick=()=>userActions(users.find(u=>u.id===b.dataset.user)))}catch(e){if(generation===sessionGeneration)toast(e.message,true)}}

async function loadSignups(){
 const status=$('#signupStatus');
 try{
  const d=await json('/api/v2/admin/signups');
  const rows=Array.isArray(d.signups)?d.signups:[];
  rowList('#signupList',rows,x=>`<article class="lifecycle-row"><div><b>${esc(x.username)}</b>`
   +`<small>${esc(t('admin.requestedAt'))} ${dateTime(x.requested)}</small></div>`
   +`<button class="lime" data-approve="${esc(x.id)}">${esc(t('admin.approve'))}</button>`
   +`<button class="quiet" data-reject="${esc(x.id)}">${esc(t('admin.reject'))}</button></article>`);
  $('#signupEmpty').classList.toggle('hidden',!!rows.length);
  if(status)status.textContent='';
  const decide=async(ident,decision)=>{
   try{
    await post('/api/v2/admin/signups/decide',{v:1,id:ident,decision});
    toast(t(decision==='approve'?'admin.signupApproved':'admin.signupRejected'));
    loadSignups();
    if(decision==='approve')loadUsers();
   }catch(error){toast(error.message,true)}
  };
  $$('[data-approve]').forEach(b=>b.onclick=()=>decide(b.dataset.approve,'approve'));
  $$('[data-reject]').forEach(b=>b.onclick=()=>decide(b.dataset.reject,'reject'));
 }catch(e){
  if(status)status.textContent=e.message;
  $('#signupEmpty').classList.add('hidden');
 }
}

async function loadPasswordResets(){
 const status=$('#resetStatus');
 if(!$('#resetList'))return;
 try{
  const d=await json('/api/v2/admin/password-resets');
  const rows=Array.isArray(d.password_resets)?d.password_resets:[];
  rowList('#resetList',rows,x=>{
   const approved=x.state==='approved';
   // An approved row is deliberately terminal here: the one-time token was shown at
   // approval and cannot be produced again, so offering the buttons would imply an
   // action that no longer exists.
   const meta=approved
    ?'<small>'+esc(t('admin.resetApprovedWaiting'))+' \u00b7 '+esc(dateTime(x.token_expires))+'</small>'
    :'<small>'+esc(t('admin.requestedAt'))+' '+esc(dateTime(x.requested))+(x.requested_ip?' \u00b7 '+esc(x.requested_ip):'')+'</small>';
   const reason=x.reason?'<small class="muted">'+esc(x.reason)+'</small>':'';
   const actions=approved
    ?'<span class="pill">'+esc(t('admin.resetApproved'))+'</span>'
    :'<button class="lime" data-reset-approve="'+esc(x.id)+'">'+esc(t('admin.approve'))+'</button>'
     +'<button class="quiet" data-reset-reject="'+esc(x.id)+'">'+esc(t('admin.reject'))+'</button>';
   return '<article class="lifecycle-row"><div><b>'+esc(x.username)+'</b>'+meta+reason+'</div>'+actions+'</article>';
  });
  $('#resetEmpty').classList.toggle('hidden',!!rows.length);
  if(status)status.textContent='';
  const decide=async(ident,approve)=>{
   try{
    const result=await post('/api/v2/admin/password-resets/'+encodeURIComponent(ident)+'/'+(approve?'approve':'reject'),{v:1});
    if(approve&&result&&result.token){
     // The token exists in exactly one place now: this dialog. Closing it without
     // copying means the request has to be rejected and raised again, so copy is the
     // primary action and the value stays selectable as a fallback.
     modal('<h2 id="modalTitle">'+esc(t('admin.resetTokenTitle'))+'</h2>'
      +'<p class="muted">'+esc(t('admin.resetTokenHint').replace('{user}',result.username||''))+'</p>'
      +'<p><input id="resetTokenValue" type="text" readonly value="'+esc(result.token)+'" style="width:100%"></p>'
      +'<div class="modal-actions"><button id="resetTokenCopy" class="lime" type="button">'+esc(t('admin.resetTokenCopy'))+'</button></div>');
     const field=$('#resetTokenValue');
     if(field)field.select();
     const copy=$('#resetTokenCopy');
     if(copy)copy.onclick=async()=>{
      try{await navigator.clipboard.writeText(result.token);toast(t('admin.resetTokenCopied'))}
      catch{if(field)field.select();toast(t('admin.resetTokenCopyManual'),true)}
     };
    }else{
     toast(t(approve?'admin.resetApprovedToast':'admin.resetRejectedToast'));
    }
    loadPasswordResets();
   }catch(error){toast(error.message,true)}
  };
  $$('[data-reset-approve]').forEach(b=>b.onclick=()=>decide(b.dataset.resetApprove,true));
  $$('[data-reset-reject]').forEach(b=>b.onclick=()=>decide(b.dataset.resetReject,false));
 }catch(e){
  if(status)status.textContent=e.message;
  const empty=$('#resetEmpty');if(empty)empty.classList.add('hidden');
 }
}

function groupCapacity(g){
 const used=fmt(Math.max(0,Number(g.usage_bytes)||0));
 return g.quota_bytes?`${used} / ${fmt(g.quota_bytes)}`:t('folder.unlimitedUsage',used);
}
function openGroupQuota(g){
 if(!g)return;
 const current=g.quota_bytes?Math.round(g.quota_bytes/1024**3*100)/100:0;
 modal(`<h2 id="modalTitle">${esc(g.name)}</h2><p class="muted">${esc(t('group.limitHint'))}</p>`
  +`<form id="groupQuotaForm" class="form"><label><span>${esc(t('folder.limitGb'))}</span>`
  +`<input name="gb" type="number" min="0" step="0.01" inputmode="decimal" value="${current}" autofocus></label>`
  +`<p class="muted">${esc(t('folder.currentUsage',fmt(Math.max(0,Number(g.usage_bytes)||0))))}</p>`
  +`<button class="lime">${esc(t('action.save'))}</button></form><p id="groupQuotaError" class="error" role="alert"></p>`);
 $('#groupQuotaForm').onsubmit=async event=>{
  event.preventDefault();const gb=Number(event.currentTarget.gb.value);
  if(!Number.isFinite(gb)||gb<0){$('#groupQuotaError').textContent=t('error.invalid-group-quota');return}
  try{await post('/api/v2/admin/groups/quota',{v:1,group_id:g.id,quota_bytes:Math.round(gb*1024**3/1024)*1024});$('#modal').close();toast(t('settings.saved'));loadGroups();}
  catch(e){$('#groupQuotaError').textContent=e.message}
 };
}
async function loadGroups(){
 const status=$('#groupStatus');
 try{
  const [groups,users]=await Promise.all([json('/api/v2/admin/groups'),json('/api/v2/admin/users')]);
  adminGroups=Array.isArray(groups.groups)?groups.groups:[];
  adminUsers=Array.isArray(users.users)?users.users:[];
  rowList('#groupList',adminGroups,g=>`<article class="lifecycle-row"><div><b>${esc(g.name)}</b>`
   +`<small>${esc(t('admin.memberCount',g.members.length))} · ${esc(groupCapacity(g))}</small></div>`
   +`<button data-members="${esc(g.id)}">${esc(t('admin.members'))}</button>`
   +`<button data-group-quota="${esc(g.id)}">${esc(t('folder.limit'))}</button>`
   +`<button class="quiet danger" data-drop-group="${esc(g.id)}">${esc(t('admin.delete'))}</button></article>`);
  $('#groupEmpty').classList.toggle('hidden',!!adminGroups.length);
  if(status)status.textContent='';
  $$('[data-members]').forEach(b=>b.onclick=()=>openGroupMembers(b.dataset.members));
  $$('[data-group-quota]').forEach(b=>b.onclick=()=>openGroupQuota(adminGroups.find(g=>g.id===b.dataset.groupQuota)));
  $$('[data-drop-group]').forEach(b=>b.onclick=async()=>{
   try{await request('/api/v2/admin/groups/'+b.dataset.dropGroup,{method:'DELETE'});toast(t('admin.groupDeleted'));loadGroups();loadFolders()}
   catch(e){toast(e.message,true)}
  });
 }catch(e){if(status)status.textContent=e.message}
}

async function loadBackups(refreshTargets=true){
 loadRecoveryEvidence();
 const status=$('#backupStatus');
 try{
  const [d,targetData]=await Promise.all([json('/api/v2/admin/backups'),refreshTargets?json('/api/v2/admin/backup-targets').catch(()=>({targets:backupTargets})):Promise.resolve({targets:backupTargets})]);
  backupTargets=Array.isArray(targetData.targets)?targetData.targets:backupTargets;
  ensureRestorePanel();
  const rows=Array.isArray(d.schedules)?d.schedules:[];
  const restores=Array.isArray(d.restores)?d.restores:[];
  const drills=Array.isArray(d.drills)?d.drills:[];
  const intervalLabel=seconds=>{
   const match=BACKUP_INTERVALS.find(([value])=>value===seconds);
   return match?t(match[1]):t('backup.everyHours',Math.round(seconds/3600));
  };
  const backupScopeLabel=x=>{if(x.scope==='system')return 'shNAS 시스템 설정';if(x.scope==='vaults')return '보안폴더';if(x.scope==='home'){const u=adminUsers.find(user=>user.id===x.source_owner_id);return `${u?.username||x.source_owner_id||'home'} · ${t('page.files')}`}if(x.scope==='shared')return 'Shared';if(x.scope?.startsWith('team:'))return teamFolders.find(folder=>'team:'+folder.id===x.scope)?.name||x.scope;return x.scope||''};
  const msLabel=value=>Number.isFinite(value)?(value>=1000?`${(value/1000).toFixed(value>=10000?1:2)}s`:`${value}ms`):'—';
  const secLabel=value=>Number.isFinite(value)?(value>=86400?`${(value/86400).toFixed(1)}d`:value>=3600?`${(value/3600).toFixed(1)}h`:value>=60?`${(value/60).toFixed(1)}m`:`${value}s`):'—';
  const latestSucceeded=x=>(Array.isArray(x.runs)?x.runs:[]).find(run=>run.state==='succeeded'&&!run.pruned&&run.snapshot_id);
  const bucketKey=x=>`${x.target}\u0000${x.interval_seconds}\u0000${x.keep_count}`;
  const buckets=new Map();
  rows.forEach(x=>{const key=bucketKey(x);if(!buckets.has(key))buckets.set(key,[]);buckets.get(key).push(x)});
  const memberToBundle=new Map();
  for(const [key,bucket] of buckets){
   const uniqueBySource=new Map();
   for(const x of bucket){const identity=`${x.scope}\u0000${x.source_owner_id||''}`;if(!uniqueBySource.has(identity))uniqueBySource.set(identity,x)}
   const unique=[...uniqueBySource.values()].filter(x=>x.last_state!=='source-owner-purged');
   if(!unique.some(x=>x.scope==='system')||!unique.some(x=>x.scope==='vaults')||!unique.some(x=>x.scope==='shared')||!unique.some(x=>x.scope==='home'))continue;
   const rank=x=>x.scope==='system'?0:x.scope==='vaults'?1:x.scope==='home'?2:x.scope==='shared'?3:x.scope?.startsWith('team:')?4:5;
   const members=unique.filter(x=>matchesEntireBackupScopeValue(x.scope)).sort((a,b)=>rank(a)-rank(b)||backupScopeLabel(a).localeCompare(backupScopeLabel(b)));
   if(members.length<4)continue;
   const bundle={kind:'bundle',key,members,target:members[0].target,interval_seconds:members[0].interval_seconds,keep_count:members[0].keep_count};
   members.forEach(member=>memberToBundle.set(member.id,bundle));
  }
  const backupViews=[],emittedBundles=new Set();
  for(const x of rows){const bundle=memberToBundle.get(x.id);if(bundle){if(!emittedBundles.has(bundle.key)){backupViews.push(bundle);emittedBundles.add(bundle.key)}}else backupViews.push({kind:'single',item:x})}
  rowList('#backupList',backupViews,view=>{
   if(view.kind==='bundle'){
    const members=view.members,ids=members.map(x=>x.id).join(','),allEnabled=members.every(x=>x.enabled),runningMembers=members.map(x=>[x,activeBackupRun(x)]).filter(([,run])=>run),anyRunning=runningMembers.length>0;
    const lastRuns=members.map(x=>Number(x.last_run)).filter(Number.isFinite),latestRun=lastRuns.length?Math.max(...lastRuns):null,failed=members.filter(x=>x.last_state==='failed').length,completed=members.filter(x=>x.last_state==='succeeded').length;
    const activeFractions=runningMembers.reduce((sum,[,run])=>sum+backupProgressModel(run).fraction,0),bundlePercent=Math.max(0,Math.min(100,Math.round(((completed+activeFractions)/Math.max(1,members.length))*100)));
    const activeModel=runningMembers.length===1?backupProgressModel(runningMembers[0][1]):null,bundleState=anyRunning?`진행 중 · ${completed} / ${members.length} 완료 · ${bundlePercent}%${activeModel?.eta?` · 예상 ${activeModel.eta} 남음`:''}`:failed?`${failed}개 항목 최근 백업 실패`:latestRun?`최근 실행 ${dateTime(latestRun)}`:t('backup.never');
    const details=members.map(x=>{const latest=latestSucceeded(x),running=activeBackupRun(x),state=x.last_state?`${t('backup.state.'+x.last_state,x.last_state)}${x.last_run?' · '+dateTime(x.last_run):''}`:t('backup.never');return `<div class="backup-bundle-item"><div class="backup-bundle-item-main"><span>${esc(backupScopeLabel(x))}</span><small>${esc(state)}${x.enabled?'':' · 일시 중지'}</small>${running?backupProgressMarkup(running,true):''}</div><div class="backup-bundle-item-actions">${latest?`<button data-verify-backup data-target="${esc(x.target)}" data-snapshot="${esc(latest.snapshot_id)}">검증</button><button data-drill-backup data-target="${esc(x.target)}" data-snapshot="${esc(latest.snapshot_id)}">복구 테스트</button>${['system','vaults'].includes(x.scope)?'':`<button data-restore-backup data-target="${esc(x.target)}" data-snapshot="${esc(latest.snapshot_id)}">복구</button>`}`:''}</div></div>`}).join('');
    const bundleProgress=anyRunning?`<div class="backup-progress backup-bundle-progress"><div class="backup-progress-line"><span>${esc(bundleState)}</span></div><progress max="100" value="${bundlePercent}" aria-label="전체 NAS 보호 진행률 ${bundlePercent}%"></progress></div>`:'';
    return `<article class="lifecycle-row backup-bundle-row"><div class="backup-bundle-main"><b>전체 NAS 보호</b><small>${esc(backupTargetLabel(view.target))} · ${esc(intervalLabel(view.interval_seconds))} · ${esc(t('backup.keep',view.keep_count))} · 구성 ${members.length}개 · ${esc(bundleState)}</small>${bundleProgress}<details class="backup-bundle-details"><summary>세부 항목 ${members.length}개 보기</summary><div class="backup-bundle-items">${details}</div></details></div><div class="backup-bundle-actions"><button data-run-backup-bundle="${esc(ids)}"${allEnabled?'':' disabled'}>${esc(t('backup.runNow'))}</button><button data-toggle-backup-bundle="${esc(ids)}" aria-pressed="${allEnabled}">${esc(allEnabled?t('backup.pause'):t('backup.resume'))}</button><button class="quiet danger" data-drop-backup-bundle="${esc(ids)}"${anyRunning?' disabled':''}>${esc(t('admin.delete'))}</button></div></article>`;
   }
   const x=view.item,latest=latestSucceeded(x),running=activeBackupRun(x),sourceUnavailable=x.last_state==='source-owner-purged';return `<article class="lifecycle-row"><div><b>${esc(backupTargetLabel(x.target))}</b>`
    +`<small>${esc(backupScopeLabel(x))} · ${esc(intervalLabel(x.interval_seconds))} · ${esc(t('backup.keep',x.keep_count))}`
    +` · ${esc(x.last_state?t('backup.last',t('backup.state.'+x.last_state),dateTime(x.last_run)):t('backup.never'))}</small>${running?backupProgressMarkup(running):''}</div>`
    +`<button data-run-backup="${esc(x.id)}"${x.enabled&&!sourceUnavailable?'':' disabled'}>${esc(t('backup.runNow'))}</button>`
    +(latest?`<button data-verify-backup data-target="${esc(x.target)}" data-snapshot="${esc(latest.snapshot_id)}">검증</button><button data-drill-backup data-target="${esc(x.target)}" data-snapshot="${esc(latest.snapshot_id)}">복구 테스트</button>${['system','vaults'].includes(x.scope)?'':`<button data-restore-backup data-target="${esc(x.target)}" data-snapshot="${esc(latest.snapshot_id)}">복구</button>`}`:'')
    +`<button data-toggle-backup="${esc(x.id)}" aria-pressed="${x.enabled}"${sourceUnavailable?' disabled':''}>${esc(x.enabled?t('backup.pause'):t('backup.resume'))}</button>`
    +`<button class="quiet danger" data-drop-backup="${esc(x.id)}">${esc(t('admin.delete'))}</button></article>`;
  });
  $('#backupEmpty').classList.toggle('hidden',!!rows.length);
  rowList('#restoreList',restores,x=>`<article class="lifecycle-row"><div><b>${esc(x.snapshot_id)}</b><small>${esc(x.target)} · ${esc(t('backup.restoreMode'))}: ${esc(x.mode==='verify'?t('backup.restoreVerify'):t('backup.restoreCommit'))} · ${esc(t('backup.restoreState.'+x.state,x.state))} · ${dateTime(x.created)}${x.detail?` · ${esc(x.detail)}`:''}</small></div></article>`);
  $('#restoreEmpty').classList.toggle('hidden',!!restores.length);
  rowList('#drillList',drills,x=>`<article class="lifecycle-row"><div><b>${esc(x.snapshot_id)}</b><small>${esc(x.target)} · ${esc(t('backup.restoreState.'+x.state,x.state))} · ${dateTime(x.created)}${Number.isFinite(x.rpo_seconds)?` · ${esc(t('backup.drillRpo',secLabel(x.rpo_seconds)))}`:''}${Number.isFinite(x.rto_ms)?` · ${esc(t('backup.drillRto',msLabel(x.rto_ms)))}`:''}${Number.isFinite(x.verify_ms)?` · ${esc(t('backup.drillVerify',msLabel(x.verify_ms)))}`:''}${Number.isFinite(x.restore_ms)?` · ${esc(t('backup.drillRestore',msLabel(x.restore_ms)))}`:''}${x.detail?` · ${esc(x.detail)}`:''}</small></div></article>`);
  $('#drillEmpty').classList.toggle('hidden',!!drills.length);
  if(status)status.textContent='';
  if(backupRefreshTimer){clearTimeout(backupRefreshTimer);backupRefreshTimer=0}if(currentPage==='admin'&&rows.some(x=>activeBackupRun(x)))backupRefreshTimer=setTimeout(()=>loadBackups(false),BACKUP_PROGRESS_REFRESH_MS);
  $$('[data-run-backup-bundle]').forEach(b=>b.onclick=async()=>{
   const ids=(b.dataset.runBackupBundle||'').split(',').filter(Boolean);b.disabled=true;
   try{for(const id of ids)await post('/api/v2/admin/backups/run',{v:1,id});toast('전체 NAS 백업을 실행 대기열에 넣었습니다');loadBackups()}
   catch(e){toast(e.message,true);loadBackups()}
  });
  $$('[data-toggle-backup-bundle]').forEach(b=>b.onclick=async()=>{
   const ids=(b.dataset.toggleBackupBundle||'').split(',').filter(Boolean),enabled=b.getAttribute('aria-pressed')!=='true';b.disabled=true;
   try{for(const id of ids)await post('/api/v2/admin/backups/toggle',{v:1,id,enabled});toast(enabled?'전체 NAS 백업을 재개했습니다':'전체 NAS 백업을 일시 중지했습니다');loadBackups()}
   catch(e){toast(e.message,true);loadBackups()}
  });
  $$('[data-drop-backup-bundle]').forEach(b=>b.onclick=async()=>{
   if(!await confirmAction('전체 NAS 보호 예약을 삭제할까요?\n내부 예약만 삭제되고 이미 저장된 백업 데이터는 유지됩니다.'))return;
   const ids=(b.dataset.dropBackupBundle||'').split(',').filter(Boolean);b.disabled=true;
   try{for(const id of ids)await request('/api/v2/admin/backups/'+encodeURIComponent(id),{method:'DELETE'});toast('전체 NAS 보호 예약을 삭제했습니다');loadBackups()}
   catch(e){toast(e.message,true);loadBackups()}
  });
  $$('[data-run-backup]').forEach(b=>b.onclick=async()=>{
   try{await post('/api/v2/admin/backups/run',{v:1,id:b.dataset.runBackup});toast(t('backup.runQueued'));loadBackups()}
   catch(e){toast(e.message,true)}
  });
  $$('[data-verify-backup]').forEach(b=>b.onclick=async()=>{try{await post('/api/v2/admin/backups/restore',{v:1,target:b.dataset.target,snapshot_id:b.dataset.snapshot,mode:'verify'});toast('백업 검증을 시작했습니다');loadBackups()}catch(e){toast(e.message,true)}});
  $$('[data-drill-backup]').forEach(b=>b.onclick=async()=>{try{await post('/api/v2/admin/backups/drill',{v:1,target:b.dataset.target,snapshot_id:b.dataset.snapshot});toast('격리 복구 테스트를 시작했습니다');loadBackups()}catch(e){toast(e.message,true)}});
  $$('[data-restore-backup]').forEach(b=>b.onclick=async()=>{if(!await confirmAction(t('backup.restoreConfirm')))return;try{await post('/api/v2/admin/backups/restore',{v:1,target:b.dataset.target,snapshot_id:b.dataset.snapshot,mode:'restore'});toast(t('backup.restoreQueued'));loadBackups()}catch(e){toast(e.message,true)}});
  $$('[data-toggle-backup]').forEach(b=>b.onclick=async()=>{
   const enabled=b.getAttribute('aria-pressed')!=='true';
   try{await post('/api/v2/admin/backups/toggle',{v:1,id:b.dataset.toggleBackup,enabled});loadBackups()}
   catch(e){toast(e.message,true)}
  });
  $$('[data-drop-backup]').forEach(b=>b.onclick=async()=>{
   try{await request('/api/v2/admin/backups/'+b.dataset.dropBackup,{method:'DELETE'});toast(t('backup.deleted'));loadBackups()}
   catch(e){toast(e.message,true)}
  });
 }catch(e){if(status)status.textContent=e.message}
}

async function loadMonitor(){
 const status=$('#monitorStatus');
 try{
  const d=await json('/api/v2/admin/monitor');
  let o=null;
  try{o=await json('/api/v2/admin/observability')}catch(_){/* r90 fallback while the Phase 7 endpoint is not deployed */}
  const cards=[];
  if(Array.isArray(d.load)&&d.load.length)
   cards.push([t('monitor.load'),d.load.map(v=>v.toFixed(2)).join(' / '),t('monitor.loadHint',d.cpu_count)]);
  if(d.memory&&d.memory.total)
   cards.push([t('monitor.memory'),`${fmt(d.memory.used)} / ${fmt(d.memory.total)}`,
    t('monitor.memoryFree',fmt(d.memory.available))]);
  if(d.storage_health?.status){
   const state=String(d.storage_health.status||'unknown');
   cards.push([t('monitor.storageHealth'),t('disk.health.'+state),t('monitor.storageHealthHint'),state!=='ok']);
  }
  for(const volume of d.storage||[])
   cards.push([t('monitor.storage'),`${volume.percent}%`,
    t('monitor.storageFree',fmt(volume.free)),volume.warning]);
  if(typeof d.uptime==='number')
   cards.push([t('monitor.uptime'),t('monitor.days',Math.floor(d.uptime/86400)),
    t('monitor.hours',Math.floor(d.uptime%86400/3600))]);
  if(o&&typeof o==='object'){
   const opsState=String(o.status||'unknown'),age=Math.max(0,Number(o.server_age)||0),external=Boolean(o.alert_delivery?.external_webhook_configured);
   cards.push([t('monitor.opsStatus'),t('monitor.ops.'+opsState),t('monitor.opsHint',age,external?t('monitor.externalAlert'):t('monitor.localJournal')),opsState!=='ok'||Boolean(o.stale)]);
   const backup=o.database?.backups?.latest_run,activeBackups=Array.isArray(o.database?.backups?.active_schedules)?o.database.backups.active_schedules.length:0;
   cards.push([t('monitor.backup'),backup?t('backup.state.'+String(backup.state||'queued')):t('monitor.backupNone'),activeBackups?t('monitor.activeSchedules',activeBackups):t('monitor.backupNone'),Boolean(backup&&backup.state==='failed')]);
   const drill=o.database?.restore_drills?.latest;
   cards.push([t('monitor.drill'),drill?t('backup.state.'+String(drill.state||'queued')):t('monitor.drillNone'),drill&&Number.isFinite(Number(drill.rto_ms))?`RTO ${Number(drill.rto_ms)} ms`:t('monitor.drillNone'),Boolean(drill&&drill.state==='failed')]);
   const services=Array.isArray(o.services)?o.services:[],up=services.filter(s=>s&&s.present&&s.status==='running').length,restarts=services.reduce((n,s)=>n+(Number(s?.restart)||0),0);
   cards.push([t('monitor.services'),`${up}/${services.length}`,t('monitor.serviceSummary',up,services.length,restarts),up!==services.length||restarts>0]);
   const tlsDays=Number(o.tls?.days_remaining);
   if(Number.isFinite(tlsDays))cards.push([t('monitor.tls'),t('monitor.tlsDays',Math.max(0,Math.floor(tlsDays))),String(o.tls?.host||''),tlsDays<=30]);
   const leases=o.database?.leases||{},activeKeys=['worker_jobs_running','notification_running','backup_running','restore_active','drill_active','snapshot_creating','upload_active'],activeWork=activeKeys.reduce((n,k)=>n+(Number(leases[k])||0),0);
   cards.push([t('monitor.leases'),t('monitor.leaseCount',activeWork),o.database?.quick_check==='ok'?t('monitor.sqliteOk'):String(o.database?.quick_check||''),Number(leases.worker_jobs_expired||0)+Number(leases.notification_expired||0)+Number(leases.backup_expired||0)+Number(leases.upload_expired_lease||0)>0]);
  }
  $('#monitorGrid').innerHTML=cards.map(([label,value,hint,warn])=>
   `<article${warn?' class="warn"':''}><p class="kicker">${esc(label)}</p><strong>${esc(value)}</strong>`
   +`<p class="muted">${esc(hint)}</p></article>`).join('');
  const smart=Array.isArray(d.smart_alerts)?d.smart_alerts:[],ops=Array.isArray(o?.alerts)?o.alerts.slice():[];
  if(o?.stale)ops.push({key:'collector.stale',severity:'warning',kind:'collector',message:t('monitor.stale')});
  const alerts=[...smart.map(value=>({source:'smart',value})),...ops.map(value=>({source:'ops',value}))];
  rowList('#smartAlerts',alerts,item=>{
   if(item.source==='smart'){
    const a=item.value;
    return `<article class="lifecycle-row"><div><b>${esc(a.device)}</b><small>${esc((a.reasons||[]).map(r=>t('smart.'+r.code,r.value)).join(' · '))}</small></div>`
     +`<span class="badge warn-badge">${esc(t('monitor.warning'))}</span><span></span></article>`;
   }
   const a=item.value||{},critical=a.severity==='critical';
   return `<article class="lifecycle-row${critical?' warn':''}"><div><b>${esc(a.kind||t('monitor.opsAlert'))}</b><small>${esc(a.message||a.key||'')}</small></div>`
    +`<span class="badge warn-badge">${esc(critical?t('monitor.ops.critical'):t('monitor.warning'))}</span><span></span></article>`;
  });
  if(status)status.textContent=alerts.length?t('monitor.alertCount',alerts.length):t('monitor.healthy');
 }catch(e){if(status)status.textContent=e.message}
}

async function loadPools(){
 const status=$('#poolStatus');
 if(!status)return;
 status.textContent=t('pool.loading');
 if(poolAlertsConfigured===null)await refreshPoolAlertConfig();
 try{
  const d=await json('/api/v2/admin/storage/pools');
  poolSnapshot=d;
  const pools=Array.isArray(d.pools)?d.pools:[];
  const devices=Array.isArray(d.devices)?d.devices:[];
  const intents=Array.isArray(d.intents)?d.intents:[];
  const agent=d.agent&&typeof d.agent==='object'?d.agent:{};

  // A stale inventory means the device list cannot be trusted. Say so rather
  // than letting someone build an array from it.
  const warning=$('#poolAgentWarning');
  if(warning)warning.hidden=!agent.stale;
  // Redundancy only helps if someone finds out a disk died. Say so where the
  // pools are, not only in the account security tab, which nobody opens while
  // thinking about storage.
  const alertNotice=$('#poolAlertNotice');
  if(alertNotice)alertNotice.hidden=!pools.length||poolAlertsConfigured!==false;
  const createBtn=$('#createPool');
  if(createBtn)createBtn.disabled=Boolean(agent.stale);

  rowList('#poolList',pools,pool=>{
   const members=Array.isArray(pool.members)?pool.members:[];
   const failed=members.filter(m=>m.role==='failed').length;
   const spares=members.filter(m=>m.role==='spare').length;
   // Count data disks and standby disks separately. Lumping a hot spare into
   // the member count reads as if the pool were wider than it is, and hides the
   // one fact a spare exists to communicate: a rebuild can start unattended.
   const dataDisks=members.length-spares;
   const facts=[poolLevelLabel(pool.level),t('pool.memberCount',dataDisks)];
   if(pool.usable_bytes)facts.push(t('pool.usable',fmt(pool.usable_bytes)));
   if(pool.device)facts.push(pool.device);
   if(pool.mount_point)facts.push(pool.mount_point);
   facts.push(pool.fault_tolerance>0?t('pool.tolerates',pool.fault_tolerance):t('pool.noRedundancy'));
   if(spares)facts.push(t('pool.spareStandby',spares));
   // Health, not raw state: an array can report itself active while a dead disk
   // is still installed, and calling that "active" is how a replacement gets
   // postponed until the second disk goes.
   const health=pool.health||(pool.state==='degraded'?'needs-disk':'healthy');
   // The kernel names what it is doing (resync on a new array, recovery onto a
   // replacement, reshape during a grow). Showing it is what turns a scary
   // "degraded" into something the operator can just wait out.
   const rebuild=typeof pool.rebuild==='string'?pool.rebuild:null;
   const rebuildPct=typeof pool.rebuild_percent==='number'?pool.rebuild_percent:null;
   const needsOperator=pool.needs_operator===true;
   const bad=needsOperator||pool.state==='degraded'||pool.state==='failed';
   const memberChips=members.map(m=>
     '<span class="pool-chip'+(m.role==='failed'?' bad':'')+(m.role==='spare'?' standby':'')+'">'+esc(m.device.replace('/dev/',''))
     +'<small>'+esc(t('pool.role.'+m.role))+'</small></span>').join('');
   // Attaching is what turns a pool from raw capacity into somewhere files
   // actually land, so it leads the action row when unattached.
   const attachState=pool.attach_state||'detached';
   const actions=[];
   if(attachState==='detached'||attachState==='failed')
     actions.push('<button class="primary" data-pool-attach="'+esc(pool.id)+'">'+esc(t('pool.attach'))+'</button>');
   if(pool.can_grow)actions.push('<button data-pool-grow="'+esc(pool.id)+'">'+esc(t('pool.grow'))+'</button>');
   if(pool.can_spare)actions.push('<button data-pool-spare="'+esc(pool.id)+'" title="'+esc(t('pool.spareHint'))+'">'+esc(t('pool.spareTitle'))+'</button>');
   actions.push('<button data-pool-scrub="'+esc(pool.id)+'">'+esc(t('pool.scrub'))+'</button>');
   actions.push('<button data-pool-replace="'+esc(pool.id)+'">'+esc(t('pool.replace'))+'</button>');
   if(attachState==='visible'||attachState==='awaiting-restart')
     actions.push('<button data-pool-detach="'+esc(pool.id)+'">'+esc(t('pool.detach'))+'</button>');
   actions.push('<button class="danger" data-pool-delete="'+esc(pool.id)+'">'+esc(t('pool.delete'))+'</button>');
   const actionHtml=actions.join('');
   if(pool.attach_path)facts.push('/'+pool.attach_path);
   if(pool.team_folders)facts.push(t('pool.attachedFolders',pool.team_folders));
   // A mounted pool the running containers cannot see is the one state people
   // get stuck in, so name the fix inline instead of only flagging it.
   const restartNote=attachState==='awaiting-restart'
     ?'<small class="warn">'+esc(t('pool.restartNeeded'))+'</small>'
     +'<small class="mono">'+esc(t('pool.restartCmd'))+': sudo systemctl restart shnas.target</small>'
     :'';
   return '<article class="lifecycle-row pool-row'+(bad?' warn':'')+'"><div><b>'+esc(pool.name)+'</b>'
    +'<small>'+esc(facts.join(' · '))+'</small>'
    +(failed?'<small class="bad">'+esc(t('pool.failedMembers',failed))+'</small>':'')
    +(rebuild?'<small class="warn">'+esc(t('pool.syncing',t('pool.sync.'+rebuild),rebuildPct))+'</small>':'')
    +(!rebuild&&health==='rebuildable'?'<small class="warn">'+esc(t('pool.rebuilding'))+'</small>':'')
    +(!rebuild&&health==='needs-disk'&&!failed?'<small class="bad">'+esc(t('pool.needsDisk'))+'</small>':'')
    +restartNote
    +'<div class="pool-chips">'+memberChips+'</div>'
    +'<div class="card-actions">'+actionHtml+'</div></div>'
    +'<span>'+esc(t('pool.state.'+pool.state))+'</span>'
    +'<span class="pool-attach '+esc(attachState)+'">'+esc(t('pool.attach.'+attachState))+'</span></article>';
  });
  const empty=$('#poolEmpty');
  if(empty)empty.hidden=pools.length>0;

  // Show ineligible disks too, with the reason. Hiding them makes "why can't I
  // pick my disk" unanswerable from the UI.
  rowList('#poolDeviceList',devices,dev=>{
   const facts=[fmt(dev.size_bytes)];
   if(dev.system)facts.push(t('pool.reason.system'));
   else if(dev.pool_id)facts.push(t('pool.reason.claimed'));
   else if(dev.in_use)facts.push(t('pool.reason.inUse'));
   else facts.push(t('pool.reason.free'));
   return '<article class="lifecycle-row'+(dev.eligible?'':' muted-row')+'"><div><b>'+esc(dev.name)+'</b>'
    +'<small>'+esc(facts.join(' · '))+'</small></div>'
    +'<span>'+esc(t(dev.eligible?'pool.eligible':'pool.ineligible'))+'</span><span></span></article>';
  });

  // Pending work is surfaced with age: an intent that sits pending means the
  // host agent is not picking it up, which the operator needs to know.
  const active=intents.filter(i=>['pending','running','failed'].includes(i.state)).slice(0,8);
  rowList('#poolIntentList',active,intent=>{
   const age=intent.requested?Math.max(0,Math.floor(Date.now()/1000)-intent.requested):0;
   const facts=[t('pool.op.'+intent.operation),t('pool.intentAge',age)];
   if(intent.detail)facts.push(intent.detail.slice(0,160));
   const stuck=intent.state==='pending'&&age>90;
   return '<article class="lifecycle-row'+(intent.state==='failed'||stuck?' warn':'')+'"><div><b>'
    +esc(t('pool.intent.'+intent.state))+'</b><small>'+esc(facts.join(' · '))+'</small>'
    +(stuck?'<small class="bad">'+esc(t('pool.intentStuck'))+'</small>':'')+'</div>'
    +'<span></span><span></span></article>';
  });

  const parts=[t('pool.poolCount',pools.length),t('pool.eligibleCount',d.eligible_devices||0)];
  if(agent.age!=null)parts.push(t('pool.agentAge',agent.age));
  status.textContent=parts.join(' · ');
  status.classList.toggle('warn',Boolean(agent.stale)||pools.some(p=>p.state==='degraded'||p.state==='failed'));
 }catch(e){status.textContent=e.message}
}

async function loadDisks(){
 const status=$('#diskStatus');
 if(!status)return;
 status.textContent=t('disk.loading');
 try{
  const d=await json('/api/v2/admin/disks');
  const health=d.health&&typeof d.health==='object'?d.health:{};
  const backend=d.backend&&typeof d.backend==='object'?d.backend:{};
  const integrity=d.integrity&&typeof d.integrity==='object'?d.integrity:{};
  const disks=Array.isArray(d.disks)?d.disks:[];
  if($('#observeDisks'))$('#observeDisks').hidden=Boolean(d.collector?.observed);
  rowList('#diskList',disks,disk=>{
   const facts=[t(disk.rotational?'disk.spinning':'disk.solid')];
   if(disk.removable)facts.push(t('disk.removable'));
   if(disk.read_only)facts.push(t('disk.readOnly'));
   if(disk.partitions?.length)facts.push(t('disk.partitionCount',disk.partitions.length));
   if(disk.io)facts.push(t('disk.traffic',fmt(disk.io.read_bytes),fmt(disk.io.write_bytes)));
   return `<article class="lifecycle-row"><div><b>${esc(disk.model||disk.name)}</b>`
    +`<small>${esc('/dev/'+disk.name)} · ${esc(facts.join(' · '))}</small></div>`
    +`<span>${esc(fmt(disk.size))}</span><span></span></article>`;
  });
  const arrays=Array.isArray(d.raid)?d.raid:[];
  rowList('#raidList',arrays,array=>{
   const parts=[t('disk.raidLevel',array.level)];
   if(array.total!=null)parts.push(t('disk.raidMembers',array.active,array.total));
   if(array.resync)parts.push(t('disk.raidResync',array.resync.action,array.resync.percent));
   return `<article class="lifecycle-row${array.degraded?' warn':''}"><div><b>${esc(array.name)}</b>`
    +`<small>${esc(parts.join(' · '))}</small></div>`
    +`<span>${esc(t(array.degraded?'disk.raidDegraded':'disk.raidHealthy'))}</span><span></span></article>`;
  });
  const volumes=Array.isArray(d.filesystems)?d.filesystems:[];
  rowList('#volumeList',volumes,volume=>{
   const ours=volume.device===d.data_device;
   const meta=[volume.filesystem.toUpperCase(),
               t('disk.usageOf',fmt(volume.used),fmt(volume.total)),
               t('monitor.storageFree',fmt(volume.free))];
   if(volume.inode_percent!=null)meta.push(t('disk.inodes',volume.inode_percent));
   if(volume.read_only)meta.push(t('disk.readOnly'));
   if(Number(volume.filesystem_errors)>0)meta.push(t('disk.fsErrors',Number(volume.filesystem_errors)));
   if(volume.status)meta.push(t('disk.health.'+volume.status));
   if(ours)meta.push(t('disk.holdsData'));
   const volumeWarn=volume.status==='warning'||volume.status==='critical';
   return `<article class="lifecycle-row${volumeWarn?' warn':''}"><div><b>${esc(volume.mount)}</b>`
    +`<small>${esc(volume.device)} · ${esc(meta.join(' · '))}</small></div>`
    +`<span>${esc(volume.percent+'%')}</span><span></span></article>`;
  });
  const reports=Array.isArray(d.smart)?d.smart:[];
  rowList('#smartList',reports,report=>{
   const facts=[];
   // A kernel-counter reading is labelled as such: it is not a SMART self-test.
   if(report.health)facts.push(t(report.source_kind==='kernel-counters'
    ?'disk.kernelHealth':'smart.smart-health',report.health));
   if(report.io_errors!=null)facts.push(t('disk.ioErrors',report.io_errors));
   if(report.temperature!=null)facts.push(t('smart.smart-temperature',report.temperature));
   if(report.reallocated_sectors!=null)facts.push(t('smart.smart-reallocated',report.reallocated_sectors));
   if(report.pending_sectors!=null)facts.push(t('smart.smart-pending',report.pending_sectors));
   if(report.media_errors!=null)facts.push(t('smart.smart-media',report.media_errors));
   if(report.percentage_used!=null)facts.push(t('smart.smart-wear',report.percentage_used));
   if(report.unsafe_shutdowns!=null)facts.push(t('smart.smart-unsafe',report.unsafe_shutdowns));
   if(report.power_on_hours!=null)facts.push(t('disk.powerOn',report.power_on_hours));
   if(report.device_state)facts.push(t('disk.deviceState',report.device_state));
   const warn=report.health&&!/^(passed|ok|healthy)$/i.test(String(report.health));
   return `<article class="lifecycle-row${warn?' warn':''}"><div><b>${esc(report.device)}</b>`
    +`<small>${esc(facts.join(' · ')||t('label.unknown'))}</small></div>`
    +`<span>${esc(dateTime(report.observed))}</span><span></span></article>`;
  });
  const state=String(health.status||'unknown');
  const reasonCount=Array.isArray(health.reasons)?health.reasons.length:0;
  const summary=[t('disk.health.'+state)];
  if(backend.profile)summary.push(t('disk.backend',backend.profile));
  if(d.data_device)summary.push(String(d.data_device));
  if(integrity.status)summary.push(t(integrity.status==='ok'?'disk.integrityOk':'disk.integrityFailed'));
  if(reasonCount)summary.push(t('disk.healthReasons',reasonCount));
  status.textContent=disks.length?summary.join(' · '):t('disk.none');
  status.classList.toggle('warn',state==='warning'||state==='critical');
 }catch(e){status.textContent=e.message}
}

async function loadSharedQuota(){
 const form=$('#sharedQuotaForm');if(!form)return;
 try{const d=await json('/api/v2/admin/shared-quota');const quota=Math.max(0,Number(d.quota_bytes)||0),used=Math.max(0,Number(d.used)||0),free=Math.max(0,Number(d.upload_free_bytes)||0),reserved=Math.max(0,Number(d.reserved_bytes)||0);form.quota_gb.value=quota?quotaBytesToGb(quota):'0';$('#sharedQuotaStatus').textContent=quota?t('sharedQuota.status',fmt(used),fmt(quota),fmt(free),reserved?fmt(reserved):''):t('sharedQuota.unlimitedStatus',fmt(used),reserved?fmt(reserved):'')}catch(e){$('#sharedQuotaStatus').textContent=e.message}
}

async function loadRetention(){
 const form=$('#retentionForm');
 if(!form)return;
 try{
  const d=await json('/api/v2/admin/retention');
  form.trash_days.value=d.policy.trash_days;
  form.version_keep.value=d.policy.version_keep;
  form.version_days.value=d.policy.version_days;
  $('#retentionStatus').textContent=t('retention.usage',
   t('files.entryCount',d.trash.entries),fmt(d.trash.bytes),
   t('files.entryCount',d.versions.entries),fmt(d.versions.bytes));
 }catch(e){$('#retentionStatus').textContent=e.message}
}

// Findings fixed in the UI point at the section that fixes them. Server environment
// findings (NAS_SECRET, password policy) have no button because they need a restart.
const ADVISOR_TARGETS={'default-password':'#users','idle-admin':'#users','too-many-admins':'#users','admin-without-2fa':'#securityHeading','guest-enabled':'#guestHeading','trash-never-purged':'#retentionHeading','backup-schedules-failing':'#backupHeading','backup-stale':'#backupHeading','no-successful-backup':'#backupHeading','storage-pool-agent-not-running':'#poolHeading','storage-pool-degraded':'#poolHeading','storage-pool-failed':'#poolHeading'};
async function loadAdvisor(){
 const status=$('#advisorStatus');
 if(!status)return;
 try{
  const d=await json('/api/v2/admin/security-advisor');
  const rows=Array.isArray(d.findings)?d.findings:[];
  status.textContent=t('advisor.score',d.score,d.counts?.critical||0,d.counts?.warning||0);
  rowList('#advisorList',rows,x=>`<article class="lifecycle-row"><div><b>${esc(t('advisor.code.'+x.code))}</b>`
   +`<small>${esc(t('advisor.severity.'+x.severity))}${advisorDetail(x)}</small>`
   +`<small class="muted">${esc(t('advisor.fix.'+x.code))}</small></div>`
   +(ADVISOR_TARGETS[x.code]?`<button type="button" class="advisor-fix" data-advisor-target="${esc(ADVISOR_TARGETS[x.code])}">${esc(document.documentElement.lang.startsWith('ko')?'바로 가기':'Go to setting')}</button>`:'')+'</article>');
  for(const button of document.querySelectorAll('#advisorList [data-advisor-target]'))button.addEventListener('click',()=>window.shnasGoToSection?.(button.dataset.advisorTarget));
  $('#advisorClear').classList.toggle('hidden',!!rows.length);
 }catch(e){status.textContent=e.message}
}

async function loadGuestAccess(){
 const button=$('#guestToggle');
 if(!button)return;
 try{
  const d=await json('/api/v2/shared/policy');
  applyGuestButton(d.guest_access);
  $('#guestStatus').textContent='';
 }catch(e){$('#guestStatus').textContent=e.message}
}

async function loadFeatures(){
 const status=$('#featureStatus');
 if(!status)return;
 status.textContent=t('feature.loading');
 try{
  const d=await json('/api/v2/admin/features');
  const rows=Array.isArray(d.features)?d.features:[];
  rowList('#featureList',rows,f=>`<article class="lifecycle-row"><div><b>${esc(t('feature.name.'+f.name))}</b>`
   +`<small>${esc(t('feature.detail.'+f.name))}${f.needs_worker?` · ${esc(t('feature.needsWorker'))}`:''}</small></div>`
   +`<button data-feature="${esc(f.name)}" aria-pressed="${f.enabled}">${esc(t(f.enabled?'feature.on':'feature.off'))}</button><span></span></article>`);
  for(const button of $$('[data-feature]'))button.onclick=async()=>{
   const next=button.getAttribute('aria-pressed')!=='true';
   try{
    await post('/api/v2/admin/features',{v:1,name:button.dataset.feature,enabled:next});
    toast(t(next?'feature.enabled':'feature.disabled',t('feature.name.'+button.dataset.feature)));
    loadFeatures();boot();
   }catch(e){toast(e.message,true)}
  };
  status.textContent='';
 }catch(e){$('#featureList').replaceChildren();status.textContent=e.message}
}

async function loadDashboard(){try{const d=await json('/api/v2/admin/system'),storage=d.storage;if(!storage||!Number.isFinite(storage.total)||!Number.isFinite(storage.used)||!Number.isFinite(storage.free)||!Number.isInteger(d.users))throw Error(t('error.badResponse',t('monitor.title')));const cards=[[t('dash.used'),`${fmt(storage.used)} / ${fmt(storage.total)}`],[t('dash.free'),fmt(storage.free)],[t('dash.users'),String(d.users)]];$('#systemDashboard').innerHTML=cards.map(([k,v])=>`<article><p class="kicker">${esc(k)}</p><strong>${esc(v)}</strong></article>`).join('')}catch(e){$('#systemDashboard').innerHTML=`<p class="muted">${esc(t('monitor.loadFailed',e.message))}</p>`}}

async function loadAudit(){bindAudit();const status=$('#auditStatus'),q=($('#auditSearch')?.value||'').trim();status.textContent=t('audit.loading');try{const d=await json('/api/v2/audit?limit=200'+(q?'&q='+encodeURIComponent(q):'')),rows=d.events;if(!Array.isArray(rows))throw Error(t('error.badResponse',t('audit.title')));rowList('#auditList',rows,x=>`<article class="lifecycle-row"><div><b>${esc(actionLabel(x.action)||t('audit.unknownAction'))}</b><small>${dateTime(x.created)} · ${esc(x.actor_id||t('label.unknown'))} ${x.path?`· ${esc(x.path)}`:''}</small></div></article>`);status.textContent=rows.length?t('audit.count',rows.length):(q?(locale==='ko'?'검색 결과가 없습니다.':'No matching events.'):'기록이 없습니다.')}catch(e){status.textContent=t('audit.loadFailed',e.message)}}
function bindAudit(){const input=$('#auditSearch'),button=$('#verifyAudit');if(!input||input.dataset.bound)return;input.dataset.bound='1';let timer=0;input.addEventListener('input',()=>{clearTimeout(timer);timer=setTimeout(loadAudit,250)});if(button)button.addEventListener('click',verifyAudit)}
async function verifyAudit(){const box=$('#auditChain'),button=$('#verifyAudit');if(!box)return;const ko=locale==='ko';box.dataset.state='busy';box.textContent=ko?'무결성을 확인하는 중입니다.':'Checking integrity.';if(button)button.disabled=true;try{const d=await json('/api/v2/audit/verify');if(d.ok){box.dataset.state='ok';box.textContent=ko?`변조 없음 · ${d.sealed.toLocaleString()}개 기록 확인`:`Intact · ${d.sealed.toLocaleString()} events verified`;box.title=d.head||''}else{box.dataset.state='bad';box.textContent=ko?`변조 감지 · #${d.broken_at} (${d.reason})`:`Tampering detected · #${d.broken_at} (${d.reason})`;box.title=''}}catch(e){box.dataset.state='bad';box.textContent=e.message}finally{if(button)button.disabled=false}}

async function loadApps(){
 if(!ensureAppsSection())return;
 const status=$('#appsStatus'),account=me,generation=++appsLoadGeneration;
 const current=()=>me===account&&me?.role==='admin'&&generation===appsLoadGeneration;
 try{
  const data=await json('/api/v2/apps');
  if(!current())return;
  if(data?.v!==1||!Array.isArray(data.apps))throw Error(t('error.badResponse',t('apps.title')));
  status.textContent='';
  rowList('#appsList',data.apps,app=>{
   const state=String(app.state||'available'),installed=app.installed===true;
   const health=installed?' · '+esc(t('apps.health.'+(app.health||'unknown'))):'';
   return '<article class="app-card app-'+esc(state)+'">'+
    '<header><div><b>'+esc(app.name)+'</b><small>'+esc(t('apps.kind.'+app.kind)||app.kind)+' · v'+esc(app.version)+health+'</small></div><span class="app-state">'+esc(t('apps.state.'+state))+'</span></header>'+
    '<p class="muted">'+esc(app.summary||'')+'</p>'+capabilityChips(app.capabilities)+
    (app.runtime==='core'?'<p class="muted">'+esc(t('apps.coreIntegration'))+'</p>':'')+
    (app.last_error?'<p class="error">'+esc(app.last_error)+'</p>':'')+
    '<form class="app-form" data-app-install="'+esc(app.id)+'" data-app-runtime="'+esc(app.runtime||'sidecar')+'">'+
    (app.runtime==='core'?'':'<label><span>'+esc(t('apps.endpoint'))+'</span><input name="endpoint" maxlength="512" placeholder="shnas-clamav:3310" value="'+esc(app.endpoint||'')+'" required></label>')+
    appPermissionControls(app)+
    '<div class="app-actions">'+(!installed?'<button class="lime" type="submit">'+esc(t('apps.install'))+'</button>':(app.runtime==='core'?'':'<button class="lime" type="submit">'+esc(t('apps.update'))+'</button>'))+
    (installed?'<button type="button" data-app-state="'+esc(app.id)+'" data-app-enable="'+(state==='installed'?'0':'1')+'">'+esc(state==='installed'?t('apps.disable'):t('apps.enable'))+'</button><button type="button" class="danger" data-app-remove="'+esc(app.id)+'" data-app-name="'+esc(app.name)+'">'+esc(t('apps.uninstall'))+'</button>':'')+'</div></form></article>';
  });
  for(const form of $$('[data-app-install]'))form.onsubmit=async event=>{
   event.preventDefault();if(!current())return;
   const submit=form.querySelector('button[type="submit"]');submit.disabled=true;
   try{
    const granted=[...form.querySelectorAll('input[name="capability"]:checked')].map(input=>input.value);
    if(!granted.length)throw Error(t('apps.grantRequired'));
    const body={v:1,id:form.dataset.appInstall,endpoint:form.dataset.appRuntime==='core'?'':form.endpoint.value.trim(),granted};
    const plan=await post('/api/v2/admin/apps/plan',body);
    if(!current())return;
    if(plan?.v!==1||typeof plan.plan_id!=='string'||!Array.isArray(plan.added)||!Array.isArray(plan.removed))throw Error(t('error.badResponse',t('apps.title')));
    const names=list=>list.map(cap=>t('apps.cap.'+cap)||cap).join(', ');
    if(!await confirmAction(t('apps.review',plan.version,names(plan.added),names(plan.removed),plan.endpoint))||!current())return;
    await post('/api/v2/admin/apps/install',{...body,expected_plan:plan.plan_id});
    if(current()){toast(t('apps.installed'));loadApps();loadAntivirus();}
   }catch(failure){if(current())status.textContent=failure.message}
   finally{submit.disabled=false}
  };
  for(const button of $$('[data-app-state]'))button.onclick=async()=>{
   if(!current())return;button.disabled=true;
   try{
    await post('/api/v2/admin/apps/state',{v:1,id:button.dataset.appState,enabled:button.dataset.appEnable==='1'});
    if(current()){toast(t('apps.stateChanged'));loadApps();loadAntivirus();}
   }catch(failure){if(current())status.textContent=failure.message}
   finally{button.disabled=false}
  };
  for(const button of $$('[data-app-remove]'))button.onclick=async()=>{
   if(!current()||!await confirmAction(t('apps.confirmUninstall',button.dataset.appName))||!current())return;
   button.disabled=true;
   try{
    await post('/api/v2/admin/apps/uninstall',{v:1,id:button.dataset.appRemove});
    if(current()){toast(t('apps.uninstalled'));loadApps();loadAntivirus();}
   }catch(failure){if(current())status.textContent=failure.message}
   finally{button.disabled=false}
  };
 }catch(failure){if(current())status.textContent=failure.message}
}

async function loadAntivirus(){
 if(!ensureAppsSection())return;
 loadRansomware();
 loadMfaPolicy();
 const status=$('#avStatus'),form=$('#avRescanForm');
 try{
  const data=await json('/api/v2/admin/antivirus');
  if(data?.v!==1||typeof data.enabled!=='boolean')throw Error(t('error.badResponse',t('av.title')));
  form.classList.toggle('hidden',!data.enabled);
  if(!data.enabled){
   status.textContent=t('av.disabled');
   rowList('#avList',[],()=>'');
   $('#avEmpty').classList.add('hidden');
   return;
  }
  const counts=data.counts||{};
  status.textContent=[t('av.engine')+': '+(data.engine||t('label.unknown')),
   t('av.queued')+' '+(Number(data.queued)||0),
   t('av.scanned')+' '+(Number(counts.clean)||0),
   t('av.infected')+' '+(Number(counts.infected)||0),
   t('av.quarantined')+' '+(Number(data.quarantined)||0)].join(' · ');
  const rows=Array.isArray(data.recent)?data.recent:[];
  rowList('#avList',rows,row=>'<article class="lifecycle-row"><div><b>'+esc(row.path||'')+'</b>'+
   '<small>'+esc(row.namespace||'')+' · '+esc(t('av.signature'))+': '+esc(row.signature||t('label.unknown'))+'</small>'+
   '<small class="muted">'+esc(dateTime(row.scanned))+(row.quarantined?' · '+esc(t('av.quarantined')):'')+'</small></div></article>');
  $('#avEmpty').classList.toggle('hidden',!!rows.length);
 }catch(failure){status.textContent=failure.message}
}

const ADMIN_SECURITY_TEXT={
 ko:{'error.admin-mfa-required':'관리자 기능을 쓰려면 먼저 내 보안 설정에서 인증 앱이나 패스키를 등록하세요.','error.admin-mfa-enroll-first':'정책을 켜기 전에 내 계정에 인증 앱이나 패스키를 먼저 등록하세요.'},
 en:{'error.admin-mfa-required':'Register an authenticator app or passkey in your security settings before using admin tools.','error.admin-mfa-enroll-first':'Register an authenticator app or passkey on your own account before turning this on.'}
};
for(const lang of Object.keys(ADMIN_SECURITY_TEXT))if(STRINGS[lang])Object.assign(STRINGS[lang],ADMIN_SECURITY_TEXT[lang]);

function userBadges(u){
 const ko=locale==='ko',items=[];
 if(typeof u.sessions==='number')items.push('<span class="user-badge">'+esc(ko?'세션 '+u.sessions:u.sessions+' session'+(u.sessions===1?'':'s'))+'</span>');
 if(typeof u.mfa==='boolean')items.push('<span class="user-badge" data-tone="'+(u.mfa?'ok':'warn')+'">'+esc(u.mfa?(ko?'2단계 인증':'2FA on'):(ko?'2단계 인증 없음':'No 2FA'))+'</span>');
 return items.length?'<span class="user-badges">'+items.join('')+'</span>':'';
}

if(typeof userActions==='function'){
 const baseUserActions=userActions;
 userActions=function(u){
  baseUserActions(u);
  if(!u||me?.role!=='admin')return;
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
 };
}

function ensureMfaPolicySection(){
 if($('#mfaPolicySection'))return true;
 const anchor=$('#avSection');if(!anchor)return false;
 const ko=locale==='ko';
 anchor.insertAdjacentHTML('afterend','<section id="mfaPolicySection" class="admin-section" aria-labelledby="mfaPolicyHeading">'+
  '<div class="admin-top"><div><h3 id="mfaPolicyHeading">'+esc(ko?'관리자 2단계 인증':'Admin two-factor')+'</h3>'+
  '<p class="muted">'+esc(ko?'켜면 인증 앱이나 패스키가 없는 관리자는 관리자 기능을 쓸 수 없습니다. 새로 설치한 shNAS는 기본으로 켜집니다.':'When on, admins without an authenticator app or passkey cannot use admin tools. New installs start with this on.')+'</p></div></div>'+
  '<p id="mfaPolicyState" class="audit-chain" data-state="idle" role="status"></p>'+
  '<form id="mfaPolicyForm" class="filter-bar"><label><input type="checkbox" name="required"> <span>'+esc(ko?'관리자에게 2단계 인증 요구':'Require two-factor for admins')+'</span></label>'+
  '<button>'+esc(ko?'저장':'Save')+'</button></form></section>');
 $('#mfaPolicyForm').onsubmit=async event=>{
  event.preventDefault();const form=event.currentTarget,submit=form.querySelector('button');submit.disabled=true;
  try{await post('/api/v2/admin/security/mfa-policy',{v:1,required:form.required.checked});toast(ko?'저장했습니다.':'Saved.');loadMfaPolicy()}
  catch(failure){toast(failure.message,true);loadMfaPolicy()}finally{submit.disabled=false}
 };
 return true;
}

async function loadMfaPolicy(){
 if(!ensureMfaPolicySection())return;
 const ko=locale==='ko',box=$('#mfaPolicyState'),form=$('#mfaPolicyForm');
 try{
  const data=await json('/api/v2/admin/security/mfa-policy');
  if(data?.v!==1||!Array.isArray(data.admins_without_mfa))throw Error(t('error.badResponse',ko?'관리자 2단계 인증':'Admin two-factor'));
  form.required.checked=!!data.required;
  const missing=data.admins_without_mfa;
  box.dataset.state=missing.length?(data.required?'bad':'idle'):'ok';
  box.textContent=missing.length?(ko?'2단계 인증이 없는 관리자: ':'Admins without two-factor: ')+missing.join(', '):(ko?'모든 관리자가 2단계 인증을 쓰고 있습니다.':'Every admin uses two-factor.');
  setAdminMfaGate(!!data.required&&missing.includes(me?.username));
 }catch(failure){box.dataset.state='bad';box.textContent=failure.message}
}

function setAdminMfaGate(on){
 const page=$('#adminPage');if(!page)return;
 page.classList.toggle('admin-mfa-gated',on);
 let gate=$('#adminMfaGate');
 if(!on){gate?.remove();return}
 if(gate)return;
 const ko=locale==='ko';
 page.querySelector('.admin-top')?.insertAdjacentHTML('afterend','<section id="adminMfaGate" class="admin-mfa-gate" role="alert">'+
  '<div><h3>'+esc(ko?'2단계 인증을 먼저 등록하세요':'Set up two-factor first')+'</h3>'+
  '<p>'+esc(t('error.admin-mfa-required'))+'</p></div>'+
  '<button type="button" class="lime" id="adminMfaGateGo">'+esc(ko?'보안 설정 열기':'Open security settings')+'</button></section>');
 $('#adminMfaGateGo').onclick=()=>{setPage('settings');setTimeout(()=>$('#securityHeading')?.scrollIntoView({block:'start',behavior:'smooth'}),300)};
}

if(typeof toast==='function'){
 const baseToast=toast;
 toast=function(text,bad=false){
  if(bad&&$('#adminPage')?.classList.contains('admin-mfa-gated')&&String(text).includes(t('error.admin-mfa-required')))return null;
  return baseToast(text,bad);
 };
}

function ensureRansomwareSection(){
 if($('#rgSection'))return true;
 const anchor=$('#avSection');if(!anchor)return false;
 const ko=locale==='ko';
 anchor.insertAdjacentHTML('afterend','<section id="rgSection" class="admin-section" aria-labelledby="rgHeading">'+
  '<div class="admin-top"><div><h3 id="rgHeading">'+esc(ko?'랜섬웨어 감지':'Ransomware guard')+'</h3>'+
  '<p class="muted">'+esc(ko?'짧은 시간에 파일을 대량으로 암호화·이름 변경하는 활동을 감지하면 보호 스냅샷을 만들고 관리자에게 알립니다.':'Watches for bursts of encrypted or renamed files, takes a protective snapshot and alerts admins.')+'</p></div></div>'+
  '<p id="rgState" class="audit-chain" data-state="idle" role="status"></p>'+
  '<form id="rgForm" class="filter-bar">'+
  '<label><input type="checkbox" name="enabled"> <span>'+esc(ko?'감지 사용':'Enabled')+'</span></label>'+
  '<label><input type="checkbox" name="lock_actor"> <span>'+esc(ko?'감지 시 계정 잠금':'Disable the account on detection')+'</span></label>'+
  '<label><span>'+esc(ko?'감지 기준 (분당 변경 수)':'Threshold (changes per minute)')+'</span><input name="min_changes" type="number" min="10" max="10000" step="1" inputmode="numeric" required></label>'+
  '<button>'+esc(ko?'저장':'Save')+'</button></form>'+
  '<div id="rgList" class="lifecycle-list"></div>'+
  '<p id="rgEmpty" class="muted hidden">'+esc(ko?'감지된 의심 활동이 없습니다.':'No suspicious activity detected.')+'</p></section>');
 $('#rgForm').onsubmit=async event=>{
  event.preventDefault();const form=event.currentTarget,submit=form.querySelector('button');submit.disabled=true;
  try{await post('/api/v2/admin/ransomware/settings',{v:1,enabled:form.enabled.checked,lock_actor:form.lock_actor.checked,min_changes:Number(form.min_changes.value)||60});toast(ko?'저장했습니다.':'Saved.');loadRansomware()}
  catch(failure){toast(failure.message,true)}finally{submit.disabled=false}
 };
 $('#rgList').onclick=async event=>{
  const button=event.target.closest('[data-rg-dismiss]');if(!button)return;button.disabled=true;
  try{await post('/api/v2/admin/ransomware/dismiss',{v:1,id:button.dataset.rgDismiss});loadRansomware()}
  catch(failure){toast(failure.message,true);button.disabled=false}
 };
 return true;
}

async function loadRansomware(){
 if(!ensureRansomwareSection())return;
 const ko=locale==='ko',box=$('#rgState'),form=$('#rgForm');
 try{
  const data=await json('/api/v2/admin/ransomware');
  if(data?.v!==1||!Array.isArray(data.incidents))throw Error(t('error.badResponse',ko?'랜섬웨어 감지':'Ransomware guard'));
  form.enabled.checked=!!data.enabled;form.lock_actor.checked=!!data.lock_actor;form.min_changes.value=Number(data.min_changes)||60;
  const open=data.incidents.filter(row=>row.state==='open').length;
  box.dataset.state=!data.enabled?'idle':open?'bad':'ok';
  box.textContent=!data.enabled?(ko?'감지가 꺼져 있습니다.':'The guard is off.'):open?(ko?'확인이 필요한 의심 활동 '+open+'건':open+' open incident'+(open>1?'s':'')):(ko?'보호 중 · 의심 활동 없음':'Protected · nothing suspicious');
  rowList('#rgList',data.incidents,row=>{
   const who=row.actor||row.actor_id||(ko?'알 수 없음':'unknown'),d=row.detail||{};
   const facts=[(ko?'변경 ':'changes ')+Number(row.events||0),(ko?'이름 변경 ':'renames ')+Number(row.renames||0),(ko?'의심 확장자 ':'suspicious ext ')+Number(row.suspicious_ext||0),(ko?'암호화 추정 ':'high entropy ')+Number(row.high_entropy||0)];
   const notes=[row.snapshot_id?(ko?'보호 스냅샷 생성됨':'Protective snapshot taken'):(ko?'스냅샷 실패':'Snapshot failed'),d.actor_locked?(ko?'계정 잠금됨':'Account disabled'):''].filter(Boolean);
   return '<article class="lifecycle-row"><div><b>'+esc(row.namespace||'')+' · '+esc(who)+'</b>'+
    '<small>'+esc(facts.join(' · '))+'</small>'+
    '<small class="muted">'+esc(dateTime(row.detected))+' · '+esc(notes.join(' · '))+'</small></div>'+
    (row.state==='open'?'<button type="button" data-rg-dismiss="'+esc(row.id)+'">'+esc(ko?'확인 완료':'Dismiss')+'</button>':'<small class="muted">'+esc(ko?'확인됨':'Dismissed')+'</small>')+'</article>';
  });
  $('#rgEmpty').classList.toggle('hidden',!!data.incidents.length);
 }catch(failure){box.dataset.state='bad';box.textContent=failure.message}
}

window.ShNASAdminPanels=Object.freeze({verifyAudit,loadOidcAdmin,loadLdapAdmin,loadUsers,loadSignups,loadPasswordResets,loadGroups,loadBackups,loadMonitor,loadPools,loadDisks,loadSharedQuota,loadRetention,loadAdvisor,loadGuestAccess,loadFeatures,loadDashboard,loadAudit,loadApps,loadAntivirus,loadRansomware,loadMfaPolicy,setAdminMfaGate});
})();
