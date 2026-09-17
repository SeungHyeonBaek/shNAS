// The secure-folder gallery positions its cards absolutely inside a virtual
// track. That only works if the cards actually compute to position:absolute, and
// a theme layer once overrode it with a higher-specificity position:relative --
// inline left/top then offset each card from its in-flow position instead of
// placing it, so a grid of thumbnails rendered as a diagonal staircase and only
// the first few landed in the viewport that drives thumbnail loading.
//
// The stylesheets are loaded in production order in a real engine, because this
// is a cascade problem: parsing the CSS or asserting on source text would not
// reproduce it.
const http=require('http');
const fs=require('fs');
const path=require('path');
const {spawn}=require('child_process');
const WebSocket=require('/usr/share/nodejs/ws');

const WEB=path.resolve(__dirname,'..','web');
const TYPES={'.html':'text/html; charset=utf-8','.css':'text/css; charset=utf-8','.js':'text/javascript; charset=utf-8'};
let failures=0,checks=0;
function check(name,pass,detail){
 checks++;
 if(pass)return;
 failures++;
 console.log('FAIL '+name+(detail===undefined?'':' :: '+JSON.stringify(detail)));
}

// Geometry mirrors vaultGalleryMetrics: three columns, card width plus gap.
const COLUMNS=3,CARD_WIDTH=200,CARD_HEIGHT=242,GAP=12,COUNT=24;
const PAGE=[
 '<!doctype html><html lang="ko"><head><meta charset="utf-8">',
 '<link rel="stylesheet" href="/assets/app.css">',
 '<link rel="stylesheet" href="/assets/shnas-polish.css">',
 '<link rel="stylesheet" href="/assets/shnas-refine.css">',
 '</head><body><main><div class="workspace">',
 '<div id="fileList" class="file-list media-gallery media-gallery-virtual">',
 '<div class="media-gallery-track" id="track"></div>',
 '</div></div></main><script>',
 'const COLUMNS='+COLUMNS+',CARD_WIDTH='+CARD_WIDTH+',CARD_HEIGHT='+CARD_HEIGHT+',GAP='+GAP+',COUNT='+COUNT+';',
 'const ROW_HEIGHT=CARD_HEIGHT+GAP;',
 'const track=document.getElementById("track");',
 'track.style.height=(Math.ceil(COUNT/COLUMNS)*ROW_HEIGHT-GAP)+"px";',
 'let markup="";',
 'for(let index=0;index<COUNT;index++){',
 ' const row=Math.floor(index/COLUMNS),column=index%COLUMNS;',
 ' markup+="<button class=\\"media-card\\" style=\\"left:"+(column*(CARD_WIDTH+GAP))+"px;top:"+(row*ROW_HEIGHT)+"px;width:"+CARD_WIDTH+"px;height:"+CARD_HEIGHT+"px\\"><span class=\\"media-loading\\">x</span><b>c"+index+"</b></button>";',
 '}',
 'track.innerHTML=markup;',
 'window.galleryProbe=function(){',
 ' const cards=[...document.querySelectorAll(".media-card")];',
 ' const boxes=cards.map(card=>card.getBoundingClientRect());',
 ' const viewportHeight=window.innerHeight;',
 ' const rowKeys=new Set(boxes.map(box=>Math.round(box.top)));',
 ' const firstRowTop=Math.round(boxes[0].top);',
 ' const cardsInFirstRow=boxes.filter(box=>Math.round(box.top)===firstRowTop).length;',
 ' let overlaps=0;',
 ' for(let a=0;a<boxes.length;a++)for(let b=a+1;b<boxes.length;b++){',
 '  const one=boxes[a],two=boxes[b];',
 '  if(one.left<two.right-1&&two.left<one.right-1&&one.top<two.bottom-1&&two.top<one.bottom-1)overlaps++;',
 ' }',
 ' const trackBox=track.getBoundingClientRect();',
 ' const lowest=Math.max(...boxes.map(box=>box.bottom));',
 ' return JSON.stringify({',
 '  position:getComputedStyle(cards[0]).position,',
 '  hostDisplay:getComputedStyle(document.getElementById("fileList")).display,',
 '  trackPosition:getComputedStyle(track).position,',
 '  rows:rowKeys.size,expectedRows:Math.ceil(COUNT/COLUMNS),',
 '  cardsInFirstRow,expectedColumns:COLUMNS,',
 '  inFirstViewport:boxes.filter(box=>box.top<viewportHeight&&box.bottom>0).length,',
 '  overlaps,overflowsTrackBy:Math.round(lowest-trackBox.bottom),',
 '  transform:getComputedStyle(cards[0]).transform',
 ' });',
 '};',
 '</script></body></html>'
].join('');

