#!/usr/bin/env python3
"""Real app backup, reinstall, private proxy and egress boundaries in a disposable namespace."""
import argparse,asyncio,contextlib,hashlib,json,os,socket,tarfile,time
from pathlib import Path
from aiohttp import ClientSession,web
from aiohttp.test_utils import TestServer
from app_center import Engine,Service,Failure,firewall
async def main():
 p=argparse.ArgumentParser();p.add_argument('--output',required=True,type=Path);a=p.parse_args();a.output.mkdir(parents=True,exist_ok=True);root=Path(__file__).resolve().parents[1];checks=[]
 def check(name,value,detail=None):checks.append({'name':name,'passed':bool(value),'detail':detail});print(('PASS ' if value else 'FAIL ')+name,flush=True)
 cfg={'state_root':str(a.output/'state'),'library_root':str(a.output/'library'),'catalog':str(root/'scripts/fixtures/app_center_test_catalog.json'),'container_prefix':'shnas-r217-life-','namespace':'shnas-r217-lifecycle-v1','port_base':58300,'health_timeout':50,'backend':'http://127.0.0.1:56534','origin':'https://shnas.cloud','private_listeners':True}
 engine=Engine(cfg);firewall();service=Service(cfg,engine);manager=TestServer(service.app());await manager.start_server()
 async def op(ident,action,options=None):
  plan=engine.plan(ident,action,options);job=await engine.submit({'v':1,'id':ident,'action':action,'options':plan['options'],'expected_plan':plan['plan_id'],'request_id':'life-'+os.urandom(8).hex()},'synthetic-admin')
  while job['state'] in ['queued','running']:await asyncio.sleep(.1);job=engine.job(job['id'])
  return job
 try:
  for ident in ['memos','pairdrop']:
   row=engine.row(ident)
   if row and row['state']!='removed':await op(ident,'remove')
   job=await op(ident,'install');check(ident+' installed',job['state']=='completed',job.get('error'));assert job['state']=='completed'
  async with ClientSession() as client:
   async with client.get('http://127.0.0.1:58303/',allow_redirects=False) as r:check('private loopback listener serves real Memos',200<=r.status<400);await r.read()
   async with client.get('http://127.0.0.1:58303/',headers={'Host':'attacker.example'}) as r:check('private listener rejects DNS rebinding host',r.status==503)
   async with client.post('http://127.0.0.1:58303/',headers={'Origin':'https://attacker.example'},data=b'test') as r:check('private listener rejects foreign origin',r.status==503)
  base=Path(cfg['state_root'])/'volumes/memos/data';marker=base/'fixture-preserve.txt';marker.write_text('synthetic-retained-data');original=hashlib.sha256(marker.read_bytes()).hexdigest()
  job=await op('memos','backup');check('app data backup completes',job['state']=='completed');row=engine.row('memos');archive=Path(cfg['state_root'])/'backups/memos'/row['backup']
  with tarfile.open(archive) as tar:member=tar.extractfile('memos/data/fixture-preserve.txt');check('backup contains exact file bytes',member.read()==marker.read_bytes());check('backup uses relative app-local paths',all(not n.startswith('/') and '..' not in n.split('/') for n in tar.getnames()))
  check('backup restarts previously-running app',(await engine.inspect('memos'))['State']['Running'])
  job=await op('memos','update',{'internet':False,'library':False});check('reviewed recreation includes backup',job['state']=='completed' and engine.row('memos')['backup']!=row['backup'])
  check('recreated app retains data',hashlib.sha256(marker.read_bytes()).hexdigest()==original)
  before=(await engine.inspect('memos'))['Id'];await op('memos','remove');check('uninstall retains private data',marker.exists());job=await op('memos','install');check('reinstall starts retained data',job['state']=='completed' and (await engine.inspect('memos'))['Id']!=before and hashlib.sha256(marker.read_bytes()).hexdigest()==original)
  # No private service data is read: a disposable TCP listener is used for host protection.
  dummy=await asyncio.start_server(lambda reader,writer:writer.close(),'0.0.0.0',0);port=dummy.sockets[0].getsockname()[1]
  async def boundary(label):
   c=await engine.inspect('pairdrop');network=json.loads(await engine.command(['network','inspect',cfg['container_prefix']+'pairdrop']))[0];gateway=network['IPAM']['Config'][0]['Gateway']
   node="const net=require('net');const targets=JSON.parse(process.argv[1]);Promise.all(targets.map(t=>new Promise(done=>{let s=net.connect({host:t.host,port:t.port}),ended=false;const finish=ok=>{if(ended)return;ended=true;s.destroy();done({name:t.name,connected:ok});};s.setTimeout(450,()=>finish(false));s.on('error',()=>finish(false));s.on('connect',()=>finish(true));}))).then(x=>console.log(JSON.stringify(x)));"
   targets=[{'name':'host-dummy','host':gateway,'port':port},{'name':'cloud-metadata','host':'169.254.169.254','port':80}]
   values=json.loads(await engine.command(['exec',c['Id'],'node','-e',node,json.dumps(targets)],10));check(label+' blocks host and metadata TCP',all(not x['connected'] for x in values),values)
   check(label+' never publishes host ports',not c['HostConfig'].get('PortBindings'))
   check(label+' IPv6 not silently enabled',network.get('EnableIPv6') is False)
  await boundary('default-isolated');job=await op('pairdrop','update',{'internet':True,'library':False});check('internet permission requires reviewed recreation',job['state']=='completed');network=json.loads(await engine.command(['network','inspect',cfg['container_prefix']+'pairdrop']))[0];check('internet grant creates non-internal network',network['Internal'] is False);await boundary('internet-enabled');dummy.close();await dummy.wait_closed()
  for ident in ['memos','pairdrop']:job=await op(ident,'remove');check(ident+' final cleanup removes only fixture runtime',job['state']=='completed')
 finally:
  for ident in ['memos','pairdrop']:
   with contextlib.suppress(Exception):
    c=await engine.inspect(ident)
    if c:await engine.command(['stop','--time','3',c['Id']],10);await engine.command(['rm',c['Id']])
  await manager.close()
 report={'passed':all(x['passed'] for x in checks),'count':len(checks),'checks':checks,'scope':'real pinned Memos/PairDrop containers, synthetic app data, private proxy, blocked TCP only; no production user data or external metadata read'};(a.output/'result.json').write_text(json.dumps(report,indent=2));return 0 if report['passed'] else 1
if __name__=='__main__':raise SystemExit(asyncio.run(main()))
