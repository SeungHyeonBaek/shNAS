#!/usr/bin/env node
// What the App Center says about the features of shNAS, without a server.
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const {PARTS,ERRORS,trouble,phase,errorPair,amount,added}=require('../web/components-r293.js');
const listed=JSON.parse(fs.readFileSync(path.join(__dirname,'../rust/src/components.json'),'utf8'));
assert.deepEqual(Object.keys(PARTS).sort(),listed.map(part=>part.name).sort(),'every feature has a text');
for(const part of Object.values(PARTS))for(const pair of [part.name,part.about])assert.equal(pair.filter(Boolean).length,2);

const parts=listed.map(part=>({needs:[],...part,installed:false}));
assert.deepEqual(added(parts,'office').map(part=>part.name),['antivirus','office']);
assert.deepEqual(added(parts.map(part=>({...part,installed:part.name==='antivirus'})),'office').map(part=>part.name),['office']);
assert.deepEqual([5,340,1000,1850,5400].map(amount),['5MB','340MB','1GB','1.9GB','5.4GB']);

assert.equal(phase({waiting:false,status:null}),'idle');
assert.equal(phase({waiting:true,status:{state:'idle'}}),'waiting');
assert.equal(phase({waiting:false,status:{state:'preparing'}}),'preparing');
assert.equal(phase({waiting:true,status:{state:'switching'}}),'switching');

// A failure is over once the feature is there, for example by the command line.
const view=(there,status)=>({parts:[{name:'pdf',installed:there}],status}),failed={name:'pdf',installed:true,error:{code:'no-space'}};
assert.equal(trouble(view(false,failed)).code,'no-space');
assert.equal(trouble(view(true,failed)),null);
assert.equal(trouble(view(true,{name:'pdf',installed:false,error:{code:'needed'}})).code,'needed');
assert.equal(trouble(view(false,null)),null);

// Every reason the host's program gives has a sentence of its own.
const given=[...fs.readFileSync(path.join(__dirname,'components.py'),'utf8').matchAll(/Failed\([^\n]*'([a-z-]+)'\)/g)].map(match=>match[1]);
assert.ok(given.length>=5,given);
for(const code of [...given,'interrupted'])assert.ok(Object.hasOwn(ERRORS,code),code);
assert.equal(errorPair('constructor'),ERRORS.failed);
console.log('components ui: ok');
