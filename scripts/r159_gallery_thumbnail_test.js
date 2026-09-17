// The secure-folder gallery is virtualised: every scroll step rebuilds the cards
// in the window with replaceChildren, so a card node never survives. Two r158
// guards worked against that. The gallery had no remount call at all, and the
// observer treated "this id is already in vaultThumbnailUrls" as "nothing to
// do" -- true for a row that kept its node, false for a card that was just
// rebuilt. The freshly built cards therefore kept their "preparing" placeholder
// with no request pending to ever replace it.
//
// A card's placeholder is also a centred status box with padding, not an icon
// frame, so the picture replaces it rather than being nested inside it.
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
function extract(signature){
 const start=source.indexOf(signature);
 if(start<0)throw new Error('not found: '+signature);
 let paren=0,i=start;
 for(;i<source.length;i++){const ch=source[i];if(ch==='(')paren++;else if(ch===')'){paren--;if(!paren){i++;break}}}
 let depth=0,seen=false;
 for(;i<source.length;i++){const ch=source[i];if(ch==='{'){depth++;seen=true}else if(ch==='}'){depth--;if(seen&&depth===0)return source.slice(start,i+1)}}
 throw new Error('unterminated: '+signature);
}

const galleryWindowSource=extract('function renderVaultGalleryWindow(');
const mountSource=extract('function mountVaultThumbnail(');
const shownSource=extract('function vaultThumbnailShown(');
const remountSource=extract('function remountVaultThumbnails(){');
const hostsSource=extract('function vaultThumbnailHosts(');
const observeSource=extract('function observeVaultThumbnailJobs(');

check('gallery-remounts-after-rebuild',/remountVaultThumbnails\(\);/.test(galleryWindowSource));
check('gallery-still-rebuilds-window',/host\.replaceChildren\(track\)/.test(galleryWindowSource));
check('mount-replaces-status-placeholder',/host\.replaceWith\(image\)/.test(mountSource));
check('mount-keeps-gallery-id-on-image',/image\.dataset\.vaultGalleryThumb=id/.test(mountSource));
check('shown-treats-img-host-as-mounted',/host\.tagName==='IMG'/.test(shownSource));
check('gallery-failure-spares-mounted-image',/!job\.loaded&&hostNode\.tagName!=='IMG'/.test(galleryWindowSource));

// Minimal DOM. The card markup is parsed for real, because the placeholder's
// class is exactly what decides whether the picture replaces it or nests in it.
class ClassList{
 constructor(owner){this.owner=owner;this.set=new Set()}
 add(...n){for(const v of n)this.set.add(v)}
 remove(...n){for(const v of n)this.set.delete(v)}
 contains(v){return this.set.has(v)}
 toggle(v,f){const on=f===undefined?!this.set.has(v):!!f;on?this.set.add(v):this.set.delete(v);return on}
}
class Node{
 constructor(tag){
  this.tagName=String(tag).toUpperCase();this.children=[];this.dataset={};this.style={};
  this.classList=new ClassList(this);this._text='';this.parent=null;this.src='';this.alt='';
  this.loading='';this.decoding='';this.id='';this.onclick=null;this.instance=Node.counter++;
  this.clientWidth=1200;
 }
 get className(){return [...this.classList.set].join(' ')}
 set className(v){this.classList=new ClassList(this);for(const n of String(v).split(/\s+/))if(n)this.classList.add(n)}
 get firstElementChild(){return this.children[0]||null}
 get isConnected(){let n=this;while(n.parent)n=n.parent;return n.rootFlag===true}
 append(...nodes){for(const n of nodes.flat()){if(!n)continue;if(n.fragment){const m=n.children.slice();n.children=[];this.append(...m);continue}n.parent=this;this.children.push(n)}}
 replaceChildren(...nodes){for(const c of this.children)c.parent=null;this.children=[];this.append(...nodes)}
 replaceWith(node){
  if(!this.parent)return;
  const i=this.parent.children.indexOf(this);
  if(i<0)return;
  node.parent=this.parent;this.parent.children[i]=node;this.parent=null;
 }
 remove(){if(!this.parent)return;this.parent.children=this.parent.children.filter(c=>c!==this);this.parent=null}
 get textContent(){return this._text}
 set textContent(v){this._text=String(v)}
 descendants(){const out=[];for(const c of this.children){out.push(c);out.push(...c.descendants())}return out}
 matches(sel){
  const attr=sel.match(/^\[data-([a-z-]+)\]$/);
  if(attr)return this.dataset[attr[1].replace(/-([a-z])/g,(_,c)=>c.toUpperCase())]!==undefined;
  if(sel.startsWith('.'))return this.classList.contains(sel.slice(1));
  return this.tagName===sel.toUpperCase();
 }
 querySelectorAll(sel){
  const scoped=sel.startsWith(':scope>');
  const target=scoped?sel.slice(7):sel;
  const pool=scoped?this.children:this.descendants();
  const parts=target.split(',').map(p=>p.trim());
  return pool.filter(n=>parts.some(p=>n.matches(p)));
 }
 querySelector(sel){return this.querySelectorAll(sel)[0]||null}
 getBoundingClientRect(){return {top:0,bottom:600,left:0,right:1200,width:1200,height:600}}
 setAttribute(){}
}
Node.counter=0;

