/* The settings of one person: profile, connected computers, own team folders and groups, snapshots, notifications. */
function segmented(name,options,current){
 return `<div class="segmented" role="radiogroup" aria-label="${esc(name)}">`+options.map(o=>
  `<button type="button" role="radio" aria-checked="${o.value===current}" data-value="${esc(o.value)}">${esc(o.label)}</button>`
 ).join('')+'</div>';
}
// Sync credentials bind exactly one namespace. Legacy credentials remain home-only.
function syncScopeValid(value){return typeof value==='string'&&(value==='home'||value==='shared'||/^team:[A-Za-z0-9_-]{1,64}$/.test(value))}
function syncProtocolScope(version,selected){return version===1?selected==='home':version===2&&syncScopeValid(selected)}
function syncNameValid(value){return typeof value==='string'&&[...value].length>0&&[...value].length<=64&&!/[\u0000-\u001f\u007f-\u009f]/.test(value)}
function syncTokenDto(value){
 if(!value||!syncProtocolScope(value.v,value.scope)||!syncNameValid(value.name)||!Number.isSafeInteger(value.created)||!Number.isSafeInteger(value.expires)||value.created<0||value.expires<=value.created||typeof value.token!=='string')return false;
 const match=/^st([12])\.([A-Za-z0-9_-]{20,64})\.([A-Za-z0-9_-]{40,64})$/.exec(value.token);
 return !!match&&Number(match[1])===value.v&&match[2]===value.id;
}
function syncTokenListDto(value){return !!value&&[1,2].includes(value.v)&&Array.isArray(value.items)&&value.items.every(item=>!!item&&typeof item.id==='string'&&/^[A-Za-z0-9_-]{20,64}$/.test(item.id)&&syncNameValid(item.name)&&syncProtocolScope(item.protocol_version??1,item.scope)&&Number.isSafeInteger(item.expires)&&typeof item.active==='boolean'&&typeof item.revoked==='boolean')}
function syncScopeLabel(selected,name=''){const label=selected==='home'?t('sync.home'):selected==='shared'?t('sync.shared'):name||selected;return label===selected?selected:`${label} (${selected})`}
function syncWritableScopes(value){
 if(value?.v!==1||!Array.isArray(value.folders)||value.folders.some(folder=>!folder||!syncScopeValid('team:'+folder.id)||typeof folder.name!=='string'||!['read','write','manage'].includes(folder.access)))throw Error(t('error.badResponse',t('sync.title')));
 const seen=new Set(['home','shared']),result=[{scope:'home',name:''},{scope:'shared',name:''}];
 for(const folder of value.folders)if(['write','manage'].includes(folder.access)&&!seen.has('team:'+folder.id)){seen.add('team:'+folder.id);result.push({scope:'team:'+folder.id,name:folder.name})}
 return result;
}
function syncEnrollmentDto(value,code){return !!value&&[1,2].includes(value.v)&&syncNameValid(value.name)&&Number.isSafeInteger(value.ttl_days)&&value.ttl_days>=1&&value.ttl_days<=365&&typeof value.user_code==='string'&&value.user_code===code.toUpperCase()&&['pending','approved','denied','delivered','acknowledged','expired'].includes(value.state)&&(value.v===1?(value.scope===undefined||value.scope==='home'):syncScopeValid(value.scope)&&typeof value.scope_name==='string')}
function syncEnrollmentDecision(value){return Object.freeze(value.v===1?{v:1,user_code:value.user_code}:{v:2,user_code:value.user_code,scope:value.scope})}
function syncDecisionDto(value,decision,approve){return !!value&&value.v===decision.v&&value.user_code===decision.user_code&&value.state===(approve?'approved':'denied')&&value.approved===approve&&(decision.v===1?(value.scope===undefined||value.scope==='home'):value.scope===decision.scope)}
function syncShellArgument(value){return "'"+String(value).replaceAll("'","'\\''")+"'"}
function syncLaunchCommand(value){if(!syncTokenDto(value))throw Error(t('error.badResponse',t('sync.title')));return `SHNAS_SYNC_TOKEN=${syncShellArgument(value.token)} shnas-sync --server ${syncShellArgument(location.origin)} --local FOLDER --scope ${syncShellArgument(value.scope)} --direction two-way --once`}
// A late response must never populate or close a dialog belonging to another
// account or action. Closing/replacing an owned dialog cancels its requests.
function syncDialogLease(anchor,onCancel=()=>{}){
 const generation=sessionGeneration,owner=me?.id,dialog=$('#modal'),body=$('#modalBody'),controller=new AbortController();let finished=false;
 const current=()=>!finished&&!controller.signal.aborted&&generation===sessionGeneration&&owner===me?.id&&!!owner&&dialog.open&&anchor.isConnected&&body.contains(anchor);
 const finish=()=>{if(finished)return;finished=true;observer.disconnect();dialog.removeEventListener('close',cancel);window.removeEventListener('pagehide',cancel)};
 const cancel=()=>{if(finished)return;controller.abort();onCancel();finish()};
 const observer=new MutationObserver(()=>{if(!current())cancel()});observer.observe(body,{childList:true,subtree:true});dialog.addEventListener('close',cancel);window.addEventListener('pagehide',cancel);
 return {current,finish,cancel,options:{signal:controller.signal,sessionGeneration:generation},check(){if(!current())throw new DOMException('Sync dialog closed','AbortError')}};
}
async function copySyncText(value,message){try{await navigator.clipboard.writeText(value);toast(t(message))}catch{const input=$('#syncTokenValue');if(input){input.focus();input.select()}toast(t('totp.secretCopyFailed'),true)}}
function showSyncToken(value){
 if(!syncTokenDto(value))throw Error(t('error.badResponse',t('sync.title')));
 let command=syncLaunchCommand(value),token=value.token;
 modal(`<section id="syncIssuedToken"><h2 id="modalTitle">${esc(t('sync.tokenCreated'))}</h2><p class="muted">${esc(t('sync.tokenOnce'))}</p><dl class="detail-list"><div><dt>${esc(t('sync.target'))}</dt><dd>${esc(syncScopeLabel(value.scope))}</dd></div></dl><label>${esc(t('sync.tokenName'))}<input value="${esc(value.name)}" readonly></label><label>SHNAS_SYNC_TOKEN<input id="syncTokenValue" value="${esc(token)}" readonly autocomplete="off" spellcheck="false"></label><div class="button-row"><button id="copySyncToken" class="lime" type="button">${esc(t('sync.tokenCopy'))}</button><button id="copySyncCommand" type="button">${esc(t('sync.commandCopy'))}</button></div><pre class="code-block"><code>${esc(command)}</code></pre></section>`);
 const anchor=$('#syncIssuedToken'),tokenButton=$('#copySyncToken'),commandButton=$('#copySyncCommand');
 const lease=syncDialogLease(anchor,()=>{token='';command='';anchor.querySelectorAll('input').forEach(input=>{input.value='';input.removeAttribute('value')});anchor.querySelector('code').textContent='';tokenButton.onclick=commandButton.onclick=null});
 tokenButton.onclick=()=>{if(lease.current())void copySyncText(token,'sync.tokenCopied')};commandButton.onclick=()=>{if(lease.current())void copySyncText(command,'sync.commandCopied')};
}
let syncTokenLoadGeneration=0;
async function loadSyncTokens(){
 const card=$('#desktopSyncCard'),list=$('#syncTokenList'),status=$('#syncTokenStatus');if(!card||!list||!status)return;card.classList.toggle('hidden',!capabilities.sync_tokens||!!me?.guest);if(!capabilities.sync_tokens||me?.guest)return;
 const generation=sessionGeneration,owner=me?.id,load=++syncTokenLoadGeneration,current=()=>generation===sessionGeneration&&owner===me?.id&&load===syncTokenLoadGeneration&&$('#syncTokenList')===list;status.textContent=t('sync.tokensLoading');
 try{
  const data=await json('/api/v2/sync/tokens',{sessionGeneration:generation});if(!current())return;if(!syncTokenListDto(data))throw Error(t('error.badResponse',t('sync.title')));
  status.textContent=data.items.length?'':t('sync.tokensEmpty');
  list.innerHTML=data.items.map(item=>{const state=item.revoked?t('sync.revoked'):item.active?'':t('sync.expired'),used=item.last_used?t('sync.lastUsed',dateTime(item.last_used)):t('sync.neverUsed');return `<article class="lifecycle-row"><div><b>${esc(item.name)}</b><small>${esc(syncScopeLabel(item.scope))} · ${esc(used)} · ${esc(t('sync.expires',dateTime(item.expires)))}${state?` · ${esc(state)}`:''}</small></div>${item.active?`<button class="danger" data-sync-revoke="${esc(item.id)}" data-sync-name="${esc(item.name)}">${esc(t('sync.revoke'))}</button>`:''}</article>`}).join('');
  for(const button of list.querySelectorAll('[data-sync-revoke]'))button.onclick=async()=>{if(!current()||!await confirmAction(t('sync.revokeConfirm',button.dataset.syncName))||!current())return;button.disabled=true;try{await request(`/api/v2/sync/tokens/${encodeURIComponent(button.dataset.syncRevoke)}`,{method:'DELETE',sessionGeneration:generation});if(current()){toast(t('sync.tokenRevoked'));void loadSyncTokens()}}catch(error){if(current()){status.textContent=error.message;button.disabled=false}}};
 }catch(error){if(current())status.textContent=error.message}
}
async function createSyncToken(){
 modal(`<h2 id="modalTitle">${esc(t('sync.createToken'))}</h2><p class="muted">${esc(t('sync.tokenHint'))}</p><form id="syncTokenForm" class="form"><label>${esc(t('sync.tokenName'))}<input name="name" maxlength="64" autocomplete="off" required autofocus></label><label>${esc(t('sync.target'))}<select name="scope" required disabled></select></label><p class="muted">${esc(t('sync.scopeHint'))}</p><label>${esc(t('sync.tokenTtl'))}<input name="ttl" type="number" min="1" max="365" value="90" required></label><button class="lime" disabled>${esc(t('sync.tokenCreate'))}</button><p id="syncTokenCreateStatus" class="error" role="alert"></p></form>`);
 const form=$('#syncTokenForm'),status=$('#syncTokenCreateStatus'),button=form.querySelector('button'),lease=syncDialogLease(form);let choices=[],submitted=false;
 form.onsubmit=async event=>{
  event.preventDefault();if(submitted||!lease.current())return;const requestedScope=form.elements.scope.value,name=form.elements.name.value.trim(),ttl=Number(form.elements.ttl.value);
  if(!choices.some(choice=>choice.scope===requestedScope)||!syncNameValid(name)||!Number.isInteger(ttl)||ttl<1||ttl>365){status.textContent=t('error.badResponse',t('sync.title'));return}
  submitted=true;button.disabled=true;form.elements.scope.disabled=true;status.textContent='';
  try{
   const value=await post('/api/v2/sync/tokens',{v:2,name,ttl_days:ttl,scope:requestedScope},lease.options);lease.check();
   if(!syncTokenDto(value)||value.v!==2||value.scope!==requestedScope||value.name!==name)throw Error(t('error.badResponse',t('sync.title')));
   lease.finish();showSyncToken(value);void loadSyncTokens();
  }catch(error){if(lease.current()){const rejected=Number.isInteger(error.status)&&error.status>=400&&error.status<500;status.textContent=rejected?error.message:t('sync.createUncertain');if(rejected){submitted=false;button.disabled=false;form.elements.scope.disabled=false}}}
 };
 try{const value=await json('/api/v2/folders',lease.options);lease.check();choices=syncWritableScopes(value);form.elements.scope.innerHTML=choices.map(choice=>`<option value="${esc(choice.scope)}">${esc(syncScopeLabel(choice.scope,choice.name))}</option>`).join('');form.elements.scope.disabled=false;button.disabled=false;}catch(error){if(lease.current())status.textContent=error.message}
}
/** Asks whether the computer with this code may connect. Another dialog is never replaced: the question comes when it closes. */
async function askSyncEnrollment(code,generation=sessionGeneration){
 const owner=me?.id,current=()=>generation===sessionGeneration&&owner===me?.id;
 if(!me||me.guest||!current())return;
 try{
  const value=await json(`/api/v2/sync/enroll/status?code=${encodeURIComponent(code)}`,{sessionGeneration:generation});if(!current())return;if(!syncEnrollmentDto(value,code))throw Error(t('error.badResponse',t('sync.title')));
  if(value.state!=='pending'){toast(t(['approved','delivered','acknowledged'].includes(value.state)?'sync.enrollApproved':'sync.enrollDenied'));return}
  if($('#modal').open){$('#modal').addEventListener('close',()=>void askSyncEnrollment(code,generation),{once:true});return}
  const decision=syncEnrollmentDecision(value),selected=value.v===1?'home':value.scope;
  modal(`<section id="syncEnrollmentReview"><h2 id="modalTitle">${esc(t('sync.enrollTitle'))}</h2><p>${esc(t('sync.enrollHint',value.name))}</p><dl class="detail-list"><div><dt>${esc(t('sync.enrollCode'))}</dt><dd><strong>${esc(value.user_code)}</strong></dd></div><div><dt>${esc(t('sync.tokenName'))}</dt><dd>${esc(value.name)}</dd></div><div><dt>${esc(t('sync.target'))}</dt><dd>${esc(syncScopeLabel(selected,value.scope_name))}</dd></div></dl><p class="muted">${esc(t('sync.enrollLifetime',value.ttl_days))}</p><div class="modal-actions"><button id="syncEnrollApprove" class="lime" type="button">${esc(t('sync.enrollApprove'))}</button><button id="syncEnrollDeny" class="danger" type="button">${esc(t('sync.enrollDeny'))}</button></div><p id="syncEnrollStatus" class="error" role="alert"></p></section>`);
  const anchor=$('#syncEnrollmentReview'),allow=$('#syncEnrollApprove'),deny=$('#syncEnrollDeny'),status=$('#syncEnrollStatus'),lease=syncDialogLease(anchor);let submitted=false;
  const decide=async approve=>{
   if(submitted||!lease.current())return;submitted=true;allow.disabled=deny.disabled=true;
   try{const result=await post(`/api/v2/sync/enroll/${approve?'approve':'deny'}`,decision,lease.options);lease.check();if(!syncDecisionDto(result,decision,approve))throw Error(t('error.badResponse',t('sync.title')));lease.finish();$('#modal').close();toast(t(approve?'sync.enrollApproved':'sync.enrollDenied'));void loadSyncTokens();}
   catch(error){if(lease.current()){const rejected=Number.isInteger(error.status)&&error.status>=400&&error.status<500;status.textContent=rejected?error.message:t('sync.approvalUncertain');if(rejected){submitted=false;allow.disabled=deny.disabled=false}}}
  };allow.onclick=()=>decide(true);deny.onclick=()=>decide(false);
 }catch(error){if(current())toast(error.message,true)}
}
function loadSettings(){
 const settingsGrid=$('#settingsPage .settings-grid');
 if(settingsGrid&&!$('#desktopSyncCard')){
  settingsGrid.insertAdjacentHTML('beforeend',`<article id="desktopSyncCard" class="setting-card hidden"><h3 data-i18n="sync.title"></h3><p class="muted" data-i18n="sync.subtitle"></p><p class="muted" data-i18n="sync.tokenHint"></p><button id="syncTokenCreate" class="lime" type="button" data-i18n="sync.createToken"></button><p class="muted" data-i18n="sync.clientBuild"></p><p id="syncTokenStatus" class="muted" role="status"></p><div id="syncTokenList" class="lifecycle-list"></div></article>`);
 }
 if(settingsGrid&&!$('#privacyModeCard'))settingsGrid.insertAdjacentHTML('beforeend',`<article id="privacyModeCard" class="setting-card"><h3 data-i18n="privacy.title"></h3><p class="muted" data-i18n="privacy.subtitle"></p><button id="privacyModeToggle" type="button" class="switch" role="switch" aria-checked="false"></button><p class="muted" data-i18n="privacy.hint"></p></article>`);
 if(settingsGrid&&!me?.guest&&!$('#oidcAccountCard'))settingsGrid.insertAdjacentHTML('beforeend',`<article id="oidcAccountCard" class="setting-card hidden"><h3 data-i18n="oidc.title"></h3><p class="muted" data-i18n="oidc.subtitle"></p><p id="oidcAccountState" class="muted"></p><button id="oidcAccountConnect" class="lime" type="button" data-i18n="oidc.connect"></button><p id="oidcAccountStatus" class="muted" role="status"></p></article>`);
 if(settingsGrid&&!me?.guest&&!$('#ldapAccountCard'))settingsGrid.insertAdjacentHTML('beforeend',`<article id="ldapAccountCard" class="setting-card hidden"><h3 data-i18n="ldap.title"></h3><p class="muted" data-i18n="ldap.subtitle"></p><p id="ldapAccountState" class="muted"></p><button id="ldapAccountConnect" class="lime" type="button" data-i18n="ldap.connect"></button><p id="ldapAccountStatus" class="muted" role="status"></p></article>`);
 applyLocale();
 const render=()=>{
  // Only two languages ship, so an explicit choice is clearer than a system option.
  $('#localeChoice').innerHTML=segmented(t('settings.language'),[
   {value:'ko',label:t('lang.ko')},{value:'en',label:t('lang.en')}],locale);
  $('#themeChoice').innerHTML=segmented(t('settings.theme'),THEMES.map(v=>({value:v,label:t('theme.'+v)})),preferredTheme());
  const bind=(host,apply)=>$$(`${host} button`).forEach(button=>button.onclick=()=>{
   $$(`${host} button`).forEach(other=>other.setAttribute('aria-checked',String(other===button)));
   apply(button.dataset.value);
  });
  bind('#localeChoice',value=>setLocalePreference(value).then(()=>{render();toast(t('settings.saved'))},error=>toast(error.message,true)));
  bind('#themeChoice',value=>{setTheme(value);toast(t('settings.saved'))});
 };
 render();
 if(me){
  $('#settingsUser').textContent=me.username;
  $('#settingsRole').textContent=t('role.'+(me.role==='admin'?'admin':'user'));
  $('#settingsQuota').textContent=me.quota_bytes?`${Number.isFinite(me.usage_bytes)?fmt(me.usage_bytes):'—'} / ${fmt(me.quota_bytes)}`:'—';
 }
 // applyLocale() rewrites every [data-i18n] node, so the key has to move with the
 // heading rather than being assigned as text.
 const setStorageHeading=key=>{
  const node=$('#storageHeading');
  if(!node)return;
  node.dataset.i18n=key;
  node.textContent=t(key);
 };
 // The storage card answers "how much room do I have", so a plain user sees their
 // own quota. Appliance-wide figures belong to the admin dashboard, and only an
 // administrator can act on them.
 if(me?.role==='admin'){
  setStorageHeading('settings.storageAppliance');
  json('/api/v2/storage?scope=home').then(d=>{
   const storage=d.appliance||d;
   $('#settingsDiskTotal').textContent=fmt(storage.total);
   $('#settingsDiskFree').textContent=fmt(storage.free);
   $('#settingsPolicy').textContent=t('policy.appliance');
  }).catch(()=>{
   ['#settingsDiskTotal','#settingsDiskFree','#settingsPolicy'].forEach(id=>{if($(id))$(id).textContent='—'});
  });
 }else if(me){
  setStorageHeading('settings.storageMine');
  const quota=me.quota_bytes||0,used=me.usage_bytes||0;
  $('#settingsDiskTotal').textContent=quota?fmt(quota):t('label.unlimited');
  $('#settingsDiskFree').textContent=quota?fmt(Math.max(0,quota-used)):'—';
  $('#settingsPolicy').textContent=t('policy.quota');
 }
 applyGuestSettings();
 if(me?.guest)return;
 loadProfile();
 syncPrivacyControls();
 loadOidcStatus();
 loadLdapStatus();
 loadSyncTokens();
 $('#syncTokenCreate').onclick=createSyncToken;
 $('#privacyModeToggle').onclick=async()=>{
  const next=!privacyMode;const button=$('#privacyModeToggle');button.disabled=true;
  try{const saved=await post('/api/v2/me/privacy',{v:1,enabled:next});privacyMode=!!saved.enabled;if(me)me.privacy_mode=privacyMode;applyPrivacyShell();syncPrivacyControls();toast(t('privacy.saved'))}
  catch(error){toast(t('privacy.failed'),true)}finally{button.disabled=false}
 };
}
// The profile lives on the account, so it follows the user across devices.
function loadProfile(){
 const form=$('#profileForm');
 if(!form)return;
 const profile=me?.profile||{};
 form.display_name.value=profile.display_name||'';
 form.email.value=profile.email||'';
 form.timezone.value=profile.timezone||'';
 const options=$('#timezoneOptions');
 if(options&&!options.childElementCount){
  const zones=typeof Intl.supportedValuesOf==='function'?Intl.supportedValuesOf('timeZone'):[Intl.DateTimeFormat().resolvedOptions().timeZone];
  options.innerHTML=zones.filter(Boolean).map(zone=>`<option value="${esc(zone)}"></option>`).join('');
 }
 if($('#settingsCreated'))$('#settingsCreated').textContent=me?.created?dateTime(me.created):'—';
 if($('#settingsPasswordAge'))$('#settingsPasswordAge').textContent=me?.password_changed?dateTime(me.password_changed):'—';
 form.onsubmit=async event=>{
  event.preventDefault();
  const status=$('#profileStatus');
  const body={display_name:form.display_name.value,email:form.email.value,timezone:form.timezone.value,locale:me?.profile?.locale||''};
  try{
   const d=await post('/api/v2/me/profile',{v:1,...body});
   if(me)me.profile=d.profile;
   renderAccountButton();
   status.textContent=t('settings.saved');
   toast(t('settings.saved'));
  }catch(e){status.textContent=e.message;toast(e.message,true)}
 };
 $('#settingsSignOutAll').onclick=async()=>{
  if(!await confirmAction(t('confirm.signOutAll')))return;
  try{await post('/api/v2/me/sessions/revoke',{v:1});toast(t('toast.signedOutAll'));showLogin()}catch(e){toast(e.message,true)}
 };
}
async function loadOidcStatus(){
 const card=$('#oidcAccountCard');if(!card||me?.guest)return;card.classList.toggle('hidden',!capabilities.oidc);if(!capabilities.oidc)return;
 const state=$('#oidcAccountState'),status=$('#oidcAccountStatus'),button=$('#oidcAccountConnect');status.textContent='';button.disabled=true;
 try{
  const data=await json('/api/v2/oidc/status');if(data?.v!==1||data.enabled!==true||typeof data.linked!=='boolean')throw Error(t('error.badResponse',t('oidc.title')));
  state.textContent=data.linked?`${t('oidc.linked')}${data.last_login?` · ${t('oidc.lastLogin',dateTime(data.last_login))}`:''}`:t('oidc.notLinked');button.classList.toggle('hidden',data.linked);button.disabled=data.linked;
  if(!data.linked)button.onclick=async()=>{button.disabled=true;status.textContent=t('oidc.connecting');try{const result=await post('/api/v2/oidc/link/start',{});const target=new URL(result.authorization_url);if(target.protocol!=='https:'||target.username||target.password||!target.hostname)throw Error(t('error.badResponse',t('oidc.title')));location.assign(target.href)}catch(error){status.textContent=error.message;button.disabled=false}};
 }catch(error){state.textContent=error.message;button.classList.add('hidden')}
}
function linkLdapAccount(){
 modal(`<h2 id="modalTitle">${esc(t('ldap.linkModalTitle'))}</h2><p class="muted">${esc(t('ldap.linkHint'))}</p><form id="ldapLinkForm" class="form"><label>${esc(t('ldap.directoryUsername'))}<input name="username" maxlength="256" autocomplete="username" autocapitalize="none" spellcheck="false" required autofocus></label><label>${esc(t('ldap.directoryPassword'))}<input name="password" type="password" maxlength="4096" autocomplete="current-password" required></label><button class="lime">${esc(t('ldap.connect'))}</button><p id="ldapLinkStatus" class="error" role="alert"></p></form>`);const form=$('#ldapLinkForm');form.onsubmit=async event=>{event.preventDefault();const button=form.querySelector('button');button.disabled=true;try{await post('/api/v2/ldap/link',{v:1,username:form.username.value.trim(),password:form.password.value});form.password.value='';$('#modal').close();toast(t('ldap.saved'));loadLdapStatus()}catch(error){form.password.value='';$('#ldapLinkStatus').textContent=error.message;button.disabled=false}};
}
async function loadLdapStatus(){
 const card=$('#ldapAccountCard');if(!card||me?.guest)return;card.classList.toggle('hidden',!capabilities.ldap);if(!capabilities.ldap)return;
 const state=$('#ldapAccountState'),status=$('#ldapAccountStatus'),button=$('#ldapAccountConnect');status.textContent='';button.disabled=true;
 try{const data=await json('/api/v2/ldap/status');if(data?.v!==1||data.enabled!==true||typeof data.linked!=='boolean')throw Error(t('error.badResponse',t('ldap.title')));state.textContent=data.linked?`${t('ldap.linked')}${data.directory_username?` · ${data.directory_username}`:''}${data.last_verified?` · ${t('ldap.lastLogin',dateTime(data.last_verified))}`:''}`:t('ldap.notLinked');button.classList.toggle('hidden',data.linked);button.disabled=data.linked;if(!data.linked)button.onclick=linkLdapAccount}catch(error){state.textContent=error.message;button.classList.add('hidden')}
}
const SNAPSHOT_INTERVALS=[[3600,'backup.hourly'],[86400,'backup.daily'],[604800,'backup.weekly'],[2592000,'backup.monthly']];
function snapshotScopeName(id){
 if(id==='home')return t('page.files');
 if(id==='shared')return scopeName('shared');
 const folder=teamFolders.find(f=>'team:'+f.id===id);
 return folder?folder.name:id;
}
function snapshotRestorePathDialog(id){
 modal(`<h2 id="modalTitle">${esc(t('snapshot.partialRestore'))}</h2><form id="snapshotRestorePathForm" class="form">`
  +`<label>${esc(t('snapshot.restorePath'))}<input name="path" maxlength="1024" required autocomplete="off" placeholder="Documents/report.docx"></label>`
  +`<p class="muted">${esc(t('snapshot.restorePathHint'))}</p>`
  +`<button class="lime" type="submit">${esc(t('action.continue'))}</button>`
  +`<p id="snapshotRestorePathError" class="error" role="alert"></p></form>`);
 $('#snapshotRestorePathForm').onsubmit=async event=>{
  event.preventDefault();const path=event.currentTarget.path.value.trim();if(!path)return;
  if(!await confirmAction(t('snapshot.confirmPartialRestore')))return;
  try{await post('/api/v2/snapshots/restore-path',{v:1,id,path});$('#modal').close();toast(t('snapshot.pathRestored'));loadSnapshots();if(currentPage==='files')loadFiles()}
  catch(e){$('#snapshotRestorePathError').textContent=e.message}
 };
}
async function loadSnapshots(){
 const status=$('#snapshotStatus');
 try{
  const d=await json('/api/v2/snapshots');
  const rows=Array.isArray(d.snapshots)?d.snapshots:[];
  const scopeName=snapshotScopeName;
  renderSnapshotSchedules(Array.isArray(d.schedules)?d.schedules:[]);
  const now=Date.now()/1000;
  rowList('#snapshotList',rows,x=>{const locked=Number(x.locked_until)>now;return `<article class="lifecycle-row${locked?' is-locked':''}"><div><b>${esc(x.label)}</b>`
   +`<small>${esc(scopeName(x.scope))} · ${dateTime(x.created)} · ${esc(t('snapshot.files',x.files))} · ${esc(fmt(x.bytes))}</small>`
   +(locked?`<span class="snapshot-lock-badge">${esc(t('snapshot.lockedUntil',dateTime(x.locked_until)))}</span>`:'')+`</div>`
   +`<button class="quiet" data-verify-snapshot="${esc(x.id)}">${esc(t('snapshot.verify'))}</button>`
   +`<button class="quiet" data-restore-path-snapshot="${esc(x.id)}">${esc(t('snapshot.partialRestore'))}</button>`
   +`<button data-restore-snapshot="${esc(x.id)}">${esc(t('snapshot.restore'))}</button>`
   +`<button class="quiet" data-lock-snapshot="${esc(x.id)}" data-locked-until="${Number(x.locked_until)||0}">${esc(t(locked?'snapshot.lockExtend':'snapshot.lock'))}</button>`
   +(locked?'':`<button class="quiet danger" data-drop-snapshot="${esc(x.id)}">${esc(t('admin.delete'))}</button>`)+`</article>`});
  $$('[data-lock-snapshot]').forEach(b=>b.onclick=()=>snapshotLockDialog(b.dataset.lockSnapshot,Number(b.dataset.lockedUntil)||0));
  $('#snapshotEmpty').classList.toggle('hidden',!!rows.length);
  if(status){const health=d.health||{},backend=health.backend||{};status.textContent=health.invalid?t('snapshot.healthCritical'):health.legacy?t('snapshot.healthLegacy',health.legacy):backend.fallback?t('snapshot.healthFallback'):'';}
  $$('[data-verify-snapshot]').forEach(b=>b.onclick=async()=>{
   b.disabled=true;
   try{const d=await post('/api/v2/snapshots/verify',{v:1,id:b.dataset.verifySnapshot});const state=d.integrity?.status||'corrupt';toast(t(state==='ok'?'snapshot.verifiedOk':state==='legacy'?'snapshot.verifiedLegacy':'snapshot.verifiedCorrupt'),state==='corrupt')}
   catch(e){toast(e.message,true)}finally{b.disabled=false}
  });
  $$('[data-restore-path-snapshot]').forEach(b=>b.onclick=()=>snapshotRestorePathDialog(b.dataset.restorePathSnapshot));
  $$('[data-restore-snapshot]').forEach(b=>b.onclick=async()=>{
   if(!await confirmAction(t('snapshot.confirmRestore')))return;
   b.disabled=true;
   try{
    await post('/api/v2/snapshots/restore',{v:1,id:b.dataset.restoreSnapshot});
    toast(t('snapshot.restored'));loadSnapshots();
    if(currentPage==='files')loadFiles();
   }catch(e){toast(e.message,true)}
   finally{b.disabled=false}
  });
  $$('[data-drop-snapshot]').forEach(b=>b.onclick=async()=>{
   try{await request('/api/v2/snapshots/'+b.dataset.dropSnapshot,{method:'DELETE'});toast(t('snapshot.deleted'));loadSnapshots()}
   catch(e){toast(e.message,true)}
  });
 }catch(e){if(status)status.textContent=e.message}
}
$('#createSnapshot').onclick=()=>{
 if(scope==='shared'&&me?.role!=='admin'){toast(t('snapshot.sharedAdminOnly'),true);return}
 askName(t('snapshot.create'),async label=>{
  await post('/api/v2/snapshots',{v:1,scope,label});
  toast(t('snapshot.created'));loadSnapshots();
 });
};
function snapshotIntervalLabel(seconds){
 const match=SNAPSHOT_INTERVALS.find(([value])=>value===seconds);
 return match?t(match[1]):t('backup.everyHours',Math.round(seconds/3600));
}
// Scheduled snapshots are what makes rollback useful in practice: nobody
// remembers to capture a folder before the mistake that needs undoing.
function snapshotLockDialog(id,lockedUntil){
 const remaining=Math.max(0,Math.ceil((lockedUntil-Date.now()/1000)/86400)),min=Math.min(365,remaining+1),initial=Math.min(365,Math.max(min,30));
 modal(`<h2 id="modalTitle">${esc(t('snapshot.lockTitle'))}</h2><p class="muted">${esc(t('snapshot.lockHint'))}</p><form id="snapshotLockForm" class="form">`
  +`<label>${esc(t('snapshot.lockDays'))}<input name="days" type="number" inputmode="numeric" min="${min}" max="365" value="${initial}" required></label>`
  +`<button class="lime" type="submit">${esc(t('snapshot.lock'))}</button><p id="snapshotLockError" class="error" role="alert"></p></form>`);
 $('#snapshotLockForm').onsubmit=async event=>{
  event.preventDefault();const form=event.currentTarget,button=form.querySelector('button[type=submit]');button.disabled=true;
  try{await post('/api/v2/snapshots/lock',{v:1,id,days:Number(form.days.value)});$('#modal').close();toast(t('snapshot.locked'));loadSnapshots()}
  catch(e){$('#snapshotLockError').textContent=e.message}finally{button.disabled=false}
 };
}
function renderSnapshotSchedules(rows){
 const host=$('#snapshotScheduleList');
 if(!host)return;
 rowList('#snapshotScheduleList',rows,x=>`<article class="lifecycle-row"><div><b>${esc(snapshotScopeName(x.scope))}</b>`
  +`<small>${esc(snapshotIntervalLabel(x.interval_seconds))} · ${esc(t('backup.keep',x.keep_count))}`
  +`${x.lock_days>0?` · ${esc(t('snapshot.lockDaysShort',Number(x.lock_days)))}`:''} · ${esc(x.last_state?t('backup.last',t('backup.state.'+x.last_state,x.last_state),dateTime(x.last_run)):t('snapshot.nextRun',dateTime(x.next_run)))}</small></div>`
  +`<button data-edit-snapshot-schedule="${esc(x.scope)}" data-interval="${x.interval_seconds}" data-keep="${x.keep_count}" data-lock-days="${Number(x.lock_days)||0}" data-enabled="${x.enabled}">${esc(t('snapshot.scheduleEdit'))}</button>`
  +`<button class="quiet danger" data-drop-snapshot-schedule="${esc(x.id)}">${esc(t('admin.delete'))}</button></article>`);
 $$('[data-edit-snapshot-schedule]').forEach(b=>b.onclick=()=>snapshotScheduleDialog({
  scope:b.dataset.editSnapshotSchedule,interval_seconds:Number(b.dataset.interval),
  keep_count:Number(b.dataset.keep),lock_days:Number(b.dataset.lockDays)||0,enabled:b.dataset.enabled==='true'}));
 $$('[data-drop-snapshot-schedule]').forEach(b=>b.onclick=async()=>{
  try{await request('/api/v2/snapshots/schedule/'+b.dataset.dropSnapshotSchedule,{method:'DELETE'});
   toast(t('snapshot.scheduleDeleted'));loadSnapshots()}
  catch(e){toast(e.message,true)}
 });
}
function snapshotScheduleDialog(existing){
 const current=existing||{scope,interval_seconds:86400,keep_count:7,lock_days:0,enabled:true};
 const scopes=[['home',t('page.files')],...(me?.role==='admin'?[['shared',scopeName('shared')]]:[]),...teamFolders.map(f=>['team:'+f.id,f.name])];
 modal(`<h2 id="modalTitle">${esc(t('snapshot.schedule'))}</h2><form id="snapshotScheduleForm" class="form">`
  +`<label>${esc(t('backup.scope'))}<select name="scope">`
  +scopes.map(([value,label])=>`<option value="${esc(value)}"${value===current.scope?' selected':''}>${esc(label)}</option>`).join('')+'</select></label>'
  +`<label>${esc(t('backup.interval'))}<select name="interval">`
  +SNAPSHOT_INTERVALS.map(([value,key])=>`<option value="${value}"${value===current.interval_seconds?' selected':''}>${esc(t(key))}</option>`).join('')+'</select></label>'
  +`<label>${esc(t('backup.keepLabel'))}<input name="keep" type="number" min="1" max="20" value="${current.keep_count}" required><small class="muted">${esc(t('snapshot.retentionHint'))}</small></label>`
  +`<label>${esc(t('snapshot.scheduleLockDays'))}<input name="lockDays" type="number" inputmode="numeric" min="0" max="365" value="${Number(current.lock_days)||0}" required></label>`
  +`<label><input name="enabled" type="checkbox"${current.enabled?' checked':''}> ${esc(t('snapshot.scheduleEnabled'))}</label>`
  +`<button class="lime" type="submit">${esc(t('action.save'))}</button>`
  +`<p id="snapshotScheduleError" class="error" role="alert"></p></form>`);
 $('#snapshotScheduleForm').onsubmit=async event=>{
  event.preventDefault();
  const form=event.currentTarget;
  try{
   await post('/api/v2/snapshots/schedule',{v:1,scope:form.scope.value,
    interval_seconds:Number(form.interval.value),keep_count:Number(form.keep.value),lock_days:Number(form.lockDays.value),enabled:form.enabled.checked});
   $('#modal').close();toast(t('snapshot.scheduleSaved'));loadSnapshots();
  }catch(e){$('#snapshotScheduleError').textContent=e.message}
 };
}
$('#scheduleSnapshot').onclick=()=>snapshotScheduleDialog(null);
let myGroups=[],directory=[];
async function loadMyTeams(){
 const folderStatus=$('#myFolderStatus'),groupStatus=$('#myGroupStatus');
 try{
  const [folders,groups,people]=await Promise.all([
   json('/api/v2/folders'),json('/api/v2/groups'),json('/api/v2/directory')]);
  teamFolders=Array.isArray(folders.folders)?folders.folders:[];
  myGroups=Array.isArray(groups.groups)?groups.groups:[];
  directory=Array.isArray(people.users)?people.users:[];
  renderScopeTabs();
  rowList('#myFolderList',teamFolders,f=>`<article class="lifecycle-row"><div><b>${esc(f.name)}</b>`
   +`<small>${esc(t('access.'+f.access))} · ${esc(folderCapacity(f))}${f.manageable&&f.grants?' · '+esc(t('team.shareCount',f.grants.length)):''}</small></div>`
   +(f.manageable?`<button data-share-folder="${esc(f.id)}">${esc(t('team.share'))}</button>`
                 +`<button data-folder-quota="${esc(f.id)}">${esc(t('folder.limit'))}</button>`
                 +`<button class="quiet danger" data-drop-folder="${esc(f.id)}">${esc(t('admin.delete'))}</button>`
                 :'<span></span><span></span>')+'</article>');
  for(const button of $$('[data-folder-quota]'))button.onclick=()=>{
   const folder=teamFolders.find(f=>f.id===button.dataset.folderQuota);
   if(folder)folderQuotaForm(folder,'/api/v2/folders/quota',loadMyTeams);
  };
  $('#myFolderEmpty').classList.toggle('hidden',!!teamFolders.length);
  rowList('#myGroupList',myGroups,g=>`<article class="lifecycle-row"><div><b>${esc(g.name)}</b>`
   +`<small>${esc(t('admin.memberCount',g.members.length))}</small></div>`
   +(g.manageable?`<button data-my-members="${esc(g.id)}">${esc(t('admin.members'))}</button>`
                 +`<button class="quiet danger" data-drop-my-group="${esc(g.id)}">${esc(t('admin.delete'))}</button>`
                 :'<span></span><span></span>')+'</article>');
  $('#myGroupEmpty').classList.toggle('hidden',!!myGroups.length);
  if(folderStatus)folderStatus.textContent='';
  if(groupStatus)groupStatus.textContent='';
  $$('[data-share-folder]').forEach(b=>b.onclick=()=>openFolderSharing(teamFolders.find(f=>f.id===b.dataset.shareFolder)));
  $$('[data-my-members]').forEach(b=>b.onclick=()=>openMyGroupMembers(myGroups.find(g=>g.id===b.dataset.myMembers)));
  $$('[data-drop-folder]').forEach(b=>b.onclick=()=>confirmFolderDelete(b.dataset.dropFolder));
  $$('[data-drop-my-group]').forEach(b=>b.onclick=async()=>{
   try{await request('/api/v2/groups/'+b.dataset.dropMyGroup,{method:'DELETE'});toast(t('admin.groupDeleted'));loadMyTeams()}
   catch(e){toast(e.message,true)}
  });
 }catch(e){
  if(folderStatus)folderStatus.textContent=e.message;
  if(groupStatus)groupStatus.textContent=e.message;
 }
}
async function confirmFolderDelete(folderId){
 const folder=teamFolders.find(f=>f.id===folderId);
 const name=folder?folder.name:'';
 const drop=async force=>{
  await request('/api/v2/folders/'+folderId+(force?'?force=1':''),{method:'DELETE'});
  toast(t('team.folderDeleted'));loadMyTeams();
  if(scope==='team:'+folderId){scope='home';path='';syncRoute();loadFiles();loadQuota()}
 };
 // Deleting a shared folder affects everyone it was shared with, so always ask first.
 modal(`<h2 id="modalTitle">${esc(t('team.deleteTitle'))}</h2>`
  +`<p>${esc(t('team.deleteWarning',name))}</p>`
  +`<div class="modal-actions"><button id="confirmFolderDrop" class="danger">${esc(t('admin.delete'))}</button>`
  +`<button id="cancelFolderDrop">${esc(t('action.cancel'))}</button></div>`
  +`<p id="folderDropError" class="error" role="alert"></p>`);
 $('#cancelFolderDrop').onclick=()=>$('#modal').close();
 $('#confirmFolderDrop').onclick=async()=>{
  try{await drop(false);$('#modal').close()}
  catch(error){
   if(error.code!=='folder-not-empty'){$('#folderDropError').textContent=error.message;return}
   // A second, explicit confirmation is required to discard the contents.
   $('#folderDropError').textContent=t('team.confirmForce');
   const again=$('#confirmFolderDrop');
   again.textContent=t('team.deleteEverything');
   again.onclick=async()=>{
    try{await drop(true);$('#modal').close()}
    catch(final){$('#folderDropError').textContent=final.message}
   };
  }
 };
}
function openFolderSharing(folder){
 if(!folder)return;
 const levels=['none','read','write','manage'];
 const current=(kind,id)=>{
  const grant=(folder.grants||[]).find(g=>g.subject_kind===kind&&g.subject_id===id);
  return grant?grant.access:'none';
 };
 const row=(kind,id,label,detail)=>`<article class="lifecycle-row"><div><b>${esc(label)}</b><small>${esc(detail)}</small></div>`
  +`<div class="segmented" role="radiogroup" aria-label="${esc(label)}">`
  +levels.map(level=>`<button type="button" role="radio" aria-checked="${current(kind,id)===level}" data-tip="${esc(t('access.hint.'+level))}"`
   +` data-grant-kind="${kind}" data-grant-id="${esc(id)}" data-grant-level="${level}">${esc(t('access.'+level))}</button>`).join('')
  +'</div></article>';
 modal(`<h2 id="modalTitle">${esc(folder.name)}</h2><p class="muted">${esc(t('access.legend'))}</p><div class="lifecycle-list">`
  +myGroups.map(g=>row('group',g.id,g.name,t('admin.group'))).join('')
  +directory.filter(u=>u.id!==me?.id).map(u=>row('user',u.id,u.username,t('admin.user'))).join('')
  +'</div>');
 $$('[data-grant-level]').forEach(b=>b.onclick=async()=>{
  const {grantKind,grantId,grantLevel}=b.dataset;
  try{
   await post('/api/v2/folders/grant',{v:1,folder_id:folder.id,subject_kind:grantKind,subject_id:grantId,access:grantLevel});
   folder.grants=(folder.grants||[]).filter(g=>!(g.subject_kind===grantKind&&g.subject_id===grantId));
   if(grantLevel!=='none')folder.grants.push({subject_kind:grantKind,subject_id:grantId,access:grantLevel});
   for(const peer of $$(`[data-grant-kind="${grantKind}"][data-grant-id="${grantId}"]`))
    peer.setAttribute('aria-checked',String(peer===b));
   loadMyTeams();
  }catch(e){toast(e.message,true)}
 });
}
function openMyGroupMembers(group){
 if(!group)return;
 modal(`<h2 id="modalTitle">${esc(group.name)}</h2><div id="myMemberList" class="lifecycle-list"></div>`);
 const render=()=>{
  rowList('#myMemberList',directory.filter(u=>u.id!==me?.id),u=>`<article class="lifecycle-row"><div><b>${esc(u.username)}</b></div>`
   +`<button data-toggle-my-member="${esc(u.id)}" aria-pressed="${group.members.includes(u.id)}">`
   +`${esc(group.members.includes(u.id)?t('admin.remove'):t('admin.add'))}</button><span></span></article>`);
  $$('[data-toggle-my-member]').forEach(b=>b.onclick=async()=>{
   const uid=b.dataset.toggleMyMember,member=!group.members.includes(uid);
   try{
    await post('/api/v2/groups/members',{v:1,group_id:group.id,user_id:uid,member});
    if(member)group.members.push(uid);else group.members=group.members.filter(x=>x!==uid);
    render();loadMyTeams();
   }catch(e){toast(e.message,true)}
  });
 };
 render();
}
$('#createMyFolder').onclick=()=>askName(t('team.newFolder'),async name=>{
 await post('/api/v2/folders',{v:1,name});toast(t('team.folderCreated'));loadMyTeams();
});
$('#createMyGroup').onclick=()=>askName(t('team.newGroup'),async name=>{
 await post('/api/v2/groups',{v:1,name});toast(t('admin.groupCreated'));loadMyTeams();
});
$('#settingsPassword').onclick=openPasswordChange;
$('#refreshActivity').onclick=loadActivity;
async function loadActivity(){
 const status=$('#activityStatus');
 if(!status)return;
 status.textContent=t('activity.loading');
 try{
  const d=await json('/api/v2/me/activity?limit=25');
  const rows=Array.isArray(d.events)?d.events:[];
  rowList('#activityList',rows,x=>`<article class="lifecycle-row"><div><b>${esc(actionLabel(x.action))}</b><small>${esc(dateTime(x.created))}${x.path?` · ${esc(x.path)}`:''}</small></div></article>`);
  $('#activityEmpty').classList.toggle('hidden',!!rows.length);
  status.textContent='';
 }catch(e){$('#activityList').replaceChildren();$('#activityEmpty').classList.add('hidden');status.textContent=e.message}
}
function notificationStateText(config){if(!config.enabled)return t('notify.off');const p=config.provider;if(p.kind==='email')return t('notify.usingEmail',p.email_to);if(p.kind==='web_push')return t('notify.usingPush');return t('notify.using',p.destination_env)}
function notificationConfigDto(d){if(!exactDto(d,['enabled','provider'])||typeof d.enabled!=='boolean'||!d.provider)return false;const p=d.provider;if(p.kind==='webhook')return Object.keys(p).length===2&&typeof p.destination_env==='string';if(p.kind==='email')return Object.keys(p).length===8&&typeof p.email_to==='string'&&typeof p.smtp_host==='string'&&Number.isInteger(p.smtp_port)&&typeof p.smtp_security==='string'&&typeof p.smtp_from==='string'&&typeof p.smtp_username_env==='string'&&typeof p.smtp_password_env==='string';if(p.kind==='web_push')return Object.keys(p).length===1;return false}
// Web push, browser side.
//
// The VAPID public key has to reach pushManager.subscribe as raw bytes, not
// base64, so it is decoded here. Browsers hand out unpadded URL-safe base64,
// which atob cannot read directly.
function pushKeyBytes(value){const normalized=String(value).replace(/-/g,"+").replace(/_/g,"/");const padded=normalized+"=".repeat((4-normalized.length%4)%4);const raw=atob(padded);const out=new Uint8Array(raw.length);for(let i=0;i<raw.length;i+=1)out[i]=raw.charCodeAt(i);return out}
function pushSupported(){return "serviceWorker" in navigator&&"PushManager" in window&&"Notification" in window}
// Register this browser. Returns a message key on failure so the caller can
// show one toast rather than each step inventing its own wording.
// The permission is asked for first: Safari allows that only right after the press, not after an answer from the server.
const pushOnApple=()=>/iPhone|iPad|iPod/.test(navigator.userAgent)||/Macintosh/.test(navigator.userAgent)&&navigator.maxTouchPoints>1;
function pushObstacle(){if(window.ShNASAndroid)return "notify.pushApp";if(!isSecureContext)return "notify.pushHttps";if(pushSupported())return "";return pushOnApple()&&!matchMedia("(display-mode: standalone)").matches?"notify.pushApple":"notify.pushUnsupported"}
async function pushSubscribe(){const obstacle=pushObstacle();if(obstacle)return obstacle;const permission=await Notification.requestPermission();if(permission!=="granted")return "notify.pushDenied";let key;try{const d=await json("/api/v2/notifications/push/key");if(!d||d.configured!==true||typeof d.public_key!=="string"||!d.public_key)return "notify.pushNotConfigured";key=d.public_key}catch(e){return "notify.pushNotConfigured"}const registration=await navigator.serviceWorker.ready;let subscription=await registration.pushManager.getSubscription();
// A subscription made against a different application key cannot be reused,
// and re-subscribing with a new key silently fails on some browsers, so the
// stale one is dropped first.
if(subscription){const existing=subscription.options&&subscription.options.applicationServerKey;const wanted=pushKeyBytes(key);const same=existing&&new Uint8Array(existing).every((b,i)=>b===wanted[i])&&new Uint8Array(existing).length===wanted.length;if(!same){try{await subscription.unsubscribe()}catch(e){}subscription=null}}
if(!subscription)subscription=await registration.pushManager.subscribe({userVisibleOnly:true,applicationServerKey:pushKeyBytes(key)});const raw=subscription.toJSON();if(!raw||!raw.endpoint||!raw.keys||!raw.keys.p256dh||!raw.keys.auth)return "notify.pushUnsupported";await post("/api/v2/notifications/push/subscribe",{v:1,endpoint:raw.endpoint,keys:{p256dh:raw.keys.p256dh,auth:raw.keys.auth},label:pushLabel()});return ""}
// A short, human label so a person can tell their phone from their laptop in
// the list. Deliberately coarse: the full user agent string is fingerprinting.
function pushLabel(){const ua=navigator.userAgent||"";const platform=/Android/i.test(ua)?"Android":/iPhone|iPad|iPod/i.test(ua)?"iOS":/Macintosh/i.test(ua)?"macOS":/Windows/i.test(ua)?"Windows":/Linux/i.test(ua)?"Linux":"";const browser=/Edg\//.test(ua)?"Edge":/OPR\//.test(ua)?"Opera":/Chrome\//.test(ua)?"Chrome":/Firefox\//.test(ua)?"Firefox":/Safari\//.test(ua)?"Safari":"";return [browser,platform].filter(Boolean).join(" ")||"Browser"}
async function pushUnsubscribe(){const body={v:1};if(pushSupported()){try{const registration=await navigator.serviceWorker.ready;const subscription=await registration.pushManager.getSubscription();if(subscription){body.endpoint=subscription.endpoint;try{await subscription.unsubscribe()}catch(e){}}}catch(e){}}if(!body.endpoint)return false;await post("/api/v2/notifications/push/unsubscribe",body);return true}

$('#notificationSettings').onclick=async()=>{if(!capabilities.notifications)return;try{const current=await json('/api/v2/notifications/config');if(!notificationConfigDto(current))throw Error(t('error.badResponse',t('security.notifications')));const p=current.provider,isEmail=p.kind==='email',admin=me?.role==='admin';const webhookEnv='NAS_NOTIFICATION_[A-Z0-9_]{1,100}',mailEnv='NAS_SMTP_[A-Z0-9_]{1,100}';modal('<h2 id="modalTitle">'+esc(t('security.notificationSettings'))+'</h2>'+'<form id="notificationForm" class="form">'+'<label><input name="enabled" type="checkbox"> '+esc(t('notify.enable'))+'</label>'+'<label>'+esc(t('notify.channel'))+'<select name="channel">'+'<option value="web_push">'+esc(t('notify.channelPush'))+'</option>'+(admin?'<option value="email">'+esc(t('notify.channelEmail'))+'</option><option value="webhook">'+esc(t('notify.channelWebhook'))+'</option>':'')+'</select></label>'+'<div id="notifyWebhookFields" class="form">'+'<label>'+esc(t('notify.destinationEnv'))+'<input name="destinationEnv" autocomplete="off" pattern="'+webhookEnv+'"></label>'+'<p class="muted">'+esc(t('notify.hint'))+'</p></div>'+'<div id="notifyEmailFields" class="form">'+'<label>'+esc(t('notify.emailTo'))+'<input name="emailTo" type="email" autocomplete="off" inputmode="email"></label>'+'<label>'+esc(t('notify.smtpHost'))+'<input name="smtpHost" autocomplete="off" spellcheck="false"></label>'+'<label>'+esc(t('notify.smtpSecurity'))+'<select name="smtpSecurity">'+'<option value="starttls">'+esc(t('notify.securityStarttls'))+'</option>'+'<option value="implicit_tls">'+esc(t('notify.securityImplicit'))+'</option>'+'</select></label>'+'<label>'+esc(t('notify.smtpPort'))+'<input name="smtpPort" type="number" min="1" max="65535" inputmode="numeric"></label>'+'<label>'+esc(t('notify.smtpFrom'))+'<input name="smtpFrom" type="email" autocomplete="off" inputmode="email"></label>'+'<label>'+esc(t('notify.smtpUsernameEnv'))+'<input name="smtpUsernameEnv" autocomplete="off" pattern="'+mailEnv+'"></label>'+'<label>'+esc(t('notify.smtpPasswordEnv'))+'<input name="smtpPasswordEnv" autocomplete="off" pattern="'+mailEnv+'"></label>'+'<p class="muted">'+esc(t('notify.emailHint'))+'</p></div>'+'<div id="notifyPushFields" class="form">'+'<p id="notifyPushHint" class="muted">'+esc(t('notify.pushHint'))+'</p>'+'<p id="notifyPushState" class="muted"></p>'+'<div class="button-row">'+'<button type="button" id="notifyPushEnable" class="lime">'+esc(t('notify.pushSubscribe'))+'</button>'+'<button type="button" id="notifyPushRemove">'+esc(t('notify.pushUnsubscribe'))+'</button>'+'<button type="button" id="notifyPushTest">'+esc(t('notify.pushTest'))+'</button>'+'</div></div>'+'<button class="lime" data-save>'+esc(t('action.save'))+'</button></form>');const form=$('#notificationForm');form.enabled.checked=current.enabled;form.channel.value=admin&&(current.enabled||isEmail)?p.kind:'web_push';form.destinationEnv.value=p.destination_env||'NAS_NOTIFICATION_WEBHOOK_URL';form.emailTo.value=isEmail?p.email_to:'';form.smtpHost.value=isEmail?p.smtp_host:'';form.smtpPort.value=isEmail?String(p.smtp_port):'587';form.smtpSecurity.value=isEmail&&p.smtp_security==='implicit_tls'?'implicit_tls':'starttls';form.smtpFrom.value=isEmail?p.smtp_from:'';form.smtpUsernameEnv.value=isEmail&&p.smtp_username_env||'NAS_SMTP_USERNAME';form.smtpPasswordEnv.value=isEmail&&p.smtp_password_env||'NAS_SMTP_PASSWORD';let pushDevices=null;const refreshPushState=async()=>{const target=$('#notifyPushState');if(!target)return;try{const d=await json('/api/v2/notifications/push/subscriptions');const rows=Array.isArray(d.subscriptions)?d.subscriptions:[];pushDevices=rows.length;target.textContent=rows.length?t('notify.pushDevices',rows.length)+' · '+rows.map(x=>x.label||t('label.unknown')).join(', '):t('notify.pushNone')}catch(e){target.textContent=t('notify.pushNone')}};const syncFields=()=>{const channel=form.channel.value,email=channel==='email',push=channel==='web_push';$('#notifyWebhookFields').classList.toggle('hidden',email||push);$('#notifyEmailFields').classList.toggle('hidden',!email);$('#notifyPushFields').classList.toggle('hidden',!push);form.querySelector('[data-save]').classList.toggle('lime',!push);if(push)refreshPushState()};form.channel.onchange=syncFields;syncFields();const obstacle=pushObstacle();if(obstacle){$('#notifyPushHint').textContent=t(obstacle);for(const id of ['#notifyPushEnable','#notifyPushRemove'])$(id).hidden=true}$('#notifyPushEnable').onclick=async event=>{const button=event.currentTarget;if(current.enabled&&p.kind!=='web_push'&&!await confirmAction(t('notify.pushReplaces')))return;button.disabled=true;try{const problem=await pushSubscribe();if(problem){toast(t(problem),true);return}await post('/api/v2/notifications/config',{v:1,enabled:true,provider:{kind:'web_push'}});form.enabled.checked=current.enabled=true;p.kind='web_push';await post('/api/v2/notifications/push/test',{v:1});toast(t('notify.pushSubscribed'))}catch(e){toast(e.message,true)}finally{button.disabled=false;loadSecurity();refreshPushState()}};$('#notifyPushRemove').onclick=async()=>{try{const removed=await pushUnsubscribe();toast(removed?t('notify.pushRemoved'):t('notify.pushNone'),!removed);form.enabled.checked=current.enabled=(await json('/api/v2/notifications/config')).enabled===true}catch(e){toast(e.message,true)}loadSecurity();refreshPushState()};$('#notifyPushTest').onclick=async()=>{try{await post('/api/v2/notifications/push/test',{v:1});toast(t('notify.pushTestQueued'))}catch(e){toast(e.message,true)}};form.onsubmit=async e=>{e.preventDefault();const enabled=form.enabled.checked,channel=form.channel.value;let provider;if(channel==='email'){const email_to=form.emailTo.value.trim(),smtp_host=form.smtpHost.value.trim(),smtp_from=form.smtpFrom.value.trim();const smtp_username_env=form.smtpUsernameEnv.value.trim(),smtp_password_env=form.smtpPasswordEnv.value.trim();const smtp_port=Number(form.smtpPort.value)||587;if(enabled){if(!/^[^@\s]+@[^@\s]+\.[A-Za-z]{2,}$/.test(email_to)){toast(t('notify.badEmail'),true);return}if(!/^[^@\s]+@[^@\s]+\.[A-Za-z]{2,}$/.test(smtp_from)){toast(t('notify.badEmail'),true);return}if(!smtp_host){toast(t('notify.badHost'),true);return}if(!new RegExp('^'+mailEnv+'$').test(smtp_username_env)||!new RegExp('^'+mailEnv+'$').test(smtp_password_env)){toast(t('notify.badEnv'),true);return}}provider={kind:'email',email_to,smtp_host,smtp_port,smtp_security:form.smtpSecurity.value,smtp_from,smtp_username_env,smtp_password_env}}else if(channel==='web_push'){if(enabled&&pushDevices===0){if(obstacle)toast(t(obstacle),true);else $('#notifyPushEnable').click();return}provider={kind:'web_push'}}else{const destination_env=form.destinationEnv.value.trim();if(enabled&&!new RegExp('^'+webhookEnv+'$').test(destination_env)){toast(t('notify.badEnv'),true);return}provider={kind:'webhook',destination_env:enabled?destination_env:''}}try{const saved=await post('/api/v2/notifications/config',{v:1,enabled,provider});if(!notificationConfigDto(saved))throw Error(t('error.badResponse',t('security.notifications')));$('#modal').close();loadSecurity();toast(t('notify.saved'))}catch(error){toast(error.message,true)}}}catch(e){toast(e.message,true)}};
