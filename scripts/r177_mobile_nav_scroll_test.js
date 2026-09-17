// Mobile regression gate for the fixed navigation and document scrolling.
// Upload is no longer a navigation destination. The bottom bar stays at five
// destinations while a floating + button owns the upload menu above the bar.  The file virtualizer listens to
// window scroll, so this test also verifies that the page (not a nested panel)
// remains the scroll owner in a real Chromium engine.
const http = require('http');
const fs = require('fs');
const path = require('path');
const {spawn} = require('child_process');
const WebSocket = require('/usr/share/nodejs/ws');

const WEB = path.resolve(__dirname, '..', 'web');
const TYPES = {'.html': 'text/html; charset=utf-8', '.css': 'text/css; charset=utf-8', '.js': 'text/javascript; charset=utf-8'};
const ROWS = 48;
let checks = 0;
let failures = 0;
function check(name, pass, detail) {
  checks++;
  if (pass) return;
  failures++;
  console.log('FAIL ' + name + (detail === undefined ? '' : ' :: ' + JSON.stringify(detail)));
}

const PAGE = [
  '<!doctype html><html lang="ko" data-theme="light" data-custom-theme="default" data-platform="android-app">',
  '<head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">',
  '<link rel="stylesheet" href="/assets/app.css"><link rel="stylesheet" href="/assets/persona4-theme.css">',
  '<link rel="stylesheet" href="/assets/shnas-polish.css"><link rel="stylesheet" href="/assets/shnas-refine.css">',
  '<link rel="stylesheet" href="/assets/shnas-mobile-r195.css?v=20260903-r195-mobile-upload-fab-compact">',
  '</head><body class="polish-files-active drawer-open viewer-open viewer-maximised"><script>window.__assetReports=[];window.ShNASAndroid={reportAssetVersion:v=>window.__assetReports.push(v)}</script><div id="viewer" class="viewer hidden"></div><div id="scrim" hidden></div><div id="app" class="app">',
  '<aside class="rail" id="rail"></aside><main><header><h1>보관함</h1></header>',
  '<section id="filesPage" class="workspace"><div class="archive"><div class="archive-head"><h2>항목</h2></div>',
  '<div id="fileList" class="file-list">',
  Array.from({length: ROWS}, (_, index) => '<article class="file-row"><span></span><button class="file-name"><b>파일 ' + index + '</b></button><span class="size">1 MB</span><span></span></article>').join(''),
  '</div></div></section></main>',
  '<nav class="bottom">',
  '<button data-page="files"><span>보관함</span></button>',
  '<button data-page="calendar"><span>캘린더</span></button>',
  '<button data-page="trash"><span>휴지통</span></button>',
  '<button data-page="settings"><span>설정</span></button>',
  '<button data-page="admin"><span>관리</span></button>',
  '</nav>',
  '<button id="mobileUpload" class="mobile-upload-fab" aria-haspopup="menu" aria-expanded="false"><span>+</span></button>',
  '<script>document.getElementById("mobileUpload").onclick=function(){const m=document.createElement("div");m.id="rowMenu";m.className="row-menu";m.dataset.owner=String(Date.now());this.dataset.menuFor=m.dataset.owner;this.setAttribute("aria-expanded","true");m.innerHTML="<p class=\"row-menu-title\">업로드</p><div class=\"row-menu-items\"><button id=\"mobileUploadFiles\">파일 업로드</button><button id=\"mobileUploadFolder\">폴더 업로드</button><button id=\"mobileUploadMedia\">사진/동영상 업로드</button></div>";document.body.append(m);};</script>',
  '</div><script src="/assets/shnas-mobile-r195.js?v=20260903-r195-mobile-upload-fab-compact"></script></body></html>'
].join('');

function serve() {
  return new Promise(resolve => {
    const server = http.createServer((request, response) => {
      let name = decodeURIComponent(new URL(request.url, 'http://x').pathname);
      if (name === '/mobile' || name === '/mobile-persona4') {
        response.writeHead(200, {'content-type': TYPES['.html']});
        response.end(name === '/mobile-persona4' ? PAGE.replace('data-custom-theme="default"', 'data-custom-theme="persona4"') : PAGE);
        return;
      }
      if (name.startsWith('/assets/')) name = name.slice('/assets'.length);
      const file = path.join(WEB, path.normalize(name).replace(/^([.][.][/\\])+/g, ''));
      if (!file.startsWith(WEB) || !fs.existsSync(file) || !fs.statSync(file).isFile()) {
        response.writeHead(404);
        response.end('not found');
        return;
      }
      response.writeHead(200, {'content-type': TYPES[path.extname(file)] || 'application/octet-stream'});
      fs.createReadStream(file).pipe(response);
    });
    server.listen(0, '127.0.0.1', () => resolve(server));
  });
}