// Parse just enough of the card markup to keep the real class names and ids.
function parseCards(html){
 const out=[];
 for(const chunk of html.split('<button ').slice(1)){
  const card=new Node('button');card.classList.add('media-card');
  const gid=/data-vault-gallery="([^"]+)"/.exec(chunk);
  if(gid)card.dataset.vaultGallery=gid[1];
  const slotClass=/<span class="([^"]+)" data-vault-gallery-thumb="([^"]+)"/.exec(chunk);
  if(slotClass){
   const slot=new Node('span');slot.className=slotClass[1];
   slot.dataset.vaultGalleryThumb=slotClass[2];slot.textContent='preparing';
   card.append(slot);
  }
  const label=new Node('b');card.append(label);
  out.push(card);
 }
 return out;
}

// Drives the real renderVaultGalleryWindow, mountVaultThumbnail,
// vaultThumbnailShown, vaultThumbnailHosts and remountVaultThumbnails.
function harness(){
 const host=new Node('div');host.id='fileList';host.rootFlag=true;
 const state={host,cardBuilds:0,fetched:[],scheduled:[],vaultThumbnailUrls:new Map(),vaultNames:new Map()};
 const context={
  Node,state,parseCards,console,Promise,Map,Set,Math,Number,Array,String,Object,JSON,
  window:{scrollY:0,innerHeight:600,addEventListener(){},removeEventListener(){},visualViewport:null},
  document:{
   addEventListener(){},removeEventListener(){},visibilityState:'visible',
   createElement:tag=>new Node(tag),
   createDocumentFragment(){const n=new Node('fragment');n.fragment=true;return n},
   documentElement:{scrollTop:0},
   querySelectorAll:sel=>state.host.querySelectorAll(sel)
  },
  getComputedStyle:()=>({paddingLeft:'0',paddingRight:'0',paddingTop:'0',gap:'12',columnGap:'12'}),
  matchMedia:()=>({matches:false,addEventListener(){}}),
  setTimeout:()=>0,clearTimeout(){},requestAnimationFrame:fn=>{fn();return 0},
  URL:{createObjectURL:()=>'blob:x',revokeObjectURL(){}}
 };
 const prelude=[
  "const $=sel=>sel==='#fileList'?state.host:null;",
  'const $$=sel=>state.host.querySelectorAll(sel);',
  'const vaultThumbnailUrls=state.vaultThumbnailUrls;',
  'let gallery=true,vaultKey="k",sessionGeneration=1,privacyMode=false;',
  'let vaultGalleryVirtualState=null;',
  'let vaultMeta={id:"v1",items:[]};',
  'function vaultFolderId(){return "v1"}',
  'function esc(v){return String(v)}',
  'function t(){return "preparing"}',
  'function vaultUploadPending(){return false}',
  'function secureBrowseScanPending(){return false}',
  'function requestVaultBrowseMore(){}',
  'function openVaultListItem(){}',
  'function vaultThumbnailKind(){return "image"}',
  // The gallery only builds a job once the item name is decrypted, which is
  // what resolveVaultNames fills in before the window renders.
  'const vaultNames=state.vaultNames;',
  // metrics come from the real function; only the style source is stubbed
  'function vaultGalleryMetrics(host){const style=getComputedStyle(host);const width=1200,gap=12,columns=6;const cardWidth=(width-gap*(columns-1))/columns,cardHeight=Math.max(190,Math.ceil(cardWidth+42));return {width,gap,columns,cardWidth,cardHeight,rowHeight:cardHeight+gap,paddingTop:0}}',
  'function vaultGalleryCardHtml(entry){state.cardBuilds++;return `<button data-vault-gallery="${entry.vault_item_id}"><span class="media-loading" data-vault-gallery-thumb="${entry.vault_item_id}" role="status">preparing</span><b>x</b></button>`}',
  'const VAULT_THUMBNAIL_FETCH_PARALLEL=8,VAULT_THUMBNAIL_BACKFILL_PARALLEL=2;',
  'const IntersectionObserver=undefined;',
  'let vaultThumbnailObserver=null,vaultThumbnailObserverGeneration=0,vaultThumbnailSession=null;',
  'function backfillVaultThumbnail(){return Promise.resolve(false)}',
  'function loadVaultThumbnail(item){state.scheduled.push(item.id);return Promise.resolve(true)}'
 ].join('\n');
 // The real function parses card markup through a <template>; swap only that.
 let patched=0;
 const windowSource=galleryWindowSource.replace(
  /const fragment=document\.createDocumentFragment\(\),template=document\.createElement\('template'\);template\.innerHTML=state\.rows\.slice\(start,end\)\.map\(vaultGalleryCardHtml\)\.join\(''\);/,
  ()=>{patched++;return "const fragment=document.createDocumentFragment(),template={content:{__cards:parseCards(state.rows.slice(start,end).map(vaultGalleryCardHtml).join(''))}};"}
 );
 check('harness-patched-card-parser',patched===1,patched);
 const windowSource2=windowSource.replace(
  /const cards=\[\.\.\.template\.content\.querySelectorAll\('\.media-card'\)\];/,
  'const cards=template.content.__cards;'
 );
 check('harness-patched-card-lookup',windowSource2!==windowSource);
 const body=[prelude,shownSource,hostsSource,mountSource,remountSource,observeSource,windowSource2,
  'return {',
  ' open:rows=>{for(const r of rows)state.vaultNames.set(r.vault_item_id,{name:r.name,type:\"image/jpeg\"});const st={generation:1,activeKey:vaultKey,activeVaultId:"v1",rows,itemMap:new Map(rows.map(r=>[r.vault_item_id,{id:r.vault_item_id,thumbnail:true}])),range:null,scrollHandler:null,visibilityHandler:null,frame:0};vaultGalleryVirtualState=st;state.st=st;renderVaultGalleryWindow(st,true)},',
  ' rerender:()=>renderVaultGalleryWindow(state.st,true),',
  ' cards:()=>state.host.querySelectorAll(".media-card"),',
  ' slots:()=>state.host.querySelectorAll("[data-vault-gallery-thumb]"),',
  ' fail:id=>vaultThumbnailSession&&vaultThumbnailSession.onLoaded&&vaultThumbnailSession.onLoaded({item:{id},loaded:false})',
  '};'
 ].join('\n');
 const keys=Object.keys(context);
 return {api:new Function(...keys,body)(...keys.map(k=>context[k])),state};
}

