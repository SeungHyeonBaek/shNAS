/* Image zoom controls for shNAS. No network requests or storage writes. */
(function(){
'use strict';
const clamp=(n,lo,hi)=>Math.max(lo,Math.min(hi,n));
function fitScale(width,height,naturalWidth,naturalHeight,angle=0){
 if(![width,height,naturalWidth,naturalHeight].every(v=>Number.isFinite(v)&&v>0))return 0;
 const turned=Math.abs(angle%180)>0;
 return Math.min(width/(turned?naturalHeight:naturalWidth),height/(turned?naturalWidth:naturalHeight));
}
const labels={ko:{in:'확대 (+)',out:'축소 (-)',fit:'화면 맞춤 (0)',actual:'원본 크기 (1)',help:'더블클릭 · 두 번 탭 확대 / 드래그 이동'},en:{in:'Zoom in (+)',out:'Zoom out (-)',fit:'Fit (0)',actual:'Actual size (1)',help:'Double-click or double-tap to zoom / Drag to pan'}};
function create(host,image,options={}){
 const text=labels[document.documentElement.lang.startsWith('ko')?'ko':'en'];
 const shell=host.closest('#viewer');
 const viewport=document.createElement('div');
 viewport.className='siv-viewport';viewport.tabIndex=0;
 viewport.setAttribute('role','region');viewport.setAttribute('aria-label',image.alt);
 const tools=document.createElement('div');tools.className='siv-tools';tools.setAttribute('role','group');tools.setAttribute('aria-label',document.documentElement.lang.startsWith('ko')?'이미지 확대 도구':'Image zoom controls');
 const row=document.createElement('div');row.className='siv-row';
 const buttons={};
 const percent=document.createElement('output');percent.className='siv-percent';percent.setAttribute('aria-label',document.documentElement.lang.startsWith('ko')?'이미지 배율':'Image zoom');
 for(const [action,label] of [['out','−'],['in','+'],['fit',text.fit.split(' (')[0]],['actual','1:1'],['rotate','↻']]){
  const b=document.createElement('button');b.type='button';b.className='siv-btn';b.dataset.imageAction=action;
  b.textContent=action==='fit'?(document.documentElement.lang.startsWith('ko')?'맞춤':'Fit'):label;const accessible=action==='rotate'?(document.documentElement.lang.startsWith('ko')?'시계 방향 회전 (R)':'Rotate clockwise (R)'):text[action];b.title=accessible;b.setAttribute('aria-label',accessible);
  buttons[action]=b;row.append(b);if(action==='out')row.append(percent);
 }
 const help=document.createElement('small');help.className='siv-help';help.textContent=text.help;tools.append(row,help);
 const savedStyle=image.getAttribute('style'),savedDrag=image.getAttribute('draggable');
 image.draggable=false;viewport.append(image);host.replaceChildren(viewport,tools);
 const abort=new AbortController();
 const on=(el,type,fn,extra={})=>el.addEventListener(type,fn,{...extra,signal:abort.signal});
 let w=0,h=0,nw=0,nh=0,scale=1,fit=1,x=0,y=0,angle=0,mode='fit',frame=0,dead=false;
 let gesture=null,lastTap=null,lastPointer='mouse',suppressUntil=0;
 const points=new Map(),ready=()=>w>0&&h>0&&nw>0&&nh>0;
 const minimum=()=>Math.min(0.1,fit),maximum=()=>Math.max(8,fit*4),zoomed=()=>ready()&&scale>fit+0.0001;
 function bounds(){const turned=angle%180!==0,bx=Math.max(0,((turned?nh:nw)*scale-w)/2),by=Math.max(0,((turned?nw:nh)*scale-h)/2);x=clamp(x,-bx,bx);y=clamp(y,-by,by)}
 function paint(){
  frame=0;if(dead)return;
  if(ready()){
   bounds();image.style.setProperty('width',nw+'px','important');image.style.setProperty('height',nh+'px','important');
   image.style.transformOrigin='center';image.style.transform=`translate3d(${w/2+x-nw/2}px,${h/2+y-nh/2}px,0) rotate(${angle}deg) scale(${scale})`;
   percent.textContent=Math.round(scale*100)+'%';viewport.dataset.scale=scale.toFixed(6);viewport.dataset.fit=fit.toFixed(6);
  }
  buttons.out.disabled=!ready()||scale<=minimum()+0.00001;buttons.in.disabled=!ready()||scale>=maximum()-.00001;
  buttons.fit.disabled=buttons.actual.disabled=buttons.rotate.disabled=!ready();
  buttons.fit.setAttribute('aria-pressed',String(mode==='fit'));
  viewport.classList.toggle('siv-zoomed',zoomed());shell?.classList.toggle('viewer-image-zoomed',zoomed());
 }
 function schedule(){if(!dead&&!frame)frame=requestAnimationFrame(paint)}
 function refresh(){
  if(dead)return;w=viewport.clientWidth;h=viewport.clientHeight;nw=image.naturalWidth;nh=image.naturalHeight;
  if(ready()){fit=fitScale(w,h,nw,nh,angle);if(mode==='fit'){scale=fit;x=y=0}else scale=clamp(scale,minimum(),maximum())}
  host.classList.add('viewer-image-stage');shell?.classList.add('viewer-image-active');schedule();
 }
 function point(e){const r=viewport.getBoundingClientRect();return {x:e.clientX-r.left-w/2,y:e.clientY-r.top-h/2}}
 function zoom(value,at={x:0,y:0}){
  if(!ready()||!Number.isFinite(value))return;
  const next=clamp(value,minimum(),maximum()),ratio=next/scale;
  x=at.x-(at.x-x)*ratio;y=at.y-(at.y-y)*ratio;scale=next;mode='custom';bounds();schedule();options.onChange?.();
 }
 function reset(){if(!ready())return;mode='fit';scale=fit;x=y=0;schedule();options.onChange?.()}
 function rotate(){if(!ready())return;angle=(angle+90)%360;mode='fit';x=y=0;refresh();options.onChange?.();}
 function doubleZoom(e){if(zoomed())reset();else zoom(Math.max(1,fit*2),point(e))}
 on(buttons.out,'click',()=>zoom(scale/1.25));on(buttons.in,'click',()=>zoom(scale*1.25));
 on(buttons.fit,'click',reset);on(buttons.actual,'click',()=>{x=y=0;zoom(1)});
 on(buttons.rotate,'click',rotate);
 on(tools,'click',e=>e.stopPropagation());
 on(viewport,'wheel',e=>{if(!ready())return;e.preventDefault();e.stopPropagation();const d=e.deltaY*(e.deltaMode===1?16:e.deltaMode===2?h:1);zoom(scale*Math.exp(-clamp(d,-320,320)*0.002),point(e))},{passive:false});
 on(viewport,'dragstart',e=>e.preventDefault());
 on(viewport,'dblclick',e=>{e.preventDefault();e.stopPropagation();if(lastPointer==='mouse')doubleZoom(e)});
 function begin(moved=false){
  const p=[...points.values()];
  if(p.length>=2){const a=p[0],b=p[1];gesture={pinch:true,d:Math.max(1,Math.hypot(b.x-a.x,b.y-a.y)),mx:(a.x+b.x)/2,my:(a.y+b.y)/2,scale,x,y,moved:true};lastTap=null}
  else if(p.length)gesture={start:p[0],x,y,moved,swipeEligible:!moved&&!zoomed()};else gesture=null;
 }
 on(viewport,'pointerdown',e=>{
  if(!ready()||(e.pointerType==='mouse'&&e.button!==0)||points.size>=2)return;
  lastPointer=e.pointerType;viewport.focus({preventScroll:true});points.set(e.pointerId,point(e));
  try{viewport.setPointerCapture(e.pointerId)}catch{}begin(points.size>1);viewport.classList.add('siv-dragging');
 });
 on(viewport,'pointermove',e=>{
  if(!points.has(e.pointerId)||!gesture)return;points.set(e.pointerId,point(e));const p=[...points.values()];
  if(p.length>=2&&gesture.pinch){
   const a=p[0],b=p[1],next=clamp(gesture.scale*Math.hypot(b.x-a.x,b.y-a.y)/gesture.d,minimum(),maximum());
   x=(a.x+b.x)/2-(gesture.mx-gesture.x)*next/gesture.scale;y=(a.y+b.y)/2-(gesture.my-gesture.y)*next/gesture.scale;
   scale=next;mode='custom';suppressUntil=Date.now()+600;
  }else if(!gesture.pinch){
   const dx=p[0].x-gesture.start.x,dy=p[0].y-gesture.start.y;if(Math.hypot(dx,dy)>5)gesture.moved=true;
   if(gesture.moved){x=gesture.x+dx;y=gesture.y+dy;lastTap=null;suppressUntil=Date.now()+600}
  }
  bounds();schedule();
 });
 function end(e){
  if(!points.has(e.pointerId))return;
  const finishPoint=point(e),swipe=e.type==='pointerup'&&points.size===1&&gesture?.swipeEligible&&gesture.moved&&Math.abs(finishPoint.x-gesture.start.x)>Math.max(60,w*.14)&&Math.abs(finishPoint.x-gesture.start.x)>Math.abs(finishPoint.y-gesture.start.y)*1.6?Math.sign(gesture.start.x-finishPoint.x):0;
  const tap=e.type==='pointerup'&&points.size===1&&gesture&&!gesture.moved;points.delete(e.pointerId);
  try{if(viewport.hasPointerCapture(e.pointerId))viewport.releasePointerCapture(e.pointerId)}catch{}
  if(tap&&e.pointerType!=='mouse'){
   const now=Date.now();
   if(lastTap&&now-lastTap.time<360&&Math.hypot(e.clientX-lastTap.x,e.clientY-lastTap.y)<32){suppressUntil=now+600;lastTap=null;doubleZoom(e);e.preventDefault()}
   else lastTap={time:now,x:e.clientX,y:e.clientY};
  }else if(!tap)lastTap=null;
  if(points.size)begin(true);else{gesture=null;viewport.classList.remove('siv-dragging')}
  if(swipe&&e.pointerType!=='mouse'){suppressUntil=Date.now()+600;options.onStep?.(swipe);}
 }
 on(viewport,'pointerup',end);on(viewport,'pointercancel',end);on(viewport,'lostpointercapture',end);
 on(viewport,'click',e=>{e.stopPropagation();if(Date.now()<suppressUntil){e.preventDefault();return}if(lastPointer!=='mouse')options.onTap?.();else options.onChange?.()});
 on(image,'load',refresh);on(image,'error',()=>{nw=nh=0;schedule()});
 const observer=typeof ResizeObserver==='function'?new ResizeObserver(refresh):null;observer?.observe(viewport);on(window,'resize',refresh);refresh();
 return {
  image,viewport,refresh,reset,rotate,
  handleKey(e){
   if(!ready()||e.ctrlKey||e.metaKey||e.altKey)return false;
   const k=e.key;
   if(k.toLowerCase()==='r')rotate();else if(k==='+'||k==='=')zoom(scale*1.25);else if(k==='-'||k==='_')zoom(scale/1.25);else if(k==='0')reset();else if(k==='1'){x=y=0;zoom(1)}
   else if(zoomed()&&['ArrowLeft','ArrowRight','ArrowUp','ArrowDown'].includes(k)){
    const d=e.shiftKey?160:64;if(k==='ArrowLeft')x+=d;if(k==='ArrowRight')x-=d;if(k==='ArrowUp')y+=d;if(k==='ArrowDown')y-=d;bounds();schedule();
   }else return false;
   e.preventDefault();return true;
  },
  destroy(){
   if(dead)return;dead=true;abort.abort();observer?.disconnect();if(frame)cancelAnimationFrame(frame);
   for(const id of points.keys())try{if(viewport.hasPointerCapture(id))viewport.releasePointerCapture(id)}catch{}points.clear();
   if(savedStyle===null)image.removeAttribute('style');else image.setAttribute('style',savedStyle);
   if(savedDrag===null)image.removeAttribute('draggable');else image.setAttribute('draggable',savedDrag);
   image.remove();viewport.remove();tools.remove();host.classList.remove('viewer-image-stage');shell?.classList.remove('viewer-image-active','viewer-image-zoomed');
  }
 };
}
window.ShnasImageViewer={create,fitScale};
})();
