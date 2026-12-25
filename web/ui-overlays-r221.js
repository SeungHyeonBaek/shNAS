/* Tooltips and the density menu share the browser's overlay layer. */
(()=>{
 'use strict';
 const root=document.documentElement,tip=document.createElement('div');
 tip.id='shnasTooltip';tip.setAttribute('role','tooltip');tip.hidden=true;
 const popovers=typeof tip.showPopover==='function';
 if(popovers)tip.setAttribute('popover','manual');
 document.body.append(tip);root.dataset.overlayTooltips='ready';
 let owner=null,showTimer=0,hideTimer=0,frame=0;
 function place(node,anchor,alignEnd=false){
  const r=anchor.getBoundingClientRect(),v=window.visualViewport;
  const left=(v?.offsetLeft||0)+8,top=(v?.offsetTop||0)+8;
  const right=left+(v?.width||innerWidth)-16,bottom=top+(v?.height||innerHeight)-16;
  node.style.setProperty('max-width',Math.max(0,Math.min(node===tip?260:Infinity,right-left))+'px','important');
  node.style.setProperty('max-height',Math.max(0,bottom-top)+'px','important');
  const w=node.offsetWidth,h=node.offsetHeight;
  const x=Math.max(left,Math.min(right-w,alignEnd?r.right-w:r.left+(r.width-w)/2));
  const y=r.bottom+8+h<=bottom?r.bottom+8:Math.max(top,r.top-h-8);
  for(const [key,value]of Object.entries({position:'fixed',inset:'auto',margin:'0',left:x+'px',top:y+'px'}))node.style.setProperty(key,value,'important');
 }
 function hide(){
  clearTimeout(showTimer);clearTimeout(hideTimer);cancelAnimationFrame(frame);
  if(owner){const ids=(owner.getAttribute('aria-describedby')||'').split(/\s+/).filter(id=>id&&id!==tip.id);if(ids.length)owner.setAttribute('aria-describedby',ids.join(' '));else owner.removeAttribute('aria-describedby');}
  owner=null;if(popovers&&tip.matches(':popover-open'))tip.hidePopover();tip.hidden=true;tip.textContent='';
 }
 function watch(){
  if(!owner?.isConnected||!owner.getClientRects().length||owner.closest('[inert],[aria-hidden="true"]')||getComputedStyle(owner).visibility==='hidden'){hide();return;}
  place(tip,owner);frame=requestAnimationFrame(watch);
 }
 function show(node){
  hide();if(!node?.isConnected||!node.dataset.tip||!node.getClientRects().length)return;
  owner=node;tip.textContent=node.dataset.tip;
  // A modal's inert siblings cannot own an accessible tooltip. Keep the tooltip
  // inside its modal/fullscreen host while still painting in the top layer.
  const host=node.closest('dialog[open]')||document.fullscreenElement||document.body;
  host.append(tip);tip.hidden=false;
  if(popovers)tip.showPopover();
  const ids=new Set((node.getAttribute('aria-describedby')||'').split(/\s+/).filter(Boolean));ids.add(tip.id);node.setAttribute('aria-describedby',[...ids].join(' '));
  watch();
 }
 const target=node=>node instanceof Element?node.closest('[data-tip]:not(.file-row .more)'):null;
 function scheduleHide(){clearTimeout(showTimer);clearTimeout(hideTimer);hideTimer=setTimeout(hide,120);}
 document.addEventListener('pointerover',event=>{
  if(event.pointerType==='touch')return;
  if(event.target===tip){clearTimeout(hideTimer);return;}
  const node=target(event.target);if(!node||node===owner||node.contains(event.relatedTarget))return;
  hide();showTimer=setTimeout(()=>show(node),250);
 });
 document.addEventListener('pointerout',event=>{const node=target(event.target);if(event.target===tip||node&&!node.contains(event.relatedTarget))scheduleHide();});
 document.addEventListener('focusin',event=>{const node=target(event.target);if(node?.matches(':focus-visible'))show(node);});
 document.addEventListener('focusout',event=>{if(target(event.target)===owner)scheduleHide();});
 document.addEventListener('pointerdown',hide,true);
 document.addEventListener('keydown',event=>{if(event.key==='Escape')hide();},true);
 window.addEventListener('blur',hide);document.addEventListener('visibilitychange',()=>{if(document.hidden)hide();});

 const density=document.querySelector('.design-density'),menu=density?.querySelector('.density'),summary=density?.querySelector('summary');
 if(popovers&&menu){
  menu.setAttribute('popover','manual');
  function closeDensity(){
   if(menu.matches(':popover-open'))menu.hidePopover();
   density.open=false;summary.focus({preventScroll:true});
  }
  // Hide the top layer before returning focus; deferred toggle events otherwise
  // restore the browser's old focus after the menu action has already finished.
  menu.addEventListener('click',event=>{if(event.detail&&event.target.closest('[data-density]'))closeDensity();});
  document.addEventListener('keydown',event=>{if(event.key==='Escape'&&density.open){event.preventDefault();closeDensity();}},true);
  density.addEventListener('toggle',()=>{
   if(density.open){hide();menu.showPopover();place(menu,summary,true);}
   else if(menu.matches(':popover-open'))menu.hidePopover();
  });
 }
 function dismiss(){hide();if(density?.open)density.open=false;}
 window.addEventListener('resize',dismiss,{passive:true});
 document.addEventListener('scroll',event=>{
  if(menu?.contains(event.target))return;
  hide();
  if(density?.open&&popovers&&menu.matches(':popover-open')){
   const r=summary.getBoundingClientRect();
   if(r.bottom<=0||r.top>=innerHeight)density.open=false;
   else place(menu,summary,true);
  }
 },{capture:true,passive:true});
 window.visualViewport?.addEventListener('resize',dismiss,{passive:true});
 window.visualViewport?.addEventListener('scroll',dismiss,{passive:true});
})();
