#!/usr/bin/env node
'use strict';
// Refuses a web change whose asset bytes changed while every URL that loads the asset kept
// its old ?v= token. Browsers and the service worker cache those URLs as immutable, so such a
// change would never reach users who already have the old file. Also requires a new shell
// cache name (VERSION in sw.js) whenever a precached shell asset changes, and that every
// versioned /assets/ URL names a file that exists.
//
//   node scripts/asset_version_guard.js --base origin/master        # check
//   node scripts/asset_version_guard.js --base origin/master --bump 20261211-r237-perf
//
// --bump rewrites literal /assets/NAME?v=TOKEN references and APP_VERSION for changed assets,
// then sets VERSION from the new token. References it cannot rewrite are reported by the check.
const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),{execFileSync}=require('node:child_process');
const repo=path.resolve(__dirname,'..'),webDir='web';
const args=process.argv.slice(2),opt=name=>{const i=args.indexOf(name);return i>=0?args[i+1]:undefined};
const base=opt('--base')||'origin/master',bump=opt('--bump');
const git=(...a)=>execFileSync('git',a,{cwd:repo,encoding:'utf8',maxBuffer:64<<20});
const TEXT=/\.(html|js|json|webmanifest)$/;
// Either the whole address, or a quoted name that is put behind /assets/ later (loadUIFeature).
const LITERAL=/(\/assets\/|['"`])([A-Za-z0-9][A-Za-z0-9._/-]*?\.[a-z0-9]+)\?v=([A-Za-z0-9._-]+)/g;

function snapshot(read,list){
  const refs=new Map(),add=(asset,token)=>{if(!refs.has(asset))refs.set(asset,new Set());refs.get(asset).add(token)};
  for(const file of list.filter(f=>TEXT.test(f)&&!f.includes('/vendor/')))
    for(const [,,asset,token] of (read(file)||'').matchAll(LITERAL))add(asset,token);
  const sw=read('sw.js')||'',end=sw.indexOf('const shellKey=');let state={version:'',shell:[],optional:[]};
  if(end>0)state=vm.runInNewContext(sw.slice(0,end)+`;({version:VERSION,shell:SHELL,optional:typeof OPTIONAL_UI==='undefined'?[]:OPTIONAL_UI})`,{},{timeout:1000});
  for(const url of [...state.shell,...state.optional]){const m=/^\/assets\/([^?]+)\?v=(.+)$/.exec(url);if(m)add(m[1],m[2])}
  return {refs,version:state.version,shellAssets:new Set(state.shell.map(u=>/^\/assets\/([^?]+)/.exec(u)?.[1]).filter(Boolean))};
}
const headRead=file=>{try{return fs.readFileSync(path.join(repo,webDir,file),'utf8')}catch{return null}};
const baseRead=file=>{try{return git('show',`${base}:${webDir}/${file}`)}catch{return null}};
const headList=()=>fs.readdirSync(path.join(repo,webDir),{recursive:true}).map(String);
const baseList=git('ls-tree','-r','--name-only',base,'--',webDir+'/').split('\n').filter(Boolean).map(f=>f.slice(webDir.length+1));
const changed=git('diff','--name-only',base,'--',webDir+'/').split('\n').filter(f=>f&&!/\.(gz|br)$/.test(f)&&f!==webDir+'/sw.js').map(f=>f.slice(webDir.length+1));

const before=snapshot(baseRead,baseList);
if(bump){
  if(!/^\d{8}-r\d+-[a-z0-9-]+$/.test(bump))throw Error('--bump token must look like 20261211-r237-topic');
  const targets=new Set(changed.filter(a=>before.refs.has(a)));
  for(const file of headList().filter(f=>TEXT.test(f)&&!f.includes('/vendor/'))){
    const full=path.join(repo,webDir,file),text=fs.readFileSync(full,'utf8');
    let next=text.replace(LITERAL,(all,lead,asset)=>targets.has(asset)?`${lead}${asset}?v=${bump}`:all);
    const [,date,rev,topic]=/^(\d{8})-r(\d+)-(.+)$/.exec(bump),shellBump=[...targets].some(a=>before.shellAssets.has(a));
    if(file==='sw.js'){
      if(targets.has('app-ui-r217.js'))next=next.replace(/const APP_VERSION='[^']+'/,`const APP_VERSION='${bump}'`);
      if(shellBump)next=next.replace(/const VERSION='[^']+'/,`const VERSION='shnas-shell-v${rev}-${topic}-${date}'`);
    }
    // The shell cache name and the page release move together (r205_shell_asset_test).
    if(file==='index.html'&&shellBump)next=next.replace(/<meta name="shnas-release" content="[^"]+">/,`<meta name="shnas-release" content="r${rev}-${topic}">`);
    if(next!==text){fs.writeFileSync(full,next);console.log('bumped '+webDir+'/'+file)}
  }
}
const after=snapshot(headRead,headList());
const problems=[];
for(const asset of changed){
  const now=after.refs.get(asset);if(!now)continue;
  const stale=[...now].filter(t=>before.refs.get(asset)?.has(t));
  if(stale.length)problems.push({asset,stale_tokens:stale});
}
// One file under two tokens: a page may load the copy that was cached before the change.
for(const [asset,tokens] of after.refs)if(tokens.size>1&&!problems.some(p=>p.asset===asset))problems.push({asset,stale_tokens:[...tokens]});
// cache.addAll fails the whole service worker install on one 404, and a dangling ?v= URL
// is a broken page either way, so every versioned reference must name a real file.
for(const asset of after.refs.keys())
  if(!fs.existsSync(path.join(repo,webDir,asset)))problems.push({asset,missing_file:true,tokens:[...after.refs.get(asset)]});
const shellChanged=changed.filter(a=>after.shellAssets.has(a));
if(shellChanged.length&&after.version===before.version)problems.push({asset:'sw.js VERSION',stale_tokens:[after.version],shell_assets:shellChanged});
console.log(JSON.stringify({base,changed_assets:changed.length,passed:!problems.length,problems},null,2));
if(problems.length){
  if(problems.some(p=>p.missing_file))console.error('A versioned /assets/ URL points at a file that does not exist: remove or fix the reference.');
  if(problems.some(p=>!p.missing_file))console.error('Changed web assets still use an old ?v= token. Run: node scripts/asset_version_guard.js --base '+base+' --bump <YYYYMMDD-rNNN-topic>');
  process.exit(1);
}
