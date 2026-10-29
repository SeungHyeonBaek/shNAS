#!/usr/bin/env node
'use strict';
const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),crypto=require('node:crypto');
const root=path.resolve(process.argv[2]||path.join(__dirname,'../web'));
const sw=fs.readFileSync(path.join(root,'sw.js'),'utf8'),html=fs.readFileSync(path.join(root,'index.html'),'utf8');
const end=sw.indexOf('const shellKey=');if(end<0)throw Error('worker declarations missing');
const state=vm.runInNewContext(sw.slice(0,end)+';({version:VERSION,app:APP_VERSION,shell:SHELL})',{}, {timeout:1000});
const checks=[];function check(name,passed,detail){checks.push({name,passed:!!passed,detail})}
const cacheRevision=/^shnas-shell-v(\d+)-[a-z0-9-]+-\d{8}$/.exec(state.version);
const pageRevision=/<meta name="shnas-release" content="r(\d+)-/.exec(html);
const appRevision=/^\d{8}-r(\d+)-/.exec(state.app);
check('shell-cache-matches-page-release',cacheRevision&&pageRevision&&Number(cacheRevision[1])===Number(pageRevision[1]));
const entries=[...html.matchAll(/<script[^>]+src="(\/assets\/app(?:-(?:media|ui)-r\d+)?\.js)\?v=([^"\s]+)"/g)];
const entry=entries[0]?.[1]?.slice('/assets/'.length)||'app.js';
check('app-url-version-matches-worker',entries.length===1&&entries[0][2]===state.app);
check('app-revision-supported-by-shell',appRevision&&cacheRevision&&Number(appRevision[1])>=205&&Number(appRevision[1])<=Number(cacheRevision[1]));
check('no-duplicate-shell-urls',new Set(state.shell).size===state.shell.length);
const startup=[...html.matchAll(/(?:src|href)="(\/assets\/[^"\s]+)"/g)].map(m=>m[1]).filter(url=>/\.(js|css)(\?|$)/.test(url));
for(const url of startup)check('startup-asset-precached:'+url,state.shell.includes(url));
for(const url of state.shell){
 let valid=false;try{const u=new URL(url,'https://fixture.invalid');const pathname=decodeURIComponent(u.pathname);if(['/','/office','/text','/hwp'].includes(pathname)){valid=true}else if(u.origin==='https://fixture.invalid'&&pathname.startsWith('/assets/')){const relative=pathname.slice(8),parts=relative.split('/');const target=path.join(root,relative);valid=parts.every(x=>x&&!x.startsWith('.'))&&fs.existsSync(target)&&fs.lstatSync(target).isFile()&&!fs.lstatSync(target).isSymbolicLink()}}catch{}
 check('shell-source-exists:'+url,valid);
}
const digest=name=>crypto.createHash('sha256').update(fs.readFileSync(path.join(root,name))).digest('hex');
const result={passed:checks.every(x=>x.passed),count:checks.length,checks,versions:{shell:state.version,app:state.app},source_sha256:{app:digest(entry),worker:digest('sw.js'),html:digest('index.html')}};
console.log(JSON.stringify(result,null,2));process.exitCode=result.passed?0:1;
