'use strict';
// Executes the shipped app functions with controlled asynchronous responses.
const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict'),crypto=require('node:crypto');
const root=path.resolve(__dirname,'..'),source=fs.readFileSync(path.join(root,'web/admin-panels-r215.js'),'utf8');
const start=source.indexOf('async function loadApps(){'),end=source.indexOf('\nasync function loadAntivirus()',start);assert(start>=0&&end>start);
const code=source.slice(start,end);
function deferred(){let resolve;const promise=new Promise(r=>resolve=r);return {promise,resolve};}
function fixture(){
 const status={textContent:''},button={disabled:false};const form={dataset:{appInstall:'rhwp',appRuntime:'sidecar'},endpoint:{value:'renderer:8090'},querySelector:()=>button,querySelectorAll:()=>[{value:'documents.preview'}]};
 const calls=[],renders=[];const context={me:{id:'admin',role:'admin'},appsLoadGeneration:0,ensureAppsSection:()=>true,$:()=>status,$$:selector=>selector==='[data-app-install]'?[form]:[],json:async()=>({v:1,apps:[]}),rowList:(selector,rows)=>renders.push(rows),post:async(route,body)=>{calls.push({route,body});return {v:1,plan_id:'reviewed-plan',added:[],removed:[],version:'1.0.0'};},confirm:()=>true,confirmAction:async()=>true,t:(key,...args)=>key,toast:()=>{},loadAntivirus:()=>{}};
 vm.createContext(context);vm.runInContext(code,context);return {context,status,button,form,calls,renders,load:()=>vm.runInContext('loadApps()',context)};
}
const checks=[];async function test(name,fn){await fn();checks.push({name,passed:true});}
(async()=>{
 await test('late-catalog-response-after-logout-not-rendered',async()=>{const f=fixture(),d=deferred();f.context.json=()=>d.promise;const pending=f.load();f.context.me=null;d.resolve({v:1,apps:[]});await pending;assert.equal(f.renders.length,0)});
 await test('older-load-cannot-overwrite-later-load',async()=>{const f=fixture(),a=deferred(),b=deferred();let n=0;f.context.json=()=>++n===1?a.promise:b.promise;const p=f.load(),q=f.load();b.resolve({v:1,apps:[{id:'new'}]});await q;a.resolve({v:1,apps:[{id:'old'}]});await p;assert.equal(f.renders.length,1);assert.equal(f.renders[0][0].id,'new')});
 await test('no-grant-selection-does-not-call-install-api',async()=>{const f=fixture();await f.load();f.form.querySelectorAll=()=>[];await f.form.onsubmit({preventDefault(){}});assert.equal(f.calls.length,0);assert.equal(f.button.disabled,false)});
 await test('cancelled-review-does-not-install',async()=>{const f=fixture();f.context.confirmAction=async()=>false;await f.load();await f.form.onsubmit({preventDefault(){}});assert.equal(f.calls.length,1);assert.equal(f.calls[0].route,'/api/v2/admin/apps/plan');assert.equal(f.button.disabled,false)});
 await test('logout-during-plan-does-not-install',async()=>{const f=fixture(),d=deferred();await f.load();f.context.post=(route,body)=>{f.calls.push({route,body});return d.promise};const pending=f.form.onsubmit({preventDefault(){}});f.context.me=null;d.resolve({v:1,plan_id:'late',added:[],removed:[],version:'1.0.0'});await pending;assert.equal(f.calls.length,1);assert.equal(f.button.disabled,false)});
 await test('reviewed-plan-and-grants-forwarded-without-widening',async()=>{const f=fixture();await f.load();await f.form.onsubmit({preventDefault(){}});assert.equal(f.calls.length,2);assert.equal(f.calls[1].route,'/api/v2/admin/apps/install');assert.equal(f.calls[1].body.expected_plan,'reviewed-plan');assert.equal(JSON.stringify(f.calls[1].body.granted),'["documents.preview"]')});
 console.log(JSON.stringify({passed:true,count:checks.length,checks,source_sha256:crypto.createHash('sha256').update(source).digest('hex'),scope:'actual function body; controlled async boundary; no network'},null,2));
})().catch(error=>{console.error(error.stack);process.exitCode=1});
