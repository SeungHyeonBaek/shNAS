// The Android shell renders server-served web code, so a web-only release must be
// able to invalidate the WebView cache on its own. This checks the reporting half:
// the page detects the shell, reads the live bundle stamp off the stylesheet, and
// hands exactly that stamp to the bridge -- and stays silent when there is no shell
// or no bridge method, so an older APK cannot be broken by a newer page.
const fs=require('fs');
const path=require('path');
const {JSDOM}=(()=>{try{return require('jsdom')}catch{return {}}})();

const WEB=path.resolve(__dirname,'..','web');
let failures=0,checks=0;
function check(name,pass,detail){
 checks++;
 if(pass)return;
 failures++;
 console.log('FAIL '+name+(detail===undefined?'':' :: '+JSON.stringify(detail)));
}
const source=fs.readFileSync(path.join(WEB,'shnas-polish.js'),'utf8');

// The reporting block is self-contained, so it can be exercised without booting the
// whole polish module (which expects a full document and media queries).
const START="  if (window.ShNASAndroid && typeof window.ShNASAndroid.reportAssetVersion === 'function') {";
const at=source.indexOf(START);
check('report-block-present',at>=0);
if(at<0){console.log('POLISH_BRIDGE_FAIL '+(checks-failures)+'/'+checks+' checks');process.exit(1)}
let i=source.indexOf('{',at+START.length-1),depth=0,end=-1;
i=at+START.length-1;
for(;i<source.length;i++){const c=source[i];if(c==='{')depth++;else if(c==='}'){depth--;if(!depth){end=i+1;break}}}
const block=source.slice(at,end);
check('block-reads-app-css-stamp',/assets\/app\.css\?v=/.test(block),block.slice(0,80));
check('block-guards-bridge-method',/typeof window\.ShNASAndroid\.reportAssetVersion === 'function'/.test(block));
check('block-catches-bridge-throw',/catch/.test(block));

function run(spec){
 const calls=[];
 const doc={
  querySelector(sel){
   if(!spec.href)return null;
   if(!sel.includes('app.css'))return null;
   return {getAttribute:()=>spec.href};
  }
 };
 const win={ShNASAndroid:spec.bridge===undefined?undefined:spec.bridge};
 const fn=new Function('window','document',block);
 let threw=null;
 try{fn(win,doc)}catch(error){threw=String(error&&error.message||error)}
 return {calls:spec.bridge&&spec.bridge.__calls||[],threw};
}
function bridge(behaviour){
 const calls=[];
 const api={__calls:calls};
 if(behaviour!=='absent')api.reportAssetVersion=value=>{calls.push(value);if(behaviour==='throws')throw new Error('bridge-refused')};
 return api;
}

// A shell with the bridge gets exactly the live stamp.
let b=bridge('ok');
let out=run({href:'/assets/app.css?v=20260830-r160-vault-stream-rampup',bridge:b});
check('reports-live-stamp',b.__calls.length===1&&b.__calls[0]==='20260830-r160-vault-stream-rampup',b.__calls);
check('reporting-does-not-throw',out.threw===null,out.threw);

// Extra query parameters must not leak into the stamp.
b=bridge('ok');
run({href:'/assets/app.css?v=20260830-r160-vault-stream-rampup&x=1',bridge:b});
check('stamp-excludes-extra-params',b.__calls[0]==='20260830-r160-vault-stream-rampup',b.__calls);

// No shell: nothing is reported and nothing throws.
b=bridge('ok');
out=run({href:'/assets/app.css?v=abc',bridge:undefined});
check('web-only-stays-silent',b.__calls.length===0,b.__calls);
check('web-only-does-not-throw',out.threw===null,out.threw);

// An older shell without the method must not be called.
b=bridge('absent');
out=run({href:'/assets/app.css?v=abc',bridge:b});
check('older-shell-not-called',b.__calls.length===0,b.__calls);
check('older-shell-does-not-throw',out.threw===null,out.threw);

// A bridge that refuses must not break page start-up.
b=bridge('throws');
out=run({href:'/assets/app.css?v=abc',bridge:b});
check('bridge-throw-is-contained',out.threw===null,out.threw);

// An unversioned stylesheet has no stamp to report.
b=bridge('ok');
run({href:'/assets/app.css',bridge:b});
check('unversioned-sheet-reports-nothing',b.__calls.length===0,b.__calls);

// Missing stylesheet must not throw.
b=bridge('ok');
out=run({href:'',bridge:b});
check('missing-sheet-does-not-throw',out.threw===null,out.threw);
check('missing-sheet-reports-nothing',b.__calls.length===0,b.__calls);

// The shell side must actually consume it: verify the Java hooks exist and that the
// purge is gated on a change, not fired on every page load.
const java=fs.readFileSync(path.resolve(__dirname,'..','android','app','src','main','java','cloud','shnas','android','ShellActivity.java'),'utf8');
check('java-bridge-method-exists',/@JavascriptInterface public void reportAssetVersion\(String assetVersion\)/.test(java));
check('java-bridge-requires-trusted-page',/reportAssetVersion\(String assetVersion\) \{\s*\n\s*if \(!trustedPage\) return;/.test(java));
check('java-purge-compares-stored-version',/if \(value\.equals\(prefs\.getString\("web-asset-version", ""\)\)\) return;/.test(java));
check('java-first-observation-does-not-reload',/boolean firstObservation[\s\S]{0,200}if \(firstObservation\) return;/.test(java));
check('java-purge-clears-cache',/if \(firstObservation\) return;\s*\n\s*web\.clearCache\(true\);/.test(java));
check('java-bounds-untrusted-length',/value\.length\(\) > 120/.test(java));
check('java-versioncode-purge-still-present',/private boolean refreshWebCacheAfterUpgrade\(\)/.test(java));

console.log((failures?'POLISH_BRIDGE_FAIL ':'POLISH_BRIDGE_OK ')+(checks-failures)+'/'+checks+' checks');
process.exit(failures?1:0);

