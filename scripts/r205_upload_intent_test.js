#!/usr/bin/env node
'use strict';
// Execute the actual application functions with controlled await boundaries.
const fs=require('node:fs'),vm=require('node:vm'),assert=require('node:assert/strict');
const source=fs.readFileSync(require('node:path').join(__dirname,'../web/app.js'),'utf8');
function part(start,end){const a=source.indexOf(start),b=source.indexOf(end,a+start.length);assert(a>=0&&b>a,start);return source.slice(a,b);}
const code=[part('function captureUploadIntent(','function armUploadInput('),part('async function uploadSelectedFiles(','async function readDirectoryFiles('),part('async function upload(files','// Small, one-part files'),part('async function prepareNormalUpload(','async function uploadSelectedFiles('),part('async function prepareVaultUpload(','async function bindVaultQueuedUploads('),part('async function queueVaultUploads(','async function startVaultUploadJob(')].join('\n');
const tick=()=>new Promise(r=>setImmediate(r));
const deferred=()=>{let resolve;const promise=new Promise(r=>resolve=r);return {promise,resolve}};
function fixture(){
 const queued=[],writes=[];
 const ctx={Map,Set,Promise,DOMException,console,scope:'home',path:'original',sessionGeneration:7,me:{id:'owner',guest:false},vaultMeta:{id:'safe-vault',items:[]},vaultKey:{},vaultNames:new Map(),uploads:[],UPLOAD_SETTLED:new Set(['done']),crypto:{randomUUID:()=>String(Math.random())},
 vaultBrowsePath:()=>false,toast:()=>{},t:x=>x,loadFiles:()=>{},vaultFolderId:()=>'',
 findUploadConflicts:async()=>({conflicts:[]}),chooseUploadConflictPolicy:async()=>null,
 uploadConflictKey:(path,name)=>path+'\0'+name,uploadConflictResolutionDto:()=>true,
 queueUploads:(files,passwords,destination)=>queued.push({files,destination}),collectGuestUploadPasswords:async()=>new Map(),
 post:async(...args)=>{writes.push(args);return {resolved:1,missing:0}},request:async(...args)=>{writes.push(args)},
 ensureVaultAllItems:async()=>{},vaultItemMetadata:async()=>({name:'fixture.txt'}),vaultLogicalPath:x=>x,
 vaultFileFingerprint:async()=>'',cancelVaultThumbnailBackfills:()=>{},setUploadPanelDismissed:()=>{},setUploadPanelExpanded:()=>{},renderUploads:()=>{},pumpUploads:()=>{},vaultFolderPath:id=>'vault:'+id};
 vm.createContext(ctx);vm.runInContext(code,ctx);return {ctx,queued,writes};
}
const file={name:'fixture.txt',size:12,type:'text/plain',slice:()=>{}};
const checks=[];
async function test(name,fn){try{await fn();checks.push({name,passed:true})}catch(e){checks.push({name,passed:false,error:e.message})}}
(async()=>{
 await test('picker-destination-survives-home-to-shared-navigation',async()=>{const {ctx,queued}=fixture();const intent=ctx.captureUploadIntent();ctx.scope='shared';ctx.path='different';await ctx.uploadSelectedFiles([file],false,intent);assert.equal(queued.length,1);assert.equal(queued[0].destination.scope,'home');assert.equal(queued[0].destination.path,'original')});
 await test('old-normal-picker-cannot-upload-as-new-session',async()=>{const {ctx,queued}=fixture();const intent=ctx.captureUploadIntent();ctx.sessionGeneration++;await ctx.uploadSelectedFiles([file],false,intent);assert.equal(queued.length,0)});
 await test('old-vault-picker-cannot-upload-as-new-session',async()=>{const {ctx}=fixture();const intent=ctx.captureUploadIntent(true);ctx.sessionGeneration++;await ctx.uploadSelectedFiles([file],true,intent);await tick();assert.equal(ctx.uploads.length,0)});
 await test('logout-during-conflict-check-does-not-queue-upload',async()=>{const {ctx,queued}=fixture(),d=deferred();ctx.findUploadConflicts=()=>d.promise;const work=ctx.upload([file]);ctx.sessionGeneration++;d.resolve({conflicts:[]});await work;assert.equal(queued.length,0)});
 await test('logout-during-overwrite-dialog-does-not-send-write',async()=>{const {ctx,writes}=fixture(),d=deferred();ctx.findUploadConflicts=async()=>({conflicts:[{path:'original',name:file.name,kind:'file'}]});ctx.chooseUploadConflictPolicy=()=>d.promise;const work=ctx.upload([file]);await tick();ctx.sessionGeneration++;d.resolve('overwrite');await work;assert.equal(writes.length,0)});
 await test('logout-during-guest-pin-dialog-does-not-queue',async()=>{const {ctx,queued}=fixture(),d=deferred();ctx.me.guest=true;ctx.collectGuestUploadPasswords=()=>d.promise;const work=ctx.upload([file]);await tick();ctx.sessionGeneration++;d.resolve(new Map());await work;assert.equal(queued.length,0)});
 await test('logout-during-vault-fingerprint-does-not-repopulate-queue',async()=>{const {ctx}=fixture(),d=deferred();ctx.vaultFileFingerprint=()=>d.promise;const work=ctx.queueVaultUploads([file]);await tick();ctx.sessionGeneration++;d.resolve('fingerprint');await work;assert.equal(ctx.uploads.length,0)});
 await test('logout-during-vault-metadata-does-not-repopulate-names',async()=>{const {ctx}=fixture(),d=deferred();ctx.vaultMeta.items=[{id:'item'}];ctx.vaultItemMetadata=()=>d.promise;const work=ctx.prepareVaultUpload([file],ctx.vaultMeta,ctx.vaultKey);await tick();ctx.sessionGeneration++;ctx.vaultNames.clear();d.resolve({name:'fixture.txt'});await work;assert.equal(ctx.vaultNames.size,0)});
 await test('logout-during-vault-conflict-dialog-does-not-delete',async()=>{const {ctx,writes}=fixture(),d=deferred();ctx.vaultMeta.items=[{id:'item'}];ctx.vaultNames.set('item',{name:'fixture.txt'});ctx.chooseUploadConflictPolicy=()=>d.promise;const work=ctx.prepareVaultUpload([file],ctx.vaultMeta,ctx.vaultKey);await tick();ctx.sessionGeneration++;d.resolve('overwrite');await work;assert.equal(writes.length,0)});
 await test('current-session-upload-remains-functional',async()=>{const {ctx,queued}=fixture();await ctx.uploadSelectedFiles([file],false,ctx.captureUploadIntent());assert.equal(queued.length,1);assert.equal(queued[0].destination.generation,7)});
 console.log(JSON.stringify({passed:checks.every(x=>x.passed),count:checks.length,checks},null,2));if(checks.some(x=>!x.passed))process.exitCode=1;
})().catch(e=>{console.error(e);process.exitCode=1});
