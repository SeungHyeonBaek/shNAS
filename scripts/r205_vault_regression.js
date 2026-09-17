'use strict';
const fs=require('fs'),vm=require('vm'),assert=require('assert'),crypto=require('crypto').webcrypto;
const source=fs.readFileSync(process.argv[2]||require('path').join(__dirname,'../web/sw.js'),'utf8');
const checks=[];const wait=()=>{let release;const promise=new Promise(r=>release=r);return {promise,release}};
async function fixture(){
 const events={},plain=new TextEncoder().encode('authenticated synthetic vault payload');
 const key=await crypto.subtle.generateKey({name:'AES-GCM',length:256},false,['encrypt','decrypt']);
 const nonce=new Uint8Array(12);crypto.getRandomValues(nonce);
 const session={id:'qa-item',key,chunkSize:plain.length,chunkCount:1,plaintextSize:plain.length,mime:'application/octet-stream'};
 const aad=new TextEncoder().encode('shNAS-vault-v1:part:qa-item:0:'+plain.length);
 const encrypted=new Uint8Array(await crypto.subtle.encrypt({name:'AES-GCM',iv:nonce,additionalData:aad},key,plain));
 const payload=new Uint8Array(12+encrypted.length);payload.set(nonce);payload.set(encrypted,12);
 const state={fetches:0,fetchGate:null,decryptGate:null,decryptStarted:false,deleted:[]};
 const context=vm.createContext({console,Map,Set,Uint8Array,TextEncoder,URL,Response,Request,ReadableStream,AbortController,setTimeout,clearTimeout,
  crypto:{subtle:{decrypt:async(...args)=>{state.decryptStarted=true;const value=await crypto.subtle.decrypt(...args);if(state.decryptGate)await state.decryptGate.promise;return value}}},
  self:{addEventListener:(kind,fn)=>events[kind]=fn,skipWaiting:async()=>{},clients:{claim:async()=>{}},location:{origin:'http://127.0.0.1'}},
  caches:{keys:async()=>['foreign-app-cache','shnas-shell-obsolete','shnas-shell-v205-quality'],delete:async key=>{state.deleted.push(key);return true}},
  fetch:async()=>{state.fetches++;if(state.fetchGate)await state.fetchGate.promise;return new Response(payload,{status:206})}
 });
 vm.runInContext(source+'\nglobalThis.qa={vaultStreams,vaultChunks,vaultChunk,vaultForget,vaultForgetAll,vaultSpanStream,vaultStreamResponse,SHELL,VERSION};',context);
 const qa=context.qa;qa.vaultStreams.set('qa-session',session);return {qa,session,state,plain,events};
}
async function check(name,body){try{await body();checks.push({name,passed:true})}catch(error){checks.push({name,passed:false,error:error.message});}}
(async()=>{
 await check('same-chunk-eight-readers-one-fetch-and-decrypt',async()=>{const {qa,session,state,plain}=await fixture();const values=await Promise.all(Array.from({length:8},()=>qa.vaultChunk('qa-session',session,0)));for(const value of values)assert.deepStrictEqual([...value],[...plain]);assert.equal(state.fetches,1)});
 await check('purge-during-fetch-cannot-repopulate-plaintext-cache',async()=>{const {qa,session,state}=await fixture();state.fetchGate=wait();const request=qa.vaultChunk('qa-session',session,0).then(()=>false,()=>true);qa.vaultForgetAll();state.fetchGate.release();assert.equal(await request,true);assert.equal(qa.vaultChunks.size,0)});
 await check('purge-during-decrypt-cannot-repopulate-plaintext-cache',async()=>{const {qa,session,state}=await fixture();state.decryptGate=wait();const request=qa.vaultChunk('qa-session',session,0).then(()=>false,()=>true);while(!state.decryptStarted)await new Promise(r=>setTimeout(r,1));qa.vaultForget('qa-session');state.decryptGate.release();assert.equal(await request,true);assert.equal(qa.vaultChunks.size,0)});
 await check('reopened-token-does-not-read-previous-cached-content',async()=>{const {qa,session,events}=await fixture();await qa.vaultChunk('qa-session',session,0);assert.equal(qa.vaultChunks.size,1);events.message({data:{type:'vault-stream-open',token:'qa-session',...session,key:session.key},source:{postMessage(){}}});assert.equal(qa.vaultChunks.size,0);await assert.rejects(qa.vaultChunk('qa-session',session,0))});
 await check('empty-vault-response-has-exact-zero-length',async()=>{const {qa,session}=await fixture();qa.vaultStreams.set('empty',{...session,plaintextSize:0});const response=await qa.vaultStreamResponse('empty',new Request('http://127.0.0.1/empty'));assert.equal(response.status,200);assert.equal(response.headers.get('content-length'),'0');assert.equal((await response.arrayBuffer()).byteLength,0)});
 await check('activation-does-not-delete-another-app-cache',async()=>{const {events,state}=await fixture();let done;events.activate({waitUntil:p=>done=p});await done;assert(!state.deleted.includes('foreign-app-cache'));assert(state.deleted.includes('shnas-shell-obsolete'))});
 const report={passed:checks.every(c=>c.passed),checks,count:checks.length};console.log(JSON.stringify(report,null,2));if(!report.passed)process.exitCode=1;
})().catch(e=>{console.error(e);process.exitCode=1});
