'use strict';
const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict');
const source=fs.readFileSync(path.join(__dirname,'../web/sw.js'),'utf8');
async function main(){
 const events={},store=new Map(),fetches=[],putKeys=[];let online=true,status=200;
 const key=r=>typeof r==='string'?new URL(r,'https://fixture.test').href:r.url;
 const cache={addAll:async xs=>{for(const x of xs)store.set(key(x),new Response('shell'));},match:async r=>store.get(key(r))?.clone(),put:async(r,v)=>{putKeys.push(key(r));store.set(key(r),v.clone());}};
 const self={addEventListener:(n,f)=>(events[n]??=[]).push(f),skipWaiting:async()=>{},clients:{claim:async()=>{}}};
 const context=vm.createContext({self,location:{origin:'https://fixture.test'},caches:{open:async()=>cache,keys:async()=>[],delete:async()=>true,match:cache.match},fetch:async r=>{if(!online)throw Error('offline');fetches.push(key(r));return new Response('synthetic static module',{status});},URL,Request,Response,Headers,AbortController,TextEncoder,TextDecoder,console,setTimeout,clearTimeout});
 vm.runInContext(source,context);
 async function dispatch(request){let response=null,count=0;const wait=[];const event={request,respondWith:p=>{count++;response=p;},waitUntil:p=>wait.push(p)};for(const fn of events.fetch||[])fn(event);const value=await response;await Promise.all(wait);assert(count<=1,'Only one handler must own a fetch');return {count,value};}
 const gallery=source.match(/\/assets\/(gallery-r215\.js\?v=[\w-]+)/)[1],url='https://fixture.test/assets/'+gallery;
 let v=await dispatch(new Request(url));assert.equal(v.count,1);assert.equal(await v.value.text(),'synthetic static module');assert.equal(putKeys.length,1);assert.equal(fetches.length,1);
 online=false;v=await dispatch(new Request(url));assert.equal(await v.value.text(),'synthetic static module');assert.equal(fetches.length,1);online=true;
 for(const req of [new Request('https://fixture.test/api/v2/files/list'),new Request(url,{headers:{Authorization:'Bearer synthetic'}}),new Request('https://other.test/assets/'+gallery),new Request('https://fixture.test/assets/unapproved.js')])assert.equal((await dispatch(req)).count,0);
 status=503;const bad='https://fixture.test'+require('fs').readFileSync(require('path').join(__dirname,'../web/sw.js'),'utf8').match(/\/assets\/file-actions-r215\.js\?v=[^']+/)[0];v=await dispatch(new Request(bad));assert.equal(v.value.status,503);assert(!store.has(bad));status=200;
 for(const install of events.install){const work=[];install({waitUntil:p=>work.push(p)});await Promise.all(work);}
 assert(!store.has(bad),'Optional modules are not eager precache');assert.equal((await dispatch(new Request('https://fixture.test'+source.match(/\/assets\/shnas-mobile-r195\.js\?v=[^']+/)[0]))).count,1);
 console.log(JSON.stringify({passed:true,count:11,scope:'Actual worker functions, memory cache, no external network'}));
}
main().catch(e=>{console.error(e);process.exitCode=1;});
