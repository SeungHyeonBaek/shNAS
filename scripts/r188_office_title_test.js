const http = require('http');
const fs = require('fs');
const path = require('path');
const {spawn} = require('child_process');
const WebSocket = require('/usr/share/nodejs/ws');

const WEB = path.resolve(__dirname, '..', 'web');
let checks = 0;
let failures = 0;
function check(name, pass, detail) {
  checks++;
  if (pass) return;
  failures++;
  console.log('FAIL ' + name + (detail === undefined ? '' : ' :: ' + JSON.stringify(detail)));
}
const PAGE = '<!doctype html><html lang="ko" data-theme="light"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><link rel="stylesheet" href="/assets/app.css?v=20260902-r188-office-title-scale"></head><body class="office-body"><header class="office-head"><button class="office-back">보관함으로</button><h1 id="officeTitle" class="office-title">매우 긴 기존 문서 제목 테스트 - 2026년 프로젝트 최종 검토본 및 공유용 문서 - 고객 전달용 - 수정본 - 최종본 - 정말 마지막본.docx</h1><p class="office-status">저장했습니다.</p><span class="badge">편집</span></header><div class="office-host"></div></body></html>';
function serve() {
  return new Promise(resolve => {
    const server = http.createServer((req,res) => {
      const u = new URL(req.url,'http://x');
      if (u.pathname === '/office-test') {res.writeHead(200,{'content-type':'text/html; charset=utf-8'});res.end(PAGE);return;}
      let name = decodeURIComponent(u.pathname);
      if (name.startsWith('/assets/')) name = name.slice('/assets'.length);
      const file = path.join(WEB, path.normalize(name).replace(/^([.][.][/\\])+/g,''));
      if (!file.startsWith(WEB) || !fs.existsSync(file) || !fs.statSync(file).isFile()) {res.writeHead(404);res.end('not found');return;}
      res.writeHead(200,{'content-type': path.extname(file)==='.css'?'text/css; charset=utf-8':'application/octet-stream'});
      fs.createReadStream(file).pipe(res);
    });
    server.listen(0,'127.0.0.1',()=>resolve(server));
  });
}
async function endpoint(port) {
  for (let i=0;i<50;i++) {
    try {
      const info=await new Promise((resolve,reject)=>{const r=http.get({host:'127.0.0.1',port,path:'/json/version'},x=>{let b='';x.on('data',c=>b+=c);x.on('end',()=>resolve(JSON.parse(b)))});r.on('error',reject)});
      if (info.webSocketDebuggerUrl) return info.webSocketDebuggerUrl;
    } catch {}
    await new Promise(r=>setTimeout(r,150));
  }
  throw new Error('devtools-unavailable');
}
(async()=>{
  const officeHtml=fs.readFileSync(path.join(WEB,'office.html'),'utf8');
  const indexHtml=fs.readFileSync(path.join(WEB,'index.html'),'utf8');
  const release=indexHtml.match(/<meta\s+name=["']shnas-release["']\s+content=["']([^"']+)["']/i)?.[1]||'';
  const escapedRelease=release.replace(/[.*+?^${}()|[\]\\]/g,'\\$&');
  check('versioned-app-css',Boolean(release)&&new RegExp(`/assets/app\\.css\\?v=[^"'\\s]*${escapedRelease}`).test(officeHtml));
  const server=await serve();
  const origin='http://127.0.0.1:'+server.address().port;
  const port=9438;
  const chrome=spawn('/snap/bin/chromium',['--headless=new','--no-sandbox','--disable-gpu','--disable-dev-shm-usage','--remote-debugging-port='+port,'--user-data-dir=/tmp/r188-office-title-profile','about:blank'],{stdio:['ignore','pipe','pipe']});
  let socket;
  try {
    socket=new WebSocket(await endpoint(port),{perMessageDeflate:false});
    const pending=new Map(); let id=0; let session='';
    socket.on('message',raw=>{const m=JSON.parse(raw);if(!m.id||!pending.has(m.id))return;const p=pending.get(m.id);pending.delete(m.id);m.error?p.reject(new Error(m.error.message)):p.resolve(m.result)});
    await new Promise((resolve,reject)=>{socket.on('open',resolve);socket.on('error',reject)});
    const send=(method,params={},withSession=true)=>new Promise((resolve,reject)=>{const n=++id;pending.set(n,{resolve,reject});const frame={id:n,method,params};if(withSession&&session)frame.sessionId=session;socket.send(JSON.stringify(frame))});
    const targets=await send('Target.getTargets',{},false); const target=targets.targetInfos.find(t=>t.type==='page');
    session=(await send('Target.attachToTarget',{targetId:target.targetId,flatten:true},false)).sessionId;
    await send('Page.enable'); await send('Runtime.enable');
    async function inspect(width,height,expectedFont) {
      await send('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile:width<=600});
      await send('Page.navigate',{url:origin+'/office-test'});
      await new Promise(r=>setTimeout(r,450));
      const out=await send('Runtime.evaluate',{returnByValue:true,expression:`(()=>{const e=document.querySelector('#officeTitle');const c=getComputedStyle(e);const h=document.querySelector('.office-head').getBoundingClientRect();const r=e.getBoundingClientRect();return {font:c.fontSize,line:c.lineHeight,letter:c.letterSpacing,white:c.whiteSpace,overflow:c.overflow,textOverflow:c.textOverflow,titleH:r.height,headH:h.height,scrollW:e.scrollWidth,clientW:e.clientWidth}})()`});
      const v=out.result.value;
      check(width+'-font',v.font===expectedFont,v);
      check(width+'-nowrap',v.white==='nowrap',v);
      check(width+'-ellipsis',v.overflow==='hidden'&&v.textOverflow==='ellipsis',v);
      check(width+'-compact-title',v.titleH<22,v);
      check(width+'-compact-header',v.headH<56,v);
      if(width<=600)check(width+'-long-name-truncates',v.scrollW>v.clientW,v);
    }
    await inspect(1280,800,'13px');
    await inspect(390,844,'12px');
  } finally {
    if (socket) socket.close();
    chrome.kill('SIGTERM');
    server.close();
  }
  if (failures) {console.log(`OFFICE_TITLE_FAIL ${failures}/${checks}`);process.exit(1)}
  console.log(`OFFICE_TITLE_OK ${checks}/${checks} checks`);
})().catch(e=>{console.error(e);process.exit(1)});
