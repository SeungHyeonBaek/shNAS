/* Uploads that outlive a dark screen, a lost connection and a page the phone has closed.
   The picked files are kept in this browser (persistUpload). Every page holds a lock with its own name while
   it is open, so files whose page is gone can be told from those another tab is still sending. */
window.ShNASUploadResume=(()=>{'use strict';
// Without https there is no randomUUID, and no locks either: then nothing is offered again.
const PAGE=crypto.randomUUID?.()||[...crypto.getRandomValues(new Uint8Array(16))].map(b=>b.toString(16).padStart(2,'0')).join(''),LOCK='shnas-uploads-of-',KEEP_MS=7*24*60*60*1000;
let held=null;
/** Takes the lock of a page and keeps it. False: that page is still open, or this browser cannot tell. */
function claim(page){
 if(!navigator.locks?.request)return Promise.resolve(false);
 return new Promise(resolve=>{navigator.locks.request(LOCK+page,{ifAvailable:true},lock=>{resolve(!!lock);return lock?new Promise(()=>{}):undefined}).catch(()=>resolve(false))});
}
/** The name to store with a file. It is given out only once the lock is held. */
function page(){held||=claim(PAGE);return held.then(()=>PAGE)}

function stored(){return offlineDb().then(db=>new Promise(resolve=>{
 const rows=[];if(!db)return resolve(rows);
 try{db.transaction('uploads','readonly').objectStore('uploads').openCursor().onsuccess=event=>{const at=event.target.result;if(!at)return resolve(rows);rows.push([at.key,at.value]);at.continue()}}catch{resolve(rows)}
}))}
/** A closed page leaves no way to finish an upload to a secure folder: its key and its file are gone. Only the
    space it holds on the server is given back, and only while parts are missing, so nothing finished is touched. */
async function release(key,item){
 try{
  const state=await uploadJson(`/api/v2/vault/items/${encodeURIComponent(item)}/upload-status`);
  if(state.state==='uploading'){if(!(state.received_parts?.length<state.chunk_count))return;await request(`/api/v2/vault/items/${encodeURIComponent(item)}`,{method:'DELETE'})}
 }catch(error){if(!['vault-item-not-found','vault-item-expired'].includes(error?.code))return}
 void offlineDelete('uploads',key);
}
/** Brings back what a closed page had not finished. Nothing is sent before the person says so. */
async function recover(){
 if(privacyMode||!me||me.guest)return;
 const owner=me.id,generation=sessionGeneration,rows=await stored(),gone=new Map(),found=[];
 for(const [key,row] of rows){
  if(generation!==sessionGeneration)return;
  const vault=row?.kind==='vault',mine=uploads.some(u=>vault?u.itemId===row.item:u.key===key);
  // Files of an older version, of somebody else or from last week would only take up space on the phone.
  if(!mine&&(!row?.page||row.owner!==owner||!(Date.now()-row.saved<KEEP_MS)||!vault&&row.file?.size!==row.size)){void offlineDelete('uploads',key);continue}
  // After a reload this page goes on with files under its old name, so that name is taken as well.
  if(row?.page&&!gone.has(row.page))gone.set(row.page,row.page!==PAGE&&await claim(row.page));
  if(mine||!gone.get(row.page))continue;
  if(vault)void release(key,row.item);
  else found.push({kind:'file',file:row.file,name:row.name,size:row.size,type:row.type,scope:row.scope,path:row.path,retain:row.retain||0,key,generation,ownerId:owner,
   id:'',url:'',partSize:0,partParallel:1,receivedParts:[],offset:0,percent:0,speedBps:0,speedUpdatedAt:0,status:'paused',error:t('upload.err.closed'),guestFilePassword:'',completionPending:false,needsFile:false});
 }
 if(generation!==sessionGeneration||!found.length)return;
 uploads.push(...found);setUploadPanelDismissed(false);renderUploads();
}

let sentinel=null,asking=false,busy=false,notBefore=0;
async function ask(){
 if(!busy||sentinel||asking||document.hidden||Date.now()<notBefore||!navigator.wakeLock?.request)return;
 asking=true;
 try{const lock=await navigator.wakeLock.request('screen');if(!busy)return void lock.release().catch(()=>{});sentinel=lock;lock.addEventListener('release',()=>{if(sentinel===lock)sentinel=null})}
 catch{notBefore=Date.now()+30000}// A phone that saves power says no.
 finally{asking=false}
}
/** A phone stops a page soon after its screen goes dark, so the screen stays on while files are sent. */
function keepAwake(on){busy=on;if(on)void ask();else if(sentinel){const lock=sentinel;sentinel=null;lock.release().catch(()=>{})}}
document.addEventListener('visibilitychange',()=>{if(document.hidden)return;notBefore=0;void ask();resumeLostUploads()});
return {page,recover,keepAwake};
})();
