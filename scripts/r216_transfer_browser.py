#!/usr/bin/env python3
"""Real browser -> disposable Rust server. No production account, file, or endpoint."""
from pathlib import Path
import argparse,asyncio,contextlib,hashlib,json,socket,sqlite3,tempfile,time,http.server,http.client,threading,urllib.parse
from playwright.async_api import async_playwright
from r205_foundation_http import server,verifier,PASSWORD
# Above the 8 MiB direct PUT limit, so these uploads use the resumable session.
SESSION=9*1024**2
async def exercise(base,root,out):
 checks=[];errors=[];fault={'kind':'none','fired':False};observed=[]
 def check(name,ok,detail=None):checks.append({'name':name,'passed':bool(ok),'detail':detail});print(('PASS ' if ok else 'FAIL ')+name,flush=True)
 upstream=urllib.parse.urlsplit(base)
 class Proxy(http.server.BaseHTTPRequestHandler):
  def log_message(self,*args):pass
  def forward(self):
   length=int(self.headers.get('Content-Length','0'));data=self.rfile.read(length) if length else None
   # A browser abort cuts the body short. Forwarding the partial body would
   # leave the server waiting for bytes that never come, so drop it like a
   # real client disconnect.
   if length and len(data or b'')<length:
    with contextlib.suppress(OSError):self.connection.close()
    return
   record={'path':self.path,'method':self.command,'time':time.monotonic()};observed.append(record)
   kind='none'
   if self.command=='PUT' and ('/uploads/resumable/' in self.path or '/api/v2/files/upload?' in self.path) and not fault['fired'] and fault['kind']!='none':fault['fired']=True;kind=fault['kind']
   if kind=='429':
    status=429;hdrs=[('Content-Type','application/json'),('Retry-After','1')];body=json.dumps({'v':1,'request_id':'fixture','error':{'code':'busy'}}).encode()
   else:
    con=http.client.HTTPConnection(upstream.hostname,upstream.port,timeout=60)
    try:
     con.request(self.command,self.path,body=data,headers={k:v for k,v in self.headers.items() if k.lower() not in ['connection','proxy-connection']});response=con.getresponse();status=response.status;hdrs=response.getheaders();body=response.read(128*1024**2)
    finally:con.close()
    if kind=='lost':
     with contextlib.suppress(OSError):self.connection.shutdown(socket.SHUT_RDWR)
     self.connection.close();return
    if kind=='delay':time.sleep(1.5)
    if kind=='bad':status=200;body=b'{"v":1,"id":"wrong","part":0,"size":1}';hdrs=[('Content-Type','application/json')]
   record['status']=status;record['bytes']=len(body);record['headers']={k:v for k,v in hdrs if k.lower() in ['content-length','content-type','content-encoding','x-accel-redirect','content-range']}
   self.send_response(status)
   for k,v in hdrs:
    if k.lower() not in ['content-length','transfer-encoding','connection','server','date']:self.send_header(k,v)
   self.send_header('Content-Length',str(len(body)));self.end_headers()
   if self.command!='HEAD':
    with contextlib.suppress(BrokenPipeError,ConnectionResetError):self.wfile.write(body)
  do_GET=do_POST=do_PUT=do_DELETE=do_HEAD=forward
 proxy=http.server.ThreadingHTTPServer(('127.0.0.1',0),Proxy);threading.Thread(target=proxy.serve_forever,daemon=True).start();base='http://127.0.0.1:'+str(proxy.server_port)
 async with async_playwright() as pw:
  (out/'downloads').mkdir(exist_ok=True);browser=await pw.chromium.launch(downloads_path=str((out/'downloads').resolve()),executable_path='/snap/bin/chromium',headless=True,args=['--disable-dev-shm-usage','--no-proxy-server','--disable-background-networking']);ctx=await browser.new_context(viewport={'width':390,'height':844},has_touch=True,is_mobile=True,service_workers='block',accept_downloads=True);page=await ctx.new_page();page.set_default_timeout(15000);page.on('pageerror',lambda e:errors.append(str(e)))
  async def intercept(route):
   if route.request.url.startswith(base+'/'):await route.continue_()
   else:await route.abort()
  async def until(expression,timeout=15000):
   deadline=time.monotonic()+timeout/1000
   while time.monotonic()<deadline:
    if await page.evaluate(expression):return
    await asyncio.sleep(.04)
   raise TimeoutError('Condition timed out: '+expression+' / '+str(await page.evaluate('typeof __testUpload==="undefined"?null:({status:__testUpload.status,error:__testUpload.error})')))
  await ctx.route('**/*',intercept)
  await page.goto(base,wait_until='domcontentloaded');await until("typeof showLogin==='function'");await page.locator('#username').fill('transfer-browser');await page.locator('#password').fill(PASSWORD);await page.locator('#loginForm').evaluate('(f)=>f.requestSubmit()');await until("me?.id==='transfer-browser' && !document.querySelector('#app').classList.contains('hidden')")
  async def upload(name,size,kind='none'):
   fault.update(kind=kind,fired=False);await page.evaluate("({name,size})=>{const a=new Uint8Array(size);for(let i=0;i<size;i++)a[i]=(i*31+7)%251;const file=new File([a],name,{type:'application/octet-stream'});window.__testUpload={kind:'file',file,name,size:file.size,type:file.type,scope:'home',path:'',key:crypto.randomUUID(),generation:sessionGeneration,offset:0,percent:0,status:'queued',partParallel:2};uploads.push(__testUpload);pumpUploads();}",{'name':name,'size':size})
  async def settled(timeout=30000):
   await until("__testUpload&&!__testUpload._transferRun&&['done','failed','paused','pending','cleanup'].includes(__testUpload.status)",timeout=timeout);return await page.evaluate("({status:__testUpload.status,error:__testUpload.error,offset:__testUpload.offset,percent:__testUpload.percent,id:__testUpload.id,path:__testUpload.completedPath})")
  for name,size,kind in [('empty.bin',0,'none'),('bytes.bin',1,'none'),('multi.bin',17*1024**2,'none'),('lost.bin',SESSION,'lost'),('throttle.bin',SESSION,'429'),('direct-throttle.bin',1024**2,'429')]:
   before=len(observed);start=time.monotonic();await upload(name,size,kind);state=await settled();check(name+' acknowledged complete',state['status']=='done' and state['percent']==100,state)
   if state['status']=='done':
    got=(root/'homes/transfer-browser'/state['path']).read_bytes();expected=bytes((i*31+7)%251 for i in range(size));check(name+' stored bytes exact',hashlib.sha256(got).digest()==hashlib.sha256(expected).digest())
   if kind=='lost':parts=[x['path'] for x in observed[before:] if x['method']=='PUT'];check('lost successful PUT response not retransmitted',len(parts)==len(set(parts))>0,parts)
   if kind=='429':check('Retry-After respected',time.monotonic()-start>=1)
  # Files up to 8 MiB take one keyed PUT. A lost response is retried with the
  # same key and the server replays the first result instead of a duplicate.
  before=len(observed);await upload('direct-lost.bin',1024**2,'lost');state=await settled();check('direct lost response acknowledged complete',state['status']=='done' and state['path']=='direct-lost.bin',state)
  puts=[x for x in observed[before:] if x['method']=='PUT'];check('direct retry reuses idempotency key without duplicate',len(puts)==2 and all('/api/v2/files/upload?' in x['path'] for x in puts) and sorted(x.name for x in (root/'homes/transfer-browser').iterdir() if x.name.startswith('direct-lost'))==['direct-lost.bin'],[x.get('status') for x in puts])
  await upload('bad-receipt.bin',SESSION,'bad');state=await settled();check('invalid part receipt never completes',state['status']=='failed' and not (root/'homes/transfer-browser/bad-receipt.bin').exists(),state)
  fault.update(kind='none',fired=False);await page.evaluate("__testUpload.status='queued';pumpUploads();");state=await settled();check('safe retry reconciles server parts',state['status']=='done',state)
  await upload('progress.bin',SESSION,'delay')
  for _ in range(100):
   if fault['fired']:break
   await asyncio.sleep(.02)
  await asyncio.sleep(.15);state=await page.evaluate("({status:__testUpload.status,offset:__testUpload.offset,flight:__testUpload.inFlightBytes||0,percent:__testUpload.percent})");check('wire progress shown before durable response',state['flight']>0 and state['offset']==0 and state['percent']<100,state)
  await page.evaluate("__testUpload.paused=true;__testUpload.controller.abort();");state=await settled();check('pause stops active run promptly',state['status']=='paused',state)
  fault.update(kind='none',fired=False);await page.evaluate("__testUpload.paused=false;__testUpload.status='queued';pumpUploads();");state=await settled();check('paused upload resumes without restarting destination',state['status']=='done',state)
  await upload('cancelled.bin',SESSION,'delay')
  for _ in range(100):
   if fault['fired']:break
   await asyncio.sleep(.02)
  await page.evaluate("cancelUpload(uploads.indexOf(__testUpload))");await asyncio.sleep(.2);check('cancel never publishes partial file',not(root/'homes/transfer-browser/cancelled.bin').exists())
  check('all part memory permits released',await page.evaluate("ShNASTransferUpload.metrics.activeBytes===0&&ShNASTransferUpload.metrics.activeParts===0"))
  await page.screenshot(path=str(out/'upload-mobile.png'))
  # Native file downloads are saved by the browser, not buffered as a JS Blob.
  async with page.expect_download() as event:await page.evaluate("ShNASTransferDownload.file('home','bytes.bin','bytes.bin')")
  download=await event.value;check('native download reports no browser error',await download.failure() is None);dest=out/'download-test.bin';await download.save_as(dest);check('native download exact bytes',dest.read_bytes()==bytes([7]),{'length':dest.stat().st_size,'head':dest.read_bytes()[:80].hex(),'recent_requests':[{k:v for k,v in row.items() if k!='path'} for row in observed[-3:]]});dest.unlink()
  # End-to-end archives are available only in the updated backend; separately reported.
  if (out/'enable-archive-test').exists():
   async with page.expect_download(timeout=45000) as event:await page.evaluate("ShNASTransferDownload.archive(['bytes.bin','multi.bin'],'bundle')")
   download=await event.value;dest=out/'bundle-test.zip';await download.save_as(dest)
   import zipfile
   with zipfile.ZipFile(dest) as z:check('native ZIP includes all selected files',set(z.namelist())=={'bytes.bin','multi.bin'} and z.read('bytes.bin')==bytes([7]))
   dest.unlink();await page.evaluate('ShNASTransferDownload.reset()')
  await upload('old-account.bin',SESSION,'delay')
  for _ in range(100):
   if fault['fired']:break
   await asyncio.sleep(.02)
  await page.evaluate("showLogin()");await asyncio.sleep(1.8);check('logout aborts old upload and clears transfer UI',await page.evaluate("me===null&&uploads.length===0&&ShNASTransferUpload.metrics.activeParts===0"));check('logout never publishes old pending destination',not(root/'homes/transfer-browser/old-account.bin').exists());check('no browser JavaScript exceptions',not errors,errors)
  await ctx.close();await browser.close()
 proxy.shutdown();proxy.server_close()
 return {'passed':all(x['passed'] for x in checks),'checks':checks,'count':len(checks),'errors':errors,'scope':'real Chromium and disposable Rust server; synthetic files; no physical device or WAN benchmark'}
