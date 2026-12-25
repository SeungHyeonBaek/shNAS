#!/usr/bin/env node
'use strict';
// Execute the production modal lifecycle with a small deterministic DOM adapter.
// This is an async UI contract test; it does not claim hardware/WebAuthn UI QA.
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const vm=require('node:vm');
const source=fs.readFileSync(path.join(__dirname,'../web/security-r296.js'),'utf8');
const start=source.indexOf('let stepUpPendingAbort=null;');
const finish=source.indexOf('\nfunction securityStatusDto(',start);
assert.ok(start>=0&&finish>start,'production step-up lifecycle must be present');
const production=source.slice(start,finish);
const methods={v:1,totp:false,passkey:false,existing_factor_required:false,federated:false};
const proof={v:1,purpose:'totp-enroll',target:'user',expires:2147483647,step_up_token:'a'.repeat(43)};
const deferred=()=>{let resolve,reject;const promise=new Promise((yes,no)=>{resolve=yes;reject=no});return {promise,resolve,reject}};
const flush=async()=>{for(let i=0;i<5;i++)await Promise.resolve()};
let checks=0;
function context(){
 const observers=new Set(),calls={methods:[],proofs:[],modals:0};let currentForm=null,currentStatus=null;
 class Observer{constructor(callback){this.callback=callback}observe(){observers.add(this)}disconnect(){observers.delete(this)}}
 class Dialog extends EventTarget{constructor(){super();this.open=false}querySelector(selector){return selector==='#stepUpForm'?currentForm:null}close(){this.open=false;queueMicrotask(()=>this.dispatchEvent(new Event('close')))}}
 const dialog=new Dialog(),body={};let cancelButton=null,passkeyButton=null;
 function modal(markup=''){
  calls.lastMarkup=markup;
  calls.modals++;dialog.open=true;const inputs=[{value:'password-fixture'}],buttons=[{disabled:false},{disabled:false}];
  currentForm={elements:{current_password:inputs[0]},querySelectorAll(selector){return selector==='input'?inputs:buttons}};
  currentStatus={textContent:''};cancelButton={onclick:null};passkeyButton=null;
  for(const observer of [...observers])queueMicrotask(()=>{if(observers.has(observer))observer.callback()});
 }
 const sandbox={AbortController,DOMException,MutationObserver:Observer,sessionGeneration:1,console,
  t:(key)=>key,esc:value=>String(value),modal,exactEnvelope:(value,keys)=>!!value&&Object.keys(value).sort().join('|')===[...keys].sort().join('|'),
  $:selector=>({'#modal':dialog,'#modalBody':body,'#stepUpForm':currentForm,'#stepUpStatus':currentStatus,'#stepUpCancel':cancelButton,'#stepUpPasskey':passkeyButton})[selector],
  json:async(url,options)=>{calls.methods.push({url,options});return {...methods}},
  post:async(url,value,options)=>{calls.proofs.push({url,value,options});return {...proof}},
  stepUpPasskey:async()=>({...proof})};
 vm.createContext(sandbox);vm.runInContext(production,sandbox);
 return {sandbox,calls,dialog,get form(){return currentForm},get status(){return currentStatus},get cancel(){return cancelButton},modal};
}
async function rejectsAbort(promise){await assert.rejects(promise,error=>error.name==='AbortError');checks++}
async function run(){
 for(const [place,button,obstacle] of [[async()=>{throw Error('no answer')},true,false],[async()=>'here',true,false],[async()=>'elsewhere',false,true]]){
  // The authenticator app can always confirm; the passkey only where it works or where that is not known.
  const x=context();x.sandbox.json=async()=>({...methods,totp:true,passkey:true,existing_factor_required:true});
  x.sandbox.ShNASPasskeys={inApp:()=>false,place,obstacle:value=>value==='here'?'':'only at that address'};
  const request=x.sandbox.requestStepUp('dav-password'),rejected=rejectsAbort(request);await flush();await flush();
  assert(x.calls.lastMarkup.includes('name="code"'));assert.equal(x.calls.lastMarkup.includes('id="stepUpPasskey"'),button);assert.equal(x.calls.lastMarkup.includes('only at that address'),obstacle);
  x.cancel.onclick();await rejected;checks++;
 }
 {
  const x=context(),request=x.sandbox.requestStepUp('passkey-register');await flush();x.form.onsubmit({preventDefault(){}});await request;assert.equal(x.dialog.open,true);
  x.cancel.onclick();assert.equal(x.dialog.open,false,'the window still closes while the caller goes on');checks++;
 }
 {
  const x=context(),external=new AbortController();external.abort();await rejectsAbort(x.sandbox.requestStepUp('totp-enroll','',{signal:external.signal}));assert.equal(x.calls.methods.length,0);assert.equal(x.calls.modals,0);checks++;
 }
 {
  const x=context(),pending=deferred(),external=new AbortController();x.sandbox.json=()=>pending.promise;
  const request=x.sandbox.requestStepUp('totp-enroll','',{signal:external.signal});const outcome=rejectsAbort(request);external.abort();pending.resolve({...methods});await outcome;assert.equal(x.calls.modals,0);checks++;
 }
 {
  const x=context(),pending=deferred();x.sandbox.json=()=>pending.promise;const request=x.sandbox.requestStepUp('totp-enroll');const outcome=rejectsAbort(request);x.sandbox.sessionGeneration++;pending.resolve({...methods});await outcome;assert.equal(x.calls.modals,0);checks++;
 }
 {
  const x=context(),one=deferred(),two=deferred(),older=new AbortController(),newer=new AbortController();let count=0;x.sandbox.json=()=>++count===1?one.promise:two.promise;
  const first=x.sandbox.requestStepUp('totp-enroll','',{signal:older.signal});const rejected=rejectsAbort(first);
  const second=x.sandbox.requestStepUp('totp-enroll','',{signal:newer.signal});const secondOutcome=rejectsAbort(second);
  one.resolve({...methods});two.resolve({...methods});await rejected;await flush();assert.equal(x.calls.modals,1);assert.equal(x.dialog.open,true);
  older.abort();await flush();assert.equal(x.dialog.open,true,'old abort cannot close a newer modal');newer.abort();await secondOutcome;checks++;
 }
 {
  const x=context(),request=x.sandbox.requestStepUp('totp-enroll');const rejected=rejectsAbort(request);await flush();const oldForm=x.form;x.modal();await rejected;
  assert.notEqual(x.form,oldForm);assert.equal(x.dialog.open,true,'old request must leave replacement modal open');checks++;
 }
 {
  const x=context(),request=x.sandbox.requestStepUp('totp-enroll');await flush();const form=x.form;form.onsubmit({preventDefault(){}});assert.equal(await request,proof.step_up_token);assert.equal(form.elements.current_password.value,'');assert.equal(x.dialog.open,true,'caller may replace its successful modal without queued close');checks++;
 }
 {
  const x=context(),signal=new AbortController(),request=x.sandbox.requestStepUp('native-storage','a'.repeat(64),{signal:signal.signal});const rejected=rejectsAbort(request);await flush();assert.equal(x.calls.lastMarkup.includes('stepup.impact'),false,'native storage must not claim that authentication factors or other sessions are changed');signal.abort();await rejected;checks++;
 }
 {
  const x=context(),request=x.sandbox.requestStepUp('totp-enroll','',{closeOnSuccess:true});await flush();const form=x.form;form.onsubmit({preventDefault(){}});assert.equal(await request,proof.step_up_token);assert.equal(x.dialog.open,false);assert.equal(form.elements.current_password.value,'');x.modal();await flush();assert.equal(x.dialog.open,true,'queued close from successful step-up must leave the next modal open');checks++;
 }
 {
  const x=context(),pending=deferred();x.sandbox.post=()=>pending.promise;const request=x.sandbox.requestStepUp('totp-enroll','',{closeOnSuccess:true});const rejected=rejectsAbort(request);await flush();x.form.onsubmit({preventDefault(){}});x.modal();await rejected;pending.resolve({...proof});await flush();assert.equal(x.dialog.open,true,'old success cannot close a replacement modal');checks++;
 }
 {
  const x=context(),pending=deferred();x.sandbox.post=()=>pending.promise;const request=x.sandbox.requestStepUp('totp-enroll');const rejected=rejectsAbort(request);await flush();x.form.onsubmit({preventDefault(){}});x.sandbox.sessionGeneration++;pending.resolve({...proof});await rejected;assert.equal(x.dialog.open,false);checks++;
 }
 {
  const x=context();x.sandbox.post=async()=>({...proof,purpose:'dav-password'});const request=x.sandbox.requestStepUp('totp-enroll');const rejected=rejectsAbort(request);await flush();x.form.onsubmit({preventDefault(){}});await flush();assert.equal(x.dialog.open,true);assert.equal(x.status.textContent,'error.badResponse');x.cancel.onclick();await rejected;checks++;
 }
 console.log(JSON.stringify({passed:true,count:checks,scope:'production-function-async-DOM-contract'}));
}
run().catch(error=>{console.error(error);process.exitCode=1});