const entry=n=>({vault_item_id:'g'+n,name:'pic'+n+'.jpg',encrypted_vault_item:true});
const rows=[entry(1),entry(2),entry(3),entry(4),entry(5),entry(6)];

{
 const {api,state}=harness();
 api.open(rows);
 const cards=api.cards();
 check('gallery-paints-cards',cards.length===6,cards.length);
 const slots=api.slots();
 check('cards-start-as-placeholders',slots.length===6&&slots.every(s=>s.tagName==='SPAN'),slots.map(s=>s.tagName));
 check('missing-thumbnails-scheduled',state.scheduled.length===6,state.scheduled);

 // A thumbnail finishes decrypting and is mounted.
 state.vaultThumbnailUrls.set('g1','blob:g1');
 // simulate the loader mounting it the way loadVaultThumbnail does
 const mountArgs=state.host.querySelectorAll('[data-vault-gallery-thumb]').find(n=>n.dataset.vaultGalleryThumb==='g1');
 check('slot-exists-before-mount',!!mountArgs);
 api.rerender();
 const afterCards=api.cards();
 const g1=state.host.querySelectorAll('[data-vault-gallery-thumb]').find(n=>n.dataset.vaultGalleryThumb==='g1');
 check('cached-thumbnail-shows-after-rebuild',!!g1&&g1.tagName==='IMG',g1&&g1.tagName);
 check('mounted-image-carries-src',!!g1&&g1.src==='blob:g1',g1&&g1.src);
 check('mounted-image-is-direct-card-child',!!g1&&g1.parent&&g1.parent.classList.contains('media-card'),g1&&g1.parent&&g1.parent.className);
 check('other-cards-still-placeholders',state.host.querySelectorAll('[data-vault-gallery-thumb]').filter(n=>n.tagName==='SPAN').length===5);

 // Scrolling rebuilds the window again; the picture must not blink out and must
 // not be re-requested.
 const scheduledBefore=state.scheduled.length;
 api.rerender();
 const g1b=state.host.querySelectorAll('[data-vault-gallery-thumb]').find(n=>n.dataset.vaultGalleryThumb==='g1');
 check('thumbnail-survives-second-rebuild',!!g1b&&g1b.tagName==='IMG',g1b&&g1b.tagName);
 check('cached-thumbnail-not-rescheduled',!state.scheduled.slice(scheduledBefore).includes('g1'),state.scheduled.slice(scheduledBefore));

 // A genuine failure still reports, but must never wipe a mounted picture.
 api.fail('g1');
 const g1c=state.host.querySelectorAll('[data-vault-gallery-thumb]').find(n=>n.dataset.vaultGalleryThumb==='g1');
 check('failure-does-not-wipe-mounted-image',!!g1c&&g1c.tagName==='IMG',g1c&&g1c.tagName);
 api.fail('g2');
 const g2=state.host.querySelectorAll('[data-vault-gallery-thumb]').find(n=>n.dataset.vaultGalleryThumb==='g2');
 check('failure-marks-empty-placeholder',!!g2&&g2.classList.contains('media-error'),g2&&g2.className);
}

console.log((failures?'GALLERY_THUMB_FAIL ':'GALLERY_THUMB_OK ')+(checks-failures)+'/'+checks+' checks');
process.exit(failures?1:0);