function serve(){
 return new Promise(resolve=>{
  const server=http.createServer((request,response)=>{
   let name=decodeURIComponent(new URL(request.url,'http://x').pathname);
   if(name==='/gallery'){response.writeHead(200,{'content-type':TYPES['.html']});response.end(PAGE);return}
   if(name.startsWith('/assets/'))name=name.slice('/assets'.length);
   const file=path.join(WEB,path.normalize(name).replace(/^([.][.][/\\])+/,''));
   if(!file.startsWith(WEB)||!fs.existsSync(file)||!fs.statSync(file).isFile()){response.writeHead(404);response.end('no');return}
   response.writeHead(200,{'content-type':TYPES[path.extname(file)]||'application/octet-stream'});
   fs.createReadStream(file).pipe(response);
  });
  server.listen(0,'127.0.0.1',()=>resolve(server));
 });
}
async function endpoint(port){
 for(let attempt=0;attempt<60;attempt++){
  try{
   const info=await new Promise((resolve,reject)=>{
    const request=http.get({host:'127.0.0.1',port,path:'/json/version'},res=>{
     let body='';res.on('data',chunk=>body+=chunk);res.on('end',()=>resolve(JSON.parse(body)));
    });
    request.on('error',reject);
   });
   if(info.webSocketDebuggerUrl)return info.webSocketDebuggerUrl;
  }catch{}
  await new Promise(resolve=>setTimeout(resolve,500));
 }
 throw new Error('devtools-unavailable');
}

(async()=>{
 const server=await serve();
 const origin='http://127.0.0.1:'+server.address().port;
 const port=9421;
 const chrome=spawn('/snap/bin/chromium',['--headless=new','--no-sandbox','--disable-gpu','--disable-dev-shm-usage','--remote-debugging-port='+port,'--user-data-dir=/tmp/r157-gallery-profile','--window-size=1440,900','about:blank'],{stdio:['ignore','pipe','pipe']});
 let socket=null;
 try{
  socket=new WebSocket(await endpoint(port),{perMessageDeflate:false,maxPayload:256*1024*1024});
  const pending=new Map();let id=0,session='';
  socket.on('message',raw=>{
   const message=JSON.parse(raw);
   if(message.id&&pending.has(message.id)){
    const entry=pending.get(message.id);pending.delete(message.id);
    message.error?entry.reject(new Error(message.error.message)):entry.resolve(message.result);
   }
  });
  await new Promise((resolve,reject)=>{socket.on('open',resolve);socket.on('error',reject)});
  const send=(method,params,useSession)=>new Promise((resolve,reject)=>{
   const next=++id;pending.set(next,{resolve,reject});
   const frame={id:next,method,params:params||{}};
   if(useSession!==false&&session)frame.sessionId=session;
   socket.send(JSON.stringify(frame));
  });
  const {targetId}=await send('Target.createTarget',{url:'about:blank'},false);
  const {sessionId}=await send('Target.attachToTarget',{targetId,flatten:true},false);
  session=sessionId;
  await send('Runtime.enable');await send('Page.enable');
  // The gallery is a desktop pointer case; headless reports hover:none.
  await send('Emulation.setEmulatedMedia',{features:[
   {name:'hover',value:'hover'},{name:'pointer',value:'fine'},{name:'any-hover',value:'hover'}
  ]});
  await send('Page.navigate',{url:origin+'/gallery'});
  await new Promise(resolve=>setTimeout(resolve,2200));
  const evaluate=async expression=>{
   const result=await send('Runtime.evaluate',{expression,awaitPromise:true,returnByValue:true});
   return result&&result.result?JSON.parse(result.result.value):null;
  };
  const layout=await evaluate('window.galleryProbe()');

  // The contract the virtualizer depends on.
  check('cards-are-absolutely-positioned',layout&&layout.position==='absolute',layout&&layout.position);
  check('track-is-the-containing-block',layout&&layout.trackPosition==='relative',layout&&layout.trackPosition);
  check('virtual-host-is-not-a-grid',layout&&layout.hostDisplay==='block',layout&&layout.hostDisplay);

  // The symptoms: a staircase instead of a grid.
  check('rows-match-the-row-count',layout&&layout.rows===layout.expectedRows,layout);
  check('first-row-is-full',layout&&layout.cardsInFirstRow===layout.expectedColumns,layout);
  check('cards-do-not-overlap',layout&&layout.overlaps===0,layout&&layout.overlaps);
  check('cards-stay-inside-the-track',layout&&layout.overflowsTrackBy<=2,layout&&layout.overflowsTrackBy);

  // Thumbnails load viewport-first, so a broken layout also starves loading.
  check('viewport-holds-a-full-grid',layout&&layout.inFirstViewport>=COLUMNS*2,layout&&layout.inFirstViewport);

  // A hover transform would fight the inline offsets during scrolling.
  check('no-transform-on-positioned-cards',layout&&(layout.transform==='none'||layout.transform===''),layout&&layout.transform);
 }finally{
  try{socket?.close()}catch{}
  try{chrome.kill('SIGKILL')}catch{}
  server.close();
 }
 console.log((failures?'GALLERY_LAYOUT_FAIL ':'GALLERY_LAYOUT_OK ')+(checks-failures)+'/'+checks+' checks');
 process.exit(failures?1:0);
})().catch(error=>{console.log('GALLERY_LAYOUT_ERROR '+error.message);process.exit(1)});
