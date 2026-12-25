/* r304: passkeys in the browser: the choice on the sign-in page, and the calls the security page uses. */
(()=>{'use strict';
const bytes=value=>Uint8Array.from(atob(String(value).replace(/-/g,'+').replace(/_/g,'/')),c=>c.charCodeAt(0));
const text=value=>btoa(String.fromCharCode(...new Uint8Array(value))).replace(/\+/g,'-').replace(/\//g,'_').replace(/=+$/,'');
// The Android app has its own sign-in page and its own list of passkeys.
const inApp=()=>typeof ShNASAndroid!=='undefined';
const known=item=>({...item,id:bytes(item.id)});
let asked=null;
/** The address passkeys belong to: {origin,here}. An empty origin means that the server has none. No answer is an error. */
function place(){
 asked??=fetch('/api/v2/passkeys/config',{credentials:'same-origin',cache:'no-store',signal:AbortSignal.timeout?.(10000)}).then(answer=>{if(!answer.ok)throw Error();return answer.json();}).then(data=>{
  const origin=data?.v===1&&typeof data.origin==='string'?data.origin:'';
  return {origin,here:!!origin&&origin===location.origin&&!!window.PublicKeyCredential&&!!navigator.credentials?.create};
 }).catch(()=>{asked=null;throw Error(t('error.network-request-failed'));});
 return asked;
}
/** Why no passkey works on this page, or nothing where one does. */
const obstacle=({origin,here})=>here?'':!origin?t('error.passkey-not-configured'):origin===location.origin?t('passkey.browser'):t('passkey.elsewhere',origin);
/** Lets the browser sign a challenge of the server with a passkey that is there already. */
async function sign(options,signal){
 const credential=await navigator.credentials.get({publicKey:{...options,challenge:bytes(options.challenge),allowCredentials:(options.allowCredentials||[]).map(known)},signal});
 if(!credential)throw Error(t('error.passkey-verification-failed'));
 const r=credential.response;
 return {id:credential.id,rawId:text(credential.rawId),type:credential.type,response:{authenticatorData:text(r.authenticatorData),clientDataJSON:text(r.clientDataJSON),signature:text(r.signature),userHandle:r.userHandle?text(r.userHandle):null},extensions:credential.getClientExtensionResults()};
}
/** Lets the browser make a new passkey. */
async function create(options,signal){
 const credential=await navigator.credentials.create({publicKey:{...options,challenge:bytes(options.challenge),user:{...options.user,id:bytes(options.user.id)},excludeCredentials:(options.excludeCredentials||[]).map(known)},signal});
 if(!credential)throw Error(t('error.passkey-verification-failed'));
 const r=credential.response;
 return {id:credential.id,rawId:text(credential.rawId),type:credential.type,response:{attestationObject:text(r.attestationObject),clientDataJSON:text(r.clientDataJSON)},extensions:{}};
}
/** The browser gives the same answer for "cancelled", "too late" and "no passkey here". */
function reason(error,refused){
 if(error.name==='NotAllowedError')return /certificate/i.test(error.message)?t('passkey.certificate'):t(refused);
 return error.name==='InvalidStateError'?t('passkey.already'):error.name==='SecurityError'?t('passkey.wrongSite'):error.message;
}
let current=null;
async function login(button){
 const username=$('#username').value.trim(),note=$('#loginError'),generation=sessionGeneration;
 if(!username){note.textContent=t('passkey.nameFirst');$('#username').focus();return;}
 const mine=current=new AbortController(),{signal}=mine,form=$('#loginForm'),stop=()=>mine.abort();
 // Whoever signs in with the password meanwhile is not asked for a passkey afterwards.
 form.addEventListener('submit',stop);
 button.disabled=true;note.textContent='';
 try{
  const start=await post('/api/v2/passkeys/auth/start',{v:1,username},{sessionGeneration:generation,signal});
  const credential=await sign(start.options,signal);
  if(generation!==sessionGeneration)return;
  const done=await post('/api/v2/passkeys/auth/finish',{v:1,username,challenge_id:start.challenge_id,credential,remember:!!$('#rememberLogin')?.checked},{sessionGeneration:generation,signal});
  if(generation!==sessionGeneration||signal.aborted)return;
  csrf=done.csrf;await boot();
 }catch(error){if(generation===sessionGeneration&&!signal.aborted)note.textContent=reason(error,'passkey.loginRefused');}
 finally{form.removeEventListener('submit',stop);if(current===mine)current=null;button.disabled=false;}
}
/** Offers the passkey under the sign-in button where it can work. */
async function offer(){
 current?.abort();
 if(inApp()||$('#passkeyLogin'))return;
 const {here}=await place().catch(()=>({here:false}));
 if(!here||$('#passkeyLogin'))return;
 const button=document.createElement('button');
 button.type='button';button.id='passkeyLogin';button.className='oidc-login-button';button.dataset.i18n='passkey.login';button.textContent=t('passkey.login');
 button.onclick=()=>login(button);
 $('#loginForm button[type="submit"]').insertAdjacentElement('afterend',button);
}
window.ShNASPasskeys=Object.freeze({place,obstacle,sign,create,reason,offer,inApp});
})();
