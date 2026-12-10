#!/usr/bin/env python3
"""Real auth -> isolated systemd service -> real pinned app lifecycle. No production identities."""
import argparse,contextlib,json,os,socket,sqlite3,subprocess,time,urllib.request,urllib.error
from pathlib import Path
from r205_foundation_http import server,Client,verifier

def main():
 p=argparse.ArgumentParser();p.add_argument('--binary',type=Path,required=True);p.add_argument('--output',type=Path,required=True);a=p.parse_args();a.output.mkdir(parents=True,exist_ok=True);source=Path(__file__).resolve().parents[1];checks=[]
 def check(name,ok):checks.append({'name':name,'passed':bool(ok)});print(('PASS ' if ok else 'FAIL ')+name,flush=True);assert ok,name
 def port():
  with socket.socket() as s:s.bind(('127.0.0.1',0));return s.getsockname()[1]
 root=a.output/'nas';root.mkdir(exist_ok=True);nasport=port();agentport=port();cfg={'state_root':str(a.output/'state'),'library_root':str(a.output/'library'),'catalog':str(source/'scripts/fixtures/app_center_test_catalog.json'),'origin':'https://shnas.cloud','backend':'http://127.0.0.1:'+str(nasport),'listen_port':agentport,'port_base':58500,'private_listeners':True,'public_base':'','namespace':'shnas-r217-e2e-test','container_prefix':'shnas-r217-e2e-'}
 for key in ['state_root','library_root']:Path(cfg[key]).mkdir(exist_ok=True)
 config=a.output/'config.json';config.write_text(json.dumps(cfg));config.chmod(0o600);unit='shnas-r217-e2e-test';base='http://127.0.0.1:'+str(agentport)
 with server(a.binary,root,source/'web',nasport):pass
 with sqlite3.connect(root/'.shnas.db') as c:
  c.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");c.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES('app-test','app-test','admin',?,10485760,'active',?,0,0)",(verifier(),int(time.time())))
 (root/'homes/app-test').mkdir(parents=True,exist_ok=True)
 with server(a.binary,root,source/'web',nasport) as nas:
  client=Client(nas.base);client.login('app-test');jar=next(h.cookiejar for h in client.opener.handlers if hasattr(h,'cookiejar'));headers={'Cookie':'; '.join(x.name+'='+x.value for x in jar),'X-CSRF-Token':client.csrf,'Origin':'https://shnas.cloud'}
  def api(method,tail,payload=None,auth=True):
   h=dict(headers) if auth else {};h['Content-Type']='application/json';data=json.dumps(payload).encode() if payload is not None else None
   req=urllib.request.Request(base+'/api/v2/app-center/'+tail,data=data,method=method,headers=h)
   try:response=urllib.request.urlopen(req,timeout=20)
   except urllib.error.HTTPError as error:response=error
   return response.status,json.load(response)
  def operation(action):
   body={'v':1,'id':'it-tools','action':action,'options':{'internet':False,'library':False}};code,plan=api('POST','plan',body);assert code==200,(action,code,plan)
   code,job=api('POST','execute',{**body,'expected_plan':plan['plan_id'],'request_id':'e2e-'+os.urandom(12).hex()});assert code==202,(code,job)
   until=time.monotonic()+90
   while job['state'] in ['queued','running'] and time.monotonic()<until:time.sleep(.2);code,job=api('GET','jobs/'+job['id'])
   check('authenticated '+action+' completed',job['state']=='completed');return job
  started=False
  try:
   args=['systemd-run','--quiet','--unit='+unit,'--service-type=simple','-p','User=root','-p','ProtectSystem=strict','-p','ProtectHome=read-only','-p','ReadWritePaths='+str(a.output.resolve())+' /run','-p','PrivateTmp=true','-p','PrivateDevices=true','-p','NoNewPrivileges=true','-p','ProtectKernelTunables=true','-p','ProtectKernelModules=true','-p','ProtectControlGroups=true','-p','RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK','-p','MemoryMax=512M','-p','TasksMax=128','-p','UMask=0077','/usr/bin/python3','-I','-B',str(source/'scripts/app_center.py'),'--config',str(config.resolve())]
   subprocess.run(args,check=True);started=True
   for _ in range(100):
    try:
     if api('GET','catalog',auth=False)[0]==401:break
    except Exception:pass
    time.sleep(.1)
   check('daemon refuses unauthenticated request',api('GET','catalog',auth=False)[0]==401)
   code,catalog=api('GET','catalog');check('real admin sees install catalogue',code==200 and len(catalog['apps'])==12 and catalog['can_manage'])
   check('missing public gateway disclosed',not catalog['access']['configured'])
   operation('install')
   raw=subprocess.check_output(['docker','inspect','shnas-r217-e2e-it-tools']);spec=json.loads(raw)[0];check('real install has no host port or Docker socket',not spec['HostConfig'].get('PortBindings') and not any('docker.sock' in m['Source'] for m in spec['Mounts']))
   check('real app is unprivileged and readonly',spec['Config']['User']=='101:101' and spec['HostConfig']['ReadonlyRootfs'] and spec['HostConfig']['CapDrop']==['ALL'])
   with urllib.request.urlopen('http://127.0.0.1:58508/',timeout=10) as response:check('private app page actually renders',response.status==200 and len(response.read(1024))>100)
   operation('stop');operation('start');operation('backup');operation('remove')
   code,catalog=api('GET','catalog');app=next(x for x in catalog['apps'] if x['id']=='it-tools');check('removed data retained and recent jobs visible',app['state']=='removed' and app['retained_data'] and len(catalog['jobs'])>=5)
  finally:
   if started:
    with contextlib.suppress(Exception):
     code,catalog=api('GET','catalog');app=next(x for x in catalog['apps'] if x['id']=='it-tools')
     if app['installed']:operation('remove')
    subprocess.run(['systemctl','stop',unit],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL);subprocess.run(['systemctl','reset-failed',unit],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
 report={'passed':all(x['passed'] for x in checks),'count':len(checks),'checks':checks,'scope':'actual disposable NAS admin session, restricted systemd daemon, real pinned IT-Tools; no production data'};(a.output/'result.json').write_text(json.dumps(report,indent=2));return 0 if report['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
