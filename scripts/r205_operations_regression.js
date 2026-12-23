'use strict';
const fs=require('fs'),vm=require('vm'),assert=require('assert'),path=require('path');
const source=fs.readFileSync(path.join(__dirname,'../web/operations-r203.js'),'utf8');
const results=[],tick=()=>new Promise(r=>setImmediate(r));
function fixture(signedIn=false,admin=false){
 const listeners={},nodes={},requests=[];let mutation;
 function element(id){return {id,hidden:false,attrs:{},children:[],classList:{contains:k=>k==='hidden'&&nodes[id].hidden},setAttribute(k,v){this.attrs[k]=v},removeAttribute(k){delete this.attrs[k]},getAttribute(k){return this.attrs[k]},prepend(e){this.children.unshift(e);nodes[e.id]=e;e.parent=this},remove(){if(this.parent)this.parent.children=this.parent.children.filter(e=>e!==this);delete nodes[this.id]},textContent:''};}
 for(const id of ['app','adminNav','adminPage','body'])nodes[id]=element(id);
 nodes.app.hidden=!signedIn;nodes.adminNav.hidden=!admin;
 const context=vm.createContext({console,AbortController,setTimeout,clearTimeout,setInterval:()=>0,Date,
 document:{documentElement:{lang:'ko'},hidden:false,readyState:'complete',getElementById:id=>nodes[id]||null,createElement:()=>element(''),body:nodes.body,addEventListener:(k,fn)=>listeners[k]=fn},window:{addEventListener:()=>{}},
 MutationObserver:class{constructor(fn){mutation=fn}observe(){}},
 fetch:(url,opts)=>new Promise(resolve=>requests.push({resolve,opts,url}))});
 vm.runInContext(source,context);
 return {nodes,requests,listeners,changed:()=>mutation?.(),login:()=>{nodes.app.hidden=false;nodes.adminNav.hidden=false;mutation?.()},logout:()=>{listeners.click?.({target:{closest:selector=>selector.includes('#accountSignOut')?{}:null}});nodes.app.hidden=true;mutation?.()}};
}
async function test(name,fn){try{await fn();results.push({name,passed:true})}catch(e){results.push({name,passed:false,error:e.message})}}
(async()=>{
 await test('anonymous-does-not-poll-admin-endpoint',async()=>{const f=fixture();await tick();assert.equal(f.requests.length,0)});
 await test('ordinary-user-does-not-poll-admin-endpoint',async()=>{const f=fixture(true,false);await tick();assert.equal(f.requests.length,0)});
 await test('admin-warning-is-scoped-to-admin-page',async()=>{const f=fixture(true,true);assert.equal(f.requests.length,1);f.requests[0].resolve({status:200,ok:true,json:async()=>({v:1,warnings:['backup-failed']})});await tick();assert.equal(f.nodes.body.children.length,0);assert.equal(f.nodes.adminPage.children.length,1);assert.equal(f.nodes.adminNav.attrs['data-ops-warning'],'1')});
 await test('logout-rejects-late-response',async()=>{const f=fixture(true,true);f.logout();f.requests[0].resolve({status:200,ok:true,json:async()=>({v:1,warnings:['backup-failed']})});await tick();assert.equal(f.nodes.adminPage.children.length,0);assert.equal(f.requests[0].opts.signal.aborted,true)});
 await test('logout-during-json-decode-rejects-late-content',async()=>{const f=fixture(true,true);let resume;f.requests[0].resolve({status:200,ok:true,json:()=>new Promise(r=>resume=r)});await tick();f.logout();resume({v:1,warnings:['backup-failed']});await tick();assert.equal(f.nodes.adminPage.children.length,0)});
 await test('new-login-gets-fresh-warning-state',async()=>{const f=fixture();f.login();assert.equal(f.requests.length,1);f.logout();f.login();assert.equal(f.requests.length,2);f.requests[0].resolve({status:200,ok:true,json:async()=>({v:1,warnings:['backup-failed']})});f.requests[1].resolve({status:200,ok:true,json:async()=>({v:1,warnings:[]})});await tick();assert.equal(f.nodes.adminPage.children.length,0)});
 console.log(JSON.stringify({passed:results.every(x=>x.passed),count:results.length,checks:results},null,2));if(results.some(x=>!x.passed))process.exitCode=1;
})().catch(e=>{console.error(e);process.exitCode=1});
