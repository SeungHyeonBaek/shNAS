/* r272: a phone that changes from Wi-Fi to mobile data while the page loads loses a part of it,
   and the logo used to stay for ever. Load again by itself once; after that, offer a button. */
(()=>{'use strict';
const KEY='shnas.start.retried';let missing=false,ended=false;
const text=(ko,en)=>(document.documentElement.lang||navigator.language||'').startsWith('ko')?ko:en;
const retried=()=>{try{return Date.now()-Number(sessionStorage.getItem(KEY)||0)<20000}catch{return true}};
function again(){try{sessionStorage.setItem(KEY,String(Date.now()))}catch{}location.reload()}
function offer(){
 const splash=document.getElementById('splash');if(!splash||splash.classList.contains('hidden')||splash.querySelector('button'))return;
 const box=document.createElement('div'),line=document.createElement('p'),button=document.createElement('button');box.className='splash-retry';
 line.textContent=text('화면을 다 불러오지 못했습니다. 연결을 확인하세요.','The page did not load completely. Check the connection.');
 button.type='button';button.className='lime';button.textContent=text('다시 불러오기','Load again');button.addEventListener('click',again);
 box.append(line,button);splash.append(box);window.addEventListener('online',again,{once:true});
}
window.addEventListener('error',event=>{
 const node=event.target;if(ended||!(node?.tagName==='SCRIPT'||node?.tagName==='LINK'&&node.rel==='stylesheet'))return;
 missing=true;
},true);
window.addEventListener('load',()=>{ended=true;if(!missing)return;if(retried())offer();else again()});
})();
/* r292: whoever is signed in waits for the account, then the folders, then the files. What was on the
   screen last time tells what will be asked again, so all of it is asked for while the scripts load. */
(()=>{'use strict';
const KEY='shnas.start',KNOWN=/^\/api\/v2\/(?:me$|folders$|vault\?summary=1$|files\/list\?)/,FRESH=8000;
const asked=new Map(),began=performance.now();
let saved=null;try{saved=JSON.parse(localStorage.getItem(KEY)||'null')}catch{}
if(saved?.v===1&&Array.isArray(saved.urls)){
 const here=location.pathname+location.search+location.hash;
 let instance='';try{instance=localStorage.getItem('shnas-client-instance-v1')||''}catch{}
 for(const url of ['/api/v2/me','/api/v2/folders',...(saved.at===here?saved.urls.slice(0,4):[])]){
  if(typeof url!=='string'||!KNOWN.test(url)||asked.has(url))continue;
  const answer=fetch(url,{credentials:'same-origin',cache:'no-store',headers:instance?{'X-NAS-Client-Instance':instance}:{}});
  answer.catch(()=>{});asked.set(url,answer);
 }
}
window.shnasStart=Object.freeze({
 /** The answer that is already on its way, once. */
 take(url){const answer=asked.get(url);asked.delete(url);return answer&&performance.now()-began<FRESH?answer:null},
 /** What this screen needed, for the next time it is opened. */
 remember(urls){asked.clear();try{localStorage.setItem(KEY,JSON.stringify({v:1,at:location.pathname+location.search+location.hash,urls}))}catch{}},
 /** Somebody signs out, or nobody is signed in. */
 forget(){asked.clear();try{localStorage.removeItem(KEY)}catch{}},
});
})();
