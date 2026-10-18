#!/usr/bin/env python3
"""Exercise the real web shell on isolated synthetic media; never use NAS data/cookies.
Requires playwright and a local Chromium binary. All non-fixture network is blocked.
"""
from __future__ import annotations
import traceback, argparse, contextlib, hashlib, http.server, json, mimetypes, re, shutil, struct, subprocess, tempfile, threading, urllib.parse, zlib
from pathlib import Path
from playwright.sync_api import sync_playwright

def png(width, height):
    def chunk(kind, data):
        return struct.pack('!I', len(data))+kind+data+struct.pack('!I', zlib.crc32(kind+data)&0xffffffff)
    rows=[]
    for y in range(height):
        row=bytearray([0])
        for x in range(width):
            row.extend((30+int(170*x/width), 40+int(140*y/height), 110+int(90*(x//max(1,width//8)%2))))
        rows.append(bytes(row))
    return b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('!2I5B',width,height,8,2,0,0,0))+chunk(b'IDAT',zlib.compress(b''.join(rows)))+chunk(b'IEND',b'')

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--web', type=Path, default=Path(__file__).resolve().parent.parent/'web')
    parser.add_argument('--chromium', default=shutil.which('chromium') or shutil.which('google-chrome'))
    parser.add_argument('--quick', action='store_true')
    args=parser.parse_args();args.output.mkdir(parents=True,exist_ok=True);web=args.web.resolve()
    checks=[];screens=[];external=[];errors=[]
    def check(name, value, detail=None):
        checks.append({'name':name,'passed':bool(value),'detail':detail})
        if not value: raise AssertionError(name+': '+str(detail))
    with tempfile.TemporaryDirectory(prefix='shnas-r212-ui-fixture-') as tmp:
        tmp=Path(tmp);(tmp/'frame.png').write_bytes(png(640,360))
        subprocess.run(['ffmpeg','-hide_banner','-loglevel','error','-loop','1','-i',str(tmp/'frame.png'),'-t','40','-r','5','-c:v','libvpx','-threads','1','-b:v','90k','-an',str(tmp/'video.webm')],check=True,timeout=45)
        video=(tmp/'video.webm').read_bytes();small=png(80,40);portrait=png(240,480)
        photo_rows=[{'id':str(i).zfill(64),'path':name,'kind':kind,'size':len(small),'modified':1,'created':1,'url':'/api/v2/media/assets/'+str(i).zfill(64),'sha256':None,'captured_at':None,'mime':mime} for i,name,kind,mime in [(1,'small.png','photo','image/png'),(2,'portrait.png','photo','image/png'),(3,'video.mp4','video','video/mp4')]]
        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self,*args):pass
            def reply(self,data,kind='application/json',status=200):
                if isinstance(data,dict):data=json.dumps(data).encode()
                self.send_response(status);self.send_header('Content-Type',kind);self.send_header('Cache-Control','no-store');self.send_header('Content-Length',str(len(data)));self.end_headers()
                try:self.wfile.write(data)
                except (BrokenPipeError,ConnectionResetError):pass
            def do_POST(self):
                if urllib.parse.urlsplit(self.path).path=='/api/v2/media/derivatives':
                    # A deliberate unavailable thumbnail service must not expire
                    # the synthetic account while testing original-media controls.
                    return self.reply({'v':1,'request_id':'fixture','error':{'code':'media-backend-unavailable','message':'fixture thumbnail unavailable'}},status=503)
                self.reply({'error':{'code':'authentication-required'}},status=401)
            def do_GET(self):
                u=urllib.parse.urlsplit(self.path);query=urllib.parse.parse_qs(u.query)
                if u.path=='/api/v2/media/gallery':return self.reply({'v':1,'request_id':'fixture','items':[{k:v for k,v in row.items() if k in ['id','path','kind','size','modified','created','url']} for row in photo_rows] if (web/'app-media-r213.js').exists() else photo_rows,'next_cursor':None})
                if u.path=='/api/v2/photos/albums':return self.reply({'v':1,'request_id':'fixture','items':[]})
                if u.path in ('/api/v2/files/preview','/api/v2/files/thumbnail') or u.path.startswith('/api/v2/media/assets/'):
                    name=query.get('path',['small.png'])[0]
                    if u.path.startswith('/api/v2/media/assets/'):
                        name=next((row['path'] for row in photo_rows if row['url']==u.path),'small.png')
                    if name.endswith('.mp4'):
                        raw=video;status=200;start=0;end=len(raw)-1
                        match=re.fullmatch(r'bytes=(\d+)-(\d*)',self.headers.get('Range',''))
                        if match:
                            start=int(match[1]);end=min(end,int(match[2]) if match[2] else end);status=206
                        if start> end:return self.reply(b'',status=416)
                        payload=raw[start:end+1];self.send_response(status);self.send_header('Content-Type','video/webm');self.send_header('Accept-Ranges','bytes');self.send_header('Content-Length',str(len(payload)))
                        if status==206:self.send_header('Content-Range',f'bytes {start}-{end}/{len(raw)}')
                        self.end_headers()
                        try:self.wfile.write(payload)
                        except (BrokenPipeError,ConnectionResetError):pass
                        return
                    return self.reply(portrait if name=='portrait.png' else small,'image/png')
                if u.path.startswith('/api/'):return self.reply({'v':1,'request_id':'fixture','error':{'code':'authentication-required','message':'fixture'}},status=401)
                relative='index.html' if u.path=='/' else u.path.removeprefix('/assets/').lstrip('/')
                target=(web/relative).resolve()
                if not target.is_relative_to(web) or not target.is_file() or target.is_symlink():return self.reply(b'',status=404)
                return self.reply(target.read_bytes(),mimetypes.guess_type(target.name)[0] or 'application/octet-stream')
        server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler);thread=threading.Thread(target=server.serve_forever,daemon=True);thread.start();base=f'http://127.0.0.1:{server.server_port}'
        configurations=[(320,568,True,3),(844,390,True,3)] if args.quick else [(320,568,True,2),(360,800,True,3),(390,844,True,3),(412,915,True,2.625),(768,1024,True,2),(844,390,True,3),(1024,768,False,1),(1440,900,False,1)]
        with sync_playwright() as pw:
            browser=pw.chromium.launch(executable_path=args.chromium,headless=True,args=['--disable-dev-shm-usage','--disable-background-networking','--no-proxy-server'])
            for width,height,touch,dpr in configurations:
                name=f'{width}x{height}';context=browser.new_context(viewport={'width':width,'height':height},device_scale_factor=dpr,is_mobile=touch,has_touch=touch,service_workers='block',locale='ko-KR')
                page=context.new_page();page.set_default_timeout(12000);case_errors=[]
                page.on('pageerror',lambda e:case_errors.append(str(e)))
                def guard(route):
                    if route.request.url.startswith(base+'/'):route.continue_()
                    else:external.append(route.request.url.split('?')[0]);route.abort()
                page.route('**/*',guard)
                def shot(label):
                    file=args.output/(name+'-'+label+'.png');page.screenshot(path=str(file));screens.append(str(file))
                def setup(rows):
                    page.evaluate('''rows=>{sessionGeneration++;me={id:'fixture-user',username:'fixture-user',role:'user',guest:false,state:'active',quota_bytes:1048576};privacyMode=false;scope='home';path='';currentPage='files';gallery=false;sortKey='name';ascending=false;capabilities.media=true;items=rows;document.querySelector('#login').classList.add('hidden');document.querySelector('#app').classList.remove('hidden');}''',rows)
                image_row={'name':'small.png','path':'small.png','directory':False,'size':len(small),'modified':1,'revision':'1','type':'image/png'}
                portrait_row={**image_row,'name':'portrait.png','path':'portrait.png'}
                video_row={**image_row,'name':'video.mp4','path':'video.mp4','type':'video/mp4','size':len(video)}
                try:
                    page.goto(base,wait_until='domcontentloaded');page.wait_for_function("typeof openViewer==='function' && !!window.ShNASMediaFocus")
                    page.wait_for_timeout(1000);setup([image_row,portrait_row]);page.evaluate('openViewer(items[0])')
                    page.wait_for_function("document.querySelector('.siv-viewport')?.dataset.fit>0");page.wait_for_timeout(180)
                    rect=lambda selector:page.locator(selector).bounding_box()
                    def reveal():
                        if touch:
                            page.evaluate('window.ShNASMediaFocus.sync();showViewerChrome()');page.wait_for_timeout(80)
                        else:page.evaluate('showViewerChrome()')
                    def menu():
                        reveal();page.locator('#viewerMore' if touch else '.sp-more').click();page.wait_for_timeout(100)
                    check(name+' full viewport image stage',abs(rect('.siv-viewport')['height']-height)<2 and abs(rect('.siv-viewport')['width']-width)<2)
                    check(name+' small image upscales to screen',float(page.locator('.siv-viewport').get_attribute('data-fit'))>1)
                    if touch:
                        check(name+' photograph opens without permanent bars',not page.locator('.viewer-head').is_visible() and not page.locator('.siv-tools').is_visible())
                        check(name+' no background application menu',not page.locator('#mobileUpload').is_visible() and not page.locator('.bottom').is_visible())
                        shot('image-clean')
                        page.touchscreen.tap(width/2,height/2);page.wait_for_timeout(100)
                        header=page.locator('.viewer-head button').evaluate_all("els=>els.filter(e=>getComputedStyle(e).display!=='none'&&getComputedStyle(e).visibility!=='hidden'&&e.getClientRects().length).map(e=>e.id)")
                        check(name+' only Close and More in picture header',sorted(header)==['viewerClose','viewerMore'],header)
                        check(name+' header has no full-width scrim',page.locator('.viewer-head').evaluate("e=>getComputedStyle(e).backgroundImage")=='none')
                        for selector in ['#viewerClose','#viewerMore']:
                            box=rect(selector);check(name+' reachable '+selector,box['width']>=43.5 and box['height']>=43.5 and box['x']>=-1 and box['x']+box['width']<=width+1,box)
                        shot('image-controls')
                        page.locator('#viewerMore').click();page.wait_for_selector('.mf-image-sheet')
                        check(name+' photo tools are on demand',page.locator('.mf-image-sheet').is_visible() and not page.locator('.siv-tools').is_visible())
                        before=page.locator('.siv-viewport').get_attribute('data-scale')
                        page.locator('[data-focus-action=in]').click();page.wait_for_timeout(100)
                        check(name+' photo zoom works from More',float(page.locator('.siv-viewport').get_attribute('data-scale'))>float(before))
                        menu();page.locator('[data-focus-action=fit]').click();page.wait_for_timeout(100)
                        menu();page.locator('[data-focus-action=rotate]').click();page.wait_for_timeout(100)
                        img=rect('.siv-viewport img');check(name+' photo rotation remains contained',img['height']<=height+2 and img['width']<=width+2,img)
                        menu();page.keyboard.press('Tab')
                        check(name+' photo menu traps keyboard focus',page.evaluate("!!document.activeElement.closest('.mf-panel')"))
                        page.keyboard.press('Escape');check(name+' Escape closes menu only',page.locator('#viewer').is_visible() and page.locator('.mf-panel').count()==0)
                        page.evaluate('stepViewer(1)');page.wait_for_function("viewerPath==='portrait.png'");page.wait_for_timeout(120)
                        check(name+' next photo remains available without overlay arrows',page.locator('#viewerTitle').text_content()=='portrait.png' and not page.locator('#viewerNext').is_visible())
                        menu();page.locator('[data-focus-action=details]').click();page.wait_for_timeout(100)
                        check(name+' details restores document navigation',page.locator('#viewer').evaluate("e=>e.classList.contains('viewer-details')") and page.locator('[data-viewer-tab=preview]').is_visible())
                        page.locator('[data-viewer-tab=preview]').click();page.wait_for_selector('.siv-viewport')
                    else:
                        check(name+' desktop photo tools preserved',page.locator('.siv-tools').is_visible() and not page.locator('#viewerMore').is_visible())
                        page.locator('[data-image-action=rotate]').click();page.wait_for_timeout(100)
                    page.evaluate('closeViewer()');setup([video_row,image_row,{**video_row,'name':'avideo.mp4','path':'avideo.mp4'}]);page.evaluate('openViewer(items[0])')
                    page.wait_for_function("document.querySelector('.sp-media')?.readyState>=2");page.wait_for_timeout(150)
                    check(name+' video covers viewport without forced crop',abs(rect('.sp-stage')['height']-height)<2 and page.locator('.sp-media').evaluate("e=>getComputedStyle(e).objectFit")=='contain')
                    if touch:
                        check(name+' initially paused video only has center play',not page.locator('.sp-chrome').is_visible() and not page.locator('.viewer-head').is_visible() and page.locator('.sp-bigplay').is_visible())
                        check(name+' center play is not a large opaque plate',rect('.sp-bigplay')['width']<=56.5)
                    shot('video-ready')
                    page.locator('.sp-bigplay').click();page.wait_for_function("!document.querySelector('.sp-media').paused && document.querySelector('.sp-media').currentTime>.1")
                    page.mouse.move(width/2,height/2);page.wait_for_function("document.querySelector('.sp-player').classList.contains('sp-idle')",timeout=7000);page.wait_for_timeout(200)
                    check(name+' playback autohides all chrome',page.locator('.sp-chrome').evaluate('e=>e.inert') and not page.locator('.viewer-head').is_visible())
                    check(name+' idle playback leaves media dimensions unchanged',abs(rect('.sp-stage')['height']-height)<2)
                    shot('video-playing-clean')
                    if touch:
                        page.touchscreen.tap(width/2,height/2);page.wait_for_timeout(120)
                        check(name+' one tap reveals primary transport',page.locator('.sp-play').is_visible() and page.locator('#viewerMore').is_visible())
                        chrome=rect('.sp-chrome');check(name+' bottom transport is one shallow strip',chrome['height']<=62,chrome)
                        buttons=page.locator('.sp-row > button').evaluate_all("els=>els.filter(e=>getComputedStyle(e).display!=='none').map(e=>e.className)")
                        check(name+' bottom has only Play and Fullscreen',len(buttons)==2 and any('sp-play' in b for b in buttons) and any('sp-full' in b for b in buttons),buttons)
                        bar=rect('.sp-scrub');play=rect('.sp-play');full=rect('.sp-full')
                        check(name+' single-row buttons do not overlap seek',play['x']+play['width']<=bar['x']+1 and bar['x']+bar['width']<=full['x']+1)
                        check(name+' seek keeps a large invisible touch target',bar['height']>=43.5 and page.locator('.sp-track').evaluate('e=>e.getBoundingClientRect().height')<=2.1)
                        shot('video-controls')
                    else:reveal()
                    if touch:
                        cdp=context.new_cdp_session(page)
                        def swipe(direction=1,cancel=False,vertical=False,multi=False,short=False):
                            start=width*(.76 if direction>0 else .24);finish=width*(.24 if direction>0 else .76)
                            if short:finish=start+(-24 if direction>0 else 24)
                            y=height*.38
                            def points(x,yy):
                                result=[{'x':x,'y':yy,'id':71,'radiusX':6,'radiusY':6,'force':1}]
                                if multi:result.append({'x':x+12,'y':yy+32,'id':72,'radiusX':6,'radiusY':6,'force':1})
                                return result
                            cdp.send('Input.dispatchTouchEvent',{'type':'touchStart','touchPoints':points(start,y)})
                            for part in range(1,7):
                                ratio=part/6;xx=start+(finish-start)*ratio if not vertical else start+4*ratio;yy=y+min(100,height*.25)*ratio if vertical else y
                                cdp.send('Input.dispatchTouchEvent',{'type':'touchMove','touchPoints':points(xx,yy)});page.wait_for_timeout(20)
                            cdp.send('Input.dispatchTouchEvent',{'type':'touchCancel' if cancel else 'touchEnd','touchPoints':[]});page.wait_for_timeout(200)
                        check(name+' navigation buttons hidden by default with multiple videos',not page.locator('.mf-navigation').is_visible() and not page.locator('.sp-player').evaluate("e=>e.classList.contains('mf-has-neighbours')"))
                        menu()
                        check(name+' navigation preferences are inside player More',page.locator('.sp-settings .mf-navigation-settings').is_visible())
                        check(name+' buttons default off, swipe independent on',not page.locator('[data-media-preference=buttons]').is_checked() and page.locator('[data-media-preference=swipe]').is_checked())
                        page.locator('[data-media-preference=buttons]').check();page.locator('.sp-settings-close').click();reveal()
                        box=rect('.mf-navigation');check(name+' opt-in buttons appear only bottom-left',box['x']>=-1 and box['x']+box['width']<width/2 and box['y']>=height-72,box)
                        check(name+' opt-in buttons keep single shallow transport',rect('.sp-chrome')['height']<=62)
                        check(name+' opt-in controls preserve minimum seek area',rect('.sp-scrub')['width']>=80 and rect('.sp-play')['x']>=box['x']+box['width']-1)
                        shot('video-optional-navigation')
                        menu();page.locator('[data-media-preference=swipe]').uncheck();page.locator('.sp-settings-close').click();reveal();swipe()
                        check(name+' disabling swipe leaves video unchanged',page.evaluate("viewerPath==='video.mp4'"))
                        page.locator('#mediaNext').click();page.wait_for_function("viewerPath==='avideo.mp4' && document.querySelector('.sp-media')?.readyState>=2");page.wait_for_timeout(150)
                        check(name+' buttons work with swipe disabled and skip photos',page.evaluate("viewerPath==='avideo.mp4' && !document.querySelector('.sp-media').paused"))
                        reveal();page.locator('#mediaPrevious').click();page.wait_for_function("viewerPath==='video.mp4' && document.querySelector('.sp-media')?.readyState>=2")
                        menu();page.locator('[data-media-preference=buttons]').uncheck();page.locator('[data-media-preference=swipe]').check();shot('navigation-preferences');page.locator('.sp-settings-close').click();reveal()
                        check(name+' disabling buttons restores full-width seek',not page.locator('.mf-navigation').is_visible() and not page.locator('.sp-player').evaluate("e=>e.classList.contains('mf-has-neighbours')"))
                        check(name+' stored preference contains only two booleans and version',page.evaluate("JSON.stringify(JSON.parse(localStorage.getItem('shnas-media-navigation-v1')))===JSON.stringify({v:1,buttons:false,swipe:true})"))
                        for label,opts in [('cancelled',{'cancel':True}),('vertical',{'vertical':True}),('short',{'short':True}),('multitouch',{'multi':True})]:
                            swipe(**opts);check(name+' '+label+' gesture cannot change video',page.evaluate("viewerPath==='video.mp4'"))
                        swipe();page.wait_for_function("viewerPath==='avideo.mp4' && document.querySelector('.sp-media')?.readyState>=2");page.wait_for_timeout(100)
                        check(name+' swipe works while navigation buttons stay hidden',not page.locator('.mf-navigation').is_visible() and page.locator('.sp-media').evaluate('m=>!m.paused'))
                        swipe();check(name+' last video does not wrap',page.evaluate("viewerPath==='avideo.mp4'"))
                        swipe(-1);page.wait_for_function("viewerPath==='video.mp4' && document.querySelector('.sp-media')?.readyState>=2")
                        check(name+' right swipe returns to previous video',page.evaluate("viewerPath==='video.mp4'"))
                        reveal()
                    page.locator('.sp-play').click();page.wait_for_function("document.querySelector('.sp-media').paused")
                    menu();page.wait_for_selector('.sp-settings:not([hidden])')
                    settings=rect('.sp-settings');check(name+' settings stay inside viewport',settings['x']>=-1 and settings['y']>=-1 and settings['x']+settings['width']<=width+1 and settings['y']+settings['height']<=height+1,settings)
                    if touch:
                        check(name+' file actions and playback share one More sheet',page.locator('.sp-settings [data-focus-action=details]').count()==1)
                        check(name+' sheet blocks hidden media controls',page.locator('.sp-stage').evaluate('e=>e.inert') and page.locator('.viewer-head').evaluate('e=>e.inert'))
                    page.locator('.sp-rate').select_option('1.5');check(name+' speed retained',page.locator('.sp-media').evaluate('m=>m.playbackRate')==1.5)
                    page.locator('.sp-repeat').click();check(name+' repeat retained',page.locator('.sp-media').evaluate('m=>m.loop'))
                    page.locator('.sp-fit').select_option('cover');check(name+' fill mode still opt in',page.locator('.sp-media').evaluate("e=>getComputedStyle(e).objectFit")=='cover');page.locator('.sp-fit').select_option('contain')
                    shot('more-sheet')
                    page.locator('.sp-jump input').fill('0:99');page.locator('.sp-jump button').click();check(name+' invalid timestamp rejected',page.locator('.sp-jump input').get_attribute('aria-invalid')=='true')
                    page.locator('.sp-jump input').fill('0:17');page.locator('.sp-jump button').click();page.wait_for_function("Math.abs(document.querySelector('.sp-media').currentTime-17)<.2")
                    check(name+' valid seek closes sheet and restores media input',not page.locator('.sp-settings').is_visible() and not page.locator('.sp-stage').evaluate('e=>e.inert'))
                    if touch:check(name+' focus returns to visible More',page.evaluate("document.activeElement.id==='viewerMore'"))
                    if touch:
                        page.touchscreen.tap(width*.82,height*.38);page.wait_for_timeout(90);page.touchscreen.tap(width*.82,height*.38);page.wait_for_timeout(180)
                        check(name+' double tap seeks within video rather than changing it',page.evaluate("viewerPath==='video.mp4' && Math.abs(viewerPlayer.media.currentTime-27)<.4"))
                    result=page.evaluate('''()=>{const s=document.querySelector('.sp-scrub'),r=s.getBoundingClientRect(),m=document.querySelector('.sp-media'),before=m.currentTime;for(const type of ['pointerdown','pointermove','pointercancel'])s.dispatchEvent(new PointerEvent(type,{pointerId:52,pointerType:'touch',clientX:r.left+8,clientY:r.top,bubbles:true}));return {before,after:m.currentTime};}''')
                    check(name+' cancelled seek keeps playback position',abs(result['before']-result['after'])<.1,result)
                    menu();page.locator('.sp-lock').click();page.wait_for_timeout(100)
                    check(name+' controls lock remains usable',page.locator('.sp-unlock').is_visible())
                    if touch:
                        swipe();check(name+' locked player rejects navigation gestures',page.evaluate("viewerPath==='video.mp4'"))
                    page.evaluate('window.shnasHandleMediaBack()');check(name+' Back unlocks before exit',not page.locator('.sp-player').evaluate("e=>e.classList.contains('sp-controls-locked')"))
                    reveal();page.locator('.sp-full').click();page.wait_for_timeout(150);check(name+' fullscreen enters',page.evaluate('viewerFullscreenActive()'))
                    page.evaluate('window.shnasHandleMediaBack()');page.wait_for_timeout(150);check(name+' fullscreen exits without leaving media',not page.evaluate('viewerFullscreenActive()') and page.locator('#viewer').is_visible())
                    page.evaluate("document.documentElement.style.setProperty('--shnas-android-nav-bottom','24px')");reveal();page.wait_for_timeout(120)
                    bottom=rect('.sp-full');check(name+' controls clear system navigation inset',bottom['y']+bottom['height']<=height-23,bottom)
                    menu();page.keyboard.press('Tab')
                    check(name+' settings keyboard focus stays in sheet',page.evaluate("!!document.activeElement.closest('.sp-settings')"))
                    page.evaluate('window.shnasHandleMediaBack()');check(name+' Back dismisses More without closing player',page.locator('#viewer').is_visible() and not page.locator('.sp-settings').is_visible())
                    if touch:
                        menu();page.locator('[data-media-preference=buttons]').check();page.locator('[data-media-preference=swipe]').uncheck();page.locator('.sp-settings-close').click()
                        page.reload(wait_until='domcontentloaded');page.wait_for_function("!!window.ShNASMediaNavigation && typeof openViewer==='function'");page.wait_for_timeout(700)
                        setup([video_row,image_row,{**video_row,'name':'avideo.mp4','path':'avideo.mp4'}]);page.evaluate('openViewer(items[0])');page.wait_for_function("document.querySelector('.sp-media')?.readyState>=2");page.wait_for_timeout(100)
                        menu();check(name+' preferences survive page reload and new player',page.locator('[data-media-preference=buttons]').is_checked() and not page.locator('[data-media-preference=swipe]').is_checked())
                        page.evaluate("()=>{window.fixtureSetItem=Storage.prototype.setItem;Storage.prototype.setItem=function(k,v){if(k==='shnas-media-navigation-v1')throw new DOMException('fixture','QuotaExceededError');return window.fixtureSetItem.call(this,k,v);};}")
                        page.locator('[data-media-preference=buttons]').uncheck()
                        check(name+' storage failure still applies option in memory',page.evaluate("!window.ShNASMediaNavigation.preferences.buttons") and '이 창에서만' in page.locator('.mf-preference-status').inner_text())
                        page.evaluate('Storage.prototype.setItem=window.fixtureSetItem;delete window.fixtureSetItem;');page.locator('[data-media-preference=swipe]').check();page.locator('.sp-settings-close').click();reveal()
                        check(name+' disabled buttons remain hidden after storage error',not page.locator('.mf-navigation').is_visible())
                    page.evaluate('closeViewer()');setup([image_row,portrait_row,video_row]);page.evaluate('gallery=true;loadGallery()')
                    page.wait_for_selector('#fileList .media-card[data-media-path="video.mp4"]');page.locator('#fileList .media-card[data-media-path="video.mp4"]').click()
                    page.wait_for_function("document.querySelector('.sp-media')?.readyState>=2");page.wait_for_timeout(120)
                    check(name+' gallery videos use real full player not a small modal',not page.locator('#modal').evaluate('e=>e.open') and page.locator('.sp-stage').is_visible())
                    menu()
                    if touch:check(name+' same optional navigation settings available from gallery',page.locator('.mf-navigation-settings').is_visible())
                    page.evaluate('clearPrincipalState()');page.wait_for_timeout(150)
                    check(name+' account reset removes private filename and sheet',page.locator('.mf-file-actions').count()==0 and page.locator('.mf-image-sheet').count()==0 and page.locator('.sp-player').count()==0)
                    check(name+' no page exceptions',not case_errors,case_errors)
                    print(name+' passed',flush=True)
                except Exception as e:
                    print(name,str(e),traceback.format_exc(),flush=True);print(page.evaluate("({path:viewerPath,ascending,sortKey,rows:viewerNeighbours().rows.map(x=>x.path),index:viewerNeighbours().index,hasPlayer:!!viewerPlayer,mediaPaused:viewerPlayer?.media?.paused})"),flush=True);errors.append({'viewport':name,'error':str(e),'page_errors':case_errors});
                    with contextlib.suppress(Exception):shot('failure')
                finally:context.close()
            browser.close()
        server.shutdown();server.server_close()
    result={'kind':'r213-media-focus-real-shell','passed':not errors and all(c['passed'] for c in checks),'checks':checks,'count':len(checks),'errors':errors,'screenshots':screens,'blocked_external_requests':sorted(set(external)),'scope':'Real checked-in HTML/CSS/JS with synthetic local API/media; no account or physical Android device','source_sha256':{n:hashlib.sha256((web/n).read_bytes()).hexdigest() for n in ['app-ui-r214.js','ui-details-r214.js','ui-system-r214.css','app.js','app-media-r213.js','shnas-player.js','shnas-player-r213.js','shnas-image-viewer.js','shnas-image-viewer-r213.js','media-r212.css','media-focus-r213.css','media-focus-r213.js','media-navigation-r213.js','index.html'] if (web/n).is_file()}}
    (args.output/'result.json').write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n');print(json.dumps({k:result[k] for k in ['passed','count','errors']},ensure_ascii=False));return 0 if result['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
