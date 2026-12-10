#!/usr/bin/env node
'use strict';
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const {warningText}=require('../web/operations-r203.js');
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
