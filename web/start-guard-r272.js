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
 const node=event.target;if(ended||!(node instanceof HTMLScriptElement||node instanceof HTMLLinkElement&&node.rel==='stylesheet'))return;
 missing=true;
},true);
window.addEventListener('load',()=>{ended=true;if(!missing)return;if(retried())offer();else again()});
})();
