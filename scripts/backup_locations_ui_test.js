#!/usr/bin/env node
'use strict';
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const {KINDS,errorText,payload,size,specFor}=require('../web/backup-locations-r239.js');
const spec=id=>KINDS.find(k=>k.id===id);
assert.deepEqual(KINDS.map(k=>k.id),['disk','smb','sftp','webdav','aws','s3','drive']);
for(const kind of KINDS){assert.ok(kind.title.length===2&&kind.hint.length===2,'every label exists in both languages');for(const f of kind.fields||[]){assert.equal(f.label.length,2);if(/password|secret/.test(f.name))assert.equal(f.type,'password',f.name+' must be masked');}}
assert.deepEqual(payload(spec('sftp'),{host:'nas',port:'2222',user:'me',password:'p',private_key:'',folder:'b',label:'N',name:'',extra:'x'}),{v:1,kind:'sftp',host:'nas',port:2222,user:'me',password:'p',folder:'b',label:'N'});
assert.equal(payload(spec('aws'),{bucket:'b'}).provider,'AWS');
assert.ok(errorText('backup-connection-field-required:bucket',true).includes('버킷 이름'));
assert.ok(errorText('backup-connection-credentials-rejected',false).includes('refused'));
for(const code of ['<img src=x>','backup-connection-field-invalid:<b>','constructor',undefined])assert.ok(!/[<>]|undefined|function/.test(errorText(code,true)),'unknown server text must not be shown');
assert.equal(size(1.5e12),'1.5 TB');assert.equal(size(null),'');
assert.equal(specFor({backend:'s3',fields:{provider:'AWS'}}),'aws');assert.equal(specFor({backend:'smb'}),'smb');
// Every code the server can send has a message a person can act on.
const rust=fs.readFileSync(path.join(__dirname,'../rust/src/backup_connections.rs'),'utf8').split('#[cfg(test)]')[0];
const generic=errorText('',true),internal=new Set(['backup-connection-failed','backup-connection-busy','backup-connection-kind-unsupported','backup-connection-not-found','backup-connection-host-key-tool-missing','backup-connection-field-invalid','backup-connection-field-required']);
for(const code of new Set(rust.match(/"backup-(?:connection|disk)-[a-z-]+/g).map(x=>x.slice(1))))if(!internal.has(code)&&code!=='backup-disks')assert.notEqual(errorText(code,true),generic,code+' needs a message');
console.log('backup locations UI: passed');
