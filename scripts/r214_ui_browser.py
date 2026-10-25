#!/usr/bin/env python3
"""Render the actual shell against synthetic in-memory data on loopback. No NAS accounts/files."""
from pathlib import Path
import argparse,contextlib,hashlib,http.server,json,mimetypes,threading,urllib.parse
from playwright.sync_api import sync_playwright
ROWS=[{'name':name,'path':name,'directory':folder,'size':size,'modified':1792281600,'revision':'1','type':mime} for name,folder,size,mime in [('프로젝트',True,0,'inode/directory'),('공유 문서',True,0,'inode/directory'),('2026년 제품 개선 계획.pdf',False,1245567,'application/pdf'),('회의록과 결정 사항.txt',False,18304,'text/plain'),('매우긴파일이름_모바일에서도_메뉴나_크기와_겹치면안됩니다_2026.txt',False,94720,'text/plain'),('Archive-2026.zip',False,987345678,'application/zip'),('Preview.html',False,1800,'text/html'),('빈 문서.txt',False,0,'text/plain')]]
SETUP='''rows=>{sessionGeneration++;me={id:'fixture-user',username:'테스트 사용자',role:'admin',guest:false,state:'active',quota_bytes:107374182400,usage_bytes:26843545600,created:1767225600,profile:{display_name:'테스트 사용자',email:'qa@example.test',timezone:'Asia/Seoul'}};privacyMode=false;scope='home';path='';currentPage='files';gallery=false;grid=false;Object.assign(capabilities,{resumable_upload:true,media:true,calendar:true,contacts:true});items=rows;fileListPaged=false;fileListCursor='';fileListTotal=rows.length;teamFolders=[];document.querySelector('#login').classList.add('hidden');document.querySelector('#app').classList.remove('hidden');document.querySelector('#splash')?.classList.add('hidden');document.querySelector('#toast').replaceChildren();document.querySelector('#fileList').classList.remove('grid','media-grid');renderFiles();applyLocale();document.querySelector('#count').removeAttribute('data-i18n');document.querySelector('#count').textContent=t('count.items',rows.length);renderAccountButton();setDrawer(false);window.ShNASUIDetails?.sync();}'''
SHOW='''name=>{for(const page of document.querySelectorAll('#mainContent>.workspace'))page.classList.toggle('hidden',page.id!==name+'Page');currentPage=name;document.querySelector('#title').dataset.i18n='page.'+name;document.querySelector('#title').textContent=t('page.'+name);document.querySelectorAll('#app .files-only').forEach(e=>e.classList.toggle('hidden',name!=='files'));document.querySelectorAll('[data-page]').forEach(e=>e.setAttribute('aria-current',e.dataset.page===name?'page':'false'));window.scrollTo(0,0);document.querySelector('#mainContent').scrollTop=0;window.ShNASUIDetails?.sync();}'''
CONTACTS=[{'id':'c'+str(i),'full_name':n,'organization':'제품 디자인팀','email':'a.very.long.email.address.for.layout.testing@example.test','phone':'010-1234-5678','note':'모바일과 데스크톱에서 연락처 정보를 확인합니다.'} for i,n in enumerate(['김서연','Alex Morgan','이도윤'])]
def main():
 ap=argparse.ArgumentParser();ap.add_argument('--web',type=Path,default=Path(__file__).resolve().parents[1]/'web');ap.add_argument('--output',type=Path,required=True);ap.add_argument('--quick',action='store_true');ap.add_argument('--baseline',action='store_true');args=ap.parse_args();web=args.web.resolve();out=args.output;out.mkdir(parents=True,exist_ok=True);checks=[];errors=[];shots=[];blocked=[]
 class Handler(http.server.BaseHTTPRequestHandler):
  def log_message(self,*a):pass
  def reply(self,data,kind='application/json',status=200):
   if isinstance(data,dict):data=json.dumps(data).encode()
   self.send_response(status);self.send_header('Content-Type',kind);self.send_header('Cache-Control','no-store');self.send_header('Content-Length',str(len(data)));self.end_headers()
   with contextlib.suppress(BrokenPipeError,ConnectionResetError):self.wfile.write(data)
  def do_POST(self):self.reply({'v':1,'error':{'code':'fixture-readonly'}},status=403)
  def do_GET(self):
   url=urllib.parse.urlsplit(self.path);q=urllib.parse.parse_qs(url.query)
   if url.path.startswith('/api/'):
    if 'files/list' in url.path:return self.reply({'v':1,'items':ROWS,'entries':ROWS,'next_cursor':None,'total':len(ROWS)})
    if 'collections' in url.path:return self.reply({'v':1,'collections':[]})
    if 'session' in url.path and '/security/' not in url.path:return self.reply({'error':{'code':'authentication-required'}},status=401)
    return self.reply({'v':1,'error':{'code':'fixture-unavailable'}},status=403)
   rel='index.html' if url.path=='/' else url.path.removeprefix('/assets/').lstrip('/');target=(web/rel).resolve()
   if not target.is_relative_to(web) or not target.is_file():return self.reply(b'',status=404)
   return self.reply(target.read_bytes(),mimetypes.guess_type(target.name)[0] or 'application/octet-stream')
 server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler);threading.Thread(target=server.serve_forever,daemon=True).start();base=f'http://127.0.0.1:{server.server_port}'
 def check(name,ok,detail=None):checks.append({'name':name,'passed':bool(ok),'detail':detail})
 views=[(390,844,True),(1440,900,False)] if args.quick else [(320,568,True),(390,844,True),(600,900,True),(768,1024,True),(844,390,True),(1024,768,False),(1440,900,False)]
 with sync_playwright() as pw:
  browser=pw.chromium.launch(executable_path='/snap/bin/chromium',headless=True,args=['--disable-dev-shm-usage','--disable-background-networking','--no-proxy-server'])
  for width,height,touch in views:
   for theme in ['light','dark']:
    tag=f'{width}x{height}-{theme}';ctx=browser.new_context(viewport={'width':width,'height':height},device_scale_factor=1,is_mobile=touch,has_touch=touch,service_workers='block',locale='ko-KR');page=ctx.new_page();page.set_default_timeout(7000);case=[];page.on('pageerror',lambda e:case.append(str(e)))
    def guard(route):
     if route.request.url.startswith(base+'/'):route.continue_()
     else:blocked.append(route.request.url.split('?')[0]);route.abort()
    page.route('**/*',guard)
    def shot(name):
     dest=out/(tag+'-'+name+'.png');page.screenshot(path=str(dest));shots.append(str(dest))
    def layout(name):
     page.wait_for_timeout(180)
     geometry=page.evaluate('''()=>{const rect=e=>{const b=e.getBoundingClientRect();return {name:e.id||e.className,x:b.x,y:b.y,w:b.width,h:b.height}};return {width:innerWidth,doc:document.documentElement.scrollWidth,header:rect(document.querySelector('#mainContent>header')),cards:[...document.querySelectorAll('#mainContent>.workspace:not(.hidden) .setting-card,#mainContent>.workspace:not(.hidden) .contact-card')].filter(e=>e.getClientRects().length).map(rect),rows:[...document.querySelectorAll('#fileList>.file-row')].slice(0,3).map(rect)}}''')
     check(tag+' '+name+' page fits',geometry['doc']<=width+1,geometry)
     check(tag+' '+name+' cards contained',all(c['x']>=-1 and c['x']+c['w']<=width+1 for c in geometry['cards']),geometry['cards'])
     if name=='files':check(tag+' list rows contained',all(c['x']>=-1 and c['x']+c['w']<=width+1 for c in geometry['rows']),geometry['rows'])
     shot(name)
    try:
     page.goto(base,wait_until='domcontentloaded');page.wait_for_function("typeof renderFiles==='function'");page.wait_for_timeout(1000)
     if touch and width in [390,844]:page.evaluate("document.documentElement.dataset.platform='android-app'")
     page.evaluate('theme=>{document.documentElement.dataset.theme=theme;delete document.documentElement.dataset.customTheme;showLogin();}',theme);page.wait_for_timeout(120);shot('login')
     if not args.baseline:
      check(tag+' password reveal available',page.locator('#login .ui-password-toggle[aria-controls="password"]').count()==1)
      page.locator('#password').fill('not-a-real-secret');page.locator('#login .ui-password-toggle[aria-controls="password"]').click();check(tag+' reveal is opt-in',page.locator('#password').get_attribute('type')=='text')
      page.evaluate("document.dispatchEvent(new Event('visibilitychange'))")
     page.evaluate(SETUP,ROWS);page.wait_for_timeout(150)
     check(tag+' rows rendered',page.locator('#fileList>.file-row').count()==len(ROWS))
     layout('files')
     if touch and width<=768 and not args.baseline:
      page.locator('#fileList>.file-row').last.scroll_into_view_if_needed();page.wait_for_timeout(100);last=page.locator('#fileList>.file-row').last.bounding_box();nav=page.locator('#app .bottom').bounding_box();check(tag+' final row can clear fixed navigation',last and nav and last['y']+last['height']<=nav['y']+1,{'row':last,'nav':nav});page.evaluate("window.scrollTo(0,0);document.querySelector('#mainContent').scrollTop=0")
     if not args.baseline:
      colors=page.evaluate("()=>{const r=getComputedStyle(document.documentElement);return Object.fromEntries(['--ink','--muted','--panel','--ui-accent','--ui-on-accent'].map(k=>[k,r.getPropertyValue(k).trim()]));}")
      def luminance(color):
       value=color.lstrip('#');value=value if len(value)==6 else ''.join(c*2 for c in value);rgb=[int(value[i:i+2],16)/255 for i in (0,2,4)];v=[x/12.92 if x<=.04045 else ((x+.055)/1.055)**2.4 for x in rgb];return .2126*v[0]+.7152*v[1]+.0722*v[2]
      def contrast(a,b):
       x,y=sorted([luminance(a),luminance(b)]);return (y+.05)/(x+.05)
      for fg,bg in [('--ink','--panel'),('--muted','--panel'),('--ui-on-accent','--ui-accent')]:
       ratio=contrast(colors[fg],colors[bg]);check(tag+' text token contrast '+fg,ratio>=4.5,round(ratio,2))
      before_media=page.locator('#viewer').get_attribute('class');page.evaluate("document.documentElement.dataset.customTheme='persona4';window.ShNASUIDetails.sync()");check(tag+' custom theme keeps separate colors',page.evaluate("getComputedStyle(document.documentElement).getPropertyValue('--paper').trim()")!=colors['--panel'] or page.evaluate("getComputedStyle(document.documentElement).getPropertyValue('--ink').trim()")!=colors['--ink']);page.evaluate("delete document.documentElement.dataset.customTheme;window.ShNASUIDetails.sync()")
     if not args.baseline:
      check(tag+' hidden login masks password',page.locator('#password').get_attribute('type')=='password')
      size=page.locator('#newFolder').bounding_box();check(tag+' folder action target',size and size['width']>= (43.5 if touch and width<=768 else 37.5) and size['height']>= (43.5 if touch and width<=768 else 37.5),size)
      # Keyboard search preserves the original action path; no synthetic network submit.
      page.locator('#title').click();page.keyboard.press('/');check(tag+' slash focuses search',page.locator('#search').evaluate('e=>e===document.activeElement'))
      page.locator('#search').fill('찾을 파일');page.locator('.ui-search-clear').click();check(tag+' clear resets query',page.locator('#search').input_value()=='')
     (page.locator('#newFolder').evaluate('e=>e.click()') if args.baseline else page.locator('#newFolder').click());page.wait_for_selector('#modal[open]');page.wait_for_timeout(120);shot('dialog')
     box=page.locator('#modal').bounding_box();check(tag+' dialog within viewport',box and box['x']>=0 and box['x']+box['width']<=width+1 and box['height']<=height+1,box)
     check(tag+' dialog focuses input',page.evaluate("document.activeElement?.matches('#modal input')"));page.keyboard.press('Escape');check(tag+' dialog Escape closes',not page.locator('#modal').evaluate('e=>e.open'))
     page.evaluate("rowMenu('<p class=\"row-menu-title\">메뉴 테스트</p>'+Array.from({length:25},(_,i)=>'<button type=\"button\">추가 작업 '+(i+1)+'</button>').join(''),document.querySelector('#accountMenu'))")
     page.wait_for_timeout(100);shot('menu');menu=page.locator('#rowMenu').bounding_box();check(tag+' menu contained',menu and menu['x']>=0 and menu['x']+menu['width']<=width+1 and menu['height']<=height,menu)
     page.locator('#rowMenu').evaluate('e=>e.scrollTop=100');page.wait_for_timeout(80)
     if not args.baseline:check(tag+' menu survives internal scroll',page.locator('#rowMenu').count()==1)
     page.evaluate('closeRowMenu(false)')
     page.evaluate("grid=true;document.querySelector('#fileList').classList.add('grid')");layout('grid');page.evaluate("grid=false;document.querySelector('#fileList').classList.remove('grid')")
     page.evaluate(SHOW,'settings');page.evaluate('loadSettings()');page.wait_for_timeout(100);layout('settings')
     if not args.baseline:
      links=page.locator('#settingsPage .ui-section-nav a');check(tag+' settings section shortcuts',links.count()>=4)
      before=page.url;links.last.click();page.wait_for_timeout(350);check(tag+' section shortcut preserves app route',page.url==before);check(tag+' section shortcut marks current',links.last.get_attribute('aria-current')=='true')
     page.evaluate(SHOW,'contacts');page.evaluate('cs=>{contactsCollectionId="fixture";pimContacts=cs;renderContacts();}',CONTACTS);layout('contacts')
     page.locator('[data-contact-view]').first.click();page.wait_for_timeout(80);shot('contact-detail');page.keyboard.press('Escape')
     page.evaluate(SHOW,'calendar');page.evaluate('''()=>{pimCalendars=[{id:'fixture',display_name:'내 캘린더',color:'#24664d',read_only:false}];calendarCollectionId=pimSelect(document.querySelector('#calendarCollection'),pimCalendars,'fixture');calendarAnchor=new Date(2026,9,1);document.querySelector('#calendarRange').textContent=pimRangeLabel(calendarAnchor);calendarSelectedDateKey='2026-10-18';pimEvents=[{id:'e1',title:'디자인 상세 검토',start:1792285200,end:1792288800,all_day:false,location:'회의실'}];renderCalendarWeekdays();renderCalendar();}''');layout('calendar')
     page.evaluate(SHOW,'trash');page.locator('#trashEmpty').evaluate("e=>e.classList.remove('hidden')");layout('trash')
     page.evaluate(SHOW,'admin');layout('admin')
     if not args.baseline:check(tag+' admin section shortcuts',page.locator('#adminPage .ui-section-nav a').count()>=5)
     page.evaluate(SHOW,'files');page.evaluate(SETUP,ROWS)
     if not args.baseline:
      page.evaluate("locale='en';applyLocale();window.ShNASUIDetails.sync()");page.wait_for_timeout(120);check(tag+' English clear label localized',page.locator('.ui-search-clear').get_attribute('aria-label')=='Clear search');layout('english-files')
      page.evaluate("locale='ko';applyLocale();window.ShNASUIDetails.sync();document.querySelector('#fileList>.file-row input').click()");page.wait_for_timeout(80);selection=page.locator('#selectionCount').bounding_box();check(tag+' selection state stays on screen',selection and selection['x']>=-1 and selection['x']+selection['width']<=width+1,selection);shot('selection');page.evaluate("selected.clear();renderFiles()")
      page.evaluate("()=>{window.__textOriginal=[...document.querySelectorAll('#mainContent>header h1,#filesPage button,#filesPage b,#filesPage small,#filesPage .size,#filesPage .kind,#filesPage .modified')].filter(e=>e.getClientRects().length).map(e=>[e,e.getAttribute('style'),parseFloat(getComputedStyle(e).fontSize)]);for(const [e,,size]of window.__textOriginal)e.style.setProperty('font-size',size*2+'px','important');}");layout('text-200');page.evaluate("()=>{for(const [e,style]of window.__textOriginal){if(style===null)e.removeAttribute('style');else e.setAttribute('style',style);}delete window.__textOriginal;}")
     page.evaluate(SHOW,'files');page.evaluate('items=[];renderFiles()');layout('empty')
     if touch and width<=768:
      page.locator('#menu').click();page.wait_for_timeout(250);shot('drawer');check(tag+' drawer reachable',page.locator('#rail').bounding_box()['x']>=-1);page.keyboard.press('Escape');check(tag+' drawer Escape closes',page.locator('#menu').get_attribute('aria-expanded')=='false')
     check(tag+' no JS exceptions',not case,case)
    except Exception as e:errors.append({'case':tag,'error':str(e),'js':case});print(tag,str(e),flush=True)
    finally:ctx.close()
  browser.close()
 server.shutdown();server.server_close()
 report={'kind':'r214-real-shell-synthetic-data','passed':not errors and all(c['passed'] for c in checks),'checks':checks,'count':len(checks),'errors':errors,'screenshots':shots,'source_sha256':{n:hashlib.sha256((web/n).read_bytes()).hexdigest() for n in ['index.html','ui-system-r215.css','ui-details-r215.js','app-ui-r215.js'] if (web/n).exists()},'scope':'Real frontend; synthetic read-only loopback API; no production account or device','blocked_external':sorted(set(blocked))}
 (out/'result.json').write_text(json.dumps(report,ensure_ascii=False,indent=2));print(json.dumps({k:report[k] for k in ['passed','count','errors']},ensure_ascii=False));print('FAILURES',json.dumps([c for c in checks if not c['passed']],ensure_ascii=False)[:7000]);return 0 if report['passed'] or args.baseline else 1
if __name__=='__main__':raise SystemExit(main())
