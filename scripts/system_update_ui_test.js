#!/usr/bin/env node
'use strict';
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const {phase,errorPair,ERRORS}=require('../web/system-update-r249.js');
const see=(status,more={})=>phase({supported:true,installed:true,waiting:false,status,...more});
assert.equal(phase({supported:false,installed:true,status:null}),'hidden');
assert.equal(phase({supported:true,installed:false,status:null}),'setup');
assert.equal(see(null),'unknown');
assert.equal(see({state:'idle',checked:1,count:0}),'current');
assert.equal(see({state:'idle',checked:1,count:2}),'available');
assert.equal(see({state:'idle',checked:1,count:2,error:{code:'offline'}}),'error');
assert.equal(see({state:'idle',checked:1,count:2},{waiting:true}),'waiting');
for(const state of ['building','switching'])assert.equal(see({state,checked:1},{waiting:true}),state);
// Every reason the host or the server can give has words a person can act on.
const read=file=>fs.readFileSync(path.join(__dirname,'..',file),'utf8');
const host=[...read('scripts/update.py').matchAll(/raise Failed\([^\n]*, '([a-z-]+)'\)/g)].map(m=>m[1]);
assert.ok(host.length>=8,'the scan must still find the reasons');
const server=[...read('rust/src/system_update.rs').matchAll(/"(update-[a-z-]+)"/g)].map(m=>m[1]);
for(const code of [...host.filter(code=>code!=='busy'),...server]){assert.ok(Object.hasOwn(ERRORS,code),code+' needs a message');assert.ok(errorPair(code).every(text=>text.length>5));}
for(const code of ['<img>','constructor',undefined])assert.equal(errorPair(code),ERRORS.failed);
console.log('system update UI: passed');
