#!/usr/bin/env node
'use strict';
// Execute the actual small download boundary in a disposable DOM. No API,
// credentials, browser session or network request is used by these fixtures.
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const vm=require('node:vm');
const source=fs.readFileSync(path.join(__dirname,'../web/app.js'),'utf8');
const names=['exactDto','routeUrl','fileDownloadUrl','startFileDownload'];
const code=names.map(name=>{
 const line=source.split('\n').find(line=>line.startsWith(`function ${name}(`)||line.startsWith(`async function ${name}(`));
 assert.ok(line,`actual ${name} implementation must be present`);return line;
}).join('\n');
let checks=0;
function fixture(){
 const calls=[],clicks=[],links=[];
 const context={URL,URLSearchParams,DOMException,Date,location:{origin:'https://nas.invalid'},
  me:{id:'ordinary-user',guest:false},sessionGeneration:1,t:key=>key,
  post:async(...args)=>{calls.push(args);return {v:1,request_id:'fixture',url:'/d/d2.payload.signature',expires:Math.floor(Date.now()/1000)+60}},
  document:{createElement:()=>{const link={click(){clicks.push(this.href)},remove(){this.removed=true}};links.push(link);return link},body:{append:link=>{link.appended=true}}}};
 vm.createContext(context);vm.runInContext(code,context);return {context,calls,clicks,links};
}
async function check(name,run){await run();checks++;console.log(`ok ${checks} ${name}`)}
(async()=>{
 await check('ordinary account uses its authenticated file endpoint',async()=>{
  const f=fixture();const value=await f.context.fileDownloadUrl('team:photos','한글 & # ?/a.mp4');
  const url=new URL(value,f.context.location.origin);
  assert.equal(url.pathname,'/api/v2/files/download');assert.equal(url.searchParams.get('scope'),'team:photos');
  assert.equal(url.searchParams.get('path'),'한글 & # ?/a.mp4');assert.equal(f.calls.length,0);
 });
 await check('guest uses a current version-bound bearer ticket',async()=>{
  const f=fixture();f.context.me={id:'guest',guest:true};
  assert.equal(await f.context.fileDownloadUrl('shared','a.txt'),'/d/d2.payload.signature');
  assert.equal(f.calls.length,1);assert.equal(f.calls[0][0],'/api/v2/files/download-ticket');
 });
 await check('unsafe, obsolete and modified ticket URLs are rejected',async()=>{
  for(const url of ['https://other.invalid/d/d2.a.b','//other.invalid/d/d2.a.b','/d/d1.a.b','/d/d2.a.b?extra=1','/d/d2.a.b#fragment','/api/v2/files/download']){
   const f=fixture();f.context.me={id:'guest',guest:true};
   f.context.post=async()=>({v:1,request_id:'fixture',url,expires:Math.floor(Date.now()/1000)+60});
   await assert.rejects(f.context.fileDownloadUrl('shared','a.txt'));
  }
 });
 await check('expired and unknown ticket DTO fields are rejected',async()=>{
  for(const extra of [{expires:Math.floor(Date.now()/1000)-1},{unexpected:true},{expires:'123'},{request_id:''}]){
   const f=fixture();f.context.me={id:'guest',guest:true};
   f.context.post=async()=>({v:1,request_id:'fixture',url:'/d/d2.a.b',expires:Math.floor(Date.now()/1000)+60,...extra});
   await assert.rejects(f.context.fileDownloadUrl('shared','a.txt'));
  }
 });
 await check('logout or account switch while issuing a ticket does not start a download',async()=>{
  for(const change of [f=>{f.context.me=null},f=>{f.context.me={id:'other',guest:true}},f=>{f.context.sessionGeneration++}]){
   const f=fixture();f.context.me={id:'guest',guest:true};let finish;
   f.context.post=()=>new Promise(resolve=>{finish=resolve});
   const pending=f.context.startFileDownload('shared','a.txt','a.txt');change(f);
   finish({v:1,request_id:'fixture',url:'/d/d2.a.b',expires:Math.floor(Date.now()/1000)+60});
   await assert.rejects(pending,{name:'AbortError'});assert.equal(f.clicks.length,0);assert.equal(f.links.length,0);
  }
 });
 await check('successful download uses and removes one anchor',async()=>{
  const f=fixture();await f.context.startFileDownload('home','file.txt','safe.txt');
  assert.equal(f.clicks.length,1);assert.equal(f.links[0].download,'safe.txt');
  assert.equal(f.links[0].rel,'noopener');assert.equal(f.links[0].appended,true);assert.equal(f.links[0].removed,true);
 });
 console.log(`r210 download UI: ${checks} checks passed`);
})().catch(error=>{console.error(error);process.exitCode=1});
