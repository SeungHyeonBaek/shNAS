// A secure folder republishes its listing several times while it is being
// opened: the browser has to decrypt each encrypted name before it knows which
// items belong to the folder, so rows stream in over many frames. Every
// republish used to run the destructive render path -- new render token, the
// virtualizer reset, the thumbnail observer disconnected, the list emptied with
// replaceChildren -- so the rows a user was already reading were destroyed and
// rebuilt again and again (the flicker), and thumbnail scheduling restarted
// from nothing each pass, which is why pictures arrived late or, for rows whose
// observer entry never got a chance to fire, not at all.
//
// Two guarantees fix it and both are exercised here: rows that survive a
// republish are reused by path even when new items sort into the middle of the
// list, and one viewport observation session spans the whole scan instead of
// being rebuilt per publish. The functions come out of web/app.js and run for
// real, so this test cannot drift away from the shipped logic.
const fs=require('fs');
const path=require('path');

let failures=0,checks=0;
function check(name,pass,detail){
 checks++;
 if(pass)return;
 failures++;
 console.log('FAIL '+name+(detail===undefined?'':' :: '+JSON.stringify(detail)));
}

const source=fs.readFileSync(path.resolve(__dirname,'..','web','app.js'),'utf8');

// Pull the functions under test out of the bundle by brace matching. The
// parameter list is skipped first, otherwise a destructured default such as
// {...}={} would end the scan before the body even starts.
function extract(signature){
 const start=source.indexOf(signature);
 if(start<0)throw new Error('not found: '+signature);
 let paren=0,i=start;
 for(;i<source.length;i++){
  const ch=source[i];
  if(ch==='(')paren++;
  else if(ch===')'){paren--;if(!paren){i++;break}}
 }
 let depth=0,seen=false;
 for(;i<source.length;i++){
  const ch=source[i];
  if(ch==='{'){depth++;seen=true}
  else if(ch==='}'){depth--;if(seen&&depth===0)return source.slice(start,i+1)}
 }
 throw new Error('unterminated: '+signature);
}

const renderFilesSource=extract('function renderFiles(){');
const virtualWindowSource=extract('function secureFileVirtualWindow(');
const remountSource=extract('function remountVaultThumbnails(){');
const mountSource=extract('function mountVaultThumbnail(');
const shownSource=extract('function vaultThumbnailShown(');
const observeSource=extract('function observeVaultThumbnailJobs(');

