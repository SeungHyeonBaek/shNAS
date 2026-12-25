/* r300: photos on a map. The outlines of the world come from this NAS (world-map-r300.json), and the server
   says which photos lie in the part that is shown, so no map service learns where anybody has been. */
(()=>{'use strict';
const text=(ko,en)=>document.documentElement.lang.startsWith('ko')?ko:en;
const el=(tag,name='',content='')=>{const node=document.createElement(tag);if(name)node.className=name;if(content)node.textContent=content;if(tag==='button')node.type='button';return node;};
const clamp=(value,least,most)=>Math.max(least,Math.min(most,value));
// The outlines are coarse (1:10 million), so there is nothing to see any closer than CLOSEST, and the
// map goes no closer than REGION by itself.
const TILE=256,CLOSEST=11,REGION=9.5,EDGE=85.05;
/* Places are kept as on a Mercator map that is 1 wide and 1 high, with zero in the north west. */
const eastOf=longitude=>(longitude+180)/360;
const southOf=latitude=>(1-Math.asinh(Math.tan(clamp(latitude,-EDGE,EDGE)*Math.PI/180))/Math.PI)/2;
const latitudeOf=south=>Math.atan(Math.sinh(Math.PI*(1-2*south)))*180/Math.PI;

let world=null;
/* From far away most points of a line fall on the same dot of the screen. So there are three versions of each
   line, and STEPS says how far apart the points of each are; the last one has them all. */
const STEPS=[.0008,.0001,0];
function thinner(points,step){
 if(!step)return points;
 const kept=[points[0],points[1]];
 for(let i=2;i<points.length;i+=2)if(i===points.length-2||Math.abs(points[i]-kept.at(-2))+Math.abs(points[i+1]-kept.at(-1))>=step)kept.push(points[i],points[i+1]);
 return Float64Array.from(kept);
}
/** The outlines, once for all maps: for each line its points and the box around them. */
function outlines(){
 world??=fetch('/assets/world-map-r300.json?v=20261225-r300-map').then(answer=>{if(!answer.ok)throw Error('no outlines');return answer.json();}).then(data=>{
  const line=steps=>{
   const points=new Float64Array(steps.length);let x=0,y=0,west=1,north=1,east=0,south=0;
   for(let i=0;i<steps.length;i+=2){x+=steps[i];y+=steps[i+1];const a=points[i]=eastOf(x/data.per_degree),b=points[i+1]=southOf(y/data.per_degree);west=Math.min(west,a);east=Math.max(east,a);north=Math.min(north,b);south=Math.max(south,b);}
   return {versions:STEPS.map(step=>thinner(points,step)),west,north,east,south};
  };
  return {land:data.land.map(line),lakes:data.lakes.map(line),borders:data.borders.map(line)};
 });
 world.catch(()=>{world=null;});
 return world;
}

/** Puts a map into `host`. `show({area,name,name_ko})` gets the photos somebody wants to see; `start` is an
    area as `west,south,east,north`, or nothing for all photos. */
function open(host,{start='',show}){
 const abort=new AbortController(),options={signal:abort.signal,sessionGeneration},space=scope;
 const map=el('div','photo-map'),canvas=document.createElement('canvas'),layer=el('div','map-photos'),bar=el('div','map-bar'),here=el('button','lime map-here'),none=el('p','map-none');
 const pen=canvas.getContext('2d'),cards=new Map(),fingers=new Map();
 let shapes=null,answer={groups:[],cities:[],total:0},width=0,height=0,x=.5,y=.4,zoom=1,frame=0,timer=0,asked=null,ready=false,looked=false,moving=0,whole=null,trouble='',note='';
 map.tabIndex=0;map.setAttribute('role','group');map.setAttribute('aria-label',text('사진 지도. 화살표로 움직이고 더하기와 빼기로 확대합니다.','Map of photos. Arrows move it, plus and minus zoom.'));
 canvas.setAttribute('aria-hidden','true');here.hidden=true;none.setAttribute('role','status');
 const tool=(label,sign,action)=>{const node=el('button','map-tool',sign);node.setAttribute('aria-label',label);node.addEventListener('click',action);return node;};
 bar.append(tool(text('확대','Zoom in'),'+',()=>glide(x,y,zoom+1)),tool(text('축소','Zoom out'),'−',()=>glide(x,y,zoom-1)));
 map.append(canvas,layer,none,bar,here,el('small','map-source','Natural Earth · GeoNames'));host.replaceChildren(map);

 const scale=()=>TILE*2**zoom;
 // The map goes round the world; the part nearest to the middle counts.
 const near=east=>east-Math.round(east-x);
 function settle(){
  // No further out than the poles.
  zoom=clamp(zoom,Math.max(0,Math.log2(height/TILE)),CLOSEST);
  const half=height/2/scale();y=clamp(y,Math.min(.5,half),Math.max(.5,1-half));x-=Math.floor(x);
 }
 function trace(lines,smallest,offset){
  const size=scale(),left=x-width/2/size-offset,top=y-height/2/size,right=left+width/size,bottom=top+height/size,version=STEPS.findIndex(step=>step*size<1.3);
  for(const line of lines){
   if(line.east<left||line.west>right||line.south<top||line.north>bottom||Math.max(line.east-line.west,line.south-line.north)*size<smallest)continue;
   const points=line.versions[version];let lastX=(points[0]-left)*size,lastY=(points[1]-top)*size;pen.moveTo(lastX,lastY);
   for(let i=2;i<points.length;i+=2){
    const nextX=(points[i]-left)*size,nextY=(points[i+1]-top)*size;
    if(Math.abs(nextX-lastX)+Math.abs(nextY-lastY)<1.2&&i<points.length-2)continue;
    pen.lineTo(nextX,nextY);lastX=nextX;lastY=nextY;
   }
  }
 }
 function draw(){
  frame=0;if(!map.isConnected||!width)return;
  const look=getComputedStyle(map),ink=name=>look.getPropertyValue(name).trim(),ratio=Math.min(2,window.devicePixelRatio||1);
  if(canvas.width!==Math.round(width*ratio)||canvas.height!==Math.round(height*ratio)){canvas.width=Math.round(width*ratio);canvas.height=Math.round(height*ratio);}
  pen.setTransform(ratio,0,0,ratio,0,0);pen.fillStyle=ink('--map-sea');pen.fillRect(0,0,width,height);
  if(shapes){
   const half=width/2/scale(),copies=[];for(let copy=Math.floor(x-half);copy<=Math.floor(x+half);copy++)copies.push(copy);
   pen.lineJoin='round';
   const layerOf=(lines,smallest,fill,stroke,thick)=>{pen.beginPath();for(const copy of copies)trace(lines,smallest,copy);if(fill){pen.fillStyle=ink(fill);pen.fill('evenodd');}pen.strokeStyle=ink(stroke);pen.lineWidth=thick;pen.stroke();};
   layerOf(shapes.land,1.5,'--map-land','--map-shore',1);
   if(zoom>3)layerOf(shapes.lakes,3,'--map-sea','--map-shore',.75);
   if(zoom>1.5)layerOf(shapes.borders,2,'','--map-border',1);
  }
  const size=scale();
  pen.font=`600 12px ${look.fontFamily}`;pen.textBaseline='middle';pen.lineWidth=3;pen.strokeStyle=ink('--map-land');pen.fillStyle=ink('--map-name');
  // Pictures first, then the largest cities: a name that would run into one of them is left out.
  const taken=answer.groups.map(group=>{const left=(near(group.x)-x)*size+width/2,top=(group.y-y)*size+height/2;return [left-30,top-30,left+34,top+30];});
  for(const city of answer.cities){
   const left=(near(city.x)-x)*size+width/2,top=(city.y-y)*size+height/2;if(left<-120||left>width+20||top<-10||top>height+10)continue;
   const box=[left-6,top-9,left+13+pen.measureText(text(city.name_ko,city.name)).width,top+9];
   if(taken.some(other=>box[0]<other[2]&&box[2]>other[0]&&box[1]<other[3]&&box[3]>other[1]))continue;taken.push(box);
   pen.beginPath();pen.arc(left,top,2.5,0,7);pen.fill();const name=text(city.name_ko,city.name);pen.strokeText(name,left+7,top);pen.fillText(name,left+7,top);
  }
  for(const group of answer.groups){
   const left=(near(group.x)-x)*size+width/2,top=(group.y-y)*size+height/2;
   group.card.hidden=left<-40||left>width+40||top<-40||top>height+40;group.card.style.transform=`translate(${left.toFixed(1)}px,${top.toFixed(1)}px)`;
  }
 }
 const redraw=()=>{frame||=requestAnimationFrame(draw);};
 /** What the screen shows, for the server. */
 function area(){
  const size=scale(),halfWide=width/2/size,top=y-height/2/size,bottom=y+height/2/size;
  const side=east=>((east-Math.floor(east))*360-180).toFixed(6);
  const sides=halfWide>=.5?['-180','180']:[side(x-halfWide),side(x+halfWide)];
  return [sides[0],bottom>=.9999?'-90':latitudeOf(bottom).toFixed(6),sides[1],top<=.0001?'90':latitudeOf(top).toFixed(6)].join(',');
 }
 async function ask(everything=false){
  asked?.abort();const mine=asked=new AbortController(),part=everything?'':area();
  abort.signal.addEventListener('abort',()=>mine.abort(),{once:true,signal:mine.signal});
  try{
   const data=await json('/api/v2/media/map?'+new URLSearchParams({scope:space,zoom:zoom.toFixed(2),...(part?{area:part}:{})}),{...options,signal:mine.signal});
   if(asked!==mine||!map.isConnected)return null;
   const place=item=>Number.isFinite(item?.latitude)&&Number.isFinite(item.longitude)&&typeof item.name==='string'&&typeof item.name_ko==='string'?{...item,x:eastOf(item.longitude),y:southOf(item.latitude)}:null;
   const groups=(Array.isArray(data?.groups)?data.groups:[]).map(place).filter(item=>item&&typeof item.cover==='string'&&Number.isSafeInteger(item.count)&&Array.isArray(item.area)&&item.area.length===4&&item.area.every(Number.isFinite));
   return {groups,whole:Array.isArray(data?.area)&&data.area.length===4&&data.area.every(Number.isFinite)?data.area:null,cities:(Array.isArray(data?.cities)?data.cities:[]).map(place).filter(Boolean),total:Number.isSafeInteger(data?.total)?data.total:0,part};
  }catch(error){if(error.name==='AbortError'||!map.isConnected)return null;throw error;}
 }
 /** Asks again a moment after the map stopped moving. */
 function later(wait=160){if(!ready)return;clearTimeout(timer);timer=setTimeout(()=>void refresh(),wait);}
 async function refresh(){
  if(!map.isConnected)return close();
  // Hidden behind the list of cities. It asks when it is seen again.
  if(!width||!height)return;
  if(!shapes)void land();
  try{
   if(!looked&&await look())return;
   const next=await ask();if(!next)return;
   const known=new Set();for(const group of next.groups){group.card=card(group);known.add(group.cover);}
   for(const [cover,node] of cards)if(!known.has(cover)){node.remove();cards.delete(cover);}
   answer=next;
   here.hidden=!next.total;here.textContent=text(`이 화면의 사진 ${next.total.toLocaleString()}개 보기`,`Show the ${next.total.toLocaleString()} photos here`);
   say(next.total?'':text('이 화면에는 사진이 없습니다.','There are no photos here.'));redraw();
  }catch(error){here.hidden=true;say(error.message);}
 }
 /** What there is to say about the photos; that the map itself is missing comes first. */
 function say(message){note=message;none.textContent=trouble||note;none.hidden=!none.textContent;}
 /** The outlines. When they do not come, the photos are there all the same, and the next move tries again. */
 async function land(){try{shapes=await outlines();trouble='';say(note);redraw();}catch{trouble=text('지도를 불러오지 못했습니다.','The map could not be loaded.');say(note);}}
 /** The picture that stands for a group. One that stays keeps its picture, so nothing blinks. */
 function card(group){
  let node=cards.get(group.cover);
  if(!node){
   node=el('button','map-photo');const image=new Image(),source='/api/v2/files/thumbnail?'+new URLSearchParams({scope:space,path:group.cover,v:String(group.newest)});
   image.alt='';image.decoding='async';image.draggable=false;
   // A busy server makes the picture a moment later.
   let tries=0;image.addEventListener('error',()=>{if(++tries>3||!image.isConnected){image.remove();return;}setTimeout(()=>{image.src=source+'&try='+tries;},tries*1500);});
   image.src=source;node.append(image,el('b'));cards.set(group.cover,node);layer.append(node);
   node.addEventListener('click',()=>enter(node.group));
   node.addEventListener('focus',()=>{if(node.matches(':focus-visible')&&!node.hidden)reveal(node.group);});
  }
  node.group=group;node.querySelector('b').textContent=group.count>1?group.count.toLocaleString():'';
  const name=text(group.name_ko,group.name);
  node.title=name;node.setAttribute('aria-label',text(`${name||'지도'}, 사진 ${group.count.toLocaleString()}개`,`${name||'Map'}, ${group.count.toLocaleString()} photos`));
  return node;
 }
 /** Closer to a group, or its photos when they are all in one place. */
 function enter(group){
  if(moving>6)return;
  const fit=around(group.area);
  if(group.count>1&&zoom<REGION-.4)glide(fit.x,fit.y,clamp(zoom+1,fit.zoom,REGION));
  else choose(group.area.join(','),group);
 }
 function choose(part,place={}){show({id:0,area:part,name:place.name||'Map',name_ko:place.name_ko||'지도'});}
 function reveal(group){const size=scale(),left=(near(group.x)-x)*size,top=(group.y-y)*size;if(Math.abs(left)>width/2-30||Math.abs(top)>height/2-30)glide(group.x,group.y,zoom);}
 /** Where the map must be to show an area with some room around it. */
 function around([west,south,east,north]){
  const across=eastOf(east)-eastOf(west),wide=across<0?across+1:across,high=southOf(south)-southOf(north);
  const fits=Math.min(Math.log2(width*.7/TILE/Math.max(wide,1e-9)),Math.log2(height*.6/TILE/Math.max(high,1e-9)));
  return {x:eastOf(west)+wide/2,y:southOf(north)+high/2,zoom:clamp(fits,0,REGION)};
 }
 let gliding=0;
 function glide(toX,toY,toZoom){
  cancelAnimationFrame(gliding);const from={x,y,zoom},goal=x+(toX-x-Math.round(toX-x)),begin=performance.now();
  if(matchMedia('(prefers-reduced-motion: reduce)').matches){x=goal;y=toY;zoom=toZoom;settle();redraw();later(0);return;}
  const step=now=>{
   const t=clamp((now-begin)/260,0,1),ease=1-(1-t)**3;
   zoom=from.zoom+(clamp(toZoom,0,CLOSEST)-from.zoom)*ease;
   // While it zooms, the goal must come closer on the screen all the time, not on the globe.
   const rest=t===1?0:(1-ease)*2**(from.zoom-zoom);x=goal-(goal-from.x)*rest;y=toY-(toY-from.y)*rest;
   settle();redraw();if(t<1)gliding=requestAnimationFrame(step);else later(0);
  };
  gliding=requestAnimationFrame(step);
 }
 /** Zooms, while the point under the finger or the pointer stays where it is. */
 function zoomAt(left,top,by){
  const size=scale(),east=x+(left-width/2)/size,south=y+(top-height/2)/size;zoom+=by;settle();
  const next=scale();x=east-(left-width/2)/next;y=south-(top-height/2)/next;settle();redraw();later();
 }
 const at=event=>{const box=map.getBoundingClientRect();return [event.clientX-box.left,event.clientY-box.top];};
 const on=(type,action,more={})=>map.addEventListener(type,action,{signal:abort.signal,...more});
 on('pointerdown',event=>{
  if(event.button||event.target.closest('.map-bar,.map-here'))return;
  // Whoever stops the map on its way sees another part than the answer was for.
  cancelAnimationFrame(gliding);later();
  fingers.delete(event.pointerId);if(!fingers.size)moving=0;fingers.set(event.pointerId,at(event));
 });
 on('pointermove',event=>{
  const last=fingers.get(event.pointerId);if(!last)return;
  // The button went up outside of the map.
  if(!event.buttons){fingers.delete(event.pointerId);moving=0;return;}
  const now=at(event),others=[...fingers].filter(([id])=>id!==event.pointerId);
  moving+=Math.hypot(now[0]-last[0],now[1]-last[1]);
  // From here on it is not a click. Taking hold of the pointer earlier would take the click from a picture.
  if(moving>6&&!map.hasPointerCapture(event.pointerId))map.setPointerCapture(event.pointerId);
  fingers.set(event.pointerId,now);
  const share=others.length?.5:1,size=scale();x-=(now[0]-last[0])*share/size;y-=(now[1]-last[1])*share/size;settle();
  if(others.length){const other=others[0][1],before=Math.hypot(last[0]-other[0],last[1]-other[1]),after=Math.hypot(now[0]-other[0],now[1]-other[1]);if(before>10&&after>10)zoomAt((now[0]+other[0])/2,(now[1]+other[1])/2,Math.log2(after/before));}
  redraw();later();
 });
 for(const type of ['pointerup','pointercancel','lostpointercapture'])on(type,event=>{
  // A finger belongs to the picture under it until the map takes hold of it; that is not its end.
  if(type==='lostpointercapture'&&event.target!==map)return;
  fingers.delete(event.pointerId);if(!fingers.size)setTimeout(()=>{moving=0;});
 });
 on('wheel',event=>{event.preventDefault();cancelAnimationFrame(gliding);const [left,top]=at(event),lines=event.deltaMode?event.deltaY*30:event.deltaY;zoomAt(left,top,clamp(-lines/(event.ctrlKey?100:300),-1,1));},{passive:false});
 on('dblclick',event=>{if(event.target.closest('button'))return;const [left,top]=at(event),size=scale();glide(x+(left-width/2)/size/2,y+(top-height/2)/size/2,zoom+1);});
 on('keydown',event=>{
  if(event.target!==map||event.ctrlKey||event.metaKey||event.altKey)return;
  const by={ArrowLeft:[-1,0],ArrowRight:[1,0],ArrowUp:[0,-1],ArrowDown:[0,1]}[event.key],closer={'+':1,'=':1,'-':-1,'_':-1}[event.key];
  if(!by&&!closer)return;event.preventDefault();
  if(by)glide(x+by[0]*width/3/scale(),y+by[1]*height/3/scale(),zoom);else glide(x,y,zoom+closer);
 });
 here.addEventListener('click',()=>choose(answer.part));

 const sized=new ResizeObserver(()=>{
  if(!map.isConnected)return close();
  width=map.clientWidth;height=map.clientHeight;if(!width||!height)return;
  settle();redraw();if(ready)later();else if(whole)fit();
 });
 sized.observe(map);
 // Colours change with the theme.
 const themed=new MutationObserver(redraw);themed.observe(document.documentElement,{attributes:true,attributeFilter:['data-theme']});
 function close(){abort.abort();sized.disconnect();themed.disconnect();clearTimeout(timer);cancelAnimationFrame(frame);cancelAnimationFrame(gliding);}
 /** The first look: all photos, or the part that was open before. Until then a new size changes nothing else. */
 function fit(){ready=false;if(!width||!height)return;const first=around(whole);x=first.x;y=first.y;zoom=first.zoom;settle();redraw();ready=true;later(0);}
 /** Where the photos are, and whether the map went there. When it fails, the next question begins with it. */
 async function look(){
  if(start)whole=start.split(',').map(Number);
  else{const all=await ask(true);if(!all||!map.isConnected)return true;whole=all.whole;}
  looked=true;if(whole)fit();return Boolean(whole);
 }
 async function begin(){
  say(text('지도를 불러오는 중…','Loading the map…'));void land();
  try{if(!await look()){ready=true;later(0);}}
  catch(error){if(!map.isConnected)return;say(error.message);ready=true;later(2000);}
 }
 void begin();
 return close;
}
window.ShNASPhotoMap=Object.freeze({open});
})();
