#!/usr/bin/env python3
"""Real NAS auth + app-center HTTP and input boundaries; all accounts/data disposable."""
import argparse,asyncio,contextlib,copy,hashlib,json,os,socket,sqlite3,tempfile,time
from pathlib import Path
from aiohttp import web,ClientSession,CookieJar
from aiohttp.test_utils import TestServer
from app_center import Engine,Service,Failure,clean_directory,digest
from r205_foundation_http import server,Client,verifier

async def exercise(root,nas,output,catalog):
 checks=[]
 def check(name,good,detail=None):
  checks.append({'name':name,'passed':bool(good),'detail':detail});print(('PASS ' if good else 'FAIL ')+name,flush=True)
 cfg={'state_root':str(root/'center'),'library_root':str(root/'library'),'catalog':str(catalog),'origin':'https://shnas.cloud','backend':nas.base,'private_listeners':False,'public_base':'apps.fixture.test','namespace':'shnas-r217-auth-test','container_prefix':'shnas-r217-auth-test-'}
 class FakeEngine(Engine):
  calls=[]
  async def command(self,args,timeout=30,missing_ok=False):
   self.calls.append(args)
   if args[:2]==['container','inspect']:return None
   raise Failure('app-command-failed')
 engine=FakeEngine(cfg);service=Service(cfg,engine);manager=TestServer(service.app());await manager.start_server();base=str(manager.make_url('/')).rstrip('/')
 a=Client(nas.base);a.login('app-admin');u=Client(nas.base);u.login('app-user')
 def headers(c):
  jar=next(h.cookiejar for h in c.opener.handlers if hasattr(h,'cookiejar'))
  return {'Cookie':'; '.join(x.name+'='+x.value for x in jar),'X-CSRF-Token':c.csrf,'Origin':'https://shnas.cloud'}
 ah=headers(a);uh=headers(u)
 async with ClientSession(cookie_jar=CookieJar(unsafe=True)) as client:
  async def api(method,path,body=None,h=None):
   async with client.request(method,base+'/api/v2/app-center/'+path,json=body,headers=h or {},allow_redirects=False) as r:
    try:data=await r.json()
    except Exception:data=None
    return r.status,data,dict(r.headers)
  code,_,h=await api('GET','catalog');check('anonymous catalogue denied',code==401)
  code,d,h=await api('GET','catalog',h=uh);check('ordinary account can browse',code==200 and len(d.get('apps',[]))==12);check('ordinary account cannot see admin fields',d and not d.get('can_manage') and d['jobs']==[] and all('image_digest' not in x and 'local_port' not in x for x in d['apps']));check('catalogue never cached',h.get('Cache-Control')=='no-store')
  body={'v':1,'id':'memos','action':'install','options':{'internet':False,'library':False}}
  code,_,_=await api('POST','plan',body,uh);check('ordinary account install denied',code==403)
  bad={**ah,'X-CSRF-Token':'wrong'};code,_,_=await api('POST','plan',body,bad);check('wrong CSRF denied',code==403)
  bad={**ah,'Origin':'https://malicious.example'};code,_,_=await api('POST','plan',body,bad);check('foreign origin denied',code==403)
  code,plan,_=await api('POST','plan',body,ah);check('admin reviewed plan available',code==200 and len(plan.get('plan_id',''))==64)
  code,_,_=await api('POST','plan',{**body,'image':'busybox'},ah);check('arbitrary image parameter refused',code==400)
  code,_,_=await api('POST','plan',{**body,'options':{'mount':'/'}},ah);check('arbitrary host mount refused',code==400)
  code,_,_=await api('POST','plan',{**body,'options':{'library':'yes'}},ah);check('permission types checked',code==400)
  code,_,_=await api('POST','plan',{**body,'options':{'library':True}},ah);check('unsupported library grant refused',code==400)
  code,_,_=await api('POST','plan',{**body,'id':'../../outside'},ah);check('path traversal app ID refused',code==404)
  execution={**body,'expected_plan':'0'*64,'request_id':'fixture-request-001'};code,_,_=await api('POST','execute',execution,ah);check('unreviewed plan rejected',code==409 and not engine.active)
  # The exact same accepted operation is idempotent even after a failure.
  execution['expected_plan']=plan['plan_id'];code,job,_=await api('POST','execute',execution,ah);check('reviewed job queued',code==202)
  code,again,_=await api('POST','execute',execution,ah);check('double click creates one job',code==202 and again['id']==job['id'])
  code,_,_=await api('POST','execute',{**execution,'options':{'internet':True,'library':False}},ah);check('same request key cannot change operation',code==409)
  while engine.tasks:await asyncio.sleep(.02)
  code,_,_=await api('GET','jobs/'+job['id'],h=uh);check('ordinary account cannot inspect management jobs',code==403)
  code,d,_=await api('GET','catalog',h=ah);check('admin sees persisted failure state',code==200 and any(x['id']=='memos' and x['state']=='error' for x in d['apps']))
  # Unknown service IDs must not be accepted as a container name.
  check('container inspection cannot resolve networks',all(x[:2]==['container','inspect'] or x[:2]==['image','inspect'] for x in engine.calls))
  # Gateway uses the original NAS session in memory, never sends it to an app.
  captured=[]
  async def upstream(req):
   captured.append({'cookie':req.headers.get('Cookie',''),'csrf':req.headers.get('X-CSRF-Token'),'authorization':req.headers.get('Authorization'),'forwarded':req.headers.get('X-Forwarded-Proto')})
   if req.path=='/socket':
    ws=web.WebSocketResponse();await ws.prepare(req)
    async for m in ws:
     if m.type==1:await ws.send_str(m.data)
     else:break
    return ws
   return web.Response(body=b'fixture-bytes',headers={'Set-Cookie':'app_session=abc; Domain=evil.test; Path=/','Content-Type':'application/octet-stream','X-Accel-Redirect':'/private-fixture','X-Accel-Buffering':'yes'})
  upstream_app=web.Application();upstream_app.router.add_route('*','/{tail:.*}',upstream);up=TestServer(upstream_app);await up.start_server()
  async def target(ident):return str(up.make_url('/')).rstrip('/')
  engine.target=target
  with engine.db:engine.db.execute("UPDATE installs SET state='running' WHERE id='memos'")
  code,d,_=await api('POST','launch',{'v':1,'id':'memos'},ah);check('launch returns separate app origin',code==200 and d['url'].startswith('https://memos.apps.fixture.test/'))
  from urllib.parse import urlsplit
  path=urlsplit(d['url']).path+'?'+urlsplit(d['url']).query
  async with client.get(base+path,headers={'Host':'memos.apps.fixture.test'},allow_redirects=False) as r:
   page=await r.text();check('one-use launch exchanges into session',r.status==200 and 'content="0;url=/"' in page and "default-src 'none'" in r.headers['Content-Security-Policy']);cookies=r.headers.getall('Set-Cookie',[]);gateway_cookie=cookies[0].split(';')[0]
   check('gateway cookie secure host scoped',all(k in cookies[0] for k in ['Secure','HttpOnly','SameSite=Strict','Path=/']) and 'Domain=' not in cookies[0])
  async with client.get(base+path,headers={'Host':'memos.apps.fixture.test'},allow_redirects=False) as r:check('launch ticket cannot be replayed',r.status==403)
  gh={'Host':'memos.apps.fixture.test','Cookie':gateway_cookie+'; nas_session=not-forwarded; __Host-nas_session=not-forwarded; app_session=own','X-CSRF-Token':'app-csrf','Authorization':'Bearer app-token'}
  async with client.get(base+'/download',headers=gh) as r:
   content=await r.read();check('gateway streams exact bytes',r.status==200 and content==b'fixture-bytes');check('upstream cannot widen cookie Domain','Domain=' not in r.headers.get('Set-Cookie',''));check('app cannot emit nginx internal redirect',not any(k.lower().startswith('x-accel-') for k in r.headers))
  check('NAS cookie and gateway session not forwarded',captured[-1]['cookie']=='app_session=own');check('app own CSRF and credentials preserved',captured[-1]['csrf']=='app-csrf' and captured[-1]['authorization']=='Bearer app-token')
  async with client.get(base+'/api/v2/app-center/catalog',headers=gh) as r:check('an app address never reaches app management',await r.read()==b'fixture-bytes')
  for name,wanted in (('memos.apps.fixture.test',200),('unknown.apps.fixture.test',404),('navidrome.apps.fixture.test',404),('apps.fixture.test',404),('memos',404),('memos.apps.fixture.test.evil.test',404)):
   async with client.get(base+'/_shnas_certificate',params={'domain':name}) as r:check('certificate only for an installed app: '+name,r.status==wanted)
  async with client.get(base+'/',headers={**gh,'Host':'navidrome.apps.fixture.test'}) as r:check('session confined to selected app',r.status==403)
  async with client.post(base+'/write',headers={**gh,'Origin':'https://other.example'},data=b'x') as r:check('app cross-origin write refused',r.status==403)
  async with client.ws_connect(base+'/socket',headers=gh) as ws:
   await ws.send_str('stream-test');message=await asyncio.wait_for(ws.receive(),5);check('websocket bidirectional relay',message.data=='stream-test')
  with sqlite3.connect(root/'nas/.shnas.db') as conn:conn.execute("UPDATE users SET state='disabled',session_epoch=session_epoch+1 WHERE id='app-admin'")
  async with client.get(base+'/download',headers=gh) as r:check('revoked admin cannot reuse app session',r.status==403)
  code,_,_=await api('GET','catalog',h=ah);check('revoked NAS session cannot manage apps',code in (401,403))
  await up.close()
 # Local path creation rejects links without chmoding the target.
 outside=root/'outside';outside.mkdir();os.chmod(outside,0o700);link=root/'link';link.symlink_to(outside,target_is_directory=True)
 try:clean_directory(link);good=False
 except Failure:good=True
 check('storage symlink rejected',good and (outside.stat().st_mode&0o777)==0o700)
 await manager.close();report={'passed':all(x['passed'] for x in checks),'count':len(checks),'checks':checks,'scope':'actual disposable NAS authentication; controlled Docker boundary; real HTTP/WebSocket upstream; no production accounts'};output.write_text(json.dumps(report,indent=2));return 0 if report['passed'] else 1

def main():
 p=argparse.ArgumentParser();p.add_argument('--binary',required=True,type=Path);p.add_argument('--output',required=True,type=Path);a=p.parse_args();a.output.parent.mkdir(parents=True,exist_ok=True);source=Path(__file__).resolve().parents[1]
 with tempfile.TemporaryDirectory(prefix='security-',dir=a.output.parent) as tmp:
  root=Path(tmp);nasroot=root/'nas';nasroot.mkdir()
  with socket.socket() as sock:sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
  with server(a.binary,nasroot,source/'web',port):pass
  with sqlite3.connect(nasroot/'.shnas.db') as conn:
   for name,role in [('app-admin','admin'),('app-user','user')]:
    conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,?,?,104857600,'active',?,0,0)",(name,name,role,verifier(),int(time.time())));(nasroot/'homes'/name).mkdir(parents=True,exist_ok=True)
   # This fixture checks App Center boundaries, not the admin MFA policy that new installs enable.
   conn.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
  with server(a.binary,nasroot,source/'web',port) as nas:return asyncio.run(exercise(root,nas,a.output,source/'scripts/fixtures/app_center_test_catalog.json'))
if __name__=='__main__':raise SystemExit(main())
