/* shNAS behavior-only integration. Existing stylesheets, layout and theme motion
 * are unchanged. No network requests, secret access, stylesheets or visual widgets.
 */
(function(root){'use strict';
 const doc=root.document,active=new Map(),loads=new Map(),notices=[];
 const focusEpoch=new WeakMap();
 const motionQuery=root.matchMedia?.('(prefers-reduced-motion: reduce)');
 const reduced=()=>!!motionQuery?.matches||doc?.documentElement.dataset.motion==='reduced';
 function stop(element){const a=active.get(element);if(a){active.delete(element);a.cancel()}}
 function stopAll(){for(const e of Array.from(active.keys()))stop(e)}
 function enter(element,kind='surface'){
  stop(element);
  if(!element?.isConnected||doc.hidden||reduced()||typeof element.animate!=='function')return null;
  const style=root.getComputedStyle(element);
  if(style.animationName.split(',').some(n=>n.trim()!=='none'))return null;
  if(element.getAnimations?.().some(a=>a.playState==='running'||a.pending))return null;
  const opacity=Number(style.opacity);
  if(!Number.isFinite(opacity)||opacity<=0||style.display==='none'||style.visibility!=='visible')return null;
  if(active.size>=8)stop(active.keys().next().value);
  let a;
  try{a=element.animate([{opacity:opacity*.85},{opacity}],{duration:kind==='dialog'?160:120,easing:'ease-out',fill:'none'})}catch{return null}
  active.set(element,a);
  const done=()=>{if(active.get(element)===a)active.delete(element)};
  a.finished.then(done,done);
  return a;
 }
 /** Removes something at once, for the code as well as for the person. What fades away is a picture of it:
     it has no names, cannot be used and is not read out. */
 function leave(node){
  if(!node?.isConnected)return;
  if(doc.hidden||reduced()||typeof node.animate!=='function'){node.remove();return}
  stop(node);const picture=node.cloneNode(true),top=node.scrollTop;
  for(const named of [picture,...picture.querySelectorAll('[id],[name]')]){named.removeAttribute('id');named.removeAttribute('name')}
  picture.inert=true;picture.setAttribute('aria-hidden','true');picture.dataset.leaving='1';node.replaceWith(picture);picture.scrollTop=top;
  const gone=()=>picture.remove();
  try{picture.animate([{},{opacity:0,transform:'translateY(4px) scale(.985)'}],{duration:120,easing:'ease-in',fill:'forwards'}).finished.then(gone,gone);root.setTimeout(gone,400)}catch{gone()}
 }
 /** For clearing a closed dialog: not before it has gone, and not when it is open again. */
 function afterExit(dialog,clear){root.setTimeout(()=>{if(!dialog.open)clear()},200)}
 /** New content in the same place, such as another folder. */
 function swap(element){
  if(!element?.isConnected||doc.hidden||reduced()||typeof element.animate!=='function')return;
  stop(element);const a=element.animate([{opacity:0,transform:'translateY(4px)'},{opacity:1,transform:'none'}],{duration:160,easing:'cubic-bezier(.2,.8,.2,1)'});
  active.set(element,a);const done=()=>{if(active.get(element)===a)active.delete(element)};a.finished.then(done,done);
 }
 function beginLoading(element){
  if(!element?.isConnected)return {finish(){},cancel(){}};
  const original=loads.get(element)?.original||{inert:element.inert,busy:element.getAttribute('aria-busy')};
  element.inert=true;element.setAttribute('aria-busy','true');
  let closed=false;
  const entry={original,finish(){
   if(closed)return;closed=true;
   if(loads.get(element)!==entry)return;
   loads.delete(element);element.inert=original.inert;
   if(original.busy===null)element.removeAttribute('aria-busy');else element.setAttribute('aria-busy',original.busy);
  }};
  loads.set(element,entry);return {finish:entry.finish,cancel:entry.finish};
 }
 function focusDialog(dialog,body){
  if(!dialog||!body)return;
  const serial=(focusEpoch.get(dialog)||0)+1;focusEpoch.set(dialog,serial);
  const snapshot=body.firstElementChild;
  root.queueMicrotask(()=>{
   if(!dialog.open||!body.isConnected||focusEpoch.get(dialog)!==serial||body.firstElementChild!==snapshot)return;
   const visible=e=>!!e&&e.getClientRects().length>0&&!e.closest('[hidden],.hidden,[inert]')&&!e.matches(':disabled')&&root.getComputedStyle(e).visibility==='visible';
   const candidates=[...body.querySelectorAll('[autofocus]:not([disabled])'),...body.querySelectorAll('input:not([type="hidden"]),select,textarea,button,a[href]'),dialog.querySelector('#closeModal')];
   candidates.find(visible)?.focus({preventScroll:true});
  });
 }
 function outside(dialog,event){
  if(!dialog||event.target!==dialog||!Number.isFinite(event.clientX)||!Number.isFinite(event.clientY))return false;
  const r=dialog.getBoundingClientRect();
  return event.clientX<r.left||event.clientX>r.right||event.clientY<r.top||event.clientY>r.bottom;
 }
 // An open dialog covers the page, so messages are lifted above it each time.
 function raise(host){
  if(typeof host.showPopover!=='function')return;
  try{host.popover='manual';if(host.matches(':popover-open'))host.hidePopover();host.showPopover()}catch{}
 }
 function toast(text,bad=false){
  const host=doc?.getElementById('toast');if(!host)return null;
  const value=String(text??'').slice(0,3000);if(!value)return null;
  const existing=notices.find(e=>e.value===value&&e.bad===!!bad);
  if(existing){existing.count++;existing.node.textContent=value+' ×'+existing.count;existing.restart();return existing.node}
  while(notices.length>=5)(notices.find(e=>!e.node.contains(doc.activeElement))||notices[0]).dismiss();
  const node=doc.createElement('div');node.className='toast'+(bad?' bad':'');node.textContent=value;node.tabIndex=0;host.append(node);raise(host);
  let timer=0,start=0,remaining=4000,hovered=false,focused=false,closed=false;
  const pause=()=>{if(timer){root.clearTimeout(timer);timer=0;remaining=Math.max(0,remaining-(root.performance.now()-start))}};
  const resume=()=>{if(closed||timer||hovered||focused||doc.hidden)return;start=root.performance.now();timer=root.setTimeout(()=>entry.dismiss(),remaining)};
  const entry={node,value,bad:!!bad,count:1,dismiss(restoreFocus=true){
   if(closed)return;closed=true;pause();stop(node);
   const hadFocus=node.contains(doc.activeElement),index=notices.indexOf(entry);if(index>=0)notices.splice(index,1);leave(node);
   if(restoreFocus&&hadFocus){const target=notices.at(-1)?.node||doc.getElementById('mainContent');if(target?.getClientRects().length)target.focus({preventScroll:true})}
  },restart(){pause();remaining=4000;resume()},visibility(){doc.hidden?pause():resume()}};
  node.addEventListener('pointerenter',()=>{hovered=true;pause()});node.addEventListener('pointerleave',()=>{hovered=false;resume()});
  node.addEventListener('focusin',()=>{focused=true;pause()});
  node.addEventListener('focusout',()=>root.queueMicrotask(()=>{focused=node.contains(doc.activeElement);resume()}));
  node.addEventListener('keydown',e=>{if(e.key==='Escape'){e.preventDefault();e.stopPropagation();entry.dismiss()}});
  notices.push(entry);resume();return node;
 }
 function clearNotifications(){for(const entry of [...notices])entry.dismiss(false)}
 function reset(){stopAll();for(const entry of [...loads.values()])entry.finish();clearNotifications()}
 motionQuery?.addEventListener?.('change',()=>{if(reduced())stopAll()});
 doc?.addEventListener('visibilitychange',()=>{if(doc.hidden)stopAll();for(const e of notices)e.visibility()});
 root.addEventListener?.('pagehide',reset);
 root.ShNASUX=Object.freeze({enter,leave,afterExit,swap,stop,reset,toast,clearNotifications,beginLoading,focusDialog,outside,reduced,diagnostics:()=>({animations:active.size,loads:loads.size,notices:notices.length})});
})(globalThis);
