#!/usr/bin/env node
'use strict';
const assert=require('node:assert/strict');
const {normalizeRequest,checkedPlan,performAction,featureState}=require('../web/storage-native.js');
const input={v:1,scope:'shared',operation:'snapshot',label:'Review me'};
function plan(){return {v:1,purpose:'native-storage',target:'ab'.repeat(32),prepared:{v:1,user_id:'admin',request:normalizeRequest(input),resource_id:'01234567-89ab-cdef-0123-456789abcdef',namespace:'shared',issued:Math.floor(Date.now()/1000)-10,expires:Math.floor(Date.now()/1000)+290,generation:1,policy_sha256:'cd'.repeat(32),identity:{backend:'zfs',path:'/srv/fixture/shared',device:'18446744073709551615',inode:'256',mount:{mount_id:'18446744073709551615'},dataset:'pool/shared',native_id:'18446744073709551615',filesystem_id:'18446744073709551614'}}};}
function queued(p){return {v:1,job_id:'fixture-job',resource_id:p.prepared.resource_id,namespace:'shared',operation:'snapshot',state:'queued'};}
(async()=>{
 let calls=[],current=true,p=plan();
 let client={userId:'admin',stillCurrent:()=>current,prepare:async()=>{calls.push('prepare');return p;},review:async value=>{calls.push('review');assert.equal(value.prepared.request.label,input.label);return true;},stepUp:async(purpose,target)=>{calls.push('step-up');assert.equal(purpose,'native-storage');assert.equal(target,p.target);return 'a'.repeat(48);},enqueue:async body=>{calls.push('enqueue');assert.equal(body.prepared.resource_id,p.prepared.resource_id);assert.equal(body.step_up_token,'a'.repeat(48));return queued(p);},lookup:async target=>{calls.push('lookup');assert.equal(target,p.target);return queued(p);}};
 await performAction(client,input);assert.deepEqual(calls,['prepare','review','step-up','enqueue']);
 calls=[];await assert.rejects(performAction({...client,review:async()=>false},input),error=>error.name==='AbortError');assert.deepEqual(calls,['prepare']);
 calls=[];await assert.rejects(performAction({...client,stepUp:async()=>{current=false;return 'a'.repeat(48);}},input),error=>error.code==='storage-session-changed');assert(!calls.includes('enqueue'));current=true;
 calls=[];await assert.rejects(performAction({...client,enqueue:async()=>{current=false;return queued(p);}},input),error=>error.code==='storage-session-changed');current=true;
 calls=[];let posts=0;const committedButDisconnected={...client,enqueue:async()=>{posts++;const failure=new Error('connection closed after commit');failure.networkFailure=true;throw failure;}};
 const result=await performAction(committedButDisconnected,input);assert.equal(result.job_id,'fixture-job');assert.equal(posts,1);assert.equal(calls.filter(value=>value==='lookup').length,1);
 calls=[];await assert.rejects(performAction({...committedButDisconnected,lookup:async()=>{throw new Error('offline');}},input),error=>error.code==='storage-submission-status-unknown');assert.equal(posts,2,'each user action makes exactly one POST, without automatic replay');
 const changed=plan();changed.prepared.request.label='Changed by response';assert.throws(()=>checkedPlan(changed,input,'admin'),error=>error.code==='storage-review-mismatch');
 const wrongOwner=plan();wrongOwner.prepared.user_id='other-admin';assert.throws(()=>checkedPlan(wrongOwner,input,'admin'));
 const expired=plan();expired.prepared.expires=Math.floor(Date.now()/1000)-1;assert.throws(()=>checkedPlan(expired,input,'admin'));
 const rounded=plan();rounded.prepared.identity.device=Number('18446744073709551615');assert.throws(()=>checkedPlan(rounded,input,'admin'),'identity numbers must not be rounded by JSON');
 const overflow=plan();overflow.prepared.identity.device='18446744073709551616';assert.throws(()=>checkedPlan(overflow,input,'admin'));
 assert.throws(()=>normalizeRequest({...input,label:0}));assert.throws(()=>normalizeRequest({...input,label:null}));
 assert.throws(()=>normalizeRequest({...input,operation:'receive'}));assert.throws(()=>normalizeRequest({...input,path:'/unreviewed/path'}));
 const frozen=checkedPlan(plan(),input,'admin');assert.throws(()=>{frozen.prepared.request.label='mutated after review';});assert.equal(frozen.prepared.identity.native_id,'18446744073709551615','native identity values stay exact strings');
 assert.equal(featureState({potential:true,implemented:true,configured:true,active:true,verified:false,available:true},true),'active-unverified','an available flag alone cannot display verified');
 assert.equal(featureState({potential:true,implemented:true,configured:true,active:true,verified:true,available:true},false),'unconfigured','a stale host observation disables readiness');
 assert.equal(featureState({potential:true,implemented:false,configured:true,active:true,verified:true,available:true},true),'unimplemented');
 assert.equal(featureState(null,true),'unknown');
 console.log('storage native UI: action binding, cancellation, session changes, lost acknowledgement recovery, and capability tests passed');
})().catch(error=>{console.error(error);process.exitCode=1;});
