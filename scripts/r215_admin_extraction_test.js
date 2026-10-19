"use strict";
const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict'),acorn=require('acorn');
const root=path.resolve(__dirname,'..'),source=fs.readFileSync(path.join(root,'web/admin-panels-r215.js'),'utf8'),manifest=JSON.parse(fs.readFileSync(path.join(root,'scripts/fixtures/r215_admin_extraction.json'),'utf8'));
const ast=acorn.parse(source,{ecmaVersion:'latest'}),found=new Map();function visit(n){if(!n||typeof n!=='object')return;if(n.type==='FunctionDeclaration')found.set(n.id.name,source.slice(n.start,n.end));for(const [k,v]of Object.entries(n))if(k!=='start'&&k!=='end'){if(Array.isArray(v))v.forEach(visit);else visit(v);}}visit(ast);
for(const entry of manifest.functions){assert(found.has(entry.name),entry.name);const hash=crypto.createHash('sha256').update(found.get(entry.name)).digest('hex');assert.equal(hash,entry.sha256,entry.name+' implementation drift');}
assert.equal(found.size,manifest.functions.length);assert(source.includes('window.ShNASAdminPanels=Object.freeze('));console.log(JSON.stringify({passed:true,functions:found.size}));
