#!/usr/bin/env node
'use strict';
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const {warningText,backupAlert}=require('../web/operations-r203.js');
let checks=0;
function check(condition,message){assert.ok(condition,message);checks++;}
check(warningText(null)==='','missing response must not invent warnings');
check(warningText({v:2,warnings:['backup-failed']})==='','unrecognized response version must fail closed');
check(warningText({v:1,warnings:[]})==='','a ready appliance has no warning');
check(warningText({v:1,warnings:['<img src=x onerror=alert(1)>']})==='','server-provided arbitrary text must not enter the banner');
const one=warningText({v:1,warnings:['backup-failed']});
check(one.includes('예약 백업'),'a failed backup must be visible');
check(warningText({v:1,warnings:['backup-failed','backup-failed']})===one,'duplicate warnings must be collapsed');
check(warningText({v:1,warnings:['backup-recovery-point-stale','operator-notifications-unconfigured']}).includes('복구 지점'),'stale recovery points must be visible');
check(!/[가-힣]/.test(warningText({v:1,warnings:['backup-failed','jobs-not-progressing','disk-space-low'],stale_job_kinds:{'media.index':2}},false)),'the English page must not show Korean warnings');
const day=86400,now=200*day,backups=extra=>({v:1,warnings:['backup-failed'],backups:{active:8,failed:8,last_success:now-102*day,last_error:'backup-target-authentication-required',...extra}});
const alert=backupAlert(backups(),now,true);
check(alert&&alert.title.includes('102일')&&alert.text.includes('다시 연결'),'a long backup outage must state its length and the fix');
check(backupAlert(backups(),now,false).title.includes('102 days'),'the alert must follow the interface language');
check(backupAlert(backups({last_success:now-day}),now,true)===null,'one failed night after a recent success stays in the admin page');
check(backupAlert(backups({last_success:null}),now,true).title.includes('한 번도'),'a schedule that never succeeded must be visible');
check(backupAlert(backups({failed:0}),now,true)===null&&backupAlert(backups({active:0}),now,true)===null&&backupAlert(null,now,true)===null,'healthy or absent backups must not alarm');
check(!JSON.stringify(backupAlert(backups({last_error:'<img src=x>'}),now,true)).includes('<img'),'server-provided text must not enter the alert');
const root=path.resolve(__dirname,'..');
const index=fs.readFileSync(path.join(root,'web/index.html'),'utf8');
const sw=fs.readFileSync(path.join(root,'web/sw.js'),'utf8');
for(const name of ['operations-r203.js','shnas.css']){
 const url=new RegExp('/assets/'+name.replace('.','\\.')+'\\?v=[^"\']+').exec(index)?.[0];
 check(url,'HTML must load '+name);
 check(url&&sw.includes(url),'service worker must cache the identical URL for '+name);
}
check(/\.ops-warning\b/.test(fs.readFileSync(path.join(root,'web/shnas.css'),'utf8')),'the operations banner must be styled by the design system');
const pageRevision=/<meta name="shnas-release" content="r(\d+)-/.exec(index);
const cacheRevision=/const VERSION='shnas-shell-v(\d+)-[a-z0-9-]+-\d{8}'/.exec(sw);
check(pageRevision&&cacheRevision&&Number(pageRevision[1])===Number(cacheRevision[1]),'shell cache must track the current page release');
console.log(`r203 operations UI: ${checks} checks passed`);
