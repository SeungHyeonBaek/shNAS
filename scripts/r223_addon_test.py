#!/usr/bin/env python3
"""Strict local addon lifecycle, fresh health cache and measured Docker inspection."""
import argparse,asyncio,copy,importlib.util,json,statistics,tempfile,time
from pathlib import Path
from aiohttp import ClientSession
from aiohttp.test_utils import TestServer
from app_center import Engine,Service,Failure,addon_manifest,addon_recipe,canonical

def sample(catalog):
 a=next(a for a in json.loads(catalog.read_text())['apps'] if a['id']=='memos')
 return {'v':1,'id':'local-notes','name':'Local notes','version':'1.0.0','summary':'Synthetic local addon','category':'productivity',**{k:a[k] for k in ('image','digests','port','user','memory_mb','cpu','volumes','env','homepage','docs')}}
async def main():
 p=argparse.ArgumentParser();p.add_argument('--output',type=Path,required=True);p.add_argument('--baseline',type=Path,help='previous app_center.py for the before/after benchmark; omit to run only the checks');a=p.parse_args();source=Path(__file__).resolve().parents[1];catalog=source/'scripts/fixtures/app_center_test_catalog.json';checks=[]
 def check(name,ok):checks.append({'name':name,'passed':bool(ok)});print(('PASS ' if ok else 'FAIL ')+name,flush=True);assert ok,name
 with tempfile.TemporaryDirectory(prefix='r223-',dir=a.output.parent) as tmp:
  cfg={'state_root':tmp+'/state','library_root':tmp+'/library','catalog':str(catalog),'origin':'https://shnas.cloud','backend':'http://127.0.0.1:56534','private_listeners':False,'container_prefix':'shnas-r223-missing-','namespace':'shnas-r223-missing'}
  m=sample(catalog);check('valid local addon accepted',addon_manifest(m)['id']==m['id'])
  bads=[{**m,'privileged':True},{**m,'command':['sh']},{**m,'id':'../../etc'},{**m,'user':'0:0'},{**m,'user':'1000:0'},{**m,'version':'latest'},{**m,'version':'01.2.3'},{**m,'image':'ghcr.io/x/a:latest'},{**m,'digests':{'arm64':'latest'}},{**m,'volumes':{'data':'/var/run/docker.sock'}},{**m,'volumes':{'../data':'/data'}},{**m,'volumes':{'data':[]}}, {**m,'env':{'A':'x\nY=1'}},{**m,'memory_mb':True},{**m,'cpu':float('nan')},{**m,'port':True},{**m,'homepage':'https://user:pass@example.com'},{**m,'release_notes':'x'*4001},{**m,'v':True}]
  for n,v in enumerate(bads):
   try:addon_manifest(v);ok=False
   except (Failure,TypeError):ok=True
   check('manifest hostile input '+str(n),ok)
  e=Engine(cfg);s=Service(cfg,e)
  class Auth:
   async def __call__(self,headers,write=False,admin=False):
    if headers.get('X-Fixture')!='admin':raise Failure('forbidden')
    if write and headers.get('X-CSRF-Token')!='fixture':raise Failure('csrf-invalid')
    return {'id':'synthetic-admin','role':'admin'},{}
  s.authenticate=Auth();server=TestServer(s.app());await server.start_server()
  async with ClientSession() as c:
   async def post(t,b,headers=None):
    async with c.post(server.make_url('/api/v2/app-center/'+t),json=b,headers=headers or {'X-Fixture':'admin','X-CSRF-Token':'fixture'}) as r:return r.status,await r.json()
   status,_=await post('addons/preview',{'v':1,'manifest':m},{'X-Fixture':'user'});check('non-admin addon rejected',status==403)
   status,_=await post('addons/preview',{'v':1,'manifest':m},{'X-Fixture':'admin'});check('addon CSRF required',status==403)
   status,plan=await post('addons/preview',{'v':1,'manifest':m});check('preview writes nothing',status==200 and m['id'] not in e.apps and not e.row(m['id']))
   pm=plan['permissions'];check('preview lists permissions',pm['network']=='none' and not pm['lan'] and not pm['host_ports'] and not pm['docker_control'] and pm['rootfs']=='readonly' and pm['capabilities']==[] and pm['user']==m['user'] and [v['path'] for v in pm['volumes']]==list(m['volumes'].values()))
   status,_=await post('addons/register',{'v':1,'manifest':m,'expected_plan':'bad'});check('review hash required',status==409)
   status,_=await post('addons/register',{'v':1,'manifest':m,'expected_plan':plan['plan_id']});check('registration never installs',status==200 and m['id'] in e.apps and not e.row(m['id']) and not e.tasks)
   status,_=await post('addons/preview',{'v':1,'manifest':{**m,'name':'changed'}});check('same version alteration rejected',status==409)
   status,_=await post('addons/preview',{'v':1,'manifest':{**m,'version':'1.1.0','user':'1001:1001'}});check('data ownership update rejected',status==409)
   v2={**m,'version':'1.1.0','release_notes':'Update fixture'};status,plan2=await post('addons/preview',{'v':1,'manifest':v2});check('version diff exposed',status==200 and plan2['previous_version']=='1.0.0' and 'version' in plan2['changes'])
   status,_=await post('addons/register',{'v':1,'manifest':v2,'expected_plan':plan2['plan_id']});check('new local release registered',status==200)
   status,_=await post('addons/register',{'v':1,'manifest':m,'expected_plan':plan['plan_id']});check('old import cannot downgrade',status==409)
   async with c.get(server.make_url('/api/v2/app-center/addons/'+m['id']),headers={'X-Fixture':'admin'}) as r:check('manifest export',r.status==200 and (await r.json())['version']=='1.1.0')
  await server.close();e=Engine(cfg);check('restart preserves addon and slot',e.apps[m['id']]['index']==16 and e.apps[m['id']]['version']=='1.1.0');e.db.close()
  # Same input and real local Docker CLI, interleaved before/after trials.
  if not a.baseline:
   a.output.write_text(json.dumps({'passed':all(x['passed'] for x in checks),'checks':checks},indent=2));return
  spec=importlib.util.spec_from_file_location('before',a.baseline);old=importlib.util.module_from_spec(spec);spec.loader.exec_module(old)
  engines=[]
  for label,cls in [('before',old.Engine),('after',Engine)]:
   config={**cfg,'state_root':tmp+'/'+label};engine=cls(config)
   for app in engine.apps.values():
    with engine.db:engine.db.execute('INSERT INTO installs(id,state,revision,recipe,options,updated) VALUES(?,?,?,?,?,?)',(app['id'],'stopped',1,canonical(app),canonical({'internet':False,'library':False}),int(time.time())))
   engine.command_count=0;original=engine.command
   async def counted(args,timeout=30,missing_ok=False,engine=engine,original=original):engine.command_count+=1;return await original(args,timeout,missing_ok)
   engine.command=counted;engines.append((label,engine))
  metrics={label:{'cold_ms':[],'burst_ms':[],'commands':[]} for label,_ in engines}
  for trial in range(5):
   for label,engine in engines[::1 if trial%2==0 else -1]:
    if hasattr(engine,'status_cache'):engine.status_cache.clear()
    before=engine.command_count;start=time.perf_counter();await engine.catalog(True);metrics[label]['cold_ms'].append((time.perf_counter()-start)*1000)
    start=time.perf_counter();await asyncio.gather(*(engine.catalog(True) for _ in range(8)));metrics[label]['burst_ms'].append((time.perf_counter()-start)*1000);metrics[label]['commands'].append(engine.command_count-before)
  for _,engine in engines:engine.db.close()
  report={'passed':all(x['passed'] for x in checks),'checks':checks,'benchmark':metrics,'scope':'12 synthetic installed records with missing runtimes; real Docker inspection; 5 interleaved trials; eight concurrent catalog requests; no production user data'};a.output.write_text(json.dumps(report,indent=2));print(json.dumps({k:{n:round(statistics.median(v),2) for n,v in val.items()} for k,val in metrics.items()}))
if __name__=='__main__':asyncio.run(main())