async function endpoint(port) {
  for (let attempt = 0; attempt < 60; attempt++) {
    try {
      const info = await new Promise((resolve, reject) => {
        const request = http.get({host: '127.0.0.1', port, path: '/json/version'}, response => {
          let body = '';
          response.on('data', chunk => body += chunk);
          response.on('end', () => resolve(JSON.parse(body)));
        });
        request.on('error', reject);
      });
      if (info.webSocketDebuggerUrl) return info.webSocketDebuggerUrl;
    } catch {}
    await new Promise(resolve => setTimeout(resolve, 250));
  }
  throw new Error('devtools-unavailable');
}

(async () => {
  const index = fs.readFileSync(path.join(WEB, 'index.html'), 'utf8');
  const sw = fs.readFileSync(path.join(WEB, 'sw.js'), 'utf8');
  const close = index.indexOf('</body></html>');
  const cssAt = index.indexOf('shnas-mobile-r195.css?v=20260903-r195-mobile-upload-fab-compact');
  const jsAt = index.indexOf('shnas-mobile-r195.js?v=20260903-r195-mobile-upload-fab-compact');
  const polishAt = index.indexOf('shnas-polish-r194.js?v=20260903-r194-mobile-upload-fab');
  check('r195-assets-inside-document', cssAt >= 0 && jsAt >= 0 && cssAt < close && jsAt < close, {cssAt, jsAt, close});
  check('r194-polish-inside-document', polishAt >= 0 && polishAt < close, {polishAt, close});
  const swVersion = sw.match(/const VERSION=['"]([^'"]+)['"]/);
  const appVersion = index.match(/\/assets\/app\.js\?v=([^'"&]+)/);
  check('service-worker-caches-current-shell', !!swVersion && swVersion[1].startsWith('shnas-shell-v') && !!appVersion && sw.includes(appVersion[1]) && sw.includes('SHELL'));
  const mobileCss = fs.readFileSync(path.join(WEB, 'shnas-mobile-r195.css'), 'utf8');
  const mobileJs = fs.readFileSync(path.join(WEB, 'shnas-mobile-r195.js'), 'utf8');
  const polishJs = fs.readFileSync(path.join(WEB, 'shnas-polish-r194.js'), 'utf8');
  check('r195-no-native-asset-report-loop', !mobileJs.includes('reportAssetVersion(') && !polishJs.includes('reportAssetVersion('));
  check('r195-has-upload-fab', mobileCss.includes('mobile-upload-fab') && mobileCss.includes('mobile-upload-popover'));
  check('r195-overrides-refine-specificity', mobileCss.includes('html:not([data-custom-theme=\"persona4\"]) .bottom') && mobileCss.includes('html[data-custom-theme=\"persona4\"] .bottom'));
  check('r195-hidden-bottom-actions-stay-hidden', mobileCss.includes('.bottom button.hidden') && mobileCss.includes('display:none!important'));
  const server = await serve();
  const origin = 'http://127.0.0.1:' + server.address().port;
  const port = 9431;
  const chrome = spawn('/snap/bin/chromium', [
    '--headless=new', '--no-sandbox', '--disable-gpu', '--disable-dev-shm-usage',
    '--remote-debugging-port=' + port,
    '--user-data-dir=/tmp/r177-mobile-nav-profile', '--window-size=320,800', 'about:blank'
  ], {stdio: ['ignore', 'pipe', 'pipe']});
  let socket = null;
  try {
    socket = new WebSocket(await endpoint(port), {perMessageDeflate: false, maxPayload: 64 * 1024 * 1024});
    const pending = new Map();
    let id = 0;
    let session = '';
    socket.on('message', raw => {
      const message = JSON.parse(raw);
      if (!message.id || !pending.has(message.id)) return;
      const entry = pending.get(message.id);
      pending.delete(message.id);
      message.error ? entry.reject(new Error(message.error.message)) : entry.resolve(message.result);
    });
    await new Promise((resolve, reject) => {socket.on('open', resolve); socket.on('error', reject);});
    const send = (method, params, useSession) => new Promise((resolve, reject) => {
      const next = ++id;
      pending.set(next, {resolve, reject});
      const frame = {id: next, method, params: params || {}};
      if (useSession !== false && session) frame.sessionId = session;
      socket.send(JSON.stringify(frame));
    });
    const {targetId} = await send('Target.createTarget', {url: 'about:blank'}, false);
    const {sessionId} = await send('Target.attachToTarget', {targetId, flatten: true}, false);
    session = sessionId;
    await send('Runtime.enable');
    await send('Page.enable');
    await send('Emulation.setDeviceMetricsOverride', {width: 320, height: 800, deviceScaleFactor: 1, mobile: true});
    await send('Page.navigate', {url: origin + '/mobile'});
    await new Promise(resolve => setTimeout(resolve, 1200));
    const evaluate = async expression => {
      const result = await send('Runtime.evaluate', {expression, awaitPromise: true, returnByValue: true});
      return result?.result?.value;
    };
    const inspect = async () => evaluate(`(() => {
      const nav = document.querySelector('.bottom');
      const buttons = [...nav.querySelectorAll('button')];
      const boxes = buttons.map(button => button.getBoundingClientRect());
      const main = document.querySelector('#app > main');
      const documentScroller = document.scrollingElement;
      return {
        display: getComputedStyle(nav).display,
        flexDirection: getComputedStyle(nav).flexDirection,
        flexWrap: getComputedStyle(nav).flexWrap,
        gridColumns: getComputedStyle(nav).gridTemplateColumns,
        navHeight: nav.getBoundingClientRect().height,
        rowTops: [...new Set(boxes.map(box => Math.round(box.top)))],
        buttonWidths: boxes.map(box => Math.round(box.width)),
        rootClass: document.documentElement.classList.contains('android-main-scroll-root'),
        documentScrollHeight: documentScroller.scrollHeight,
        documentClientHeight: documentScroller.clientHeight,
        mainScrollHeight: main.scrollHeight,
        mainClientHeight: main.clientHeight,
        mainOverflowY: getComputedStyle(main).overflowY,
        mainTouchAction: getComputedStyle(main).touchAction,
        bodyOverflowY: getComputedStyle(document.body).overflowY,
        htmlOverflowY: getComputedStyle(document.documentElement).overflowY,
        fileListTouchAction: getComputedStyle(document.querySelector('#fileList')).touchAction,
        bodyClasses: [...document.body.classList],
        assetReports: window.__assetReports || [],
        fab: (()=>{const b=document.querySelector('#mobileUpload')?.getBoundingClientRect();return b?{top:b.top,bottom:b.bottom,left:b.left,right:b.right,width:b.width,height:b.height}:null})()
      };
    })()`);

    const runThemeChecks = async (theme, includeShellChecks) => {
      const before = await inspect();
      check(theme + '-bottom-is-flex', before?.display === 'flex', before);
      check(theme + '-bottom-is-horizontal', before?.flexDirection === 'row' && before?.flexWrap === 'nowrap', before);
      check(theme + '-bottom-is-not-grid', before?.gridColumns === 'none', before);
      check(theme + '-all-actions-share-one-row', before?.rowTops?.length === 1, before?.rowTops);
      check(theme + '-five-nav-actions-fit', before?.buttonWidths?.length === 5 && before.buttonWidths.every(width => width > 0), before?.buttonWidths);
      check(theme + '-all-nav-actions-keep-android-touch-width', before?.buttonWidths?.length === 5 && before.buttonWidths.every(width => width >= 48), before?.buttonWidths);
      check(theme + '-upload-fab-touch-size', Number(before?.fab?.width) >= 48 && Number(before?.fab?.height) >= 48 && Number(before?.fab?.width) <= 50 && Number(before?.fab?.height) <= 50, before?.fab);
      check(theme + '-upload-fab-is-right-side', Number(before?.fab?.right) >= 300 && Number(before?.fab?.left) > 230, before?.fab);
      const navBox = await evaluate(`(() => { const n=document.querySelector('.bottom').getBoundingClientRect(),f=document.querySelector('#mobileUpload').getBoundingClientRect(); return {navTop:n.top,fabBottom:f.bottom,gap:n.top-f.bottom}; })()`);
      check(theme + '-upload-fab-hugs-bottom-nav', Number(navBox?.gap) >= 7 && Number(navBox?.gap) <= 9, navBox);
      check(theme + '-nav-height-does-not-grow-for-wrap', Number(before?.navHeight) <= 96, before?.navHeight);
      if (includeShellChecks) {
        check('stale-drawer-lock-cleared', !before?.bodyClasses?.includes('drawer-open'), before?.bodyClasses);
        check('stale-viewer-lock-cleared', !before?.bodyClasses?.includes('viewer-open') && !before?.bodyClasses?.includes('viewer-maximised'), before?.bodyClasses);
        check('android-shell-does-not-report-competing-asset-versions', Array.isArray(before?.assetReports) && before.assetReports.length === 0, before?.assetReports);
        await evaluate(`(() => {
          const fab=document.querySelector('#mobileUpload');
          const menu=document.createElement('div');
          menu.id='rowMenu'; menu.className='row-menu';
          const key='test-upload-menu'; fab.dataset.menuFor=key; menu.dataset.owner=key;
          fab.setAttribute('aria-expanded','true');
          menu.innerHTML='<p class="row-menu-title">업로드</p><div class="row-menu-items"><button>파일 업로드</button><button>폴더 업로드</button><button>사진/동영상 업로드</button></div>';
          document.body.append(menu);
          fab.dispatchEvent(new MouseEvent('click',{bubbles:true}));
        })()`);
        await new Promise(resolve => setTimeout(resolve, 80));
        const uploadMenu = await evaluate(`(() => { const fab=document.querySelector('#mobileUpload').getBoundingClientRect(),m=document.querySelector('#rowMenu'),b=m?.getBoundingClientRect(); return {exists:!!m,klass:m?.className||'',items:m?[...m.querySelectorAll('button')].map(x=>x.textContent.trim()):[],menuBottom:b?.bottom||0,fabTop:fab.top}; })()`);
        check('upload-fab-menu-has-three-actions', uploadMenu?.exists && uploadMenu.items.length===3 && uploadMenu.items.includes('파일 업로드') && uploadMenu.items.includes('폴더 업로드'), uploadMenu);
        check('upload-fab-menu-opens-upward', uploadMenu?.klass.includes('mobile-upload-popover') && Number(uploadMenu?.menuBottom) <= Number(uploadMenu?.fabTop)+1, uploadMenu);
      }
      check(theme + '-android-main-scroll-root-active', before?.rootClass === true, before);
      check(theme + '-main-is-scrollable', Number(before?.mainScrollHeight) > Number(before?.mainClientHeight), before);
      check(theme + '-main-owns-overflow', ['auto', 'scroll'].includes(before?.mainOverflowY), before?.mainOverflowY);
      check(theme + '-main-allows-vertical-touch', before?.mainTouchAction === 'pan-y', before?.mainTouchAction);
      check(theme + '-document-root-locked', ['hidden', 'clip'].includes(before?.htmlOverflowY) && ['hidden', 'clip'].includes(before?.bodyOverflowY), before);
      check(theme + '-file-list-allows-vertical-touch', before?.fileListTouchAction === 'pan-y', before?.fileListTouchAction);
      await evaluate(`(() => {
        window.__forwardedScrolls = 0;
        window.addEventListener('scroll', () => window.__forwardedScrolls++, {passive:true});
        const main = document.querySelector('#app > main');
        main.scrollTop = 640;
      })()`);
      await new Promise(resolve => setTimeout(resolve, 160));
      const after = await evaluate(`(() => {
        const main=document.querySelector('#app > main');
        return {mainY:main.scrollTop,windowY:window.scrollY,documentY:document.scrollingElement.scrollTop,forwarded:window.__forwardedScrolls||0};
      })()`);
      check(theme + '-main-scroll-moves', Number(after?.mainY) >= 500, after);
      check(theme + '-document-stays-put', Number(after?.windowY) === 0 && Number(after?.documentY) === 0, after);
      check(theme + '-main-scroll-forwards-window-event', Number(after?.forwarded) > 0, after);
    };

    await runThemeChecks('default', true);
    await evaluate(`document.querySelector('#app').classList.add('hidden')`);
    await new Promise(resolve => setTimeout(resolve, 80));
    check('hidden-app-releases-android-scroll-root', await evaluate(`!document.documentElement.classList.contains('android-main-scroll-root')`));
    await evaluate(`document.querySelector('#app').classList.remove('hidden')`);
    await new Promise(resolve => setTimeout(resolve, 80));
    check('visible-app-restores-android-scroll-root', await evaluate(`document.documentElement.classList.contains('android-main-scroll-root')`));

    await send('Page.navigate', {url: origin + '/mobile-persona4'});
    await new Promise(resolve => setTimeout(resolve, 700));
    await runThemeChecks('persona4', false);
  } finally {
    try {socket?.close();} catch {}
    try {chrome.kill('SIGKILL');} catch {}
    server.close();
  }
  console.log((failures ? 'MOBILE_NAV_SCROLL_FAIL ' : 'MOBILE_NAV_SCROLL_OK ') + (checks - failures) + '/' + checks + ' checks');
  process.exit(failures ? 1 : 0);
})().catch(error => {
  console.log('MOBILE_NAV_SCROLL_ERROR ' + error.message);
  process.exit(1);
});
