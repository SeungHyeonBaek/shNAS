#!/usr/bin/env python3
"""Actual frontend, disposable loopback HTTP and synthetic fixtures. Never reads NAS accounts or data."""
from pathlib import Path
import argparse,contextlib,http.server,json,mimetypes,re,subprocess,tempfile,threading,urllib.parse,hashlib
from playwright.sync_api import sync_playwright
from r214_ui_browser import SETUP,SHOW,ROWS
from r213_media_focus_browser import png

def main():
 ap=argparse.ArgumentParser();ap.add_argument('--output',type=Path,required=True);ap.add_argument('--web',type=Path,default=Path(__file__).resolve().parents[1]/'web');ap.add_argument('--quick',action='store_true');a=ap.parse_args();out=a.output;out.mkdir(parents=True,exist_ok=True);web=a.web.resolve();checks=[];errors=[];requests=[]
 def check(name,result,detail=None):
  checks.append({'name':name,'passed':bool(result),'detail':detail});print(('PASS ' if result else 'FAIL ')+name,flush=True)
  if not result:raise AssertionError(name+': '+str(detail))
 with tempfile.TemporaryDirectory(prefix='r215-test-',dir=out) as tmp:
  tmp=Path(tmp);image=png(96,54);(tmp/'frame.png').write_bytes(image)
  subprocess.run(['ffmpeg','-hide_banner','-loglevel','error','-loop','1','-i',str(tmp/'frame.png'),'-t','40','-r','2','-c:v','libvpx','-threads','1','-b:v','40k','-an',str(tmp/'video.webm')],check=True,timeout=40);video=(tmp/'video.webm').read_bytes()
  videos=[{'name':f'video{i:03d}.mp4','path':f'video{i:03d}.mp4','directory':False,'size':len(video),'modified':1,'revision':'1','type':'video/mp4'} for i in range(200)]
  gallery=[{'id':f'{i:064x}','path':f'gallery{i:03d}.mp4','kind':'video','size':len(video),'modified':1,'created':1,'url':f'/api/v2/media/assets/{i:064x}'} for i in range(230)]
  class Handler(http.server.BaseHTTPRequestHandler):
   def log_message(self,*args):pass
   def reply(self,data,ctype='application/json',status=200):
    if isinstance(data,dict):data=json.dumps(data).encode()
    self.send_response(status);self.send_header('Content-Type',ctype);self.send_header('Content-Length',str(len(data)));self.send_header('Cache-Control','no-store');self.end_headers()
    with contextlib.suppress(BrokenPipeError,ConnectionResetError):self.wfile.write(data)
   def do_POST(self):self.reply({'v':1,'request_id':'fixture','error':{'code':'fixture-unavailable'}},status=503)
   def do_GET(self):
    u=urllib.parse.urlsplit(self.path);q=urllib.parse.parse_qs(u.query);requests.append(u.path+'?'+u.query)
    if u.path=='/api/v2/media/gallery':
     cursor=q.get('cursor',[''])[0];index=int(cursor or 0);return self.reply({'v':1,'request_id':'fixture','items':gallery[index:index+100],'next_cursor':str(index+100) if index+100<len(gallery) else None})
    if u.path.startswith('/api/v2/files/preview') or u.path.startswith('/api/v2/media/assets/'):
     raw=video;start=0;end=len(raw)-1;status=200;m=re.fullmatch(r'bytes=(\d+)-(\d*)',self.headers.get('Range',''))
     if m:start=int(m[1]);end=min(end,int(m[2]) if m[2] else end);status=206
     if start>end:return self.reply(b'',status=416)
     self.send_response(status);self.send_header('Content-Type','video/webm');self.send_header('Content-Length',str(end-start+1));self.send_header('Accept-Ranges','bytes')
     if status==206:self.send_header('Content-Range',f'bytes {start}-{end}/{len(raw)}')
     self.end_headers()
     with contextlib.suppress(BrokenPipeError,ConnectionResetError):self.wfile.write(raw[start:end+1])
     return
    if u.path=='/api/v2/files/thumbnail':return self.reply(image,'image/png')
    if u.path=='/api/v2/files/list':return self.reply({'v':1,'request_id':'fixture','items':ROWS,'total':len(ROWS),'folders':2,'next_cursor':None})
    if u.path.startswith('/api/'):return self.reply({'v':1,'request_id':'fixture','error':{'code':'fixture-unavailable'}},status=503)
    rel='index.html' if u.path=='/' else u.path.removeprefix('/assets/').lstrip('/');f=(web/rel).resolve()
    if not f.is_relative_to(web) or not f.is_file() or f.is_symlink():return self.reply(b'',status=404)
    self.reply(f.read_bytes(),mimetypes.guess_type(f.name)[0] or 'application/octet-stream')
  server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler);threading.Thread(target=server.serve_forever,daemon=True).start();base=f'http://127.0.0.1:{server.server_port}'
  with sync_playwright() as pw:
   browser=pw.chromium.launch(executable_path='/snap/bin/chromium',headless=True,args=['--disable-dev-shm-usage','--no-proxy-server','--disable-background-networking'])
   configurations=[('mobile',390,844,True,False),('desktop',1440,900,False,False)] if a.quick else [('small',320,568,True,False),('mobile',390,844,True,False),('android',390,844,True,True),('landscape',844,390,True,True),('tablet',768,1024,True,False),('desktop',1440,900,False,False)]
   for label,width,height,touch,android in configurations:
    ctx=browser.new_context(viewport={'width':width,'height':height},device_scale_factor=1,is_mobile=touch,has_touch=touch,service_workers='block',locale='ko-KR');page=ctx.new_page();page.set_default_timeout(8000);pageerrors=[];page.on('pageerror',lambda e:pageerrors.append(str(e)));ctx.route('**/*',lambda route:route.continue_() if route.request.url.startswith(base+'/') else route.abort())
    def ck(name,ok,detail=None):check(label+' '+name,ok,detail)
    def setup(rows=videos):
     page.evaluate(SETUP,rows);page.evaluate("document.querySelector('#fileList').className='file-list'");print('SETUP '+label,flush=True);page.evaluate("sortKey='name';ascending=true;fileListPaged=false;fileListCursor='';renderFiles();for(let i=0;i<10&&fileRenderCount<fileRenderRows.length;i++)appendFileRenderBatch(fileRenderToken);clearFileRenderObserver();");page.wait_for_timeout(150)
    def open_video(index=120):
     target=page.locator(f'#fileList [data-path="video{index:03d}.mp4"] .file-name');target.scroll_into_view_if_needed();target.click();page.wait_for_function("viewerPlayer?.media?.readyState>=1 && !!viewerPlayer.root.querySelector('.sp-extras')");page.wait_for_timeout(100)
    def close():page.evaluate('closeViewer()');page.wait_for_timeout(200)
    try:
     print('START '+label,flush=True);page.goto(base,wait_until='domcontentloaded');print('LOADED '+label,flush=True);page.wait_for_function("typeof openViewer==='function'&&!!window.ShNASBrowsePosition");page.wait_for_timeout(900)
     if android:page.evaluate("document.documentElement.dataset.platform='android-app';document.documentElement.classList.add('android-main-scroll-root')")
     setup();target=page.locator('#fileList [data-path="video120.mp4"] .file-name');target.scroll_into_view_if_needed();page.wait_for_timeout(120);before=target.bounding_box();scroll_before=page.evaluate('({win:scrollY,main:document.querySelector("#mainContent").scrollTop})');target.click();page.wait_for_function('viewerPlayer?.media?.readyState>=1');close();after=target.bounding_box()
     ck('close restores same file viewport',abs(before['y']-after['y'])<=3,{'before':before,'after':after,'scroll':scroll_before});ck('close keeps loaded rows',page.locator('#fileList>.file-row').count()==200)
     # Real Fullscreen API plus the visible close button, not a simulated fullscreen flag.
     open_video(120);page.evaluate('viewerPlayer.showChrome()');page.locator('.sp-full').click();page.wait_for_function('!!document.fullscreenElement');ck('actual fullscreen enters',True);page.evaluate('viewerPlayer.showChrome()');page.locator('#viewerClose').click();page.wait_for_function('!document.fullscreenElement');page.wait_for_timeout(220);returned=target.bounding_box();ck('actual fullscreen close returns to current row',returned and -1<=returned['y']<height-70,returned)

     open_video();page.evaluate("viewerPlayer.root.querySelector('.sp-fit').value='cover';viewerPlayer.root.querySelector('.sp-fit').dispatchEvent(new Event('change'));viewerPlayer.root.querySelector('.sp-repeat').click();")
     moved=page.evaluate('ShNASMediaNavigation.navigate(1)');page.wait_for_function("viewerPath==='video121.mp4'");ck('next preserves fit and repeat',page.evaluate("viewerPlayer.root.dataset.fit==='cover'&&viewerPlayer.media.loop"));close();y=page.locator('[data-path="video121.mp4"] .file-name').bounding_box()['y'];ck('close after Next returns to current video',-1<=y<height-90,y)
     open_video(121);page.set_viewport_size({'width':max(800,height),'height':max(390,min(width,600))});page.wait_for_timeout(180);close();y=page.locator('[data-path="video121.mp4"] .file-name').bounding_box()['y'];ck('rotation returns to visible current row',-1<=y<page.viewport_size['height']-55,y);page.set_viewport_size({'width':width,'height':height});page.wait_for_timeout(180)
     setup();open_video(120);page.evaluate("closeViewer();openViewer(items[10]);");page.wait_for_timeout(120);ck('stale restore cannot close reopened viewer',page.evaluate("!document.querySelector('#viewer').classList.contains('hidden')&&viewerPath==='video010.mp4'"));close()
     open_video(120);page.evaluate("items=items.filter(x=>x.path!=='video120.mp4');document.querySelector('[data-path=\"video120.mp4\"]').remove()");close();ck('removed file does not force first row',page.evaluate("Math.max(scrollY,document.querySelector('#mainContent').scrollTop)>500"))
     setup();page.evaluate("window.__originalJson=json;window.__searchResolvers={};json=(url,opt)=>url.startsWith('/api/v2/search?')?new Promise((resolve,reject)=>{window.__searchResolvers[new URL(url,location.origin).searchParams.get('q')]={resolve,reject}}):window.__originalJson(url,opt);loadSearch({q:'old'});loadSearch({q:'new'});void 0;")
     page.evaluate("__searchResolvers.new.resolve({items:[{path:'new.txt',name:'new.txt'}]})");page.wait_for_timeout(30);page.evaluate("__searchResolvers.old.resolve({items:[{path:'old.txt',name:'old.txt'}]})");page.wait_for_timeout(40);ck('older response cannot overwrite new query',page.locator('#searchResults b').all_text_contents()==['new.txt'])
     page.evaluate("loadSearch({q:'clear'});exitSearch();__searchResolvers.clear.resolve({items:[]})");page.wait_for_timeout(60);ck('late empty response cannot pollute cleared search',page.evaluate("!searchActive&&document.querySelector('#searchStatus').textContent===''&&document.querySelector('#searchEmpty').classList.contains('hidden')"))
     page.evaluate("loadSearch({q:'other'});scope='shared';__searchResolvers.other.resolve({items:[{name:'wrong-owner',path:'wrong.txt'}]})");page.wait_for_timeout(30);ck('scope change fences search publication',not page.locator('#searchResults').inner_text());page.evaluate('json=window.__originalJson;delete window.__searchResolvers;scope="home";exitSearch()')
     # Search result and hidden folder row can share a path; restore the visible result.
     setup();page.evaluate("window.__searchJson=json;json=async(url,opt)=>url.startsWith('/api/v2/search?')?{items:items.slice(0,160)}:window.__searchJson(url,opt);void 0;");page.evaluate("loadSearch({q:'video'})");search_target=page.locator('[data-search-open="video120.mp4"]');search_target.scroll_into_view_if_needed();search_before=search_target.bounding_box();search_target.click();page.wait_for_function('viewerPlayer?.media?.readyState>=1');close();search_after=search_target.bounding_box();ck('search viewer close restores visible search anchor',search_after and abs(search_before['y']-search_after['y'])<=3,{'before':search_before,'after':search_after});page.evaluate('json=window.__searchJson;exitSearch()')
     # Composition events must not issue queries until Korean text composition completes.
     page.evaluate("window.__searchCalls=0;window.__loadSearch=loadSearch;loadSearch=()=>{window.__searchCalls++;};document.querySelector('#search').dispatchEvent(new CompositionEvent('compositionstart'));document.querySelector('#search').value='한';document.querySelector('#search').dispatchEvent(new InputEvent('input',{isComposing:true,bubbles:true}));")
     page.wait_for_timeout(400);ck('IME composition does not issue partial search',page.evaluate('__searchCalls===0'));page.evaluate("document.querySelector('#search').dispatchEvent(new CompositionEvent('compositionend'))");page.wait_for_timeout(180);ck('IME completion issues one search',page.evaluate('__searchCalls===1'));page.evaluate('loadSearch=window.__loadSearch;delete window.__loadSearch;document.querySelector("#search").value="";exitSearch()')
     # Keep gallery pagination deliberate: first render, explicit page 2, then player-driven page 3.
     page.evaluate('gallery=true;');page.evaluate('loadGallery()');page.wait_for_function('window.ShNASGallery?.rows.length>=100');page.evaluate('ShNASGallery.loadMore()');page.wait_for_function('ShNASGallery.rows.length>=200');ck('gallery consumes cursor beyond 100',page.locator('.media-card').count()>=200)
     page.locator('[data-media-path="gallery199.mp4"]').scroll_into_view_if_needed();page.locator('[data-media-path="gallery199.mp4"]').click();page.wait_for_function("viewerPlayer?.media?.readyState>=1");page.evaluate('ShNASMediaNavigation.navigate(1)');page.wait_for_function("viewerPath==='gallery200.mp4'");ck('player crosses gallery page boundary',True);close();ck('gallery close retains all loaded items',page.locator('.media-card').count()==230);ck('gallery close restores current thumbnail',page.locator('[data-media-path="gallery200.mp4"]').bounding_box()['y']<height-50)
     page.evaluate("window.__gallerySearchJson=json;json=async(url,opt)=>url.startsWith('/api/v2/search?')?{items:[]}:window.__gallerySearchJson(url,opt);void 0;");page.evaluate("loadSearch({q:'no-match'})");ck('gallery pager hides while searching',page.locator('.gallery-pager').is_hidden());page.evaluate('exitSearch();json=window.__gallerySearchJson;void 0;');ck('search exit retains gallery cards and pages',page.locator('.media-card').count()==230 and page.evaluate('!searchActive&&gallery'))
     page.evaluate('gallery=false;ShNASGallery.reset()');setup();open_video(2);page.evaluate('viewerPlayer.openSettings()');page.wait_for_timeout(100);ck('navigation preferences exist on this device',page.locator('.mf-navigation-settings input').count()==2);page.evaluate('viewerPlayer.closeSettings(false)')
     page.evaluate("ShNASPlaybackPreferences.save({resume:true});document.querySelector('[data-resume-preference]').checked=true;document.querySelector('[data-resume-preference]').dispatchEvent(new Event('change'));viewerPlayer.media.currentTime=12;");page.wait_for_timeout(150);page.evaluate("viewerPlayer.media.dispatchEvent(new Event('pause'))");close();open_video(2);page.wait_for_timeout(150);ck('opt-in resume offers saved position',page.locator('.sp-resume-prompt').count()==1)
     records=page.evaluate("Object.entries(localStorage).filter(([k])=>k.startsWith('shnas-resume-v1:'))");ck('resume storage contains no filenames or URLs',records and all('video' not in v and '/api/' not in v and 'fixture-user' not in k for k,v in records),records)
     page.evaluate("document.querySelector('.sp-resume-restart').click();viewerPlayer.media.pause();viewerPlayer.openSettings();");page.wait_for_timeout(80)
     srt='1\n00:00:01,000 --> 00:00:03,000\n안녕하세요 <b>자막</b>\n\n2\n00:00:04,000 --> 00:00:06,000\nSecond line\n'
     page.locator('.sp-subtitle-file').set_input_files({'name':'fixture.srt','mimeType':'application/x-subrip','buffer':srt.encode()});page.wait_for_function("Array.from(viewerPlayer.media.textTracks).some(x=>x.cues?.length===2)");ck('local SRT renders as native cues',page.evaluate("Array.from(viewerPlayer.media.textTracks).find(x=>x.cues?.length===2).cues[0].text==='안녕하세요 자막'"));page.locator('.sp-caption-offset').fill('1.5');page.locator('.sp-caption-offset').dispatch_event('change');ck('subtitle offset adjusts native cue',page.evaluate("Array.from(viewerPlayer.media.textTracks).find(x=>x.cues?.length===2).cues[0].startTime===2.5"));page.screenshot(path=str(out/(label+'-player-settings.png')));close()
     # Explicitly clearing history must not recreate the same entry on close.
     open_video(2);page.evaluate("viewerPlayer.media.currentTime=14;viewerPlayer.media.dispatchEvent(new Event('pause'));viewerPlayer.openSettings()");page.locator('.sp-clear-history').click();close();ck('clear history stays cleared after closing',page.evaluate("Object.entries(localStorage).filter(([k])=>k.startsWith('shnas-resume-v1:')).every(([,v])=>JSON.parse(v).length===0)"))
     page.evaluate('privacyMode=true');open_video(3);ck('privacy mode disables resume persistence',page.locator('[data-resume-preference]').is_disabled());close();page.evaluate('privacyMode=false')
     setup();hit=page.locator('[data-path="video000.mp4"] .file-select');hit.scroll_into_view_if_needed();r=hit.bounding_box();hit.click(position={'x':2,'y':2});ck('44px checkbox label is actionable at edge',r['width']>=44 and r['height']>=44 and page.evaluate("selected.has('video000.mp4')"),r)
     page.evaluate("showLogin();document.querySelector('#password').value='synthetic';document.querySelector('.ui-password-toggle[aria-controls=\"password\"]').click();document.documentElement.dataset.customTheme='persona4';ShNASUIDetails.sync();");ck('theme switch remasks revealed password',page.locator('#password').get_attribute('type')=='password');page.evaluate("delete document.documentElement.dataset.customTheme");setup(ROWS)
     page.evaluate(SHOW,'settings');page.evaluate('loadSettings()');page.wait_for_timeout(250);page.locator('#settingsPage .ui-settings-query').fill('비밀번호');page.wait_for_timeout(80);ck('settings search filters by feature name',page.evaluate("Array.from(document.querySelectorAll('#settingsPage [data-ui-filtered=false]')).some(x=>x.textContent.includes('비밀번호'))"));page.screenshot(path=str(out/(label+'-settings-search.png')))
     page.evaluate(SHOW,'files');setup(ROWS);page.evaluate("loadUIFeature('actions')");page.wait_for_function('!!window.ShNASFileActions')
     page.evaluate("window.__decision=null;ShNASFileActions.confirm('두 파일을 처리할까요?').then(x=>window.__decision=x);void 0;");page.wait_for_selector('.ui-confirm-dialog[open]');ck('confirmation defaults focus to cancel',page.evaluate("document.activeElement.matches('[data-confirm-cancel]')"));page.keyboard.press('Escape');page.wait_for_timeout(40);ck('Escape never confirms action',page.evaluate('__decision===false'))
     page.evaluate("window.__decision=null;ShNASFileActions.confirm('이전 계정의 작업').then(x=>window.__decision=x);ShNASFileActions.reset()");page.wait_for_timeout(30);ck('reset cancels pending confirmations',page.evaluate('__decision===false'))
     # Exact trash ID is the only undo target, with fixed namespace and principal.
     page.evaluate("window.__restoreCalls=[];window.__post=post;post=async(url,body)=>{__restoreCalls.push({url,body});return {v:1};};ShNASFileActions.receipt({trash_id:'only-this-trash'},'home',{generation:sessionGeneration,owner:me.id,scope:'home'});")
     page.locator('[data-undo-trash]').click();page.wait_for_timeout(80);ck('undo restores exact server receipt',page.evaluate("__restoreCalls.length===1&&__restoreCalls[0].body.id==='only-this-trash'&&__restoreCalls[0].body.scope==='home'"));page.evaluate("ShNASFileActions.reset();ShNASFileActions.receipt({trash_id:'should-not-restore'},'shared',{generation:sessionGeneration,owner:me.id,scope:'shared'})");ck('permanent shared deletion has no undo',page.locator('[data-undo-trash]').count()==0);page.evaluate('post=window.__post;ShNASFileActions.reset()')
     # Failed-only copy retry must not replay a successful item or change destination.
     page.evaluate("window.__transferCalls=[];window.__transferPost=post;post=async(url,body)=>{if(url==='/api/v2/files/copy'){__transferCalls.push(body);if(body.path==='fail.txt'&&__transferCalls.filter(x=>x.path==='fail.txt').length===1)throw Error('synthetic failure');return {v:1};}return window.__transferPost(url,body);};void 0;");page.evaluate("ShNASFileActions.transferFiles('copy',['ok.txt','fail.txt'],'destination')");ck('batch result lists only failed item for retry',page.locator('[data-retry-failed]').count()==1);page.locator('[data-retry-failed]').click();page.locator('[data-confirm-accept]').click();page.wait_for_function('__transferCalls.length===3');ck('retry skips successful copy and retains destination',page.evaluate("__transferCalls.filter(x=>x.path==='ok.txt').length===1&&__transferCalls.filter(x=>x.path==='fail.txt').length===2&&__transferCalls.every(x=>x.destination==='destination')"));page.evaluate('post=window.__transferPost;ShNASFileActions.reset()')
     page.evaluate("window.__decision=null;ShNASFileActions.confirm('잠깐 기다린 작업').then(v=>window.__decision=v);void 0;");page.locator('[data-confirm-cancel]').wait_for();page.evaluate("path='different-folder'");page.locator('[data-confirm-accept]').click();page.wait_for_timeout(40);ck('changing folder invalidates pending confirmation',page.evaluate('__decision===false'));page.evaluate("path=''")
     # Lazy administration exposes the complete methods without replacing shell dispatchers.
     original=page.evaluate('String(loadUsers)');page.evaluate("loadUIFeature('admin')");ck('admin module exports all extracted implementations',page.evaluate('Object.keys(ShNASAdminPanels).length===19'));ck('admin loading keeps guarded dispatchers',page.evaluate('String(loadUsers)')==original)
     # No stale restore after logout; no accidental account history or subtitle leftovers.
     setup();open_video(120);page.evaluate('showLogin();closeViewer()');page.wait_for_timeout(120);ck('logout prevents private view restore',page.evaluate("me===null&&document.querySelector('#fileList').childElementCount===0&&document.querySelector('#viewer').classList.contains('hidden')"));ck('no JavaScript exceptions',not pageerrors,pageerrors)
    except Exception as error:
     errors.append({'case':label,'error':str(error),'js':pageerrors});print(label,str(error),flush=True)
     with contextlib.suppress(Exception):page.screenshot(path=str(out/(label+'-failure.png')))
    finally:ctx.close()
   browser.close()
  server.shutdown();server.server_close()
 names=['app-ui-r215.js','browse-position-r215.js','gallery-r215.js','media-navigation-r215.js','shnas-player-r215.js','media-experience-r215.js','file-actions-r215.js','ui-details-r215.js','ui-system-r215.css','admin-panels-r215.js','theme-assets-r215.js','index.html','sw.js']
 result={'passed':not errors and all(c['passed'] for c in checks),'count':len(checks),'checks':checks,'errors':errors,'scope':'Real frontend against synthetic loopback fixtures; no real user, device or production write','source_sha256':{n:hashlib.sha256((web/n).read_bytes()).hexdigest() for n in names},'gallery_requests':[x for x in requests if x.startswith('/api/v2/media/gallery')],'physical_device_test':False};(out/'result.json').write_text(json.dumps(result,ensure_ascii=False,indent=2));print(json.dumps({'passed':result['passed'],'count':result['count'],'errors':errors},ensure_ascii=False));return 0 if result['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
