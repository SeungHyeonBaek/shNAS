/* r302: the file list between two answers of the server. A list that is loaded again keeps its rows, what is
   ticked, the place and the keyboard; a folder opens at its top, and going back leads to where one was.
   Drawing and fetching stay in app-ui-r217.js. Nothing here is written to storage. */
(()=>{'use strict';
// How many rows are loaded again at most.
const MOST=5000;
const drawn=new WeakMap(),places=new Map();
let returning=false,pending=null,reloads=[],timer=0;
const host=()=>document.getElementById('fileList');
const rowsOf=node=>[...node.children].filter(e=>e.classList.contains('file-row'));
/** Everything a row shows or acts on. When this is the same, the row can stay. */
const contents=x=>JSON.stringify(x)+'\n'+fileRowHtml(x);
const remember=(row,x)=>drawn.set(row,{item:x,text:contents(x)});
/** Whether a row shows this entry as it is now. `known` saves the comparison for entries that nobody touched. */
function stays(row,x,known){
 const was=drawn.get(row);if(!was)return false;
 if(known&&was.item===x)return true;
 if(was.text!==contents(x))return false;
 was.item=x;return true;
}

/** Whether the list on the screen is the one that is asked for again. */
function same(){
 return fileListPaged&&fileListContext?.scope===scope&&fileListContext.path===path&&!gallery&&!vaultBrowsePath()&&renderedListSignature===listSignature()&&rowsOf(host()).length>0;
}
/** Ticks the boxes of what is selected; more than that may have changed than the box that was clicked. */
function marks(){
 for(const row of rowsOf(host()))row.querySelector('input').checked=selected.has(row.dataset.path);
 syncSelectionUi();
}
/** Which control has the keyboard, so that it can be found again in another row. */
function focused(){
 const node=document.activeElement,row=node?.closest?.('#fileList .file-row');if(!row)return null;
 return {node,path:row.dataset.path,at:rowsOf(host()).indexOf(row),control:['.more','.file-name','input'].find(name=>node.matches(name))||'.file-name'};
}
/** Where the engine does not do it itself: keeps what one is reading in its place when rows come or go above it. */
function anchor(list){
 if(CSS.supports('overflow-anchor','auto'))return null;
 const scroller=scrollers().find(node=>node.scrollTop>0);if(!scroller)return null;
 const seen=rowsOf(list).filter(row=>row.getBoundingClientRect().bottom>0).slice(0,60).map(row=>[row,row.getBoundingClientRect().top]);
 return ()=>{const at=seen.find(([row])=>row.isConnected);if(at)scroller.scrollTop+=at[0].getBoundingClientRect().top-at[1];};
}
/** Makes the first `count` rows what they must be and leaves alone what already is. */
function update(count,known=false){
 const list=host(),wanted=fileRenderRows.slice(0,count),held=focused(),steady=anchor(list);
 const old=new Map(rowsOf(list).map(row=>[row.dataset.path,row])),kept=new Map(),missing=[];
 for(const x of wanted){
  const row=old.get(x.path);
  if(row&&stays(row,x,known))kept.set(x.path,row);else missing.push(x);
 }
 const template=document.createElement('template');template.innerHTML=missing.map(fileRowHtml).join('');
 const fresh=[...template.content.children];fresh.forEach((row,n)=>kept.set(missing[n].path,row));
 for(const [path,row] of old)if(kept.get(path)!==row)row.remove();
 let next=list.firstElementChild;
 for(const x of wanted){const row=kept.get(x.path);if(row===next)next=next.nextElementSibling;else list.insertBefore(row,next);}
 bindFileRows(fresh);marks();steady?.();
 if(held&&document.activeElement!==held.node){
  const rows=rowsOf(list),row=kept.get(held.path)||rows[Math.min(held.at,rows.length-1)];
  row?.querySelector(held.control)?.focus({preventScroll:true});
 }
}

const scrollers=()=>[document.scrollingElement,document.getElementById('mainContent')].filter(Boolean);
/** Before another place is drawn: where one is in this one. */
function leave(place){
 if(!place||gallery||!fileListPaged)return;
 places.delete(place);places.set(place,{rows:fileRenderCount,tops:scrollers().map(node=>node.scrollTop)});
 if(places.size>50)places.delete(places.keys().next().value);
}
/** The place one comes back to with the browser's own button; null for one that is opened. It holds until the
    folder is drawn, as an upload may ask for the list once more before the first answer is here. */
function comingBack(place){
 if(returning)pending={place,back:places.get(place)||null};else if(pending?.place!==place)pending=null;
 returning=false;return pending?.back||null;
}
const arrived=()=>{pending=null;};
function arrive(back){scrollers().forEach((node,n)=>{const top=back?.tops[n]||0;if(node.scrollTop!==top)node.scrollTo({top,left:0,behavior:'instant'});});}

/** A page that did not come. The folder may have changed meanwhile, and then the list is loaded again as far as
    it was; otherwise the end of the list says so. */
function failed(error,again){
 if(error?.name==='AbortError')return;
 if(error?.code==='invalid-list-cursor'){
  const now=performance.now();reloads=reloads.filter(at=>now-at<15000);
  if(reloads.length<3){reloads.push(now);void loadFiles();return;}
 }
 const list=host();if(!list)return;list.querySelector('.file-more-failed')?.remove();
 const box=document.createElement('div'),message=document.createElement('span'),retry=document.createElement('button');
 box.className='file-more-failed';box.setAttribute('role','status');message.textContent=t('files.moreFailed');
 retry.type='button';retry.className='quiet';retry.textContent=t('action.retry');
 retry.onclick=()=>{
  if(document.activeElement===retry)rowsOf(list).at(-1)?.querySelector('.file-name').focus({preventScroll:true});
  box.remove();if(error?.code==='invalid-list-cursor')void loadFiles();else again();
 };
 box.append(message,retry);list.append(box);
}
/** Once more in a while, for a folder that changes faster than it can be read. */
function later(){
 clearTimeout(timer);const place=listSignature(),generation=sessionGeneration;
 timer=setTimeout(()=>{if(generation===sessionGeneration&&place===listSignature()&&currentPage==='files'&&!searchActive&&same())void loadFiles();},5000);
}
/** Whether something is ticked that was not among the entries read so far. Secure folders are not in them. */
const missing=seen=>[...selected].some(chosen=>!seen.has(chosen)&&!fileRenderIndex.get(chosen)?.encrypted_vault);
/** Reads a folder from its start: as many entries as there were, so that the place on the screen is still there,
    and all that are ticked, so that only what is really gone loses its tick. */
async function fetchRows(url,again,back,options){
 const wanted=again?Math.max(Math.min(MOST,items.length-fileListSyntheticCount),fileRenderCount):back?.rows||0;
 for(let attempt=1;;attempt++){
  let answer=null;const seen=new Set();
  try{
   do{
    // The first page has the address it always has: it may be on its way already, or kept for being offline.
    const page=await json(answer?`${url.replace(`&limit=${FILE_RENDER_BATCH}&`,`&limit=${FILE_PAGE}&`)}&cursor=${encodeURIComponent(answer.next_cursor)}`:url,answer&&again?{...options,keepOffline:false}:options);
    if(!Array.isArray(page.items))page.items=[];
    for(const item of page.items)seen.add(item.path);
    if(answer)page.items=answer.items.concat(page.items);answer=page;
   }while(answer.next_cursor&&(answer.items.length<wanted||again&&missing(seen)));
   return answer;
  }catch(error){
   if(error?.name==='AbortError')throw error;
   if(error?.code==='invalid-list-cursor'&&attempt<3)continue;
   // A folder that is opened shows what there is, and its end asks for the rest.
   if(!again&&answer)return answer;
   throw error;
  }
 }
}
window.addEventListener('popstate',()=>{returning=true;setTimeout(()=>{returning=false;});},{capture:true});
window.ShNASFileList={same,marks,update,remember,leave,comingBack,arrive,arrived,failed,later,fetchRows,reset(){places.clear();reloads=[];returning=false;pending=null;clearTimeout(timer);}};
})();
