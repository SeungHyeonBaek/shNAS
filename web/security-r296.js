/* Two-factor sign-in, recovery codes, signed-in devices, and the question for the password before a delicate step. */
function clearTotpHandoff(){if(!totpHandoffActive||$('#modal').open)return;totpHandoffActive=false;const enrollmentId=totpEnrollmentId;totpEnrollmentId='';const secret=$('#totpSecret');if(secret)secret.value='';$('#modalBody').replaceChildren();if(enrollmentId)post('/api/v2/security/totp/cancel',{enrollment_id:enrollmentId}).catch(()=>{}).then(()=>{if(!$('#settingsPage').classList.contains('hidden'))loadSecurity()})}
$('#modal').addEventListener('close',clearTotpHandoff);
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
 return post('/api/v2/passkeys/reauth/finish',{v:1,challenge_id:start.challenge_id,credential:await ShNASPasskeys.sign(start.options,signal)},{signal});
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
  // A passkey works only at the address it was made for. The app has its own way of asking. Without an
  // answer the window opens all the same, because an authenticator app does not need that address.
  const place=methods.passkey&&!ShNASPasskeys.inApp()?await ShNASPasskeys.place().catch(()=>null):null,obstacle=place?ShNASPasskeys.obstacle(place):'';
  if(controller.signal.aborted||generation!==sessionGeneration)throw new DOMException('Cancelled','AbortError');
  return await new Promise((resolve,reject)=>{
   let settled=false,observer=null;
  modal(`<h2 id="modalTitle">${esc(t('stepup.title'))}</h2><p class="muted">${esc(t('stepup.hint'))}</p>${['totp-enroll','totp-disable','passkey-register','passkey-revoke','admin-totp-reset'].includes(purpose)?`<p class="muted">${esc(t('stepup.impact'))}</p>`:''}${methods.federated?`<p class="muted">${esc(t('stepup.federated'))}</p>`:''}<form id="stepUpForm" class="form">${methods.totp?`<label>${esc(t('stepup.totp'))}<input name="code" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{6}" required autofocus></label>`:!methods.existing_factor_required?`<label>${esc(t('stepup.password'))}<input name="current_password" type="password" autocomplete="current-password" required autofocus></label>`:''}${methods.totp||!methods.existing_factor_required?`<button type="submit" class="lime">${esc(t('stepup.confirm'))}</button>`:''}${obstacle?`<p id="stepUpObstacle" class="muted">${esc(obstacle)}</p>`:methods.passkey?`<button type="button" id="stepUpPasskey">${esc(t('stepup.passkey'))}</button>`:''}<button type="button" id="stepUpCancel">${esc(t('upload.action.cancel'))}</button><p id="stepUpStatus" class="error" role="alert"></p></form>`);
   const dialog=$('#modal'),form=$('#stepUpForm'),status=$('#stepUpStatus');
   const owns=()=>dialog.querySelector('#stepUpForm')===form;
   const cleanup=()=>{observer?.disconnect();dialog.removeEventListener('close',onClose);for(const input of form.querySelectorAll('input'))input.value=''};
   cancel=()=>{if(settled)return;settled=true;controller.abort();const owned=owns();cleanup();if(owned&&dialog.open)dialog.close();reject(new DOMException('Cancelled','AbortError'))};
   stepUpPendingAbort=cancel;
   const onClose=()=>{if(dialog.open&&owns())return;cancel()};
   dialog.addEventListener('close',onClose);
   observer=new MutationObserver(()=>{if(!owns())cancel()});observer.observe($('#modalBody'),{childList:true});
   // Once confirmed there is nothing to cancel, but the window still closes while the next step is on its way.
   $('#stepUpCancel').onclick=()=>{if(!settled)cancel();else if(owns()&&dialog.open)dialog.close()};
   const verify=async mode=>{
    if(settled)return;if(!owns()||generation!==sessionGeneration||controller.signal.aborted){cancel();return}
    for(const button of form.querySelectorAll('button:not(#stepUpCancel)'))button.disabled=true;status.textContent=t('stepup.working');
    try{
     const value=mode==='passkey'?await stepUpPasskey(purpose,target,controller.signal):await post('/api/v2/security/reauth',{v:1,purpose,target,method:methods.totp?'totp':'password',code:form.elements.code?.value?.trim()||'',current_password:form.elements.current_password?.value||''},{signal:controller.signal});
     if(settled)return;if(!owns()||generation!==sessionGeneration||controller.signal.aborted){cancel();return}
     if(!exactEnvelope(value,['v','step_up_token','purpose','target','expires'])||value.v!==1||value.purpose!==purpose||(target&&value.target!==target)||!Number.isInteger(value.expires)||typeof value.step_up_token!=='string'||!/^[A-Za-z0-9_-]{32,128}$/.test(value.step_up_token))throw Error(t('error.badResponse',t('stepup.title')));
     settled=true;cleanup();status.textContent='';if(options.closeOnSuccess===true&&owns()&&generation===sessionGeneration&&dialog.open)dialog.close();resolve(value.step_up_token);
    }catch(error){if(settled)return;if(error.name==='AbortError'||!owns()||generation!==sessionGeneration){cancel();return}status.textContent=mode==='passkey'?ShNASPasskeys.reason(error,'error.passkey-verification-failed'):error.message;for(const button of form.querySelectorAll('button'))button.disabled=false}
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
/** The list of passkeys. Where they cannot work it says why. Those that exist can be removed there with the authenticator app. */
async function loadPasskeys(){
 const card=$('#passkeyCard'),state=$('#passkeyState'),add=$('#passkeyAdd'),generation=sessionGeneration;
 if(!me||me.guest||ShNASPasskeys.inApp()){card.classList.add('hidden');return;}
 try{
  const [place,data]=await Promise.all([ShNASPasskeys.place(),json('/api/v2/passkeys')]),{origin,here}=place;
  if(generation!==sessionGeneration)return;
  const rows=data?.v===1&&Array.isArray(data.passkeys)?data.passkeys:null;if(!rows)throw Error(t('error.badResponse',t('passkey.title')));
  card.classList.toggle('hidden',!origin&&!rows.length&&me.role!=='admin');add.classList.toggle('hidden',!here);
  state.textContent=!here?ShNASPasskeys.obstacle(place):!rows.length?t('passkey.none'):rows.length===1?t('passkey.second'):'';
  rowList('#passkeyList',rows,x=>`<article class="lifecycle-row"><div><b>${esc(x.label)}</b><small>${esc(t('device.created',dateTime(x.created)))} · ${esc(x.last_used?t('passkey.used',dateTime(x.last_used)):t('passkey.unused'))}</small></div><button data-passkey="${esc(x.id)}" class="danger">${esc(t('passkey.remove'))}</button></article>`);
  for(const button of $$('[data-passkey]'))button.onclick=()=>removePasskey(button.dataset.passkey,rows.find(x=>x.id===button.dataset.passkey).label);
 }catch(error){if(generation!==sessionGeneration)return;card.classList.remove('hidden');add.classList.add('hidden');$('#passkeyList').replaceChildren();state.textContent=error.message;}
}
async function removePasskey(id,label){
 if(!await confirmAction(t('passkey.removeConfirm',label)))return;
 try{const proof=await requestStepUp('passkey-revoke',id,{closeOnSuccess:true});await request(`/api/v2/passkeys/${encodeURIComponent(id)}`,{method:'DELETE',headers:{'X-Shnas-Step-Up':proof}});toast(t('passkey.removed'));loadSecurity();}
 catch(error){if(error.name!=='AbortError')toast(error.message,true);}
}
$('#passkeyAdd').onclick=async()=>{
 const generation=sessionGeneration,dialog=$('#modal');let confirmed=null;
 try{
  const proof=await requestStepUp('passkey-register');confirmed=$('#stepUpForm');
  const start=await post('/api/v2/passkeys/register/start',{v:1},{headers:{'X-Shnas-Step-Up':proof}});
  // Closed meanwhile, or used for something else: it does not open again by itself.
  if(generation!==sessionGeneration||!dialog.open||!confirmed?.isConnected)return;
  const until=performance.now()+270000;
  // The browser makes a passkey only right after a click, and what came before took a moment.
  modal(`<h2 id="modalTitle">${esc(t('passkey.add'))}</h2><p class="muted">${esc(t('passkey.makeHint'))}</p><form id="passkeyForm" class="form"><label>${esc(t('passkey.name'))}<input name="label" maxlength="64" autocomplete="off" placeholder="${esc(t('passkey.namePlace'))}"></label><button type="submit" class="lime">${esc(t('passkey.make'))}</button><p id="passkeyError" class="error" role="alert"></p></form>`);
  const form=$('#passkeyForm'),button=form.querySelector('button'),controller=new AbortController();
  dialog.addEventListener('close',()=>controller.abort(),{once:true});
  // The server takes every challenge once and for five minutes, so after that this has to begin again.
  const again=message=>{$('#passkeyError').textContent=message;button.textContent=t('passkey.again');button.disabled=false;form.onsubmit=event=>{event.preventDefault();$('#passkeyAdd').click()}};
  form.onsubmit=async event=>{
   event.preventDefault();if(button.disabled)return;
   if(performance.now()>until){again(t('error.passkey-challenge-invalid'));return;}
   button.disabled=true;$('#passkeyError').textContent='';let made=false;
   try{
    const credential=await ShNASPasskeys.create(start.options,controller.signal);made=true;
    await post('/api/v2/passkeys/register/finish',{v:1,challenge_id:start.challenge_id,label:form.elements.label.value.trim(),credential});
    if(generation!==sessionGeneration)return;
    if(form.isConnected)dialog.close();toast(t('passkey.added'));loadSecurity();
   }catch(error){
    if(generation!==sessionGeneration||error.name==='AbortError')return;
    const message=ShNASPasskeys.reason(error,'passkey.makeRefused');
    if(!form.isConnected||!dialog.open){toast(message,true);return;}
    if(made)again(message);else{$('#passkeyError').textContent=message;button.disabled=false;}
   }
  };
 }catch(error){
  if(generation!==sessionGeneration||error.name==='AbortError')return;
  // The window that asked for the password is still open and has nothing left to do.
  if(confirmed?.isConnected&&dialog.open)dialog.close();
  toast(error.message,true);
 }
};
async function loadSecurity(){
 void loadPasskeys();
 void withTools('settings',()=>{window.shnasNetworkDrive?.refresh();window.shnasInternetDrive?.refresh();window.shnasSftp?.refresh()});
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
}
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
$('#totpEnroll').onclick=async()=>{if(!capabilities.totp)return;try{const proof=await requestStepUp('totp-enroll');const d=await post('/api/v2/security/totp/enroll',{step_up_token:proof});if(!totpSetupDto(d))throw Error(t('error.badResponse',t('security.totp')));showTotpSetup(d.otpauth_uri,d.secret,d.enrollment_id);$('#totpVerify').onsubmit=e=>confirmTotp(e,d.enrollment_id)}catch(e){if(e.name!=='AbortError')toast(e.message,true)}};
$('#totpResume').onclick=async()=>{try{const d=await json('/api/v2/security/totp/pending');if(!totpSetupDto(d))throw Error(t('error.badResponse',t('security.totp')));showTotpSetup(d.otpauth_uri,d.secret,d.enrollment_id);$('#totpVerify').onsubmit=e=>confirmTotp(e,d.enrollment_id)}catch(error){toast(error.message,true)}};
$('#totpDisable').onclick=async()=>{if(!capabilities.totp)return;try{const proof=await requestStepUp('totp-disable');const d=await post('/api/v2/security/totp/disable',{step_up_token:proof});if(!exactEnvelope(d,['enabled'])||d.enabled!==false)throw Error(t('error.badResponse',t('security.totp')));$('#modal').close();loadSecurity();toast(t('totp.disabled2'))}catch(error){if(error.name!=='AbortError')toast(error.message,true)}};
$('#recoveryCodes').onclick=async()=>{if(!capabilities.totp)return;try{const proof=await requestStepUp('recovery-regenerate');const d=await post('/api/v2/security/recovery/regenerate',{step_up_token:proof});if(!recoveryDto(d))throw Error(t('error.badResponse',t('security.recovery')));showRecoveryCodes(d.recovery_codes)}catch(e){toast(e.message,true)}};
