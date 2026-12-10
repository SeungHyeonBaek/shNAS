'use strict';
// Runs the actual candidate pagination function with controlled promises.
const fs=require('node:fs'),vm=require('node:vm'),path=require('node:path');
const app=fs.readFileSync(process.argv[2]||path.resolve(__dirname,'../web/app-ui-r217.js'),'utf8');
const start=app.indexOf('async function loadNextFilePage('),end=app.indexOf('\nasync function loadAllFilePages(',start);
if(start<0||end<0)throw Error('Pagination function anchors missing');const code=app.slice(start,end);
function fixture(){let resolve,reject,calls=0,renders=0;const promise=new Promise((a,b)=>{resolve=a;reject=b});const nodes={count:{},statItems:{},statFolders:{}};
const state={fileListCursor:'old',fileListPageLoading:false,fileListContext:{generation:1,request:1,scope:'home',path:'old',sort:'name',ascending:true},fileRenderToken:1,sessionGeneration:1,listGeneration:1,scope:'home',path:'old',FILE_RENDER_BATCH:300,listAbort:null,encodeURIComponent,items:[],fileListSyntheticCount:0,fileListTotal:0,fileListFolders:0,fileRenderRows:[],fileRenderIndex:new Map(),json:()=>{calls++;return promise},$:s=>nodes[s.slice(1)],t:(_,n)=>String(n),appendFileRenderBatch:()=>renders++};vm.createContext(state);vm.runInContext(code,state);
return {state,resolve,reject,start:()=>state.loadNextFilePage(1),calls:()=>calls,renders:()=>renders,replace(){state.fileListContext={generation:1,request:2,scope:'home',path:'new'};state.listGeneration=2;state.fileRenderToken=2;state.path='new';state.fileListCursor='new';state.fileListPageLoading=true}}}
(async()=>{const checks=[],check=(name,ok)=>checks.push({name,passed:!!ok});
{const f=fixture(),p=f.start();f.replace();f.resolve({items:[{path:'stale'}]});await p;check('old-success-keeps-new-request-locked',f.state.fileListPageLoading);check('old-data-not-committed',f.state.items.length===0&&f.state.fileListCursor==='new')}
{const f=fixture(),p=f.start().catch(e=>e.message);f.replace();f.reject(Error('old-error'));const msg=await p;check('old-failure-keeps-new-request-locked',f.state.fileListPageLoading&&msg==='old-error')}
{const f=fixture(),p=f.start();f.resolve({items:[{path:'ok'}],next_cursor:'next',total:1,folders:0});await p;check('current-success-releases-and-renders',!f.state.fileListPageLoading&&f.renders()===1&&f.state.items[0].path==='ok')}
{const f=fixture(),p=f.start().catch(()=>{});f.reject(Error('expected'));await p;check('current-failure-releases-own-lock',!f.state.fileListPageLoading)}
{const f=fixture(),p=f.start();await f.start();f.resolve({items:[]});await p;check('same-request-deduplicated',f.calls()===1)}
const result={passed:checks.every(x=>x.passed),count:checks.length,checks};console.log(JSON.stringify(result,null,2));if(!result.passed)process.exitCode=1})().catch(e=>{console.error(e);process.exitCode=1});
