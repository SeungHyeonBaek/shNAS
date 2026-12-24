async function dispatchUI(feature,module,name,args){const generation=sessionGeneration,owner=me?.id,page=currentPage;try{await loadUIFeature(feature);if(generation!==sessionGeneration||owner!==me?.id||page!==currentPage)return;return window[module][name](...args);}catch(error){if(generation===sessionGeneration&&owner===me?.id)toast(error.message,true);}}
const dispatchAdminUI=(name,args)=>dispatchUI('admin','ShNASAdminPanels',name,args),dispatchPimUI=(name,args)=>dispatchUI('pim','ShNASPim',name,args);
/* Settings, administration and the App Center: what nobody needs to see their files. In this order,
   since the drives build on the kit. Fetched when the first page is up, or when one of them is opened. */
const TOOL_FILES=['connect-kit-r264.js?v=20261223-r263-network-drive','network-drive-r263.js?v=20261224-r293-parts7','internet-drive-r264.js?v=20261223-r263-network-drive','storage-native.js?v=20261225-r295-look9','storage-moves.js?v=20261225-r295-look9','backup-locations-r239.js?v=20261224-r292-motion6','system-update-r249.js?v=20261223-r258-version','setup-checklist-r232.js?v=20261223-r268-recovery-kit','app-center-r217.js?v=20261225-r295-look9','components-r293.js?v=20261225-r295-look9'];
const toolFiles=new Map(),BUILT_ON={'connect-kit-r264.js':['network-drive-r263.js','internet-drive-r264.js','components-r293.js']};
function loadTools(){
 return Promise.all(TOOL_FILES.map(file=>{
  if(!toolFiles.has(file))toolFiles.set(file,new Promise((resolve,reject)=>{const script=document.createElement('script');script.src='/assets/'+file;script.async=false;script.onload=resolve;script.onerror=()=>{
   // What builds on it ran without it and did nothing, so it has to run again as well.
   const lost=[file.split('?')[0],...BUILT_ON[file.split('?')[0]]||[]];
   for(const other of TOOL_FILES)if(lost.includes(other.split('?')[0]))toolFiles.delete(other);
   script.remove();reject(Error('ui-feature-load-failed'))};document.head.append(script)}));
  return toolFiles.get(file);
 }));
}
const NEEDS_TOOLS=new Set(['nfs','links','tv']);
let toolsPlanned=false;
function planTools(){if(toolsPlanned||me?.guest)return;toolsPlanned=true;const load=()=>loadTools().catch(()=>{});if(window.requestIdleCallback)requestIdleCallback(load,{timeout:2500});else setTimeout(load,800)}
/** Shows a page once its tools are there, unless another one has been opened meanwhile. */
function withTools(page,show){const generation=sessionGeneration;return loadTools().then(()=>{if(generation===sessionGeneration&&currentPage===page)show()}).catch(error=>{if(generation===sessionGeneration&&currentPage===page)toast(error.message,true)})}
/* r215 UI continuity. Optional features are loaded only when requested. */
const uiFeaturePromises=new Map();
function loadUIFeature(name){
 const files={gallery:'gallery-r215.js?v=20261224-r292-motion5',media:'media-experience-r215.js?v=20261019-r215-continuity',actions:'file-actions-r215.js?v=20261224-r292-motion6',admin:'admin-panels-r215.js?v=20261225-r295-look9',pim:'pim-r266.js?v=20261225-r295-look9',pools:'storage-pools-r266.js?v=20261225-r295-look9',kit:'recovery-kit-r268.js?v=20261224-r279-security',vault:'vault-r276.js?v=20261224-r279-security',nas:'nas-sharing-r286.js?v=20261224-r286-nas',nfs:'nfs-r288.js?v=20261224-r293-parts7',unpack:'unpack-r291.js?v=20261224-r292-motion5',places:'photo-places-r291.js?v=20261224-r291-places',links:'share-links-r291.js?v=20261224-r293-parts7',tv:'tv-r292.js?v=20261224-r292-tv'};
 if(!Object.hasOwn(files,name))return Promise.reject(Error('unknown-ui-feature'));
 if(uiFeaturePromises.has(name))return uiFeaturePromises.get(name);
 const ready=()=>({gallery:!!window.ShNASGallery?.open,media:!!window.ShNASMediaExperience?.attach,actions:!!window.ShNASFileActions?.confirm,admin:!!window.ShNASAdminPanels?.loadUsers,pim:!!window.ShNASPim?.loadCalendar,pools:!!window.ShNASPools?.loadPools,kit:!!window.ShNASRecoveryKit?.open,vault:!!window.ShNASVault,nas:!!window.ShNASOtherNas,nfs:!!window.ShNASNfs,unpack:!!window.ShNASUnpack,places:!!window.ShNASPhotoPlaces,links:!!window.ShNASLinks,tv:!!window.ShNASTv})[name];
 if(ready())return Promise.resolve();
 const task=(NEEDS_TOOLS.has(name)?loadTools():Promise.resolve()).then(()=>new Promise((resolve,reject)=>{const script=document.createElement('script');let settled=false;const finish=error=>{if(settled)return;settled=true;clearTimeout(timer);script.onload=script.onerror=null;if(error){script.remove();reject(error);}else resolve();};const timer=setTimeout(()=>finish(Error('ui-feature-load-timeout')),20000);script.src='/assets/'+files[name];script.async=true;script.onload=()=>finish(ready()?null:Error('ui-feature-invalid-module'));script.onerror=()=>finish(Error('ui-feature-load-failed'));document.head.append(script);})).catch(error=>{uiFeaturePromises.delete(name);throw error;});
 uiFeaturePromises.set(name,task);return task;
}
const $=s=>document.querySelector(s),$$=s=>[...document.querySelectorAll(s)];
const SHELL_ASSET_VERSION='20260905-r201-vault-gallery-shared-1';

let twoFactorRecovery=false;
function setTwoFactorMode(recovery=false,focus=true){
 const wrap=$('#challengeWrap'),totp=$('#totpCode'),recoveryInput=$('#recoveryCode');
 if(!wrap||!totp||!recoveryInput)return;
 twoFactorRecovery=recovery;
 const totpLabel=totp.closest('label'),recoveryLabel=recoveryInput.closest('label');
 if(totpLabel)totpLabel.classList.toggle('hidden',recovery);
 if(recoveryLabel){recoveryLabel.id='recoveryFieldWrap';recoveryLabel.classList.toggle('hidden',!recovery)}
 let hint=wrap.querySelector('.twofa-hint');
 if(!hint){hint=wrap.querySelector('.muted');if(hint)hint.classList.add('twofa-hint')}
 if(hint){hint.dataset.i18n=recovery?'twofa.recoveryPrompt':'twofa.authenticatorPrompt';hint.textContent=t(hint.dataset.i18n)}
 let toggle=wrap.querySelector('#toggleRecovery');
 if(!toggle){toggle=document.createElement('button');toggle.id='toggleRecovery';toggle.type='button';toggle.className='link twofa-toggle';wrap.append(toggle)}
 toggle.dataset.i18n=recovery?'twofa.useAuthenticator':'twofa.useRecovery';toggle.textContent=t(toggle.dataset.i18n);
 toggle.onclick=()=>setTwoFactorMode(!twoFactorRecovery);
 if(focus){if(recovery)recoveryInput.focus();else totp.focus()}
}
window.addEventListener('load',()=>{
 const baseUserActions=userActions;
 userActions=function(u){
  baseUserActions(u);
  if(!u||u.id===me?.id||me?.role!=='admin')return;
  const button=document.createElement('button');
  button.id='resetTotp';button.className='danger';button.textContent=t('admin.totpReset');
  $('#modalBody')?.append(button);
  button.onclick=async()=>{if(!await confirmAction(t('admin.confirmTotpReset',u.username)))return;button.disabled=true;try{const proof=await requestStepUp('admin-totp-reset',u.id);await post(`/api/v2/admin/users/${encodeURIComponent(u.id)}/totp/reset`,{step_up_token:proof});$('#modal').close();loadUsers();toast(t('admin.totpResetDone'))}catch(error){button.disabled=false;toast(error.message,true)}};
 };
});
window.addEventListener('load',()=>{
 const wrap=$('#challengeWrap'),error=$('#loginError');
 if(!wrap||!error)return;
 const sync=()=>{
  if(wrap.classList.contains('hidden')){if(twoFactorRecovery)setTwoFactorMode(false,false);return}
  if(!twoFactorRecovery)setTwoFactorMode(false,false);
  const required=t('error.two-factor-required');
  const message=error.textContent.trim();
  if(message==='two-factor-required'||message===required||message.startsWith(required+' (')||message.startsWith('two-factor-required (')){
   const supplied=Boolean($('#totpCode').value.trim()||$('#recoveryCode').value.trim());
   error.textContent=supplied?t('twofa.invalid'):'';
  }
 };
 setTwoFactorMode(false,false);sync();
 new MutationObserver(sync).observe(wrap,{attributes:true,attributeFilter:['class']});
 new MutationObserver(sync).observe(error,{childList:true,characterData:true,subtree:true});
});

function applyLocale(){
 document.documentElement.lang=locale;
 for(const el of $$('[data-i18n]'))el.textContent=t(el.dataset.i18n);
 for(const el of $$('[data-i18n-placeholder]'))el.placeholder=t(el.dataset.i18nPlaceholder);
 for(const el of $$('[data-i18n-label]'))el.setAttribute('aria-label',t(el.dataset.i18nLabel));
 applyTips(document);
 syncDocumentTitle();
}
// Nodes built after the initial locale pass need their own tooltip labels.
function applyTips(root){
 for(const el of (root||document).querySelectorAll('[data-tip-key]')){
  const label=t(el.dataset.tipKey);
  el.setAttribute('aria-label',label);
  el.dataset.tip=label;
 }
}
function setLocalePreference(value){
 localePreference=LOCALES.includes(value)?value:'';
 if(localePreference)localStorage.setItem('shnas-locale',localePreference);
 else localStorage.removeItem('shnas-locale');
 const shown=useLocale(localePreference||systemLocale());
 // Remember the choice on the account so other devices open in the same language.
 if(me&&!me.guest&&csrf&&me.profile&&me.profile.locale!==localePreference){
  const next={...me.profile,locale:localePreference};
  post('/api/v2/me/profile',{v:1,...next}).then(()=>{me.profile=next}).catch(()=>{});
 }
 return shown;
}
window.addEventListener('languagechange',()=>{if(!localePreference)useLocale(systemLocale()).catch(()=>{})});
// Accepts a selector or an element, so nodes built at runtime can use it too.
function setIcon(target,id){const el=typeof target==='string'?$(target):target;const use=el?.querySelector('use');if(use)use.setAttribute('href','#'+id)}
function segmented(name,options,current){
 return `<div class="segmented" role="radiogroup" aria-label="${esc(name)}">`+options.map(o=>
  `<button type="button" role="radio" aria-checked="${o.value===current}" data-value="${esc(o.value)}">${esc(o.label)}</button>`
 ).join('')+'</div>';
}
function openPasswordChange(){
 modal(`<h2 id="modalTitle">${esc(t('settings.changePassword'))}</h2>
  <form id="passwordChangeForm" class="form">
   <input class="sr-only" name="username" autocomplete="username" tabindex="-1" value="${esc(me?.username||'')}">
   <label>${esc(t('field.currentPassword'))}<input name="current" type="password" autocomplete="current-password" required></label>
   <label>${esc(t('field.newPassword'))}<input name="next" type="password" minlength="8" autocomplete="new-password" required></label>
   <p class="muted" id="policyHint"></p>
   <p class="muted">${esc(t('settings.passwordDisconnects'))}</p>
   <button class="lime" type="submit">${esc(t('action.save'))}</button>
   <p id="passwordChangeError" class="error" role="alert"></p>
  </form>`);
 renderPolicyHint('#policyHint');
 $('#passwordChangeForm').onsubmit=async event=>{
  event.preventDefault();
  const form=event.currentTarget,generation=sessionGeneration;
  try{
   await post('/api/v2/me/password',{current_password:form.current.value,new_password:form.next.value},{sessionGeneration:generation});
   if(generation!==sessionGeneration)return;
   $('#modal').close();
   toast(t('toast.passwordChanged'));
   showLogin();
  }catch(error){$('#passwordChangeError').textContent=error.message}
 };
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
let syncEnrollmentShown='';
function clearSyncEnrollmentQuery(expected){const url=new URL(location.href);if(expected&&url.searchParams.get('sync_enroll')?.toUpperCase()!==expected.toUpperCase())return;url.searchParams.delete('sync_enroll');history.replaceState(history.state,'',url.pathname+url.search+url.hash)}
async function openSyncEnrollmentFromQuery(){
 const code=(new URLSearchParams(location.search).get('sync_enroll')||'').toUpperCase(),generation=sessionGeneration,owner=me?.id,key=`${generation}:${owner}:${code}`;
 if(!/^[A-Z2-7]{4}-[A-Z2-7]{4}$/.test(code)||syncEnrollmentShown===key||!me||me.guest)return;syncEnrollmentShown=key;
 const body=$('#modalBody'),previous=body.firstChild,wasOpen=$('#modal').open,current=()=>generation===sessionGeneration&&owner===me?.id&&syncEnrollmentShown===key;
 try{
  const value=await json(`/api/v2/sync/enroll/status?code=${encodeURIComponent(code)}`,{sessionGeneration:generation});if(!current())return;if(!syncEnrollmentDto(value,code))throw Error(t('error.badResponse',t('sync.title')));
  if(value.state!=='pending'){clearSyncEnrollmentQuery(code);toast(t(['approved','delivered','acknowledged'].includes(value.state)?'sync.enrollApproved':'sync.enrollDenied'));return}
  if(body.firstChild!==previous||$('#modal').open!==wasOpen){syncEnrollmentShown='';return}
  const decision=syncEnrollmentDecision(value),selected=value.v===1?'home':value.scope;
  modal(`<section id="syncEnrollmentReview"><h2 id="modalTitle">${esc(t('sync.enrollTitle'))}</h2><p>${esc(t('sync.enrollHint',value.name))}</p><dl class="detail-list"><div><dt>${esc(t('sync.enrollCode'))}</dt><dd><strong>${esc(value.user_code)}</strong></dd></div><div><dt>${esc(t('sync.tokenName'))}</dt><dd>${esc(value.name)}</dd></div><div><dt>${esc(t('sync.target'))}</dt><dd>${esc(syncScopeLabel(selected,value.scope_name))}</dd></div></dl><p class="muted">${esc(t('sync.enrollLifetime',value.ttl_days))}</p><div class="modal-actions"><button id="syncEnrollApprove" class="lime" type="button">${esc(t('sync.enrollApprove'))}</button><button id="syncEnrollDeny" class="danger" type="button">${esc(t('sync.enrollDeny'))}</button></div><p id="syncEnrollStatus" class="error" role="alert"></p></section>`);
  const anchor=$('#syncEnrollmentReview'),allow=$('#syncEnrollApprove'),deny=$('#syncEnrollDeny'),status=$('#syncEnrollStatus'),lease=syncDialogLease(anchor);let submitted=false;
  const decide=async approve=>{
   if(submitted||!lease.current())return;submitted=true;allow.disabled=deny.disabled=true;
   try{const result=await post(`/api/v2/sync/enroll/${approve?'approve':'deny'}`,decision,lease.options);lease.check();if(!syncDecisionDto(result,decision,approve))throw Error(t('error.badResponse',t('sync.title')));clearSyncEnrollmentQuery(code);lease.finish();$('#modal').close();toast(t(approve?'sync.enrollApproved':'sync.enrollDenied'));void loadSyncTokens();}
   catch(error){if(lease.current()){const rejected=Number.isInteger(error.status)&&error.status>=400&&error.status<500;status.textContent=rejected?error.message:t('sync.approvalUncertain');if(rejected){submitted=false;allow.disabled=deny.disabled=false}}}
  };allow.onclick=()=>decide(true);deny.onclick=()=>decide(false);
 }catch(error){if(current()){clearSyncEnrollmentQuery(code);toast(error.message,true)}}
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
function syncPrivacyControls(){
 const button=$('#privacyModeToggle');if(!button)return;
 setSwitch(button,privacyMode,t('privacy.title'));
}
const VAULT_CLIENT_CHUNK=8*1024*1024,VAULT_DESKTOP_CHUNK=16*1024*1024,VAULT_VIDEO_CHUNK=4*1024*1024,VAULT_VIDEO_MOBILE_CHUNK=2*1024*1024,VAULT_MAX_CHUNK=32*1024*1024,VAULT_DEFAULT_ITERATIONS=600000,VAULT_MIN_PASSPHRASE=10,VAULT_CHECK_TEXT='shNAS-vault-check-v1',VAULT_HOME_PATH='.shnas-vault',VAULT_HOME_PATTERN='\\.shnas-vault';
let vaultDialogSession=false,vaultSessionId='',vaultFolders=[];
let vaultBrowseProgress={active:false,done:0,total:0,folderId:'',subpath:''};
let vaultUploadProgress={active:false,total:0,completed:0,current:0,currentName:''};
// Fetch a small first page so the first screen can paint quickly. Once the
// folder is open, background scans use larger pages to avoid turning a
// 500-file folder into dozens of network round trips. The ciphertext still
// gets checked as needed for nested-folder discovery; only visible rows and
// their nearby thumbnails are put into the DOM.
const VAULT_PAGE_LIMIT=128,VAULT_INITIAL_PAGE_LIMIT_MOBILE=24,VAULT_INITIAL_PAGE_LIMIT_DESKTOP=32,VAULT_METADATA_CACHE_VERSION=3,VAULT_METADATA_BATCH_MAX=1024,VAULT_EAGER_RENDER_LIMIT=2000;
let vaultPageStates=new Map(),vaultMetadataCacheRecords=new Map(),vaultBrowseDemand=null,vaultBrowseCompletion=null,vaultMetadataRestoreGeneration=0,vaultMetadataRestorePending=null,vaultMetadataRestoreStarted=false;
function secureBrowseScanPending(){const demand=vaultBrowseDemand;return !!(demand?.paused&&path===vaultFolderPath(demand.activeVaultId,demand.subpath))}
function clearVaultMetadataMemory(){window.ShNASVault?.cancelVaultMetadataCacheSaves();vaultNames.clear();vaultMetadataCacheRecords.clear();vaultMetadataRestoreGeneration++;vaultMetadataRestorePending=null;vaultMetadataRestoreStarted=false}
function vaultLogicalPath(value){return String(value||'').replace(/\\/g,'/').split('/').map(part=>part.trim()).filter(part=>part&&part!=='.'&&part!=='..').join('/')}
function vaultFolderPath(vaultId,subpath=''){const clean=vaultLogicalPath(subpath);return `${VAULT_HOME_PATH}/${vaultId}${clean?`/${clean}`:''}`}
function vaultBrowseProgressLabel(done,total){return locale==='ko'?`보안 목록 확인 중 ${done}/${total} · 보이는 항목부터 표시합니다.`:`Checking secure list ${done}/${total} · Showing visible items first.`}
function syncVaultBrowseProgress(done,total,folderId,subpath='',active=true){
 const countNode=$('#count');
 if(!active){vaultBrowseProgress={active:false,done:0,total:0,folderId:'',subpath:''};countNode?.removeAttribute('aria-busy');return}
 vaultBrowseProgress={active:true,done:Math.max(0,Math.min(Number(total)||0,Number(done)||0)),total:Math.max(0,Number(total)||0),folderId:String(folderId||''),subpath:vaultLogicalPath(subpath)};
 countNode?.setAttribute('aria-busy','true');
 if(path===vaultFolderPath(folderId,subpath))$('#count').textContent=vaultBrowseProgressLabel(vaultBrowseProgress.done,vaultBrowseProgress.total);
}
function vaultFolderParts(value=path){const match=String(value||'').match(new RegExp(`^${VAULT_HOME_PATTERN}/([0-9a-f-]{36})(?:/(.*))?$`));return match?{id:match[1],subpath:vaultLogicalPath(match[2]||'')}:{id:'',subpath:''}}
function vaultFolderId(value=path){return vaultFolderParts(value).id}
function vaultFolderSubpath(value=path){return vaultFolderParts(value).subpath}
function vaultItemPath(vaultId,itemId){return `${vaultFolderPath(vaultId)}/${itemId}`}
function vaultItemIdFromPath(value=path){const match=String(value||'').match(new RegExp(`^${VAULT_HOME_PATTERN}/[0-9a-f-]{36}/([A-Za-z0-9_-]{20,128})$`));return match?match[1]:''}
function vaultBrowsePath(value=path){const parts=vaultFolderParts(value);return !!parts.id&&!vaultItemIdFromPath(value)}
let renderedListSignature='';
function vaultPlaybackBusy(){return !!vaultViewerEntry?.encrypted_vault_item&&['video','audio'].includes(mediaKind(vaultViewerEntry))&&!$('#viewer').classList.contains('hidden')}
function vaultSummaryState(){
 const state=$('#vaultState');if(!state)return;
 if(!vaultMeta){state.textContent=t('vault.notCreated');return}
 const count=Number.isFinite(Number(vaultMeta.item_count))?Number(vaultMeta.item_count):(vaultMeta.items?.length||0);
 state.textContent=`${t(vaultKey?'vault.unlocked':'vault.locked')} · ${t('vault.itemCount',count)}`;
}
async function verifyVaultPassphrase(...args){return dispatchUI('vault','ShNASVault','verifyVaultPassphrase',args);}
async function loadVaultSummary({summary=false}={}){
 if(!me||me.guest){vaultFolders=[];vaultMeta=null;vaultKey=null;clearVaultMetadataMemory();window.ShNASVault?.clearVaultThumbnailUrls();syncVaultHomeAction();return null}
 try{
  const data=await json(summary?'/api/v2/vault?summary=1':'/api/v2/vault');
  if(data.v!==1||!Array.isArray(data.vaults))throw Error(t('error.badResponse',t('vault.title')));
  if(!summary)vaultPageStates.clear();
  vaultFolders=data.vaults;
  vaultMeta=vaultSessionId?vaultFolders.find(folder=>folder.id===vaultSessionId)||null:null;
  vaultSummaryState();syncVaultHomeAction();return data;
 }catch(error){
  vaultFolders=[];vaultMeta=null;vaultKey=null;clearVaultMetadataMemory();window.ShNASVault?.clearVaultThumbnailUrls();vaultSummaryState();syncVaultHomeAction();
  const state=$('#vaultState');if(state)state.textContent=error.message;
  return null;
 }
}
// Rebuilding the viewport observer throws away whatever it was about to
// deliver. A secure folder republishes its listing every few frames while
// encrypted names are still being decrypted, so tearing this down on every
// pass pushed each pending thumbnail another frame out and abandoned rows
// whose observer entry had not fired yet: pictures arrived late, and some
// never arrived at all. Keep one observation session per list and take in
// only the rows that are new.
let vaultThumbnailSession=null;
function ensureVaultHomeButton(){
 const host=$('#filesPage .toolbar>div:last-child');
 if(!host)return;
 let button=$('#newVaultFolder');
 if(!button){
  button=document.createElement('button');
  button.id='newVaultFolder';button.type='button';button.className='icon-button hidden';button.dataset.tipKey='vault.create';
  button.innerHTML='<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-folder-lock"></use></svg>';
  button.onclick=createVaultFromHome;
  const folder=$('#newFolder');
  if(folder)folder.insertAdjacentElement('afterend',button);else host.prepend(button);
 }
 let lockButton=$('#lockVaultBrowse');
 if(!lockButton){
  lockButton=document.createElement('button');
  lockButton.id='lockVaultBrowse';lockButton.type='button';lockButton.className='icon-button hidden';lockButton.dataset.tipKey='vault.lock';
  lockButton.innerHTML='<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-lock"></use></svg>';
  lockButton.onclick=()=>leaveVaultBrowse(true);
  host.prepend(lockButton);
 }
 applyTips(host);
}
function syncVaultHomeAction(){
 ensureVaultHomeButton();
 const button=$('#newVaultFolder');if(!button)return;
 const show=!!me&&!me.guest&&currentPage==='files'&&scope==='home'&&!path;
 button.classList.toggle('hidden',!show);
 const lockButton=$('#lockVaultBrowse');
 if(lockButton)lockButton.classList.toggle('hidden',!(!!me&&!me.guest&&currentPage==='files'&&scope==='home'&&vaultBrowsePath()));
 // Folder selection is routed through defaultFileUpload, which encrypts every
 // selected file when the current view is a secure folder. Keep the same
 // toolbar action available there as in ordinary folders.
 $('#newFolder')?.classList.toggle('hidden',vaultBrowsePath()||scopeAccess()==='read');
}
function vaultHomeItem(data){
 return {name:data.name||t('vault.title'),path:vaultFolderPath(data.id),directory:true,size:0,
         modified:Number(data.updated)||0,revision:'vault-'+data.id+'-'+(Number(data.updated)||0),
         type:'inode/directory',entries:Number.isFinite(Number(data.item_count))?Number(data.item_count):(Array.isArray(data.items)?data.items.length:0),
         encrypted_vault:true,vault_id:data.id,locked:true};
}
async function createVaultFromHome(...args){return dispatchUI('vault','ShNASVault','createVaultFromHome',args);}
async function openVaultFolder(...args){return dispatchUI('vault','ShNASVault','openVaultFolder',args);}
const VAULT_UPLOAD_RETRY_LIMIT=8,VAULT_UPLOAD_PARALLEL=2,VAULT_UPLOAD_FILE_CONCURRENCY=2,VAULT_BATCH_REFRESH_MS=1000;
let vaultBatchRefreshTimer=0,vaultBatchRefreshFolders=new Set(),vaultUploadThumbnailQueue=[],vaultUploadThumbnailWorker=null,vaultUploadThumbnailActive=null;
function vaultUploadQueueBusy(vaultId=''){
 return uploads.some(job=>job.kind==='vault'&&(!vaultId||(job.vaultId||job.targetFolder?.id)===vaultId)&&['queued','uploading','retrying','verifying','fetching'].includes(job.status));
}

function startVaultUploadJob(job){return window.ShNASVault?ShNASVault.startVaultUploadJob(job):loadUIFeature('vault').then(()=>ShNASVault.startVaultUploadJob(job)).catch(error=>toast(error.message,true));}
function renderVaultDecrypting(x,host){
 const id=x.vault_item_id,state=vaultViewerStreams.get(id),total=Math.max(0,Number(x.size)||0),done=Math.max(0,Math.min(total,Number(state?.doneBytes)||0));
 if(state?.error){host.classList.add('viewer-media-error');host.classList.remove('viewer-media-loading');host.innerHTML=`<p class="viewer-text-status error">${esc(t('vault.mediaFailed'))}</p>`;return}
 host.classList.add('viewer-media-stage','viewer-media-loading');
 host.style.backgroundImage='';
 host.innerHTML=`<div class="vault-video-buffering"><strong>${esc(t('vault.filePreparing'))}</strong><progress data-vault-stream-progress="${esc(id)}" max="${Math.max(1,total)}" value="${done}"></progress><small data-vault-stream-status="${esc(id)}">${esc(done?t('vault.fileBuffering',done,total):t('vault.filePreparing'))}</small></div>`;
}
let vaultSwStreamToken=0;
async function requestVaultKey(...args){return dispatchUI('vault','ShNASVault','requestVaultKey',args);}
async function downloadVaultFolder(...args){return dispatchUI('vault','ShNASVault','downloadVaultFolder',args);}
function lockVault(showToast=false,{preserveUploads=false}={}){draggedVaultPaths=[];vaultDragRenderPending=false;const activeVaultId=vaultMeta?.id||vaultSessionId||'';window.ShNASVault?.cancelVaultBrowse();window.ShNASVault?.cancelVaultThumbnailBackfills(activeVaultId);if(!preserveUploads)window.ShNASVault?.cancelVaultUploadThumbnailWork(activeVaultId);const wasBrowsing=vaultBrowsePath(),modalBrowse=wasBrowsing&&$('#modal').open&&$('#vaultFileList');for(const job of uploads){if(job.kind!=='vault'||job.terminal||['done','expired','revoked'].includes(job.status))continue;const keepUpload=preserveUploads&&['queued','uploading','retrying','verifying'].includes(job.status)&&job.file&&job.targetKey&&job.targetFolder;if(keepUpload)continue;job.controller?.abort();job.targetKey=null;job.targetFolder=null;if(job.file){job.status='paused';job.error=t('upload.err.vaultLocked')}}if((vaultViewerEntry?.encrypted_vault_item||vaultItemIdFromPath(viewerPath))&&!$('#viewer').classList.contains('hidden'))closeViewer();vaultKey=null;clearVaultMetadataMemory();vaultArchiveState=null;window.ShNASVault?.clearVaultThumbnailUrls();window.ShNASVault?.clearVaultViewerUrls();window.ShNASVault?.clearVaultGalleryUrls();if(modalBrowse){vaultDialogSession=false;$('#modal').close();}if(!$('#modal').open)$('#modalBody').replaceChildren();if(wasBrowsing){path='';listGeneration++;listAbort?.abort();if(currentPage==='files'){items=[];renderFiles()}syncRoute()}renderUploads();vaultSummaryState();syncVaultHomeAction();if(modalBrowse&&currentPage==='files'&&me){loadFiles();loadQuota()}if(showToast)toast(t('vault.lockedToast'));return wasBrowsing}
function leaveVaultBrowse(showToast=false){const wasBrowsing=lockVault(showToast);if(wasBrowsing&&currentPage==='files'&&me){loadFiles();loadQuota()}return wasBrowsing}
const SHARED_TTL_CHOICES=[1800,3600,10800,21600,43200,86400];
let sharedPolicy={automatic:false,ttl_max:86400,ttl_default:0};
let retainSeconds=Number(localStorage.getItem('shnas-retain')||0)||0;
// Retention is chosen per upload, so the control sits with the file toolbar and
// only appears while the shared scope is open.
async function loadRetentionChoice(){
 const host=$('#retentionChoice');
 if(!host)return;
 try{
  const d=await json('/api/v2/shared/policy');
  sharedPolicy={automatic:Boolean(d.automatic),ttl_max:d.ttl_max,ttl_default:d.ttl_default};
 }catch{}
 // Without the clean-up nothing would keep to the time, so none is offered or sent.
 if(!sharedPolicy.automatic||!retainSeconds||retainSeconds>sharedPolicy.ttl_max)retainSeconds=sharedPolicy.ttl_default;
 const allowed=SHARED_TTL_CHOICES.filter(value=>value<=sharedPolicy.ttl_max);
 if(!sharedPolicy.ttl_default)allowed.unshift(0);
 const hint=()=>{$('#retentionHint').textContent=retainSeconds?t('shared.retainHint',durationLabel(retainSeconds)):t('shared.keepHint')};
 host.innerHTML=allowed.map(value=>
  `<button type="button" role="radio" aria-checked="${value===retainSeconds}" data-retain="${value}">${esc(value?durationLabel(value):t('shared.keep'))}</button>`).join('');
 for(const button of $$('#retentionChoice button'))button.onclick=()=>{
  retainSeconds=Number(button.dataset.retain);
  localStorage.setItem('shnas-retain',String(retainSeconds));
  for(const peer of $$('#retentionChoice button'))peer.setAttribute('aria-checked',String(peer===button));
  hint();
 };
 hint();
 syncRetentionBar();
}
function syncRetentionBar(){
 const bar=$('#retentionBar');
 if(!bar)return;
 const visible=scope==='shared'&&currentPage==='files'&&capabilities.resumable_upload;
 bar.classList.toggle('hidden',!visible||!sharedPolicy.automatic);
 if(visible&&!$('#retentionChoice').childElementCount)loadRetentionChoice();
}
function durationLabel(seconds){
 const hours=seconds/3600;
 return hours<1?t('duration.minutes',Math.round(seconds/60)):t('duration.hours',hours);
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
// A locale stored on the account wins on a device that has no explicit choice yet.
// The inspector is not listed here: its visibility belongs to the capacity toggle,
// and forcing it open on every shell refresh would fight that state.
const GUEST_HIDDEN=['#showRecent','#showFavorites',
                    '#capacityToggle','#galleryToggle','#viewToggle','#toolsMenu',
                    '#newFolder','#searchPanel'];
function applyGuestSettings(){
 const guest=!!me?.guest;
 // Guests get browser preferences only. Account, storage, team, snapshot and
 // security controls remain unavailable because they belong to a real account.
 $$('#settingsPage > .settings-grid > .setting-card:nth-child(n+3), #settingsPage > .admin-section')
  .forEach(node=>node.classList.toggle('hidden',guest));
}
function applyGuestShell(){
 const guest=!!me?.guest;
 document.body.classList.toggle('guest-session',guest);
 $('#scope-home')?.classList.toggle('hidden',guest);
 // Shared is the only guest workspace. This covers both the desktop rail and
 // the mobile bottom navigation, including capability-driven calendar links.
 for(const node of $$('[data-page]'))node.classList.toggle('hidden',guest&&node.dataset.page!=='files');
 for(const node of $$('[data-page=admin]'))node.classList.toggle('hidden',guest||me?.role!=='admin');for(const node of $$('[data-page=appcenter]'))node.classList.toggle('hidden',guest);
 for(const selector of GUEST_HIDDEN)$(selector)?.classList.toggle('hidden',guest);
 $('.density')?.classList.toggle('hidden',guest);
 applyGuestSettings();
 // Re-apply calendar/contacts capability gates the loop above just cleared.
 if(typeof syncPimNavigation==='function')syncPimNavigation();
 if(guest)$('#inspector')?.classList.add('hidden');
 if(guest&&scope!=='shared'){scope='shared';path='';selected.clear()}
 if(guest){
  $$('[data-scope]').forEach(node=>{const active=node.dataset.scope==='shared';node.setAttribute('aria-selected',String(active));node.tabIndex=active?0:-1});
  $('#scopeLabel').textContent='SHARED ARCHIVE';
  $('#accountInitials').textContent='G';
 }
 syncRetentionBar();
}
function applyAccountLocale(){
 if(me?.guest)return;
 const stored=me?.profile?.locale||'';
 if(!stored||localePreference||!LOCALES.includes(stored))return;
 useLocale(stored).catch(()=>{});
}
function setTip(target,key){const el=typeof target==='string'?$(target):target;if(!el)return;el.dataset.tipKey=key;el.dataset.tip=t(key);el.setAttribute('aria-label',t(key))}
function syncSort(){
 for(const button of $$('.col-sort')){
  const active=button.dataset.sort===sortKey;
  button.setAttribute('aria-pressed',String(active));
  button.classList.toggle('active',active);
  const icon=button.querySelector('use');
  if(icon)icon.setAttribute('href',active&&!ascending?'#i-sort-desc':'#i-sort-asc');
  button.dataset.tip=t(active&&ascending?'tip.sortDesc':'tip.sortAsc');
 }
}
function bindListHeader(){
 const master=$('#selectAll');
 if(master)master.onchange=async()=>{
  const checked=master.checked;if(checked&&fileListCursor)await loadAllFilePages();
  if(checked&&vaultBrowseCompletion){ShNASVault.completeVaultBrowse();try{await vaultBrowseCompletion}catch{}}
  const rows=fileRenderRows.length?fileRenderRows:sortedItems();selected.clear();
  if(checked)for(const item of rows)selected.add(item.path);
  for(const row of $$('.file-row'))row.querySelector('input').checked=checked;
  syncSelectionUi();
 };
 for(const button of $$('.col-sort'))button.onclick=()=>{
  const key=button.dataset.sort,wasPaged=fileListPaged||!!fileListCursor;
  if(key===sortKey)ascending=!ascending; else {sortKey=key;ascending=true}
  if(wasPaged||sortKey!=='kind')loadFiles();else renderFiles();
 };
}
bindListHeader();
// Row density: larger rows mean larger thumbnails, which is what browsing photos needs.
const DENSITY_KEY='shnas-density',DENSITIES=['compact','cozy','roomy'];
function setDensity(value){
 const density=DENSITIES.includes(value)?value:'cozy';
 localStorage.setItem(DENSITY_KEY,density);
 document.documentElement.dataset.density=density;
 for(const button of $$('[data-density]:not(html)'))button.setAttribute('aria-checked',String(button.dataset.density===density));
 // Keep virtual-list spacer heights in sync when the row density changes.
 window.dispatchEvent(new Event('resize'));
}
function bindDensity(){
 for(const button of $$('[data-density]'))button.onclick=()=>setDensity(button.dataset.density);
 setDensity(localStorage.getItem(DENSITY_KEY)||'cozy');
}
bindDensity();
const THEMES=['system','light','dark'];
const themeQuery=new URLSearchParams(location.search).get('theme');
function preferredTheme(){
 const stored=localStorage.getItem('shnas-theme')||'system';
 return THEMES.includes(themeQuery)?themeQuery:(THEMES.includes(stored)?stored:'system');
}
function effectiveTheme(mode){
 const prefersDark=window.matchMedia?.('(prefers-color-scheme: dark)').matches===true;
 return mode==='dark'||(mode==='system'&&prefersDark)?'dark':'light';
}
function setTheme(next){
 const value=THEMES.includes(next)?next:'system';
 const effective=effectiveTheme(value);
 localStorage.setItem('shnas-theme',value);
 document.documentElement.dataset.themeMode=value;
 document.documentElement.dataset.theme=effective;
 document.documentElement.style.colorScheme=`only ${effective==='dark'?'dark':'light'}`;
 document.dispatchEvent(new CustomEvent('shnas:theme',{detail:{mode:value,effective}}));
}
const themeMedia=window.matchMedia?.('(prefers-color-scheme: dark)');
themeMedia?.addEventListener?.('change',()=>{
 if((localStorage.getItem('shnas-theme')||'system')==='system')setTheme('system');
});
const UPLOAD_PANEL_DISMISSED_KEY='shnas-upload-panel-dismissed-v1';
function readUploadPanelDismissed(){try{return localStorage.getItem(UPLOAD_PANEL_DISMISSED_KEY)==='1'}catch{return false}}
function setUploadPanelDismissed(value){
 uploadPanelDismissed=!!value;
 try{if(uploadPanelDismissed)localStorage.setItem(UPLOAD_PANEL_DISMISSED_KEY,'1');else localStorage.removeItem(UPLOAD_PANEL_DISMISSED_KEY)}catch{}
}
window.__shnasSetUploadPanelDismissed=setUploadPanelDismissed;
let currentPage='files';
let csrf='',me=null,capabilities={media:false,resumable_upload:false,notifications:false,comments:false,mentions:false,totp:false,oidc:false,ldap:false,sync_tokens:false,fulltext_search:false},scope='home',path='',items=[],selected=new Set(),grid=false,gallery=false,galleryLibrary='',ascending=true,sortKey='name',listGeneration=0,listAbort=null,quotaAbort=null,uploads=[],uploadPanelDismissed=readUploadPanelDismissed(),sessionGeneration=0,drawerFocus=null,transitioning=false,totpHandoffActive=false,totpEnrollmentId='',privacyMode=false,vaultKey=null,vaultMeta=null;
// Public Shared storage is an explicit, page-lifetime choice. The server still
// issues a restricted anonymous capability internally, but a reload must return
// to the login gate instead of silently restoring that capability.
let anonymousSharedOpening=false;
let directUploadState={base:'',token:'',expires:0,checkedAt:0,disabledUntil:0,promise:null};
function syncDocumentTitle(){
 const login=$('#login'),password=$('#changePassword'),heading=$('#title');
 const label=login&&!login.classList.contains('hidden')?t('login.title'):password&&!password.classList.contains('hidden')?t('password.title'):heading?.textContent?.trim()||'shNAS';
 document.title=label&&label!=='shNAS'?`shNAS — ${label}`:'shNAS';
}

// Keep only the installable shell and a small set of read-only responses offline.
// IndexedDB also preserves File handles so a refresh can resume a large upload
// without asking the user to pick hundreds of files again.
const OFFLINE_DB='shnas-offline-v1';
const OFFLINE_API_TTL_MS=5*60*1000;
const OFFLINE_API_MAX_BYTES=2*1024*1024;
let offlineDbPromise=null;
let vaultNames=new Map();
let vaultThumbnailObserver=null,vaultThumbnailObserverGeneration=0;
let vaultViewerUrls=new Map();
let vaultViewerStreams=new Map();
let vaultGalleryVirtualState=null,vaultGalleryVirtualToken=0;
let vaultArchiveState=null;
let vaultViewerEntry=null;
function offlineDb(){
 if(!('indexedDB' in window))return Promise.resolve(null);
 if(offlineDbPromise)return offlineDbPromise;
 offlineDbPromise=new Promise(resolve=>{
  const open=indexedDB.open(OFFLINE_DB,1);
  open.onupgradeneeded=()=>{const db=open.result;if(!db.objectStoreNames.contains('api'))db.createObjectStore('api');if(!db.objectStoreNames.contains('uploads'))db.createObjectStore('uploads')};
  open.onsuccess=()=>resolve(open.result);open.onerror=()=>resolve(null);open.onblocked=()=>resolve(null);
 });
 return offlineDbPromise;
}
function offlineRead(store,key){return offlineDb().then(db=>new Promise(resolve=>{if(!db)return resolve(null);let tx;try{tx=db.transaction(store,'readonly')}catch{return resolve(null)}const req=tx.objectStore(store).get(key);req.onsuccess=()=>resolve(req.result??null);req.onerror=()=>resolve(null)}))}
function offlineWrite(store,key,value){return offlineDb().then(db=>new Promise(resolve=>{if(!db)return resolve();let tx;try{tx=db.transaction(store,'readwrite')}catch{return resolve()}tx.oncomplete=()=>resolve();tx.onerror=()=>resolve();tx.onabort=()=>resolve();tx.objectStore(store).put(value,key)}))}
function offlineDelete(store,key){return offlineDb().then(db=>new Promise(resolve=>{if(!db)return resolve();let tx;try{tx=db.transaction(store,'readwrite')}catch{return resolve()}tx.oncomplete=()=>resolve();tx.onerror=()=>resolve();tx.objectStore(store).delete(key)}))}
function offlineClear(store){return offlineDb().then(db=>new Promise(resolve=>{if(!db)return resolve();let tx;try{tx=db.transaction(store,'readwrite')}catch{return resolve()}tx.oncomplete=()=>resolve();tx.onerror=()=>resolve();tx.objectStore(store).clear()}))}
function offlineApiAllowed(url){
 if(privacyMode)return false;
 try{const parsed=new URL(url,location.origin);if(parsed.origin!==location.origin||parsed.pathname.startsWith('/api/v2/security/')||parsed.pathname.includes('/thumbnail')||parsed.pathname.includes('/preview')||parsed.pathname.includes('/download'))return false;return ['/api/v2/me','/api/v2/files/list','/api/v2/folders','/api/v2/groups','/api/v2/storage'].includes(parsed.pathname)}catch{return false}
}
async function offlinePutApi(url,response){
 if(!offlineApiAllowed(url)||!response?.ok)return;
 try{
  const length=Number(response.headers.get('content-length')||0);
  if(length>OFFLINE_API_MAX_BYTES)return;
  const body=await response.clone().arrayBuffer();
  if(body.byteLength>OFFLINE_API_MAX_BYTES)return;
  const headers={};response.headers.forEach((value,key)=>{if(['content-type','cache-control'].includes(key))headers[key]=value});
  await offlineWrite('api',url,{body,headers,saved:Date.now()});
 }catch{}
}
async function offlineCachedApi(url){
 if(!offlineApiAllowed(url))return null;
 const entry=await offlineRead('api',url);if(!entry?.body)return null;
 if(!Number.isFinite(entry.saved)||Date.now()-entry.saved>OFFLINE_API_TTL_MS){offlineDelete('api',url).catch(()=>{});return null}
 try{return new Response(entry.body,{status:200,headers:entry.headers||{'Content-Type':'application/json'}})}catch{return null}
}
function persistUpload(u){if(privacyMode||u?.kind==='vault'||!u?.key||!u.file)return;offlineWrite('uploads',u.key,{kind:u.kind||'file',name:u.name,size:u.size,type:u.type,scope:u.scope,path:u.path,file:u.file}).catch(()=>{})}
function forgetUpload(u){if(u?.key)offlineDelete('uploads',u.key).catch(()=>{})}

const fmt=n=>{for(const u of ['B','KB','MB','GB','TB']){if(n<1024)return `${n.toFixed(u==='B'?0:1)} ${u}`;n/=1024}return `${n.toFixed(1)} PB`};
const BYTES_PER_GB=1024**3;
function quotaBytesToGb(bytes){const value=Math.max(0,Number(bytes)||0)/BYTES_PER_GB;return Number.isInteger(value)?String(value):String(Number(value.toFixed(2)))}
function quotaGbToBytes(raw){const gb=Number(String(raw??'').trim());if(!Number.isFinite(gb)||gb<=0)return 0;const bytes=Math.round(gb*BYTES_PER_GB/1024)*1024;return Number.isSafeInteger(bytes)?bytes:0}
const esc=s=>String(s).replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
// The same names as the two tabs on the file page.
function scopeName(value){const ko=document.documentElement.lang.startsWith('ko');return value==='home'?(ko?'내 파일':'My files'):(ko?'공유 파일':'Shared files')}
function toast(text,bad=false){
 if(window.ShNASUX)return window.ShNASUX.toast(text,bad);
 const n=document.createElement('div');n.className='toast'+(bad?' bad':'');n.textContent=text;$('#toast').append(n);setTimeout(()=>n.remove(),4000)
}
function errorInfo(data){const error=data?.error,code=typeof error==='object'?error?.code:error,message=typeof error==='object'?error?.message:error;const localized=t('error.'+code,true);return {code,message:(localized==='error.'+code?null:localized)||message||t('error.generic'),requestId:data?.request_id||data?.requestId||error?.request_id||error?.requestId||''}}
function setQuotaMeter(pct,bar=$('#meter')){
 if(!bar)return;
 const value=Math.max(0,Math.min(100,Number(pct)||0));
 bar.style.width=`${value}%`;
 // Colour-code storage pressure so a nearly-full volume is visible without
 // reading the byte counts.
 bar.dataset.level=value>=95?'critical':value>=80?'warn':'ok';
 const gauge=bar.parentElement;
 if(gauge&&gauge.getAttribute('role')==='progressbar')gauge.setAttribute('aria-valuenow',String(Math.round(value)));
}
// On or off, which a button with the word "Off" on it leaves open.
function setSwitch(button,on,label){button.setAttribute('aria-checked',String(!!on));button.setAttribute('aria-label',label)}
// The space of this account stays in sight, whatever folder is open.
function railStorage(){
 const box=$('#railStorage'),used=me?.guest?null:me?.usage_bytes,quota=Number(me?.quota_bytes)||0,metered=me?.quota_metered!==false;box.hidden=!Number.isFinite(used);if(box.hidden)return;
 box.querySelector('small').textContent=metered?t('rail.usedOf',fmt(used),fmt(quota)):t('quota.used',fmt(used));
 box.querySelector('.meter').hidden=!metered;if(metered)setQuotaMeter(quota?used/quota*100:used?100:0,box.querySelector('i'));
}
function clearQuota(){ $('#quota').textContent='—';$('#quotaText').textContent=t('quota.calculating');$('#quotaPolicy').textContent='';setQuotaMeter(0) }
function clearPrincipalState(clearCsrf=true){
 window.ShNASAppCenter?.reset();window.ShNASTransferUpload?.reset();window.ShNASTransferDownload?.reset();
 invalidateSearch();window.ShNASGallery?.reset();window.ShNASBrowsePosition?.reset();window.ShNASMediaExperience?.reset();window.ShNASFileActions?.reset();
 mediaGalleryViewer=null;
 window.ShNASMediaFocus?.reset();releaseViewerPlayer();releaseViewerImage();viewerCache.clear();
 window.ShNASUX?.reset();
 resetDirectUploadState();
 uploadBatchSpeedStates.clear();
 window.ShNASVault?.cancelVaultBrowse();window.ShNASVault?.cancelVaultThumbnailBackfills();offlineClear('api').catch(()=>{});offlineClear('uploads').catch(()=>{});vaultDialogSession=false;vaultSessionId='';vaultFolders=[];vaultKey=null;vaultMeta=null;clearVaultMetadataMemory();vaultPageStates.clear();vaultArchiveState=null;window.ShNASVault?.clearVaultThumbnailUrls();window.ShNASVault?.clearVaultViewerUrls();window.ShNASVault?.clearVaultGalleryUrls();vaultUploadProgress={active:false,total:0,completed:0,current:0,currentName:''};privacyMode=false;document.body.classList.remove('privacy-mode');$('#newVaultFolder')?.classList.add('hidden');
 sessionStorage.removeItem('shnas-upload-metadata-v1');
 sessionStorage.removeItem('shnas-upload-metadata-v2');
 try{window.__shnasClearNativeUploadDismissals?.()}catch{}
 setUploadPanelDismissed(false);
 sessionGeneration++;listGeneration++;listAbort?.abort();quotaAbort?.abort();listAbort=quotaAbort=null;$('#railStorage').hidden=true;uploads.forEach(u=>u.controller?.abort());uploads=[];uploadPanelDismissed=false;$('#fileInput').value='';$('#uploadQueue').replaceChildren();$('#uploadPanel').classList.add('hidden');document.body.classList.remove('uploads-open');if(clearCsrf)csrf='';me=null;scope='home';path='';items=[];selected.clear();grid=false;ascending=true;$('#search').value='';$('#fileList').replaceChildren();$('#fileList').classList.remove('grid');$('#count').textContent=t('count.items',0);$('#empty').classList.add('hidden');$('#listError').classList.add('hidden');$('#trashList').replaceChildren();$('#trashEmpty').classList.add('hidden');$('#trashStatus').classList.add('hidden');$('#trashError').classList.add('hidden');$('#users').replaceChildren();$('#searchResults').replaceChildren();$('#searchResults').classList.add('hidden');$('#searchEmpty').classList.add('hidden');$('#searchStatus').textContent='';$('#fileList').classList.remove('hidden');searchActive=false;$('#searchIndexReport')?.remove();$('#sessionsList').replaceChildren();$('#devicesList').replaceChildren();$('#sessionsEmpty').classList.add('hidden');$('#devicesEmpty').classList.add('hidden');$('#recoveryCard').classList.add('hidden');$('#auditList').replaceChildren();$('#systemDashboard').replaceChildren();$('#adminNav').classList.add('hidden');$('#adminBottom').classList.add('hidden');clearQuota();const dialog=$('#modal');dialog.close();$('#modalBody').replaceChildren();$('#filesPage').classList.remove('hidden');['trashPage','settingsPage','adminPage'].forEach(id=>$('#'+id).classList.add('hidden'));currentPage='files';$('#title').dataset.i18n='page.files';$('#title').textContent=t('page.files');$('#scopeLabel').textContent='PRIVATE VAULT';$$('[data-page]').forEach(x=>{const active=x.dataset.page==='files';x.classList.toggle('active',active);x.setAttribute('aria-current',active?'page':'false')});$$('[data-scope]').forEach(x=>{const active=x.dataset.scope==='home';x.setAttribute('aria-selected',String(active));x.tabIndex=active?0:-1});$('#fileList').setAttribute('aria-labelledby','scope-home');crumbs();setDrawer(false);$('#viewer')?.classList.add('hidden');setViewerScrollLock(false);
}
function resetCredentials(){
 $('#loginForm').reset();$('#passwordForm').reset();$('#loginError').textContent='';$('#passwordError').textContent='';$('#bootstrapWrap').classList.add('hidden');$('#challengeWrap').classList.add('hidden');
}
function resetSession(view='login'){
 clearPrincipalState();syncMobileUploadStatus();resetCredentials();$('#app').classList.toggle('hidden',view!=='app');$('#login').classList.toggle('hidden',view!=='login');$('#changePassword').classList.toggle('hidden',view!=='password');if(view==='login')$('#username').focus();if(view==='password')$('#currentPassword').focus();
}
function revealShell(){$('#splash')?.classList.add('hidden');syncDocumentTitle()}
// The shell keeps page, scope and folder in the query string so a reload lands
// where the user already was instead of snapping back to Home. History entries
// are replaced rather than pushed for state the user did not navigate to.
const ROUTE_PAGES=['files','photos','calendar','contacts','trash','settings','admin','appcenter','nas'];
let routeRestoring=false;
function routeState(){
 const params=new URLSearchParams(location.search);
 const page=params.get('page')||'files';
 return {page:ROUTE_PAGES.includes(page)?page:'files',
         scope:params.get('scope')||'home',
         path:params.get('path')||''};
}
function routeQuery(next={}){
 const state={page:window.ShNASPhotoLibrary?.active()?'photos':currentPage,scope,path,...next};
 const params=new URLSearchParams();
 if(state.page!=='files')params.set('page',state.page);
 if(state.scope&&state.scope!=='home')params.set('scope',state.scope);
 if(state.path)params.set('path',state.path);
 const query=params.toString();
 return location.pathname+(query?'?'+query:'');
}
function syncRoute(push=false){
 if(routeRestoring)return;
 const url=routeQuery();
 if(url===location.pathname+location.search){if(!push)history.replaceState(routeState(),'',url);return}
 history[push?'pushState':'replaceState'](routeState(),'',url);
}
// A stored scope may not exist for this principal, so anything unknown falls
// back to Home rather than leaving the list stuck on a dead tab.
function scopeAvailable(candidate){
 if(candidate==='shared')return true;
 if(candidate==='home')return !me?.guest;
 if(candidate.startsWith('team:'))return teamFolders.some(f=>'team:'+f.id===candidate);
 return false;
}
function restoreRoute(){
 const wanted=routeState();
 routeRestoring=true;
 try{
  const targetScope=scopeAvailable(wanted.scope)?wanted.scope:(me?.guest?'shared':'home');
  scope=targetScope;
  path=wanted.scope===targetScope?wanted.path:'';
  selected.clear();
  $$('[data-scope]').forEach(node=>{const active=node.dataset.scope===scope;node.setAttribute('aria-selected',String(active));node.tabIndex=active?0:-1});
  $('#fileList').setAttribute('aria-labelledby',scope.startsWith('team:')?'fileHeading':`scope-${scope}`);
  const folder=teamFolders.find(f=>'team:'+f.id===scope);
  $('#scopeLabel').textContent=folder?folder.name.toUpperCase():(scope==='home'?'PRIVATE VAULT':'SHARED ARCHIVE');
  applyScopeAccess();
  const guestPage=me?.guest&&!['files','settings'].includes(wanted.page)?'files':wanted.page;
  const allowed=guestPage==='admin'&&me?.role!=='admin'?'files':guestPage;
  galleryLibrary='';setPage(allowed==='photos'?'files':allowed);
  if(allowed==='photos'&&window.ShNASPhotoLibrary.open({restoring:true})){loadQuota();return;}
 }finally{routeRestoring=false}
 syncRoute();
 loadFiles();loadQuota();
}
window.addEventListener('popstate',()=>{if(me&&!$('#app').classList.contains('hidden'))restoreRoute()});
function showLogin(message=''){
 anonymousSharedOpening=false;
 if(transitioning)return;transitioning=true;window.shnasStart?.forget();resetSession('login');transitioning=false;$('#loginForm').classList.remove('hidden');$('#signupForm').classList.add('hidden');$('#signupError').textContent='';if(message)$('#loginError').textContent=message;revealShell();refreshGuestOffer();void initOidcLogin();void initLdapLogin()
}
function showPassword(){
 const username=me?.username||'';clearPrincipalState(false);syncMobileUploadStatus();resetCredentials();$('#passwordUsername').value=username;$('#app').classList.add('hidden');$('#login').classList.add('hidden');$('#changePassword').classList.remove('hidden');revealShell();$('#currentPassword').focus();
}
const CLIENT_INSTANCE_KEY='shnas-client-instance-v1';
function clientInstanceId(){
 try{
  let value=localStorage.getItem(CLIENT_INSTANCE_KEY)||'';
  if(/^[A-Za-z0-9._-]{20,128}$/.test(value))return value;
  value=crypto.randomUUID?.()||Array.from(crypto.getRandomValues(new Uint8Array(24)),byte=>byte.toString(16).padStart(2,'0')).join('');
  if(!/^[A-Za-z0-9._-]{20,128}$/.test(value))return '';
  localStorage.setItem(CLIENT_INSTANCE_KEY,value);return value;
 }catch{return ''}
}
async function request(url,opt={}){
 const generation=opt.sessionGeneration??sessionGeneration;const {sessionGeneration:_,...options}=opt;const method=String(options.method||'GET').toUpperCase();let r;
 try{
  try{const instance=clientInstanceId(),early=method==='GET'?window.shnasStart?.take(url):null;r=early&&await early.catch(()=>null)||await fetch(url,{credentials:'same-origin',cache:'no-store',...options,headers:{...(options.headers||{}),'X-CSRF-Token':csrf,...(instance?{'X-NAS-Client-Instance':instance}:{})}})}
  catch(failure){
   if(failure.name==='AbortError')throw failure;
   if(method==='GET'){const cached=await offlineCachedApi(url);if(cached)return cached}
   const network=Error(failure.message||'network-request-failed');network.code='network-request-failed';network.networkFailure=true;throw network
  }
  if(!r.ok){const data=await r.json().catch(()=>null),info=errorInfo(data),error=Error(info.message);Object.assign(error,info,{status:r.status,responseEmpty:!data,retryAfter:r.headers.get('Retry-After')});if(generation===sessionGeneration&&['authentication-required','password-change-required','password_change_required'].includes(info.code)){const hadSession=!!me;showLogin(hadSession?info.message+(info.requestId?` (${info.requestId})`:''):'');}throw error}
  if(method==='GET')offlinePutApi(url,r).catch(()=>{});
  return r
 }catch(e){if(!navigator.onLine)$('#offline').classList.remove('hidden');throw e}
}
async function json(url,opt={}){return (await request(url,opt)).json()}
async function initOidcLogin(){
 const form=$('#loginForm');if(!form)return;
 const query=new URL(location.href).searchParams,error=query.get('oidc_error');
 if(error&&/^[a-z0-9-]{1,64}$/.test(error)){
  $('#loginError').textContent=t('oidc.failed');query.delete('oidc_error');const clean=location.pathname+(query.toString()?`?${query}`:'')+location.hash;history.replaceState(history.state,'',clean);
 }
 try{
  const response=await fetch('/api/v2/oidc/config',{credentials:'same-origin',cache:'no-store'});if(!response.ok)return;const data=await response.json();
  if(data?.v!==1||data.enabled!==true||typeof data.label!=='string'||data.label.length<1||data.label.length>64||data.start_url!=='/api/v2/oidc/start')return;
  let host=$('#oidcLoginChoice');if(!host){host=document.createElement('div');host.id='oidcLoginChoice';host.className='oidc-login-choice';const submit=form.querySelector('button[type="submit"]');submit?.insertAdjacentElement('afterend',host)}
  host.replaceChildren();const separator=document.createElement('span');separator.className='oidc-login-separator';separator.textContent=t('oidc.separator');const button=document.createElement('button');button.type='button';button.className='oidc-login-button';button.textContent=t('oidc.loginWith',data.label);button.onclick=()=>{button.disabled=true;$('#loginError').textContent=t('oidc.connecting');location.assign(`${data.start_url}?remember=${$('#rememberLogin')?.checked?'1':'0'}`)};host.append(separator,button);
 }catch{}
}
async function initLdapLogin(){
 const form=$('#loginForm');if(!form)return;
 try{
  const response=await fetch('/api/v2/ldap/config',{credentials:'same-origin',cache:'no-store'});if(!response.ok)return;const data=await response.json();
  if(data?.v!==1||data.enabled!==true||typeof data.label!=='string'||data.label.length<1||data.label.length>64||data.login_url!=='/api/v2/ldap/login')return;
  let host=$('#ldapLoginChoice');if(!host){host=document.createElement('div');host.id='ldapLoginChoice';host.className='oidc-login-choice';const submit=form.querySelector('button[type="submit"]');submit?.insertAdjacentElement('afterend',host)}
  host.replaceChildren();const separator=document.createElement('span');separator.className='oidc-login-separator';separator.textContent=t('oidc.separator');const button=document.createElement('button');button.type='button';button.className='oidc-login-button';button.textContent=t('ldap.loginWith',data.label);
  button.onclick=async()=>{const generation=sessionGeneration;button.disabled=true;$('#loginError').textContent='';try{const body={username:$('#username').value,password:$('#password').value,remember:!!$('#rememberLogin')?.checked,totp_code:$('#totpCode').value.trim(),recovery_code:$('#recoveryCode').value.trim()};const result=await json(data.login_url,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(body),sessionGeneration:generation});if(generation!==sessionGeneration)return;csrf=result.csrf;await boot()}catch(error){if(generation!==sessionGeneration)return;$('#loginError').textContent=error.message+(error.requestId?` (${error.requestId})`:'');if(error.code==='two-factor-required'){$('#challengeWrap').classList.remove('hidden');$('#totpCode').focus()}button.disabled=false}};host.append(separator,button);
 }catch{}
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
function ensureOidcAdminSection(){
 if($('#oidcAdminSection'))return;const anchor=$('#poolHeading')?.closest('.admin-section');if(!anchor)return;
 anchor.insertAdjacentHTML('beforebegin',`<section id="oidcAdminSection" class="admin-section hidden" aria-labelledby="oidcAdminHeading"><div class="admin-top"><div><h3 id="oidcAdminHeading" data-i18n="oidc.adminTitle"></h3><p class="muted" data-i18n="oidc.adminSubtitle"></p></div></div><p id="oidcAdminSummary" class="muted"></p><form id="oidcAdminLinkForm" class="filter-bar"><label><span data-i18n="admin.user"></span><select name="user_id" required></select></label><label><span data-i18n="oidc.subject"></span><input name="subject" maxlength="255" autocomplete="off" required></label><button class="lime" data-i18n="oidc.manualLink"></button></form><p id="oidcAdminStatus" class="muted" role="status"></p><div id="oidcAdminLinks" class="lifecycle-list"></div></section>`);applyLocale();
}
async function loadOidcAdmin(...args){return dispatchAdminUI('loadOidcAdmin',args);}
function linkLdapAccount(){
 modal(`<h2 id="modalTitle">${esc(t('ldap.linkModalTitle'))}</h2><p class="muted">${esc(t('ldap.linkHint'))}</p><form id="ldapLinkForm" class="form"><label>${esc(t('ldap.directoryUsername'))}<input name="username" maxlength="256" autocomplete="username" autocapitalize="none" spellcheck="false" required autofocus></label><label>${esc(t('ldap.directoryPassword'))}<input name="password" type="password" maxlength="4096" autocomplete="current-password" required></label><button class="lime">${esc(t('ldap.connect'))}</button><p id="ldapLinkStatus" class="error" role="alert"></p></form>`);const form=$('#ldapLinkForm');form.onsubmit=async event=>{event.preventDefault();const button=form.querySelector('button');button.disabled=true;try{await post('/api/v2/ldap/link',{v:1,username:form.username.value.trim(),password:form.password.value});form.password.value='';$('#modal').close();toast(t('ldap.saved'));loadLdapStatus()}catch(error){form.password.value='';$('#ldapLinkStatus').textContent=error.message;button.disabled=false}};
}
async function loadLdapStatus(){
 const card=$('#ldapAccountCard');if(!card||me?.guest)return;card.classList.toggle('hidden',!capabilities.ldap);if(!capabilities.ldap)return;
 const state=$('#ldapAccountState'),status=$('#ldapAccountStatus'),button=$('#ldapAccountConnect');status.textContent='';button.disabled=true;
 try{const data=await json('/api/v2/ldap/status');if(data?.v!==1||data.enabled!==true||typeof data.linked!=='boolean')throw Error(t('error.badResponse',t('ldap.title')));state.textContent=data.linked?`${t('ldap.linked')}${data.directory_username?` · ${data.directory_username}`:''}${data.last_verified?` · ${t('ldap.lastLogin',dateTime(data.last_verified))}`:''}`:t('ldap.notLinked');button.classList.toggle('hidden',data.linked);button.disabled=data.linked;if(!data.linked)button.onclick=linkLdapAccount}catch(error){state.textContent=error.message;button.classList.add('hidden')}
}
function ensureLdapAdminSection(){
 if($('#ldapAdminSection'))return;const anchor=$('#poolHeading')?.closest('.admin-section');if(!anchor)return;
 anchor.insertAdjacentHTML('beforebegin',`<section id="ldapAdminSection" class="admin-section hidden" aria-labelledby="ldapAdminHeading"><div class="admin-top"><div><h3 id="ldapAdminHeading" data-i18n="ldap.adminTitle"></h3><p class="muted" data-i18n="ldap.adminSubtitle"></p></div></div><p id="ldapAdminSummary" class="muted"></p><form id="ldapAdminLinkForm" class="filter-bar"><label><span data-i18n="admin.user"></span><select name="user_id" required></select></label><label><span data-i18n="ldap.directoryUsername"></span><input name="directory_username" maxlength="256" autocomplete="off" required></label><button class="lime" data-i18n="ldap.manualLink"></button></form><p id="ldapAdminStatus" class="muted" role="status"></p><div id="ldapAdminLinks" class="lifecycle-list"></div></section>`);applyLocale();
}
async function loadLdapAdmin(...args){return dispatchAdminUI('loadLdapAdmin',args);}
function post(url,data,opt={}){return json(url,{method:'POST',body:JSON.stringify(data),...opt,headers:{'Content-Type':'application/json',...opt.headers}})}
function resetDirectUploadState({cooldown=0}={}){
 // Replace the state cell. Late cleanup may only touch its original cell.
 const previous=directUploadState;
 directUploadState={base:'',token:'',expires:0,checkedAt:cooldown?Date.now():0,
  disabledUntil:cooldown?Date.now()+cooldown:0,promise:null,flight:null,
  ownerId:String(me?.id||''),generation:sessionGeneration};
 previous?.flight?.controller.abort();
}
function directUploadSnapshot(state){
 return Object.freeze({base:state.base,token:state.token,expires:state.expires,
  ownerId:state.ownerId,generation:state.generation});
}
function uploadTransportContext(opt={}){
 const generation=opt.sessionGeneration??sessionGeneration,ownerId=String(me?.id||'');
 return {generation,ownerId,check(){
  if(!ownerId||generation!==sessionGeneration||ownerId!==String(me?.id||'')||opt.signal?.aborted)
   throw new DOMException('Upload context is no longer active','AbortError');
 }};
}
function waitUploadCapability(work,signal){
 // Cancelling one waiter must not cancel the shared capability for others.
 if(!signal)return work;
 if(signal.aborted)return Promise.reject(new DOMException('Upload cancelled','AbortError'));
 return new Promise((resolve,reject)=>{
  const abort=()=>{signal.removeEventListener('abort',abort);reject(new DOMException('Upload cancelled','AbortError'))};
  signal.addEventListener('abort',abort,{once:true});
  Promise.resolve(work).then(value=>{signal.removeEventListener('abort',abort);resolve(value)},error=>{signal.removeEventListener('abort',abort);reject(error)});
 });
}
async function ensureDirectUpload(force=false){
 const ownerId=String(me?.id||'');
 if(directUploadState.ownerId!==ownerId||directUploadState.generation!==sessionGeneration)resetDirectUploadState();
 if(!ownerId)return null;
 const state=directUploadState,now=Date.now(),expired=!!state.token&&state.expires<=Math.floor(now/1000)+45;
 if(state.token&&!expired)return directUploadSnapshot(state);
 if(expired){state.base='';state.token='';state.expires=0}
 if(!force&&now<state.disabledUntil)return null;
 if(state.promise)return state.promise;
 if(!force&&!expired&&now-state.checkedAt<300000)return null;
 const flight={controller:new AbortController()};state.flight=flight;state.checkedAt=now;
 const current=()=>directUploadState===state&&state.flight===flight&&state.generation===sessionGeneration&&state.ownerId===String(me?.id||'')&&!flight.controller.signal.aborted;
 const work=(async()=>{
  try{
   const result=await post('/api/v2/upload-token',{v:1,ttl:3600},{signal:flight.controller.signal,sessionGeneration:state.generation});
   if(!current())return null;
   if(!result||result.v!==1||result.enabled!==true){resetDirectUploadState({cooldown:300000});return null}
   const base=String(result.upload_base||'').replace(/\/+$/,''),token=String(result.token||''),expires=Number(result.expires),url=new URL(base);
   if(url.protocol!=='https:'||url.username||url.password||url.pathname!=='/'||url.search||url.hash||!token||!Number.isFinite(expires)||expires<=Math.floor(Date.now()/1000)+45)throw Error('invalid-direct-upload-capability');
   state.base=base;state.token=token;state.expires=expires;return directUploadSnapshot(state);
  }catch(error){
   if(!current())return null;
   resetDirectUploadState({cooldown:60000});
   if(error?.name==='AbortError')throw error;
   return null;
  }
 })().finally(()=>{
  if(directUploadState===state&&state.flight===flight){state.promise=null;state.flight=null}
 });
 state.promise=work;return work;
}
function directUploadFallbackStatus(status){return status===401||status===404||status===405||status===408||status===425||status===429||status===499||status===500||status===502||status===503||status===504||(status>=520&&status<=524)}
async function uploadRequest(url,opt={}){
 const context=uploadTransportContext(opt);context.check();
 const {sessionGeneration:_,...options}=opt;
 const fallback=async()=>{
  context.check();
  try{const response=await request(url,{...options,sessionGeneration:context.generation});context.check();return response}
  catch(error){context.check();throw error}
 };
 const state=await waitUploadCapability(ensureDirectUpload(),options.signal);context.check();
 if(!state||typeof url!=='string'||!url.startsWith('/api/v2/'))return fallback();
 const run=async()=>{
  context.check();let response;
  try{response=await fetch(state.base+url,{...options,credentials:'omit',cache:'no-store',mode:'cors',headers:{...(options.headers||{}),Authorization:`Bearer ${state.token}`}})}
  catch(failure){context.check();if(failure.name==='AbortError')throw failure;const error=Error(failure.message||'network-request-failed');error.code='network-request-failed';error.networkFailure=true;throw error}
  context.check();
  if(!response.ok){const data=await response.json().catch(()=>null);context.check();const info=errorInfo(data),error=Error(info.message);Object.assign(error,info,{status:response.status,responseEmpty:!data});throw error}
  return response;
 };
 try{return await run()}
 catch(error){
  context.check();if(error?.name==='AbortError')throw error;
  if(error?.networkFailure||directUploadFallbackStatus(Number(error?.status||0))){
   // A failed old transfer must not invalidate a newly refreshed capability.
   if(directUploadState.ownerId===state.ownerId&&directUploadState.generation===state.generation&&directUploadState.token===state.token)resetDirectUploadState({cooldown:60000});
   return fallback();
  }
  throw error;
 }
}
async function uploadJson(url,opt={}){
 const context=uploadTransportContext(opt);context.check();
 try{const response=await uploadRequest(url,{...opt,sessionGeneration:context.generation});context.check();const value=await response.json();context.check();return value}
 catch(error){context.check();throw error}
}
function uploadPost(url,data,opt={}){return uploadJson(url,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(data),...opt})}
function capabilityDto(value){const keys=['v','capabilities'],features=['media','resumable_upload','notifications','comments','mentions','totp','oidc','ldap','sync_tokens','fulltext_search','calendar','contacts','federation','document_preview','document_editing'];return !!value&&value.v===1&&Object.keys(value).length===keys.length&&keys.every(key=>Object.hasOwn(value,key))&&!!value.capabilities&&Object.keys(value.capabilities).length===features.length&&features.every(key=>typeof value.capabilities[key]==='boolean')}
function applyCapabilities(value){if(!capabilityDto(value))throw Error(t('error.badResponse','capabilities'));capabilities=value.capabilities;window.ShNASPhotoLibrary?.sync();$('#galleryToggle').classList.toggle('hidden',!capabilities.media||privacyMode);$('#fileInput').closest('label').classList.toggle('hidden',!capabilities.resumable_upload);$('#mediaInput').closest('label').classList.toggle('hidden',!capabilities.resumable_upload);$('#mobileUpload').classList.toggle('hidden',!capabilities.resumable_upload);if(!capabilities.resumable_upload){uploads.forEach(u=>u.controller?.abort());$('#uploadPanel').classList.add('hidden')}if((!capabilities.media||privacyMode)&&gallery){gallery=false;$('#galleryToggle').setAttribute('aria-pressed','false');$('#galleryToggle').textContent=t('tip.gallery');$('#fileList').className='file-list'}$('#notificationCard').classList.toggle('hidden',!capabilities.notifications);$('#totpEnroll').classList.toggle('hidden',!capabilities.totp);syncPimNavigation();syncNasNavigation()}
function syncNasNavigation(){
 const on=!!capabilities.federation&&!!me&&!me.guest;$('#nasNav').classList.toggle('hidden',!on);
 if(on)void loadUIFeature('nas').then(()=>window.ShNASOtherNas.badge()).catch(()=>{});
 else if(currentPage==='nas')setPage('files');
}
function applyPrivacyShell(){
 document.body.classList.toggle('privacy-mode',privacyMode);
 $('#galleryToggle')?.classList.toggle('hidden',privacyMode||!capabilities.media);
 if(privacyMode&&gallery){gallery=false;$('#galleryToggle')?.setAttribute('aria-pressed','false');$('#fileList').className='file-list'}
 window.ShNASPhotoLibrary?.sync();
 if(privacyMode){window.ShNASGallery?.reset();window.ShNASMediaExperience?.reset();window.shnasStart?.forget();offlineClear('api').catch(()=>{});}
 if(currentPage==='files'&&items.length)renderFiles();
}
async function closeAnonymousSharedSession(token=csrf){
 anonymousSharedOpening=false;
 try{await fetch('/api/v2/logout',{method:'POST',credentials:'same-origin',cache:'no-store',headers:{'Content-Type':'application/json','X-CSRF-Token':token||''},body:'{}'})}catch{}
 showLogin();
}
async function boot(){const generation=sessionGeneration;try{const d=await json('/api/v2/me',{sessionGeneration:generation});if(generation!==sessionGeneration)return;pdfToolsInstalled=d.pdf_tools!==false;if(d.user?.guest&&!anonymousSharedOpening){csrf=d.csrf||'';await closeAnonymousSharedSession(csrf);return}if(me&&me.id!==d.user.id){showLogin();return}applyCapabilities(d.capabilities);csrf=d.csrf;me=d.user;railStorage();const instance=clientInstanceId();if(instance)post('/api/v2/me/device/bind',{v:1},{sessionGeneration:generation}).catch(()=>{});if(generation!==sessionGeneration)return;privacyMode=!!me.privacy_mode;applyPrivacyShell();applyAccountLocale();renderAccountButton();applyGuestShell();if(me.must_change_password||me.state==='password_change_required'){showPassword();return}$('#login').classList.add('hidden');$('#changePassword').classList.add('hidden');$('#app').classList.remove('hidden');revealShell();$('#adminNav').classList.toggle('hidden',me.role!=='admin');$('#adminBottom').classList.toggle('hidden',me.role!=='admin');const queueTask=capabilities.resumable_upload&&!uploads.length?restoreQueue():Promise.resolve();
 // Team tabs must exist before the stored scope is validated, otherwise a
 // shared-folder URL would be discarded as unknown on every reload.
 const teamTask=loadTeamFolders();await Promise.allSettled([queueTask,teamTask]);if(generation!==sessionGeneration)return;
 // Asked early, the answers can be here before the rest of the page. Only the list of files needs none of it.
 if(document.readyState==='loading'&&new URLSearchParams(location.search).has('page')){await new Promise(done=>document.addEventListener('DOMContentLoaded',done,{once:true}));if(generation!==sessionGeneration)return}
 restoreRoute();planTools();openSyncEnrollmentFromQuery()}catch(e){
  if(generation!==sessionGeneration)return;
  if(['authentication-required','csrf-invalid'].includes(e.code))showLogin();else if(['password-change-required','password_change_required'].includes(e.code))showPassword();else{showLogin();toast(e.message,true)}
 }}
$('#loginForm').addEventListener('submit',async e=>{e.preventDefault();const generation=sessionGeneration;$('#loginError').textContent='';try{const body={username:$('#username').value,password:$('#password').value,remember:!!$('#rememberLogin')?.checked},token=$('#bootstrap').value.trim(),totp=$('#totpCode').value.trim(),recovery=$('#recoveryCode').value.trim();if(token)body.bootstrap_token=token;if(totp)body.totp_code=totp;if(recovery)body.recovery_code=recovery;const d=await json('/api/v2/login',{method:'POST',headers:{'Content-Type':'application/json',...(token?{'X-NAS-Bootstrap-Token':token}:{})},body:JSON.stringify(body),sessionGeneration:generation});if(generation!==sessionGeneration)return;csrf=d.csrf;$('#bootstrap').value='';await boot()}catch(e){if(generation!==sessionGeneration)return;$('#loginError').textContent=e.message+(e.requestId?` (${e.requestId})`:'');if(e.code==='bootstrap-token-required'){$('#bootstrapWrap').classList.remove('hidden');$('#bootstrap').focus()}if(e.code==='two-factor-required'){$('#challengeWrap').classList.remove('hidden');$('#totpCode').focus()}}});
$('#passwordForm').addEventListener('submit',async e=>{e.preventDefault();const generation=sessionGeneration;try{await post('/api/v2/me/password',{current_password:$('#currentPassword').value,new_password:$('#newPassword').value},{sessionGeneration:generation});if(generation!==sessionGeneration)return;toast(t('toast.passwordChanged'));showLogin();$('#password').focus()}catch(e){if(generation===sessionGeneration)$('#passwordError').textContent=e.message+(e.requestId?` (${e.requestId})`:'')}});
function crumbs(){
 const vaultId=vaultFolderId();
 if(vaultId){
  const folder=vaultFolders.find(value=>value.id===vaultId),label=folder?.name||t('vault.title'),subpath=vaultFolderSubpath(),parts=subpath?subpath.split('/'):[];
  let html=`<button data-vault-path="__home">Home</button><span>/</span><button data-vault-path="">${esc(label)}</button>`;
  parts.forEach((part,index)=>{const target=parts.slice(0,index+1).join('/');html+=`<span>/</span><button data-vault-path="${esc(target)}">${esc(part)}</button>`});
  $('#crumbs').innerHTML=html;
  $$('[data-vault-path]').forEach(button=>{const target=button.dataset.vaultPath;button.onclick=()=>{if(target==='__home')return leaveVaultBrowse(false);path=vaultFolderPath(vaultId,target);syncRoute(true);loadFiles()};if(target==='__home')return;button.addEventListener('dragover',event=>{if(!isVaultInternalDrag(event)||!window.ShNASVault?.canDropVaultInto(target))return;event.preventDefault();event.dataTransfer.dropEffect='move';button.classList.add('drop-target')});button.addEventListener('dragleave',()=>button.classList.remove('drop-target'));button.addEventListener('drop',event=>{window.ShNASVault?.restoreVaultDraggedPaths(event);if(!isVaultInternalDrag(event)||!window.ShNASVault?.canDropVaultInto(target))return;event.preventDefault();button.classList.remove('drop-target');void ShNASVault.moveVaultDragged(target)})});
  return;
 }
 const p=path?path.split('/'):[];const crumbFolder=teamFolders.find(f=>'team:'+f.id===scope);const rootLabel=crumbFolder?crumbFolder.name:(scope==='home'?'Home':'Shared');$('#crumbs').innerHTML=`<button data-path="">${esc(rootLabel)}</button>`+p.map((x,i)=>`<span>/</span><button data-path="${esc(p.slice(0,i+1).join('/'))}">${esc(x)}</button>`).join('');$$('#crumbs button').forEach(b=>{b.onclick=()=>{path=b.dataset.path;syncRoute(true);loadFiles()};b.addEventListener('dragover',event=>{if(!isInternalDrag(event)||!canDropInto(b.dataset.path))return;event.preventDefault();event.dataTransfer.dropEffect='move';b.classList.add('drop-target')});b.addEventListener('dragleave',()=>b.classList.remove('drop-target'));b.addEventListener('drop',event=>{if(!isInternalDrag(event)||!canDropInto(b.dataset.path))return;event.preventDefault();b.classList.remove('drop-target');moveDragged(b.dataset.path)})})}
function fileIconSvg(kind='file'){
 const attrs='class="file-kind-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"';
 const icons={
  folder:'<path class="icon-folder-back" d="M3.5 9V7.4A1.4 1.4 0 014.9 6h3.6l2.1 2.4h8.5A1.4 1.4 0 0120.5 9.8v1.1"/><path class="icon-folder-front" d="M3.5 10.2h17l-1 7.8a1.7 1.7 0 01-1.7 1.5H6.2A1.7 1.7 0 014.5 18z"/>',
  file:'<path d="M6 3.5h7l5 5v12H6z"/><path class="icon-fold" d="M13 3.5v5h5"/>',
  document:'<path d="M6 3.5h7l5 5v12H6z"/><path class="icon-fold" d="M13 3.5v5h5"/><path class="icon-detail" d="M8.7 12h6.6M8.7 15h6.6M8.7 18h4.4"/>',
  text:'<path d="M6 3.5h7l5 5v12H6z"/><path class="icon-fold" d="M13 3.5v5h5"/><path class="icon-detail" d="M8.6 11.8h6.8M8.6 14.8h6.8M8.6 17.8h5.1"/>',
  pdf:'<path d="M6 3.5h7l5 5v12H6z"/><path class="icon-fold" d="M13 3.5v5h5"/><path class="icon-detail" d="M8.5 16.8c1.4-4 2.2-5.4 3-5.4 1.1 0-.2 5.9-2.1 7.2M9.3 16.3c2.1-.5 4.3-.8 6.2-.5M13 13.2c.7 1.3 1.7 2.6 3 3.3"/>',
  image:'<rect x="3.5" y="4.5" width="17" height="15" rx="1.7"/><circle class="icon-dot" cx="8.4" cy="9.5" r="1.4"/><path class="icon-image-land" d="M4.7 17l4.6-4.2 3.4 3 2.7-2.3 3.9 3.5"/>',
  video:'<rect x="3.5" y="5" width="17" height="14" rx="1.7"/><path class="icon-play" d="M10 9l5 3-5 3z"/>',
  audio:'<path class="icon-note" d="M9.3 17V7.2l8-1.7v9.6"/><path d="M9.3 7.2l8-1.7"/><ellipse cx="6.9" cy="17.2" rx="2.4" ry="1.8"/><ellipse cx="14.9" cy="15.3" rx="2.4" ry="1.8"/>',
  archive:'<rect x="4" y="4.5" width="16" height="15" rx="1.5"/><path d="M4 9h16"/><path class="icon-zip" d="M11 4.5h2M11 7h2M11 9.5h2M10.2 13h3.6v3.2h-3.6z"/>',
  code:'<path d="M6 3.5h7l5 5v12H6z"/><path class="icon-fold" d="M13 3.5v5h5"/><path class="icon-code" d="M10.2 12.1L8 14.3l2.2 2.2M13.8 12.1l2.2 2.2-2.2 2.2"/>'
 };
 return `<svg ${attrs}>${icons[kind]||icons.file}</svg>`;
}
function type(x){
 if(x.directory)return ['folder',fileIconSvg('folder')];
 const kind=kindKey(x),lower=String(x.name||'').toLowerCase(),pdf=x.type==='application/pdf'||lower.endsWith('.pdf');
 if(pdf)return ['pdf document',fileIconSvg('pdf')];
 if(kind==='image')return ['media image',fileIconSvg('image')];
 if(kind==='video')return ['media video',fileIconSvg('video')];
 if(kind==='audio')return ['media audio',fileIconSvg('audio')];
 if(kind==='archive')return ['archive',fileIconSvg('archive')];
 if(kind==='code')return ['code',fileIconSvg('code')];
 if(kind==='text')return ['text document',fileIconSvg('text')];
 if(kind==='document')return ['document',fileIconSvg('document')];
 return ['file',fileIconSvg('file')];
}
// Formats the server can downscale, or lift a frame from, into a cached JPEG.
const THUMB_IMAGE_SUFFIXES=['.jpg','.jpeg','.png','.webp','.gif','.avif','.bmp','.svg','.ico','.heic','.heif','.tif','.tiff'];
const THUMB_VIDEO_SUFFIXES=['.mp4','.mov','.webm','.mkv','.m4v','.avi'];
const THUMB_SUFFIXES=[...THUMB_IMAGE_SUFFIXES,...THUMB_VIDEO_SUFFIXES];
function isVideoName(name){
 const lower=(name||'').toLowerCase();
 return THUMB_VIDEO_SUFFIXES.some(suffix=>lower.endsWith(suffix));
}
// Text is readable without any plugin, so it belongs in the viewer alongside media.
const TEXT_VIEW_SUFFIXES=['.txt','.text','.md','.log','.csv','.json','.yml','.yaml','.xml','.ini','.conf',
                          '.js','.ts','.py','.java','.c','.cc','.cpp','.h','.go','.rs','.rb','.php',
                          '.sh','.css','.html','.htm','.sql','.toml'];
const TEXT_VIEW_MAX=512*1024;
const HWP_VIEW_SUFFIXES=['.hwp','.hwpx'];
// Formats the docrender sidecar turns into a PDF, and the ones it flattens to a JPEG.
const DOC_PDF_SUFFIXES=['.doc','.docx','.odt','.rtf','.dot','.dotx','.wps','.pages',
                        '.xls','.xlsx','.ods','.xlsm','.numbers',
                        '.ppt','.pptx','.odp','.pps','.ppsx','.key'];
const DOC_IMAGE_SUFFIXES=['.psd','.psb','.ai','.eps','.ps','.xps','.ttf','.otf',
                          '.dng','.cr2','.cr3','.nef','.arw','.orf','.rw2','.raf',
                          '.pef','.srw','.dcr','.x3f','.tga','.pcx','.xcf','.dds',
                          '.exr','.hdr','.jp2','.j2k','.tif','.tiff','.heic','.heif'];
const DOC_ARCHIVE_SUFFIXES=['.zip','.7z','.rar','.tar','.gz','.tgz','.bz2','.xz',
                            '.iso','.cab','.lzh','.cbz','.cbr'];
function previewable(x){
 if(x.directory)return false;
 const name=(x.name||'').toLowerCase();
 if(THUMB_SUFFIXES.some(suffix=>name.endsWith(suffix)))return true;
 // Documents, layered images, RAW and text get a rendered cover from the sidecar.
 return capabilities.document_preview&&
        (name.endsWith('.pdf')||DOC_PDF_SUFFIXES.some(suffix=>name.endsWith(suffix))||
         DOC_IMAGE_SUFFIXES.some(suffix=>name.endsWith(suffix))||
         TEXT_VIEW_SUFFIXES.some(suffix=>name.endsWith(suffix)));
}
// The grouping a person actually sees: extension family, not raw MIME type.
const KIND_GROUPS=[['image',/\.(jpe?g|png|gif|webp|avif|bmp|svg|heic|heif|tiff?|jp2|j2k|tga|pcx|ico|dds|exr|hdr)$/i],
                   ['image',/\.(psd|psb|xcf|dng|cr2|cr3|nef|arw|orf|rw2|raf|pef|srw|dcr|x3f)$/i],
                   ['video',/\.(mp4|mov|webm|mkv|m4v|avi|flv|wmv)$/i],
                   ['audio',/\.(mp3|wav|flac|m4a|aac|ogg|opus|wma)$/i],
                   ['document',/\.(pdf|docx?|dotx?|pptx?|ppsx?|xlsx?|xlsm|odt|ods|odp|rtf|hwpx?|wps|pages|numbers|key|ai|eps|ps|xps)$/i],
                   ['text',/\.(txt|md|log|csv|tsv|json|ya?ml|xml|ini|conf)$/i],
                   ['code',/\.(js|ts|py|java|c|cc|cpp|h|go|rs|rb|php|sh|css|html?|sql|toml)$/i],
                   ['archive',/\.(zip|tar|gz|tgz|bz2|xz|7z|rar|iso|cab|lzh|cbz|cbr)$/i]];
function kindKey(entry){
 if(entry.directory)return 'folder';
 const name=(entry.name||'').toLowerCase();
 for(const [key,pattern] of KIND_GROUPS)if(pattern.test(name))return key;
 return 'other';
}
function kindLabel(entry){return t('kind.'+kindKey(entry))}
function sortedItems(){
 const direction=ascending?1:-1;
 const compare=(a,b)=>{
  // Folders always lead, the way a file manager behaves.
  if(a.directory!==b.directory)return a.directory?-1:1;
  if(sortKey==='size'){
   const left=a.directory?-1:a.size,right=b.directory?-1:b.size;
   if(left!==right)return (left-right)*direction;
  }else if(sortKey==='modified'){
   if(a.modified!==b.modified)return (a.modified-b.modified)*direction;
  }else if(sortKey==='kind'){
   const left=kindLabel(a),right=kindLabel(b);
   if(left!==right)return left.localeCompare(right,locale==='ko'?'ko':'en')*direction;
  }
  return a.name.localeCompare(b.name,locale==='ko'?'ko':'en',{numeric:true})*direction;
 };
 return items.slice().sort(compare);
}
const FILE_RENDER_BATCH=100,FILE_INITIAL_RENDER_BATCH=40;
// Secure-folder rows are virtual: their names have to be decrypted in the
// browser before we can place them in a directory. Keep the first paint small
// while that work continues. Ordinary folders keep the larger batch so paging
// remains fast on desktop.
function fileRenderBatchSize(){
 const secure=fileRenderRows.some(row=>row.encrypted_vault_item||row.encrypted_vault_folder);
 if(!secure)return fileRenderCount===0?FILE_INITIAL_RENDER_BATCH:FILE_RENDER_BATCH;
 if(fileRenderRows.length<=VAULT_EAGER_RENDER_LIMIT)return Math.max(1,fileRenderRows.length);
 const rowHeight=matchMedia('(max-width:768px)').matches?62:54;
 return Math.max(12,Math.min(40,Math.ceil((window.innerHeight||720)/rowHeight)+6));
}
let lastPicked='',fileRenderRows=[],fileRenderIndex=new Map(),fileRenderCount=0,fileRenderObserver=null,fileRenderScrollHandler=null,fileRenderScrollRoot=null,fileRenderToken=0;
let fileVirtualScrollHandler=null,fileVirtualVisibilityHandler=null,fileVirtualScrollFrame=0,fileVirtualRange={start:-1,end:-1,total:-1},fileVirtualToken=0;
let fileThumbnailObserver=null,mediaGalleryObserver=null;
let fileListCursor='',fileListTotal=0,fileListFolders=0,fileListPaged=false,fileListPageLoading=false,fileListContext=null,fileListSyntheticCount=0;
function syncSelectionUi(){
 const total=fileListPaged?fileListTotal:fileRenderRows.length,chosen=[...selected].reduce((count,path)=>count+(fileRenderIndex.has(path)?1:0),0);
 const master=$('#selectAll');
 if(master){
  master.checked=!!total&&chosen===total;
  master.indeterminate=chosen>0&&chosen<total;
 }
 const actions=$('#selectionActions');
 if(actions)actions.hidden=!chosen;
 if($('#statSelected'))$('#statSelected').textContent=String(chosen);
 if($('#selectionCount'))$('#selectionCount').textContent=t('files.selectedCount',chosen);
}
function fileMeta(x){
 if(x.directory)return x.entries==null?'—':t('files.entryCount',x.entries);
 return fmt(x.size);
}
function fileRowHtml(x){
 const [c,i]=type(x),secureItem=!!x.encrypted_vault_item,secureFolder=!!x.encrypted_vault_folder,secureEntry=!!(x.encrypted_vault||secureItem||secureFolder);
 const label=x.name,fallback=directImageViewable(x)?` data-thumb-preview="${esc(previewUrl(x))}"`:'';
 const thumb=x.encrypted_vault?`<span class="type folder vault-lock" aria-label="${esc(t('vault.locked'))}"><svg class="file-kind-icon" viewBox="0 0 24 24" aria-hidden="true"><use href="#i-folder-lock"></use></svg></span>`
  :secureItem?`<span class="type vault-lock" data-vault-list-thumb="${esc(x.vault_item_id)}" aria-label="${esc(t('vault.unlocked'))}"><svg class="file-kind-icon" viewBox="0 0 24 24" aria-hidden="true"><use href="#i-lock"></use></svg></span>`
  :secureFolder?`<span class="type folder vault-lock" aria-label="${esc(t('vault.folder'))}"><svg class="file-kind-icon" viewBox="0 0 24 24" aria-hidden="true"><use href="#i-folder-lock"></use></svg></span>`
  :!privacyMode&&previewable(x)?`<span class="type ${c} thumb${isVideoName(x.name)?' thumb-video':''}" data-thumb="${esc(x.path)}" data-thumb-revision="${esc(x.revision||x.modified||0)}"${fallback} aria-hidden="true">${i}</span>`
  :`<span class="type ${c}" aria-hidden="true">${i}</span>`;
 const select=`<label class="file-select"><input type="checkbox" aria-label="${esc(t('item.select',label))}" ${selected.has(x.path)?'checked':''}></label>`,more=`<button class="more icon-button" data-tip="${esc(t('item.menu',label))}" aria-label="${esc(t('item.menu',label))}"><svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-more"/></svg></button>`;
 return `<article class="file-row" data-path="${esc(x.path)}" data-directory="${x.directory?'1':''}" data-encrypted-vault="${x.encrypted_vault?'1':'0'}" data-encrypted-vault-item="${secureItem?'1':'0'}" data-encrypted-vault-folder="${secureFolder?'1':'0'}" draggable="true">`
  +`${select}<button class="file-name" aria-label="${esc(t('item.open',label))}">${thumb}<span class="file-copy"><b>${esc(label)}</b><small class="file-mobile-meta" title="${esc(dateTime(x.modified))}">${esc([x.directory&&x.entries==null?'':fileMeta(x),dateShort(x.modified)].filter(Boolean).join(' · '))}</small></span></button>`
  +`<span class="kind">${esc(kindLabel(x))}</span><span class="size">${esc(fileMeta(x))}</span>`
  +`<span class="modified">${esc(dateShort(x.modified))}${x.expires?`<small class="expiry" title="${esc(t('expiry.at',dateTime(x.expires)))}"><span>${esc(t('expiry.in',remainingLabel(x.expires)))}</span><span class="expiry-at">${esc(t('expiry.listAt',dateTime(x.expires)))}</span></small>`:''}</span>${more}</article>`;
}
function bindFileRows(nodes){
 for(const row of nodes){
  const x=fileRenderIndex.get(row.dataset.path);if(!x)continue;
  const secureItem=row.dataset.encryptedVaultItem==='1',secureFolder=row.dataset.encryptedVaultFolder==='1',checkbox=row.querySelector('input');
  checkbox.onclick=event=>{
   if(event.shiftKey&&lastPicked&&lastPicked!==x.path){
    const from=fileRenderRows.findIndex(item=>item.path===lastPicked),to=fileRenderRows.findIndex(item=>item.path===x.path);
    if(from>=0&&to>=0){
     const [low,high]=from<to?[from,to]:[to,from];
     for(const item of fileRenderRows.slice(low,high+1))selected.add(item.path);
     event.preventDefault();lastPicked=x.path;
     requestAnimationFrame(()=>{for(const node of $$('.file-row'))node.querySelector('input').checked=selected.has(node.dataset.path);syncSelectionUi()});
     return;
    }
   }
  };
  checkbox.onchange=event=>{event.target.checked?selected.add(x.path):selected.delete(x.path);lastPicked=x.path;syncSelectionUi()};
  row.querySelector('.file-name').onclick=()=>{if(x.encrypted_vault)return openVaultFolder(x);if(secureFolder){path=x.path;syncRoute(true);return loadFiles()}if(secureItem)return ShNASVault.openVaultListItem(x);return openItem(x)};
  row.querySelector('.more').onclick=event=>actions(x,event.currentTarget);
  shnasItemMenu.set(row,x);
  if(secureItem||secureFolder)window.ShNASVault?.bindVaultRowDrag(row,x);else if(!x.encrypted_vault)bindRowDrag(row,x);else row.draggable=false;
 }
}
function clearFileRenderObserver(){
 fileRenderObserver?.disconnect();fileRenderObserver=null;
 if(fileRenderScrollHandler){window.removeEventListener('scroll',fileRenderScrollHandler);fileRenderScrollRoot?.removeEventListener('scroll',fileRenderScrollHandler);fileRenderScrollHandler=null;fileRenderScrollRoot=null}
}
function clearFileVirtualizer(){
 if(fileVirtualScrollFrame){clearTimeout(fileVirtualScrollFrame);fileVirtualScrollFrame=0}
 if(fileVirtualScrollHandler){window.removeEventListener('scroll',fileVirtualScrollHandler);$('#mainContent')?.removeEventListener('scroll',fileVirtualScrollHandler);window.removeEventListener('resize',fileVirtualScrollHandler);window.visualViewport?.removeEventListener('scroll',fileVirtualScrollHandler);fileVirtualScrollHandler=null}
 if(fileVirtualVisibilityHandler){document.removeEventListener('visibilitychange',fileVirtualVisibilityHandler);fileVirtualVisibilityHandler=null}
 fileVirtualRange={start:-1,end:-1,total:-1};fileVirtualToken=0;
}
function secureFileVirtualMode(){
 return !!vaultBrowsePath()&&!gallery&&!grid&&fileRenderRows.length>VAULT_EAGER_RENDER_LIMIT&&(fileRenderRows.some(row=>row.encrypted_vault_item||row.encrypted_vault_folder)||secureBrowseScanPending());
}
function armFileRenderSentinel(token){
 const secureMore=secureBrowseScanPending();
 if(token!==fileRenderToken||fileRenderObserver||fileRenderScrollHandler||(!fileListCursor&&fileRenderCount>=fileRenderRows.length&&!secureMore))return;
 const host=$('#fileList');if(!host)return;host.querySelector('.file-render-sentinel')?.remove();
 const sentinel=document.createElement('div');sentinel.className='file-render-sentinel';sentinel.setAttribute('aria-hidden','true');host.append(sentinel);
 const append=async()=>{
  if(token!==fileRenderToken){clearFileRenderObserver();sentinel.remove();return}
  clearFileRenderObserver();sentinel.remove();
  if(token!==fileRenderToken)return;
  if(fileRenderCount<fileRenderRows.length)appendFileRenderBatch(token);
  else if(fileListCursor){await loadNextFilePage(token,false);if(token===fileRenderToken)appendFileRenderBatch(token)}
  else if(secureBrowseScanPending())window.ShNASVault?.requestVaultBrowseMore();
 };
 if(typeof IntersectionObserver==='function'){
  fileRenderObserver=new IntersectionObserver(entries=>{if(entries.some(entry=>entry.isIntersecting))void append()},{rootMargin:(fileRenderRows.some(row=>row.encrypted_vault_item||row.encrypted_vault_folder)?'96px 0px':'1200px 0px')});
  fileRenderObserver.observe(sentinel);
 }else{
  // Older Android WebViews can lack IntersectionObserver. Use the sentinel's
  // viewport position so paging and secure-folder continuation still work.
  const check=()=>{if(token!==fileRenderToken){clearFileRenderObserver();return}const rect=sentinel.getBoundingClientRect();if(rect.top<=(window.innerHeight||720)+1200)void append()};
  fileRenderScrollHandler=check;fileRenderScrollRoot=host;window.addEventListener('scroll',check,{passive:true});host.addEventListener('scroll',check,{passive:true});requestAnimationFrame(check);
 }
}
function appendFileRenderBatch(token){
 if(token!==fileRenderToken)return;
 if(secureFileVirtualMode()){fileRenderCount=fileRenderRows.length;ShNASVault.secureFileVirtualWindow(token,true);return}
 const host=$('#fileList');if(!host)return;
 clearFileRenderObserver();host.querySelector('.file-render-sentinel')?.remove();
 const batch=fileRenderRows.slice(fileRenderCount,fileRenderCount+fileRenderBatchSize());
 if(batch.length){
  const template=document.createElement('template');template.innerHTML=batch.map(fileRowHtml).join('');
  const nodes=[...template.content.querySelectorAll('.file-row')];host.append(template.content);fileRenderCount+=batch.length;bindFileRows(nodes);
  syncSelectionUi();window.ShNASVault?.remountVaultThumbnails();loadThumbnails();window.ShNASVault?.loadVaultListThumbnails();
 }
 armFileRenderSentinel(token);
}
// A streaming secure folder republishes its rows while the encrypted index is
// still being scanned. Rebuilding everything each time is what made the list
// flicker on first open and what kept restarting thumbnail work, so growth of
// the same listing is handled as an update rather than a fresh render.
function listSignature(){
 return [scope,path,gallery?'g':grid?'r':'l',sortKey,ascending?'a':'d',vaultFolderId()||''].join('\u0000');
}
let renderedPlace=null;
function renderFiles(){
 // Keep the live drag source mounted during metadata scan updates.
 if(draggedVaultPaths.length&&vaultKey&&vaultDragBrowsePath===path){vaultDragRenderPending=true;return}
 const signature=listSignature(),place=scope+'\n'+path,moved=renderedPlace!==null&&renderedPlace!==place;renderedPlace=place;const incremental=signature===renderedListSignature&&secureFileVirtualMode();
 renderedListSignature=signature;
 window.ShNASVault?.clearVaultGalleryVirtualizer();
 ensureVaultHomeButton();crumbs();applyScopeAccess();
 if(incremental)clearFileRenderObserver();
 else{
  clearFileRenderObserver();clearFileVirtualizer();fileRenderToken++;
  fileThumbnailObserver?.disconnect();fileThumbnailObserver=null;
  mediaGalleryObserver?.disconnect();mediaGalleryObserver=null;
  vaultThumbnailObserver?.disconnect();vaultThumbnailObserver=null;vaultThumbnailObserverGeneration++;
 }
 const rows=fileListPaged?items.slice():sortedItems(),token=fileRenderToken;fileRenderRows=rows;fileRenderIndex=new Map(rows.map(item=>[item.path,item]));fileRenderCount=0;
 const total=fileListPaged?fileListTotal:rows.length,folders=fileListPaged?fileListFolders:rows.filter(x=>x.directory).length;
 const scanning=vaultBrowseProgress.active&&path===vaultFolderPath(vaultBrowseProgress.folderId,vaultBrowseProgress.subpath);
 $('#count').removeAttribute('data-i18n');$('#count').textContent=scanning?vaultBrowseProgressLabel(vaultBrowseProgress.done,vaultBrowseProgress.total):t('count.items',total);if($('#statItems'))$('#statItems').textContent=String(total);if($('#statFolders'))$('#statFolders').textContent=String(folders);
 $('#empty').classList.toggle('hidden',!!total);if($('#listHeader'))$('#listHeader').hidden=!total||gallery;
 const readOnlyScope=scopeAccess()==='read',emptyBody=$('#empty')?.querySelector('p'),emptyActions=$('#emptyActions'),emptyUpload=$('#emptyUpload'),emptyFolder=$('#emptyNewFolderAction');
 if(emptyBody){emptyBody.dataset.i18n=readOnlyScope?'files.emptyReadOnly':'files.emptyBody';emptyBody.textContent=t(emptyBody.dataset.i18n)}
 if(emptyActions)emptyActions.hidden=readOnlyScope;
 if(emptyUpload)emptyUpload.hidden=readOnlyScope||!capabilities.resumable_upload;
 if(emptyFolder)emptyFolder.hidden=readOnlyScope;
 if(!incremental){$('#fileList').classList.remove('file-list-virtual');$('#fileList').replaceChildren()}
 if(rows.length||fileListCursor||secureBrowseScanPending())appendFileRenderBatch(token);else syncSelectionUi();
 if(moved)window.ShNASUX?.swap($('#fileList'));
 syncSort();if(!$('#viewer').classList.contains('hidden'))renderViewer();syncVaultHomeAction();
}
// How long a shared upload has left before the sweeper removes it.
function remainingLabel(expires){
 const left=Math.max(0,expires-Math.floor(Date.now()/1000));
 if(left<60)return t('duration.minutes',1);
 if(left<3600)return t('duration.minutes',Math.round(left/60));
 const hours=left/3600;
 return t('duration.hours',hours<10?Math.round(hours*10)/10:Math.round(hours));
}
// Making a formatter takes far longer than using it, and a list shows hundreds of dates.
const dateFormats=new Map();
function dateFormat(kind,options){
 const key=kind+locale;let format=dateFormats.get(key);
 if(!format)dateFormats.set(key,format=new Intl.DateTimeFormat(locale==='ko'?'ko-KR':'en-US',options));
 return format;
}
function dateShort(seconds){
 if(!seconds)return '—';
 const when=new Date(seconds*1000);
 if(when.toDateString()===new Date().toDateString())return dateFormat('clock',{hour:'numeric',minute:'2-digit'}).format(when);
 return when.getFullYear()===new Date().getFullYear()?dateFormat('day',{month:'short',day:'numeric'}).format(when):dateFormat('year',{year:'numeric',month:'short',day:'numeric'}).format(when);
}
// Thumbnails come straight from the file itself. The browser scales it, so a
// photo shows up as soon as the row renders, with no worker in the loop.
function loadThumbnails(){
 const cells=$$('[data-thumb]');
 if(!cells.length)return;
 const generation=sessionGeneration;
 const loadCell=cell=>{
  if(!cell||cell.dataset.thumbLoaded)return;
  fileThumbnailObserver?.unobserve(cell);cell.dataset.thumbLoaded='1';
  const image=new Image();image.alt='';image.decoding='async';
  image.onload=()=>{if(generation!==sessionGeneration||!cell.isConnected)return;cell.classList.add('has-thumb');cell.replaceChildren(image)};
  let fallbackTried=false;image.onerror=()=>{const fallback=cell.dataset.thumbPreview;if(fallback&&!fallbackTried){fallbackTried=true;image.src=fallback;return}delete cell.dataset.thumbLoaded};
  image.src=`/api/v2/files/thumbnail?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(cell.dataset.thumb)}&v=${encodeURIComponent(cell.dataset.thumbRevision||0)}`;
 };
 if(typeof IntersectionObserver==='function'){
  if(!fileThumbnailObserver)fileThumbnailObserver=new IntersectionObserver(entries=>{for(const entry of entries)if(entry.isIntersecting)loadCell(entry.target)},{rootMargin:'600px 0px'});
  for(const cell of cells){if(cell.dataset.thumbObserved)continue;cell.dataset.thumbObserved='1';fileThumbnailObserver.observe(cell)}
 }else{
  // Keep the fallback bounded; loading a small first batch is preferable to
  // freezing an old WebView while it creates every thumbnail at once.
  cells.slice(0,24).forEach(loadCell);
 }
}
function exactDto(data,fields){const keys=['request_id','v',...fields];return !!data&&data.v===1&&typeof data.request_id==='string'&&data.request_id.length>0&&Object.keys(data).length===keys.length&&keys.every(key=>Object.hasOwn(data,key))}
function exactEnvelope(data,fields){const keys=['request_id',...fields];return !!data&&typeof data.request_id==='string'&&data.request_id.length>0&&Object.keys(data).length===keys.length&&keys.every(key=>Object.hasOwn(data,key))}
function routeUrl(value,pattern){try{const url=new URL(value,location.origin);return url.origin===location.origin&&pattern.test(url.pathname)&&!url.search&&!url.hash?url.pathname:''}catch{return ''}}
async function fileDownloadUrl(fileScope,filePath){if(me&&!me.guest)return `/api/v2/files/download?${new URLSearchParams({scope:fileScope,path:filePath})}`;const d=await post('/api/v2/files/download-ticket',{v:1,scope:fileScope,path:filePath});if(!exactDto(d,['url','expires'])||!Number.isSafeInteger(d.expires)||d.expires<=Math.floor(Date.now()/1000))throw Error(t('error.badResponse',t('menu.download')));const url=routeUrl(d.url,/^\/d\/d2\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$/);if(!url)throw Error(t('error.badResponse',t('menu.download')));return url}
async function startFileDownload(fileScope,filePath,fileName=''){return ShNASTransferDownload.file(fileScope,filePath,fileName);}
function mediaResult(data,id=''){const state=data?.state;if(state==='failed'){if(!exactDto(data,['state','error'])||typeof data.error!=='string'||!data.error)throw Error(t('preview.badFailure'));return data}const fields=state==='succeeded'?['state','derivative_id','artifact_url']:['state','derivative_id'];if(!['queued','running','cancelled','succeeded'].includes(state)||!exactDto(data,fields)||typeof data.derivative_id!=='string'||!data.derivative_id||(id&&data.derivative_id!==id))throw Error(t('preview.badResponse'));if(state==='succeeded'&&!routeUrl(data.artifact_url,/^\/api\/v2\/media\/derivatives\/[A-Za-z0-9_-]{20,128}\/artifact$/))throw Error(t('preview.badUrl'));return data}
async function derivativeUrl(mediaPath,preset){const created=await post('/api/v2/media/derivatives',{v:1,scope,path:mediaPath,preset});if(!exactDto(created,['state','derivative_id','poll_url'])||created.state!=='queued'||typeof created.derivative_id!=='string'||!created.derivative_id)throw Error(t('preview.badCreate'));const poll=routeUrl(created.poll_url,/^\/api\/v2\/media\/derivatives\/[A-Za-z0-9_-]{20,128}$/);if(!poll||!poll.endsWith(`/${created.derivative_id}`))throw Error(t('preview.badPoll'));for(let attempt=0;attempt<30;attempt++){const status=await json(poll);if(status?.state==='succeeded')return mediaResult(status,created.derivative_id).artifact_url;if(status?.state==='failed')throw Error(mediaResult(status).error);const result=mediaResult(status,created.derivative_id);if(result.state==='cancelled')throw Error(t('preview.cancelled'));await new Promise(resolve=>setTimeout(resolve,1000))}throw Error(t('preview.timeout'));}
async function loadGallery(){
 listGeneration++;listAbort?.abort();clearFileRenderObserver();
 invalidateSearch();clearSearchSurface();
 if(vaultBrowsePath())return loadVaultGallery();
 const generation=sessionGeneration,requestedScope=scope,requestedPath=path;
 try{await loadUIFeature('gallery');if(generation!==sessionGeneration||requestedScope!==scope||requestedPath!==path||!gallery||currentPage!=='files')return;return window.ShNASGallery.open();}
 catch(error){if(generation===sessionGeneration&&gallery){$('#listError').textContent=t('gallery.loadFailed',error.message);$('#listError').classList.remove('hidden');}}
}

async function loadVaultGallery(...args){return dispatchUI('vault','ShNASVault','loadVaultGallery',args);}
const serverLoadGallery=loadGallery;
loadGallery=function(){return vaultBrowsePath()?loadVaultGallery():serverLoadGallery()};
async function loadNextFilePage(token,render=true){
 if(!fileListCursor||fileListPageLoading||!fileListContext||token!==fileRenderToken)return;
 const context=fileListContext,cursor=fileListCursor;fileListPageLoading=true;
 try{
  const d=await json(`/api/v2/files/list?scope=${encodeURIComponent(context.scope)}&path=${encodeURIComponent(context.path)}&paged=1&limit=${FILE_RENDER_BATCH}&sort=${encodeURIComponent(context.sort||'name')}&ascending=${context.ascending===false?'0':'1'}&cursor=${encodeURIComponent(cursor)}`,{signal:listAbort?.signal,sessionGeneration:context.generation});
  if(context.generation!==sessionGeneration||context.request!==listGeneration||context.scope!==scope||context.path!==path||token!==fileRenderToken)return;
  const added=Array.isArray(d.items)?d.items:[];items.push(...added);fileListCursor=typeof d.next_cursor==='string'?d.next_cursor:'';
  fileListTotal=Math.max(items.length,(Number(d.total)||0)+fileListSyntheticCount);fileListFolders=(Number(d.folders)||0)+fileListSyntheticCount;
  fileRenderRows=items.slice();for(const item of added)fileRenderIndex.set(item.path,item);
  $('#count').textContent=t('count.items',fileListTotal);if($('#statItems'))$('#statItems').textContent=String(fileListTotal);if($('#statFolders'))$('#statFolders').textContent=String(fileListFolders);
  if(render)appendFileRenderBatch(token);
 }finally{if(fileListContext===context&&token===fileRenderToken)fileListPageLoading=false}
}
async function loadAllFilePages(){
 const token=fileRenderToken;
 while(fileListCursor&&token===fileRenderToken){if(fileListPageLoading){await new Promise(resolve=>setTimeout(resolve,25));continue}await loadNextFilePage(token,false)}
 if(token===fileRenderToken){fileRenderRows=items.slice();fileRenderIndex=new Map(fileRenderRows.map(item=>[item.path,item]));armFileRenderSentinel(token)}
}
async function loadFiles(){
 // The list behind an open file is refreshed when the file is closed, so that the next and
 // previous file stay reachable.
 if(viewerOpen()&&viewerListKey===viewerListing()){viewerListStale=true;return}
 invalidateSearch();clearSearchSurface();
 if(gallery&&!vaultBrowsePath())return loadGallery();
 window.ShNASGallery?.reset();
 const generation=sessionGeneration,request=++listGeneration;window.ShNASVault?.cancelVaultBrowse();listAbort?.abort();const controller=listAbort=new AbortController(),requestedScope=scope,requestedPath=path;
 const uxLoad=requestedScope==='home'&&vaultFolderId(requestedPath)?null:window.ShNASUX?.beginLoading($('#fileList'));
 syncVaultBrowseProgress(0,0,'','',false);
 fileListCursor='';fileListTotal=0;fileListFolders=0;fileListPaged=false;fileListPageLoading=false;fileListContext=null;fileListSyntheticCount=0;
 try{
  selected.clear();syncSelectionUi();
  const requestedVaultId=requestedScope==='home'?vaultFolderId(requestedPath):'';
  if(requestedVaultId){
   if(!vaultKey||vaultSessionId!==requestedVaultId){
    await loadVaultSummary({summary:true});
    if(generation===sessionGeneration&&request===listGeneration&&requestedScope===scope&&requestedPath===path){path='';vaultSessionId='';syncRoute();return loadFiles()}
    return;
   }
   const folder=vaultFolders.find(value=>value.id===requestedVaultId);if(!folder)throw Error(t('error.vault-not-found'));
   vaultMeta=folder;items=[];$('#fileList').replaceChildren();$('#listHeader').hidden=true;$('#empty').classList.add('hidden');$('#listError').classList.add('hidden');$('#count').textContent=t('files.loading');
   const secureSubpath=vaultFolderSubpath(requestedPath);syncVaultBrowseProgress(0,Math.max(Number(folder.item_count)||0,folder.items?.length||0),requestedVaultId,secureSubpath);
   ShNASVault.scheduleVaultMetadataCacheRestore(folder,vaultKey);
   const publishVaultProgress=(done,total)=>{if(generation!==sessionGeneration||request!==listGeneration||requestedScope!==scope||requestedPath!==path)return;syncVaultBrowseProgress(done,total,requestedVaultId,secureSubpath)};
   const browsePromise=ShNASVault.vaultBrowseItems(folder,secureSubpath,null,publishVaultProgress);vaultBrowseCompletion=browsePromise;try{items=await browsePromise}finally{if(vaultBrowseCompletion===browsePromise)vaultBrowseCompletion=null}if(generation!==sessionGeneration||request!==listGeneration||requestedScope!==scope||requestedPath!==path)return;
   syncVaultBrowseProgress(0,0,'','',false);
   if(gallery)loadVaultGallery();else renderFiles();$('#listError').classList.add('hidden');return;
  }
  const wantsVaults=requestedScope==='home'&&!requestedPath&&!me?.guest,usePaged=true;
  const suffix=usePaged?`&paged=1&limit=${FILE_RENDER_BATCH}&sort=${encodeURIComponent(sortKey)}&ascending=${ascending?'1':'0'}`:'';
  const listUrl=`/api/v2/files/list?scope=${encodeURIComponent(requestedScope)}&path=${encodeURIComponent(requestedPath)}${suffix}`;
  const [vaultSummary,d]=await Promise.all([wantsVaults?loadVaultSummary({summary:true}):null,json(listUrl,{signal:controller.signal,sessionGeneration:generation})]);
  if(generation!==sessionGeneration||request!==listGeneration||requestedScope!==scope||requestedPath!==path||gallery)return;
  if(!me?.guest&&!privacyMode)window.shnasStart?.remember([listUrl,...(wantsVaults?['/api/v2/vault?summary=1']:[])]);
  items=Array.isArray(d.items)?d.items:[];const vaultItems=vaultSummary?.vaults?.length?vaultSummary.vaults.map(vaultHomeItem):[];if(vaultItems.length)items.unshift(...vaultItems);
  fileListPaged=usePaged;fileListSyntheticCount=vaultItems.length;fileListCursor=usePaged&&typeof d.next_cursor==='string'?d.next_cursor:'';
  fileListTotal=usePaged?(Number(d.total)||0)+fileListSyntheticCount:items.length;fileListFolders=usePaged?(Number(d.folders)||0)+fileListSyntheticCount:items.filter(item=>item.directory).length;
  if(usePaged)fileListContext={generation,request,scope:requestedScope,path:requestedPath,sort:sortKey,ascending};renderFiles();$('#listError').classList.add('hidden')
 }catch(e){if(e.name==='AbortError'||generation!==sessionGeneration||request!==listGeneration||requestedScope!==scope||requestedPath!==path)return;syncVaultBrowseProgress(0,0,'','',false);items=[];fileListPaged=false;renderFiles();const error=$('#listError'),message=document.createElement('span'),retry=document.createElement('button');message.textContent=t('files.loadFailed',e.message);retry.type='button';retry.className='quiet';retry.textContent=t('action.retry');retry.onclick=()=>{error.classList.add('hidden');void loadFiles();void loadQuota()};error.replaceChildren(message,retry);error.classList.add('notice-actions');error.classList.remove('hidden')}finally{uxLoad?.finish()}
}
async function loadQuota(observationAttempt=0){
 const generation=sessionGeneration,requestedScope=scope;quotaAbort?.abort();const controller=quotaAbort=new AbortController();if(!observationAttempt)clearQuota();
 try{
  const d=await json(`/api/v2/storage?scope=${encodeURIComponent(requestedScope)}`,{signal:controller.signal,sessionGeneration:generation});
  if(generation!==sessionGeneration||requestedScope!==scope||controller!==quotaAbort)return;
  const observation=d.usage_observation||{},state=observation.state||'fresh',known=d.used!==null&&d.used!==undefined&&Number.isFinite(Number(d.used)),used=known?Math.max(0,Number(d.used)):null,quota=Math.max(0,Number(d.quota_bytes)||0),metered=typeof d.quota_metered==='boolean'?d.quota_metered:quota>0,reserved=Math.max(0,Number(d.reserved_bytes)||0),uploadFree=Math.max(0,Number(d.upload_free_bytes)||0),reservedLabel=reserved?` · ${locale==='ko'?'업로드 예약':'Upload reserved'} ${fmt(reserved)}`:'';
  const shared=requestedScope==='shared',team=requestedScope.startsWith('team:'),policyKey=shared?(metered?'quota.sharedPolicy':'quota.sharedUnlimitedPolicy'):team?(metered?'quota.teamPolicy':'quota.teamUnlimitedPolicy'):(metered?'quota.homePolicy':'quota.homeUnlimitedPolicy');
  $('#quotaPolicy').textContent=t(policyKey);
  if(!known){
   $('#quota').textContent=metered?`— / ${fmt(quota)}`:'—';
   $('#quotaText').textContent=(state==='error'?(locale==='ko'?'사용량을 확인하지 못했습니다. 잠시 후 다시 확인합니다.':'Usage could not be checked. Retrying shortly.'):t('quota.calculating'))+reservedLabel;
   setQuotaMeter(0);
  }else{
   $('#quota').textContent=metered?`${fmt(used)} / ${fmt(quota)}`:t('label.unlimited');
   $('#quotaText').textContent=(metered?t('quota.free',fmt(uploadFree)):t('quota.used',fmt(used)))+reservedLabel;
   if(metered&&quota===0)$('#quotaText').textContent+=locale==='ko'?' · 업로드 용량이 배정되지 않았습니다.':' · No upload capacity has been assigned.';
   if(state!=='fresh'){
    const stamp=Number(observation.as_of)>0?new Date(Number(observation.as_of)*1000).toLocaleString(locale==='ko'?'ko-KR':'en-US'):'';
    $('#quotaText').textContent+=locale==='ko'?` · 이전 계산${stamp?` (${stamp})`:''}${state==='error'?' · 갱신 대기':' · 업데이트 중'}`:` · Previous estimate${stamp?` (${stamp})`:''}${state==='error'?' · Update pending':' · Updating'}`;
   }
   if(requestedScope==='home'&&me){me.usage_bytes=used;me.quota_bytes=quota;me.quota_metered=metered;railStorage();}
   setQuotaMeter(metered?(quota?Math.min(100,used/quota*100):(used?100:0)):0);
  }
  if(state!=='fresh'&&observationAttempt<8){setTimeout(()=>{if(me&&generation===sessionGeneration&&requestedScope===scope&&controller===quotaAbort&&currentPage==='files')void loadQuota(observationAttempt+1)},Math.min(10000,2000*(observationAttempt+1)));}
 }catch(e){if(e.name!=='AbortError'&&generation===sessionGeneration&&requestedScope===scope&&controller===quotaAbort){clearQuota();toast(e.message,true)}}
}
function previewUrl(x,kind='preview'){
 if(x?.mediaGalleryUrl&&mediaGalleryViewer?.rows.includes(x)){if(!mediaGalleryViewerCurrent())return '';if(kind==='preview')return x.mediaGalleryUrl;}
 if(x.encrypted_vault_item)return vaultViewerUrls.get(x.vault_item_id)?.url||'';
 // A member inside an archive carries its container, so the viewer reads it through
 // the member endpoint instead of a storage path.
 if(x.container)return archiveMemberUrl(x.container,x.path,kind==='download');
 const revision=x.revision||x.modified||0;
 return `/api/v2/files/${kind}?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(x.path)}&v=${encodeURIComponent(revision)}`;
}
function textViewable(x){
 if(x.directory)return false;
 if(/^text\//.test(x.type||''))return true;
 if(x.type==='application/json'||x.type==='application/xml')return true;
 const name=(x.name||'').toLowerCase();
 return TEXT_VIEW_SUFFIXES.some(suffix=>name.endsWith(suffix));
}
function hwpViewable(x){
 if(x.directory||x.encrypted_vault_item)return false;
 return HWP_VIEW_SUFFIXES.includes(suffixOf(x));
}
function pdfViewable(x){
 if(x.directory)return false;
 return x.type==='application/pdf'||/\.pdf$/i.test(x.name||'');
}
// .gz and the like are only unpacked when a tar file is in them: alone they hold no names.
function unpackable(x){return /\.(zip|7z|rar|tar|tgz|tbz2|txz|tar\.(gz|bz2|xz|zst|lz4|z)|iso|cab|lzh|cbz|cbr|jar)$/i.test(x.name||'')}
function suffixOf(x){
 const name=(x.name||'').toLowerCase(),dot=name.lastIndexOf('.');
 return dot<0?'':name.slice(dot);
}
const IMAGE_VIEW_SUFFIXES=['.jpg','.jpeg','.png','.gif','.webp','.avif','.bmp','.svg','.ico','.tif','.tiff','.jp2','.j2k','.heic','.heif'];
const VIDEO_VIEW_SUFFIXES=['.mp4','.mov','.webm','.mkv','.m4v','.avi','.flv','.wmv'];
const AUDIO_VIEW_SUFFIXES=['.mp3','.wav','.ogg','.oga','.opus','.flac','.m4a','.aac'];
function mediaKind(x){
 const type=String(x?.type||'').toLowerCase();
 if(type.startsWith('image/'))return 'image';
 if(type.startsWith('video/'))return 'video';
 if(type.startsWith('audio/'))return 'audio';
 const suffix=suffixOf(x);
 if(IMAGE_VIEW_SUFFIXES.includes(suffix))return 'image';
 if(VIDEO_VIEW_SUFFIXES.includes(suffix))return 'video';
 if(AUDIO_VIEW_SUFFIXES.includes(suffix))return 'audio';
 return '';
}
function convertedKind(x){
 if(x.directory||x.container||x.encrypted_vault_item)return null;
 const suffix=suffixOf(x);
 // The server converts photos of a phone itself; the rest needs the document service.
 if(suffix==='.heic'||suffix==='.heif')return 'image';
 if(!capabilities.document_preview)return null;
 if(DOC_PDF_SUFFIXES.includes(suffix))return 'pdf';
 if(DOC_IMAGE_SUFFIXES.includes(suffix))return 'image';
 return null;
}
function directImageViewable(x){
 if(mediaKind(x)!=='image')return false;
 // Browsers do not reliably decode TIFF/HEIC. Those formats go through the
 // authenticated sidecar and come back as a browser-safe JPEG instead.
 return !DOC_IMAGE_SUFFIXES.includes(suffixOf(x));
}
// Editing is a separate page with its own policy, so this only decides whether the
// entry point is offered. The server still checks the grant and write access.
const OFFICE_EDIT_SUFFIXES=['.docx','.xlsx','.pptx','.odt','.ods','.odp','.txt','.csv','.rtf'];
const HWP_EDIT_SUFFIXES=['.hwp','.hwpx'];
const TEXT_EDIT_SUFFIXES=['.txt','.text','.md','.log','.tsv','.json','.yml','.yaml','.xml','.ini','.conf',
                          '.js','.mjs','.ts','.py','.java','.c','.cc','.cpp','.h','.go','.rs','.rb','.php',
                          '.sh','.css','.html','.htm','.sql','.toml'];
function entryWritable(x){return !!me&&scopeAccess()!=='read'&&!(scope==='shared'&&!me.guest&&me.role!=='admin'&&x.owned_by_me!==true);}
function hwpEditable(x){return entryWritable(x)&&!x.directory&&!x.container&&HWP_EDIT_SUFFIXES.includes(suffixOf(x));}
function textEditable(x){return entryWritable(x)&&!x.directory&&!x.container&&TEXT_EDIT_SUFFIXES.includes(suffixOf(x));}
function officeEditable(x){
 if(x.encrypted_vault_item)return false;
 return hwpEditable(x)||textEditable(x)||
        (!x.directory&&!x.container&&!!capabilities.document_editing&&entryWritable(x)&&
         OFFICE_EDIT_SUFFIXES.includes(suffixOf(x)));
}
async function openOffice(x,mode='edit'){
 closeRowMenu();
 const suffix=suffixOf(x);
 const page=hwpEditable(x)?'/assets/hwp.html':(suffix==='.csv'||!textEditable(x))?'/assets/office.html':'/assets/text.html';
 let guestGrant='';
 if(me?.guest&&mode==='edit'){
  const password=await guestFilePasswordFor(x.name);
  if(!password)return;
  try{
   const result=await post('/api/v2/files/guest-edit',{v:1,scope,path:x.path},{headers:{'Content-Type':'application/json',...guestFileRequestHeaders(password)}});
   guestGrant=result.grant||'';
  }catch(error){toast(error.message,true);return}
 }
 const pageVersion=page==='/assets/office.html'
  ? '&mode='+encodeURIComponent(mode)+'&v='+encodeURIComponent('20260902-r185-onlyoffice-session-reset')
  : page==='/assets/hwp.html' ? '&asset='+encodeURIComponent('20260902-r186-hwp-isolated-studio') : '';
 const target=page+'?scope='+encodeURIComponent(scope)
  +'&path='+encodeURIComponent(x.path)+pageVersion;
 location.href=target+(guestGrant?'#guest-edit='+encodeURIComponent(guestGrant):'');
}
function archiveListable(x){
 // Nested archives are not opened: the inner bytes would have to be staged first,
 // which is what the explicit extract action is for.
 return !x.directory&&!x.container&&!x.encrypted_vault_item&&DOC_ARCHIVE_SUFFIXES.includes(suffixOf(x))&&
        (capabilities.document_preview||['.zip','.cbz'].includes(suffixOf(x)));
}
function inlineViewable(x){
 return !!mediaKind(x)||pdfViewable(x)||textViewable(x)||hwpViewable(x)||
        !!convertedKind(x);
}
function securePptxViewable(x){return !!x?.encrypted_vault_item&&/\.pptx$/i.test(x.name||'')}
let vaultViewerOpenSequence=0;
function openItem(x){
 if(x.encrypted_vault){openVaultFolder(x);return}
 if(x.encrypted_vault_item){ShNASVault.openVaultListItem(x);return}
 if(x.directory){path=x.path;syncRoute(true);loadFiles();return}
 // An archive opens in the viewer and is browsed there, so a single file can be
 // taken out of it without unpacking anything into storage.
 if(archiveListable(x)){openViewer(x);return}
 if(inlineViewable(x)){openViewer(x);return}
 location.href=previewUrl(x,'download');
}
function archiveMemberUrl(container,memberPath,download=false){
 return `/api/v2/files/archive-member?scope=${encodeURIComponent(scope)}`
  +`&path=${encodeURIComponent(container)}&member=${encodeURIComponent(memberPath)}`
  +(download?'&download=1':'');
}
// A full-bleed viewer with prev/next and a details tab, the way a drive behaves.
let viewerPath='',viewerTab='preview',viewerListKey='',viewerListStale=false;
let mediaGalleryViewer=null;
function mediaGalleryViewerCurrent(){const c=mediaGalleryViewer;return !!c&&c.generation===sessionGeneration&&c.scope===scope&&c.owner===me?.id&&currentPage==='files'&&(c.source==='search'?searchActive&&c.searchSequence===searchSequence:gallery&&(!c.galleryEpoch||window.ShNASGallery?.current(c)));}
let viewerImage=null,viewerImagePath='';
function releaseViewerImage(){
 if(viewerImage)viewerImage.destroy();
 viewerImage=null;viewerImagePath='';
}
function mountViewerImage(host,image){
 if(!window.ShnasImageViewer)return;
 if(viewerImage?.image===image&&viewerImage.viewport.isConnected){viewerImage.refresh();return}
 releaseViewerImage();
 viewerImage=window.ShnasImageViewer.create(host,image,{onChange:showViewerChrome,onTap:toggleViewerChrome,onStep:delta=>void stepViewer(delta)});
 viewerImagePath=viewerPath;
}

function viewerNeighbours(){
 if(mediaGalleryViewer){if(!mediaGalleryViewerCurrent())return {rows:[],index:-1};return {rows:mediaGalleryViewer.rows,index:mediaGalleryViewer.rows.findIndex(x=>x.path===viewerPath)};}
 // Secure files are decrypted into a short-lived blob URL for the current viewer.
 // Keep them out of the normal neighbour prefetch path, which only knows how to
 // request ordinary storage URLs.
 const secureItemId=vaultItemIdFromPath(viewerPath);
 const secureCurrent=vaultViewerEntry?.encrypted_vault_item&&vaultViewerEntry.path===viewerPath?vaultViewerEntry:null;
 if(secureItemId||secureCurrent){
  // Secure rows are virtual files. They use the same ordered, viewable set as
  // ordinary files, but each next item must be decrypted before it is shown.
  const visibleRows=gallery&&vaultGalleryVirtualState?.activeKey===vaultKey?vaultGalleryVirtualState.rows:sortedItems();
  const rows=visibleRows.filter(item=>item.encrypted_vault_item&&
   (mediaKind(item)||pdfViewable(item)||textViewable(item)||hwpViewable(item)||
    securePptxViewable(item)||!!convertedKind(item)));
  const index=rows.findIndex(item=>item.path===viewerPath);
  return {rows,index};
 }
 // Inside an archive the neighbours are the viewable files of the level being
 // browsed, so stepping works there the same way it does in a folder.
 const rows=viewerMember&&archiveLevelRows.length
  ?archiveLevelRows.filter(row=>!row.directory&&inlineViewable(archiveEntryOf(row)))
                   .map(row=>archiveEntryOf(row))
  :sortedItems().filter(item=>!item.directory&&inlineViewable(item));
 const index=rows.findIndex(item=>item.path===viewerPath);
 return {rows,index};
}
// Keep decoded originals around so stepping back and forth is instant.
const viewerCache=new Map();
const VIEWER_CACHE_LIMIT=12;
function cachedImage(x){
 const key=previewUrl(x);
 let entry=viewerCache.get(key);
 if(!entry){
  entry=new Image();
  entry.decoding='async';
  entry.loading='eager';
  try{entry.fetchPriority='high'}catch{}
  entry.src=key;
  viewerCache.set(key,entry);
  if(viewerCache.size>VIEWER_CACHE_LIMIT)viewerCache.delete(viewerCache.keys().next().value);
 }
 return entry;
}
// Warm the neighbours in both directions so a fast click finds them ready.
function prefetchNeighbours(){
 const {rows,index}=viewerNeighbours();
 if(index<0)return;
 for(const offset of [1,-1,2,-2]){
  const next=rows[index+offset];
  if(next&&directImageViewable(next)&&!next.encrypted_vault_item)cachedImage(next);
 }
}
// One player instance owns the stage at a time. The native controls are not used
// because their fullscreen button fights the viewer fullscreen state and their
// chrome cannot auto-hide, which is what made playback feel cluttered.
let viewerPlayer=null,viewerPlayerKey='';
function playerStrings(){
 return {
  play:t('player.play'),pause:t('player.pause'),replay:t('player.replay'),
  back10:t('player.back10'),forward10:t('player.forward10'),
  mute:t('player.mute'),unmute:t('player.unmute'),volume:t('player.volume'),
  speed:t('player.speed'),pip:t('player.pip'),seek:t('player.seek'),
  fullscreen:t('viewer.fullscreen'),exitFullscreen:t('viewer.exitFullscreen'),
  lockControls:t('player.lockControls'),unlockControls:t('player.unlockControls'),
  lockRotation:t('player.lockRotation'),unlockRotation:t('player.unlockRotation'),rotationUnavailable:t('player.rotationUnavailable')
 };
}
function releaseViewerPlayer(){
 viewerPlayerKey='';
 if(!viewerPlayer)return;
 try{viewerPlayer.destroy()}catch{}
 viewerPlayer=null;
}
function mountViewerPlayer(host,kind,source,entry,options={}){
 const key=[kind,entry?.path||'',entry?.vault_item_id||'',source].join('|');
 if(viewerPlayer&&viewerPlayerKey===key&&viewerPlayer.root.isConnected)return viewerPlayer;
 releaseViewerPlayer();
 // Whatever the stage held before (a buffering panel, a previous element) goes now,
 // not earlier, so a re-render of the same source keeps playing.
 host.replaceChildren();
 host.classList.add('viewer-player-stage');
 $('#viewer')?.classList.add('viewer-player-active');
 viewerPlayer=window.ShnasPlayer.create(host,{
  kind,src:source,label:entry?.name,strings:playerStrings(),
  preload:options.preload||'metadata',poster:options.poster||'',
  isFullscreen:()=>viewerFullscreenActive(),
  onFullscreen:()=>toggleViewerFullscreen(),
  onNotice:(message,bad=false)=>toast(message,bad),
  onChromeChange:visible=>{
   // The header and the arrows belong to the same chrome as the player bar, so
   // an idle stage hides all of it at once rather than in two stages.
   const viewer=$('#viewer');if(!viewer)return;
   viewer.classList.toggle('viewer-chrome-on',visible);
   viewer.classList.toggle('viewer-chrome-hidden',!visible);
  }
 });
 viewerPlayerKey=key;
 const mounted=viewerPlayer,generation=sessionGeneration,requestedScope=scope,owner=me?.id;
 loadUIFeature('media').then(()=>{if(viewerPlayer===mounted&&generation===sessionGeneration&&requestedScope===scope&&owner===me?.id&&mounted.root.isConnected)window.ShNASMediaExperience.attach(mounted,entry,{generation,scope:requestedScope,owner});}).catch(()=>{});
 return viewerPlayer;
}
function viewerMedia(x){
 const url=previewUrl(x);
 const kind=mediaKind(x);
 if(kind==='image')return `<img class="viewer-image" alt="${esc(x.name)}" src="${url}">`;
 if(kind==='video'||kind==='audio')return '';
 return `<p class="viewer-text-status muted">${esc(t('preview.loadingText'))}</p>`;
}
function renderDirectMedia(x,host){
 const url=previewUrl(x),kind=mediaKind(x)==='audio'?'audio':'video';
 host.classList.remove('viewer-media-error');
 if(kind==='video')host.classList.add('viewer-media-stage');
 host.style.backgroundImage='';
 const player=mountViewerPlayer(host,kind,url,x,{preload:'auto'});
 player.media.addEventListener('error',()=>{host.classList.add('viewer-media-error');player.fail(t('preview.videoFailed'))},{once:true});
}
let vaultPptxSession=null,vaultPptxLibraryPromise=null,vaultPptxToken=0;
function viewerDetails(x){
 // A member's location is the archive it sits in, not a storage folder.
 const where=x.encrypted_vault_item
  ?(scopeLabelText()+'/'+(vaultMeta?.name||t('vault.title')))
  :x.container
  ?(scopeLabelText()+'/'+x.container+'/'+(x.path.split('/').slice(0,-1).join('/')||''))
  :(scopeLabelText()+'/'+(x.path.split('/').slice(0,-1).join('/')||''));
 const rows=[[t('detail.name'),x.name],
  [t('detail.location'),where.replace(/\/+$/,'')],
  [t('detail.type'),x.directory?t('item.folder'):(x.type||'—')],
  [t('detail.size'),x.directory?(x.entries==null?'—':t('files.entryCount',x.entries)):fmt(x.size||0)],
  [t('detail.modified'),dateTime(x.modified)]];
 // A Shared upload is deleted on a schedule, so the exact moment belongs here and
 // not only in a tooltip on the row.
 if(x.expires)rows.push([t('detail.expires'),
  dateTime(x.expires)+' ('+t('expiry.in',remainingLabel(x.expires))+')']);
 if(scope==='shared'&&!x.directory&&!x.container)rows.push([t('detail.uploader'),x.uploader?(x.uploader.guest?t('detail.guestUploader'):(x.uploader.name||x.uploader.username)):t('detail.unknownUploader')]);
 if(Array.isArray(x.tags)&&x.tags.length)rows.push([t('field.tags'),x.tags.join(', ')]);
 if(x.favorite)rows.push([t('detail.favorite'),t('detail.yes')]);
 return `<dl class="detail-list">${rows.map(([term,value])=>
  `<div><dt>${esc(term)}</dt><dd>${esc(String(value))}</dd></div>`).join('')}</dl>`;
}
let viewerCommentsToken=0;
function commentTime(value){return dateTime(Number(value)||0)}
function commentHtml(comment){
 const author=comment.author?.username||t('label.unknown'),body=comment.deleted?t('comments.deleted'):comment.body||'';
 const actions=comment.editable&&!comment.deleted?`<button type="button" data-comment-edit="${esc(comment.id)}">${esc(t('comments.edit'))}</button><button type="button" class="quiet" data-comment-delete="${esc(comment.id)}">${esc(t('comments.delete'))}</button>`:'';
 return `<article class="viewer-comment${comment.deleted?' is-deleted':''}" data-comment-id="${esc(comment.id)}"><header><b>@${esc(author)}</b><time>${esc(commentTime(comment.created))}</time>${comment.updated>comment.created&&!comment.deleted?`<small>${esc(t('comments.edited'))}</small>`:''}</header><p>${esc(body).replace(/\n/g,'<br>')}</p><footer>${!comment.deleted?`<button type="button" data-comment-reply="${esc(comment.id)}" data-comment-author="${esc(author)}">${esc(t('comments.reply'))}</button>`:''}${actions}</footer></article>`;
}
async function loadViewerComments(x,host,focus=false){
 const token=++viewerCommentsToken,generation=sessionGeneration;
 host.classList.add('viewer-comments-stage');
 host.innerHTML=`<section class="viewer-comments"><p class="viewer-comments-status muted">${esc(t('comments.loading'))}</p></section>`;
 try{
  const data=await json(`/api/v2/comments?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(x.path)}&limit=200`);
  if(token!==viewerCommentsToken||generation!==sessionGeneration||viewerTab!=='comments'||viewerPath!==x.path)return;
  const section=document.createElement('section');section.className='viewer-comments';
  const list=document.createElement('div');list.className='viewer-comments-list';list.innerHTML=(data.comments||[]).map(commentHtml).join('')||`<p class="viewer-comments-empty muted">${esc(t('comments.empty'))}</p>`;
  const form=document.createElement('form');form.className='viewer-comment-form';form.innerHTML=`<input type="hidden" name="parent_id"><label><span class="sr-only">${esc(t('viewer.comments'))}</span><textarea name="body" maxlength="4000" required placeholder="${esc(t('comments.placeholder'))}"></textarea></label><div><small class="viewer-comment-reply muted" hidden></small><button class="lime" type="submit">${esc(t('comments.send'))}</button></div>`;
  section.append(list,form);host.replaceChildren(section);
  const refresh=()=>loadViewerComments(x,host);
  list.onclick=async event=>{
   const reply=event.target.closest('[data-comment-reply]');if(reply){form.elements.parent_id.value=reply.dataset.commentReply;form.elements.body.value=`@${reply.dataset.commentAuthor} `;const label=form.querySelector('.viewer-comment-reply');label.hidden=false;label.textContent=`↳ @${reply.dataset.commentAuthor}`;form.elements.body.focus();return}
   const edit=event.target.closest('[data-comment-edit]');if(edit){const current=(data.comments||[]).find(item=>item.id===edit.dataset.commentEdit);const next=prompt(t('comments.editPrompt'),current?.body||'');if(next==null)return;edit.disabled=true;try{await json(`/api/v2/comments/${encodeURIComponent(current.id)}`,{method:'PATCH',headers:{'Content-Type':'application/json'},body:JSON.stringify({v:1,body:next})});refresh()}catch(error){edit.disabled=false;toast(error.message||t('comments.failed'),true)}return}
   const remove=event.target.closest('[data-comment-delete]');if(remove){if(!await confirmAction(t('comments.deleteConfirm')))return;remove.disabled=true;try{await json(`/api/v2/comments/${encodeURIComponent(remove.dataset.commentDelete)}`,{method:'DELETE'});refresh()}catch(error){remove.disabled=false;toast(error.message||t('comments.failed'),true)}}
  };
  form.onsubmit=async event=>{event.preventDefault();const button=form.querySelector('button[type="submit"]'),body=form.elements.body.value,parent=form.elements.parent_id.value;button.disabled=true;try{await post('/api/v2/comments',{v:1,scope,path:x.path,body,parent_id:parent||null});refresh()}catch(error){button.disabled=false;toast(error.message||t('comments.failed'),true)}};
  if(focus)form.elements.body.focus();
 }catch(error){if(token!==viewerCommentsToken)return;host.innerHTML=`<section class="viewer-comments"><p class="viewer-comments-status error">${esc(error.message||t('comments.failed'))}</p></section>`;}
}
function scopeLabelText(){
 const folder=teamFolders.find(f=>'team:'+f.id===scope);
 return folder?folder.name:scopeName(scope);
}
function renderViewer(){
 if(mediaGalleryViewer&&!mediaGalleryViewerCurrent()){closeViewer();return;}
 window.ShNASMediaFocus?.beforeRender();
 const {rows,index}=viewerNeighbours();
 // A member browsed out of an archive is not in the folder listing, so it is held
 // separately and takes precedence while it is open.
 const secureCurrent=vaultViewerEntry?.encrypted_vault_item&&vaultViewerEntry.path===viewerPath?vaultViewerEntry:null;
 const x=viewerMember||secureCurrent||rows[index]||items.find(item=>item.path===viewerPath);
 if(!x){closeViewer();return}
 const commentsAvailable=!me?.guest&&!viewerMember&&!x.encrypted_vault_item&&!x.encrypted_vault_archive_member;
 if(viewerTab==='comments'&&!commentsAvailable)viewerTab='details';
 $('#viewerTitle').textContent=x.name;
 const host=$('#viewerBody');
 if(viewerImage&&(viewerTab!=='preview'||viewerImagePath!==x.path))releaseViewerImage();
 $('#viewer').classList.toggle('viewer-details',viewerTab==='details'||viewerTab==='comments');
 host.className='viewer-body'+(viewerTab==='details'?' viewer-body-details':viewerTab==='comments'?' viewer-body-comments':'');
 host.classList.remove('viewer-media-stage','viewer-media-loading','viewer-media-error','viewer-pptx-stage','viewer-player-stage');
 // A stage that is about to hold something other than media must not keep a live
 // player: it would keep decoding audio behind a details panel.
 const playableNow=viewerTab==='preview'&&['video','audio'].includes(mediaKind(x)||'')&&!!previewUrl(x);
 if(!playableNow){releaseViewerPlayer();$('#viewer').classList.remove('viewer-player-active')}
 if(viewerTab==='details'||!securePptxViewable(x))window.ShNASVault?.releaseVaultPptx();
 const secureDocumentPending=viewerTab==='preview'&&x.encrypted_vault_item&&!mediaKind(x)&&!vaultViewerUrls.has(x.vault_item_id)&&
  (pdfViewable(x)||textViewable(x)||securePptxViewable(x));
 if(viewerTab==='comments'){
  releasePdf();releaseHwpPreview();window.ShNASVault?.releaseVaultPptx();host.style.backgroundImage='';loadViewerComments(x,host);
 }else if(secureDocumentPending){
  releasePdf();
  releaseHwpPreview();
  window.ShNASVault?.releaseVaultPptx();
  renderVaultDecrypting(x,host);
 }else if(viewerTab!=='details'&&x.encrypted_vault_item&&mediaKind(x)){
  releasePdf();
  releaseHwpPreview();
  host.style.backgroundImage='';
  ShNASVault.renderVaultMedia(x,host);
 }else if(viewerTab!=='details'&&directImageViewable(x)){
  releasePdf();
  releaseHwpPreview();
  const image=cachedImage(x);
  image.className='viewer-image';
  image.alt=x.name;
  // Do not show a small thumbnail and then resize to the original. The original
  // stays hidden until its load event, while the stage keeps a fixed viewport box.
  host.classList.add('viewer-media-stage');
  const ready=image.complete&&image.naturalWidth>0;
  host.classList.toggle('viewer-media-loading',!ready);
  image.classList.toggle('viewer-loading',!ready);
  if(!ready){
   image.addEventListener('load',()=>{
    if(!host.isConnected||!host.contains(image))return;
    image.classList.remove('viewer-loading');
    host.classList.remove('viewer-media-loading','viewer-media-error');
   },{once:true});
   image.addEventListener('error',()=>{
    if(!host.isConnected||!host.contains(image))return;
    image.classList.remove('viewer-loading');
    host.classList.remove('viewer-media-loading');
    host.classList.add('viewer-media-error');
   },{once:true});
  }
  host.style.backgroundImage='';
  if(viewerImage?.image!==image||!viewerImage.viewport.isConnected)host.replaceChildren(image);
 }else if(viewerTab!=='details'&&pdfViewable(x)){
  releaseHwpPreview();
  host.style.backgroundImage='';
  if(pdfSession?.entry?.path!==x.path||pdfSession?.entry?.revision!==x.revision||!host.querySelector('.viewer-pdf'))loadPdfPreview(x,host);
 }else if(viewerTab!=='details'&&securePptxViewable(x)){
  releasePdf();
  releaseHwpPreview();
  host.style.backgroundImage='';
  if(vaultPptxSession?.entry?.path!==x.path||!host.querySelector('.pptx-preview-host'))ShNASVault.loadVaultPptxPreview(x,host);
 }else if(viewerTab!=='details'&&['video','audio'].includes(mediaKind(x)||'')){
  releasePdf();
  releaseHwpPreview();
  host.style.backgroundImage='';
  renderDirectMedia(x,host);
 }else if(viewerTab!=='details'&&convertedKind(x)==='pdf'){
  releaseHwpPreview();
  host.style.backgroundImage='';
  if(pdfSession?.entry?.path!==x.path||pdfSession?.entry?.revision!==x.revision||!host.querySelector('.viewer-pdf'))
   loadConvertedDocument(x,host);
 }else if(viewerTab!=='details'&&convertedKind(x)==='image'){
  releasePdf();
  releaseHwpPreview();
  host.style.backgroundImage='';
  if(viewerImage&&viewerImagePath===x.path&&viewerImage.viewport.isConnected)mountViewerImage(host,viewerImage.image);
  else loadConvertedImage(x,host);
 }else if(viewerTab!=='details'&&archiveListable(x)){
  releasePdf();
  releaseHwpPreview();
  host.style.backgroundImage='';
  // Re-rendering must not reset the level a person has navigated to.
  if(archiveState?.container?.path!==x.path||!host.querySelector('.archive-preview'))
   loadArchiveListing(x,host,archiveState?.container?.path===x.path?archiveState.inner:'');
 }else if(viewerTab!=='details'&&textViewable(x)){
  host.style.backgroundImage='';
  releasePdf();
  releaseHwpPreview();
  loadTextPreview(x,host);
 }else if(viewerTab!=='details'&&hwpViewable(x)){
  releasePdf();
  host.style.backgroundImage='';
  if(hwpPreview?.entry?.path!==x.path||hwpPreview?.entry?.revision!==x.revision||!host.querySelector('.hwp-preview'))
   loadHwpPreview(x,host);
 }else{
  releasePdf();
  releaseHwpPreview();
  host.style.backgroundImage='';
  host.innerHTML=viewerTab==='details'?viewerDetails(x):viewerMedia(x);
 }
 if(viewerTab==='preview'){const image=host.querySelector('img.viewer-image');if(image)mountViewerImage(host,image)}
 $('#viewerCount').textContent=rows.length>1&&index>=0?t('viewer.position',index+1,rows.length):'';
 for(const button of $$('.viewer-tab')){button.setAttribute('aria-selected',String(button.dataset.viewerTab===viewerTab));if(button.dataset.viewerTab==='comments')button.classList.toggle('hidden',!commentsAvailable)}
 // The media cap is the viewport minus the header and its padding.
 const head=$('.viewer-head');
 const chrome=(head?Math.ceil(head.getBoundingClientRect().height):56)+Math.ceil(parseFloat(getComputedStyle($('#viewerBody')).paddingTop||'0'))*2;
 document.documentElement.style.setProperty('--viewer-chrome',chrome+'px');
 $('#viewerActions').classList.toggle('hidden',!viewerFile());
 $('#viewerEdit').classList.toggle('hidden',viewerTab!=='preview'||!!viewerMember||!officeEditable(x));
 // Browsing an archive listing has no prev/next, so the arrows step aside.
 const browsing=viewerTab!=='details'&&!viewerMember&&archiveListable(x);
 $('#viewerPrev').classList.toggle('hidden',browsing);
 $('#viewerNext').classList.toggle('hidden',browsing);
 $('#viewerPrev').disabled=index<=0;
 $('#viewerNext').disabled=index<0||index>=rows.length-1;
 if(viewerTab==='preview')prefetchNeighbours();
}
// Fetched rather than embedded: an <object> would offer a download prompt for text,
// and the size cap keeps a stray multi-megabyte log from freezing the tab.
let textPreviewToken=0;
async function loadTextPreview(x,host){
 const token=++textPreviewToken;
 const generation=sessionGeneration;
 host.innerHTML=`<p class="viewer-text-status muted">${esc(t('preview.loadingText'))}</p>`;
 if(x.size>TEXT_VIEW_MAX){
  host.innerHTML=`<p class="viewer-text-status muted">${esc(t('preview.tooLargeText',fmt(TEXT_VIEW_MAX)))}</p>`;
  return;
 }
 try{
  const response=await request(previewUrl(x),{method:'GET'});
  const body=await response.text();
  if(token!==textPreviewToken||generation!==sessionGeneration)return;
  host.innerHTML=`<pre class="viewer-text" tabindex="0">${esc(body)}</pre>`;
 }catch(error){
  if(token!==textPreviewToken)return;
  host.innerHTML=`<p class="viewer-text-status error">${esc(error.message)}</p>`;
 }
}
// HWP preview runs in its own same-origin page because the app shell intentionally
// does not allow WebAssembly evaluation in its global CSP. The iframe is read-only;
// the viewer's pencil button is the only route to the editing page.
let hwpPreview=null;
function releaseHwpPreview(){hwpPreview=null}
function loadHwpPreview(x,host){
 hwpPreview={entry:x};
 const revision=x.revision||x.modified||0;
 const url='/assets/hwp-preview.html?scope='+encodeURIComponent(scope)+'&path='+encodeURIComponent(x.path)+'&rev='+encodeURIComponent(revision)+'&asset='+encodeURIComponent('20260902-r184-hwp-preview-wasm-cache');
 host.innerHTML=`<iframe class="hwp-preview-frame" title="${esc(x.name)} 미리보기" src="${url}"></iframe>`;
}
function documentUrl(x){
 const revision=x.revision||x.modified||0;
 return `/api/v2/files/document?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(x.path)}&v=${encodeURIComponent(revision)}`;
}
// pdf.js fetches the URL itself and reports every failure as a parse error, so the
// conversion is requested here first: a refusal from the sidecar keeps its own wording.
async function loadConvertedDocument(x,host){
 const token=++convertedToken,generation=sessionGeneration;
 releasePdf();
 host.innerHTML=`<p class="viewer-text-status muted">${esc(t('preview.converting'))}</p>`;
 try{
  await request(documentUrl(x),{method:'GET'});
 }catch(error){
  if(token!==convertedToken||generation!==sessionGeneration)return;
  host.innerHTML=`<p class="viewer-text-status error">${esc(previewError(error))}</p>`;
  return;
 }
 if(token!==convertedToken||generation!==sessionGeneration)return;
 loadPdfPreview(x,host,documentUrl(x));
}
// A converted still: the sidecar flattens PSD layers and demosaics RAW to one JPEG.
let convertedToken=0;
async function loadConvertedImage(x,host){
 const token=++convertedToken,generation=sessionGeneration;
 host.innerHTML=`<p class="viewer-text-status muted">${esc(t('preview.converting'))}</p>`;
 try{
  // Ask for the derivative first so a refusal renders as a sentence, and the
  // second request for the same URL is a cache hit.
  await request(documentUrl(x),{method:'GET'});
  if(token!==convertedToken||generation!==sessionGeneration||viewerPath!==x.path||viewerTab!=='preview'||$('#viewer').classList.contains('hidden'))return;
  const image=new Image();
  image.className='viewer-image';
  image.alt=x.name;
  image.decoding='async';
  image.loading='eager';
  try{image.fetchPriority='high'}catch{}
  image.src=documentUrl(x);
  host.classList.add('viewer-media-stage');
  host.classList.add('viewer-media-loading');
  image.addEventListener('load',()=>{
   if(!host.isConnected||!host.contains(image))return;
   image.classList.remove('viewer-loading');
   host.classList.remove('viewer-media-loading');
  },{once:true});
  image.addEventListener('error',()=>{
   if(!host.isConnected||!host.contains(image))return;
   host.classList.remove('viewer-media-loading');
   host.classList.add('viewer-media-error');
  },{once:true});
  image.classList.add('viewer-loading');
  host.replaceChildren(image);
  mountViewerImage(host,image);
  if(image.complete&&image.naturalWidth){image.classList.remove('viewer-loading');host.classList.remove('viewer-media-loading')}
 }catch(error){
  if(token!==convertedToken)return;
  host.innerHTML=`<p class="viewer-text-status error">${esc(previewError(error))}</p>`;
 }
}
// An archive is browsed inside the viewer, one level at a time, the way a folder
// works. Nothing is unpacked: a listing is metadata and a file is read on demand.
let archiveToken=0,archiveState=null,archiveLevelRows=[];
// A row from an archive listing, shaped like a file entry so the viewer, the
// details tab and the type checks all treat it the same way.
function archiveEntryOf(row){
 return {name:row.name,path:row.path,directory:!!row.directory,size:row.size||0,
         modified:row.modified||0,container:archiveState?.container?.path||'',
         type:row.type||'',tags:[],favorite:false};
}
async function loadArchiveListing(x,host,inner=''){
 const token=++archiveToken,generation=sessionGeneration;
 archiveState={container:x,inner,host,scope};
 host.innerHTML=`<p class="viewer-text-status muted">${esc(t('preview.readingArchive'))}</p>`;
 try{
  const data=await json(`/api/v2/files/archive-list?scope=${encodeURIComponent(scope)}`
   +`&path=${encodeURIComponent(x.path)}&inner=${encodeURIComponent(inner)}`,
   {sessionGeneration:generation});
  if(token!==archiveToken||generation!==sessionGeneration)return;
  archiveState={container:x,inner:data.inner||'',host,scope,total:Number(data.total)||0};
  archiveLevelRows=Array.isArray(data.entries)?data.entries:[];
  renderArchiveLevel(host,archiveLevelRows);
 }catch(error){
  if(token!==archiveToken)return;
  host.innerHTML=`<p class="viewer-text-status error">${esc(previewError(error))}</p>`;
 }
}
function archiveStep(inner){
 const state=archiveState;
 if(!state)return;
 loadArchiveListing(state.container,state.host,inner);
}
// A member opens in the same viewer. It carries `container` so every read routes
// through the member endpoint rather than a storage path.
function archiveOpenMember(row){
 const state=archiveState;
 if(!state)return;
 const entry=archiveEntryOf(row);
 if(inlineViewable(entry)){openArchiveMember(entry);return}
 location.href=archiveMemberUrl(state.container.path,row.path,true);
}
function renderArchiveLevel(host,entries){
 const state=archiveState;
 const inner=state?.inner||'';
 const parts=inner?inner.split('/'):[];
 const trail=`<button class="archive-crumb" data-archive-step="">`
  +`<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-archive"/></svg>${esc(state?.container.name||'')}</button>`
  +parts.map((part,index)=>`<span>/</span><button class="archive-crumb" `
   +`data-archive-step="${esc(parts.slice(0,index+1).join('/'))}">${esc(part)}</button>`).join('');
 const rows=entries.map(entry=>{
  const size=entry.directory?t('files.entryCount',entry.entries||0):fmt(entry.size||0);
  const stamp=entry.modified?dateTime(entry.modified):'';
  return `<tr class="${entry.directory?'archive-folder':'archive-file'}">`
   +`<td><button class="archive-open" data-archive-path="${esc(entry.path)}" `
   +`data-archive-directory="${entry.directory?'1':'0'}">`
   +`<svg viewBox="0 0 24 24" class="archive-icon" aria-hidden="true"><use href="#${entry.directory?'i-folder':'i-file'}"/></svg>`
   +`<span>${esc(entry.name)}</span></button></td>`
   +`<td>${esc(size)}</td><td class="archive-when">${esc(stamp)}</td>`
   +`<td>${entry.directory?'':`<button class="icon-button archive-get" `
    +`data-archive-get="${esc(entry.path)}" data-tip-key="menu.download">`
    +`<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-download"/></svg></button>`}</td></tr>`;
 }).join('');
 host.innerHTML=`<div class="archive-preview">`
  +`<div class="archive-trail" aria-label="${esc(t('nav.breadcrumb'))}">${trail}</div>`
  +(entries.length
    ?`<table class="archive-table"><thead><tr><th>${esc(t('detail.name'))}</th>`
     +`<th>${esc(t('detail.size'))}</th><th>${esc(t('col.modified'))}</th><th></th></tr></thead>`
     +`<tbody>${rows}</tbody></table>`
    :`<p class="viewer-text-status muted">${esc(t('preview.archiveEmpty'))}</p>`)
  +(state?.total?`<p class="archive-preview-count">${esc(t('preview.archiveCount',state.total))}</p>`:'')
  +`</div>`;
 for(const button of host.querySelectorAll('[data-archive-step]'))
  button.onclick=()=>archiveStep(button.dataset.archiveStep);
 for(const button of host.querySelectorAll('[data-archive-path]'))
  button.onclick=()=>{
   const target=entries.find(entry=>entry.path===button.dataset.archivePath);
   if(!target)return;
   if(target.directory)archiveStep(target.path);
   else archiveOpenMember(target);
  };
 for(const button of host.querySelectorAll('[data-archive-get]'))
  button.onclick=()=>{
   const container=archiveState?.container?.path;
   if(container)location.href=archiveMemberUrl(container,button.dataset.archiveGet,true);
  };
 applyTips(host);
}
// The backend reports why a preview is missing; each reason has its own wording.
function previewError(error){
 const known={'preview-disabled':'preview.disabled','preview-unavailable':'preview.backendDown',
              'preview-timeout':'preview.timeout','unsupported-media':'preview.unsupported',
              'media-too-large':'preview.tooLarge','preview-source-too-large':'preview.tooLarge',
              'preview-unsupported':'preview.cannotRender'};
 const key=known[error&&error.code];
 return key?t(key):(error&&error.message)||t('preview.cannotRender');
}
// PDF is rendered in-page with pdf.js. The plugin path is not usable here: our own
// X-Frame-Options/frame-ancestors headers block the browser's PDF viewer inside a
// same-origin <object>, and relaxing them would weaken clickjacking protection.
const PDF_VENDOR='/assets/vendor/pdfjs/';
// Zoom bounds are relative to the fit scale so a small page still zooms in and a
// poster-sized one still zooms out.
const PDF_ZOOM_HEADROOM=4;
// Pages beyond this distance from the viewport keep their placeholder and are
// released, so a 500-page scan does not hold 500 canvases.
const PDF_RENDER_MARGIN=1;
let pdfModule=null,pdfModulePromise=null;
async function pdfLibrary(){
 if(pdfModule)return pdfModule;
 if(!pdfModulePromise)pdfModulePromise=import(PDF_VENDOR+'pdf.mjs').then(module=>{
  module.GlobalWorkerOptions.workerSrc=PDF_VENDOR+'pdf.worker.mjs';
  pdfModule=module;
  return module;
 }).catch(error=>{pdfModulePromise=null;throw error});
 return pdfModulePromise;
}
let pdfSession=null,pdfToken=0;
// A slide deck in fullscreen behaves like a presentation: one whole slide fills the
// display and the arrows step between them, rather than a continuous scroll.
function presenting(){
 return viewerFullscreenActive()&&!!pdfSession?.landscape;
}
function releasePdf(){
 pdfToken++;
 const session=pdfSession;
 pdfSession=null;
 if(session){
  session.observer?.disconnect();
  for(const page of session.pages||[])page.render?.cancel?.();
  session.task?.cancel?.();
  session.document?.cleanup?.();
  session.document?.destroy?.();
 }
}
async function loadPdfPreview(x,host,sourceUrl){
 const token=++pdfToken,generation=sessionGeneration;
 releasePdf();
 pdfToken=token;
 host.innerHTML=`<p class="viewer-text-status muted">${esc(t('preview.loadingText'))}</p>`;
 let library;
 try{library=await pdfLibrary()}
 catch{
  if(token!==pdfToken)return;
  host.innerHTML=`<p class="viewer-text-status error">${esc(t('preview.pdfUnavailable'))}</p>`;
  return;
 }
 if(token!==pdfToken||generation!==sessionGeneration)return;
 let document_,task;
 try{
  task=library.getDocument({url:sourceUrl||previewUrl(x),cMapUrl:PDF_VENDOR+'cmaps/',cMapPacked:true,
                            standardFontDataUrl:PDF_VENDOR+'standard_fonts/',
                            withCredentials:true,isEvalSupported:false});
  document_=await task.promise;
 }catch(error){
  if(token!==pdfToken)return;
  const message=error&&error.name==='PasswordException'?t('preview.pdfLocked'):t('preview.pdfFailed');
  host.innerHTML=`<p class="viewer-text-status error">${esc(message)}</p>`;
  return;
 }
 if(token!==pdfToken||generation!==sessionGeneration){document_.destroy?.();return}
 host.innerHTML='<div class="viewer-pdf"><div class="pdf-pages" id="pdfPages" tabindex="0"></div>'+
  '<div class="pdf-bar">'+
  `<span class="pdf-count" id="pdfCount"></span>`+
  '<button class="icon-button pdf-zoom" data-pdf-zoom="out" data-tip-key="viewer.zoomOut">'+
  '<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-zoom-out"/></svg></button>'+
  '<button class="icon-button pdf-zoom" data-pdf-zoom="fit" data-tip-key="viewer.zoomFit">'+
  '<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-zoom-fit"/></svg></button>'+
  '<button class="icon-button pdf-zoom" data-pdf-zoom="in" data-tip-key="viewer.zoomIn">'+
  '<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-zoom-in"/></svg></button>'+
  '<button class="icon-button pdf-fullscreen" data-tip-key="viewer.fullscreen">'+
  '<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-expand"/></svg></button></div></div>';
 const scroller=$('#pdfPages');
 pdfSession={task,document:document_,entry:x,zoom:'fit',fitted:1,host,scroller,pages:[],
             observer:null,landscape:false};
 await layoutPdfPages();
 bindPdfControls(host);
 applyTips(host);
}
// Every page gets a placeholder sized from its own viewport, so the scrollbar is
// correct before a single page has been rasterised.
async function layoutPdfPages(){
 const session=pdfSession;
 if(!session?.document)return;
 const token=pdfToken;
 const {document:document_,scroller}=session;
 const room=scroller.clientWidth-28||760;
 const first=await document_.getPage(1);
 if(token!==pdfToken||session!==pdfSession)return;
 const base=first.getViewport({scale:1});
 const frameHeight=scroller.clientHeight-28||900;
 const landscape=base.width>base.height;
 session.landscape=landscape;
 // Presentation mode shows one whole slide at a time, so it fits both axes. Normal
 // reading lets a landscape page use the full width and scroll.
 session.fitted=(landscape&&!presenting())
  ?room/base.width
  :Math.min(room/base.width,frameHeight/base.height);
 const scale=session.zoom==='fit'?session.fitted:session.zoom;
 session.observer?.disconnect();
 session.pages=[];
 const fragment=document.createDocumentFragment();
 for(let number=1;number<=document_.numPages;number++){
  const holder=document.createElement('div');
  holder.className='pdf-page';
  holder.dataset.pdfPage=String(number);
  // The first page's ratio is a good enough estimate until the page itself loads.
  holder.style.width=Math.round(base.width*scale)+'px';
  holder.style.height=Math.round(base.height*scale)+'px';
  fragment.append(holder);
  session.pages.push({number,holder,rendered:false,render:null,scale:0});
 }
 scroller.replaceChildren(fragment);
 // Snap scrolling is what makes a wheel flick or a swipe land on one whole slide.
 scroller.classList.toggle('pdf-presenting',presenting());
 if(typeof IntersectionObserver==='function'){
  const observer=new IntersectionObserver(entries=>{
   for(const entry of entries){
    const number=Number(entry.target.dataset.pdfPage);
    const page=session.pages[number-1];
    if(!page)continue;
    if(entry.isIntersecting)drawPdfPage(page);
   }
   reportPdfPosition();
  },{root:scroller,rootMargin:`${Math.round(frameHeight*PDF_RENDER_MARGIN)}px 0px`});
  for(const page of session.pages)observer.observe(page.holder);
  session.observer=observer;
 }else{
  // Older WebViews still get lazy PDF rendering through the scroll position.
  const renderNearby=()=>{
   const margin=frameHeight*PDF_RENDER_MARGIN,top=scroller.scrollTop-margin,bottom=scroller.scrollTop+scroller.clientHeight+margin;
   for(const page of session.pages){const pageTop=page.holder.offsetTop,pageBottom=pageTop+page.holder.offsetHeight;if(pageBottom>=top&&pageTop<=bottom)drawPdfPage(page)}
   reportPdfPosition();
  };
  scroller.addEventListener('scroll',renderNearby,{passive:true});session.observer={disconnect:()=>scroller.removeEventListener('scroll',renderNearby)};renderNearby();
 }
 reportPdfPosition();
}
function bindPdfControls(host){
 for(const button of host.querySelectorAll('.pdf-zoom'))
  button.onclick=()=>zoomPdf(button.dataset.pdfZoom);
 const expand=host.querySelector('.pdf-fullscreen');
 if(expand)expand.onclick=()=>toggleViewerFullscreen();
 const scroller=host.querySelector('.pdf-pages');
 if(scroller)scroller.addEventListener('scroll',()=>{
  clearTimeout(pdfSession?.positionTimer);
  if(pdfSession)pdfSession.positionTimer=setTimeout(reportPdfPosition,90);
 });
}
// Which page fills the viewport right now, and how to move to a neighbour.
function currentPdfPage(){
 const session=pdfSession;
 if(!session?.document)return 1;
 const {scroller}=session;
 const middle=scroller.scrollTop+scroller.clientHeight/2;
 let current=1;
 for(const page of session.pages){
  if(page.holder.offsetTop<=middle)current=page.number;
  else break;
 }
 return current;
}
function stepPdfSlide(delta){
 const session=pdfSession;
 if(!session?.document)return false;
 const next=session.pages[currentPdfPage()-1+delta];
 if(!next)return false;
 next.holder.scrollIntoView({block:'start',behavior:'smooth'});
 return true;
}
// The label follows the page nearest the middle of the scroller.
function reportPdfPosition(){
 const session=pdfSession;
 const label=$('#pdfCount');
 if(!session?.document||!label)return;
 label.textContent=t('viewer.position',currentPdfPage(),session.document.numPages);
}
function zoomPdf(mode){
 const session=pdfSession;
 if(!session?.document)return;
 if(mode==='fit')session.zoom='fit';
 else{
  const fitted=session.fitted||1;
  const upper=Math.min(PDF_ZOOM_HEADROOM*Math.max(fitted,1),12);
  const lower=Math.max(0.1,Math.min(fitted,1)*0.25);
  const current=typeof session.zoom==='number'?session.zoom:fitted;
  session.zoom=Math.min(upper,Math.max(lower,current*(mode==='in'?1.25:0.8)));
 }
 // Hold the reading position across a zoom change.
 const {scroller}=session;
 const anchor=scroller.scrollHeight?scroller.scrollTop/scroller.scrollHeight:0;
 layoutPdfPages().then(()=>{
  if(pdfSession===session)scroller.scrollTop=anchor*scroller.scrollHeight;
 });
}
// One canvas plus a selectable text layer per page, drawn only when in view.
async function drawPdfPage(entry){
 const session=pdfSession;
 if(!session?.document||entry.rendered)return;
 const token=pdfToken;
 const scale=session.zoom==='fit'?session.fitted:session.zoom;
 if(entry.scale===scale)return;
 entry.rendered=true;
 let page;
 try{page=await session.document.getPage(entry.number)}
 catch{entry.rendered=false;return}
 if(token!==pdfToken||session!==pdfSession)return;
 const ratio=Math.min(window.devicePixelRatio||1,2);
 const viewport=page.getViewport({scale});
 entry.holder.style.width=Math.round(viewport.width)+'px';
 entry.holder.style.height=Math.round(viewport.height)+'px';
 const canvas=document.createElement('canvas');
 canvas.className='pdf-canvas';
 canvas.width=Math.floor(viewport.width*ratio);
 canvas.height=Math.floor(viewport.height*ratio);
 canvas.style.width=Math.round(viewport.width)+'px';
 canvas.style.height=Math.round(viewport.height)+'px';
 canvas.setAttribute('role','img');
 canvas.setAttribute('aria-label',t('preview.pdfPage',entry.number,session.document.numPages));
 const task=page.render({canvasContext:canvas.getContext('2d',{alpha:false}),
                         viewport:page.getViewport({scale:scale*ratio})});
 entry.render=task;
 try{await task.promise}
 catch(error){
  entry.rendered=false;
  if(error?.name!=='RenderingCancelledException')return;
  return;
 }
 if(token!==pdfToken||session!==pdfSession)return;
 entry.holder.replaceChildren(canvas);
 entry.scale=scale;
 // The text layer is what makes a converted document selectable and searchable.
 try{
  const library=await pdfLibrary();
  if(token!==pdfToken||session!==pdfSession)return;
  const layer=document.createElement('div');
  layer.className='textLayer';
  const text=new library.TextLayer({textContentSource:page.streamTextContent(),
                                    container:layer,viewport});
  await text.render();
  if(token!==pdfToken||session!==pdfSession)return;
  layer.style.setProperty('--total-scale-factor',String(scale));
  entry.holder.append(layer);
 }catch{/* selection is a bonus; the rendered page still stands on its own */}
}
async function stepViewer(delta){
 // While presenting, the arrows advance the slide rather than leaving the deck.
 if(presenting()&&stepPdfSlide(delta))return;
 const {rows,index}=viewerNeighbours();
 const next=rows[index+delta];
 if(!next)return;
 if(next.encrypted_vault_item){await ShNASVault.openVaultListItem(next);return}
 if(viewerMember)viewerMember=next;
 viewerPath=next.path;
 renderViewer();
}
// A file taken out of an archive, shown in the same viewer. Closing it returns to
// the listing it came from rather than to the folder.
let viewerMember=null,viewerReturn=null,viewerReturnFocus=null;
function focusIfVisible(node){
 if(!node||!node.isConnected||node.hidden||node.getAttribute('aria-hidden')==='true')return false;
 const style=getComputedStyle(node);if(style.display==='none'||style.visibility==='hidden')return false;
 try{node.focus({preventScroll:true});return document.activeElement===node}catch{return false}
}
function focusableIn(root){
 return [...root.querySelectorAll('button:not([disabled]),[href],input:not([disabled]),select:not([disabled]),textarea:not([disabled]),[tabindex]:not([tabindex="-1"])')].filter(node=>{const style=getComputedStyle(node);return !node.hidden&&style.display!=='none'&&style.visibility!=='hidden'})
}
function trapFocus(root,event){
 if(event.key!=='Tab')return;
 const nodes=focusableIn(root);if(!nodes.length){event.preventDefault();return}
 const current=document.activeElement,index=nodes.indexOf(current);
 if(event.shiftKey?(index<=0||current===root):(index===nodes.length-1||!root.contains(current))){event.preventDefault();focusIfVisible(event.shiftKey?nodes[nodes.length-1]:nodes[0])}
}
function openArchiveMember(entry){
 viewerMember=entry;
 viewerReturn={container:archiveState?.container,inner:archiveState?.inner||''};
 viewerPath=entry.path;viewerTab='preview';
 renderViewer();
 $('#viewerClose').focus({preventScroll:true});
}
function setViewerScrollLock(locked){
 // One owner for the page scroll lock. It used to be set in openViewer and
 // cleared in closeViewer, but closeViewer returns early when an archive
 // member hands control back to its parent listing, and a later leak of that
 // path left body.viewer-open behind with overflow:hidden still applied --
 // the page then refused to scroll until reload.
 const open=locked&&!document.getElementById('viewer')?.classList.contains('hidden');
 document.body.classList.toggle('viewer-open',!!open);
 if(!open)document.body.classList.remove('viewer-maximised');
}
function openViewer(x,initialTab='preview',mediaContext=null){
 mediaGalleryViewer=mediaContext;
 if($('#viewer').classList.contains('hidden')){
  window.ShNASBrowsePosition?.capture(x);
  const active=document.activeElement;
  viewerReturnFocus=active&&active!==document.body&&!$('#viewer').contains(active)?active:null;
 }
 viewerMember=null;viewerReturn=null;
 if(x?.encrypted_vault_item)vaultViewerEntry=x;
 else vaultViewerEntry=null;
 if(archiveState?.container?.path!==x.path)archiveState=null;
 viewerPath=x.path;viewerTab=initialTab;viewerListKey=viewerListing();
 $('#viewer').classList.remove('hidden');
 setViewerScrollLock(true);
 showViewerChrome();
 renderViewer();
 prefetchNeighbours();
 $('#viewerClose').focus({preventScroll:true});
}
function showViewerChrome(){
 window.ShNASMediaFocus?.activity();
 const viewer=$('#viewer');
 if(!viewer)return;
 viewer.classList.remove('viewer-chrome-hidden');
 viewer.classList.add('viewer-chrome-on');
 // Handing the timer back to the player keeps a single owner of the idle state,
 // so the header cannot linger after the control bar has gone.
 if(viewerPlayer)viewerPlayer.showChrome();
 else if(viewerChromeTimer){clearTimeout(viewerChromeTimer);viewerChromeTimer=0}
}
let viewerChromeTimer=0;
// A phone has no hover, so the chrome is a deliberate state: a tap in the middle
// brings it in and the next tap, or a short idle while playing, takes it away.
function toggleViewerChrome(){
 const viewer=$('#viewer');
 if(!viewer)return;
 if(viewer.classList.contains('viewer-chrome-on')){
  viewer.classList.remove('viewer-chrome-on');
  viewer.classList.add('viewer-chrome-hidden');
  viewerPlayer?.hideChrome();
 }else showViewerChrome();
}
const viewerListing=()=>[sessionGeneration,scope,path].join('\u0000');
const viewerOpen=()=>!$('#viewer').classList.contains('hidden');
// The file on screen that actions apply to. A file inside an archive has none of its own.
function viewerFile(){
 if(!viewerOpen()||!viewerPath||viewerMember)return null;
 const {rows,index}=viewerNeighbours();
 const entry=vaultViewerEntry?.path===viewerPath?vaultViewerEntry:rows[index]||items.find(item=>item.path===viewerPath);
 return entry&&!entry.encrypted_vault_archive_member?entry:null;
}
function openViewerActions(anchor){const entry=viewerFile();if(entry){showViewerChrome();actions(entry,anchor)}}
async function deleteViewerFile(){
 const entry=viewerFile();if(!entry||scopeAccess()==='read')return;
 if(entry.encrypted_vault_item)await ShNASVault.deleteVaultItem(vaultMeta?.items?.find(item=>item.id===entry.vault_item_id));
 else await deleteFileEntry(entry);
}
window.ShNASViewerActions={open:openViewerActions,remove:deleteViewerFile,file:viewerFile,writable:()=>scopeAccess()!=='read'};
// When the file on screen goes away the viewer moves on to its neighbour instead of closing.
function viewerFollow(gonePath){
 if(!viewerOpen()||viewerMember||viewerPath!==gonePath)return()=>{};
 const {rows,index}=viewerNeighbours(),next=index<0?null:rows[index+1]||rows[index-1];
 return()=>{
  if(!viewerOpen()||viewerPath!==gonePath)return;
  if(!next){closeViewer();return}
  if(next.encrypted_vault_item){void ShNASVault.openVaultListItem(next);return}
  viewerTab='preview';viewerPath=next.path;renderViewer();
 };
}
function closeViewer(){
 closeRowMenu(false);
 const closingPath=viewerPath;
 mediaGalleryViewer=null;
 window.ShNASMediaFocus?.reset();
 releaseViewerImage();
 vaultViewerOpenSequence++;viewerCommentsToken++;
 // Resume deferred thumbnail jobs after the synchronous close/lock has settled.
 Promise.resolve().then(()=>{if(vaultKey&&!vaultPlaybackBusy()){vaultThumbnailSession?.pump();window.ShNASVault?.startVaultUploadThumbnailDrain()}});
 // A member returns to the archive listing it was opened from; only then does the
 // second close leave the viewer entirely.
 if(viewerMember&&viewerReturn?.container){
  const back=viewerReturn;
  viewerMember=null;viewerReturn=null;
  releasePdf();
  releaseViewerPlayer();
  viewerPath=back.container.path;
  loadArchiveListing(back.container,$('#viewerBody'),back.inner);
  $('#viewerTitle').textContent=back.container.name;
  for(const button of $$('.viewer-tab'))
   button.setAttribute('aria-selected',String(button.dataset.viewerTab==='preview'));
  viewerTab='preview';
  $('#viewerPrev').disabled=true;$('#viewerNext').disabled=true;
  $('#viewerPrev').classList.add('hidden');$('#viewerNext').classList.add('hidden');
  $('#viewerCount').textContent='';
  focusIfVisible($('#viewerClose'));
  return;
 }
 viewerMember=null;viewerReturn=null;
 releasePdf();
 releaseHwpPreview();
 window.ShNASVault?.releaseVaultPptx();
 releaseViewerPlayer();
 if(document.fullscreenElement&&document.exitFullscreen)document.exitFullscreen().catch(()=>{});
 else if(document.webkitFullscreenElement&&document.webkitExitFullscreen)document.webkitExitFullscreen();
 document.body.classList.remove('viewer-maximised');
 $('#viewer').classList.add('hidden');
 $('#viewer').classList.remove('viewer-details','viewer-player-active','viewer-chrome-on','viewer-chrome-hidden','viewer-edge-left-on','viewer-edge-right-on');
 setViewerScrollLock(false);
 $('#viewerTitle').textContent='';$('#viewerBody').replaceChildren();
 $('#viewerBody').style.backgroundImage='';
 $('#viewerPrev').classList.remove('hidden');$('#viewerNext').classList.remove('hidden');
 viewerCache.clear();
 archiveLevelRows=[];
 const secureItemId=vaultViewerEntry?.vault_item_id||vaultItemIdFromPath(viewerPath),stream=vaultViewerStreams.get(secureItemId),secureViewer=vaultViewerUrls.get(secureItemId);
 if(stream){window.ShNASVault?.stopVaultViewerStream(stream);vaultViewerStreams.delete(secureItemId)}
 if(secureViewer){window.ShNASVault?.releaseVaultViewerUrl(secureViewer);vaultViewerUrls.delete(secureItemId)}
 vaultViewerEntry=null;
 viewerPath='';
 const restore=viewerReturnFocus;viewerReturnFocus=null;
 window.ShNASBrowsePosition?.restore(closingPath,restore);
 if(viewerListStale){viewerListStale=false;if(viewerListKey===viewerListing()&&currentPage==='files')void loadFiles()}
}
function showDetails(x){
 if(viewerOpen()&&viewerPath===x.path){viewerTab='details';showViewerChrome();renderViewer();return}
 if(!x.directory&&inlineViewable(x)){openViewer(x,'details');return}
 modal(`<h2 id="modalTitle">${esc(x.name)}</h2>${viewerDetails(x)}`);
}
// Real fullscreen, so a slide deck or a scan fills the display. The API is only
// available from a user gesture, and Safari on iPhone may refuse it, so a failure
// falls back to a maximised in-page layout instead of showing an error.
function viewerFullscreenActive(){
 return !!(document.fullscreenElement||document.webkitFullscreenElement)||document.body.classList.contains('viewer-maximised');
}
async function toggleViewerFullscreen(){
 const shell=$('#viewer');
 if(!shell)return;
 if(viewerFullscreenActive()){
  if(document.fullscreenElement&&document.exitFullscreen)await document.exitFullscreen().catch(()=>{});
  else if(document.webkitFullscreenElement&&document.webkitExitFullscreen)document.webkitExitFullscreen();
  document.body.classList.remove('viewer-maximised');
 }else{
  const request=shell.requestFullscreen||shell.webkitRequestFullscreen;
  try{
   if(!request)throw Error('fullscreen-unavailable');
   try{await request.call(shell,{navigationUI:'hide'})}
   catch{await request.call(shell)}
  }catch{document.body.classList.add('viewer-maximised')}
 }
 syncFullscreenIcons();
}
function syncFullscreenIcons(){
 const active=viewerFullscreenActive();
 const viewer=$('#viewer');
 if(viewer)viewer.classList.toggle('viewer-fullscreen-active',active);
 viewerPlayer?.syncFullscreen();
 for(const button of $$('.pdf-fullscreen,#viewerFullscreen')){
  setIcon(button,active?'i-collapse':'i-expand');
  setTip(button,active?'viewer.exitFullscreen':'viewer.fullscreen');
  button.setAttribute('aria-pressed',String(active));
 }
 // A fullscreen change alters the available room, so the pages need remeasuring.
 if(pdfSession?.document)layoutPdfPages();
 // Either direction changes what is on screen, so the chrome announces itself and
 // then retires on the usual timer instead of leaving the user hunting for a way out.
 showViewerChrome();
}
document.addEventListener('fullscreenchange',syncFullscreenIcons);
document.addEventListener('webkitfullscreenchange',syncFullscreenIcons);
function bindViewer(){
 if(!$('#viewer'))return;
 const tabs=$('.viewer-tabs');if(tabs&&!tabs.querySelector('[data-viewer-tab="comments"]')){const button=document.createElement('button');button.className='viewer-tab';button.type='button';button.dataset.viewerTab='comments';button.setAttribute('role','tab');button.setAttribute('aria-selected','false');button.dataset.i18n='viewer.comments';button.textContent=t('viewer.comments');tabs.append(button)}
 const viewer=$('#viewer');
 $('#viewerClose').onclick=closeViewer;
 $('#viewerActions').onclick=event=>openViewerActions(event.currentTarget);
 $('#viewerPrev').onclick=()=>stepViewer(-1);
 $('#viewerNext').onclick=()=>stepViewer(1);
 $('#viewerFullscreen').onclick=toggleViewerFullscreen;
 $('#viewerEdit').onclick=()=>{
  const x=viewerMember||items.find(item=>item.path===viewerPath);
  if(x)openOffice(x);
 };
$('#viewerDownload').onclick=()=>{
  if(viewerMember){location.href=previewUrl(viewerMember,'download');return}
  if(vaultViewerEntry?.encrypted_vault_archive_member){const stored=vaultViewerUrls.get(vaultViewerEntry.vault_item_id);if(stored){const link=document.createElement('a');link.href=stored.url;link.download=vaultViewerEntry.name.split(/[\\/]/).pop()||'secure-file';document.body.append(link);link.click();link.remove()}return}
  const x=(mediaGalleryViewerCurrent()?mediaGalleryViewer.rows:items).find(item=>item.path===viewerPath);
  if(x?.encrypted_vault_item){
   const item=vaultMeta?.items?.find(value=>value.id===x.vault_item_id);
   if(item)ShNASVault.downloadVaultItem(item);
   return;
  }
  if(x)location.href=previewUrl(x,'download');
 };
 for(const button of $$('.viewer-tab'))button.onclick=()=>{viewerTab=button.dataset.viewerTab;showViewerChrome();renderViewer()};
 // Hover zones, not an always-visible arrow pair: nothing overlaps the picture
 // until the pointer actually reaches the left or right margin of the stage.
 const shell=viewer.querySelector('.viewer-shell');
 if(shell&&!shell.querySelector('.viewer-edge')){
  for(const side of ['left','right']){
   const zone=document.createElement('div');
   zone.className='viewer-edge viewer-edge-'+side;
   zone.setAttribute('aria-hidden','true');
   zone.addEventListener('pointerenter',event=>{
    if(event.pointerType==='touch')return;
    viewer.classList.add('viewer-edge-'+side+'-on');
   });
   zone.addEventListener('pointerleave',()=>viewer.classList.remove('viewer-edge-'+side+'-on'));
   // The zone sits above the stage, so a click inside it must still step, otherwise
   // the margin would become a dead strip.
   zone.addEventListener('click',event=>{
    if(event.target!==zone)return;
    const button=$(side==='left'?'#viewerPrev':'#viewerNext');
    if(button&&!button.disabled&&!button.classList.contains('hidden'))stepViewer(side==='left'?-1:1);
   });
   const nav=$(side==='left'?'#viewerPrev':'#viewerNext');
   shell.insertBefore(zone,nav);
  }
 }
 for(const button of ['#viewerPrev','#viewerNext']){
  const nav=$(button);
  if(!nav)continue;
  // Keeping the arrow visible while the pointer is on it prevents the flicker of
  // leaving the zone and entering the button.
  const side=button==='#viewerPrev'?'left':'right';
  nav.addEventListener('pointerenter',()=>viewer.classList.add('viewer-edge-'+side+'-on'));
  nav.addEventListener('pointerleave',()=>viewer.classList.remove('viewer-edge-'+side+'-on'));
 }
 viewer.addEventListener('pointermove',event=>{if(event.pointerType!=='touch')showViewerChrome()},{passive:true});
 viewer.addEventListener('pointerleave',()=>viewer.classList.remove('viewer-edge-left-on','viewer-edge-right-on'));
 viewer.addEventListener('focusin',showViewerChrome);
 viewer.addEventListener('click',event=>{
  if(event.target===viewer){closeViewer();return}
  // With a player on stage the player owns the tap: it decides between showing the
  // chrome, toggling playback and a double-tap seek.
  if((viewerPlayer&&event.target.closest('.sp-player'))||event.target.closest('.siv-viewport'))return;
  // A still image has no player, so the stage itself carries the toggle on touch.
  if(matchMedia('(hover:none)').matches&&event.target.closest('.viewer-media-stage')){toggleViewerChrome();return}
  showViewerChrome();
 });
 viewer.addEventListener('touchstart',event=>{
  if((viewerPlayer&&event.target.closest('.sp-player'))||event.target.closest('.siv-viewport'))return;
  showViewerChrome();
 },{passive:true});
 document.addEventListener('keydown',event=>{
  if($('#viewer').classList.contains('hidden')||event.defaultPrevented||$('#modal')?.open)return;
  // An open menu has the keyboard; Escape closes the menu, not the file behind it.
  if($('#rowMenu')){if(event.key==='Escape'){event.preventDefault();closeRowMenu()}return}
  if(event.key==='Tab'){trapFocus(viewer,event);return}
  const target=event.target;if(target instanceof HTMLInputElement||target instanceof HTMLTextAreaElement||target instanceof HTMLSelectElement||target?.isContentEditable){if(event.key!=='Escape')return}
  if(event.ctrlKey||event.metaKey||event.altKey)return;
  if(event.key===' '&&target?.closest?.('button,[role=button]'))return;
  if(viewerPlayer?.controlsLocked&&event.key!=='Escape')return;
  if(viewerImage?.handleKey(event))return;
  if(event.key==='Escape'){
   if(document.fullscreenElement&&document.exitFullscreen){event.preventDefault();document.exitFullscreen().catch(()=>{});return}
   if(document.webkitFullscreenElement&&document.webkitExitFullscreen){event.preventDefault();document.webkitExitFullscreen();return}
   if(document.body.classList.contains('viewer-maximised')){event.preventDefault();document.body.classList.remove('viewer-maximised');syncFullscreenIcons();return}
   event.preventDefault();closeViewer()
  }
  else if(event.key==='ArrowLeft'){event.preventDefault();if(viewerPlayer){viewerPlayer.nudge(-10);viewerPlayer.showChrome()}else stepViewer(-1)}
  else if(event.key==='ArrowRight'){event.preventDefault();if(viewerPlayer){viewerPlayer.nudge(10);viewerPlayer.showChrome()}else stepViewer(1)}
  // With a player on stage the file-stepping shortcut moves to the bracket keys, so
  // scrubbing and browsing never compete for the same arrow.
  else if(event.key==='['||event.key==='PageUp'&&viewerPlayer){event.preventDefault();stepViewer(-1)}
  else if(event.key===']'||event.key==='PageDown'&&viewerPlayer){event.preventDefault();stepViewer(1)}
  else if(event.key==='>'&&viewerPlayer){event.preventDefault();viewerPlayer.cycleRate(1)}
  else if(event.key==='<'&&viewerPlayer){event.preventDefault();viewerPlayer.cycleRate(-1)}
  else if(event.key.toLowerCase()==='k'&&viewerPlayer){event.preventDefault();viewerPlayer.toggle();viewerPlayer.showChrome()}
  else if(event.key.toLowerCase()==='m'&&viewerPlayer){event.preventDefault();viewerPlayer.media.muted=!viewerPlayer.media.muted;viewerPlayer.showChrome()}
  else if(event.key==='j'&&viewerPlayer){event.preventDefault();viewerPlayer.nudge(-10)}
  else if(event.key==='l'&&viewerPlayer){event.preventDefault();viewerPlayer.nudge(10)}
  else if(event.key===' '||event.key==='PageDown'){if(viewerPlayer){event.preventDefault();viewerPlayer.toggle();viewerPlayer.showChrome()}else if(pdfSession?.document){event.preventDefault();stepPdfSlide(1)}}
  else if(event.key==='PageUp'){if(pdfSession?.document){event.preventDefault();stepPdfSlide(-1)}}
  else if(event.key==='Delete'){event.preventDefault();void deleteViewerFile()}
  else if(event.key.toLowerCase()==='f'){event.preventDefault();toggleViewerFullscreen()}
  else if(event.key.toLowerCase()==='i'){event.preventDefault();viewerTab=viewerTab==='details'?'preview':'details';renderViewer()}
 });
}
bindViewer();
let modalReturnFocus=null;
function modal(html){
 const dialog=$('#modal');
 if(!dialog.open){const active=document.activeElement;modalReturnFocus=active&&active!==document.body&&!dialog.contains(active)?active:null}
 $('#modalBody').style.minHeight='';$('#modalBody').innerHTML=html;
 if(!dialog.open)dialog.showModal();
 window.ShNASUX?.enter(dialog,'dialog');
 if(window.ShNASUX)window.ShNASUX.focusDialog(dialog,$('#modalBody'));
 else queueMicrotask(()=>{if(!dialog.open)return;const body=$('#modalBody');const first=body.querySelector('[autofocus]:not([disabled])')||body.querySelector('input:not([disabled]):not([type="hidden"]),select:not([disabled]),textarea:not([disabled]),button:not([disabled])')||$('#closeModal');focusIfVisible(first)})
}
const modalDialog=$('#modal');
modalDialog?.addEventListener('keydown',event=>{if(event.key==='Tab')trapFocus(modalDialog,event)});
modalDialog?.addEventListener('close',()=>{if(modalDialog.open)return;
 // Secrets are wiped the moment it closes; it keeps its size while it goes.
 const body=$('#modalBody');body.style.minHeight=body.offsetHeight+'px';setTimeout(()=>{body.style.minHeight=''},200);
 const restore=modalReturnFocus;modalReturnFocus=null;queueMicrotask(()=>{if(!modalDialog.open&&modalReturnFocus===null)focusIfVisible(restore)})});
let draggedPaths=[],draggedVaultPaths=[],vaultDragRenderPending=false,vaultDragBrowsePath="";
// Internal drag and drop: move rows into a folder row, or up via the breadcrumb.
function bindRowDrag(row,entry){
 row.addEventListener('dragstart',event=>{
  if(scopeAccess()==='read'){event.preventDefault();return}
  draggedPaths=selected.has(entry.path)?[...selected]:[entry.path];
  event.dataTransfer.effectAllowed='move';
  event.dataTransfer.setData('application/x-shnas-paths',JSON.stringify(draggedPaths));
  event.dataTransfer.setData('text/plain',entry.name);
  row.classList.add('dragging');
 });
 row.addEventListener('dragend',()=>{row.classList.remove('dragging');clearDropTargets();draggedPaths=[]});
 if(!entry.directory)return;
 row.addEventListener('dragover',event=>{
  if(!isInternalDrag(event)||!canDropInto(entry.path))return;
  event.preventDefault();event.stopPropagation();
  event.dataTransfer.dropEffect='move';
  row.classList.add('drop-target');
 });
 row.addEventListener('dragleave',()=>row.classList.remove('drop-target'));
 row.addEventListener('drop',event=>{
  if(!isInternalDrag(event)||!canDropInto(entry.path))return;
  event.preventDefault();event.stopPropagation();
  row.classList.remove('drop-target');
  moveDragged(entry.path);
 });
}
function isInternalDrag(event){
 return [...(event.dataTransfer?.types||[])].includes('application/x-shnas-paths');
}
function isVaultInternalDrag(event){
 return draggedVaultPaths.length>0||[...(event.dataTransfer?.types||[])].includes('application/x-shnas-vault-entries');
}
// Pick a destination from the folder tree instead of typing a path by hand.
function folderPicker(mode,paths){
 if(!paths.length)return;
 let current='',browseSequence=0,browseAbort=null;const generation=sessionGeneration,owner=me?.id,requestedScope=scope;
 const blocked=destination=>paths.some(p=>p===destination||destination.startsWith(p+'/'));
 const endpoint=mode==='copy'?'/api/v2/files/copy':'/api/v2/files/move';
 modal(`<h2 id="modalTitle">${esc(t(mode==='copy'?'picker.copyTitle':'picker.moveTitle'))}</h2>`
  +`<p class="muted">${esc(t('picker.subtitle',paths.length))}</p>`
  +`<nav id="pickerCrumbs" class="picker-crumbs" aria-label="${esc(t('picker.breadcrumb'))}"></nav>`
  +`<div id="pickerList" class="picker-list" role="listbox" aria-label="${esc(t('picker.folders'))}"></div>`
  +`<p id="pickerStatus" class="muted" role="status"></p>`
  +`<div class="modal-actions"><button id="pickerConfirm" class="lime">${esc(t('picker.confirm'))}</button></div>`);
 const listNode=$('#pickerList'),statusNode=$('#pickerStatus');const alive=()=>generation===sessionGeneration&&owner===me?.id&&scope===requestedScope&&$('#modal').open&&$('#pickerList')===listNode;$('#modal').addEventListener('close',()=>{browseSequence++;browseAbort?.abort();},{once:true});
 const rootLabel=()=>{const folder=teamFolders.find(f=>'team:'+f.id===scope);return folder?folder.name:scopeName(scope)};
 const drawCrumbs=()=>{
  const parts=current?current.split('/'):[];
  const trail=[{label:rootLabel(),target:''}]
   .concat(parts.map((part,i)=>({label:part,target:parts.slice(0,i+1).join('/')})));
  $('#pickerCrumbs').innerHTML=trail.map((crumb,i)=>
   `${i?'<span aria-hidden="true">/</span>':''}<button type="button" data-crumb="${esc(crumb.target)}">${esc(crumb.label)}</button>`).join('');
  for(const button of $$('#pickerCrumbs button'))button.onclick=()=>browse(button.dataset.crumb);
 };
 const browse=async next=>{
  if(!alive())return;const sequence=++browseSequence;browseAbort?.abort();const controller=browseAbort=new AbortController();current=next;drawCrumbs();
  statusNode.textContent=t('picker.loading');
  try{
   // Paged listings return folders first, so stop at the first file instead of
   // asking the server to count every entry of every child folder.
   const folders=[];let cursor='';
   do{
    const d=await json(`/api/v2/files/list?scope=${encodeURIComponent(requestedScope)}&path=${encodeURIComponent(next)}&paged=1&limit=500&sort=name&ascending=1${cursor?'&cursor='+encodeURIComponent(cursor):''}`,{signal:controller.signal,sessionGeneration:generation});if(!alive()||sequence!==browseSequence)return;
    const items=d.items||[];for(const item of items)if(item.directory)folders.push(item);
    cursor=items.length&&items[items.length-1].directory?String(d.next_cursor||''):'';
   }while(cursor);
   listNode.innerHTML=folders.length?folders.map(folder=>
    `<button type="button" class="picker-row" data-open="${esc(folder.path)}" ${blocked(folder.path)?'disabled':''}>`
    +`<span class="type folder" aria-hidden="true">${fileIconSvg('folder')}</span><b>${esc(folder.name)}</b></button>`).join(''):'';
   statusNode.textContent=folders.length?t('picker.here',rootLabel(),current):t('picker.empty');
   for(const button of $$('#pickerList [data-open]'))button.onclick=()=>browse(button.dataset.open);
  }catch(e){if(!alive()||sequence!==browseSequence||e.name==='AbortError')return;listNode.replaceChildren();statusNode.textContent=e.message}
 };
 $('#pickerConfirm').onclick=async()=>{
  if(!alive())return;
  if(!me.guest){const target=current;try{await loadUIFeature('actions');if(!alive())return;$('#modal').close();return await window.ShNASFileActions.transferFiles(mode,paths,target);}catch(error){if(generation===sessionGeneration)toast(error.message,true);}return;}
  if(blocked(current)){toast(t('error.invalid-destination'),true);return}
  const failed=[];
  for(const path of paths){
   try{if(me?.guest&&mode==='copy')throw Error(t('guest.folderForbidden'));const password=await guestFilePasswordFor(path);if(me?.guest&&!password)return;await post(endpoint,guestFileMutationBody({scope,path,destination:current},password),{headers:guestFileRequestHeaders(password)})}catch(e){failed.push(`${path}: ${e.message}`)}
  }
  $('#modal').close();
  toast(failed.length?failed.join(' / '):t('toast.done'),!!failed.length);
  loadFiles();loadQuota();
 };
 browse('');
}
function canDropInto(destination){
 if(!draggedPaths.length)return false;
 // Refuse a folder dropped onto itself or into its own subtree.
 return !draggedPaths.some(path=>path===destination||destination.startsWith(path+'/'));
}
function clearDropTargets(){
 for(const node of $$('.drop-target'))node.classList.remove('drop-target');
}
async function moveDragged(destination){
 const paths=[...draggedPaths];
 draggedPaths=[];
 if(!paths.length)return;
 const generation=sessionGeneration,owner=me?.id,requestedScope=scope;
 if(!me?.guest){try{await loadUIFeature('actions');if(generation===sessionGeneration&&owner===me?.id&&requestedScope===scope)return await window.ShNASFileActions.transferFiles('move',paths,destination);}catch(error){if(generation===sessionGeneration)toast(error.message,true);}return;}
 const failed=[];
 for(const path of paths){
  try{const password=await guestFilePasswordFor(path);if(me?.guest&&!password)return;await post('/api/v2/files/move',guestFileMutationBody({scope,path,destination},password),{headers:guestFileRequestHeaders(password)});}
  catch(error){failed.push(error.message)}
 }
 selected.clear();
 loadFiles();loadQuota();
 if(failed.length)toast(failed[0],true);
 else toast(t('drag.moved',paths.length));
}
function renamedPath(oldPath,name){
 const slash=oldPath.lastIndexOf('/');
 return slash<0?name:oldPath.slice(0,slash+1)+name;
}
function applyLocalRename(entry,name){
 const current=items.find(item=>item.path===entry.path);
 if(!current)return;
 const nextPath=renamedPath(entry.path,name);
 if(selected.delete(entry.path))selected.add(nextPath);
 if(lastPicked===entry.path)lastPicked=nextPath;
 current.path=nextPath;
 current.name=name;
 renderFiles();
}
function applyLocalDelete(entry){
 if(!entry)return;
 if(entry.encrypted_vault_folder){ShNASVault.applyLocalVaultSubfolderDelete(entry,ShNASVault.vaultSubfolderItemIds(entry));return}
 if(entry.encrypted_vault_item){
  const itemId=entry.vault_item_id;
  if(vaultMeta?.items)vaultMeta.items=vaultMeta.items.filter(item=>item.id!==itemId);
  vaultNames.delete(itemId);selected.delete(entry.path);
  items=items.filter(item=>item.vault_item_id!==itemId);
  renderFiles();return;
 }
 const target=String(entry.path||''),directory=!!entry.directory;
 items=items.filter(item=>item.path!==target&&!(directory&&String(item.path||'').startsWith(target+'/')));
 for(const value of [...selected])if(value===target||(directory&&value.startsWith(target+'/')))selected.delete(value);
 if(fileListPaged){
  const removed=1;
  fileListTotal=Math.max(items.length,fileListTotal-removed);
  if(entry.directory)fileListFolders=Math.max(0,fileListFolders-1);
 }
 renderFiles();
}
// In the gallery the rows live there, not in `items`; drawing the list would replace the cards.
const baseApplyLocalDelete=applyLocalDelete;
applyLocalDelete=function(entry){
 if(!entry)return;
 const follow=viewerFollow(entry.path),rows=mediaGalleryViewer?.rows;
 if(gallery&&entry.encrypted_vault_item&&vaultGalleryVirtualState){
  if(vaultMeta?.items)vaultMeta.items=vaultMeta.items.filter(item=>item.id!==entry.vault_item_id);
  vaultNames.delete(entry.vault_item_id);selected.delete(entry.path);items=items.filter(item=>item.path!==entry.path);
  vaultGalleryVirtualState.rows=vaultGalleryVirtualState.rows.filter(item=>item.path!==entry.path);
  if(viewerOpen())viewerListStale=true;else ShNASVault.renderVaultGalleryWindow(vaultGalleryVirtualState,true);
 }else if(gallery&&!entry.encrypted_vault_item&&window.ShNASGallery?.remove(entry.path))selected.delete(entry.path);
 else baseApplyLocalDelete(entry);
 const left=rows?rows.findIndex(item=>item.path===entry.path):-1;if(left>=0)rows.splice(left,1);
 follow();
};
const baseApplyLocalRename=applyLocalRename;
applyLocalRename=function(entry,name){
 const from=entry.path,to=renamedPath(from,name),shown=viewerOpen()&&!viewerMember&&viewerPath===from;
 const inGallery=gallery&&window.ShNASGallery?.rename(from,to,name);
 if(shown)viewerPath=to;
 if(!inGallery){
  baseApplyLocalRename(entry,name);
  const row=mediaGalleryViewer?.rows.find(item=>item.path===from);if(row){row.path=to;row.name=name;delete row.mediaGalleryUrl}
 }
 if(shown)renderViewer();
};
async function deleteFileEntry(x,button=null){
 if(!await confirmAction(t('confirm.trash')))return;
 const password=await guestFilePasswordFor(x.path);if(me?.guest&&!password)return;
 if(button){button.disabled=true;button.lastChild.textContent=t('toast.deleting')}
 try{
  const from=scope,done=await deleteFileWithReceipt(from,x.path,{headers:guestFileRequestHeaders(password)});
  const settled=gallery&&!!window.ShNASGallery?.has(x.path);
  applyLocalDelete(x);closeRowMenu();
  // The message with the undo button already says it.
  if(!done?.trash_id)toast(t('toast.trashed'));
  if(!settled)void loadFiles();void loadQuota();
 }catch(error){if(button){button.disabled=false;button.lastChild.textContent=t('menu.trash')}toast(error.message,true)}
}
async function renameFile(entry,name,headers={}){
 const password=headers['X-SHNAS-Guest-File-Password']||headers['x-shnas-guest-file-password']||'';
 await post('/api/v2/files/rename',guestFileMutationBody({scope,path:entry.path,name},password),{headers});
 // Render the acknowledged mutation before the follow-up list request. This is
 // important for team folders, where another in-flight list can otherwise leave
 // the old row visible until a manual refresh.
 applyLocalRename(entry,name);
}
function closeRowMenu(restoreFocus=true){
 const open=$('#rowMenu');
 if(!open)return;
 const owner=open.dataset.owner&&document.querySelector(`[data-menu-for="${open.dataset.owner}"]`);
 if(window.ShNASUX)window.ShNASUX.leave(open);else open.remove();
 if(owner)owner.setAttribute('aria-expanded','false');
 if(restoreFocus)focusIfVisible(owner);
}
document.addEventListener('click',event=>{
 const menu=$('#rowMenu');
 if(!menu)return;
 if(!menu.contains(event.target)&&!event.target.closest('[data-menu-for]'))closeRowMenu();
});
document.addEventListener('click',event=>{
 if(!me?.guest||!activeActionFile||!$('#rowMenu'))return;
 const button=event.target.closest('#delete,#rename');
 if(!button)return;
 event.preventDefault();event.stopImmediatePropagation();
 const file=activeActionFile;closeRowMenu();
 if(button.id==='rename'){
  promptForm(t('menu.rename'),file.name,async value=>{const password=await guestFilePasswordFor(file.name);if(!password)return;await renameFile(file,value,guestFileRequestHeaders(password))});
  return;
 }
 (async()=>{if(!await confirmAction(t('confirm.trash')))return;const password=await guestFilePasswordFor(file.name);if(!password)return;try{await request(`/api/v2/files/delete?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(file.path)}`,{method:'DELETE',headers:guestFileRequestHeaders(password)});applyLocalDelete(file);toast(t('toast.trashed'));void loadFiles();void loadQuota()}catch(error){toast(error.message,true)}})();
},true);
document.addEventListener('click',event=>{
 if(!me?.guest||!event.target.closest('#deleteSelected'))return;
 event.preventDefault();event.stopImmediatePropagation();const paths=[...selected];if(!paths.length)return;
 (async()=>{if(!await confirmAction(t('confirm.trashMany',paths.length)))return;const failed=[];for(const target of paths){const password=await guestFilePasswordFor(target);if(!password)return;try{await request(`/api/v2/files/delete?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(target)}`,{method:'DELETE',headers:guestFileRequestHeaders(password)});const entry=items.find(item=>item.path===target);if(entry)applyLocalDelete(entry)}catch(error){failed.push(`${target}: ${error.message}`)}}selected.clear();void loadFiles();void loadQuota();toast(failed.length?failed.join(' / '):t('toast.trashedMany'),!!failed.length)})();
},true);
document.addEventListener('keydown',event=>{if(event.key==='Escape')closeRowMenu()});
window.addEventListener('resize',()=>closeRowMenu(false));
document.addEventListener('scroll',event=>{if(event.target?.closest?.('#rowMenu'))return;closeRowMenu(false)},true);
// Row actions open next to the trigger, the way a file manager behaves.
// What each entry looks like and which entries belong together, in the order they are shown.
const MENU_GROUPS=[
 {open:'folder',office:'pencil',download:'download',share:'link',shareNas:'nas',request:'upload',showFolder:'folder'},
 {rename:'pencil',move:'move',copy:'copies',extract:'archive',pdfDocumentTools:'auto'},
 {metadata:'star',tags:'tag',albumAdd:'gallery',versions:'recent',details:'info'},
 {delete:'trash'}
];
function dressMenu(menu){
 const box=menu.querySelector('.row-menu-items');if(!box?.querySelector('#details,#rename'))return;
 // Moving the entry that has the focus would drop it.
 const held=box.contains(document.activeElement)?document.activeElement:null;
 box.querySelectorAll('hr').forEach(line=>line.remove());
 for(const group of MENU_GROUPS){
  const found=Object.keys(group).map(id=>box.querySelector('#'+id)).filter(Boolean);if(!found.length)continue;
  if(box.dataset.started)box.append(document.createElement('hr'));box.dataset.started='1';
  for(const button of found){if(!button.querySelector('svg'))button.insertAdjacentHTML('afterbegin',`<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-${group[button.id]}"/></svg>`);box.append(button)}
 }
 delete box.dataset.started;held?.focus({preventScroll:true});
}
function placeRowMenu(menu,anchor){
 const box=anchor.getBoundingClientRect(),size=menu.getBoundingClientRect();
 const left=Math.min(Math.max(8,box.right-size.width),window.innerWidth-size.width-8);
 const below=box.bottom+6,above=box.top-size.height-6;
 const top=Math.max(8,below+size.height<=window.innerHeight-8?below:above);
 menu.style.left=Math.round(left)+'px';
 menu.style.top=Math.round(top)+'px';
}
function rowMenu(html,anchor){
 closeRowMenu(false);
 const menu=document.createElement('div');
 menu.id='rowMenu';
 menu.className='row-menu';
 menu.setAttribute('role','menu');
 menu.innerHTML=html;dressMenu(menu);
 (document.fullscreenElement||document.webkitFullscreenElement||document.body).append(menu);
 if(anchor){
  const key=String(Date.now())+Math.random().toString(16).slice(2);
  anchor.dataset.menuFor=key;anchor.setAttribute('aria-expanded','true');
  menu.dataset.owner=key;
  placeRowMenu(menu,anchor);
 }
 const menuButtons=[...menu.querySelectorAll('button')];
 menuButtons.forEach(button=>{
  button.setAttribute('role','menuitem');
  if(!button.hasAttribute('tabindex'))button.tabIndex=0;
  const existing=button.onclick;
  button.addEventListener('click',()=>{if(!button.dataset.keepOpen&&button.id!=='delete')closeRowMenu()});
  void existing;
 });
 menu.addEventListener('keydown',event=>{
  if(event.key==='Escape'){event.preventDefault();closeRowMenu();return}
  if(!['ArrowDown','ArrowUp','Home','End'].includes(event.key))return;
  const enabled=[...menu.querySelectorAll('button')].filter(button=>!button.disabled&&!button.hidden);
  if(!enabled.length)return;
  event.preventDefault();const index=enabled.indexOf(document.activeElement);
  const next=event.key==='Home'?0:event.key==='End'?enabled.length-1:(index+(event.key==='ArrowUp'?-1:1)+enabled.length)%enabled.length;
  focusIfVisible(enabled[next]);
 });
 focusIfVisible(menuButtons.find(button=>!button.disabled&&!button.hidden));
 return menu;
}
let activeActionFile=null;
async function renameVaultFolder(...args){return dispatchUI('vault','ShNASVault','renameVaultFolder',args);}
async function deleteVaultFolder(...args){return dispatchUI('vault','ShNASVault','deleteVaultFolder',args);}
function actions(x,anchor){
 activeActionFile=x;
 if(x.encrypted_vault_item){
  const item=vaultMeta?.items?.find(value=>value.id===x.vault_item_id);
  const known=vaultNames.get(item?.id)||{tags:x.tags||[],favorite:!!x.favorite};
  const extract=/\.zip$/i.test(x.name||'')?`<button id="extract">${esc(t('menu.extract'))}</button>`:'';
  rowMenu(`<p class="row-menu-title">${esc(x.name)}</p><div class="row-menu-items"><button id="rename">${esc(t('menu.rename'))}</button><button id="move">${esc(t('menu.move'))}</button><button id="copy">${esc(t('menu.copy'))}</button><button id="details">${esc(t('viewer.details'))}</button><button id="metadata">${esc(t(known.favorite?'menu.favoriteOff':'menu.favoriteOn'))}</button><button id="tags">${esc(t('menu.tags'))}</button><button id="download">${esc(t('menu.download'))}</button>${extract}<button id="delete" class="danger">${esc(t('menu.trash'))}</button></div>`,anchor);
  $('#rename').onclick=()=>promptForm(t('menu.rename'),x.name,value=>ShNASVault.renameVaultItem(x,value));
  $('#move').onclick=()=>ShNASVault.vaultTargetPicker('move',[x]);
  $('#copy').onclick=()=>ShNASVault.vaultTargetPicker('copy',[x]);
  $('#details').onclick=()=>{closeRowMenu();showDetails(x)};
  $('#metadata').onclick=()=>ShNASVault.saveVaultItemLabels(x,known.tags||[],!known.favorite).catch(error=>toast(error.message,true));
  $('#tags').onclick=()=>promptForm(t('prompt.tags'),(known.tags||[]).join(', '),value=>ShNASVault.saveVaultItemLabels(x,value.split(',').map(tag=>tag.trim()).filter(Boolean),!!known.favorite));
  $('#download').onclick=()=>ShNASVault.downloadVaultItem(item);
  if($('#extract'))$('#extract').onclick=()=>ShNASVault.extractVaultArchive(item,x);
  $('#delete').onclick=()=>ShNASVault.deleteVaultItem(item);
  return;
 }
 if(x.encrypted_vault){
  rowMenu(`<p class="row-menu-title">${esc(x.name)}</p><div class="row-menu-items"><button id="rename">${esc(t('menu.rename'))}</button><button id="details">${esc(t('viewer.details'))}</button><button id="delete" class="danger">${esc(t('menu.trash'))}</button></div>`,anchor);
  $('#rename').onclick=()=>promptForm(t('menu.rename'),x.name,async value=>renameVaultFolder(x,value));
  $('#details').onclick=()=>{closeRowMenu();showDetails(x)};
  $('#delete').onclick=()=>deleteVaultFolder(x);
  return;
 }
 if(x.encrypted_vault_folder){
  rowMenu(`<p class="row-menu-title">${esc(x.name)}</p><div class="row-menu-items"><button id="open">${esc(t('action.open'))}</button><button id="move">${esc(t('menu.move'))}</button><button id="details">${esc(t('viewer.details'))}</button><button id="delete" class="danger">${esc(t('menu.trash'))}</button></div>`,anchor);
  $('#open').onclick=()=>{closeRowMenu();path=x.path;syncRoute(true);loadFiles()};
  $('#move').onclick=()=>ShNASVault.vaultTargetPicker('move',[x]);
  $('#details').onclick=()=>{closeRowMenu();showDetails(x)};
  $('#delete').onclick=()=>ShNASVault.deleteVaultSubfolder(x);
  return;
 }
  rowMenu(`<p class="row-menu-title">${esc(x.name)}</p><div class="row-menu-items">${window.ShNASPhotoLibrary.active()?`<button id="showFolder">${esc(t('menu.showFolder'))}</button>${scopeAccess()==='read'?'':`<button id="albumAdd">${esc(t('menu.albumAdd'))}</button>`}`:''}<button id="rename">${esc(t('menu.rename'))}</button><button id="move">${esc(t('menu.move'))}</button><button id="copy">${esc(t('menu.copy'))}</button><button id="details">${esc(t('viewer.details'))}</button>${x.directory?`<button id="download">${esc(t('menu.download'))}</button><button id="request">${esc(t('menu.fileRequest'))}</button>`:`<button id="metadata">${esc(t(x.favorite?'menu.favoriteOff':'menu.favoriteOn'))}</button><button id="tags">${esc(t('menu.tags'))}</button><button id="versions">${esc(t('menu.versions'))}</button><button id="share">${esc(t('menu.share'))}</button><button id="download">${esc(t('menu.download'))}</button>${officeEditable(x)?`<button id="office">${esc(t('menu.edit'))}</button>`:''}${unpackable(x)?`<button id="extract">${esc(t('menu.extract'))}</button>`:''}`}${otherNasShareable(x)?`<button id="shareNas">${esc(t('menu.shareNas'))}</button>`:''}<button id="delete" class="danger">${esc(t('menu.trash'))}</button></div>`,anchor);if($('#shareNas'))$('#shareNas').onclick=()=>{closeRowMenu();void dispatchUI('nas','ShNASOtherNas','shareWith',[x])};if($('#showFolder'))$('#showFolder').onclick=()=>{closeRowMenu();window.ShNASPhotoLibrary.folderOf(x.path)};if($('#albumAdd'))$('#albumAdd').onclick=()=>{closeRowMenu();ShNASPhotoAlbums.addTo([x.path],()=>loadFiles()).catch(error=>toast(error.message,true))};$('#rename').onclick=()=>promptForm(t('menu.rename'),x.name,async v=>{const password=await guestFilePasswordFor(x.path);if(me?.guest&&!password)return;await renameFile(x,v,guestFileRequestHeaders(password))});$('#details').onclick=()=>{closeRowMenu();showDetails(x)};if($('#request'))$('#request').onclick=()=>shareForm(x,true);$('#move').onclick=()=>folderPicker('move',[x.path]);$('#copy').onclick=()=>folderPicker('copy',[x.path]);if($('#metadata'))$('#metadata').onclick=()=>saveMetadata(x,x.tags||[],!x.favorite);if($('#tags'))$('#tags').onclick=()=>promptForm(t('prompt.tags'),(x.tags||[]).join(', '),v=>saveMetadata(x,v.split(',').map(tag=>tag.trim()).filter(Boolean),!!x.favorite));if($('#download'))$('#download').onclick=async()=>{closeRowMenu();try{if(x.directory){toast(t('download.preparingFolder'));await downloadArchive([x.path],x.name)}else await startFileDownload(scope,x.path,x.name)}catch(e){toast(e.message,true)}};if($('#office'))$('#office').onclick=()=>openOffice(x);if($('#versions'))$('#versions').onclick=()=>versionHistory(x);if($('#share'))$('#share').onclick=()=>shareForm(x);if($('#extract'))$('#extract').onclick=()=>{closeRowMenu();void dispatchUI('unpack','ShNASUnpack','start',[x])};$('#delete').onclick=()=>deleteFileEntry(x,$('#delete'))}
const PDF_IMAGE_EXTENSIONS=['jpg','jpeg','png','webp','gif','bmp','tif','tiff','heic','heif','avif'];
const PDF_DOCUMENT_EXTENSIONS=['doc','docx','odt','rtf','xls','xlsx','ods','csv','ppt','pptx','odp','txt','md','html','htm','svg','epub','eml'];
const PDF_SINGLE_OPERATIONS=['split','remove_pages','organize','rotate','crop','compress','repair','ocr','page_numbers','watermark','protect','unlock','sanitize','flatten','remove_blanks','redact_text','pdf_to_images','pdf_to_word','pdf_to_presentation','pdf_to_excel','pdf_to_markdown','pdf_to_pdfa','extract_images'];
function extensionOf(name){const match=String(name||'').toLowerCase().match(/\.([a-z0-9]+)$/);return match?match[1]:''}
let pdfToolsInstalled=true;
function availablePdfTools(entries){
 if(!pdfToolsInstalled||!entries.length||entries.length>100||entries.some(entry=>entry.directory))return [];
 const extensions=entries.map(entry=>extensionOf(entry.name));
 if(extensions.every(value=>value==='pdf'))return entries.length===1?PDF_SINGLE_OPERATIONS.slice():['merge'];
 if(extensions.every(value=>PDF_IMAGE_EXTENSIONS.includes(value)))return ['images_to_pdf'];
 if(entries.length===1&&PDF_DOCUMENT_EXTENSIONS.includes(extensions[0]))return ['file_to_pdf'];
 return [];
}
function pdfToolFieldHtml(operation){
 const label=(key,name,type='text',extra='')=>`<label><span>${esc(t(key))}</span><input name="${name}" type="${type}" ${extra}></label>`;
 const pages=()=>label('pdf.pages','pages','text',`value="all" maxlength="512" pattern="(?:all|[0-9,-]+)" placeholder="${esc(t('pdf.pagesHint'))}"`);
 const checkbox=(key,name,checked=false)=>`<label class="pdf-check"><input name="${name}" type="checkbox" ${checked?'checked':''}><span>${esc(t(key))}</span></label>`;
 if(['split','remove_pages','pdf_to_excel'].includes(operation))return pages();
 if(operation==='organize')return pages()+`<label><span>${esc(t('pdf.mode'))}</span><select name="mode"><option value="CUSTOM">Custom</option><option value="REVERSE_ORDER">Reverse</option><option value="DUPLEX_SORT">Duplex</option><option value="BOOKLET_SORT">Booklet</option><option value="ODD_EVEN_SPLIT">Odd / even</option><option value="DUPLICATE">Duplicate</option></select></label>`;
 if(operation==='rotate')return `<label><span>${esc(t('pdf.rotation'))}</span><select name="angle"><option value="90">90°</option><option value="180">180°</option><option value="270">270°</option></select></label>`;
 if(operation==='compress')return `<label><span>${esc(t('pdf.quality'))}</span><select name="level"><option value="2">${esc(t('pdf.level.light'))}</option><option value="5" selected>${esc(t('pdf.level.balanced'))}</option><option value="8">${esc(t('pdf.level.strong'))}</option></select></label>`+checkbox('pdf.option.grayscale','grayscale');
 if(operation==='ocr')return `<fieldset class="pdf-language"><legend>${esc(t('pdf.languages'))}</legend>${checkbox('pdf.lang.ko','lang_kor',true)}${checkbox('pdf.lang.en','lang_eng',true)}${checkbox('pdf.lang.ja','lang_jpn')}${checkbox('pdf.lang.zh','lang_chi')}</fieldset>`+checkbox('pdf.option.deskew','deskew',true)+checkbox('pdf.option.force','force');
 if(operation==='page_numbers')return pages()+label('pdf.text','text','text','value="{n}" maxlength="80"')+`<div class="pdf-field-pair">${label('pdf.position','position','number','value="8" min="1" max="9"')}${label('pdf.start','start','number','value="1" min="0" max="1000000"')}</div>`;
 if(operation==='watermark')return label('pdf.text','text','text','required maxlength="200"')+`<div class="pdf-field-pair">${label('pdf.opacity','opacity','number','value="0.35" min="0.05" max="1" step="0.05"')}${label('pdf.rotation','rotation','number','value="45" min="-360" max="360"')}</div>`+label('pdf.fontSize','size','number','value="30" min="6" max="144"');
 if(['protect','unlock'].includes(operation))return label('pdf.password','password','password','required maxlength="256" autocomplete="new-password"');
 if(operation==='sanitize')return checkbox('pdf.option.metadata','metadata',true)+checkbox('pdf.option.links','links');
 if(operation==='flatten')return checkbox('pdf.option.formsOnly','forms_only',true);
 if(operation==='remove_blanks')return label('pdf.whitePercent','white_percent','number','value="99.8" min="90" max="100" step="0.1"');
 if(operation==='redact_text')return label('pdf.text','text','text','required maxlength="1000"')+checkbox('pdf.option.regex','regex')+checkbox('pdf.option.wholeWord','whole_word',true);
 if(operation==='merge')return checkbox('pdf.option.toc','toc');
 if(operation==='images_to_pdf')return checkbox('pdf.option.autoRotate','auto_rotate',true)+checkbox('pdf.option.grayscale','grayscale');
 if(operation==='pdf_to_images')return pages()+`<div class="pdf-field-pair"><label><span>${esc(t('pdf.format'))}</span><select name="format"><option value="jpeg">JPEG</option><option value="png">PNG</option><option value="webp">WebP</option></select></label>${label('pdf.dpi','dpi','number','value="150" min="72" max="600"')}</div>`+checkbox('pdf.option.grayscale','grayscale');
 if(operation==='pdf_to_word')return `<label><span>${esc(t('pdf.format'))}</span><select name="format"><option value="docx">DOCX</option><option value="odt">ODT</option></select></label>`;
 if(operation==='pdf_to_presentation')return `<label><span>${esc(t('pdf.format'))}</span><select name="format"><option value="pptx">PPTX</option><option value="odp">ODP</option></select></label>`;
 if(operation==='pdf_to_pdfa')return `<label><span>${esc(t('pdf.format'))}</span><select name="format"><option value="pdfa-2b">PDF/A-2b</option><option value="pdfa-1">PDF/A-1</option><option value="pdfa-3b">PDF/A-3b</option></select></label>`+checkbox('pdf.option.strict','strict');
 if(operation==='extract_images')return `<label><span>${esc(t('pdf.format'))}</span><select name="format"><option value="png">PNG</option><option value="jpeg">JPEG</option></select></label>`;
 return '';
}
function pdfToolOptions(form,operation){
 const value=name=>form.elements[name]?.value,checked=name=>!!form.elements[name]?.checked;
 if(['split','remove_pages','organize','pdf_to_images','pdf_to_excel','page_numbers'].includes(operation))var options={pages:value('pages')||'all'};else var options={};
 if(operation==='organize')options.mode=value('mode');
 if(operation==='rotate')options.angle=Number(value('angle'));
 if(operation==='compress'){options.level=Number(value('level'));options.grayscale=checked('grayscale')}
 if(operation==='ocr'){options.languages=[['lang_kor','kor'],['lang_eng','eng'],['lang_jpn','jpn'],['lang_chi','chi_sim']].filter(([name])=>checked(name)).map(([,code])=>code);options.deskew=checked('deskew');options.force=checked('force');options.clean=false}
 if(operation==='page_numbers'){options.text=value('text');options.position=Number(value('position'));options.start=Number(value('start'));options.size=12}
 if(operation==='watermark'){options.text=value('text');options.opacity=Number(value('opacity'));options.rotation=Number(value('rotation'));options.size=Number(value('size'));options.color='#707070'}
 if(['protect','unlock'].includes(operation))options.password=value('password');
 if(operation==='sanitize'){options.metadata=checked('metadata');options.links=checked('links')}
 if(operation==='flatten')options.forms_only=checked('forms_only');
 if(operation==='remove_blanks')options.white_percent=Number(value('white_percent'));
 if(operation==='redact_text'){options.text=value('text');options.regex=checked('regex');options.whole_word=checked('whole_word')}
 if(operation==='merge')options.toc=checked('toc');
 if(operation==='images_to_pdf'){options.fit='maintainAspectRatio';options.auto_rotate=checked('auto_rotate');options.grayscale=checked('grayscale')}
 if(operation==='pdf_to_images'){options.format=value('format');options.dpi=Number(value('dpi'));options.grayscale=checked('grayscale')}
 if(['pdf_to_word','pdf_to_presentation','pdf_to_pdfa','extract_images'].includes(operation))options.format=value('format');
 if(operation==='pdf_to_pdfa')options.strict=checked('strict');
 return options;
}
function pdfToolDefaultName(entries,operation){const stem=entries.length===1?entries[0].name.replace(/\.[^.]+$/,''):'merged';return `${stem}-${operation.replace(/_/g,'-')}`}
function openPdfTools(entries){
 const operations=availablePdfTools(entries);if(!operations.length)return;
 closeRowMenu();
 modal(`<section class="pdf-tool"><header class="pdf-tool-head"><p class="kicker">DOCUMENT LAB</p><h2 id="modalTitle">${esc(t('pdf.title'))}</h2><p class="muted">${esc(t('pdf.subtitle',entries.length))}</p></header><div class="pdf-source-list"><b>${esc(t('pdf.sourceList'))}</b>${entries.map(entry=>`<span>${esc(entry.name)}</span>`).join('')}</div><form id="pdfToolForm" class="form"><label><span>${esc(t('pdf.operation'))}</span><select name="operation">${operations.map(operation=>`<option value="${operation}">${esc(t('pdf.op.'+operation))}</option>`).join('')}</select></label><div id="pdfToolFields" class="pdf-tool-fields"></div><label><span>${esc(t('pdf.outputName'))}</span><input name="name" maxlength="255" required></label><p id="pdfToolStatus" class="muted" role="status"></p><div class="modal-actions"><button class="lime" id="pdfToolSubmit">${esc(t('pdf.run'))}</button></div></form></section>`);
 const form=$('#pdfToolForm'),fields=$('#pdfToolFields'),status=$('#pdfToolStatus'),submit=$('#pdfToolSubmit');
 const refresh=()=>{fields.innerHTML=pdfToolFieldHtml(form.operation.value);form.name.value=pdfToolDefaultName(entries,form.operation.value)};
 form.operation.onchange=refresh;refresh();
 form.onsubmit=async event=>{event.preventDefault();submit.disabled=true;form.operation.disabled=true;status.textContent=t('pdf.running');try{const operation=form.operation.value;const result=await post('/api/v2/files/pdf-tool',{v:1,scope,paths:entries.map(entry=>entry.path),operation,options:pdfToolOptions(form,operation),destination:path,name:form.name.value.trim()});$('#modal').close();selected.clear();toast(t('pdf.done',result.name));await loadFiles();loadQuota()}catch(error){status.textContent=error.message;status.classList.add('error');submit.disabled=false;form.operation.disabled=false}};
}
const baseFileActions=actions;
actions=function(entry,anchor){
 baseFileActions(entry,anchor);
 // A member with read access is not offered what the server would refuse.
 if(scopeAccess()==='read'){for(const id of ['rename','move','copy','extract','office','request','delete'])$('#rowMenu #'+id)?.remove();dressMenu($('#rowMenu'));if(anchor)placeRowMenu($('#rowMenu'),anchor)}
 if(me?.guest||scopeAccess()==='read'||entry.encrypted_vault_item||!availablePdfTools([entry]).length)return;
 const menu=$('#rowMenu .row-menu-items'),danger=menu?.querySelector('.danger');if(!menu)return;
 const button=document.createElement('button');button.id='pdfDocumentTools';button.setAttribute('role','menuitem');button.textContent=t('pdf.menu');
 menu.insertBefore(button,danger||null);dressMenu($('#rowMenu'));if(anchor)placeRowMenu($('#rowMenu'),anchor);button.onclick=()=>openPdfTools([entry]);
};
const pdfSelectionButton=document.createElement('button');
pdfSelectionButton.id='pdfToolsSelected';pdfSelectionButton.className='icon-button hidden';pdfSelectionButton.title=t('pdf.selectionTip');pdfSelectionButton.setAttribute('aria-label',t('pdf.selectionTip'));pdfSelectionButton.innerHTML='<svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-auto"/></svg>';
$('#selectionActions')?.insertBefore(pdfSelectionButton,$('#downloadSelected'));
pdfSelectionButton.onclick=()=>{const byPath=new Map(items.map(entry=>[entry.path,entry]));openPdfTools([...selected].map(value=>byPath.get(value)).filter(Boolean))};
const baseSyncSelectionUi=syncSelectionUi;
syncSelectionUi=function(){baseSyncSelectionUi();const byPath=new Map(items.map(entry=>[entry.path,entry]));const entries=[...selected].map(value=>byPath.get(value)).filter(Boolean);pdfSelectionButton.classList.toggle('hidden',me?.guest||scopeAccess()==='read'||!availablePdfTools(entries).length)};
async function saveMetadata(x,tags,favorite){try{await json(`/api/v2/files/${encodeURIComponent(x.path)}`,{method:'PATCH',headers:{'Content-Type':'application/json'},body:JSON.stringify({scope,tags,favorite})});$('#modal').close();toast(t('toast.metadataSaved'));loadFiles()}catch(e){toast(e.message,true)}}
function promptForm(title,value,action){const tags=title===t('prompt.tags'),field=tags?t('prompt.tagsField'):t('prompt.nameField');modal(`<h2 id="modalTitle">${title}</h2><form class="form" id="prompt"><label>${esc(field)}<input value="${esc(value)}" ${tags?'':'required '}autofocus autocomplete="off" spellcheck="false"${tags?` placeholder="${esc(t('prompt.tagsHint'))}"`:''}></label><div class="modal-actions"><button type="button" class="secondary" data-prompt-cancel>${esc(t('action.cancel'))}</button><button class="lime">${esc(t('action.confirm'))}</button></div></form>`);{const input=$('#prompt input'),dot=value.lastIndexOf('.');$('#prompt [data-prompt-cancel]').onclick=()=>$('#modal').close();/* Now, not a frame later: that would select over what was already typed. */input.focus();if(value&&!tags)input.setSelectionRange(0,dot>0?dot:value.length)}$('#prompt').onsubmit=async e=>{e.preventDefault();try{await action(e.target.querySelector('input').value);$('#modal').close();toast(t('toast.done'));loadFiles();loadQuota()}catch(err){toast(err.message+(err.requestId?` (${err.requestId})`:''),true)}}}
function guestFileRequestHeaders(password){return me?.guest&&password?{'X-SHNAS-Guest-File-Password':password}:{} }
function guestFileMutationBody(body,password){return me?.guest&&password?{...body,guest_file_password:password}:body}
function guestFilePasswordForm(name,creating=false,folder=false){return new Promise(resolve=>{const folderCreate=creating&&folder,title=folderCreate?'guest.folderPasswordCreateTitle':creating?'guest.filePasswordCreateTitle':'guest.filePasswordTitle',hint=folderCreate?'guest.folderPasswordCreateHint':creating?'guest.filePasswordCreateHint':'guest.filePasswordHint',label=folderCreate?'guest.folderPassword':'guest.filePassword',action=creating?'guest.filePasswordCreate':'guest.filePasswordSet';modal(`<h2 id="modalTitle">${esc(t(title))}</h2><p id="guestFilePasswordHint" class="muted">${esc(t(hint,name))}</p><form id="guestFilePasswordForm" class="form"><label>${esc(t(label))}<input name="password" inputmode="numeric" autocomplete="new-password" pattern="[0-9]{4}" maxlength="4" aria-describedby="guestFilePasswordHint guestFilePasswordStatus" required></label><p id="guestFilePasswordStatus" class="error" role="alert"></p><div class="modal-actions"><button type="button" id="guestFilePasswordCancel">${esc(t('guest.filePasswordCancel'))}</button><button class="lime">${esc(t(action))}</button></div></form>`);const dialog=$('#modal'),form=$('#guestFilePasswordForm'),status=$('#guestFilePasswordStatus');let settled=false;const finish=value=>{if(settled)return;settled=true;dialog.removeEventListener('close',onClose);if(dialog.open)dialog.close();resolve(value)};const onClose=()=>{if(!settled){settled=true;resolve(null)}};dialog.addEventListener('close',onClose);form.onsubmit=e=>{e.preventDefault();const value=e.target.password.value.trim();if(!/^\d{4}$/.test(value)){status.textContent=t('guest.filePasswordInvalid');return}finish(value)};$('#guestFilePasswordCancel').onclick=()=>finish(null);form.password.focus()})}
async function guestFilePasswordFor(name){return me?.guest?await guestFilePasswordForm(name):''}
function dateTime(seconds){return seconds?dateFormat('time',{year:'numeric',month:'numeric',day:'numeric',hour:'numeric',minute:'numeric',second:'numeric'}).format(new Date(seconds*1000)):'—'}
async function versionHistory(x){
 const requestedScope=scope,requestedSession=sessionGeneration,requestedPath=x.path;
 modal(`<h2 id="modalTitle">${esc(x.name)} · ${esc(t('version.title'))}</h2><p id="lifecycleStatus" class="muted" role="status">${esc(t('version.loading'))}</p><div id="lifecycleItems" class="lifecycle-list"></div>`);
 const list=$('#lifecycleItems'),status=$('#lifecycleStatus');
 const current=()=>requestedSession===sessionGeneration&&requestedScope===scope&&list.isConnected&&status.isConnected;
 try{
  const d=await json(`/api/v2/versions?scope=${encodeURIComponent(requestedScope)}&path=${encodeURIComponent(requestedPath)}`);
  if(!current())return;
  const versions=(d.versions||[]).filter(v=>v.path===requestedPath);
  status.textContent=versions.length?t('version.count',versions.length):t('version.none');
  list.innerHTML=versions.map(v=>`<article class="lifecycle-row"><div><b>${esc(v.path||x.name)}</b><small>${dateTime(v.created)} · ${v.mutable?esc(t('version.retainedSize'))+' ':''}${fmt(v.size||0)}</small>${v.mutable?`<small>${esc(t('version.retained'))}</small>`:''}</div><button data-version="${esc(v.id)}">${esc(t('version.restore'))}</button></article>`).join('');
  list.querySelectorAll('[data-version]').forEach(button=>button.onclick=async()=>{
   if(!current()||!await confirmAction(t('version.confirm'))||!current())return;
   try{await post('/api/v2/versions/restore',{scope:requestedScope,path:requestedPath,id:button.dataset.version});if(!current())return;$('#modal').close();toast(t('version.restored'));loadFiles();loadQuota()}catch(error){if(current())toast(error.message,true)}
  });
 }catch(error){if(current())status.textContent=t('version.loadFailed',error.message)}
}
function otherNasShareable(x){return !!capabilities.federation&&!me?.guest&&(scope==='home'||scope==='shared')&&!x.encrypted_vault&&!x.encrypted_vault_item&&!x.encrypted_vault_folder}
const shareForm=(x,uploadOnly=false)=>dispatchUI('links','ShNASLinks','form',[x,uploadOnly]);
// Trashed entries keep their original name, so the glyph follows the extension.
function trashGlyph(name){
 const lower=name.toLowerCase();
 if(/\.(mp4|mov|webm|mkv|avi)$/.test(lower))return '\u25d2';
 if(/\.pdf$/.test(lower))return '\u25a4';
 if(/\.(mp3|wav|flac|m4a|ogg)$/.test(lower))return '\u266a';
 if(/\.(zip|tar|gz|7z|rar)$/.test(lower))return '\u25a5';
 return '\u25c7';
}
function renderTrashScopes(){
 let host=$('#trashScopes');
 if(!host){
  const page=$('#trashPage');
  if(!page)return;
  const block=document.createElement('div');
  block.className='trash-scope-block';
  const label=document.createElement('p');
  label.className='kicker';
  label.dataset.i18n='trash.scopeLabel';
  label.textContent=t('trash.scopeLabel');
  host=document.createElement('div');
  host.id='trashScopes';host.className='scope-tabs';host.setAttribute('role','tablist');
  host.dataset.i18nLabel='trash.scopeLabel';host.setAttribute('aria-label',t('trash.scopeLabel'));
  block.append(label,host);
  page.querySelector('.admin-top')?.after(block);
 }
 host.replaceChildren();
 const options=[];
 if(!me?.guest)options.push(['home',scopeName('home')]);
 if(!me?.guest)options.push(['shared',scopeName('shared')]);
 for(const folder of teamFolders)options.push(['team:'+folder.id,folder.name]);
 for(const [value,label] of options){
  const button=document.createElement('button');
  button.type='button';button.dataset.scope=value;button.setAttribute('role','tab');
  button.setAttribute('aria-selected',String(scope===value));button.tabIndex=scope===value?0:-1;
  button.textContent=label;
  button.onclick=()=>selectScope(value,true);
  host.append(button);
 }
}
async function loadTrash(){const status=$('#trashStatus'),error=$('#trashError');status.textContent=t('trash.loading');status.classList.remove('hidden');error.classList.add('hidden');try{const d=await json(`/api/v2/trash?scope=${encodeURIComponent(scope)}`),rows=d.trash||[];$('#trashList').innerHTML=rows.map(x=>{
 const name=x.path.split('/').pop()||x.path;
 const folder=x.path.split('/').slice(0,-1).join('/');
 const expires=Number(x.expires)||0;
 const expiryText=expires?(expires<=Math.floor(Date.now()/1000)?t('trash.expiryPast'):`${t('trash.expiryAt',dateTime(expires))} · ${t('trash.expiryIn',remainingLabel(expires))}`):t('expiry.none');
 const image=/\.(jpe?g|png|webp|gif|bmp|avif)$/i.test(name);
 const url=`/api/v2/trash/${encodeURIComponent(x.id)}/preview?scope=${encodeURIComponent(scope)}`;
 const thumb=image
  ?`<button class="trash-thumb" data-trash-view="${esc(x.id)}" data-trash-name="${esc(name)}" aria-label="${esc(t('item.open',name))}"><img loading="lazy" alt="" src="${url}"></button>`
  :`<span class="trash-thumb trash-glyph" aria-hidden="true">${trashGlyph(name)}</span>`;
 return `<article class="lifecycle-row trash-row">${thumb}<div><b title="${esc(x.path)}">${esc(name)}</b>`
  +`<small>${folder?esc(folder)+' · ':''}${esc(dateTime(x.created))} · ${esc(fmt(x.size||0))}</small>`
  +`<small class="trash-expiry" title="${esc(expires?dateTime(expires):t('expiry.none'))}">${esc(expiryText)}</small></div>`
  +`<button data-restore-trash="${esc(x.id)}">${esc(t('trash.restore'))}</button>`
  +`<button data-purge-trash="${esc(x.id)}" class="danger">${esc(t('trash.purge'))}</button></article>`;
}).join('');
for(const button of $$('[data-trash-view]'))button.onclick=()=>{
 const name=button.dataset.trashName;
 modal(`<h2 id="modalTitle">${esc(name)}</h2>`
  +`<img class="preview-media" alt="${esc(name)}" src="/api/v2/trash/${encodeURIComponent(button.dataset.trashView)}/preview?scope=${encodeURIComponent(scope)}">`);
};$('#trashEmpty').classList.toggle('hidden',!!rows.length);$('#emptyTrash').hidden=!rows.length;$$('[data-restore-trash]').forEach(b=>b.onclick=async()=>{try{await post('/api/v2/trash/restore',{scope,id:b.dataset.restoreTrash});toast(t('trash.restored'));loadTrash();loadFiles();loadQuota()}catch(e){toast(e.message,true)}});$$('[data-purge-trash]').forEach(b=>b.onclick=async()=>{if(!await confirmAction(t('trash.confirmPurge')))return;try{await request(`/api/v2/trash/${encodeURIComponent(b.dataset.purgeTrash)}?scope=${encodeURIComponent(scope)}`,{method:'DELETE'});toast(t('trash.purged'));loadTrash();loadQuota()}catch(e){toast(e.message,true)}});status.classList.add('hidden')}catch(e){status.classList.add('hidden');error.textContent=t('trash.loadFailed',e.message);error.classList.remove('hidden')}}
$('#refreshTrash').onclick=loadTrash;
$('#emptyTrash').onclick=async()=>{
 if(!await confirmAction(t('trash.confirmEmpty')))return;
 try{
  const d=await request(`/api/v2/trash?scope=${encodeURIComponent(scope)}`,{method:'DELETE'});
  const body=await d.json();
  toast(body.failed?t('trash.emptiedPartly',body.purged,body.failed):t('trash.emptied',body.purged),!!body.failed);
  loadTrash();loadQuota();
 }catch(e){toast(e.message,true)}
};
// Folder uploads can legitimately contain hundreds or thousands of files. Do
// not silently truncate the persisted queue to a small tail.
const QUEUE_KEY='shnas-upload-metadata-v2',RESUME_LIMIT=2000,CHUNK_BYTES=8*1024*1024;
let queueSaveTimer=0,queueSavePending=false;
function saveQueueNow(){
 try{
  if(privacyMode){sessionStorage.removeItem(QUEUE_KEY);return}
  const resumable=uploads.filter(u=>!['done','expired','revoked'].includes(u.status)&&!u.terminal).slice(-RESUME_LIMIT).map(u=>u.kind==='vault'
   ?{kind:'vault',name:u.name,size:u.size,type:u.type,scope:'vault',path:u.path,key:u.key||'',itemId:u.itemId||'',vaultId:u.vaultId||u.targetFolder?.id||'',fingerprint:u.fingerprint||'',lastModified:u.lastModified||0,offset:u.offset||0,expires:u.expires||0,status:u.status,error:u.error||'',needsFile:true}
   :{kind:'file',name:u.name,size:u.size,type:u.type,scope:u.scope,path:u.path,id:u.id||'',key:u.key||'',url:u.url||'',offset:u.offset||0,expires:u.expires||0,partSize:u.partSize||0,partParallel:u.partParallel||1,status:u.status,error:u.error||'',completionPending:!!u.completionPending,needsFile:true});
  sessionStorage.setItem(QUEUE_KEY,JSON.stringify(resumable));
 }catch{}
}
// Progress can redraw several times per second for a large folder.  Persisting
// the complete queue on every chunk makes the main thread spend more time
// serialising JSON than updating the progress bar, so coalesce writes briefly.
function saveQueue(){
 queueSavePending=true;
 if(queueSaveTimer)return;
 queueSaveTimer=setTimeout(()=>{queueSaveTimer=0;if(queueSavePending){queueSavePending=false;saveQueueNow()}},250);
}
window.addEventListener('pagehide',()=>{if(queueSaveTimer){clearTimeout(queueSaveTimer);queueSaveTimer=0}if(queueSavePending){queueSavePending=false;saveQueueNow()}});
async function restoreQueue(){
 try{
  const saved=JSON.parse(sessionStorage.getItem(QUEUE_KEY)||'[]');if(!Array.isArray(saved))return;
  const restored=[];
  for(const u of saved.slice(-RESUME_LIMIT)){
   if(typeof u.name!=='string'||!Number.isSafeInteger(u.size)||typeof u.scope!=='string'||typeof u.path!=='string'||['done','expired','revoked'].includes(u.status))continue;
   if(u.kind==='vault'){
    const vaultId=typeof u.vaultId==='string'&&u.vaultId?u.vaultId:vaultFolderId(u.path);
    if(!vaultId||!u.itemId||typeof u.fingerprint!=='string'||!u.fingerprint)continue;
    const restoredFailed=u.status==='failed'||u.status==='cleanup';
    restored.push({...u,kind:'vault',vaultId,generation:sessionGeneration,file:null,targetFolder:null,targetKey:null,controller:null,terminal:false,needsFile:true,
     status:restoredFailed?'failed':'needsFile',percent:u.size?Math.floor((u.offset||0)/u.size*100):0,speedBps:0,speedUpdatedAt:0,error:u.status==='cleanup'?t('upload.err.cleanupPending'):restoredFailed&&u.error?u.error:t('upload.err.vaultLocked')});
    continue;
   }
   const record=!privacyMode&&u.key?await offlineRead('uploads',u.key):null,
    file=record?.file&&typeof record.file.slice==='function'&&Number.isSafeInteger(record.file.size)?record.file:null;
   if((typeof u.url!=='string'&&u.url!=null)||(u.completionPending!=null&&typeof u.completionPending!=='boolean'))continue;
   const completionPending=!!u.completionPending,restoredFailed=u.status==='failed'||u.status==='cleanup';
   if(!completionPending&&!file&&!(typeof u.id==='string'&&u.id&&(u.offset||0)>0))continue;
   restored.push({...u,kind:'file',url:u.url||'',partSize:Number.isSafeInteger(u.partSize)?u.partSize:0,partParallel:Number.isSafeInteger(u.partParallel)?u.partParallel:1,completionPending,generation:sessionGeneration,file,needsFile:!file&&!completionPending,
    status:restoredFailed?'failed':completionPending?'pending':file?'queued':'needsFile',percent:completionPending?100:(u.size?Math.floor((u.offset||0)/u.size*100):0),
    speedBps:0,speedUpdatedAt:0,error:u.status==='cleanup'?t('upload.err.cleanupPending'):restoredFailed&&u.error?u.error:completionPending?t('upload.err.checkResult'):file?'':t('upload.err.interrupted')});
  }
  uploads=restored;
  if(uploads.some(u=>['queued','uploading','retrying','verifying','fetching','paused','offline','pending'].includes(u.status)))setUploadPanelDismissed(false);
  else if(uploads.some(u=>['failed','needsFile'].includes(u.status)))setUploadPanelDismissed(true);
  if(uploads.length){renderUploads();pumpUploads()}else sessionStorage.removeItem(QUEUE_KEY);
 }catch{sessionStorage.removeItem(QUEUE_KEY)}
}
$('#newFolder').onclick=()=>promptForm(t('prompt.newFolder'),'',name=>post('/api/v2/files/mkdir',{scope,path,name}));$('#fileInput').onchange=defaultFileUpload;$('#mediaInput').onchange=defaultFileUpload;$('#folderInput').onchange=defaultFileUpload;$('#mobileUpload').onclick=()=>$('#fileInput').click();
// The transfer panel docks bottom-right. Individual rows keep their own
// retry/pause controls, while the header can resume every retryable row.
const UPLOAD_SETTLED=new Set(['done','expired','revoked']);
const UPLOAD_BUSY=new Set(['queued','uploading','verifying','retrying','fetching']);
const UPLOAD_FAILURE_STATES=new Set(['failed','needsFile','mismatch','expired']);
function uploadAction(u){
 if(u?.canceling)return '';
 if(u.kind==='vault'){
  if(['uploading','fetching','retrying'].includes(u.status))return 'pause';
  if(u.terminal||UPLOAD_SETTLED.has(u.status)||['retrying','verifying'].includes(u.status))return '';
  return 'retry';
 }
 if(['uploading','fetching','retrying'].includes(u.status))return 'pause';
 if(u.terminal||UPLOAD_SETTLED.has(u.status))return '';
 if(u.completionPending)return 'check';
 if(UPLOAD_BUSY.has(u.status))return '';
 return 'retry';
}
const UPLOAD_RESUMABLE_STATES=new Set(['paused','offline','failed','resumable']);
function uploadCanResume(u){
 if(!u||u.terminal||UPLOAD_SETTLED.has(u.status))return false;
 if(u.nativeId)return ['paused','offline','failed','queued'].includes(u.status);
 return !!u.file&&UPLOAD_RESUMABLE_STATES.has(u.status);
}
function resumeAllUploads(){
 let resumed=0,failed=0,nativeRows=uploads.filter(u=>u.nativeId&&!u.terminal&&!UPLOAD_SETTLED.has(u.status));
 const nativeBridge=window.ShNASAndroid;
 if(nativeRows.length&&typeof nativeBridge?.resumeAllUploads==='function'){
  try{
   if(!nativeBridge.resumeAllUploads())throw Error(t('upload.err.network'));
   for(const u of nativeRows){if(uploadCanResume(u)){u.status='queued';u.error='';u.speedBps=0;resumed++}}
  }catch{failed++}
 }else{
  for(const u of nativeRows){
   if(!uploadCanResume(u)||typeof nativeBridge?.resumeUpload!=='function')continue;
   try{if(!nativeBridge.resumeUpload(String(u.nativeId)))throw Error(t('upload.err.network'));u.status='queued';u.error='';u.speedBps=0;resumed++}catch{failed++}
  }
 }
 for(const u of uploads){
  if(u.nativeId||!uploadCanResume(u))continue;
  u.paused=false;u.status='queued';u.error='';resumed++;
 }
 renderUploads();pumpUploads();
 if(failed)toast(t('upload.err.network'),true);
 return resumed;
}
function startUploadEntry(u){return u?.kind==='vault'?startVaultUploadJob(u):startUpload(u)}
function uploadCleanupWait(ms){return new Promise(resolve=>setTimeout(resolve,ms))}
async function deleteBrowserUploadRemote(u){
 const missing=new Set(['upload-session-not-found','vault-item-not-found']);
 if(u.kind==='vault'&&!u.itemId)return true;
 if(u.kind!=='vault'&&!u.id){
  // The create response may have been lost after the server committed the
  // session. Recover its id by the same idempotency key before declaring the
  // local queue row deleted; otherwise the server-side reservation can keep
  // quota-exceeded alive until the maintenance sweep.
  if(!u.key)return true;
  try{
   const found=await uploadJson(`/api/v2/uploads/resumable?idempotency_key=${encodeURIComponent(u.key)}`);
   if(!found||found.v!==1||typeof found.found!=='boolean')throw Error(t('upload.err.badStatus'));
   if(!found.found)return true;
   if(typeof found.id!=='string'||!found.id)throw Error(t('upload.err.badStatus'));
   u.id=found.id;u.url=typeof found.upload_url==='string'?found.upload_url:'';
   if(found.state==='complete')return true;
  }catch(error){u.cleanupError=error;return false}
 }
 for(let attempt=0;attempt<3;attempt++){
  try{
   if(u.kind==='vault')await request(`/api/v2/vault/items/${encodeURIComponent(u.itemId)}`,{method:'DELETE'});
   else await uploadRequest(`/api/v2/uploads/resumable/${encodeURIComponent(u.id)}`,{method:'DELETE'});
   return true;
  }catch(error){
   if(missing.has(error?.code))return true;
   if(attempt===2){u.cleanupError=error;return false}
   await uploadCleanupWait(400*(attempt+1));
  }
 }
 return false;
}
async function cancelUpload(index){
 const u=uploads[index];
 if(!u)return false;
 if(u.nativeId){
  try{
   const id=String(u.nativeId),failed=UPLOAD_FAILURE_STATES.has(u.status),bridge=window.ShNASAndroid;
   if(failed){if(typeof bridge?.removeFailedUpload!=='function'||!bridge.removeFailedUpload(id))throw Error(t('upload.err.network'));window.__shnasForgetNativeUpload?.(id)}
   else{if(typeof bridge?.cancelUpload!=='function'||!bridge.cancelUpload(id))throw Error(t('upload.err.network'));window.__shnasDismissNativeUpload?.(id)}
   u.status='revoked';u.error=t('upload.err.revoked');u.speedBps=0;uploads=uploads.filter(item=>item!==u);renderUploads();loadQuota()
  }
  catch(error){toast(error.message,true);return false}
  return true;
 }
 u.canceling=true;u.terminal=false;u.controller?.abort();u.status='cleanup';u.error='';u.speedBps=0;u.speedUpdatedAt=0;renderUploads();
 if(!await deleteBrowserUploadRemote(u)){
  u.canceling=false;u.terminal=false;u.status='failed';u.error=t('upload.err.cleanupPending');saveQueue();renderUploads();window.ShNASVault?.syncVaultUploadProgress();return false;
 }
 u.canceling=false;u.terminal=true;forgetUpload(u);
 const position=uploads.indexOf(u);if(position>=0)uploads.splice(position,1);
 renderUploads();pumpUploads();loadQuota();window.ShNASVault?.syncVaultUploadProgress();
 return true;
}
async function clearFailedUploads(){
 const visible=uploads.filter(u=>UPLOAD_FAILURE_STATES.has(u.status)),visibleNative=visible.filter(u=>u.nativeId).length;
 const nativeTotal=Math.max(0,Number(window.__shnasNativeFailedCount)||0),hiddenNative=Math.max(0,nativeTotal-visibleNative),total=visible.length+hiddenNative;
 if(!total){syncUploadFailedShortcut();return}
 if(!await confirmAction(t('upload.clearFailedConfirm',total)))return;
 let removed=0;
 let pending=0;
 const nativeBridge=window.ShNASAndroid;
 if((hiddenNative||visibleNative)&&typeof nativeBridge?.clearFailedUploads==='function'){
  const count=Number(nativeBridge.clearFailedUploads());
  if(Number.isFinite(count)&&count>=0){removed+=count;window.__shnasForgetNativeUploads?.()}
 }
 for(const job of visible.filter(u=>!u.nativeId)){
  const index=uploads.indexOf(job);if(index<0)continue;
  if(await cancelUpload(index))removed++;else pending++;
 }
 renderUploads();
 if(removed)toast(t('upload.failedCleared',removed));
 if(pending)toast(t('upload.err.cleanupPending'),true);
}
async function cancelAllUploads(){
 const indexes=uploads.map((u,index)=>({u,index})).filter(({u})=>u&&!u.terminal&&!UPLOAD_SETTLED.has(u.status)).map(({index})=>index);
 if(!indexes.length)return;
 if(!await confirmAction(t('upload.cancelAllConfirm')))return;
 let failed=0;
 for(const index of indexes.sort((a,b)=>b-a)){try{if(!await cancelUpload(index))failed++}catch{failed++}}
 renderUploads();loadQuota();toast(failed?t('upload.err.network'):t('upload.cancelledAll'),failed>0);
}
function syncUploadFailedShortcut(){
 const button=$('#uploadFailedShortcut');if(!button)return;
 const visible=uploads.filter(u=>UPLOAD_FAILURE_STATES.has(u.status)),nativeVisible=visible.filter(u=>u.nativeId).length,nativeTotal=Math.max(0,Number(window.__shnasNativeFailedCount)||0),count=visible.length+Math.max(0,nativeTotal-nativeVisible),panelVisible=!!uploads.length&&!uploadPanelDismissed,show=count>0&&!panelVisible;
 button.hidden=!show;button.classList.toggle('hidden',!show);
 if(show){button.textContent=t('upload.failedShortcut',count);button.setAttribute('aria-label',button.textContent)}
}
function uploadSummary(){
 const total=uploads.length;
 const done=uploads.filter(u=>u.status==='done').length;
 const failed=uploads.filter(u=>['failed','mismatch','expired','revoked','needsFile'].includes(u.status)).length;
 if(failed)return t('upload.summaryFailed',done,total,failed);
 return done>=total?t('upload.summaryDone',total):t('upload.summaryProgress',done,total);
}
const UPLOAD_SPEED_STALE_MS=20000;
let uploadMetricsTimer=0;
const UPLOAD_BATCH_SPEED_STALE_MS=30000,UPLOAD_BATCH_SPEED_ALPHA=.2;
const uploadBatchSpeedStates=new Map();
function confirmedUploadBytes(u){
 const size=Math.max(0,Number(u?.size)||0),offset=Math.max(0,Number(u?.offset)||0);
 return u?.status==='done'?size:Math.min(size,offset);
}
function currentUploadSpeed(u){
 const speed=Number(u?.speedBps)||0,updated=Number(u?.speedUpdatedAt)||0;
 return u?.status==='uploading'&&speed>0&&Date.now()-updated<=UPLOAD_SPEED_STALE_MS?speed:0;
}
function uploadTimeText(seconds){
 const total=Math.max(1,Math.ceil(Number(seconds)||0));
 if(total<60)return t('upload.timeSeconds',total);
 const minutes=Math.ceil(total/60);
 if(minutes<60)return t('upload.timeMinutes',minutes);
 const hours=Math.floor(minutes/60),rest=minutes%60;
 return t('upload.timeHours',hours,rest);
}
function uploadBatchSpeed(key,sentBytes,busy,complete){
 const now=performance.now();let state=uploadBatchSpeedStates.get(key);
 if(!state){state={busy:!!busy,sentBytes,at:now,lastProgressAt:now,speedBps:0};uploadBatchSpeedStates.set(key,state)}
 if(complete){state.busy=false;state.sentBytes=sentBytes;state.at=now;state.lastProgressAt=now;state.speedBps=0;return 0}
 if(sentBytes<state.sentBytes){state={busy:!!busy,sentBytes,at:now,lastProgressAt:now,speedBps:0};uploadBatchSpeedStates.set(key,state);return 0}
 const elapsed=Math.max(.001,(now-state.at)/1000),delta=sentBytes-state.sentBytes;
 if(delta>0&&elapsed>=.2){const instant=delta/elapsed;state.speedBps=state.speedBps?state.speedBps*(1-UPLOAD_BATCH_SPEED_ALPHA)+instant*UPLOAD_BATCH_SPEED_ALPHA:instant;state.sentBytes=sentBytes;state.at=now;state.lastProgressAt=now}
 else if(now-state.lastProgressAt>UPLOAD_BATCH_SPEED_STALE_MS){state.speedBps=0;state.sentBytes=sentBytes;state.at=now;state.lastProgressAt=now}
 state.busy=!!busy;return state.speedBps;
}
function uploadQueueMetrics(source=uploads,key='all'){
 let totalBytes=0,sentBytes=0;
 for(const u of source){totalBytes+=Math.max(0,Number(u.size)||0);sentBytes+=confirmedUploadBytes(u)}
 const native=source.filter(u=>!!u.nativeId),browser=source.filter(u=>!u.nativeId),remainingBytes=Math.max(0,totalBytes-sentBytes),remainingFiles=source.filter(u=>!['done','failed','expired','revoked'].includes(u.status)).length,active=source.some(u=>u.status==='uploading'),busy=source.some(u=>UPLOAD_BUSY.has(u.status)),complete=!!source.length&&source.every(u=>u.status==='done');
 const nativeSent=native.reduce((sum,u)=>sum+confirmedUploadBytes(u),0),browserSent=browser.reduce((sum,u)=>sum+confirmedUploadBytes(u),0),nativeBusy=native.some(u=>UPLOAD_BUSY.has(u.status)),browserBusy=browser.some(u=>UPLOAD_BUSY.has(u.status)),nativeComplete=!!native.length&&native.every(u=>u.status==='done'),browserComplete=!!browser.length&&browser.every(u=>u.status==='done');
 const nativeHasQueueSpeed=native.some(u=>Object.hasOwn(u,'overallSpeedBps')),nativeReportedSpeed=nativeHasQueueSpeed?Math.max(...native.map(u=>Math.max(0,Number(u.overallSpeedBps)||0))):0,nativeSpeed=native.length?(nativeHasQueueSpeed?nativeReportedSpeed:uploadBatchSpeed(`${key}:native`,nativeSent,nativeBusy,nativeComplete)):0,browserSpeed=browser.length?uploadBatchSpeed(`${key}:browser`,browserSent,browserBusy,browserComplete):0,speedBps=nativeSpeed+browserSpeed;
 const percent=totalBytes>0?Math.min(100,Math.floor(sentBytes*100/totalBytes)):(complete?100:0);
 return {totalBytes,sentBytes,remainingBytes,remainingFiles,percent,speedBps,etaSeconds:speedBps>0&&remainingBytes>0?remainingBytes/speedBps:0,active,complete};
}
function uploadMetricsText(metrics=uploadQueueMetrics()){
 const transferred=t('upload.transferred',fmt(metrics.sentBytes),fmt(metrics.totalBytes));
 if(!metrics.complete&&!metrics.remainingBytes)return document.documentElement.lang.startsWith('ko')?'전송 완료 · 서버 저장 확인 중':'Transferred · verifying server commit';
 if(metrics.complete)return `${t('upload.overallProgress',metrics.percent,0)} · ${transferred}`;
 const progress=t('upload.overallProgress',metrics.percent,metrics.remainingFiles);
 if(metrics.speedBps>0)return `${progress} · ${t('upload.speed',fmt(metrics.speedBps))} · ${t('upload.overallEta',uploadTimeText(metrics.etaSeconds))} · ${transferred}`;
 return `${progress} · ${t(metrics.active?'upload.speedWaiting':'upload.waiting')} · ${transferred}`;
}
function uploadFileMetricsText(u){
 if(u.kind!=='vault'&&u.status==='verifying')return document.documentElement.lang.startsWith('ko')?'전송 완료 · 서버 저장 확인 중':'Transferred · verifying server commit';
 if(u.inFlightBytes>0)return t('upload.transferred',fmt(Math.min(u.size,(u.offset||0)+u.inFlightBytes)),fmt(u.size))+' · '+(document.documentElement.lang.startsWith('ko')?'서버 확인 '+fmt(u.offset||0):'Confirmed '+fmt(u.offset||0));
 const transferred=t('upload.transferred',fmt(confirmedUploadBytes(u)),fmt(Math.max(0,Number(u.size)||0)));
 const speed=currentUploadSpeed(u),remaining=Math.max(0,(Number(u.size)||0)-confirmedUploadBytes(u));
 if(speed>0&&remaining>0)return `${t('upload.speed',fmt(speed))} · ${transferred}`;
 if(u.status==='uploading')return `${t('upload.speedWaiting')} · ${transferred}`;
 return transferred;
}
function syncUploadMetricsTimer(){
 const running=uploads.some(u=>UPLOAD_BUSY.has(u.status));
 if(running&&!uploadMetricsTimer)uploadMetricsTimer=setInterval(refreshUploadMetrics,1000);
 else if(!running&&uploadMetricsTimer){clearInterval(uploadMetricsTimer);uploadMetricsTimer=0}
}
function refreshUploadProgress(u){
 const index=uploads.indexOf(u),row=index<0?null:$(`#uploadQueue [data-upload-index="${index}"]`);
 if(row){
  const progress=row.querySelector('progress'),percent=row.querySelector('.upload-percent'),metrics=row.querySelector('.upload-file-metrics');
  if(progress)progress.value=Number(u.percent)||0;
  if(percent)percent.textContent=`${Number(u.percent)||0}%`;
  if(metrics)metrics.textContent=uploadFileMetricsText(u);
 }
 refreshUploadMetrics();saveQueue();
}
function refreshUploadMetrics(){
 if(!uploads.length){syncUploadMetricsTimer();return}
 const metrics=uploadQueueMetrics(),summary=uploadSummary(),detail=uploadMetricsText(metrics);
 const summaryNode=$('#uploadPanelSummary'),metricsNode=$('#uploadPanelMetrics'),summaryButton=$('#uploadPanelSummaryButton');
 if(summaryNode)summaryNode.textContent=summary;
 if(metricsNode)metricsNode.textContent=detail;
 if(summaryButton){
  const expanded=summaryButton.getAttribute('aria-expanded')==='true';
  summaryButton.setAttribute('aria-label',`${summary} · ${detail} · ${t(expanded?'upload.hideDetails':'upload.details')}`);
 }
 for(const row of $$('#uploadQueue .upload-row[data-state="uploading"]')){
  const index=Number(row.dataset.uploadIndex),u=uploads[index],node=row.querySelector('.upload-file-metrics');
  if(u&&node)node.textContent=uploadFileMetricsText(u);
 }
 syncMobileUploadStatus(metrics);syncUploadMetricsTimer();
}
function syncMobileUploadStatus(){
 $('#mobileUploadStatus')?.classList.add('hidden');
}
function setUploadPanelExpanded(expanded){
 const panel=$('#uploadPanel'),toggle=$('#uploadPanelToggle'),summaryButton=$('#uploadPanelSummaryButton');
 if(!panel)return;
 panel.classList.toggle('collapsed',!expanded);
 toggle?.setAttribute('aria-expanded',String(expanded));
 summaryButton?.setAttribute('aria-expanded',String(expanded));
 if(toggle)setTip('#uploadPanelToggle',expanded?'upload.collapse':'upload.expand');
 requestAnimationFrame(()=>{
  const height=uploads.length?Math.ceil(panel.getBoundingClientRect().height):0;
  document.documentElement.style.setProperty('--upload-panel-height',height+'px');
 });
 refreshUploadMetrics();
}
function uploadRenderIndexes(){
 return uploads.map((_,index)=>index).sort((left,right)=>{
  const a=uploads[left],b=uploads[right];
  if(a?.nativeId&&b?.nativeId){const delta=(Number(a.nativeOrder)||0)-(Number(b.nativeOrder)||0);if(delta)return delta}
  return left-right;
 });
}
function uploadStateGlyph(status){
 const failed=['failed','mismatch','expired','revoked','needsFile'].includes(status),done=status==='done',paused=['paused','offline'].includes(status),verify=['verifying','retrying','pending','cleanup'].includes(status);
 const icon=done?'i-check':failed?'i-close':paused?'i-recent':verify?'i-refresh':'i-upload';
 return `<span class="upload-state-glyph" aria-hidden="true"><svg viewBox="0 0 24 24"><use href="#${icon}"/></svg></span>`;
}
function renderUploads(){
 const panel=$('#uploadPanel'),queue=$('#uploadQueue');if(!queue)return;
 panel.classList.toggle('hidden',!uploads.length||uploadPanelDismissed);document.body.classList.toggle('uploads-open',!!uploads.length&&!uploadPanelDismissed);
 const resumeAll=$('#uploadPanelResumeAll');
 if(resumeAll){const available=uploads.some(uploadCanResume);resumeAll.disabled=!available;resumeAll.setAttribute('aria-disabled',String(!available));resumeAll.setAttribute('aria-label',t('upload.resumeAll'))}
 const clearFailed=$('#uploadPanelClearFailed');
 if(clearFailed){const available=uploads.some(u=>UPLOAD_FAILURE_STATES.has(u.status))||(Number(window.__shnasNativeFailedCount)||0)>0;clearFailed.hidden=!available;clearFailed.disabled=!available;clearFailed.setAttribute('aria-label',t('upload.clearFailed'))}
 const cancelAll=$('#uploadPanelCancelAll');
 if(cancelAll){const available=uploads.some(u=>u&&!u.terminal&&!UPLOAD_SETTLED.has(u.status));cancelAll.hidden=!available;cancelAll.disabled=!available;cancelAll.textContent=t('upload.cancelAll');cancelAll.setAttribute('aria-label',t('upload.cancelAll'))}
 queue.innerHTML=uploadRenderIndexes().map(i=>{const u=uploads[i];
  const action=uploadAction(u),label=action==='pause'?t('upload.action.pause'):action==='check'?t('upload.action.check'):(u.status==='paused'||u.status==='offline'?t('upload.action.resume'):t('upload.action.retry')),locked=u.kind==='vault'&&!vaultKey,name=locked?t('upload.vaultFile'):u.file?.name||u.name,kind=u.kind==='vault'&&!locked?`${t('upload.vault')} · `:'',cancellable=!u.canceling&&!u.terminal&&!UPLOAD_SETTLED.has(u.status);
  return `<article class="upload-row" data-upload-index="${i}" data-kind="${u.kind==='vault'?'vault':'file'}" data-state="${esc(u.status)}">`
   +uploadStateGlyph(u.status)
   +`<b title="${esc(name)}">${esc(name)}</b>`
   +`<span class="upload-state" role="status">${esc(kind+t('upload.state.'+u.status))}${u.error?`: ${esc(u.error)}`:''}</span>`
   +`<progress max="100" value="${u.percent||0}" aria-label="${esc(t('upload.progress',name))}">${u.percent||0}%</progress>`
   +`<span class="upload-percent">${u.percent||0}%</span>`
   +`<small class="upload-file-metrics">${esc(uploadFileMetricsText(u))}</small>`
   +(action?`<button data-${action}="${i}" class="icon-text">${esc(label)}</button>`:'<span class="upload-action-spacer"></span>')
   +(cancellable?`<button data-cancel="${i}" class="icon-button upload-cancel" data-tip="${esc(t('upload.action.cancel'))}" aria-label="${esc(t('upload.action.cancel'))}"><svg viewBox="0 0 24 24" aria-hidden="true"><use href="#i-close"/></svg></button>`:'')+'</article>';
 }).join('');
 for(const button of $$('[data-pause]'))button.onclick=()=>{const u=uploads[+button.dataset.pause];if(!u)return;if(u.nativeId){try{if(typeof ShNASAndroid?.pauseUpload!=='function'||!ShNASAndroid.pauseUpload(String(u.nativeId)))throw Error(t('upload.err.network'));u.status='paused';u.speedBps=0;u.error='';renderUploads()}catch(error){toast(error.message,true)}return}u.paused=true;u.controller?.abort();u.status='paused';u.error='';renderUploads()};
 for(const button of $$('[data-retry],[data-check],[data-resume]'))button.onclick=()=>{const index=+(button.dataset.retry??button.dataset.check??button.dataset.resume),u=uploads[index];if(!u)return;if(u.nativeId){try{if(!ShNASAndroid.resumeUpload(String(u.nativeId)))throw Error(t('upload.err.network'));u.status='queued';u.error='';renderUploads()}catch(error){toast(error.message,true)}return}if(u.kind==='vault'||u.completionPending||!u.file)startUploadEntry(u);else{u.paused=false;u.status='queued';u.error='';renderUploads();pumpUploads();}};
 for(const button of $$('[data-cancel]'))button.onclick=()=>cancelUpload(+button.dataset.cancel);
 requestAnimationFrame(()=>{const height=uploads.length?Math.ceil(panel.getBoundingClientRect().height):0;document.documentElement.style.setProperty('--upload-panel-height',height+'px')});
 refreshUploadMetrics();window.ShNASVault?.syncVaultUploadProgress();saveQueue();syncUploadFailedShortcut();
}
function bindUploadPanel(){
 const panel=$('#uploadPanel'),toggle=$('#uploadPanelToggle'),summaryButton=$('#uploadPanelSummaryButton'),resumeAll=$('#uploadPanelResumeAll'),clearFailed=$('#uploadPanelClearFailed'),shortcut=$('#uploadFailedShortcut');
 if(!panel||!toggle)return;
 const controls=panel.querySelector('.upload-panel-controls');
 if(controls&&!$('#uploadPanelCancelAll')){const button=document.createElement('button');button.id='uploadPanelCancelAll';button.className='upload-panel-resume';button.type='button';controls.insertBefore(button,toggle);button.onclick=cancelAllUploads}
 const togglePanel=()=>setUploadPanelExpanded(panel.classList.contains('collapsed'));
 toggle.onclick=togglePanel;
 if(summaryButton)summaryButton.onclick=togglePanel;
 if(resumeAll)resumeAll.onclick=resumeAllUploads;
 if(clearFailed)clearFailed.onclick=clearFailedUploads;
 if(shortcut)shortcut.onclick=()=>{setUploadPanelDismissed(false);setUploadPanelExpanded(true);window.__shnasRevealNativeFailedUploads?.();renderUploads()};
 $('#uploadPanelClose').onclick=()=>{
  setUploadPanelDismissed(true);
  window.__shnasDismissNativeUploads?.();
  uploads=uploads.filter(u=>!u.terminal&&!UPLOAD_SETTLED.has(u.status));
  renderUploads();
 };
}
bindUploadPanel();
let uploadPickerActive=false,uploadPickerTimer=0;
const uploadInputIntents=new WeakMap();
function finishUploadPicker(){uploadPickerActive=false;if(uploadPickerTimer){clearTimeout(uploadPickerTimer);uploadPickerTimer=0}}
function markUploadPicker(){uploadPickerActive=true;if(uploadPickerTimer)clearTimeout(uploadPickerTimer);uploadPickerTimer=setTimeout(finishUploadPicker,30000)}
function captureUploadIntent(forceVault=false){
 const generation=sessionGeneration,ownerId=me?.id||'';
 if(forceVault||vaultBrowsePath()){const folder=vaultMeta,key=vaultKey;return {kind:'vault',folder,key,generation,ownerId}}
 return {kind:'file',scope,path,generation,ownerId,retain:retainSeconds};
}
// Context is captured before a native picker or any asynchronous preflight.
// Navigation may change the current folder, but never the chosen destination.
function uploadContextCurrent(context){
 return !!me&&!!context&&context.generation===sessionGeneration&&context.ownerId===me.id;
}
function vaultUploadContextCurrent(context){
 return uploadContextCurrent(context)&&!!context.key&&context.key===vaultKey&&!!context.folder?.id&&context.folder.id===vaultMeta?.id;
}
function armUploadInput(input,forceVault=false,intent=null){if(!input)return input;uploadInputIntents.set(input,intent||captureUploadIntent(forceVault));markUploadPicker();return input}
function takeUploadIntent(input,forceVault=false){const intent=uploadInputIntents.get(input)||captureUploadIntent(forceVault);uploadInputIntents.delete(input);finishUploadPicker();return intent}
// Mobile browsers may offer the photo library for a generic file input. Keep
// the upload intent explicit so files and folders are not accidentally routed
// through the media picker.
function openMobileUploadMenu(anchor){
 const folderAction=`<button type="button" id="mobileUploadFolder">${esc(t('tip.uploadFolder'))}</button>`;
 rowMenu(`<p class="row-menu-title">${esc(t('action.upload'))}</p><div class="row-menu-items"><button type="button" id="mobileUploadFiles">${esc(t('tip.upload'))}</button>${folderAction}<button type="button" id="mobileUploadMedia">${esc(t('tip.uploadMedia'))}</button></div>`,anchor);
 const trigger=selector=>{closeRowMenu();armUploadInput($(selector))?.click()};
 $('#mobileUploadFiles').onclick=()=>trigger('#fileInput');
 $('#mobileUploadFolder')?.addEventListener('click',()=>openFolderUploadChooser());
 $('#mobileUploadMedia').onclick=()=>trigger('#mediaInput');
}
function openMobileUploadChooser(anchor){
 if(window.matchMedia?.('(max-width:768px)').matches){openMobileUploadMenu(anchor);return}
 armUploadInput($('#fileInput'))?.click();
}
const mobileFileUploadLabel=$('#fileInput')?.closest('label');
mobileFileUploadLabel?.addEventListener('click',event=>{
 if(!window.matchMedia?.('(max-width:768px)').matches||event.target instanceof HTMLInputElement)return;
 event.preventDefault();event.stopPropagation();openMobileUploadMenu(mobileFileUploadLabel);
});
$('#mobileUpload').onclick=()=>openMobileUploadChooser($('#mobileUpload'));
for(const input of [$('#fileInput'),$('#mediaInput'),$('#folderInput')])input?.addEventListener('click',event=>armUploadInput(event.currentTarget));
function defaultFileUpload(e){const intent=takeUploadIntent(e.target),files=[...e.target.files];e.target.value='';uploadSelectedFiles(files,false,intent)}
function uploadDestinationPath(file,destination){const relative=file.webkitRelativePath||'';if(!relative||!relative.includes('/'))return destination.path;const parent=relative.split('/').slice(0,-1).join('/');return destination.path?destination.path+'/'+parent:parent}
function uploadConflictKey(rawPath,name){return `${rawPath}\u0000${name}`}
function uploadConflictDto(value){return exactDto(value,['conflicts'])&&Array.isArray(value.conflicts)&&value.conflicts.every(item=>item&&Object.keys(item).length===3&&typeof item.path==='string'&&typeof item.name==='string'&&['file','directory','symlink'].includes(item.kind))}
function uploadConflictResolutionDto(value){return exactDto(value,['resolved','missing'])&&Number.isSafeInteger(value.resolved)&&value.resolved>=0&&Number.isSafeInteger(value.missing)&&value.missing>=0}
async function findUploadConflicts(files,destination){
 const entries=files.map(file=>({path:uploadDestinationPath(file,destination),name:file.name}));
 const value=await post('/api/v2/uploads/conflicts',{v:1,scope:destination.scope,entries},{sessionGeneration:destination.generation});
 if(!uploadConflictDto(value))throw Error(t('upload.duplicateFailed'));
 const unique=new Map();for(const item of value.conflicts)unique.set(uploadConflictKey(item.path,item.name),item);
 return {entries,conflicts:[...unique.values()]};
}
function chooseUploadConflictPolicy(conflicts,canOverwrite){
 return new Promise(resolve=>{
  const sample=conflicts.slice(0,12).map(item=>`<li>${esc(item.path?item.path+'/'+item.name:item.name)}${item.kind==='directory'?` · ${esc(t('item.folder'))}`:''}</li>`).join('');
  const more=conflicts.length>12?`<li>${esc(t('upload.duplicateMore',conflicts.length-12))}</li>`:'';
  modal(`<h2 id="modalTitle">${esc(t('upload.duplicateTitle'))}</h2><p>${esc(t('upload.duplicateSummary',conflicts.length))}</p><p class="muted">${esc(t('upload.duplicateHint'))}</p><ul class="upload-conflict-list">${sample}${more}</ul><div class="modal-actions">${canOverwrite?`<button type="button" id="uploadDuplicateOverwrite" class="lime">${esc(t('upload.overwriteAll'))}</button>`:''}<button type="button" id="uploadDuplicateSkip">${esc(t('upload.skipAll'))}</button><button type="button" id="uploadDuplicateCancel">${esc(t('upload.duplicateCancel'))}</button></div>`);
  const dialog=$('#modal');let settled=false;
  const finish=value=>{if(settled)return;settled=true;dialog.removeEventListener('close',onClose);if(dialog.open)dialog.close();resolve(value)};
  const onClose=()=>finish(null);dialog.addEventListener('close',onClose);
  $('#uploadDuplicateOverwrite')?.addEventListener('click',()=>finish('overwrite'));$('#uploadDuplicateSkip')?.addEventListener('click',()=>finish('skip'));$('#uploadDuplicateCancel')?.addEventListener('click',()=>finish(null));
 });
}
async function prepareNormalUpload(files,destination){
 const current=()=>uploadContextCurrent(destination);
 if(!current())return null;
 let checked;
 try{checked=await findUploadConflicts(files,destination)}
 catch(error){if(current())toast(error.message||t('upload.duplicateFailed'),true);return null}
 if(!current())return null;
 if(!checked.conflicts.length)return {files,destination};
 const policy=await chooseUploadConflictPolicy(checked.conflicts,!me.guest);
 if(!current()||!['skip','overwrite'].includes(policy))return null;
 const conflicts=new Set(checked.conflicts.map(item=>uploadConflictKey(item.path,item.name)));
 if(policy==='skip'){
  const remaining=files.filter(file=>!conflicts.has(uploadConflictKey(uploadDestinationPath(file,destination),file.name)));
  toast(t('upload.skipped',files.length-remaining.length));return remaining.length?{files:remaining,destination}:null;
 }
 try{
  const value=await post('/api/v2/uploads/conflicts/resolve',{v:1,scope:destination.scope,policy:'overwrite',entries:checked.conflicts.map(item=>({path:item.path,name:item.name}))},{sessionGeneration:destination.generation});
  if(!current())return null;
  if(!uploadConflictResolutionDto(value))throw Error(t('upload.overwriteFailed'));
 }catch(error){if(current())toast(error.message||t('upload.overwriteFailed'),true);return null}
 return {files,destination};
}
async function uploadSelectedFiles(files,forceVault=false,intent=null){
 const list=[...files].filter(file=>file&&typeof file.slice==='function');if(!list.length)return;
 const target=intent||captureUploadIntent(forceVault);
 if(!uploadContextCurrent(target))return;
 if(target.kind==='vault'){
  if(!vaultUploadContextCurrent(target)){toast(t('vault.wrongPassphrase'),true);return}
  try{
   await ShNASVault.queueVaultUploads(list,target.folder,target.key,target);
   if(vaultUploadContextCurrent(target)&&vaultBrowsePath()&&target.folder.id===vaultFolderId())loadFiles();
  }catch(error){if(vaultUploadContextCurrent(target))toast(error.message||t('upload.duplicateFailed'),true)}
  return;
 }
 if(forceVault){toast(t('vault.wrongPassphrase'),true);return}
 await upload(list,target);
}
async function readDirectoryFiles(directory,prefix='',files=[]){for await(const entry of directory.values()){const relative=prefix+entry.name;if(entry.kind==='directory'){await readDirectoryFiles(entry,relative+'/',files);continue}if(entry.kind!=='file')continue;let file=await entry.getFile();try{Object.defineProperty(file,'webkitRelativePath',{value:relative,configurable:true})}catch{try{const copy=new File([file],file.name,{type:file.type,lastModified:file.lastModified});Object.defineProperty(copy,'webkitRelativePath',{value:relative,configurable:true});file=copy}catch{}}files.push(file)}return files}
async function openFolderUploadChooser(forceVault=false){const fallback=forceVault?'#vaultFolderInput':'#folderInput',intent=captureUploadIntent(forceVault);closeRowMenu();if(typeof window.showDirectoryPicker!=='function'){toast(t('upload.folderPickerUnsupported'),true);armUploadInput($(fallback),forceVault,intent)?.click();return}markUploadPicker();try{const directory=await window.showDirectoryPicker({mode:'read'}),files=await readDirectoryFiles(directory,directory.name+'/');if(!files.length){toast(t('upload.folderEmpty'),true);return}uploadSelectedFiles(files,forceVault,intent)}catch(error){if(error?.name==='AbortError')return;toast(t('upload.folderPickerFailed'),true)}finally{finishUploadPicker()}}
const folderUploadLabel=$('#folderInput')?.closest('label');
folderUploadLabel?.addEventListener('click',event=>{if(event.target instanceof HTMLInputElement)return;event.preventDefault();event.stopPropagation();openFolderUploadChooser()});
// Without the original file we can still finish an upload the server already holds.
async function resolveWithoutFile(u){
 if(!u.id||!u.url){u.status='failed';u.error=t('upload.err.noHandle');renderUploads();return}
 u.status='verifying';u.error='';renderUploads();
 try{
  const status=await uploadStatus(u);
  if(['expired','revoked'].includes(status.state)){terminalUpload(u,status.state);return}
  if(status.state==='complete'){completeUpload(u);return}
  u.offset=status.received_bytes;
  u.percent=u.status==='done'?100:Math.min(99,u.size?Math.floor(u.offset/u.size*100):99);
  if(u.offset>=u.size){u.completionPending=true;await startUpload(u);return}
  u.status='failed';u.error=t('upload.err.noHandle');
 }catch(e){u.status='failed';u.error=e.message}
 finally{renderUploads();pumpUploads()}
}
function uploadStatusUrl(id,parts=false){return `/api/v2/uploads/resumable/${encodeURIComponent(id)}${parts?'?parts=1':''}`}
const UPLOAD_STATES=new Set(['created','uploading','complete','expired','revoked']);
function uploadStatusDto(d,u){
 const base=d&&d.id===u.id&&Number.isSafeInteger(d.received_bytes)&&d.total_bytes===u.size&&Number.isSafeInteger(d.expires)&&d.expires>0&&d.received_bytes>=0&&d.received_bytes<=u.size&&UPLOAD_STATES.has(d.state);
 if(!base)return false;
 if(Object.hasOwn(d,'part_size'))return exactDto(d,['id','received_bytes','total_bytes','state','expires','part_size','received_parts'])&&Number.isSafeInteger(d.part_size)&&d.part_size>=0&&Array.isArray(d.received_parts)&&d.received_parts.every(index=>Number.isSafeInteger(index)&&index>=0);
 return exactDto(d,['id','received_bytes','total_bytes','state','expires']);
}
function terminalUpload(u,state){forgetUpload(u);u.terminal=true;u.file=null;u.needsFile=false;u.completionPending=false;u.status=state==='expired'?'expired':'revoked';u.error=t(state==='expired'?'upload.err.expired':'upload.err.revoked')}
function completeUpload(u){forgetUpload(u);u.percent=100;u.offset=u.size;u.speedBps=0;u.speedUpdatedAt=0;u.status='done';u.error='';u.file=null;u.guestFilePassword='';u.needsFile=false;u.completionPending=false;scheduleUploadBatchRefresh()}
async function uploadStatus(u){const d=await uploadJson(uploadStatusUrl(u.id,!!u.partSize));if(!uploadStatusDto(d,u))throw Error(t('upload.err.badStatus'));u.expires=d.expires;if(Object.hasOwn(d,'part_size')){u.partSize=d.part_size;u.receivedParts=d.received_parts||[]}return d}
async function syncUploadOffset(u){const status=await uploadStatus(u);u.offset=status.received_bytes;u.percent=u.status==='done'?100:Math.min(99,u.size?Math.floor(u.offset/u.size*100):99);return status}
function pendingCompletion(u,message=''){u.completionPending=true;u.needsFile=false;u.status='pending';u.error=message||t('upload.err.publishing')}
const MIB=1024*1024;
function uploadTransportPlan(file){
 const connection=navigator.connection||{},mobile=matchMedia('(max-width:768px)').matches,memory=Number(navigator.deviceMemory)||0,downlink=Number(connection.downlink)||0,saveData=!!connection.saveData;
 let partSize=8*MIB,parallel=2;
 if(!mobile&&!saveData&&(memory===0||memory>=8)){partSize=16*MIB;parallel=3}
 if(!mobile&&!saveData&&file.size>=1024*MIB&&downlink>=80&&(memory===0||memory>=8)){partSize=32*MIB;parallel=3}
 if(saveData||['slow-2g','2g'].includes(connection.effectiveType)||(memory>0&&memory<=2)){partSize=4*MIB;parallel=1;}
 if(file.size<=partSize)parallel=1;
 return {partSize,parallel};
}
const UPLOAD_CREATE_RETRY_LIMIT=8,UPLOAD_CREATE_TRANSIENT_STATUS=new Set([408,425,429,500,502,503,504,520,521,522,523,524]);
function uploadCreateRetryable(error){return !navigator.onLine||error?.networkFailure||error?.code==='operation-failed'||UPLOAD_CREATE_TRANSIENT_STATUS.has(Number(error?.status||0))}
async function createUploadSession(u,body){
 for(let attempt=0;;attempt++){
  try{return await uploadPost('/api/v2/uploads/resumable',body,{signal:u.controller.signal})}
  catch(error){
   if(error?.name==='AbortError'||attempt>=UPLOAD_CREATE_RETRY_LIMIT||!uploadCreateRetryable(error))throw error;
   u.status='retrying';u.error=t('upload.err.retrying',attempt+1);renderUploads();
   await new Promise(resolve=>setTimeout(resolve,Math.min(12000,500*2**attempt)));
   u.status='uploading';u.error='';renderUploads();
  }
 }
}
function parallelUploadRetryable(error){return uploadCreateRetryable(error)||!error?.code||['upload-part-busy','upload-session-not-ready'].includes(error.code)}
async function uploadParallelParts(u,status){
 const partSize=Number(status.part_size),partCount=Math.ceil(u.size/partSize),received=new Set(status.received_parts||[]),missing=[];
 for(let index=0;index<partCount;index++)if(!received.has(index))missing.push(index);
 let completed=status.received_bytes||0,cursor=0;const started=performance.now(),startedBytes=completed;
 u.offset=completed;u.percent=u.size?Math.floor(completed/u.size*100):100;refreshUploadProgress(u);
 async function sendPart(index){
  const start=index*partSize,end=Math.min(u.size,start+partSize);let attempt=0;
  for(;;){
   if(u.controller?.signal.aborted)throw Object.assign(Error('aborted'),{name:'AbortError'});
   const slice=await readSlice(u,u.file,start,end);
   try{
    await uploadRequest(`${u.url}?part=${index}`,{method:'PUT',body:slice,signal:u.controller.signal,headers:{'Content-Type':'application/octet-stream','Content-Range':`bytes ${start}-${end-1}/${u.size}`}});
    if(!received.has(index)){received.add(index);completed+=end-start}
    const elapsed=Math.max(.05,(performance.now()-started)/1000);u.speedBps=Math.max(0,completed-startedBytes)/elapsed;u.speedUpdatedAt=Date.now();u.offset=completed;u.percent=u.size?Math.floor(completed/u.size*100):100;refreshUploadProgress(u);return;
   }catch(error){
    if(error?.name==='AbortError')throw error;
    if(++attempt>8||!parallelUploadRetryable(error))throw error;
    u.status='retrying';u.error=t('upload.err.retrying',attempt);renderUploads();await new Promise(resolve=>setTimeout(resolve,Math.min(12000,500*2**(attempt-1))));u.status='uploading';u.error='';renderUploads();
   }
  }
 }
 async function worker(){for(;;){const position=cursor++;if(position>=missing.length)return;await sendPart(missing[position])}}
 const workers=Array.from({length:Math.min(Math.max(1,u.partParallel||2),missing.length)},()=>worker()),results=await Promise.allSettled(workers),failed=results.find(result=>result.status==='rejected');
 if(failed)throw failed.reason;u.offset=u.size;u.percent=100;refreshUploadProgress(u);
}
async function finalizeUploadSession(u){
 const timeout=setTimeout(()=>{u.finalizationTimedOut=true;u.controller?.abort()},15000);let completed;
 try{completed=await uploadPost('/api/v2/uploads/resumable/complete',{v:1,id:u.id},{signal:u.controller.signal})}finally{clearTimeout(timeout)}
 if(!exactDto(completed,['id','state','path'])||completed.id!==u.id||completed.state!=='complete'||typeof completed.path!=='string')throw Error(t('upload.err.badComplete'));
 return completed;
}
async function startUpload(u){return window.ShNASTransferUpload.start(u);}

const SLICE_READ_BUDGET_MS=180000;
class SliceStalled extends Error{}
// Reading one byte is enough to make iOS start the iCloud download; waiting for it
// to finish here is what lets the photo upload straight from the picker.
async function materialiseFile(u){
 const deadline=Date.now()+SLICE_READ_BUDGET_MS;
 let wait=350,announced=false;
 for(;;){
  if(u.controller?.signal.aborted)return false;
  let ready=false;
  try{
   const probe=await u.file.slice(0,Math.min(u.file.size,1)).arrayBuffer();
   ready=u.file.size===0||probe.byteLength===1;
  }catch{ready=false}
  if(ready){
   // The placeholder can report a different length than the original, so trust
   // the handle only after it is readable.
   if(u.file.size!==u.size){u.size=u.file.size;u.offset=0}
   if(announced){u.status='uploading';u.error='';renderUploads()}
   return true;
  }
  if(Date.now()>=deadline){u.status='failed';u.error=t('upload.err.icloudTimeout');renderUploads();return false}
  if(!announced){announced=true;u.status='fetching';u.error=t('upload.err.icloud');renderUploads()}
  await new Promise(resolve=>setTimeout(resolve,wait));
  wait=Math.min(3000,Math.round(wait*1.6));
 }
}
// iOS keeps iCloud photos off-device under "Optimize iPhone Storage". Picking one
// starts a download, and until it lands every read either throws or returns a
// short buffer. Waiting through that here is what makes the photo upload directly
// instead of forcing the user to open Photos and download it first.
async function readSlice(u,file,start,end){
 const deadline=Date.now()+SLICE_READ_BUDGET_MS;
 let wait=350,announced=false;
 for(;;){
  try{
   const buffer=await file.slice(start,end).arrayBuffer();
   if(buffer.byteLength===end-start){
    if(announced){u.status='uploading';u.error='';renderUploads()}
    return buffer;
   }
  }catch(error){
   // NotReadableError and NotFoundError are exactly what a pending iCloud
   // download looks like; anything else is a real failure.
   if(!['NotReadableError','NotFoundError','SecurityError'].includes(error.name)&&Date.now()>=deadline)throw error;
  }
  if(Date.now()>=deadline)throw new SliceStalled(t('upload.err.icloudTimeout'));
  if(!announced){announced=true;u.status='fetching';u.error=t('upload.err.icloud');renderUploads()}
  if(u.controller?.signal.aborted)throw Object.assign(Error('aborted'),{name:'AbortError'});
  await new Promise(resolve=>setTimeout(resolve,wait));
  wait=Math.min(3000,Math.round(wait*1.6));
 }
}
function queueUploads(files,passwords=new Map(),destination=null){
 const snapshot=destination||{scope,path,generation:sessionGeneration,ownerId:me?.id||'',retain:retainSeconds};if(!uploadContextCurrent(snapshot))return;const wasEmpty=!uploads.length;uploadPanelDismissed=false;
 setUploadPanelDismissed(false);
 const folderPath=file=>uploadDestinationPath(file,snapshot);
 const added=files.map(file=>({file,name:file.name,size:file.size,type:file.type,...snapshot,path:folderPath(file),id:'',key:crypto.randomUUID(),partSize:0,partParallel:1,receivedParts:[],offset:0,percent:0,speedBps:0,speedUpdatedAt:0,status:'queued',error:'',retain:(snapshot.scope==='shared'?snapshot.retain:0),guestFilePassword:passwords.get(file)||'',completionPending:false,needsFile:false}));
 uploads.push(...added);added.forEach(persistUpload);
 if(wasEmpty)setUploadPanelExpanded(true);
 renderUploads();pumpUploads();
}
function guestUploadPasswordGroups(files){
 const groups=[],folders=new Map();
 for(const file of files){
  const relative=typeof file.webkitRelativePath==='string'?file.webkitRelativePath:'',parts=relative.split('/').filter(Boolean),folderName=parts.length>1?parts[0]:'';
  if(!folderName){groups.push({name:file.name,folder:false,files:[file]});continue}
  let group=folders.get(folderName);if(!group){group={name:folderName,folder:true,files:[]};folders.set(folderName,group);groups.push(group)}group.files.push(file);
 }
 return groups;
}
async function collectGuestUploadPasswords(files){
 const passwords=new Map();
 for(const group of guestUploadPasswordGroups(files)){const password=await guestFilePasswordForm(group.name,true,group.folder);if(password===null)return null;for(const file of group.files)passwords.set(file,password)}
 return passwords;
}
async function upload(files,destination=null){
 const list=[...files];destination=destination||{kind:'file',scope,path,generation:sessionGeneration,ownerId:me?.id||'',retain:retainSeconds};
 if(!list.length||!uploadContextCurrent(destination))return;
 // The unencrypted route never takes a file meant for an encrypted folder.
 if(destination.scope==='home'&&vaultFolderId(destination.path)){toast(t('vault.wrongPassphrase'),true);return}
 const prepared=await prepareNormalUpload(list,destination);
 if(!uploadContextCurrent(destination)||!prepared?.files?.length)return;
 const selected=prepared.files;
 if(!me.guest){queueUploads(selected,new Map(),prepared.destination);return}
 const passwords=await collectGuestUploadPasswords(selected);
 if(!uploadContextCurrent(destination)||!passwords)return;
 queueUploads(selected,passwords,prepared.destination);
}
// Small, one-part files use one slot. Parallel/large files use two, preserving
// the previous maximum of three concurrent high-bandwidth transfers.
const UPLOAD_CONCURRENCY=6,UPLOAD_BATCH_REFRESH_MS=1000;
let uploadBatchRefreshTimer=0,uploadBatchRefreshPending=false;
function normalUploadQueueBusy(){return uploads.some(u=>u.kind!=='vault'&&['queued','uploading','verifying','fetching','retrying'].includes(u.status))}
function scheduleUploadBatchRefresh(immediate=false){uploadBatchRefreshPending=true;if(uploadBatchRefreshTimer&&!immediate)return;if(uploadBatchRefreshTimer)clearTimeout(uploadBatchRefreshTimer);uploadBatchRefreshTimer=setTimeout(()=>{uploadBatchRefreshTimer=0;if(!uploadBatchRefreshPending)return;uploadBatchRefreshPending=false;if(currentPage==='files'){loadFiles();loadQuota()}},immediate?100:UPLOAD_BATCH_REFRESH_MS)}
function uploadConcurrencyCost(u){
 if(u?.kind==='vault'||!u?.file)return 1;
 return uploadTransportPlan(u.file).parallel>1?2:1;
}
function pumpUploads(){
 let active=uploads.filter(x=>['uploading','verifying','fetching','retrying'].includes(x.status)).reduce((slots,x)=>slots+uploadConcurrencyCost(x),0),vaultActive=uploads.filter(x=>x.kind==='vault'&&['uploading','verifying','retrying'].includes(x.status)).length;
 for(const u of uploads){
  if(active>=UPLOAD_CONCURRENCY)break;if(u.status!=='queued'||u.generation!==sessionGeneration||!u.file||u._transferRun)continue;
  const cost=uploadConcurrencyCost(u);if(active+cost>UPLOAD_CONCURRENCY)continue;
  if(u.kind==='vault'){if(vaultActive>=VAULT_UPLOAD_FILE_CONCURRENCY)continue;vaultActive++;active+=cost;startVaultUploadJob(u)}else{active+=cost;startUpload(u)}
 }
 if(!normalUploadQueueBusy()&&uploadBatchRefreshPending)scheduleUploadBatchRefresh(true);
 if(!vaultUploadQueueBusy()){if(vaultBatchRefreshFolders.size)window.ShNASVault?.scheduleVaultBatchRefresh('',true);window.ShNASVault?.startVaultUploadThumbnailDrain()}
}
function resumeUploadsAfterOnline(){
 for(const u of uploads){
  if(u.generation!==sessionGeneration||u.terminal||!u.file)continue;
  if(u.status==='offline'){u.status='queued';u.error=''}
 }
 renderUploads();pumpUploads();
}
function navigateHome(){window.ShNASPhotoLibrary.leave(false);lockVault(false);scope='home';path='';selected.clear();$('#search').value='';setPage('files');$$('[data-scope]').forEach(x=>x.setAttribute('aria-selected',String(x.dataset.scope==='home')));$('#scopeLabel').textContent='PRIVATE VAULT';syncRoute();loadFiles();loadQuota()}
function scopeAccess(){if(!scope.startsWith('team:'))return 'write';const folder=teamFolders.find(f=>'team:'+f.id===scope);return folder?folder.access:'write'}function applyScopeAccess(){syncRetentionBar();const readOnly=scopeAccess()==='read';for(const id of ['#newFolder','#deleteSelected'])$(id)?.classList.toggle('hidden',readOnly);for(const node of $$('.upload'))node.classList.toggle('hidden',readOnly||!capabilities.resumable_upload);$('#readOnlyBadge')?.classList.toggle('hidden',!readOnly)}function selectScope(next,focus=false){const library=window.ShNASPhotoLibrary.active();scope=next;if(library)window.ShNASPhotoLibrary.follow();else galleryLibrary='';path='';selected.clear();$$('[data-scope]').forEach(x=>{const active=x.dataset.scope===scope;x.setAttribute('aria-selected',String(active));x.tabIndex=active?0:-1});$('#fileList').setAttribute('aria-labelledby',scope.startsWith('team:')?'fileHeading':`scope-${scope}`);const folder=teamFolders.find(f=>'team:'+f.id===scope);$('#scopeLabel').textContent=folder?folder.name.toUpperCase():(scope==='home'?'PRIVATE VAULT':'SHARED ARCHIVE');applyScopeAccess();if(currentPage==='trash')renderTrashScopes();if(focus)$(`[data-scope="${scope}"]`)?.focus();syncRoute(true);if(currentPage==='trash')loadTrash();else{loadFiles();loadQuota()}}function bindScopeTabs(){$$('[data-scope]').forEach(b=>{b.onclick=()=>selectScope(b.dataset.scope);b.onkeydown=e=>{if(e.key==='Enter'||e.key===' '){e.preventDefault();selectScope(e.currentTarget.dataset.scope,true);return}if(!['ArrowLeft','ArrowRight','Home','End'].includes(e.key))return;e.preventDefault();const tabs=$$('#scopeTabs [data-scope]'),index=tabs.indexOf(e.currentTarget),target=e.key==='Home'?0:e.key==='End'?tabs.length-1:(index+(e.key==='ArrowRight'?1:tabs.length-1))%tabs.length;selectScope(tabs[target].dataset.scope,true)}})}bindScopeTabs();$('#emptyUpload')?.addEventListener('click',()=>$('#fileInput')?.click());$('#emptyNewFolderAction')?.addEventListener('click',()=>$('#newFolder')?.click());$('#refreshFiles')?.addEventListener('click',()=>{const button=$('#refreshFiles');button.disabled=true;button.setAttribute('aria-busy','true');Promise.allSettled([loadFiles(),loadQuota()]).finally(()=>{button.disabled=false;button.removeAttribute('aria-busy')})});$('#search').oninput=event=>{invalidateSearch();if(searchComposing||event.isComposing)return;if(!$('#search').value.trim()){exitSearch();return;}searchTimer=setTimeout(headerSearch,280)};
$('#search').addEventListener('compositionstart',()=>{searchComposing=true;invalidateSearch();});
$('#search').addEventListener('compositionend',()=>{searchComposing=false;invalidateSearch();searchTimer=setTimeout(headerSearch,120);});
/** The first time a page is opened its parts would push each other around as they arrive. They are shown
    together instead, or after a moment, whichever comes first. */
function showTogether(node,parts){
 if(node.dataset.ready)return;
 node.dataset.ready='1';node.dataset.settling='1';
 void Promise.race([Promise.allSettled(parts),new Promise(resolve=>setTimeout(resolve,500))]).then(()=>requestAnimationFrame(()=>delete node.dataset.settling));
}
function setPage(page){const previousPage=currentPage;const admin=page==='admin',trash=page==='trash',settings=page==='settings',calendar=page==='calendar',contacts=page==='contacts';if(admin&&me?.role!=='admin')return;if(me?.guest&&page!=='files')return;if(calendar&&!capabilities.calendar)return;if(contacts&&!capabilities.contacts)return;if(page==='nas'&&!capabilities.federation)return;if(page!==currentPage){invalidateSearch();clearSearchSurface();window.ShNASGallery?.reset();}if(page!=='files')lockVault(false);$('#filesPage').classList.toggle('hidden',page!=='files');$('#trashPage').classList.toggle('hidden',!trash);$('#adminPage').classList.toggle('hidden',!admin);$('#settingsPage').classList.toggle('hidden',!settings);$('#appcenterPage')?.classList.toggle('hidden',page!=='appcenter');$('#calendarPage')?.classList.toggle('hidden',!calendar);$('#contactsPage')?.classList.toggle('hidden',!contacts);$('#nasPage').classList.toggle('hidden',page!=='nas');currentPage=page;if(page==='appcenter')void withTools(page,()=>{window.ShNASAppCenter.load();window.shnasComponents.load()});else window.ShNASAppCenter?.leave();$('#title').dataset.i18n='page.'+page;$('#title').textContent=t('page.'+page);syncDocumentTitle();$$('[data-page]').forEach(x=>{const active=x.dataset.page===page;x.classList.toggle('active',active);x.setAttribute('aria-current',active?'page':'false')});window.ShNASPhotoLibrary?.sync();if(admin){showTogether($('#adminPage'),[loadUsers(),loadDashboard(),loadAdvisor()]);loadAudit();loadSignups();loadPasswordResets();loadGroups();loadBackups();loadMonitor();void withTools(page,()=>window.shnasSystemUpdate.load());loadDisks();loadPools();void dispatchUI('nfs','ShNASNfs','load',[]);void dispatchUI('tv','ShNASTv','load',[]);void dispatchUI('links','ShNASLinks','load',[]);loadFeatures();loadGuestAccess();loadSharedQuota();loadRetention();loadOidcAdmin();loadLdapAdmin();loadApps();loadAntivirus()}if(trash){renderTrashScopes();loadTrash()}if(calendar)loadCalendar();if(contacts)loadContacts();if(page==='nas')void dispatchUI('nas','ShNASOtherNas','load',[]);if(settings){showTogether($('#settingsPage'),[loadSettings(),me?.guest?null:loadSecurity()]);if(!me?.guest){loadSnapshots();loadMyTeams();loadActivity()}}$$('.files-only').forEach(node=>node.classList.toggle('hidden',page!=='files'));syncRetentionBar();if(page!=='files')$('#inspector')?.classList.add('hidden');else if(!me?.guest&&localStorage.getItem(CAPACITY_KEY)==='1')$('#inspector')?.classList.remove('hidden');window.ShNASUIDetails?.sync();setDrawer(false);syncRoute();syncVaultHomeAction();if(previousPage!==page)window.ShNASUX?.enter($('#'+page+'Page'));if(previousPage!==page&&page==='files'&&gallery&&!vaultBrowsePath())void loadGallery();}
$$('[data-page]').forEach(b=>b.onclick=()=>{if(b.dataset.page==='files'&&currentPage==='files'&&window.ShNASPhotoLibrary.leave())return;setPage(b.dataset.page)});$('#home').onclick=navigateHome;
async function loadUsers(...args){return dispatchAdminUI('loadUsers',args);}
$('#closeModal').onclick=()=>$('#modal').close();
// Only a genuine click that starts on the backdrop closes the dialog. A text
// selection in an input can finish over the backdrop, so checking click.target
// alone would close the quota/permission form while the user is selecting text.
let modalPointerTarget=null;
function modalPointOutside(event){const dialog=$('#modal'),r=dialog.getBoundingClientRect();return event.target===dialog&&Number.isFinite(event.clientX)&&Number.isFinite(event.clientY)&&(event.clientX<r.left||event.clientX>r.right||event.clientY<r.top||event.clientY>r.bottom)}
$('#modal').addEventListener('pointerdown',event=>{modalPointerTarget=modalPointOutside(event)?event.target:null});
$('#modal').addEventListener('pointercancel',()=>{modalPointerTarget=null});
$('#modal').addEventListener('click',event=>{
 if(modalPointerTarget===$('#modal')&&modalPointOutside(event))$('#modal').close();
 modalPointerTarget=null;
});
const drawerMedia=matchMedia('(max-width:768px)');function setDrawer(open){const mobile=drawerMedia.matches,rail=$('#rail'),shown=mobile&&open;if(shown)drawerFocus=document.activeElement;rail.classList.toggle('open',shown);rail.inert=mobile&&!shown;rail.setAttribute('aria-hidden',String(mobile&&!shown));$('#menu').setAttribute('aria-expanded',String(shown));$('#menu').setAttribute('aria-label',t(shown?'tip.menuClose':'tip.menu'));const scrim=$('#scrim');if(scrim){scrim.hidden=!shown;scrim.classList.toggle('open',shown)}document.body.classList.toggle('drawer-open',shown);if(shown)rail.querySelector('button')?.focus();else if(drawerFocus){drawerFocus.focus();drawerFocus=null}}$('#menu').onclick=()=>setDrawer(!$('#rail').classList.contains('open'));$('#scrim').onclick=()=>setDrawer(false);drawerMedia.addEventListener('change',()=>setDrawer(false));document.addEventListener('keydown',e=>{if(e.key==='Escape'&&drawerMedia.matches)setDrawer(false)});setDrawer(false);$('#viewToggle').onclick=()=>{grid=!grid;$('#fileList').classList.toggle('grid',grid);$('#viewToggle').setAttribute('aria-pressed',String(grid));setIcon('#viewToggle',grid?'i-list':'i-grid');setTip('#viewToggle',grid?'tip.listView':'tip.gridView');if(vaultBrowsePath())renderFiles()};async function signOut(){const generation=sessionGeneration;try{await post('/api/v2/logout',{}, {sessionGeneration:generation})}catch(e){if(generation===sessionGeneration)toast(e.message,true)}finally{if(generation===sessionGeneration){showLogin();toast(t('toast.signedOut'))}}}
// The header avatar carries identity plus the few account-level commands.
let mentionUnread=0,mentionRefreshPromise=null;
function mentionScope(namespace){if(namespace==='shared'||namespace?.startsWith('team:'))return namespace;if(namespace===`home:${me?.id}`)return 'home';return ''}
async function refreshMentionCount(){
 if(!me||me.guest||mentionRefreshPromise)return mentionRefreshPromise;
 mentionRefreshPromise=json('/api/v2/mentions?unread=1&limit=1').then(data=>{mentionUnread=Number(data.unread)||0;const button=$('#accountMenu');if(button){let badge=button.querySelector('.account-mention-badge');if(mentionUnread&&!badge){badge=document.createElement('span');badge.className='account-mention-badge';button.append(badge)}if(badge){badge.textContent=mentionUnread>99?'99+':String(mentionUnread);badge.classList.toggle('hidden',!mentionUnread)}}}).catch(()=>{}).finally(()=>{mentionRefreshPromise=null});return mentionRefreshPromise;
}
async function openMentionInbox(){
 modal(`<h2 id="modalTitle">${esc(t('mentions.title'))}</h2><p class="muted">${esc(t('comments.loading'))}</p>`);
 try{
  const data=await json('/api/v2/mentions?unread=1&limit=100'),items=data.mentions||[];mentionUnread=Number(data.unread)||0;
  $('#modalBody').innerHTML=`<h2 id="modalTitle">${esc(t('mentions.title'))}</h2><div class="mention-inbox">${items.map(item=>`<article><header><b>@${esc(item.author?.username||t('label.unknown'))}</b><time>${esc(commentTime(item.comment_created))}</time></header><p>${esc(item.body||'').replace(/\n/g,'<br>')}</p><small>${esc(item.path)}</small><button type="button" data-mention-open="${esc(item.comment_id)}" data-mention-scope="${esc(item.scope_namespace)}" data-mention-path="${esc(item.path)}">${esc(t('mentions.open'))}</button></article>`).join('')||`<p class="muted">${esc(t('mentions.empty'))}</p>`}</div>${items.length?`<div class="modal-actions"><button id="mentionsMarkAll" type="button">${esc(t('mentions.markAll'))}</button></div>`:''}`;
  for(const button of $$('#modalBody [data-mention-open]'))button.onclick=async()=>{await post('/api/v2/mentions/read',{v:1,comment_id:button.dataset.mentionOpen}).catch(()=>{});const next=mentionScope(button.dataset.mentionScope);if(next){$('#modal').close();setPage('files');selectScope(next);path=button.dataset.mentionPath.split('/').slice(0,-1).join('/');syncRoute(true);loadFiles()}refreshMentionCount()};
  if($('#mentionsMarkAll'))$('#mentionsMarkAll').onclick=async()=>{await post('/api/v2/mentions/read',{v:1});mentionUnread=0;$('#modal').close();refreshMentionCount()};
 }catch(error){$('#modalBody').innerHTML=`<h2 id="modalTitle">${esc(t('mentions.title'))}</h2><p class="error">${esc(error.message)}</p>`}
}
function accountLabel(){return me?.profile?.display_name||me?.username||''}
function accountInitials(){
 const label=accountLabel().trim();
 if(!label)return '—';
 const words=label.split(/\s+/).filter(Boolean);
 const letters=words.length>1?words[0][0]+words[1][0]:label.slice(0,2);
 return letters.toLocaleUpperCase();
}
function renderAccountButton(){
 const button=$('#accountMenu');
 if(!button)return;
 $('#accountInitials').textContent=accountInitials();
 const label=accountLabel();
 button.dataset.tip=label?t('tip.accountOf',label):t('tip.account');
 button.setAttribute('aria-label',button.dataset.tip);
 if(!me?.guest)queueMicrotask(refreshMentionCount);
}
function openAccountMenu(anchor){
 const guest=!!me?.guest;
 const quota=(!guest&&me?.quota_bytes)?`${fmt(me.usage_bytes||0)} / ${fmt(me.quota_bytes)}`:'';
 rowMenu(`<p class="row-menu-title">${esc(guest?t('guest.title'):accountLabel())}${quota?` · ${esc(quota)}`:''}</p>`
  +`<div class="row-menu-items">`
  +(guest?'':`<button id="accountMentions">${esc(t('mentions.account',mentionUnread))}</button>`)
  +(guest?`<button id="accountLogin">${esc(t('action.login'))}</button>`:`<button id="accountSettings">${esc(t('account.settings'))}</button>`)
  +(guest?'':`<button id="accountPassword">${esc(t('settings.changePassword'))}</button>`)
  +(!guest&&me?.role==='admin'?`<button id="accountAdmin">${esc(t('page.admin'))}</button>`:'')
  +`<button id="accountSignOut" class="danger">${esc(t('action.logout'))}</button>`
  +`</div>`,anchor);
 if($('#accountSettings'))$('#accountSettings').onclick=()=>{closeRowMenu();setPage('settings')};
 if($('#accountLogin'))$('#accountLogin').onclick=()=>{closeRowMenu();void closeAnonymousSharedSession()};
 if($('#accountMentions'))$('#accountMentions').onclick=()=>{closeRowMenu();openMentionInbox()};
 if($('#accountPassword'))$('#accountPassword').onclick=()=>{closeRowMenu();openPasswordChange()};
 if($('#accountAdmin'))$('#accountAdmin').onclick=()=>{closeRowMenu();setPage('admin')};
 $('#accountSignOut').onclick=()=>{closeRowMenu();signOut()};
}
$('#accountMenu').onclick=event=>openAccountMenu(event.currentTarget);
async function refreshGuestOffer(){
 const button=$('#guestLogin');
 if(!button)return;
 try{
  const response=await fetch('/api/v2/security/policy',{cache:'no-store'});
  const d=await response.json();
  button.classList.toggle('hidden',!d.guest_access);
 }catch{button.classList.add('hidden')}
}
$('#guestLogin').onclick=async()=>{
 $('#loginError').textContent='';
 anonymousSharedOpening=true;
 try{
  const d=await post('/api/v2/guest',{});
  csrf=d.csrf;
  await boot();
 }catch(e){anonymousSharedOpening=false;$('#loginError').textContent=e.message}
};function showSignupGate(show){
 $('#loginForm').classList.toggle('hidden',show);
 $('#signupForm').classList.toggle('hidden',!show);
 $('#signupError').textContent='';
 $('#loginError').textContent='';
 if(show)$('#signupUsername').focus();else $('#username').focus();
}
let passwordPolicy=null;
async function loadPasswordPolicy(){
 if(passwordPolicy)return passwordPolicy;
 try{
  const response=await fetch('/api/v2/security/policy',{cache:'no-store'});
  if(response.ok)passwordPolicy=await response.json();
 }catch(e){passwordPolicy=null}
 return passwordPolicy;
}
function renderPolicyHint(selector){
 const hint=$(selector);
 if(!hint)return;
 loadPasswordPolicy().then(policy=>{
  if(policy&&policy.min_length)hint.textContent=t('password.requirement',policy.min_length,policy.classes);
 });
}
$('#showSignup').onclick=()=>{showSignupGate(true);renderPolicyHint('#signupPolicyHint')};
$('#showLoginFromSignup').onclick=()=>showSignupGate(false);
// The gate has four panels now, and exactly one is visible at a time. Toggling them
// individually drifted into states where two showed at once, so a single function owns
// which one is up.
function showGatePanel(name){
 const panels={login:'#loginForm',signup:'#signupForm',reset:'#resetRequestForm',redeem:'#resetRedeemForm'};
 Object.entries(panels).forEach(([key,selector])=>{
  const node=$(selector);if(node)node.classList.toggle('hidden',key!==name);
 });
 ['#loginError','#signupError','#resetRequestError','#resetRedeemError'].forEach(selector=>{
  const node=$(selector);if(node)node.textContent='';
 });
 const focus={login:'#username',signup:'#signupUsername',reset:'#resetUsername',redeem:'#redeemUsername'}[name];
 const target=focus?$(focus):null;if(target)target.focus();
}
const resetCta=$('#showReset');
if(resetCta)resetCta.onclick=()=>showGatePanel('reset');
const resetBack=$('#showLoginFromReset');
if(resetBack)resetBack.onclick=()=>showGatePanel('login');
const redeemBack=$('#showLoginFromRedeem');
if(redeemBack)redeemBack.onclick=()=>showGatePanel('login');
const redeemFromRequest=$('#showRedeemFromRequest');
if(redeemFromRequest)redeemFromRequest.onclick=()=>{showGatePanel('redeem');renderPolicyHint('#redeemPolicyHint')};
const resetRequestForm=$('#resetRequestForm');
if(resetRequestForm)resetRequestForm.onsubmit=async event=>{
 event.preventDefault();
 const error=$('#resetRequestError');
 if(error)error.textContent='';
 try{
  await post('/api/v2/password-reset/requests',{v:1,username:$('#resetUsername').value.trim(),reason:$('#resetReason').value.trim()});
  // Deliberately the same message whether or not the account exists: the server does
  // not disclose it, and the UI must not disclose it either.
  toast(t('reset.submitted'));
  showGatePanel('login');
 }catch(err){if(error)error.textContent=err.message}
};
const resetRedeemForm=$('#resetRedeemForm');
if(resetRedeemForm)resetRedeemForm.onsubmit=async event=>{
 event.preventDefault();
 const error=$('#resetRedeemError');
 if(error)error.textContent='';
 if($('#redeemPassword').value!==$('#redeemConfirm').value){if(error)error.textContent=t('signup.mismatch');return}
 try{
  await post('/api/v2/password-reset/redeem',{v:1,username:$('#redeemUsername').value.trim(),token:$('#redeemToken').value.trim(),new_password:$('#redeemPassword').value});
  $('#redeemToken').value='';$('#redeemPassword').value='';$('#redeemConfirm').value='';
  toast(t('reset.done'));
  showGatePanel('login');
 }catch(err){if(error)error.textContent=err.message}
};
$('#signupForm').onsubmit=async event=>{
 event.preventDefault();
 const username=$('#signupUsername').value.trim(),password=$('#signupPassword').value,confirm=$('#signupConfirm').value;
 if(password.length<8){$('#signupError').textContent=t('signup.tooShort');return}
 if(password!==confirm){$('#signupError').textContent=t('signup.mismatch');return}
 try{
  await post('/api/v2/signup',{v:1,username,password});
  $('#signupPassword').value='';$('#signupConfirm').value='';$('#signupUsername').value='';
  showSignupGate(false);
  toast(t('signup.submitted'));
 }catch(error){$('#signupError').textContent=error.message}
};
async function loadSignups(...args){return dispatchAdminUI('loadSignups',args);}
async function loadPasswordResets(...args){return dispatchAdminUI('loadPasswordResets',args);}
const CAPACITY_KEY='shnas-capacity-open';
function setCapacity(open){
 const panel=$('#inspector'),button=$('#capacityToggle');
 if(!panel||!button)return;
 panel.classList.toggle('hidden',!open);
 button.setAttribute('aria-pressed',String(open));
 localStorage.setItem(CAPACITY_KEY,open?'1':'0');
}
$('#capacityToggle').onclick=()=>setCapacity($('#inspector').classList.contains('hidden'));
$('#closeCapacity')?.addEventListener('click',()=>setCapacity(false));
setCapacity(localStorage.getItem(CAPACITY_KEY)==='1');
let teamFolders=[];
async function loadTeamFolders(){
 try{
  const d=await json('/api/v2/folders');
  teamFolders=Array.isArray(d.folders)?d.folders:[];
 }catch(e){teamFolders=[]}
 renderScopeTabs();
 renderTrashScopes();
}
function renderScopeTabs(){
 const tabs=$('#scopeTabs');
 if(!tabs)return;
 for(const stale of $$('#scopeTabs [data-team]'))stale.remove();
 for(const folder of teamFolders){
  const button=document.createElement('button');
  button.type='button';
  button.dataset.scope='team:'+folder.id;
  button.dataset.team=folder.id;
  button.setAttribute('role','tab');
  button.setAttribute('aria-controls','fileList');
  button.setAttribute('aria-selected',String(scope==='team:'+folder.id));
  button.tabIndex=scope==='team:'+folder.id?0:-1;
  button.textContent=folder.name;
  if(folder.access==='read')button.dataset.tip=t('scope.readOnly');
  tabs.append(button);
 }
 bindScopeTabs();
}
let adminUsers=[],adminGroups=[],backupTargets=[];
async function loadGroups(...args){return dispatchAdminUI('loadGroups',args);}
function openGroupMembers(groupId){
 const group=adminGroups.find(g=>g.id===groupId);
 if(!group)return;
 modal(`<h2 id="modalTitle">${esc(group.name)}</h2><div id="memberList" class="lifecycle-list"></div>`);
 const render=()=>{
  rowList('#memberList',adminUsers,u=>`<article class="lifecycle-row"><div><b>${esc(u.username)}</b>`
   +`<small>${esc(t('role.'+(u.role==='admin'?'admin':'user')))}</small></div>`
   +`<button data-toggle-member="${esc(u.id)}" aria-pressed="${group.members.includes(u.id)}">`
   +`${esc(group.members.includes(u.id)?t('admin.remove'):t('admin.add'))}</button></article>`);
  $$('[data-toggle-member]').forEach(b=>b.onclick=async()=>{
   const uid=b.dataset.toggleMember,member=!group.members.includes(uid);
   try{
    await post('/api/v2/admin/groups/members',{v:1,group_id:groupId,user_id:uid,member});
    if(member)group.members.push(uid);else group.members=group.members.filter(x=>x!==uid);
    render();loadGroups();
   }catch(e){toast(e.message,true)}
  });
 };
 render();
}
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
// Save each selected file on its own, the way picking them one by one would.
// Folders cannot be written as a single file, so those still come down as a zip.
async function downloadOne(entry){
 await startFileDownload(scope,entry.path,entry.name);
 // Browsers drop rapid-fire downloads, so space them out.
 await new Promise(resolve=>setTimeout(resolve,350));
}
async function downloadArchive(paths,label,fileScope=scope){return ShNASTransferDownload.archive(paths,label,ShNASTransferDownload.context(fileScope));}

$('#downloadSelected').onclick=async()=>{
 if(!selected.size)return toast(t('select.needed'),true);
 const downloadContext=ShNASTransferDownload.context(),chosen=items.filter(entry=>selected.has(entry.path));
 const files=chosen.filter(entry=>!entry.directory&&!entry.encrypted_vault_item);
 const secureFiles=chosen.filter(entry=>entry.encrypted_vault_item);
 const folders=chosen.filter(entry=>entry.directory&&!entry.encrypted_vault);
 const secureFolders=chosen.filter(entry=>entry.encrypted_vault);
 const scopeLabel=scope==='home'?'files':scope.replace(/[^A-Za-z0-9]+/g,'-');
 try{
  if(files.length||secureFiles.length){
   toast(t('download.starting',files.length+secureFiles.length));
   await ShNASTransferDownload.selectedFiles(files,downloadContext);
   if(downloadContext.generation!==sessionGeneration||downloadContext.owner!==me?.id)return;
   for(const entry of secureFiles){
    if(downloadContext.generation!==sessionGeneration||downloadContext.owner!==me?.id)return;
    const folder=vaultFolders.find(value=>value.id===entry.vault_id),item=folder?.items?.find(value=>value.id===entry.vault_item_id),key=folder?.id===vaultMeta?.id?vaultKey:await requestVaultKey(folder);
    if(item&&key)await ShNASVault.downloadVaultItem(item,{key});
   }
  }
  if(downloadContext.generation!==sessionGeneration||downloadContext.owner!==me?.id)return;
  if(folders.length)await downloadArchive(folders.map(entry=>entry.path),scopeLabel,downloadContext.scope);
  for(const folderEntry of secureFolders){
   const folder=vaultFolders.find(value=>value.id===folderEntry.vault_id),key=folder?.id===vaultMeta?.id?vaultKey:await requestVaultKey(folder);
   if(folder&&key)await downloadVaultFolder(folder,key);
  }
  if(!files.length&&!secureFiles.length&&!folders.length&&!secureFolders.length)toast(t('select.needed'),true);
 }catch(e){toast(e.message,true)}
};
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
// Drop files or whole folders anywhere on the window, the way a cloud drive does.
(function dropZone(){
 const overlay=$('#dropOverlay');
 let depth=0;
 let localDrag=0;
 document.addEventListener('dragstart',()=>{localDrag++},true);
 document.addEventListener('dragend',()=>{localDrag=Math.max(0,localDrag-1)},true);
 // Only a drag that began outside the document can be an upload.
 const hasFiles=event=>!localDrag&&[...(event.dataTransfer?.types||[])].includes('Files');
 const show=on=>{if(overlay)overlay.classList.toggle('active',on)};
 const clear=()=>{depth=0;show(false)};
 // A directory drop only exposes its tree through the entry API.
 const readEntry=(entry,prefix)=>new Promise(resolve=>{
  if(entry.isFile){
   entry.file(file=>{
    try{Object.defineProperty(file,'webkitRelativePath',{value:prefix+file.name})}catch(e){}
    resolve([file]);
   },()=>resolve([]));
   return;
  }
  if(!entry.isDirectory){resolve([]);return}
  const reader=entry.createReader(),found=[];
  const step=()=>reader.readEntries(async batch=>{
   if(!batch.length){
    const nested=await Promise.all(found.map(child=>readEntry(child,prefix+entry.name+'/')));
    resolve(nested.flat());
    return;
   }
   found.push(...batch);
   step();
  },()=>resolve([]));
  step();
 });
 const collect=async transfer=>{
  const items=[...(transfer.items||[])];
  const entries=items.map(item=>item.webkitGetAsEntry?.()).filter(Boolean);
  if(entries.length){
   const trees=await Promise.all(entries.map(entry=>readEntry(entry,'')));
   const files=trees.flat();
   if(files.length)return files;
  }
  return [...(transfer.files||[])];
 };
 window.addEventListener('dragenter',event=>{
  if(!hasFiles(event)||isInternalDrag(event))return;
  event.preventDefault();depth++;
  if(currentPage==='files'&&scopeAccess()!=='read'&&capabilities.resumable_upload)show(true);
 });
 window.addEventListener('dragover',event=>{
  if(!hasFiles(event)||isInternalDrag(event))return;
  event.preventDefault();
  event.dataTransfer.dropEffect=capabilities.resumable_upload?'copy':'none';
 });
 window.addEventListener('dragleave',event=>{
  if(!hasFiles(event)||isInternalDrag(event))return;
  if(--depth<=0)clear();
 });
 window.addEventListener('drop',async event=>{
  if(!hasFiles(event)||isInternalDrag(event))return;
  event.preventDefault();clear();
  if(currentPage!=='files'){setPage('files')}
  if(!capabilities.resumable_upload){toast(t('toast.uploadDisabled'),true);return}
  if(scopeAccess()==='read'){toast(t('scope.readOnly'),true);return}
  // Decided now: reading a dropped folder takes a while and the view may change meanwhile.
  const intent=captureUploadIntent();
  const files=await collect(event.dataTransfer);
  if(files.length)void uploadSelectedFiles(files,false,intent);
 });
 window.addEventListener('dragend',clear);
 window.addEventListener('blur',clear);
})();
// Keyboard shortcuts stay out of text fields so typing is never intercepted.
document.addEventListener('keydown',e=>{
 if(e.defaultPrevented||e.altKey||e.metaKey||e.ctrlKey)return;
 const target=e.target;
 if(target instanceof HTMLElement&&(target.isContentEditable||['INPUT','SELECT','TEXTAREA'].includes(target.tagName)))return;
 if($('#app').classList.contains('hidden')||$('#modal').open)return;
 const shortcuts={'/':()=>{setPage('files');$('#search').focus()},
  g:()=>$('#galleryToggle').click(),v:()=>$('#viewToggle').click(),
  n:()=>$('#newFolder').click(),u:()=>$('#fileInput').click(),
  s:()=>{ascending=!ascending;renderFiles()},',':()=>setPage('settings')};
 const action=shortcuts[e.key.toLowerCase()]??shortcuts[e.key];
 if(!action)return;
 if(me?.guest&&['g',',','/'].includes(e.key.toLowerCase()))return;
 e.preventDefault();action();
});
document.addEventListener('visibilitychange',()=>{if(!privacyMode)return;if(document.hidden){if(uploadPickerActive)return;lockVault(false,{preserveUploads:true});return}if(uploadPickerActive)setTimeout(finishUploadPicker,250)});
window.addEventListener('pageshow',event=>{if(event.persisted&&me?.guest)void closeAnonymousSharedSession()});
// Changing scope is also leaving the secure-folder session. Clear the key before
// the normal list request starts, so the previous encrypted rows cannot win a race.
const shnasSelectScope=selectScope;
selectScope=function(next,focus=false){if(vaultBrowsePath())lockVault(false);return shnasSelectScope(next,focus)};
const shnasSignOut=signOut;
signOut=function(){anonymousSharedOpening=false;return shnasSignOut()};
const shnasSetPage=setPage;
setPage=function(page){if(me?.guest&&page!=='files')page='files';shnasSetPage(page)};
document.addEventListener('shnas:locale',()=>{syncSort();railStorage();setTheme(preferredTheme());const title=$('#title');if(title?.dataset.i18n)title.textContent=t(title.dataset.i18n);syncDocumentTitle();if(items.length)renderFiles();else $('#count').textContent=t('count.items',0);if(currentPage==='settings'&&!$('#settingsPage').classList.contains('hidden'))loadSettings();});applyLocale();syncSort();setTheme(preferredTheme());window.addEventListener('online',()=>{$('#offline').classList.add('hidden');boot();resumeUploadsAfterOnline()});window.addEventListener('offline',()=>$('#offline').classList.remove('hidden'));boot();
function clearTotpHandoff(){if(!totpHandoffActive||$('#modal').open)return;totpHandoffActive=false;const enrollmentId=totpEnrollmentId;totpEnrollmentId='';const secret=$('#totpSecret');if(secret)secret.value='';$('#modalBody').replaceChildren();if(enrollmentId)post('/api/v2/security/totp/cancel',{enrollment_id:enrollmentId}).catch(()=>{}).then(()=>{if(!$('#settingsPage').classList.contains('hidden'))loadSecurity()})}
$('#modal').addEventListener('close',clearTotpHandoff);
$('#modal').addEventListener('close',()=>{if(vaultDialogSession){window.ShNASVault?.clearVaultModalRender();vaultDialogSession=false;lockVault(false);vaultSessionId='';vaultMeta=null}});
// A service-worker update must never reload the page behind an active upload.
// The new worker can take control immediately; the current document continues
// with its in-memory vault key and upload controllers, and the new shell is
// picked up on the next deliberate navigation/reload.
if('serviceWorker'in navigator){
 const serviceWorkerUrl='/assets/sw.js?v=20260920-qa15-vault';
 navigator.serviceWorker.register(serviceWorkerUrl,{scope:'/',updateViaCache:'none'}).then(reg=>{
  const activateWaiting=worker=>{if(!worker)return;worker.postMessage({type:'SKIP_WAITING'});worker.postMessage('SKIP_WAITING');setTimeout(()=>{if(worker.state==='installed')worker.postMessage({type:'SKIP_WAITING'})},250)};
  activateWaiting(reg.waiting);
  reg.addEventListener('updatefound',()=>{
   const worker=reg.installing;
   worker?.addEventListener('statechange',()=>{if(worker.state==='installed')activateWaiting(worker)});
  });
  navigator.serviceWorker.ready.then(current=>activateWaiting(current.waiting)).catch(()=>{});
  reg.update().then(()=>activateWaiting(reg.waiting)).catch(()=>{});
 }).catch(()=>{});
}
function setGallery(on,load=true){gallery=on;if(!gallery)galleryLibrary='';$('#galleryToggle').setAttribute('aria-pressed',String(gallery));setIcon('#galleryToggle',gallery?'i-list':'i-gallery');setTip('#galleryToggle',gallery?'tip.listView':'tip.gallery');if(gallery)loadGallery();else{window.ShNASGallery?.reset();$('#fileList').className='file-list';if(load)void loadFiles()}window.ShNASPhotoLibrary?.sync()}
$('#galleryToggle').onclick=()=>setGallery(!gallery);
$('#deleteSelected').onclick=async()=>{
 if(!selected.size)return toast(t('select.needed'),true);
 const targets=[...selected],entries=targets.map(p=>items.find(x=>x.path===p));if(!me?.guest&&entries.every(x=>x&&!x.encrypted_vault&&!x.encrypted_vault_item&&!x.encrypted_vault_folder)){const generation=sessionGeneration,owner=me?.id,requestedScope=scope;try{await loadUIFeature('actions');if(generation===sessionGeneration&&owner===me?.id&&requestedScope===scope)return await window.ShNASFileActions.deleteFiles(entries);}catch(error){toast(error.message,true);}return;}if(!await confirmAction(t('confirm.trashMany',targets.length)))return;
 toast(t('toast.deleting'));const generation=sessionGeneration,failed=[];
 for(const p of targets){
  try{
   const entry=items.find(item=>item.path===p);if(!entry)continue;
   if(entry.encrypted_vault_item){
    const item=vaultMeta?.items?.find(value=>value.id===entry.vault_item_id);if(!item)throw Error(t('error.vault-item-not-found'));
    await request(`/api/v2/vault/items/${encodeURIComponent(item.id)}`,{method:'DELETE',sessionGeneration:generation});applyLocalDelete(entry);
   }else if(entry.encrypted_vault){
    const folder=vaultFolders.find(value=>value.id===entry.vault_id);if(!await verifyVaultPassphrase(folder)){failed.push(`${p}: ${t('vault.deletePasswordCancelled')}`);continue}
    await request(`/api/v2/vault/${encodeURIComponent(entry.vault_id)}`,{method:'DELETE',sessionGeneration:generation});applyLocalDelete(entry);
    if(vaultSessionId===entry.vault_id){vaultKey=null;vaultMeta=null;vaultSessionId='';clearVaultMetadataMemory();vaultPageStates.delete(entry.vault_id);path='';syncRoute(true)}
   }else if(entry.encrypted_vault_folder){
    const ids=ShNASVault.vaultSubfolderItemIds(entry),deleted=[];for(const id of ids){try{await request(`/api/v2/vault/items/${encodeURIComponent(id)}`,{method:'DELETE',sessionGeneration:generation});deleted.push(id)}catch(error){failed.push(`${p}: ${error.message}`)}}
    ShNASVault.applyLocalVaultSubfolderDelete(entry,deleted);
   }else{
    await request(`/api/v2/files/delete?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(p)}`,{method:'DELETE',sessionGeneration:generation});applyLocalDelete(entry);
   }
  }catch(e){if(generation!==sessionGeneration)return;failed.push(`${p}: ${e.message}`)}
 }
 if(generation===sessionGeneration){selected.clear();toast(failed.length?t('toast.partial',targets.length-failed.length,failed.length):t('toast.trashedMany'),!!failed.length);await loadVaultSummary({summary:true});await loadFiles();await loadQuota()}
};
 $('#moveSelected').onclick=()=>{if(!selected.size)return toast(t('select.needed'),true);const entries=[...selected].map(value=>items.find(item=>item.path===value)).filter(Boolean),secureEntries=entries.filter(entry=>entry.encrypted_vault_item||entry.encrypted_vault_folder);if(entries.some(entry=>entry.encrypted_vault)||secureEntries.length&&secureEntries.length!==entries.length)return toast(t('vault.moveUnavailable'),true);if(secureEntries.length)return ShNASVault.vaultTargetPicker('move',secureEntries);folderPicker('move',[...selected])};
function userState(state){return ['active','disabled','password_change_required'].includes(state)?t('user.state.'+state):state}
function userActions(u){const self=u.id===me?.id;modal(`<h2 id="modalTitle">${esc(u.username)}</h2><form id="quotaForm" class="form"><label>${esc(t('admin.quotaBytes'))}<input name="quota" type="number" min="0.01" step="0.01" inputmode="decimal" value="${esc(quotaBytesToGb(u.quota_bytes))}" required></label><p class="muted">${esc(t('admin.quotaGbHint'))}</p><p id="quotaError" class="error" role="alert"></p><button class="lime" type="submit">${esc(t('admin.saveQuota'))}</button></form>${self?'':`<form id="stateForm" class="form"><label>${esc(t('admin.state'))}<select name="state"><option value="active">${esc(t('user.state.active'))}</option><option value="disabled">${esc(t('user.state.disabled'))}</option></select></label><button>${esc(t('admin.changeState'))}</button></form><button id="retire" class="danger">${esc(t('admin.retire'))}</button><button id="purge" class="danger">${esc(t('admin.purge'))}</button>`}<p class="muted">${esc(t('admin.userId'))}: <code>${esc(u.id)}</code></p>`);$('#quotaForm').onsubmit=async e=>{e.preventDefault();const bytes=quotaGbToBytes(e.target.quota.value),error=$('#quotaError'),submit=e.currentTarget.querySelector('button[type="submit"]');if(!bytes){error.textContent=t('admin.quotaInvalid');return}error.textContent='';submit.disabled=true;try{await post(`/api/v2/admin/users/${u.id}/quota`,{quota_bytes:bytes});loadUsers();toast(t('admin.quotaSaved'))}catch(err){error.textContent=err.message}finally{submit.disabled=false}};if(!self){$('#stateForm').state.value=['active','disabled'].includes(u.state)?u.state:'disabled';$('#stateForm').onsubmit=async e=>{e.preventDefault();try{await post(`/api/v2/admin/users/${u.id}/state`,{state:e.target.state.value});$('#modal').close();loadUsers();toast(t('admin.stateChanged'))}catch(err){toast(err.message,true)}};$('#retire').onclick=async()=>{if(await confirmAction(t('admin.confirmRetire')))try{await request(`/api/v2/admin/users/${u.id}`,{method:'DELETE'});$('#modal').close();loadUsers()}catch(e){toast(e.message,true)}}}
 if($('#purge'))$('#purge').onclick=()=>{modal(`<h2 id="modalTitle">${esc(t('admin.purge'))}</h2>`+`<p>${esc(t('admin.purgeWarning',u.username))}</p>`+`<form id="purgeForm" class="form"><label>${esc(t('admin.purgeConfirm'))}`+`<input name="confirm" autocomplete="off" required></label>`+`<button class="danger" type="submit">${esc(t('admin.purge'))}</button>`+`<p id="purgeError" class="error" role="alert"></p></form>`);$('#purgeForm').onsubmit=async event=>{event.preventDefault();if(event.currentTarget.confirm.value.trim()!==u.username){$('#purgeError').textContent=t('admin.purgeMismatch');return}try{await request('/api/v2/admin/users/'+encodeURIComponent(u.id)+'/purge',{method:'DELETE'});$('#modal').close();toast(t('admin.purged'));loadUsers();loadGroups();loadFolders()}catch(error){$('#purgeError').textContent=error.message}};};
}
$('#createUser').onclick=()=>{modal(`<h2 id="modalTitle">${esc(t('admin.createUser'))}</h2><form id="createForm" class="form"><label>${esc(t('field.username'))}<input name="username" required></label><label>${esc(t('admin.tempPassword'))}<input name="password" type="password" minlength="8" required></label><label>${esc(t('admin.role'))}<select name="role"><option value="user">user</option><option value="admin">admin</option></select></label><label>${esc(t('admin.quotaBytes'))}<input name="quota" type="number" min="0.01" step="0.01" inputmode="decimal" value="100" required></label><p class="muted">${esc(t('admin.quotaGbHint'))}</p><p id="quotaError" class="error" role="alert"></p><button class="lime" type="submit">${esc(t('admin.create'))}</button></form>`);$('#createForm').onsubmit=async e=>{e.preventDefault();const f=e.target,bytes=quotaGbToBytes(f.quota.value),error=$('#quotaError'),submit=e.currentTarget.querySelector('button[type="submit"]');if(!bytes){error.textContent=t('admin.quotaInvalid');return}error.textContent='';submit.disabled=true;try{await post('/api/v2/admin/users',{username:f.username.value,password:f.password.value,role:f.role.value,quota_bytes:bytes});$('#modal').close();loadUsers();toast(t('admin.userCreated'))}catch(err){error.textContent=err.message}finally{submit.disabled=false}}};
function rowList(target,rows,render){$(target).innerHTML=rows.map(render).join('')}
// Feature flags decide whether uploads, the gallery and WebDAV are reachable.
async function loadFeatures(...args){return dispatchAdminUI('loadFeatures',args);}
async function confirmAction(message){const generation=sessionGeneration,owner=me?.id,requestedScope=scope;try{await loadUIFeature('actions');if(generation!==sessionGeneration||owner!==me?.id||requestedScope!==scope)return false;return window.ShNASFileActions.confirm(message);}catch(error){toast(error.message,true);return false;}}
async function deleteFileWithReceipt(fileScope,filePath,options={}){const owner={generation:sessionGeneration,owner:me?.id,scope:fileScope};const value=await json('/api/v2/files/delete?'+new URLSearchParams({scope:fileScope,path:filePath}),{method:'DELETE',...options,sessionGeneration:owner.generation});if(value?.trash_id&&owner.generation===sessionGeneration&&owner.owner===me?.id)loadUIFeature('actions').then(()=>{if(owner.generation===sessionGeneration&&owner.owner===me?.id)window.ShNASFileActions.receipt(value,fileScope,owner);}).catch(()=>{});return value;}
// Audit actions are dotted codes; fall back to the code when no phrase exists.
function actionLabel(action){const key='audit.'+action;const label=t(key);return label===key?action:label}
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
function query(params){return new URLSearchParams(Object.entries(params).filter(([,v])=>v!==''&&v!==false&&v!=null)).toString()}
// Search lives inside the archive view: results replace the list, and clearing
// the query returns to the folder the user was browsing.
function searchSourceLabel(entry){
 const seen=new Set(),labels=[];
 for(const source of Array.isArray(entry.source_locations)?entry.source_locations:[]){
  let label='';
  if(Number.isSafeInteger(source.page)&&source.page>0)label=`${t(source.page_kind==='rendered'?'search.renderedPageLabel':source.page_kind==='image'?'search.imageFrameLabel':'search.pageLabel')} ${source.page}`;
  else if(Number.isSafeInteger(source.section)&&source.section>0&&Number.isSafeInteger(source.paragraph)&&source.paragraph>0)label=`${t('search.sectionLabel')} ${source.section} · ${t('search.paragraphLabel')} ${source.paragraph}`;
  if(label&&!seen.has(label)){seen.add(label);labels.push(label)}
 }
 return labels.slice(0,3).join(' / ');
}
function searchExclusionLabel(entry){
 const code=String(entry.reason||'');
 if(['source-too-large','document-budget-exceeded'].includes(code))return t('search.reason.budget');
 if(['ocr-extract-failed','ocr-disabled','document-encrypted','document-format-unsupported','document-invalid','extract-timeout','extractor-unavailable'].includes(code))return t('search.reason.'+code);
 if(!code&&entry.truncated)return t('search.reason.partial');
 if(!code&&entry.metadata?.warnings?.includes('ocr-disabled'))return t('search.reason.ocr-disabled');
 return t('search.reason.failed');
}
async function openSearchPolicy(params){
 const requestedScope=scope,generation=sessionGeneration;
 try{
  const policy=await json(`/api/v2/search/policy?${query({scope:requestedScope})}`);
  if(generation!==sessionGeneration||scope!==requestedScope||!searchActive)return;
  const languages=[['kor+eng','search.ocrKoreanEnglish'],['eng+kor','search.ocrEnglishKorean'],['kor','search.ocrKorean'],['eng','search.ocrEnglish']];
  if(typeof policy.ocr_enabled!=='boolean'||!Number.isSafeInteger(policy.version)||!languages.some(([id])=>id===policy.languages))throw Error(t('error.badResponse',t('search.ocrSettings')));
  const label=$$('[data-scope]').find(button=>button.dataset.scope===requestedScope)?.textContent?.trim()||t('search.indexTitle');
  modal(`<h2 id="modalTitle">${esc(t('search.ocrSettings'))}</h2><p><strong>${esc(label)}</strong></p><p>${esc(t('search.ocrHint'))}</p><form id="searchOcrForm"><label><input type="checkbox" name="enabled" ${policy.ocr_enabled?'checked':''} ${policy.can_manage?'':'disabled'}> ${esc(t('search.ocrLabel'))}</label><label>${esc(t('search.ocrLanguage'))}<select name="languages" ${policy.can_manage?'':'disabled'}>${languages.map(([id,key])=>`<option value="${id}" ${id===policy.languages?'selected':''}>${esc(t(key))}</option>`).join('')}</select></label><div class="modal-actions">${policy.can_manage?`<button class="lime" type="submit">${esc(t('action.save'))}</button>`:''}</div><p id="searchOcrStatus" role="alert"></p></form>`);
  $('#searchOcrForm').onsubmit=async event=>{
   event.preventDefault();const form=event.currentTarget,status=$('#searchOcrStatus'),button=form.querySelector('button[type="submit"]');
   if(scope!==requestedScope||generation!==sessionGeneration){status.textContent=t('search.ocrScopeChanged');return}
   if(!policy.can_manage)return;button.disabled=true;
   try{await post('/api/v2/search/policy',{v:1,scope:requestedScope,ocr_enabled:form.elements.enabled.checked,languages:form.elements.languages.value,policy_version:policy.version});if(generation!==sessionGeneration)return;$('#modal').close();toast(t('search.ocrSaved'));if(scope===requestedScope&&searchActive)loadSearch(params)}
   catch(error){status.textContent=String(error.message).includes('search-policy-changed')?t('search.ocrPolicyChanged'):error.message;button.disabled=false}
  };
 }catch(error){if(generation===sessionGeneration&&scope===requestedScope)toast(error.message,true)}
}
function renderSearchReport(report,params){
 $('#searchIndexReport')?.remove();if(!report||typeof report!=='object')return;
 const panel=document.createElement('section');panel.id='searchIndexReport';panel.className='notice search-index-report';panel.setAttribute('aria-label',t('search.indexTitle'));
 const counts=['ready','queued','pending','empty','failed','too_large','encrypted','unsupported','ocr_disabled'].filter(state=>Number.isSafeInteger(report.states?.[state])&&report.states[state]>0).map(state=>`${t('search.state.'+state)} ${report.states[state].toLocaleString()}`).join(' · ');
 const exclusions=Array.isArray(report.exclusions)?report.exclusions.slice(0,50):[];
 panel.innerHTML=`<div><strong>${esc(t('search.indexTitle'))}</strong><p>${esc(counts||'…')}</p>${report.capabilities?.converter_configured===false?`<p>${esc(t('search.extractorUnavailable'))}</p>`:''}</div><div class="modal-actions">${report.capabilities?.converter_configured===false?'':`<button type="button" data-search-ocr>${esc(t('search.ocrSettings'))}</button>`}<button type="button" data-search-refresh>${esc(t('search.indexUpdated'))}</button></div>${exclusions.length?`<details><summary>${esc(t('search.exclusions'))}</summary><p class="muted">${esc(t('search.exclusionsLimit'))}</p><ul>${exclusions.map(entry=>`<li><b>${esc(entry.path||'')}</b> — ${esc(searchExclusionLabel(entry))}</li>`).join('')}</ul></details>`:''}`;
 $('#searchStatus').after(panel);panel.querySelector('[data-search-ocr]')?.addEventListener('click',()=>openSearchPolicy(params));panel.querySelector('[data-search-refresh]').onclick=()=>loadSearch(params);
}
let searchActive=false,searchSequence=0,searchAbort=null,searchComposing=false;
function invalidateSearch(){searchSequence++;searchAbort?.abort();searchAbort=null;clearTimeout(searchTimer);$('#searchResults')?.removeAttribute('aria-busy');}
function clearSearchSurface(){searchActive=false;$('#searchResults')?.classList.add('hidden');$('#searchResults')?.replaceChildren();$('#searchEmpty')?.classList.add('hidden');if($('#searchStatus'))$('#searchStatus').textContent='';$('#fileList')?.classList.remove('hidden');window.ShNASGallery?.setSearching(false);}

function exitSearch(){
 invalidateSearch();$('#searchIndexReport')?.remove();
 if(!searchActive){clearSearchSurface();return;}
 searchActive=false;
 $('#searchResults').classList.add('hidden');
 $('#searchResults').replaceChildren();
 $('#searchEmpty').classList.add('hidden');
 $('#searchStatus').textContent='';
 $('#fileList').classList.remove('hidden');
 if(gallery&&!vaultBrowsePath()&&window.ShNASGallery?.rows.length){window.ShNASGallery.setSearching(false);return;}
 renderFiles();
}
async function loadVaultSearch(...args){return dispatchUI('vault','ShNASVault','loadVaultSearch',args);}
async function loadSearch(params={}){
 if(vaultBrowsePath()){loadVaultSearch(params);return;}
 invalidateSearch();const sequence=searchSequence,generation=sessionGeneration,owner=me?.id,requestedScope=scope,requestedPath=path,controller=searchAbort=new AbortController();
 const current=()=>sequence===searchSequence&&!controller.signal.aborted&&generation===sessionGeneration&&owner===me?.id&&requestedScope===scope&&requestedPath===path&&currentPage==='files'&&searchActive;
 $('#searchIndexReport')?.remove();
 const status=$('#searchStatus');searchActive=true;window.ShNASGallery?.setSearching(true);$('#fileList').classList.add('hidden');$('#empty').classList.add('hidden');$('#searchResults').classList.remove('hidden');$('#searchResults').replaceChildren();$('#searchResults').setAttribute('aria-busy','true');status.textContent=t('search.running');$('#searchEmpty').classList.add('hidden');
 try{
  const d=await json(`/api/v2/search?${query({...params,scope:requestedScope,limit:100,report:0})}`,{signal:controller.signal,sessionGeneration:generation});if(!current())return;
  const rows=Array.isArray(d.items)?d.items:null;if(!rows)throw Error(t('error.badResponse',t('page.search')));
  rowList('#searchResults',rows,x=>`<article class="lifecycle-row search-result-row"><span class="search-result-icon type ${x.directory?'folder':kindKey(x)}" aria-hidden="true">${fileIconSvg(x.directory?'folder':(kindKey(x)==='other'?'file':kindKey(x)))}</span><div><b>${esc(x.name||x.path||t('label.noName'))}</b><small>${esc(x.path||t('label.noPath'))}</small>${x.match_kind==='fulltext'&&x.snippet?`<small class="search-snippet"><span>${esc(t('search.contentMatch'))}</span>${esc(x.snippet)}</small>`:''}${searchSourceLabel(x)?`<small>${esc(searchSourceLabel(x))}</small>`:''}</div><button data-search-open="${esc(x.path)}">${esc(t('action.open'))}</button></article>`);
  // Counting the state of every file takes longer than the search. Show its box at its final
  // height and fill it in, so the results neither wait for it nor move.
  renderSearchReport({},params);
  json(`/api/v2/search/status?${query({...params,q:undefined,scope:requestedScope})}`,{signal:controller.signal,sessionGeneration:generation}).then(report=>{if(current())renderSearchReport(report,params);}).catch(()=>{});
  $('#searchEmpty').classList.toggle('hidden',!!rows.length);status.textContent=rows.length?t('search.resultCount',rows.length):t('search.emptyTitle');
  for(const button of $$('[data-search-open]'))button.onclick=()=>{
   if(!current())return;const entry=rows.find(x=>x.path===button.dataset.searchOpen);if(!entry)return;
   if(!entry.directory&&inlineViewable(entry)){openViewer(entry,'preview',{generation,scope:requestedScope,owner,rows,source:'search',searchSequence:sequence});return;}
   path=entry.directory?entry.path:entry.path.split('/').slice(0,-1).join('/');syncRoute(true);$('#search').value='';exitSearch();void loadFiles();void loadQuota();
  };
 }catch(error){if(!current()||error.name==='AbortError')return;status.textContent=t('search.loadFailed',error.message);$('#searchResults').replaceChildren();$('#searchEmpty').classList.add('hidden');}
 finally{if(current())$('#searchResults').removeAttribute('aria-busy');}
}
function headerSearch(){
 const term=$('#search').value.trim();
 if(!term){exitSearch();return}
 loadSearch({q:term});
}
let searchTimer=0;
$('#searchForm').onsubmit=e=>{e.preventDefault();const f=e.target;loadSearch({q:f.q.value.trim(),tag:f.tag.value.trim(),favorite:f.favorite.checked})};
$('#searchClear').onclick=()=>{$('#searchForm').reset();$('#search').value='';exitSearch()};
async function loadMetadataView(kind){
 if(vaultBrowsePath()){loadVaultSearch({},kind);return;}
 if(!['recent','favorites','dashboard'].includes(kind))return;
 window.ShNASPhotoLibrary?.leave(false);invalidateSearch();clearSearchSurface();window.ShNASGallery?.reset();gallery=false;$('#galleryToggle')?.setAttribute('aria-pressed','false');$('#fileList').classList.remove('media-gallery');
 const sequence=searchSequence,generation=sessionGeneration,owner=me?.id,requestedScope=scope,requestedPath=path,controller=searchAbort=new AbortController();
 const alive=()=>sequence===searchSequence&&!controller.signal.aborted&&generation===sessionGeneration&&owner===me?.id&&requestedScope===scope&&requestedPath===path&&currentPage==='files';
 const endpoints={recent:`/api/v2/recent?${query({scope:requestedScope,limit:100})}`,favorites:`/api/v2/search?${query({scope:requestedScope,favorite:true,limit:100,report:0})}`,dashboard:`/api/v2/dashboard?${query({scope:requestedScope})}`};
 try{const d=await json(endpoints[kind],{signal:controller.signal,sessionGeneration:generation});if(!alive())return;const rows=kind==='dashboard'?d.recent:d.items;if(!Array.isArray(rows))throw Error(t('error.badResponse',t('files.heading')));items=rows;fileListPaged=false;fileListCursor='';path='';syncRoute();$('#fileHeading').textContent=t(kind==='recent'?'tip.recent':kind==='favorites'?'tip.favorites':'view.dashboardRecent');renderFiles();if(kind==='dashboard'&&d.storage){const {used,total}=d.storage;$('#count').textContent=`${t('view.recentCount',rows.length)} · ${fmt(used)} / ${fmt(total)}`;}}
 catch(error){if(alive()&&error.name!=='AbortError')toast(error.message,true);}
}
async function showVaultDuplicates(...args){return dispatchUI('vault','ShNASVault','showVaultDuplicates',args);}
async function showDuplicates(){
 if(vaultBrowsePath()){await showVaultDuplicates();return}
 modal(`<h2 id="modalTitle">${esc(t('dup.title'))}</h2><p id="dupStatus" class="muted" role="status">${esc(t('dup.scanning'))}</p><div id="dupList" class="lifecycle-list"></div>`);
 try{
  const d=await json(`/api/v2/files/duplicates?scope=${encodeURIComponent(scope)}`);
  const groups=Array.isArray(d.groups)?d.groups:[];
  const status=$('#dupStatus');
  if(status)status.textContent=groups.length?t('dup.summary',groups.length,fmt(d.reclaimable||0)):t('dup.none');
  $('#dupList').innerHTML=groups.map((g,i)=>`<article class="lifecycle-row"><div><b>${esc(g.paths[0].split('/').pop())}</b>`
   +`<small>${esc(t('dup.copies',g.count))} · ${esc(fmt(g.size))} · ${esc(t('dup.reclaim',fmt(g.reclaimable)))}</small>`
   +`<small class="muted">${g.paths.map(p=>esc(p)).join(' · ')}</small></div>`
   +`<button class="quiet danger" data-dup-group="${i}">${esc(t('dup.keepOldest'))}</button></article>`).join('');
  $$('[data-dup-group]').forEach(b=>b.onclick=async()=>{
   const group=groups[+b.dataset.dupGroup];
   if(!group||!await confirmAction(t('dup.confirm',group.count-1)))return;
   b.disabled=true;
   let removed=0;
   for(const target of group.paths.slice(1)){
    try{await request(`/api/v2/files/delete?scope=${encodeURIComponent(scope)}&path=${encodeURIComponent(target)}`,{method:'DELETE'});removed++}
    catch(e){toast(e.message,true);break}
   }
   toast(t('dup.removed',removed));showDuplicates();loadFiles();loadQuota();
  });
 }catch(e){const status=$('#dupStatus');if(status)status.textContent=e.message}
}
// On a phone the view switchers live behind one button so the toolbar keeps a
// single, scannable row instead of eight competing icons.
$('#toolsMenu')?.addEventListener('click',event=>{
 const newFolder=$('#newFolder'),folderInput=$('#folderInput'),folderUpload=folderInput?.closest('.upload');
 const galleryButton=$('#galleryToggle'),viewButton=$('#viewToggle'),capacityButton=$('#capacityToggle'),refreshButton=$('#refreshFiles');
 const showNewFolder=!!newFolder&&!newFolder.classList.contains('hidden'),showFolderUpload=!!folderUpload&&!folderUpload.classList.contains('hidden');
 const showGallery=!!galleryButton&&!galleryButton.classList.contains('hidden');
 const gridLabel=viewButton?.getAttribute('aria-pressed')==='true'?'tip.listView':'tip.gridView';
 const galleryLabel=galleryButton?.getAttribute('aria-pressed')==='true'?'tip.listView':'tip.gallery';
 rowMenu(`<p class="row-menu-title">${esc(t('tip.moreTools'))}</p><div class="row-menu-items">`
  +`<button id="toolDashboard">${esc(t('tip.dashboard'))}</button>`
  +`<button id="toolRecent">${esc(t('tip.recent'))}</button>`
  +`<button id="toolFavorites">${esc(t('tip.favorites'))}</button>`
  +`<button id="toolDuplicates">${esc(t('tip.duplicates'))}</button>`
  +(showGallery?`<button id="toolGallery">${esc(t(galleryLabel))}</button>`:'')
  +`<button id="toolGrid">${esc(t(gridLabel))}</button>`
  +`<button id="toolCapacity">${esc(t('tip.capacity'))}</button>`
  +`<button id="toolRefresh">${esc(t('tip.refresh'))}</button>`
  +`<button id="toolSearch">${esc(t('search.advanced'))}</button>`
  +(showNewFolder?`<button id="toolNewFolder">${esc(t('tip.newFolder'))}</button>`:'')
  +(showFolderUpload?`<button id="toolUploadFolder">${esc(t('tip.uploadFolder'))}</button>`:'')
  +`</div>`,event.currentTarget);
 $('#toolDashboard').onclick=()=>{closeRowMenu();loadMetadataView('dashboard')};
 $('#toolRecent').onclick=()=>{closeRowMenu();loadMetadataView('recent')};
 $('#toolFavorites').onclick=()=>{closeRowMenu();loadMetadataView('favorites')};
 $('#toolDuplicates').onclick=()=>{closeRowMenu();showDuplicates()};
 $('#toolGallery')?.addEventListener('click',()=>{closeRowMenu();galleryButton?.click()});
 $('#toolGrid').onclick=()=>{closeRowMenu();viewButton?.click()};
 $('#toolCapacity').onclick=()=>{closeRowMenu();capacityButton?.click()};
 $('#toolRefresh').onclick=()=>{closeRowMenu();refreshButton?.click()};
 $('#toolSearch').onclick=()=>{closeRowMenu();const panel=$('#searchPanel');if(panel){panel.open=true;panel.querySelector('input')?.focus()}};
 $('#toolNewFolder')?.addEventListener('click',()=>{closeRowMenu();newFolder?.click()});
 $('#toolUploadFolder')?.addEventListener('click',()=>{folderInput?.click();closeRowMenu()});
});
$('#showRecent').onclick=()=>loadMetadataView('recent');$('#showFavorites').onclick=()=>loadMetadataView('favorites');
function notificationStateText(config){if(!config.enabled)return t('notify.off');const p=config.provider;if(p.kind==='email')return t('notify.usingEmail',p.email_to);if(p.kind==='web_push')return t('notify.usingPush');return t('notify.using',p.destination_env)}
function notificationConfigDto(d){if(!exactDto(d,['enabled','provider'])||typeof d.enabled!=='boolean'||!d.provider)return false;const p=d.provider;if(p.kind==='webhook')return Object.keys(p).length===2&&typeof p.destination_env==='string';if(p.kind==='email')return Object.keys(p).length===8&&typeof p.email_to==='string'&&typeof p.smtp_host==='string'&&Number.isInteger(p.smtp_port)&&typeof p.smtp_security==='string'&&typeof p.smtp_from==='string'&&typeof p.smtp_username_env==='string'&&typeof p.smtp_password_env==='string';if(p.kind==='web_push')return Object.keys(p).length===1;return false}
// Minimal QR encoder (byte mode, version 1-10, level M). An authenticator needs a
// scannable code and pulling a library in for one screen is not worth the weight.
const QR_ECC_M={1:[10,1],2:[16,1],3:[26,1],4:[18,2],5:[24,2],6:[16,4],7:[18,4],8:[22,4],9:[22,5],10:[26,5]},
 QR_TOTAL={1:26,2:44,3:70,4:100,5:134,6:172,7:196,8:242,9:292,10:346},
 QR_ALIGN={1:[],2:[6,18],3:[6,22],4:[6,26],5:[6,30],6:[6,34],7:[6,22,38],8:[6,24,42],9:[6,26,46],10:[6,28,50]};
function qrGf(){const exp=new Uint8Array(512),log=new Uint8Array(256);let x=1;for(let i=0;i<255;i++){exp[i]=x;log[x]=i;x<<=1;if(x&256)x^=0x11d}for(let i=255;i<512;i++)exp[i]=exp[i-255];return{exp,log}}
const QR_GF=qrGf();
function qrMul(a,b){return a&&b?QR_GF.exp[QR_GF.log[a]+QR_GF.log[b]]:0}
function qrGenerator(degree){let poly=[1];for(let i=0;i<degree;i++){const next=new Array(poly.length+1).fill(0);for(let j=0;j<poly.length;j++){next[j]^=qrMul(poly[j],1);next[j+1]^=qrMul(poly[j],QR_GF.exp[i])}poly=next}return poly}
function qrRemainder(data,degree){const gen=qrGenerator(degree),rest=new Array(degree).fill(0);for(const byte of data){const factor=byte^rest[0];rest.shift();rest.push(0);for(let i=0;i<degree;i++)rest[i]^=qrMul(gen[i+1],factor)}return rest}
function qrCapacity(version){const [eccPerBlock,blocks]=QR_ECC_M[version];return QR_TOTAL[version]-eccPerBlock*blocks}
function qrEncodeData(text,version){const bytes=new TextEncoder().encode(text),bits=[],push=(value,length)=>{for(let i=length-1;i>=0;i--)bits.push((value>>i)&1)};
 push(4,4);push(bytes.length,version<10?8:16);for(const byte of bytes)push(byte,8);
 const capacityBits=qrCapacity(version)*8;if(bits.length>capacityBits)return null;
 for(let i=0;i<4&&bits.length<capacityBits;i++)bits.push(0);
 while(bits.length%8)bits.push(0);
 const data=[];for(let i=0;i<bits.length;i+=8)data.push(parseInt(bits.slice(i,i+8).join(''),2));
 for(let pad=0;data.length<qrCapacity(version);pad++)data.push(pad%2?0x11:0xec);
 const [eccPerBlock,blocks]=QR_ECC_M[version],shortLength=Math.floor(data.length/blocks),longBlocks=data.length%blocks,groups=[],eccGroups=[];
 let cursor=0;
 for(let b=0;b<blocks;b++){const length=shortLength+(b>=blocks-longBlocks?1:0),chunk=data.slice(cursor,cursor+length);cursor+=length;groups.push(chunk);eccGroups.push(qrRemainder(chunk,eccPerBlock))}
 const out=[],longest=shortLength+(longBlocks?1:0);
 for(let i=0;i<longest;i++)for(const group of groups)if(i<group.length)out.push(group[i]);
 for(let i=0;i<eccPerBlock;i++)for(const group of eccGroups)out.push(group[i]);
 return out}
function qrFormatBits(mask){let value=(0<<3)|mask,rest=value<<10;for(let i=0;i<5;i++)if(rest&(1<<(14-i)))rest^=0x537<<(4-i);return((value<<10)|(rest&0x3ff))^0x5412}
function qrVersionBits(version){let rest=version<<12;for(let i=0;i<6;i++)if(rest&(1<<(17-i)))rest^=0x1f25<<(5-i);return(version<<12)|(rest&0xfff)}
function qrMatrix(text){let version=1;while(version<=10&&new TextEncoder().encode(text).length+(version<10?2:3)>qrCapacity(version))version++;
 if(version>10)return null;
 const codewords=qrEncodeData(text,version);if(!codewords)return null;
 const size=version*4+17,grid=Array.from({length:size},()=>new Array(size).fill(null)),
  finder=(row,col)=>{for(let r=-1;r<8;r++)for(let c=-1;c<8;c++){const y=row+r,x=col+c;if(y<0||x<0||y>=size||x>=size)continue;const edge=Math.max(Math.abs(r-3),Math.abs(c-3));grid[y][x]=edge!==2&&edge!==4?1:0}};
 finder(0,0);finder(0,size-7);finder(size-7,0);
 for(const row of QR_ALIGN[version])for(const col of QR_ALIGN[version]){if(grid[row][col]!==null)continue;for(let r=-2;r<=2;r++)for(let c=-2;c<=2;c++)grid[row+r][col+c]=Math.max(Math.abs(r),Math.abs(c))!==1?1:0}
 for(let i=8;i<size-8;i++){if(grid[6][i]===null)grid[6][i]=i%2?0:1;if(grid[i][6]===null)grid[i][6]=i%2?0:1}
 grid[size-8][8]=1;
 const reserve=(y,x)=>{if(grid[y][x]===null)grid[y][x]=2};
 for(let i=0;i<9;i++){reserve(8,i);reserve(i,8)}
 for(let i=0;i<8;i++){reserve(8,size-1-i);reserve(size-1-i,8)}
 if(version>=7)for(let i=0;i<18;i++){reserve(Math.floor(i/3),size-11+(i%3));reserve(size-11+(i%3),Math.floor(i/3))}
 const mask=0,bitAt=index=>(codewords[index>>3]>>(7-(index&7)))&1;let bit=0,upward=true;
 for(let col=size-1;col>0;col-=2){if(col===6)col--;
  for(let step=0;step<size;step++){const row=upward?size-1-step:step;
   for(const x of [col,col-1]){if(grid[row][x]!==null)continue;
    let value=bit<codewords.length*8?bitAt(bit++):0;
    if(((row+x)%2)===0)value^=1;
    grid[row][x]=value}}
  upward=!upward}
 const format=qrFormatBits(mask),bitOf=index=>(format>>(14-index))&1;
 for(let i=0;i<6;i++)grid[8][i]=bitOf(i);
 grid[8][7]=bitOf(6);grid[8][8]=bitOf(7);grid[7][8]=bitOf(8);
 for(let i=9;i<15;i++)grid[14-i][8]=bitOf(i);
 for(let i=0;i<7;i++)grid[size-1-i][8]=bitOf(i);
 for(let i=7;i<15;i++)grid[8][size-15+i]=bitOf(i);
 if(version>=7){const info=qrVersionBits(version);for(let i=0;i<18;i++){const b=(info>>i)&1;grid[Math.floor(i/3)][size-11+(i%3)]=b;grid[size-11+(i%3)][Math.floor(i/3)]=b}}
 return grid.map(row=>row.map(cell=>cell===1?1:0))}
function qrDataUri(text){const grid=qrMatrix(text);if(!grid)return '';const size=grid.length,quiet=4,span=size+quiet*2,parts=[];
 for(let y=0;y<size;y++){let x=0;while(x<size){if(!grid[y][x]){x++;continue}let run=0;while(x+run<size&&grid[y][x+run])run++;parts.push(`M${x+quiet} ${y+quiet}h${run}v1h-${run}z`);x+=run}}
 const svg=`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${span} ${span}" shape-rendering="crispEdges"><rect width="${span}" height="${span}" fill="#ffffff"/><path fill="#101010" d="${parts.join('')}"/></svg>`;
 return 'data:image/svg+xml;base64,'+btoa(svg)}
function stepUpBase64ToBytes(value){const raw=atob(String(value).replace(/-/g,'+').replace(/_/g,'/'));return Uint8Array.from(raw,c=>c.charCodeAt(0))}
function stepUpBytesToBase64(value){return btoa(String.fromCharCode(...new Uint8Array(value))).replace(/\+/g,'-').replace(/\//g,'_').replace(/=+$/,'')}
async function stepUpPasskey(purpose,target,signal){
 if(signal?.aborted)throw new DOMException('Cancelled','AbortError');
 if(typeof ShNASAndroid!=='undefined'&&typeof ShNASAndroid.beginPasskeyReauthentication==='function'){
  return new Promise((resolve,reject)=>{
   const requestId=crypto.randomUUID(),timeout=setTimeout(()=>finish(null,new Error(t('error.passkey-challenge-invalid'))),300000);
   const cleanup=()=>{clearTimeout(timeout);window.removeEventListener('shnas:android-step-up',onResult);signal?.removeEventListener('abort',onAbort)};
   const finish=(value,error)=>{cleanup();error?reject(error):resolve(value)};
   const onAbort=()=>{try{ShNASAndroid.cancelPasskeyReauthentication?.(requestId)}catch(_){}finish(null,new DOMException('Cancelled','AbortError'))};
   const onResult=event=>{const detail=event.detail||{};if(detail.request_id!==requestId)return;if(detail.error){const error=Error(t('error.'+detail.error));error.code=detail.error;finish(null,error)}else finish(detail.proof,null)};
   window.addEventListener('shnas:android-step-up',onResult);signal?.addEventListener('abort',onAbort,{once:true});
   try{if(!ShNASAndroid.beginPasskeyReauthentication(JSON.stringify({csrf,user:me?.username||'',guest:!!me?.guest,purpose,target,request_id:requestId})))finish(null,Error(t('error.step-up-method-unavailable')))}catch(error){finish(null,error)}
  });
 }
 if(!window.PublicKeyCredential||!navigator.credentials?.get)throw Error(t('error.step-up-method-unavailable'));
 const start=await post('/api/v2/passkeys/reauth/start',{v:1,purpose,target},{signal});
 const options={...start.options,challenge:stepUpBase64ToBytes(start.options.challenge),allowCredentials:(start.options.allowCredentials||[]).map(item=>({...item,id:stepUpBase64ToBytes(item.id)}))};
 const credential=await navigator.credentials.get({publicKey:options,signal});
 if(!credential)throw Error(t('error.passkey-verification-failed'));
 const response=credential.response;
 return post('/api/v2/passkeys/reauth/finish',{v:1,challenge_id:start.challenge_id,credential:{id:credential.id,rawId:stepUpBytesToBase64(credential.rawId),type:credential.type,response:{authenticatorData:stepUpBytesToBase64(response.authenticatorData),clientDataJSON:stepUpBytesToBase64(response.clientDataJSON),signature:stepUpBytesToBase64(response.signature),userHandle:response.userHandle?stepUpBytesToBase64(response.userHandle):null},extensions:credential.getClientExtensionResults()}},{signal});
}
let stepUpPendingAbort=null;
async function requestStepUp(purpose,target='',options={}){
 const generation=sessionGeneration,controller=new AbortController(),external=options.signal;
 stepUpPendingAbort?.();
 let cancel=()=>controller.abort();stepUpPendingAbort=cancel;
 const onExternal=()=>cancel();external?.addEventListener('abort',onExternal,{once:true});
 try{
  if(external?.aborted)controller.abort();
  if(controller.signal.aborted)throw new DOMException('Cancelled','AbortError');
  const methods=await json('/api/v2/security/reauth/methods',{signal:controller.signal});
  if(controller.signal.aborted||generation!==sessionGeneration)throw new DOMException('Cancelled','AbortError');
  if(methods.v!==1||typeof methods.totp!=='boolean'||typeof methods.passkey!=='boolean'||typeof methods.existing_factor_required!=='boolean')throw Error(t('error.badResponse',t('stepup.title')));
  return await new Promise((resolve,reject)=>{
   let settled=false,observer=null;
  modal(`<h2 id="modalTitle">${esc(t('stepup.title'))}</h2><p class="muted">${esc(t('stepup.hint'))}</p>${['totp-enroll','totp-disable','passkey-register','passkey-revoke','admin-totp-reset'].includes(purpose)?`<p class="muted">${esc(t('stepup.impact'))}</p>`:''}${methods.federated?`<p class="muted">${esc(t('stepup.federated'))}</p>`:''}<form id="stepUpForm" class="form">${methods.totp?`<label>${esc(t('stepup.totp'))}<input name="code" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{6}" required autofocus></label>`:!methods.existing_factor_required?`<label>${esc(t('stepup.password'))}<input name="current_password" type="password" autocomplete="current-password" required autofocus></label>`:''}${methods.totp||!methods.existing_factor_required?`<button type="submit" class="lime">${esc(t('stepup.confirm'))}</button>`:''}${methods.passkey?`<button type="button" id="stepUpPasskey">${esc(t('stepup.passkey'))}</button>`:''}<button type="button" id="stepUpCancel">${esc(t('upload.action.cancel'))}</button><p id="stepUpStatus" class="error" role="alert"></p></form>`);
   const dialog=$('#modal'),form=$('#stepUpForm'),status=$('#stepUpStatus');
   const owns=()=>dialog.querySelector('#stepUpForm')===form;
   const cleanup=()=>{observer?.disconnect();dialog.removeEventListener('close',onClose);for(const input of form.querySelectorAll('input'))input.value=''};
   cancel=()=>{if(settled)return;settled=true;controller.abort();const owned=owns();cleanup();if(owned&&dialog.open)dialog.close();reject(new DOMException('Cancelled','AbortError'))};
   stepUpPendingAbort=cancel;
   const onClose=()=>{if(dialog.open&&owns())return;cancel()};
   dialog.addEventListener('close',onClose);
   observer=new MutationObserver(()=>{if(!owns())cancel()});observer.observe($('#modalBody'),{childList:true});
   $('#stepUpCancel').onclick=cancel;
   const verify=async mode=>{
    if(settled)return;if(!owns()||generation!==sessionGeneration||controller.signal.aborted){cancel();return}
    for(const button of form.querySelectorAll('button:not(#stepUpCancel)'))button.disabled=true;status.textContent=t('stepup.working');
    try{
     const value=mode==='passkey'?await stepUpPasskey(purpose,target,controller.signal):await post('/api/v2/security/reauth',{v:1,purpose,target,method:methods.totp?'totp':'password',code:form.elements.code?.value?.trim()||'',current_password:form.elements.current_password?.value||''},{signal:controller.signal});
     if(settled)return;if(!owns()||generation!==sessionGeneration||controller.signal.aborted){cancel();return}
     if(!exactEnvelope(value,['v','step_up_token','purpose','target','expires'])||value.v!==1||value.purpose!==purpose||(target&&value.target!==target)||!Number.isInteger(value.expires)||typeof value.step_up_token!=='string'||!/^[A-Za-z0-9_-]{32,128}$/.test(value.step_up_token))throw Error(t('error.badResponse',t('stepup.title')));
     settled=true;cleanup();status.textContent='';if(options.closeOnSuccess===true&&owns()&&generation===sessionGeneration&&dialog.open)dialog.close();resolve(value.step_up_token);
    }catch(error){if(settled)return;if(error.name==='AbortError'||!owns()||generation!==sessionGeneration){cancel();return}status.textContent=error.name==='NotAllowedError'?t('error.passkey-verification-failed'):error.message;for(const button of form.querySelectorAll('button'))button.disabled=false}
   };
   form.onsubmit=event=>{event.preventDefault();verify('code')};
   if($('#stepUpPasskey'))$('#stepUpPasskey').onclick=()=>verify('passkey');
  });
 }finally{external?.removeEventListener('abort',onExternal);if(stepUpPendingAbort===cancel)stepUpPendingAbort=null}
}
function securityStatusDto(d){return exactEnvelope(d,['totp_enabled','totp_pending','totp_available','recovery_unused','recovery_total'])&&typeof d.totp_enabled==='boolean'&&typeof d.totp_pending==='boolean'&&typeof d.totp_available==='boolean'&&Number.isInteger(d.recovery_unused)&&Number.isInteger(d.recovery_total)&&d.recovery_unused>=0&&d.recovery_total>=d.recovery_unused}
function totpSetupDto(d){if(!exactEnvelope(d,['secret','otpauth_uri','enrollment_id'])||typeof d.enrollment_id!=='string'||!/^[A-Za-z0-9_-]{20,128}$/.test(d.enrollment_id)||typeof d.secret!=='string'||!/^[A-Z2-7]{16,128}$/.test(d.secret)||typeof d.otpauth_uri!=='string')return false;try{const uri=new URL(d.otpauth_uri);return uri.protocol==='otpauth:'&&uri.hostname==='totp'&&uri.pathname.length>1&&uri.searchParams.get('secret')===d.secret&&uri.searchParams.get('issuer')==='shNAS'}catch{return false}}
function recoveryDto(d,fields=['recovery_codes']){return exactEnvelope(d,fields)&&Array.isArray(d.recovery_codes)&&d.recovery_codes.length>0&&d.recovery_codes.every(code=>typeof code==='string'&&code.length>0)}
function showRecoveryCodes(codes){modal(`<h2 id="modalTitle">${esc(t('security.recovery'))}</h2><p class="muted">${esc(t('security.recoveryOnce'))}</p><pre id="transientCodes" class="recovery-codes"></pre><div class="card-actions"><button type="button" id="saveCodes" class="lime">${esc(t('security.recoverySave'))}</button><button type="button" id="copyCodes">${esc(t('security.recoveryCopy'))}</button></div>`);
 const list=codes.join('\n'),work=(button,action)=>{$(button).onclick=async()=>{try{await action()}catch(error){toast(error.message,true)}}};$('#transientCodes').textContent=list;
 work('#saveCodes',()=>shnasSaveFile(new Blob([`shNAS ${t('security.recovery')}\n${location.host} · ${me?.username||''}\n\n${list}\n`],{type:'text/plain'}),'shnas-recovery-codes.txt'));
 work('#copyCodes',async()=>{try{await navigator.clipboard.writeText(list)}catch{throw Error(t('totp.secretCopyFailed'))}toast(t('security.recoveryCopied'))})}
function showTotpSetup(uri,secret,enrollmentId){modal(`<h2 id="modalTitle">${esc(t('totp.setupTitle'))}</h2><p class="muted">${esc(t('totp.setupHint'))}</p><div class="totp-handoff"><figure class="totp-qr"><img id="totpQr" alt="${esc(t('totp.qrAlt'))}" width="212" height="212"><figcaption class="muted">${esc(t('totp.qrHint'))}</figcaption></figure><a id="totpAppLink" class="button-link lime">${esc(t('totp.openApp'))}</a><label>${esc(t('totp.secret'))}<input id="totpSecret" readonly autocomplete="off" spellcheck="false"></label><button id="copyTotpSecret" type="button">${esc(t('totp.copySecret'))}</button></div><form id="totpVerify" class="form"><label>${esc(t('totp.code'))}<input name="code" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{6}" required autofocus></label><button class="lime">${esc(t('totp.verify'))}</button></form>`);totpHandoffActive=true;totpEnrollmentId=enrollmentId;$('#totpAppLink').href=uri;$('#totpSecret').value=secret;const qr=qrDataUri(uri),qrImage=$('#totpQr');if(qr)qrImage.src=qr;else qrImage.closest('.totp-qr').classList.add('hidden');$('#copyTotpSecret').onclick=async()=>{try{await navigator.clipboard.writeText(secret);toast(t('totp.secretCopied'))}catch{toast(t('totp.secretCopyFailed'),true)}}}
async function revokeAccess(kind,id){
 if(!await confirmAction(t(kind==='session'?'security.confirmRevokeSession':'security.confirmRevokeDevice')))return;
 try{await request(`/api/v2/${kind==='session'?'sessions':'devices'}/${encodeURIComponent(id)}`,{method:'DELETE'});toast(t('security.revoked'));loadSecurity()}catch(e){toast(e.message,true)}
}
async function loadSecurity(){const status=$('#securityStatus'),renderRows=(target,empty,rows,label,kind)=>{if(!Array.isArray(rows))throw Error(t('error.badResponse',label));rowList(target,rows,x=>`<article class="lifecycle-row"><div><b>${esc(x.label||x.id||t('security.unnamed'))}</b><small>${dateTime(x.last_seen||x.created)}${x.expires?` · ${esc(t('security.expires',dateTime(x.expires)))}`:''}${x.revoked?` · ${esc(t('security.revoked'))}`:''}</small></div>${x.revoked?'':`<button data-revoke-${kind}="${esc(x.id)}" class="danger">${esc(t('security.revokeAction'))}</button>`}</article>`);for(const button of $$(`[data-revoke-${kind}]`))button.onclick=()=>revokeAccess(kind,button.dataset[kind==='session'?'revokeSession':'revokeDevice']);$(empty).classList.toggle('hidden',!!rows.length)};$('#totpState').after($('#totpStatus'));$('#sessionsList').before($('#sessionsStatus'));$('#devicesList').before($('#devicesStatus'));status.classList.add('hidden');$('#notificationCard').classList.toggle('hidden',!capabilities.notifications);const results=await Promise.allSettled([json('/api/v2/security/status'),json('/api/v2/sessions'),json('/api/v2/devices'),capabilities.notifications?json('/api/v2/notifications/config'):Promise.resolve(null)]);const [security,sessions,devices,notifications]=results;if(security.status==='fulfilled'){try{const d=security.value;if(!securityStatusDto(d))throw Error(t('error.badResponse',t('security.totp')));const enabled=d.totp_enabled,available=capabilities.totp&&d.totp_available;$('#totpState').textContent=!available?t('totp.unavailable'):enabled?t('totp.enabled'):d.totp_pending?t('totp.pending'):t('totp.disabled');$('#totpEnroll').classList.toggle('hidden',!available);$('#totpEnroll').textContent=d.totp_pending?t('security.totpRestart'):enabled?t('stepup.replaceTotp'):t('security.totpSetup');$('#totpResume').classList.toggle('hidden',!available||!d.totp_pending);$('#totpDisable').classList.toggle('hidden',!enabled||!available);$('#recoveryCard').classList.toggle('hidden',!enabled||!available);$('#recoveryRemaining').textContent=enabled?t('security.recoveryRemaining',d.recovery_unused,d.recovery_total):'';$('#recoveryRemaining').classList.toggle('warn',enabled&&d.recovery_unused<=2);$('#totpStatus').textContent=''}catch(e){$('#totpStatus').textContent=t('security.totpFailed',e.message)}}else $('#totpStatus').textContent=t('security.totpFailed',security.reason.message);if(sessions.status==='fulfilled'){try{renderRows('#sessionsList','#sessionsEmpty',sessions.value.sessions,t('security.sessions'),'session');$('#sessionsStatus').textContent=''}catch(e){$('#sessionsStatus').textContent=t('security.sessionsFailed',e.message)}}else $('#sessionsStatus').textContent=t('security.sessionsFailed',sessions.reason.message);if(devices.status==='fulfilled'){try{renderRows('#devicesList','#devicesEmpty',devices.value.devices,t('security.devices'),'device');$('#devicesStatus').textContent=''}catch(e){$('#devicesStatus').textContent=t('security.devicesFailed',e.message)}}else $('#devicesStatus').textContent=t('security.devicesFailed',devices.reason.message);if(capabilities.notifications){if(notifications.status==='fulfilled'&&notificationConfigDto(notifications.value)){$('#notificationState').textContent=notificationStateText(notifications.value)}else{$('#notificationState').textContent=t('notify.unavailable')}}}
loadSecurity=async function(){
 void withTools('settings',()=>{window.shnasNetworkDrive?.refresh();window.shnasInternetDrive?.refresh()});
 const status=$('#securityStatus');
 const renderRows=(target,empty,rows,kind)=>{
  if(!Array.isArray(rows))throw Error(t('error.badResponse',kind==='session'?t('security.sessions'):t('security.devices')));
  rowList(target,rows,x=>{
   const current=x.current?` · ${esc(t('device.thisDevice'))}`:'';
   const label=kind==='session'?(x.device_label||t('device.unknown')):(x.label||t('device.unknown'));
   const last=x.device_last_seen||x.last_seen||x.created;
   const extra=kind==='device'?t('device.sessions',Number(x.session_count||0)):(x.device_id?t('device.id',String(x.device_id).slice(0,12)):t('device.unknown'));
   return `<article class="lifecycle-row"><div><b>${esc(label)}${current}</b><small>${esc(extra)} · ${esc(t('device.lastSeen',dateTime(last)))}${kind==='device'?` · ${esc(t('device.created',dateTime(x.created)))}`:''}${x.expires?` · ${esc(t('security.expires',dateTime(x.expires)))}`:''}${x.revoked?` · ${esc(t('device.revoked'))}`:''}</small></div>${x.revoked?'':`<button data-revoke-${kind}="${esc(x.id)}" class="danger">${esc(t('security.revokeAction'))}</button>`}</article>`;
  });
  for(const button of $$(`[data-revoke-${kind}]`))button.onclick=()=>revokeAccess(kind,button.dataset[kind==='session'?'revokeSession':'revokeDevice']);
  $(empty).classList.toggle('hidden',!!rows.length);
 };
 $('#totpState').after($('#totpStatus'));$('#sessionsList').before($('#sessionsStatus'));$('#devicesList').before($('#devicesStatus'));status.classList.add('hidden');$('#notificationCard').classList.toggle('hidden',!capabilities.notifications);
 const results=await Promise.allSettled([json('/api/v2/security/status'),json('/api/v2/sessions'),json('/api/v2/devices'),capabilities.notifications?json('/api/v2/notifications/config'):Promise.resolve(null)]);const [security,sessions,devices,notifications]=results;
 if(security.status==='fulfilled'){try{const d=security.value;if(!securityStatusDto(d))throw Error(t('error.badResponse',t('security.totp')));const enabled=d.totp_enabled,available=capabilities.totp&&d.totp_available;$('#totpState').textContent=!available?t('totp.unavailable'):enabled?t('totp.enabled'):d.totp_pending?t('totp.pending'):t('totp.disabled');$('#totpEnroll').classList.toggle('hidden',!available);$('#totpEnroll').textContent=d.totp_pending?t('security.totpRestart'):enabled?t('stepup.replaceTotp'):t('security.totpSetup');$('#totpResume').classList.toggle('hidden',!available||!d.totp_pending);$('#totpDisable').classList.toggle('hidden',!enabled||!available);$('#recoveryCard').classList.toggle('hidden',!enabled||!available);$('#recoveryRemaining').textContent=enabled?t('security.recoveryRemaining',d.recovery_unused,d.recovery_total):'';$('#recoveryRemaining').classList.toggle('warn',enabled&&d.recovery_unused<=2);$('#totpStatus').textContent=''}catch(error){$('#totpStatus').textContent=t('security.totpFailed',error.message)}}else $('#totpStatus').textContent=t('security.totpFailed',security.reason.message);
 if(sessions.status==='fulfilled'){try{renderRows('#sessionsList','#sessionsEmpty',sessions.value.sessions,'session');$('#sessionsStatus').textContent=''}catch(error){$('#sessionsStatus').textContent=t('security.sessionsFailed',error.message)}}else $('#sessionsStatus').textContent=t('security.sessionsFailed',sessions.reason.message);
 if(devices.status==='fulfilled'){try{renderRows('#devicesList','#devicesEmpty',devices.value.devices,'device');$('#devicesStatus').textContent=''}catch(error){$('#devicesStatus').textContent=t('security.devicesFailed',error.message)}}else $('#devicesStatus').textContent=t('security.devicesFailed',devices.reason.message);
 if(capabilities.notifications){if(notifications.status==='fulfilled'&&notificationConfigDto(notifications.value))$('#notificationState').textContent=notificationStateText(notifications.value);else $('#notificationState').textContent=t('notify.unavailable')}
};
$('#refreshSecurity').onclick=loadSecurity;
// Confirming takes a moment. Closing the window meanwhile must not cancel an accepted code.
async function confirmTotp(event,enrollmentId){
 event.preventDefault();const form=event.target,button=form.querySelector('button'),label=button.textContent,generation=sessionGeneration;
 if(button.disabled)return;button.disabled=true;button.textContent=t('stepup.working');totpHandoffActive=false;
 try{
  const result=await post('/api/v2/security/totp/confirm',{code:form.elements.code.value,enrollment_id:enrollmentId});
  if(generation!==sessionGeneration)return;
  if(!recoveryDto(result,['enabled','recovery_codes'])||result.enabled!==true)throw Error(t('error.badResponse',t('security.recovery')));
  totpEnrollmentId='';if($('#modal').open)$('#modal').close();loadSecurity();showRecoveryCodes(result.recovery_codes);toast(t('totp.activated'));
 }catch(error){
  if(generation!==sessionGeneration)return;
  button.disabled=false;button.textContent=label;totpHandoffActive=totpEnrollmentId===enrollmentId;clearTotpHandoff();toast(error.message,true);
  if(form.isConnected)form.elements.code.select();
 }
}
$('#totpEnroll').onclick=async()=>{if(!capabilities.totp)return;try{const proof=await requestStepUp('totp-enroll');const d=await post('/api/v2/security/totp/enroll',{step_up_token:proof});if(!totpSetupDto(d))throw Error(t('error.badResponse',t('security.totp')));showTotpSetup(d.otpauth_uri,d.secret,d.enrollment_id);$('#totpVerify').onsubmit=e=>confirmTotp(e,d.enrollment_id)}catch(e){toast(e.message,true)}};
$('#totpResume').onclick=async()=>{try{const d=await json('/api/v2/security/totp/pending');if(!totpSetupDto(d))throw Error(t('error.badResponse',t('security.totp')));showTotpSetup(d.otpauth_uri,d.secret,d.enrollment_id);$('#totpVerify').onsubmit=e=>confirmTotp(e,d.enrollment_id)}catch(error){toast(error.message,true)}};
$('#totpDisable').onclick=async()=>{if(!capabilities.totp)return;try{const proof=await requestStepUp('totp-disable');const d=await post('/api/v2/security/totp/disable',{step_up_token:proof});if(!exactEnvelope(d,['enabled'])||d.enabled!==false)throw Error(t('error.badResponse',t('security.totp')));$('#modal').close();loadSecurity();toast(t('totp.disabled2'))}catch(error){if(error.name!=='AbortError')toast(error.message,true)}};
$('#recoveryCodes').onclick=async()=>{if(!capabilities.totp)return;try{const proof=await requestStepUp('recovery-regenerate');const d=await post('/api/v2/security/recovery/regenerate',{step_up_token:proof});if(!recoveryDto(d))throw Error(t('error.badResponse',t('security.recovery')));showRecoveryCodes(d.recovery_codes)}catch(e){toast(e.message,true)}};
// Web push, browser side.
//
// The VAPID public key has to reach pushManager.subscribe as raw bytes, not
// base64, so it is decoded here. Browsers hand out unpadded URL-safe base64,
// which atob cannot read directly.
function pushKeyBytes(value){const normalized=String(value).replace(/-/g,"+").replace(/_/g,"/");const padded=normalized+"=".repeat((4-normalized.length%4)%4);const raw=atob(padded);const out=new Uint8Array(raw.length);for(let i=0;i<raw.length;i+=1)out[i]=raw.charCodeAt(i);return out}
function pushSupported(){return "serviceWorker" in navigator&&"PushManager" in window&&"Notification" in window}
// Register this browser. Returns a message key on failure so the caller can
// show one toast rather than each step inventing its own wording.
async function pushSubscribe(){if(!pushSupported())return "notify.pushUnsupported";let key;try{const d=await json("/api/v2/notifications/push/key");if(!d||d.configured!==true||typeof d.public_key!=="string"||!d.public_key)return "notify.pushNotConfigured";key=d.public_key}catch(e){return "notify.pushNotConfigured"}const permission=await Notification.requestPermission();if(permission!=="granted")return "notify.pushDenied";const registration=await navigator.serviceWorker.ready;let subscription=await registration.pushManager.getSubscription();
// A subscription made against a different application key cannot be reused,
// and re-subscribing with a new key silently fails on some browsers, so the
// stale one is dropped first.
if(subscription){const existing=subscription.options&&subscription.options.applicationServerKey;const wanted=pushKeyBytes(key);const same=existing&&new Uint8Array(existing).every((b,i)=>b===wanted[i])&&new Uint8Array(existing).length===wanted.length;if(!same){try{await subscription.unsubscribe()}catch(e){}subscription=null}}
if(!subscription)subscription=await registration.pushManager.subscribe({userVisibleOnly:true,applicationServerKey:pushKeyBytes(key)});const raw=subscription.toJSON();if(!raw||!raw.endpoint||!raw.keys||!raw.keys.p256dh||!raw.keys.auth)return "notify.pushUnsupported";await json("/api/v2/notifications/push/subscribe",{method:"POST",body:{v:1,endpoint:raw.endpoint,keys:{p256dh:raw.keys.p256dh,auth:raw.keys.auth},label:pushLabel()}});return ""}
// A short, human label so a person can tell their phone from their laptop in
// the list. Deliberately coarse: the full user agent string is fingerprinting.
function pushLabel(){const ua=navigator.userAgent||"";const platform=/Android/i.test(ua)?"Android":/iPhone|iPad|iPod/i.test(ua)?"iOS":/Macintosh/i.test(ua)?"macOS":/Windows/i.test(ua)?"Windows":/Linux/i.test(ua)?"Linux":"";const browser=/Edg\//.test(ua)?"Edge":/OPR\//.test(ua)?"Opera":/Chrome\//.test(ua)?"Chrome":/Firefox\//.test(ua)?"Firefox":/Safari\//.test(ua)?"Safari":"";return [browser,platform].filter(Boolean).join(" ")||"Browser"}
async function pushUnsubscribe(){const body={v:1};if(pushSupported()){try{const registration=await navigator.serviceWorker.ready;const subscription=await registration.pushManager.getSubscription();if(subscription){body.endpoint=subscription.endpoint;try{await subscription.unsubscribe()}catch(e){}}}catch(e){}}if(!body.endpoint)return false;await json("/api/v2/notifications/push/unsubscribe",{method:"POST",body});return true}

$('#notificationSettings').onclick=async()=>{if(!capabilities.notifications)return;try{const current=await json('/api/v2/notifications/config');if(!notificationConfigDto(current))throw Error(t('error.badResponse',t('security.notifications')));const p=current.provider,isEmail=p.kind==='email',admin=me?.role==='admin';const webhookEnv='NAS_NOTIFICATION_[A-Z0-9_]{1,100}',mailEnv='NAS_SMTP_[A-Z0-9_]{1,100}';modal('<h2 id="modalTitle">'+esc(t('security.notificationSettings'))+'</h2>'+'<form id="notificationForm" class="form">'+'<label><input name="enabled" type="checkbox"> '+esc(t('notify.enable'))+'</label>'+'<label>'+esc(t('notify.channel'))+'<select name="channel">'+'<option value="web_push">'+esc(t('notify.channelPush'))+'</option>'+(admin?'<option value="email">'+esc(t('notify.channelEmail'))+'</option><option value="webhook">'+esc(t('notify.channelWebhook'))+'</option>':'')+'</select></label>'+'<div id="notifyWebhookFields" class="form">'+'<label>'+esc(t('notify.destinationEnv'))+'<input name="destinationEnv" autocomplete="off" pattern="'+webhookEnv+'"></label>'+'<p class="muted">'+esc(t('notify.hint'))+'</p></div>'+'<div id="notifyEmailFields" class="form">'+'<label>'+esc(t('notify.emailTo'))+'<input name="emailTo" type="email" autocomplete="off" inputmode="email"></label>'+'<label>'+esc(t('notify.smtpHost'))+'<input name="smtpHost" autocomplete="off" spellcheck="false"></label>'+'<label>'+esc(t('notify.smtpSecurity'))+'<select name="smtpSecurity">'+'<option value="starttls">'+esc(t('notify.securityStarttls'))+'</option>'+'<option value="implicit_tls">'+esc(t('notify.securityImplicit'))+'</option>'+'</select></label>'+'<label>'+esc(t('notify.smtpPort'))+'<input name="smtpPort" type="number" min="1" max="65535" inputmode="numeric"></label>'+'<label>'+esc(t('notify.smtpFrom'))+'<input name="smtpFrom" type="email" autocomplete="off" inputmode="email"></label>'+'<label>'+esc(t('notify.smtpUsernameEnv'))+'<input name="smtpUsernameEnv" autocomplete="off" pattern="'+mailEnv+'"></label>'+'<label>'+esc(t('notify.smtpPasswordEnv'))+'<input name="smtpPasswordEnv" autocomplete="off" pattern="'+mailEnv+'"></label>'+'<p class="muted">'+esc(t('notify.emailHint'))+'</p></div>'+'<div id="notifyPushFields" class="form">'+'<p class="muted">'+esc(t('notify.pushHint'))+'</p>'+'<p id="notifyPushState" class="muted"></p>'+'<div class="button-row">'+'<button type="button" id="notifyPushEnable">'+esc(t('notify.pushSubscribe'))+'</button>'+'<button type="button" id="notifyPushRemove">'+esc(t('notify.pushUnsubscribe'))+'</button>'+'<button type="button" id="notifyPushTest">'+esc(t('notify.pushTest'))+'</button>'+'</div></div>'+'<button class="lime">'+esc(t('action.save'))+'</button></form>');const form=$('#notificationForm');form.enabled.checked=current.enabled;form.channel.value=admin&&(current.enabled||isEmail)?p.kind:'web_push';form.destinationEnv.value=p.destination_env||'NAS_NOTIFICATION_WEBHOOK_URL';form.emailTo.value=isEmail?p.email_to:'';form.smtpHost.value=isEmail?p.smtp_host:'';form.smtpPort.value=isEmail?String(p.smtp_port):'587';form.smtpSecurity.value=isEmail&&p.smtp_security==='implicit_tls'?'implicit_tls':'starttls';form.smtpFrom.value=isEmail?p.smtp_from:'';form.smtpUsernameEnv.value=isEmail&&p.smtp_username_env||'NAS_SMTP_USERNAME';form.smtpPasswordEnv.value=isEmail&&p.smtp_password_env||'NAS_SMTP_PASSWORD';const refreshPushState=async()=>{const target=$('#notifyPushState');if(!target)return;try{const d=await json('/api/v2/notifications/push/subscriptions');const rows=Array.isArray(d.subscriptions)?d.subscriptions:[];target.textContent=rows.length?t('notify.pushDevices',rows.length)+' · '+rows.map(x=>x.label||t('label.unknown')).join(', '):t('notify.pushNone')}catch(e){target.textContent=t('notify.pushNone')}};const syncFields=()=>{const channel=form.channel.value,email=channel==='email',push=channel==='web_push';$('#notifyWebhookFields').classList.toggle('hidden',email||push);$('#notifyEmailFields').classList.toggle('hidden',!email);$('#notifyPushFields').classList.toggle('hidden',!push);if(push)refreshPushState()};form.channel.onchange=syncFields;syncFields();$('#notifyPushEnable').onclick=async()=>{try{const problem=await pushSubscribe();if(problem){toast(t(problem),true);return}toast(t('notify.pushSubscribed'));refreshPushState()}catch(e){toast(e.message,true)}};$('#notifyPushRemove').onclick=async()=>{try{const removed=await pushUnsubscribe();toast(removed?t('notify.pushRemoved'):t('notify.pushNone'),!removed);refreshPushState()}catch(e){toast(e.message,true)}};$('#notifyPushTest').onclick=async()=>{try{await json('/api/v2/notifications/push/test',{method:'POST',body:{v:1}});toast(t('notify.pushTestQueued'))}catch(e){toast(e.message,true)}};form.onsubmit=async e=>{e.preventDefault();const enabled=form.enabled.checked,channel=form.channel.value;let provider;if(channel==='email'){const email_to=form.emailTo.value.trim(),smtp_host=form.smtpHost.value.trim(),smtp_from=form.smtpFrom.value.trim();const smtp_username_env=form.smtpUsernameEnv.value.trim(),smtp_password_env=form.smtpPasswordEnv.value.trim();const smtp_port=Number(form.smtpPort.value)||587;if(enabled){if(!/^[^@\s]+@[^@\s]+\.[A-Za-z]{2,}$/.test(email_to)){toast(t('notify.badEmail'),true);return}if(!/^[^@\s]+@[^@\s]+\.[A-Za-z]{2,}$/.test(smtp_from)){toast(t('notify.badEmail'),true);return}if(!smtp_host){toast(t('notify.badHost'),true);return}if(!new RegExp('^'+mailEnv+'$').test(smtp_username_env)||!new RegExp('^'+mailEnv+'$').test(smtp_password_env)){toast(t('notify.badEnv'),true);return}}provider={kind:'email',email_to,smtp_host,smtp_port,smtp_security:form.smtpSecurity.value,smtp_from,smtp_username_env,smtp_password_env}}else if(channel==='web_push'){provider={kind:'web_push'}}else{const destination_env=form.destinationEnv.value.trim();if(enabled&&!new RegExp('^'+webhookEnv+'$').test(destination_env)){toast(t('notify.badEnv'),true);return}provider={kind:'webhook',destination_env:enabled?destination_env:''}}try{const saved=await post('/api/v2/notifications/config',{v:1,enabled,provider});if(!notificationConfigDto(saved))throw Error(t('error.badResponse',t('security.notifications')));$('#modal').close();loadSecurity();toast(t('notify.saved'))}catch(error){toast(error.message,true)}}}catch(e){toast(e.message,true)}};
async function loadDashboard(...args){return dispatchAdminUI('loadDashboard',args);}
async function loadAudit(...args){return dispatchAdminUI('loadAudit',args);}$('#exportAudit').onclick=()=>{location.href='/api/v2/audit.csv?limit=100'};
// Calendar and contacts live in pim-r266.js. Both stay hidden until the server reports the
// opt-in capability. The texts index.html shows before that file arrives are in strings-*.js.
function pimGuest(){return !!me?.guest}
function syncPimNavigation(){
 const calendarOn=!!capabilities.calendar&&!pimGuest(),contactsOn=!!capabilities.contacts&&!pimGuest();
 for(const node of [$('#calendarNav'),$('#calendarBottom')])node?.classList.toggle('hidden',!calendarOn);
 $('#contactsNav')?.classList.toggle('hidden',!contactsOn);
 if(!calendarOn&&currentPage==='calendar')setPage('files');
 if(!contactsOn&&currentPage==='contacts')setPage('files');
}
async function loadCalendar(...args){return dispatchPimUI('loadCalendar',args);}
async function loadContacts(...args){return dispatchPimUI('loadContacts',args);}
// Google sends the browser back here after the account was connected; the calendar file reports it.
if(new URLSearchParams(location.search).has('google_calendar'))loadUIFeature('pim').catch(()=>{});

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

