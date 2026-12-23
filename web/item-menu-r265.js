/* The menu of a file or folder where the pointer is: right click, a long press, or the
   menu key. The list and the galleries say with `set` which item an element shows. */
(function(root){
'use strict';
const HOLD=450,SLOP=10;
/** Where a menu of this size goes for a press at x, y: below and to the right unless that leaves the window. */
function place(x,y,width,height,viewWidth,viewHeight){
 const fit=(at,size,view)=>Math.max(8,at+size<=view-8?at:at-size>=8?at-size:view-size-8);
 return{left:Math.round(fit(x,width,viewWidth)),top:Math.round(fit(y,height,viewHeight))};
}
if(typeof module==='object'&&module.exports){module.exports={place};return}

const page=root.document,itemOf=new WeakMap(),HOSTS='.file-row,.media-card';
root.shnasItemMenu={set:(element,item)=>itemOf.set(element,item)};
const menu=()=>page.getElementById('rowMenu');
function open(host,point){
 const anchor=host.querySelector('.more')||host;
 actions(itemOf.get(host),anchor);
 const shown=menu();if(!shown||!point)return;
 const {left,top}=place(point.x,point.y,shown.offsetWidth,shown.offsetHeight,root.innerWidth,root.innerHeight);
 shown.style.left=left+'px';shown.style.top=top+'px';
}
/** The row or card under an event, unless the event belongs to something of its own. */
function hostOf(event){
 const host=event.target.closest?.(HOSTS);
 return host&&itemOf.has(host)&&!event.target.closest('a[href],input,textarea,select')?host:null;
}
page.addEventListener('contextmenu',event=>{
 const host=hostOf(event);if(!host)return;
 event.preventDefault();
 // The menu key reports a place too, but the usual one beside the row is better.
 if(!held)open(host,event.button===2||event.pointerType==='touch'?{x:event.clientX,y:event.clientY}:null);
});
// Safari on iPhone and iPad has no contextmenu event, so a long press is timed here.
const timed=/iPhone|iPad|iPod/.test(root.navigator.userAgent)||root.navigator.platform==='MacIntel'&&root.navigator.maxTouchPoints>1;
let timer=0,start=null,held=false;
const cancel=()=>{clearTimeout(timer);timer=0};
if(timed){
 page.addEventListener('pointerdown',event=>{
  cancel();held=false;const host=event.pointerType==='touch'&&event.isPrimary?hostOf(event):null;if(!host)return;
  start={x:event.clientX,y:event.clientY};
  timer=setTimeout(()=>{timer=0;held=true;open(host,start)},HOLD);
 },{passive:true});
 page.addEventListener('pointermove',event=>{if(timer&&Math.hypot(event.clientX-start.x,event.clientY-start.y)>SLOP)cancel()},{passive:true});
 for(const name of ['pointerup','pointercancel'])page.addEventListener(name,cancel,{passive:true});
 page.addEventListener('dragstart',event=>{if(held)event.preventDefault();else cancel()},true);
}
page.addEventListener('click',event=>{
 // Lifting the finger that opened the menu is not a click on the item.
 if(held){held=false;if(hostOf(event)){event.preventDefault();event.stopImmediatePropagation();return}}
 // With a menu open, a click on a picture closes the menu and nothing else.
 if(menu()&&event.target.closest?.('.media-card')){event.preventDefault();event.stopImmediatePropagation();closeRowMenu(false)}
},true);
})(typeof window==='object'?window:globalThis);
