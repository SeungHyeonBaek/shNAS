#!/usr/bin/env python3
"""Virtualized geometry using real UI functions and synthetic loaded rows, no vault keys or NAS data."""
from pathlib import Path
import contextlib,http.server,threading,urllib.parse,json,argparse
from playwright.sync_api import sync_playwright
from r214_ui_browser import SETUP

def main():
 ap=argparse.ArgumentParser();ap.add_argument('--output',type=Path,required=True);args=ap.parse_args();web=Path(__file__).resolve().parents[1]/'web';args.output.mkdir(parents=True,exist_ok=True)
 class Handler(http.server.SimpleHTTPRequestHandler):
  def __init__(self,*a,**kw):super().__init__(*a,directory=str(web),**kw)
  def log_message(self,*a):pass
  def do_GET(self):
   name=urllib.parse.urlsplit(self.path).path
   if name.startswith('/api/'):self.send_error(503);return
   self.path=name.removeprefix('/assets') if name.startswith('/assets/') else name
   super().do_GET()
 server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler);threading.Thread(target=server.serve_forever,daemon=True).start();base=f'http://127.0.0.1:{server.server_port}';checks=[]
 with sync_playwright() as pw:
  browser=pw.chromium.launch(executable_path='/snap/bin/chromium',headless=True,args=['--disable-dev-shm-usage','--no-proxy-server'])
  for label,width,height,inner in [('mobile',390,844,False),('android-scroll',390,844,True),('desktop',1440,900,False)]:
   context=browser.new_context(viewport={'width':width,'height':height},service_workers='block');page=context.new_page();page.route('**/*',lambda route:route.continue_() if route.request.url.startswith(base+'/') else route.abort());page.goto(base,wait_until='domcontentloaded');page.wait_for_function("typeof renderFiles==='function'");page.wait_for_timeout(950)
   page.evaluate(SETUP,[{'name':'test.mp4','path':'test.mp4','size':1000,'type':'video/mp4','directory':False,'revision':'1'}])
   if inner:page.evaluate("document.documentElement.dataset.platform='android-app';document.documentElement.classList.add('android-main-scroll-root')")
   page.evaluate("items=Array.from({length:5000},(_,i)=>({...items[0],path:'video'+String(i).padStart(4,'0')+'.mp4',name:'video'+String(i).padStart(4,'0')+'.mp4'}));sortKey='name';ascending=true;secureFileVirtualMode=()=>true;renderFiles();clearFileRenderObserver();void 0;")
   page.evaluate("window.__scrollRoot=Array.from([document.querySelector('#fileList'),document.querySelector('#mainContent')]).find(e=>e.scrollHeight>e.clientHeight+2&&/auto|scroll/.test(getComputedStyle(e).overflowY))||document.scrollingElement;__scrollRoot.scrollTop=30000;")
   page.wait_for_timeout(220)
   state=page.evaluate("({start:fileVirtualRange.start,end:fileVirtualRange.end,mounted:document.querySelectorAll('#fileList>.file-row').length,inner:__scrollRoot.id})")
   checks.append({'name':label+' scroll rewindows bounded loaded list','passed':state['start']>100 and state['mounted']<120,'detail':state})
   visible=page.evaluate("()=>{const e=Array.from(document.querySelectorAll('#fileList>.file-row')).find(e=>{const r=e.getBoundingClientRect();return r.top>=8&&r.bottom<innerHeight-100});window.__anchor=e;window.__before=e.getBoundingClientRect().top;ShNASBrowsePosition.capture({path:e.dataset.path});document.querySelector('#viewer').classList.remove('hidden');document.body.classList.add('viewer-open');__scrollRoot.scrollTop=0;return e.dataset.path;}")
   page.wait_for_timeout(80);page.evaluate("key=>{document.querySelector('#viewer').classList.add('hidden');document.body.classList.remove('viewer-open');ShNASBrowsePosition.restore(key,null);}",visible);page.wait_for_timeout(180)
   delta=page.evaluate("key=>Math.abs(document.querySelector('[data-path=\"'+key+'\"]').getBoundingClientRect().top-__before)",visible)
   checks.append({'name':label+' original virtual anchor restored','passed':delta<=3,'detail':delta})
   # Current player item can be beyond the original mounted window.
   page.evaluate("key=>{ShNASBrowsePosition.capture({path:key});document.querySelector('#viewer').classList.remove('hidden');document.body.classList.add('viewer-open');}",visible)
   page.evaluate("document.querySelector('#viewer').classList.add('hidden');document.body.classList.remove('viewer-open');ShNASBrowsePosition.restore('video4000.mp4',null)");page.wait_for_timeout(200)
   current=page.evaluate("()=>{const e=document.querySelector('[data-path=\"video4000.mp4\"]');return e?{y:e.getBoundingClientRect().top,mounted:document.querySelectorAll('#fileList>.file-row').length}:null;}")
   checks.append({'name':label+' distant current item materialized without fetching','passed':current is not None and 0<=current['y']<height-100 and current['mounted']<120,'detail':current})
   context.close()
  browser.close()
 server.shutdown();server.server_close();report={'passed':all(x['passed'] for x in checks),'count':len(checks),'checks':checks,'scope':'5000 synthetic loaded rows; real virtualizer and restoration; encrypted media was not used'};(args.output/'result.json').write_text(json.dumps(report,indent=2));print(json.dumps(report));return 0 if report['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
