'use strict';
const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),assert=require('node:assert/strict'),crypto=require('node:crypto');
const root=path.resolve(__dirname,'..'),ui=fs.readFileSync(path.join(root,'web/recovery-r205.js'),'utf8'),source=fs.readFileSync(path.join(root,'web/admin-forms-r296.js'),'utf8');
const {markup}=require('../web/recovery-r205.js');const checks=[];function test(name,fn){fn();checks.push({name,passed:true})}
function value(){return {v:1,evidence_source:'local-catalog',remote_checked:false,checked_at:1000,truncated:false,summary:{active:1,latest_tested:0,missing:0,unverified:1},schedules:[{id:'s',scope:'home',status:'attention',next_action:'run-isolated-restore-test',backup:{finished:990},restore_test:null,tested_snapshot_age_seconds:null}]}}
test('missing-response-is-not-healthy',()=>assert.match(markup(null),/unavailable/));
test('unknown-schema-is-not-healthy',()=>assert.match(markup({...value(),v:2}),/unavailable/));
test('remote-live-claim-is-rejected',()=>assert.match(markup({...value(),remote_checked:true}),/unavailable/));
test('missing-counts-do-not-become-zero',()=>assert.match(markup({...value(),summary:{}}),/unavailable/));
test('backup-only-rendered-without-invented-drill',()=>{const html=markup(value());assert.match(html,/No evidence/);assert.match(html,/not a live check/);assert.doesNotMatch(html,/Evidence current/)});
test('null-time-does-not-render-epoch',()=>assert.match(markup(value()),/<dt>Restore tested<\/dt><dd>—<\/dd>/));
test('html-in-catalog-identifiers-is-escaped',()=>{const v=value();v.schedules[0].id='<img onerror=alert(1)>';v.schedules[0].scope='<script>';v.schedules[0].restore_test={snapshot_id:'<svg onload=alert(2)>'};const html=markup(v);assert.doesNotMatch(html,/<img|<script|<svg/);assert.match(html,/&lt;img/)});
test('unknown-action-not-rendered-as-raw-text',()=>{const v=value();v.schedules[0].next_action='SUPER-SECRET';assert.doesNotMatch(markup(v),/SUPER-SECRET/)});
test('partial-results-are-labelled',()=>assert.match(markup({...value(),truncated:true}),/Partial report/));
test('oversized-response-is-rejected',()=>assert.match(markup({...value(),schedules:Array(501).fill({})}),/unavailable/));
test('korean-messaging-available',()=>assert.match(markup(value(),'ko'),/백업 성공과 실제 복원 검증은 다릅니다/));
test('numbers-must-be-safe-nonnegative-integers',()=>{const v=value();v.summary.active=-1;assert.match(markup(v),/unavailable/)});
const begin=source.indexOf('let recoveryLoadGeneration=0;'),end=source.indexOf('async function loadBackups(',begin);assert(begin>=0&&end>begin);const code=source.slice(begin,end);
function deferred(){let resolve,reject;const promise=new Promise((a,b)=>{resolve=a;reject=b});return {promise,resolve,reject}}
function fixture(){const body={innerHTML:'',attrs:{},setAttribute(k,v){this.attrs[k]=v},removeAttribute(k){delete this.attrs[k]}};let calls=0;const context={me:{id:'admin',role:'admin'},document:{documentElement:{lang:'en'}},$:selector=>selector==='#recoveryEvidenceBody'?body:{},ShNASRecovery:{markup},json:async()=>{calls++;return value()}};vm.createContext(context);vm.runInContext(code,context);return {context,body,calls:()=>calls,load:()=>vm.runInContext('loadRecoveryEvidence()',context)}}
(async()=>{
 let f=fixture(),d=deferred();f.context.json=()=>d.promise;let p=f.load();f.context.me=null;d.resolve(value());await p;test('logout-discards-late-evidence',()=>assert.equal(f.body.innerHTML,''));
 f=fixture();let a=deferred(),b=deferred(),n=0;f.context.json=()=>++n===1?a.promise:b.promise;let x=f.load(),y=f.load();const fresh=value();fresh.summary.active=7;b.resolve(fresh);await y;const expected=f.body.innerHTML;a.resolve(value());await x;test('old-refresh-cannot-overwrite-new-evidence',()=>assert.equal(f.body.innerHTML,expected));
 f=fixture();f.context.json=async()=>{throw Error('raw secret error')};await f.load();test('network-error-removes-healthy-display',()=>assert.match(f.body.innerHTML,/unavailable/));test('network-error-does-not-echo-raw-diagnostic',()=>assert.doesNotMatch(f.body.innerHTML,/raw secret/));
 f=fixture();f.context.me={role:'user'};await f.load();test('nonadmin-makes-no-evidence-request',()=>assert.equal(f.calls(),0));
 f=fixture();await f.load();test('completed-refresh-clears-busy-state',()=>assert.equal(f.body.attrs['aria-busy'],undefined));
 console.log(JSON.stringify({passed:true,count:checks.length,checks,app_sha256:crypto.createHash('sha256').update(source).digest('hex'),ui_sha256:crypto.createHash('sha256').update(ui).digest('hex')},null,2));
})().catch(e=>{console.error(e.stack);process.exitCode=1});