// The shipped source must actually carry the guards, otherwise the harness
// below would only be testing its own stand-ins.
check('render-has-incremental-branch',/incremental=signature===renderedListSignature/.test(renderFilesSource),renderFilesSource.slice(0,160));
check('render-keeps-list-when-incremental',/if\(!incremental\)\{\$\('#fileList'\)/.test(renderFilesSource));
check('render-keeps-observer-when-incremental',/if\(incremental\)clearFileRenderObserver\(\);/.test(renderFilesSource));
check('window-reuses-rows-by-path',/const existing=new Map\(\)/.test(virtualWindowSource)&&/existing\.get\(row\.path\)/.test(virtualWindowSource));
check('window-builds-only-missing-rows',/const missing=wanted\.filter\(row=>!existing\.has\(row\.path\)\)/.test(virtualWindowSource));
check('remount-walks-slots-once',/for\(const host of \$\$\(/.test(remountSource));
check('remount-looks-up-cache-per-slot',/vaultThumbnailUrls\.get\(id\)/.test(remountSource));
check('mount-skips-identical-image',/vaultThumbnailShown\(host,url\)/.test(mountSource));
check('shown-handles-img-host',/host\.tagName==='IMG'/.test(shownSource));
check('shown-handles-slot-host',/firstElementChild/.test(shownSource));
check('mount-replaces-gallery-slot',/host\.replaceWith\(image\)/.test(mountSource));
check('observe-keeps-one-session',/let session=vaultThumbnailSession;/.test(observeSource));
check('observe-remounts-cached-when-missing',/if\(!vaultThumbnailShown\(host,cached\)\)mountVaultThumbnail/.test(observeSource));

// Minimal DOM so the extracted functions run unmodified.
class ClassList{
 constructor(){this.set=new Set()}
 add(...names){for(const name of names)this.set.add(name)}
 remove(...names){for(const name of names)this.set.delete(name)}
 contains(name){return this.set.has(name)}
 toggle(name,force){const on=force===undefined?!this.set.has(name):!!force;on?this.set.add(name):this.set.delete(name);return on}
}
class Node{
 constructor(tag){
  this.tagName=String(tag).toUpperCase();this.children=[];this.dataset={};
  this.style={};this.classList=new ClassList();this._text='';this.parent=null;
  this.src='';this.alt='';this.loading='';this.decoding='';this.id='';
  this.top=0;this.height=54;this.instance=Node.counter++;
 }
 get className(){return [...this.classList.set].join(' ')}
 set className(value){this.classList=new ClassList();for(const name of String(value).split(/\s+/))if(name)this.classList.add(name)}
 get firstElementChild(){return this.children[0]||null}
 append(...nodes){for(const node of nodes.flat()){if(!node)continue;if(node.fragment){const moved=node.children.slice();node.children=[];this.append(...moved);continue}node.parent=this;this.children.push(node)}}
 replaceChildren(...nodes){for(const child of this.children)child.parent=null;this.children=[];this.append(...nodes)}
 remove(){if(!this.parent)return;this.parent.children=this.parent.children.filter(child=>child!==this);this.parent=null}
 get textContent(){return this._text}
 set textContent(value){this._text=String(value)}
 descendants(){const out=[];for(const child of this.children){out.push(child);out.push(...child.descendants())}return out}
 matches(selector){
  const attr=selector.match(/^\[data-([a-z-]+)\]$/);
  if(attr)return this.dataset[attr[1].replace(/-([a-z])/g,(_,c)=>c.toUpperCase())]!==undefined;
  if(selector.startsWith('.'))return this.classList.contains(selector.slice(1));
  return this.tagName===selector.toUpperCase();
 }
 querySelectorAll(selector){
  const scoped=selector.startsWith(':scope>');
  const target=scoped?selector.slice(':scope>'.length):selector;
  const pool=scoped?this.children:this.descendants();
  const parts=target.split(',').map(part=>part.trim());
  return pool.filter(node=>parts.some(part=>node.matches(part)));
 }
 querySelector(selector){return this.querySelectorAll(selector)[0]||null}
 getBoundingClientRect(){return {top:this.top,bottom:this.top+this.height,left:0,right:0,width:0,height:this.height}}
 setAttribute(){}
}
Node.counter=0;

// The harness drives the real secureFileVirtualWindow, the real remount and
// mount helpers and the real observeVaultThumbnailJobs. Everything else is the
// smallest stand-in that lets them run.
function harness(){
 const host=new Node('div');host.id='fileList';host.height=10000;
 const state={
  host,rebuilds:0,thumbnailScheduleCalls:0,fetched:[],observed:new Set(),
  vaultThumbnailUrls:new Map(),vaultThumbnailObserver:null,vaultThumbnailObserverGeneration:0,
  vaultThumbnailSession:null,items:[],viewportBottom:400
 };
 const context={
  Node,state,
  window:{scrollY:0,innerHeight:400,addEventListener(){},removeEventListener(){},visualViewport:null},
  document:{
   addEventListener(){},removeEventListener(){},
   createElement:tag=>new Node(tag),
   createDocumentFragment(){const node=new Node('fragment');node.fragment=true;return node},
   documentElement:{scrollTop:0},
   querySelectorAll:selector=>state.host.querySelectorAll(selector),
   visibilityState:'visible'
  },
  Promise,Map,Set,Number,Math,Array,String,Object,JSON,console,
  setTimeout:()=>0,clearTimeout(){},
  requestAnimationFrame:fn=>{fn();return 0},
  URL:{createObjectURL:()=>'blob:x',revokeObjectURL(){}}
 };
 const prelude=[
  'let draggedVaultPaths=[];',
  'function vaultPlaybackBusy(){return false}',
  "const $=selector=>selector==='#fileList'?state.host:null;",
  'const $$=selector=>state.host.querySelectorAll(selector);',
  'let fileRenderToken=1,fileVirtualToken=0,fileRenderCount=0;',
  'let fileVirtualRange={start:-1,end:-1,total:-1},fileRenderRows=[];',
  'let fileVirtualScrollFrame=0,fileVirtualScrollHandler=null,fileVirtualVisibilityHandler=null;',
  'let vaultKey="k",sessionGeneration=1,vaultMeta={id:"v1",items:state.items};',
  'const vaultThumbnailUrls=state.vaultThumbnailUrls;',
  'let vaultThumbnailObserver=null,vaultThumbnailObserverGeneration=0,vaultThumbnailSession=null;',
  'const VAULT_THUMBNAIL_FETCH_PARALLEL=8,VAULT_THUMBNAIL_BACKFILL_PARALLEL=2;',
  'const IntersectionObserver=undefined;',
  'function vaultFolderId(){return "v1"}',
  'function secureFileVirtualMode(){return true}',
  'function secureFileRowHeight(){return 54}',
  'function clearFileRenderObserver(){}',
  'function armFileRenderSentinel(){}',
  'function bindFileRows(){}',
  'function syncSelectionUi(){}',
  'function loadThumbnails(){}',
  'function backfillVaultThumbnail(){return Promise.resolve(false)}',
  'function loadVaultThumbnail(item){state.fetched.push(item.id);vaultThumbnailUrls.set(item.id,"blob:"+item.id);mountVaultThumbnail(item.id,"blob:"+item.id);return Promise.resolve(true)}',
  'function vaultThumbnailHosts(id){return state.host.querySelectorAll("[data-vault-list-thumb]").filter(node=>node.dataset.vaultListThumb===id)}',
  // Row markup mirrors fileRowHtml: an article carrying data-path plus an empty
  // thumbnail placeholder that a decrypted picture is mounted into.
  'function buildRow(row){',
  ' state.rebuilds++;',
  ' const node=new Node("article");node.classList.add("file-row");',
  ' node.dataset.path=row.path;',
  ' const thumb=new Node("span");thumb.classList.add("type");',
  ' thumb.dataset.vaultListThumb=row.id;',
  ' node.append(thumb);return node;',
  '}',
  'const templateFor=rows=>{const fragment=document.createDocumentFragment();for(const row of rows)fragment.append(buildRow(row));return fragment};',
  'function loadVaultListThumbnails(){',
  ' state.thumbnailScheduleCalls++;',
  ' const jobs=state.items.filter(item=>item.thumbnail).map(item=>({item,meta:{name:item.path,type:"image/jpeg"}}));',
  ' observeVaultThumbnailJobs(jobs,{root:null,allowBackfill:false,activeKey:vaultKey,activeVaultId:"v1"});',
  '}'
 ].join('\n');
 // Both functions parse markup through a <template>. Swap only that for the
 // node builder above, leaving all layout and identity logic untouched.
 const templateCall=/const template=document\.createElement\('template'\);template\.innerHTML=(\w+)\.map\(fileRowHtml\)\.join\(''\);/g;
 let patched=0;
 const windowSource=virtualWindowSource
  .replace(templateCall,(_,rows)=>{patched++;return 'const template={content:templateFor('+rows+')};'});
 check('harness-patched-row-builders',patched===2,patched);
 const body=[prelude,shownSource,mountSource,remountSource,observeSource,windowSource,
  'return {',
  ' render:rows=>{state.items=rows;vaultMeta.items=rows;fileRenderRows=rows;secureFileVirtualWindow(fileRenderToken,false)},',
  ' republish:rows=>{state.items=rows;vaultMeta.items=rows;fileRenderRows=rows;secureFileVirtualWindow(fileRenderToken,true)},',
  ' bumpToken:()=>{fileRenderToken++},',
  ' rows:()=>state.host.querySelectorAll(":scope>.file-row"),',
  ' range:()=>fileVirtualRange,',
  ' sessionId:()=>vaultThumbnailSession&&vaultThumbnailSession.key,',
  ' generation:()=>vaultThumbnailObserverGeneration',
  '};'
 ].join('\n');
 const keys=Object.keys(context);
 const factory=new Function(...keys,body);
 return {api:factory(...keys.map(key=>context[key])),state};
}

// Rows arrive over several publishes while encrypted names are decrypted, and a
// newly discovered item sorts into the middle rather than the end.
const row=(name,thumbnail=true)=>({path:'/v/'+name,id:'id-'+name,thumbnail,directory:false});
const ids=nodes=>nodes.map(node=>node.instance);

{
 // First publish paints the window.
 const {api,state}=harness();
 api.render([row('a'),row('b'),row('c'),row('d')]);
 const first=api.rows();
 check('first-publish-paints-rows',first.length===4,first.length);
 const firstBuilds=state.rebuilds;
 check('first-publish-builds-each-row',firstBuilds===4,firstBuilds);
 const identity=ids(first);
 const session=api.sessionId(),generation=api.generation();

 // The scan republishes the same four rows. Nothing about the list changed, so
 // nothing on screen may be rebuilt -- this is the flicker.
 api.republish([row('a'),row('b'),row('c'),row('d')]);
 check('republish-rebuilds-nothing',state.rebuilds===firstBuilds,{before:firstBuilds,after:state.rebuilds});
 check('republish-keeps-row-identity',JSON.stringify(ids(api.rows()))===JSON.stringify(identity),{before:identity,after:ids(api.rows())});

 // Thumbnails were fetched once and stay mounted across the republish.
 check('thumbnails-fetched-once',state.fetched.length===4,state.fetched);
 const mounted=api.rows().map(node=>node.querySelector('.type').firstElementChild);
 check('thumbnails-survive-republish',mounted.every(img=>img&&img.tagName==='IMG'),mounted.map(img=>img&&img.tagName));
 const imageIdentity=ids(mounted);

 // The viewport observation session spans the whole scan instead of being torn
 // down and rebuilt on every publish.
 check('observer-session-persists',api.sessionId()===session&&api.generation()===generation,{session,now:api.sessionId(),generation,gen:api.generation()});

 // A freshly decrypted name sorts into the middle. Only that row is new.
 api.republish([row('a'),row('b'),row('bb'),row('c'),row('d')]);
 const grown=api.rows();
 check('insert-keeps-list-order',grown.map(node=>node.dataset.path).join(',')==='/v/a,/v/b,/v/bb,/v/c,/v/d',grown.map(node=>node.dataset.path));
 check('insert-builds-only-new-row',state.rebuilds===firstBuilds+1,{before:firstBuilds,after:state.rebuilds});
 check('insert-keeps-existing-identity',JSON.stringify(ids(grown.filter(node=>node.dataset.path!=='/v/bb')))===JSON.stringify(identity));
 check('insert-keeps-existing-images',JSON.stringify(ids(grown.filter(node=>node.dataset.path!=='/v/bb').map(node=>node.querySelector('.type').firstElementChild)))===JSON.stringify(imageIdentity));
 check('insert-fetches-only-new-thumbnail',state.fetched.length===5&&state.fetched[4]==='id-bb',state.fetched);
 check('insert-does-not-refetch',new Set(state.fetched).size===state.fetched.length,state.fetched);

 // Spacer geometry still has to track the growing list.
 const spacers=state.host.querySelectorAll(':scope>.file-virtual-spacer');
 check('spacers-preserved',spacers.length===2,spacers.length);
 check('spacer-heights-track-total',spacers[0].style.height==='0px'&&spacers[1].style.height==='0px',[spacers[0].style.height,spacers[1].style.height]);
 check('range-tracks-total',api.range().total===5&&api.range().end===5,api.range());
}

{
 // Negative control: a real list change -- a new render token, which is what a
 // navigation or a sort does -- must still rebuild from scratch. If reuse were
 // unconditional the list would show stale rows.
 const {api,state}=harness();
 api.render([row('a'),row('b'),row('c')]);
 const before=state.rebuilds,identity=ids(api.rows());
 api.bumpToken();
 api.render([row('a'),row('b'),row('c')]);
 check('token-change-rebuilds',state.rebuilds===before+3,{before,after:state.rebuilds});
 check('token-change-replaces-rows',ids(api.rows()).every(value=>!identity.includes(value)),{before:identity,after:ids(api.rows())});
}

{
 // Removing an item cannot leave its row behind.
 const {api,state}=harness();
 api.render([row('a'),row('b'),row('c')]);
 api.republish([row('a'),row('c')]);
 check('removal-drops-row',api.rows().map(node=>node.dataset.path).join(',')==='/v/a,/v/c',api.rows().map(node=>node.dataset.path));
 check('removal-rebuilds-nothing',state.rebuilds===3,state.rebuilds);
}

{
 // A republish that cannot reuse rows -- a new render token, so the list is
 // rebuilt from scratch -- must still show the pictures this session already
 // decrypted. Without the remount the rows come back blank and have to wait on
 // the viewport observer to fetch them all over again, which is the "thumbnails
 // take too long" half of the report.
 const {api,state}=harness();
 api.render([row('a'),row('b'),row('c')]);
 check('warm-cache-has-thumbnails',state.vaultThumbnailUrls.size===3,state.vaultThumbnailUrls.size);
 const fetchedBefore=state.fetched.length;
 api.bumpToken();
 api.render([row('a'),row('b'),row('c')]);
 const images=api.rows().map(node=>node.querySelector('.type').firstElementChild);
 check('rebuild-restores-cached-thumbnails',images.every(img=>img&&img.tagName==='IMG'),images.map(img=>img&&img.tagName));
 check('rebuild-restores-correct-src',images.map(img=>img&&img.src).join(',')==='blob:id-a,blob:id-b,blob:id-c',images.map(img=>img&&img.src));
 check('rebuild-does-not-refetch',state.fetched.length===fetchedBefore,{before:fetchedBefore,after:state.fetched.length});
}

console.log((failures?'VAULT_LIST_FAIL ':'VAULT_LIST_OK ')+(checks-failures)+'/'+checks+' checks');
process.exit(failures?1:0);
