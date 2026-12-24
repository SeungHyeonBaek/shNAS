#!/usr/bin/env node
'use strict';
// Every reason the server gives for the state of a disk has words in both languages.
const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'..'),read=name=>fs.readFileSync(path.join(root,name),'utf8');
const rust=read('rust/src/storage_health.rs').split('#[cfg(test)]')[0]+read('rust/src/control.rs');
const codes=new Set([...rust.matchAll(/"code":\s*"([a-z_-]+)",\s*"severity"/g)].map(found=>found[1]));
for(const found of read('rust/src/storage_health.rs').matchAll(/\("([a-z_]+)", "(?:critical|warning)"\)/g))codes.add(found[1]+'-increased');
assert(codes.size>20,'the reasons were not found in the source');
for(const language of ['ko','en']){
 const text=read(`web/strings-${language}-r276.js`);
 for(const code of codes)assert(text.includes(` 'smart.${code}':`),`${language}: no words for ${code}`);
}
console.log(`disk reasons: ${codes.size} codes have words in both languages`);
