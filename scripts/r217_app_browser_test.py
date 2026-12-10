#!/usr/bin/env python3
"""Real frontend against bounded synthetic App Center API fixtures; no production writes."""
from pathlib import Path
import argparse,contextlib,hashlib,http.server,json,mimetypes,threading,time,urllib.parse
from playwright.sync_api import sync_playwright
from r214_ui_browser import SETUP,ROWS

def main():
 p=argparse.ArgumentParser();p.add_argument('--output',required=True,type=Path);a=p.parse_args();a.output.mkdir(parents=True,exist_ok=True);root=Path(__file__).resolve().parents[1];web=root/'web';catalog=json.loads((root/'scripts/fixtures/app_center_test_catalog.json').read_text());checks=[];errors=[];calls=[];state={'admin':True,'delay':0,'last_plan':None}
 def apps():
  result=[]
  for raw in catalog['apps']:
   d={**raw,'installed':False,'state':'available','retained_data':False,'update_available':False,'supports_library':bool(raw.get('library')),'options':{'library':False,'internet':False},'publisher_image':raw['image'],'image_digest':raw['digests']['arm64'],'local_port':56800+raw['index'],'library_path':'/synthetic/AppLibrary/'+raw['id'],'has_initial_password':False,'backup':None}
   result.append(d)
  return result
 class Handler(http.server.BaseHTTPRequestHandler):
  def log_message(self,*args):pass
  def send(self,value,status=200,kind='application/json'):
   data=json.dumps(value,ensure_ascii=False).encode() if isinstance(value,dict) else value;self.send_response(status);self.send_header('Content-Type',kind);self.send_header('Content-Length',str(len(data)));self.send_header('Cache-Control','no-store');self.end_headers()
   with contextlib.suppress(BrokenPipeError,ConnectionResetError):self.wfile.write(data)
  def do_GET(self):
   path=urllib.parse.urlsplit(self.path).path
   if path=='/api/v2/app-center/catalog':
    value={'v':1,'revision':'fixture','architecture':'arm64','apps':apps(),'jobs':[],'can_manage':state['admin'],'disk_free_bytes':20*1024**3,'access':{'configured':False,'public_base':'','mode':'private-only'},'data_policy':'remove-preserves-data'}
    if not state['admin']:
     for app in value['apps']:
      for k in ['local_port','options','library_path','image_digest','publisher_image']:app.pop(k,None)
    time.sleep(state['delay']);return self.send(value)
   if path.startswith('/api/'):
    if path.endswith('/files/list'):return self.send({'v':1,'items':ROWS,'total':len(ROWS),'next_cursor':None})
    return self.send({'v':1,'error':{'code':'fixture-unavailable'}},403)
   rel='index.html' if path=='/' else path.removeprefix('/assets/');target=(web/rel).resolve()
   if not target.is_relative_to(web) or not target.is_file():return self.send(b'',404)
   self.send(target.read_bytes(),kind=mimetypes.guess_type(target.name)[0] or 'application/octet-stream')
  def do_POST(self):
   raw=self.rfile.read(int(self.headers.get('Content-Length','0')));value=json.loads(raw);path=urllib.parse.urlsplit(self.path).path;calls.append({'path':path,'body':value,'csrf_present':bool(self.headers.get('X-CSRF-Token'))})
   if path.endswith('/plan'):
    app=next(x for x in apps() if x['id']==value['id']);state['last_plan']={**value,'plan_id':'b'*64,'image':app['image']+'@'+app['image_digest'],'data_preserved':True,'memory_mb':app['memory_mb'],'cpu':1,'resources':{'disk_free_bytes':20*1024**3}};return self.send(state['last_plan'])
   if path.endswith('/execute'):return self.send({'v':1,'id':'fixture-job','state':'queued'},202)
   return self.send({'v':1,'error':{'code':'fixture-unavailable'}},403)
 server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler);threading.Thread(target=server.serve_forever,daemon=True).start();base=f'http://127.0.0.1:{server.server_port}'
 def check(name,value,detail=None):checks.append({'name':name,'passed':bool(value),'detail':detail});print(('PASS ' if value else 'FAIL ')+name,flush=True)
 with sync_playwright() as pw:
  browser=pw.chromium.launch(executable_path='/snap/bin/chromium',headless=True,args=['--disable-dev-shm-usage','--no-proxy-server'])
  for width,height in [(320,568),(390,844),(768,1024),(844,390),(1440,900)]:
   for theme in ['light','dark']:
    tag=f'{width}x{height}-{theme}';state.update(admin=True,delay=0);context=browser.new_context(viewport={'width':width,'height':height},locale='ko-KR',service_workers='block',has_touch=width<1000,is_mobile=width<1000);page=context.new_page();js=[];page.on('pageerror',lambda e:js.append(str(e)));page.set_default_timeout(9000)
    page.route('**/*',lambda route:route.continue_() if route.request.url.startswith(base+'/') else route.abort())
    try:
     page.goto(base,wait_until='domcontentloaded');page.wait_for_function("typeof renderFiles==='function'&&!!window.ShNASAppCenter");page.wait_for_timeout(800);page.evaluate(SETUP,ROWS);page.evaluate("theme=>{document.documentElement.dataset.theme=theme;csrf='fixture-csrf';setPage('appcenter');}",theme);page.wait_for_selector('.ac-card[data-app-id]');page.wait_for_timeout(150)
     check(tag+' catalogue has 12 real-package cards',page.locator('.ac-card[data-app-id]').count()==12)
     check(tag+' dedicated App Center route',page.evaluate("currentPage==='appcenter'&&new URLSearchParams(location.search).get('page')==='appcenter'"))
     geom=page.evaluate("()=>({width:innerWidth,scroll:document.documentElement.scrollWidth,cards:[...document.querySelectorAll('#appCenterGrid .ac-card')].map(e=>{const r=e.getBoundingClientRect();return {x:r.x,right:r.right,width:r.width}})})")
     check(tag+' no horizontal page overflow',geom['scroll']<=width+1,geom)
     check(tag+' all app cards fit',all(r['x']>=-1 and r['right']<=width+1 for r in geom['cards']))
     buttons=page.locator('.ac-card button').evaluate_all("es=>es.map(e=>({w:e.getBoundingClientRect().width,h:e.getBoundingClientRect().height}))")
     check(tag+' primary action targets at least 44px',all(x['h']>=43.5 and x['w']>=43.5 for x in buttons),buttons[:3])
     check(tag+' private-only access clearly disclosed',('비공개' in page.locator('#appCenterAccess').inner_text()) and page.locator('.ac-card button').filter(has_text='열기').count()==0)
     page.screenshot(path=str(a.output/(tag+'-catalog.png')))
     page.locator('#appCenterSearch').fill('memos');check(tag+' search filters by app name',page.locator('.ac-card').count()==1 and page.locator('.ac-card h3').inner_text()=='Memos')
     page.locator('#appCenterSearch').fill('');page.locator('#appCenterCategories [data-category="media"]').click();check(tag+' media category has 3 apps',page.locator('.ac-card').count()==3);page.locator('#appCenterCategories [data-category="all"]').click()
     page.locator('#appCenterTabs [data-filter="builtin"]').click();check(tag+' 8 built-in features separate from installs',page.locator('.ac-card').count()==8 and page.locator('.ac-card').filter(has_text='설치').count()==0)
     page.locator('#appCenterTabs [data-filter="installed"]').click();check(tag+' empty installed state',page.locator('.ac-empty').count()==1);page.locator('#appCenterTabs [data-filter="all"]').click()
     def primary_contrast(selector):
      button=page.locator(selector)
      for hover in [False,True]:
       if hover:button.hover()
       else:page.mouse.move(0,0)
       page.wait_for_timeout(180)
       colors=button.evaluate("""e=>{const s=getComputedStyle(e),canvas=document.createElement('canvas'),ctx=canvas.getContext('2d');canvas.width=canvas.height=1;const luminance=c=>{ctx.clearRect(0,0,1,1);ctx.fillStyle=c;ctx.fillRect(0,0,1,1);const v=[...ctx.getImageData(0,0,1,1).data].slice(0,3).map(x=>{x/=255;return x<=.04045?x/12.92:((x+.055)/1.055)**2.4});return v[0]*.2126+v[1]*.7152+v[2]*.0722};const a=luminance(s.color),b=luminance(s.backgroundColor);return {ratio:(Math.max(a,b)+.05)/(Math.min(a,b)+.05),ink:s.color,surface:s.backgroundColor}}""")
       check(tag+' '+selector+' '+('hover' if hover else 'normal')+' text contrast',colors['ratio']>=4.5,colors)
     primary_contrast('[data-app-id="memos"] .ac-primary')
     before=len(calls);page.locator('[data-app-id="memos"] .ac-primary').click();page.wait_for_selector('dialog.ac-dialog[open]');check(tag+' opening install does not mutate',len(calls)==before)
     inputs=page.locator('.ac-dialog input[type=checkbox]');check(tag+' internet opt-in defaults off',inputs.count()==1 and not inputs.first.is_checked())
     focus=page.evaluate("document.activeElement?.textContent");check(tag+' cancel focused by default',focus in ['취소','Cancel'])
     box=page.locator('.ac-dialog').bounding_box();check(tag+' review dialog fits viewport',box and box['x']>=0 and box['y']>=0 and box['width']<=width and box['height']<=height,box)
     page.screenshot(path=str(a.output/(tag+'-review.png')))
     primary_contrast('.ac-dialog .ac-primary')
     page.locator('.ac-dialog .ac-primary').click();page.wait_for_function("document.querySelector('.ac-dialog .ac-primary').textContent.includes('확인')&&!document.querySelector('.ac-dialog .ac-primary').disabled")
     check(tag+' plan required before execution',calls[-1]['path'].endswith('/plan') and len(calls)==before+1 and calls[-1]['csrf_present'])
     page.locator('.ac-dialog input[type=checkbox]').check();check(tag+' permission change invalidates approval',page.locator('.ac-dialog .ac-primary').inner_text()=='변경 계획 확인')
     page.locator('.ac-dialog .ac-primary').click();page.wait_for_timeout(150);page.locator('.ac-dialog .ac-primary').click();page.wait_for_selector('dialog.ac-dialog',state='detached');check(tag+' execution includes reviewed options',calls[-1]['path'].endswith('/execute') and calls[-1]['body']['options']['internet'] is True and calls[-1]['body']['expected_plan']=='b'*64)
     page.locator('[data-app-id="memos"] .ac-quiet').click();check(tag+' Android Back closes topmost app dialog',page.evaluate("shnasHandleMediaBack()") is True and page.locator('dialog.ac-dialog').count()==0)
     state['admin']=False;page.evaluate("me={...me,role:'user'};void ShNASAppCenter.load()");page.wait_for_timeout(200);check(tag+' ordinary account has no install buttons',page.locator('.ac-card .ac-primary').count()==0)
     state['admin']=True;state['delay']=.35;page.evaluate("void ShNASAppCenter.load();ShNASAppCenter.reset();sessionGeneration++;me=null");page.wait_for_timeout(500);check(tag+' stale response cannot repopulate logged-out account',page.locator('.ac-card').count()==0 and page.locator('dialog.ac-dialog').count()==0)
     check(tag+' no JavaScript exceptions',not js,js)
    except Exception as e:errors.append({'case':tag,'error':str(e),'js':js});print('ERROR',tag,str(e),flush=True)
    context.close()
  browser.close()
 server.shutdown();server.server_close();names=['app-center-r217.js','app-center-r217.css','app-ui-r217.js','index.html','sw.js'];report={'passed':not errors and all(x['passed'] for x in checks),'count':len(checks),'checks':checks,'errors':errors,'source_sha256':{n:hashlib.sha256((web/n).read_bytes()).hexdigest() for n in names},'scope':'real Chromium with synthetic app catalogue/operations; no production write; 5 sizes x 2 themes'};(a.output/'result.json').write_text(json.dumps(report,ensure_ascii=False,indent=2));print(json.dumps({'passed':report['passed'],'count':len(checks),'errors':errors},ensure_ascii=False));return 0 if report['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
