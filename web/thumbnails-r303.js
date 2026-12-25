/* r303: the small pictures of the file list, the gallery, the map and the places. All of them are asked for here, a few
   at a time and only near the screen, so that a folder full of photos neither floods the server nor loads originals. */
(()=>{'use strict';
const AT_ONCE=6,WAITS=[800,2500,7000,15000,30000],TRIES=3,RESTS=12,ORIGINAL_MOST=1<<20;
// Pictures the server does not make small without the document service; the browser shows them as they are.
const DRAWN=['.svg','.ico'];
// Answers that asking again in a moment does not change. The first two stay until the server is set up differently.
const LASTING=['render-sandbox-unavailable','preview-disabled','preview-unavailable','antivirus-scan-unavailable','public-upload-private-storage-required','render-timeout','preview-timeout'];
const jobs=new WeakMap(),current=job=>jobs.get(job.node)===job&&job.node.isConnected;
let batches=[],active=0,observer=null,epoch=0;
const address=(space,file,version)=>`/api/v2/files/thumbnail?scope=${encodeURIComponent(space)}&path=${encodeURIComponent(file)}&v=${encodeURIComponent(version||0)}`;
/** What to show when there is no small picture: the original, if it is small itself. */
function original(x){return directImageViewable(x)&&!x.encrypted_vault_item&&Number(x.size)<=ORIGINAL_MOST?previewUrl(x):'';}
/** Where the picture of an entry comes from. */
function sources(x,space=scope){
 const own=original(x),only=DRAWN.includes(suffixOf(x))&&!capabilities.document_preview;
 return only?{url:own,original:true}:{url:address(space,x.path,x.pictureVersion||x.revision||x.modified),fallback:own};
}

function near(){
 if(observer||typeof IntersectionObserver!=='function')return observer;
 observer=new IntersectionObserver(entries=>{
  const fresh=[];
  for(const {target,isIntersecting} of entries){
   const job=jobs.get(target);if(!job)continue;
   job.near=isIntersecting;
   if(isIntersecting&&job.state==='waiting'){job.state='queued';fresh.push(job);}
   else if(!isIntersecting&&job.state==='queued')job.state='waiting';
  }
  // What one has just scrolled to comes before what was asked for earlier.
  if(fresh.length){batches.unshift(fresh);pump();}
 },{rootMargin:'600px 0px'});
 return observer;
}
function next(){
 while(batches.length){
  const job=batches[0].shift();if(!job){batches.shift();continue;}
  if(job.state==='queued'&&current(job))return job;
 }
 return null;
}
/** Nothing is fetched behind an open photo, which has the connection for itself. */
function pump(){
 if(viewerOpen())return;
 for(let job;active<AT_ONCE&&(job=next());)run(job);
}
function run(job){
 const mine=epoch,image=new Image();image.alt='';image.decoding='async';image.draggable=false;
 job.state='loading';active++;
 const over=()=>{if(mine===epoch)active--;};
 image.onload=()=>{over();if(mine===epoch&&current(job))done(job,()=>job.show(image));pump();};
 image.onerror=()=>{over();if(mine===epoch)void failed(job);pump();};
 image.src=job.url;
}
function done(job,then){job.state='done';observer?.unobserve(job.node);jobs.delete(job.node);then?.();}
/** An image does not say why it failed, so that is asked once more. A busy server is asked again less and less often
    while the place of the picture is near the screen. */
async function verdict(url){
 try{
  const answer=await fetch(url,{credentials:'same-origin'});
  if(answer.ok){await answer.arrayBuffer();return {state:'ready'};}
  const code=(await answer.json().catch(()=>null))?.error?.code||'',lasting=LASTING.indexOf(code);
  if(lasting>=0)return {state:'refused',again:lasting>1};
  if(answer.status===429||answer.status===503)return {state:'busy',again:true};
  return answer.status>=500?{state:'offline',again:true}:{state:'refused',again:false};
 }catch{return {state:'offline',again:true};}
}
async function failed(job){
 const mine=epoch;
 if(!job.original){
  const {state,again}=await verdict(job.url);
  if(mine!==epoch||!current(job))return;
  job.again=again;
  if(state==='busy'?job.rests<RESTS:state!=='refused'&&job.tries<TRIES){
   const wait=state==='ready'?0:WAITS[Math.min(job.rests,WAITS.length-1)];
   if(state!=='busy')job.tries++;job.rests++;job.state='resting';
   setTimeout(()=>{if(mine!==epoch||!current(job))return;job.state='waiting';if(job.near||!observer)enqueue(job);},wait);
   return;
  }
 }else if(!current(job))return;
 if(job.fallback){job.url=job.fallback;job.fallback='';job.original=true;enqueue(job);return;}
 done(job,()=>job.fail?.(job.again));
}
function enqueue(job){job.state='queued';batches.push([job]);pump();}
/** Shows the picture in `node` once it comes near the screen. `fail` hears whether a later try is worthwhile. */
function watch(node,{url,fallback='',original=false,show,fail}){
 if(!url){fail?.(false);return;}
 const job={node,url,fallback,show,fail,tries:0,rests:0,again:false,state:'waiting',near:false,original};jobs.set(node,job); // what was asked for this place before counts no more
 // Watched anew even if it already was, or the observer would have nothing to report.
 if(near()){observer.unobserve(node);observer.observe(node);}
 // An old WebView without the observer gets what it asks for, in order.
 else{job.state='queued';batches.push([job]);queueMicrotask(pump);}
}
function reset(){epoch++;active=0;batches=[];observer?.disconnect();observer=null;}
document.addEventListener('DOMContentLoaded',()=>{const viewer=document.getElementById('viewer');if(viewer)new MutationObserver(pump).observe(viewer,{attributes:true,attributeFilter:['class']});});
window.ShNASThumbnails=Object.freeze({address,sources,watch,reset});
})();
