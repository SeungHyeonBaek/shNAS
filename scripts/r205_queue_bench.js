#!/usr/bin/env node
'use strict';
// Queue bookkeeping only. No network, encryption, user data or real upload.
const fs=require('node:fs'),vm=require('node:vm'),cp=require('node:child_process'),assert=require('node:assert/strict'),crypto=require('node:crypto');
const root=require('node:path').join(__dirname,'..');
const versions={before:cp.execFileSync('git',['show','78f65b6:web/app.js'],{cwd:root,encoding:'utf8'}),after:fs.readFileSync(root+'/web/app.js','utf8')};
const total=5000,selected=5000,checks=[];
function slice(s,a,b){const i=s.indexOf(a),j=s.indexOf(b,i+a.length);assert(i>=0&&j>i);return s.slice(i,j);}
async function trial(label,round){
 const src=versions[label],folder={id:'isolated-vault',items:[]},key={};let id=0;
 const ctx={Map,Set,Promise,me:{id:'owner'},sessionGeneration:7,vaultMeta:folder,vaultKey:key,retainSeconds:0,scope:'home',path:'',uploads:[],UPLOAD_SETTLED:new Set(['done']),crypto:{randomUUID:()=>String(++id)},vaultBrowsePath:()=>true,vaultLogicalPath:x=>x,vaultFolderPath:id=>'vault:'+id,vaultFileFingerprint:async f=>'fp:'+f.name,prepareVaultUpload:async files=>({files}),cancelVaultThumbnailBackfills:()=>{},setUploadPanelDismissed:()=>{},setUploadPanelExpanded:()=>{},renderUploads:()=>{},pumpUploads:()=>{}};
 for(let i=0;i<total;i++)ctx.uploads.push({kind:'vault',generation:7,vaultId:folder.id,targetFolder:folder,targetKey:key,name:'document-'+i,size:12,fingerprint:'fp:document-'+i,status:'paused',offset:0});
 const files=Array.from({length:selected},(_,i)=>({name:'document-'+(i+2500),size:12,type:'text/plain'}));
 vm.createContext(ctx);vm.runInContext(slice(src,'function captureUploadIntent(','function armUploadInput(')+slice(src,'async function queueVaultUploads(','async function startVaultUploadJob('),ctx);
 global.gc?.();const heap=process.memoryUsage().heapUsed,cpu=process.cpuUsage(),started=performance.now();
 const added=await ctx.queueVaultUploads(files);const elapsed=performance.now()-started;
 assert.equal(added.length,5000);assert.equal(ctx.uploads.length,7500);assert.equal(new Set(ctx.uploads.map(x=>x.name)).size,7500);
 const digest=crypto.createHash('sha256').update(ctx.uploads.map(x=>x.name).join('\n')).digest('hex');
 return {label,round,ms:elapsed,cpu_us:process.cpuUsage(cpu).user,heap_delta_bytes:process.memoryUsage().heapUsed-heap,output_names_sha256:digest};
}
(async()=>{
 for(let round=1;round<=5;round++)for(const label of round%2?['before','after']:['after','before'])checks.push(await trial(label,round));
 assert.equal(new Set(checks.map(x=>x.output_names_sha256)).size,1);
 const median=a=>a.slice().sort((x,y)=>x-y)[Math.floor(a.length/2)];
 const medians=Object.fromEntries(['before','after'].map(k=>[k,median(checks.filter(x=>x.label===k).map(x=>x.ms))]));
 console.log(JSON.stringify({passed:true,method:'Actual queue function bodies; 5000 existing jobs, 5000 selections including 2500 matches and 2500 new files; deterministic stubbed fingerprints; no transfer or crypto timing',runtime:process.version,rounds:5,medians_ms:medians,speedup:medians.before/medians.after,rows:checks},null,2));
})().catch(e=>{console.error(e);process.exitCode=1});
