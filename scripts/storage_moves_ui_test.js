#!/usr/bin/env node
'use strict';
const assert=require('node:assert/strict');
const {normalizeRequest,checkedPlan,checkedStatus,checkedReceipt,performAction,actions}=require('../web/storage-moves.js');
const moveId='01234567-89ab-cdef-0123-456789abcdef';
const input={v:1,scope:'home',operation:'copy',target_id:'prepared-target'};
function plan(){
 const now=Math.floor(Date.now()/1000);
 return {v:1,purpose:'native-storage',target:'ab'.repeat(32),prepared:{v:1,domain:'namespace-move',request:normalizeRequest(input),namespace:'home:admin',user_id:'admin',move_id:moveId,source_generation:0,source_relative:'homes/admin',target_relative:'private/data',policy_sha256:'cd'.repeat(32),phase:'planned',manifest_sha256:null,verification_mac:null,issued:now-1,expires:now+299,binding:{namespace:'home:admin',target_id:'prepared-target',generation:1,source:{path:'/srv/data/homes/admin',backend:'btrfs',dataset:null,native_id:'256:source-id',filesystem_id:'filesystem-id'},target:{path:'/srv/data/private/data',backend:'btrfs',dataset:null,native_id:'257:target-id',filesystem_id:'filesystem-id'},external_exports:'none',max_bytes:1073741824,max_entries:10000,retention_seconds:86400,deadline_seconds:3600}}};
}
function receipt(p){return {v:1,job_id:'queued-job',move_id:p.prepared.move_id,namespace:p.prepared.namespace,operation:p.prepared.request.operation,state:'queued',automatic_retry:false};}
let count=0;
function check(body){body();count++;}
async function rejects(body,predicate){await assert.rejects(body,predicate);count++;}
(async()=>{
 check(()=>assert.deepEqual(normalizeRequest(input),{...input,move_id:null}));
 check(()=>assert.throws(()=>normalizeRequest({...input,path:'/etc'})));
 check(()=>assert.throws(()=>normalizeRequest({...input,scope:'shared'})));
 check(()=>assert.throws(()=>normalizeRequest({...input,target_id:'../escape'})));
 check(()=>assert.throws(()=>normalizeRequest({...input,operation:'commit'})));
 check(()=>assert.throws(()=>normalizeRequest({...input,move_id:moveId})));
 const snapshot=checkedPlan(plan(),input,'admin');
 check(()=>assert.throws(()=>{snapshot.prepared.binding.target.path='/unreviewed';}));
 check(()=>assert.throws(()=>checkedPlan(plan(),input,'another-admin')));
 for(const mutate of [p=>p.prepared.namespace='home:another',p=>p.prepared.binding.target.filesystem_id='other-filesystem',p=>p.prepared.binding.target.path='/srv/other-data',p=>p.prepared.source_generation=Number.MAX_SAFE_INTEGER,p=>p.prepared.binding.max_bytes=2**54,p=>p.prepared.expires=Math.floor(Date.now()/1000)-1,p=>p.prepared.request.operation='cancel']){
  const changed=plan();mutate(changed);check(()=>assert.throws(()=>checkedPlan(changed,input,'admin')));
 }
 check(()=>assert.deepEqual(actions({phase:'verified',job_state:'running'}),[]));
 check(()=>assert.deepEqual(actions({phase:'verified',job_state:'failed'}),['quiesce','commit','cancel']));
 check(()=>assert.deepEqual(actions({phase:'committing',job_state:'failed'}),['activate']));
 check(()=>assert.deepEqual(actions({phase:'committed',job_state:'succeeded'}),[]));
 let calls=[],current=true,p=plan();
 const client={userId:'admin',stillCurrent:()=>current,prepare:async body=>{calls.push('prepare');assert.deepEqual(body,normalizeRequest(input));return p;},review:async reviewed=>{calls.push('review');assert.equal(reviewed.prepared.target_relative,'private/data');return true;},stepUp:async(purpose,target)=>{calls.push('step-up');assert.equal(purpose,'native-storage');assert.equal(target,p.target);return 'a'.repeat(48);},enqueue:async body=>{calls.push('enqueue');assert.equal(body.prepared.move_id,moveId);return receipt(p);},lookup:async hash=>{calls.push('lookup');assert.equal(hash,p.target);return receipt(p);}};
 await performAction(client,input);check(()=>assert.deepEqual(calls,['prepare','review','step-up','enqueue']));
 calls=[];await rejects(performAction({...client,review:async()=>false},input),error=>error.name==='AbortError');check(()=>assert.deepEqual(calls,['prepare']));
 calls=[];await rejects(performAction({...client,review:async()=>{current=false;return true;}},input),error=>error.code==='namespace-move-session-changed');check(()=>assert(!calls.includes('step-up')));current=true;
 calls=[];await rejects(performAction({...client,stepUp:async()=>{current=false;return 'a'.repeat(48);}},input),error=>error.code==='namespace-move-session-changed');check(()=>assert(!calls.includes('enqueue')));current=true;
 calls=[];await rejects(performAction({...client,enqueue:async()=>{current=false;return receipt(p);}},input),error=>error.code==='namespace-move-session-changed');current=true;
 let posts=0;calls=[];
 const disconnected={...client,enqueue:async()=>{posts++;const error=new Error('lost-ack');error.networkFailure=true;throw error;}};
 await performAction(disconnected,input);check(()=>{assert.equal(posts,1);assert.equal(calls.filter(call=>call==='lookup').length,1);});
 await rejects(performAction({...disconnected,lookup:async()=>{throw Error('offline');}},input),error=>error.code==='namespace-move-submission-status-unknown');check(()=>assert.equal(posts,2,'one POST per explicit action; never automatic replay'));
 calls=[];await rejects(performAction({...client,enqueue:async()=>{const error=new Error('denied');error.status=403;throw error;}},input),error=>error.status===403);check(()=>assert(!calls.includes('lookup')));
 check(()=>assert.throws(()=>checkedReceipt({...receipt(p),namespace:'home:another'},p)));
 check(()=>assert.throws(()=>checkedReceipt({...receipt(p),automatic_retry:true},p)));
 const status={v:1,namespace:'home:admin',targets:[],moves:[],location:null,source_automatic_deletion:false};
 check(()=>assert.equal(checkedStatus(status,'home','admin'),status));
 check(()=>assert.throws(()=>checkedStatus(status,'home','different-user')));
 check(()=>assert.throws(()=>checkedStatus({...status,source_automatic_deletion:true},'home','admin')));
 const commitInput={v:1,scope:'home',operation:'commit',move_id:moveId};const commit=plan();commit.prepared.request=normalizeRequest(commitInput);commit.prepared.phase='verified';
 check(()=>assert.throws(()=>checkedPlan(commit,commitInput,'admin'),'a verified label without authenticated content evidence is insufficient'));
 commit.prepared.manifest_sha256='ef'.repeat(32);commit.prepared.verification_mac='12'.repeat(32);check(()=>assert.equal(checkedPlan(commit,commitInput,'admin').prepared.phase,'verified'));
 console.log(`storage moves UI: ${count} checks passed (DTO, action binding, expiry, scope/session changes, recovery and lost acknowledgement; browser DOM not exercised)`);
})().catch(error=>{console.error(error);process.exitCode=1;});