def main():
 p=argparse.ArgumentParser();p.add_argument('--binary',required=True,type=Path);p.add_argument('--output',required=True,type=Path);p.add_argument('--archives',action='store_true');a=p.parse_args();out=a.output;out.mkdir(parents=True,exist_ok=True)
 if a.archives:(out/'enable-archive-test').write_text('synthetic tests only')
 with tempfile.TemporaryDirectory(prefix='browser-transfer-',dir=out) as tmp:
  root=Path(tmp)/'data';root.mkdir();web=Path(__file__).resolve().parents[1]/'web'
  with socket.socket() as s:s.bind(('127.0.0.1',0));port=s.getsockname()[1]
  env={'NAS_HTTP_OFFLOAD_FILES':'0','NAS_DIRECT_DOWNLOAD':'1'}
  with server(a.binary,root,web,port,extra_env=env):pass
  with sqlite3.connect(root/'.shnas.db') as db:
   db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES('transfer-browser','transfer-browser','user',?,2147483648,'active',?,0,0)",(verifier(),int(time.time())));db.execute("UPDATE feature_flags SET enabled=1 WHERE name='resumable_upload'")
  (root/'homes/transfer-browser').mkdir(parents=True,exist_ok=True)
  try:
   with server(a.binary,root,web,port,extra_env=env) as c:report=asyncio.run(exercise(c.base,root,out))
  except Exception as e:
   import traceback;traceback.print_exc();report={'passed':False,'error':str(e)}
 (out/'result.json').write_text(json.dumps(report,ensure_ascii=False,indent=2));print(json.dumps({k:v for k,v in report.items() if k!='checks'},ensure_ascii=False));return 0 if report['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
