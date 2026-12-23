/* r215: bounded, in-memory viewport restoration. No file paths written to storage. */
(()=>{'use strict';
let snapshot=null,epoch=0,frame=0,recent=null,releaseTimer=0;
const identity=()=>[typeof sessionGeneration==='undefined'?0:sessionGeneration,typeof me==='undefined'?'':me?.id||'',typeof scope==='undefined'?'':scope,typeof path==='undefined'?'':path,typeof currentPage==='undefined'?'':currentPage].join('\u0000');
const shown=e=>e?.isConnected&&e.getClientRects().length&&!e.closest('[hidden],.hidden');
function row(key){for(const e of document.querySelectorAll('#filesPage [data-path],#filesPage [data-media-path],#searchResults [data-search-open]'))if((e.dataset.path||e.dataset.mediaPath||e.dataset.searchOpen)===key&&shown(e))return e;return null;}
function scrollers(){return [...new Set([document.scrollingElement,document.getElementById('mainContent'),document.getElementById('fileList'),document.getElementById('filesPage')].filter(Boolean))];}
function reset(){epoch++;snapshot=null;recent=null;clearTimeout(releaseTimer);releaseTimer=0;if(frame)cancelAnimationFrame(frame);frame=0;}
function capture(entry){
 reset();const anchor=row(entry?.path),roots=scrollers();
 snapshot={identity:identity(),path:entry?.path||'',anchor,offset:anchor?.getBoundingClientRect().top??null,width:innerWidth,height:innerHeight,roots:roots.map(node=>({node,top:node.scrollTop,left:node.scrollLeft})),focus:document.activeElement};
}
function materialize(key,root,target){
 const host=document.getElementById('fileList');if(!host||!root)return;
 // Only rewindow already-loaded rows. Never fetch another scope or unlock a vault.
 if(typeof secureFileVirtualMode==='function'&&secureFileVirtualMode()){
  const index=fileRenderRows.findIndex(x=>x.path===key);if(index<0)return;
  root.scrollTo({top:root.scrollTop+host.getBoundingClientRect().top+index*ShNASVault.secureFileRowHeight()-target,behavior:'instant'});ShNASVault.secureFileVirtualWindow(fileRenderToken,true);
 }else if(typeof vaultGalleryVirtualState!=='undefined'&&vaultGalleryVirtualState&&window.ShNASVault){
  const state=vaultGalleryVirtualState,index=state.rows.findIndex(x=>x.path===key);if(index<0)return;
  const m=ShNASVault.vaultGalleryMetrics(host);root.scrollTo({top:root.scrollTop+host.getBoundingClientRect().top+m.paddingTop+Math.floor(index/m.columns)*m.rowHeight-target,behavior:'instant'});ShNASVault.renderVaultGalleryWindow(state,true);
 }
}
function restore(closingPath,focus){
 const saved=snapshot;snapshot=null;if(!saved||saved.identity!==identity())return;
 const serial=++epoch,until=performance.now()+900;
 clearTimeout(releaseTimer);releaseTimer=setTimeout(()=>{if(recent?.serial===serial)recent=null;releaseTimer=0;},950);
 function apply(){
  if(serial!==epoch||saved.identity!==identity()||!document.getElementById('viewer')?.classList.contains('hidden'))return;
  for(const p of saved.roots)if(p.node.isConnected)p.node.scrollTo({top:p.top,left:p.left,behavior:'instant'});
  const changed=closingPath&&closingPath!==saved.path,key=changed?closingPath:saved.path;
  const root=[...saved.roots].reverse().find(p=>p.node!==document.scrollingElement&&p.node.scrollHeight>p.node.clientHeight+2&&/auto|scroll/.test(getComputedStyle(p.node).overflowY))?.node||document.scrollingElement;
  const target=Math.max(8,Math.min(saved.offset??8,Math.max(8,innerHeight-160)));
  if(!row(key))materialize(key,root,target);
  const anchor=row(key)||row(saved.path);
  // Anchoring survives responsive reflow and incremental pagination; absent/deleted rows use exact scroll offsets.
  if(shown(anchor)&&saved.offset!==null){
   const delta=anchor.getBoundingClientRect().top-target;
   if(Math.abs(delta)>1)root?.scrollTo({top:root.scrollTop+delta,left:root.scrollLeft,behavior:'instant'});
  }
  const destination=changed&&shown(anchor)?(anchor.matches('button')?anchor:anchor.querySelector('button.file-name,button')):shown(focus)?focus:(anchor?.matches('button')?anchor:anchor?.querySelector('button.file-name,button'));
  if(shown(destination))destination.focus({preventScroll:true});
  // Keep the final frame stable after Fullscreen API/layout callbacks without changing list contents.
  recent={saved,serial,apply,until};
 }
 apply();frame=requestAnimationFrame(()=>{frame=requestAnimationFrame(()=>{frame=0;apply();});});
}
function onFullscreen(){if(recent&&performance.now()<recent.until&&!document.fullscreenElement&&!document.webkitFullscreenElement)recent.apply();}
function interrupt(e){if(document.getElementById('viewer')?.classList.contains('hidden')&&!e.target?.closest?.('#viewer')){epoch++;recent=null;clearTimeout(releaseTimer);releaseTimer=0;if(frame)cancelAnimationFrame(frame);frame=0;}}
for(const name of ['wheel','touchstart','pointerdown'])document.addEventListener(name,interrupt,{capture:true,passive:true});
document.addEventListener('keydown',event=>{if(['ArrowDown','ArrowUp','PageDown','PageUp','Home','End','Tab',' '].includes(event.key))interrupt(event);},{capture:true});
document.addEventListener('fullscreenchange',onFullscreen);document.addEventListener('webkitfullscreenchange',onFullscreen);
function metrics(host){let node=host.parentElement;while(node&&node!==document.body&&node!==document.documentElement){if(node.clientHeight>0&&node.scrollHeight>node.clientHeight+2&&/auto|scroll/.test(getComputedStyle(node).overflowY))return {viewportHeight:node.clientHeight,viewportTop:Math.max(0,node.getBoundingClientRect().top-host.getBoundingClientRect().top)};node=node.parentElement;}return {viewportHeight:innerHeight||720,viewportTop:Math.max(0,-host.getBoundingClientRect().top)};}
window.ShNASBrowsePosition={capture,restore,reset,metrics};
})();
