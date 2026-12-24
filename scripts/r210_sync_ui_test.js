#!/usr/bin/env node
'use strict';
// Exercise the production sync functions with delayed network responses and a
// small DOM lifecycle adapter. This does not assert real-browser rendering.
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const vm=require('node:vm');
const source=fs.readFileSync(path.join(__dirname,'../web/settings-r296.js'),'utf8');
const start=source.indexOf('function syncScopeValid('),finish=source.indexOf('\nfunction loadSettings()',start);
assert.ok(start>=0&&finish>start);
const production=source.slice(start,finish);
const id='a'.repeat(24),token=version=>`st${version}.${id}.${'b'.repeat(43)}`;
const issued=(scope='shared',v=2)=>({v,id,name:'Desk',scope,created:100,expires:200,token:token(v)});
const folders={v:1,folders:[{id:'writers',name:'Writers',access:'write'},{id:'readers',name:'Readers',access:'read'},{id:'owners',name:'Owners',access:'manage'}]};
const enrollment=(scope='team:writers',v=2)=>({v,user_code:'ABCD-2345',name:'Desk',ttl_days:90,state:'pending',...(v===2?{scope,scope_name:'Writers'}:{})});
const deferred=()=>{let resolve,reject;const promise=new Promise((yes,no)=>{resolve=yes;reject=no});return {promise,resolve,reject}};
const flush=async()=>{for(let i=0;i<8;i++)await Promise.resolve()};
let checks=0;
function context(){
 const observers=new Set(),calls={modals:[],post:[],json:[],toasts:[],history:[]};let nodes={};
 class Observer{constructor(fn){this.fn=fn}observe(){observers.add(this)}disconnect(){observers.delete(this)}}
 class Element{constructor(id=''){this.id=id;this.value='';this.disabled=false;this.isConnected=true;this.children=[];this.textContent='';this.onclick=null;this.inner='';}querySelector(selector){return selector==='button'?this.button:selector==='code'?this.code:null}querySelectorAll(selector){return selector==='input'?this.inputs||[]:[]}removeAttribute(name){if(name==='value')this.originalValue=''}set innerHTML(value){this.inner=value;if(this.select){const match=/<option value="([^"]*)">/.exec(value);this.value=match?.[1]||''}}get innerHTML(){return this.inner}}
 class Dialog extends EventTarget{constructor(){super();this.open=false}close(){this.open=false;queueMicrotask(()=>this.dispatchEvent(new Event('close')))}}
 const dialog=new Dialog(),body={firstChild:null,contains:element=>element.isConnected&&Object.values(nodes).includes(element)};
 const window=new EventTarget();
 function modal(html){
  calls.modals.push(html);for(const element of Object.values(nodes))element.isConnected=false;nodes={};
  for(const match of html.matchAll(/\bid="([^"]+)"/g))nodes[match[1]]=new Element(match[1]);
  body.firstChild=Object.values(nodes)[0]||null;dialog.open=true;
  const form=nodes.syncTokenForm;
  if(form){form.elements={name:new Element(),scope:new Element(),ttl:new Element()};form.elements.name.value='Desk';form.elements.scope.select=true;form.elements.ttl.value='90';form.button=new Element();form.button.disabled=true;}
  const anchor=nodes.syncIssuedToken;
  if(anchor){anchor.inputs=[new Element(),nodes.syncTokenValue];nodes.syncTokenValue.value=issued().token;anchor.code=new Element();anchor.code.textContent='secret command';}
  for(const observer of [...observers])queueMicrotask(()=>{if(observers.has(observer))observer.fn()});
 }
 const sandbox={URL,URLSearchParams,AbortController,DOMException,MutationObserver:Observer,window,console,sessionGeneration:1,me:{id:'user'},capabilities:{sync_tokens:true},
  location:{origin:'https://fixture.invalid',href:'https://fixture.invalid/?sync_enroll=ABCD-2345',search:'?sync_enroll=ABCD-2345'},history:{state:null,replaceState(...args){calls.history.push(args)}},
  navigator:{clipboard:{writeText:async()=>{}}},confirm:()=>true,
  t:key=>key,esc:value=>String(value).replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;').replaceAll('"','&quot;'),toast:(...args)=>calls.toasts.push(args),dateTime:value=>String(value),
  $:selector=>selector==='#modal'?dialog:selector==='#modalBody'?body:nodes[selector.slice(1)],modal,
  json:async(url,options)=>{calls.json.push({url,options});return url.includes('enroll/status')?enrollment():folders},
  post:async(url,value,options)=>{calls.post.push({url,value,options});return url.endsWith('/tokens')?issued(value.scope):{v:value.v,user_code:value.user_code,...(value.v===2?{scope:value.scope}:{}),state:url.endsWith('approve')?'approved':'denied',approved:url.endsWith('approve')}},
  request:async()=>({})};
 vm.createContext(sandbox);vm.runInContext(production,sandbox);
 return {sandbox,calls,dialog,body,modal,get nodes(){return nodes}};
}
async function run(){
 {
  const {sandbox:s}=context();assert(s.syncTokenDto(issued()));assert(s.syncTokenDto(issued('home',1)));assert(s.syncTokenDto(issued('home',2)));assert(!s.syncTokenDto(issued('shared',1)));assert(!s.syncTokenDto({...issued(),id:'c'.repeat(24)}));assert(!s.syncTokenDto({...issued(),token:token(1)}));checks++;
  for(const scope of ['home:other','shared/../home','team:','team:a/b','team:x\n--force','team:'+'a'.repeat(65),['home','shared']])assert(!s.syncScopeValid(scope));checks++;
  const choices=s.syncWritableScopes(folders);assert.deepEqual(Array.from(choices,x=>x.scope),['home','shared','team:writers','team:owners']);assert.throws(()=>s.syncWritableScopes({v:1,folders:[{id:'x/../y',name:'X',access:'write'}]}));checks++;
  assert(s.syncLaunchCommand(issued('team:writers')).includes("--scope 'team:writers'"));assert(s.syncLaunchCommand(issued('home',1)).includes("--scope 'home'"));assert.equal(s.syncShellArgument("x'y"),"'x'\\''y'");checks++;
  assert(s.syncEnrollmentDto(enrollment(),'abcd-2345'));assert(!s.syncEnrollmentDto({...enrollment(),user_code:'ABCD-2346'},'ABCD-2345'));assert(!s.syncEnrollmentDto({...enrollment(),v:1},'ABCD-2345'));assert(!s.syncEnrollmentDto({...enrollment(),scope_name:undefined},'ABCD-2345'));checks++;
  const list={v:2,items:[{...issued('home',1),protocol_version:1,active:true,revoked:false},{...issued(),protocol_version:2,active:true,revoked:false}]};assert(s.syncTokenListDto(list));list.items[0].scope='shared';assert(!s.syncTokenListDto(list));checks++;
 }
 {
  const x=context();await x.sandbox.createSyncToken();const form=x.nodes.syncTokenForm;form.elements.scope.value='team:writers';await form.onsubmit({preventDefault(){}});
  assert.equal(x.calls.post.length,1);assert.equal(x.calls.post[0].value.scope,'team:writers');assert.equal(x.calls.post[0].value.v,2);assert(x.calls.modals.at(-1).includes('team:writers'));checks++;
 }
 {
  const x=context(),pending=deferred();x.sandbox.post=async(url,value,options)=>{x.calls.post.push({url,value,options});return pending.promise};await x.sandbox.createSyncToken();const form=x.nodes.syncTokenForm;form.elements.scope.value='shared';const task=form.onsubmit({preventDefault(){}});await form.onsubmit({preventDefault(){}});assert.equal(x.calls.post.length,1);
  x.modal('<section id="replacement">New action</section>');await flush();assert.equal(x.calls.post[0].options.signal.aborted,true);pending.resolve(issued());await task;assert(x.nodes.replacement);assert.equal(x.calls.modals.length,2);checks++;
 }
 {
  const x=context();x.sandbox.post=async()=>issued('home');await x.sandbox.createSyncToken();const form=x.nodes.syncTokenForm;form.elements.scope.value='shared';await form.onsubmit({preventDefault(){}});assert(!x.nodes.syncIssuedToken);assert.equal(x.nodes.syncTokenCreateStatus.textContent,'sync.createUncertain');checks++;
 }
 {
  const x=context();x.sandbox.post=async(url,value,options)=>{x.calls.post.push({url,value,options});throw new TypeError('lost acknowledgement')};await x.sandbox.createSyncToken();const form=x.nodes.syncTokenForm;form.elements.scope.value='shared';await form.onsubmit({preventDefault(){}});await form.onsubmit({preventDefault(){}});assert.equal(x.calls.post.length,1,'an unknown commit result cannot be replayed by double click');checks++;
 }
 {
  const x=context(),pending=deferred();x.sandbox.json=()=>pending.promise;const task=x.sandbox.createSyncToken();x.sandbox.sessionGeneration++;pending.resolve(folders);await task;assert.equal(x.nodes.syncTokenForm.button.disabled,true);checks++;
 }
 {
  const x=context();await x.sandbox.askSyncEnrollment('ABCD-2345');assert(x.calls.modals[0].includes('team:writers'));await x.nodes.syncEnrollApprove.onclick();assert.equal(x.calls.post[0].value.scope,'team:writers');assert.equal(x.calls.post[0].value.v,2);assert.equal(x.dialog.open,false);checks++;
 }
 {
  const x=context();x.sandbox.json=async()=>enrollment('home',1);await x.sandbox.askSyncEnrollment('ABCD-2345');assert(x.calls.modals[0].includes('(home)'));await x.nodes.syncEnrollDeny.onclick();assert.equal(x.calls.post[0].value.v,1);assert.equal(Object.hasOwn(x.calls.post[0].value,'scope'),false);checks++;
 }
 {
  const x=context(),pending=deferred();x.sandbox.json=()=>pending.promise;const task=x.sandbox.askSyncEnrollment('ABCD-2345');x.modal('<section id="replacement">New action</section>');pending.resolve(enrollment());await task;assert.equal(x.calls.modals.length,1);assert(x.nodes.replacement);
  // The question was not lost: it comes once the other dialog is closed.
  x.dialog.close();for(let i=0;i<4;i++)await flush();assert.equal(x.calls.modals.length,2);assert(x.nodes.syncEnrollmentReview);checks++;
 }
 {
  const x=context(),pending=deferred();x.sandbox.post=()=>pending.promise;await x.sandbox.askSyncEnrollment('ABCD-2345');const task=x.nodes.syncEnrollApprove.onclick();x.modal('<section id="replacement">New action</section>');pending.resolve({v:2,user_code:'ABCD-2345',scope:'team:writers',approved:true,state:'approved'});await task;assert.equal(x.dialog.open,true);assert(x.nodes.replacement);assert.equal(x.calls.history.length,0);checks++;
 }
 {
  const x=context();x.sandbox.showSyncToken(issued());const anchor=x.nodes.syncIssuedToken,input=x.nodes.syncTokenValue,button=x.nodes.copySyncToken;x.dialog.close();await flush();assert.equal(input.value,'');assert.equal(anchor.code.textContent,'');assert.equal(button.onclick,null);checks++;
 }
 console.log(JSON.stringify({passed:true,count:checks,scope:'production-sync-functions-async-DOM-contract'}));
}
run().catch(error=>{console.error(error);process.exitCode=1});
