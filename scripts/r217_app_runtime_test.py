#!/usr/bin/env python3
"""Real pinned application lifecycle tests, isolated namespaces and synthetic data only."""
import argparse,asyncio,contextlib,hashlib,json,os,subprocess,time
from pathlib import Path
from app_center import Engine,Failure,firewall
async def main():
 p=argparse.ArgumentParser();p.add_argument('--output',type=Path,required=True);p.add_argument('--only');a=p.parse_args();a.output.mkdir(parents=True,exist_ok=True);os.chmod(a.output,0o755)
 root=Path(__file__).resolve().parents[1];cfg={'state_root':str(a.output/'state'),'library_root':str(a.output/'library'),'catalog':str(root/'scripts/fixtures/app_center_test_catalog.json'),'container_prefix':'shnas-r217-fixture-','namespace':'shnas-r217-fixture-v1','port_base':58100,'health_timeout':45};engine=Engine(cfg);firewall();checks=[]
 async def op(ident,action):
  plan=engine.plan(ident,action);result=await engine.submit({'v':1,'id':ident,'action':action,'options':plan['options'],'expected_plan':plan['plan_id'],'request_id':'fixture-'+os.urandom(8).hex()},'synthetic-admin')
  while result['state'] in ['queued','running']:
   await asyncio.sleep(.25);result=engine.job(result['id'])
  return result
 for app in engine.apps.values():
  ident=app['id']
  if a.only and ident not in a.only.split(','):continue
  started=time.monotonic();record={'id':ident,'checks':[]}
  try:
   row=engine.row(ident)
   if row and row['state']!='removed':await op(ident,'remove')
   result=await op(ident,'install');record['checks'].append({'name':'install-and-http-ready','passed':result['state']=='completed','error':result.get('error')})
   current=await engine.inspect(ident)
   if current:
    spec=current['HostConfig'];ports=spec.get('PortBindings',{});mounts=current['Mounts'];safe=not spec.get('Privileged') and spec.get('CapDrop')==['ALL'] and 'no-new-privileges:true' in spec.get('SecurityOpt',[]) and all(x['HostIp']=='127.0.0.1' for rows in ports.values() for x in rows) and spec['Memory']==app['memory_mb']*1024**2 and not any(m['Source'].startswith('/home/ubuntu/my/shNAS') or m['Destination']=='/var/run/docker.sock' for m in mounts)
    record['checks'].append({'name':'runtime-policy-and-no-NAS-mount','passed':safe})
    if result['state']!='completed':
     raw=await engine.command(['logs','--tail','40',current['Id']],missing_ok=True)
     log=a.output/(ident+'-boot.log');log.write_text(raw or '');os.chmod(log,0o600)
   if result['state']=='completed':
    base=Path(cfg['state_root'])/'volumes'/ident;base.mkdir(parents=True,exist_ok=True);marker=base/'retention-test';marker.write_bytes(b'r217-synthetic-no-user-data');expected=hashlib.sha256(marker.read_bytes()).hexdigest()
    result=await op(ident,'stop');record['checks'].append({'name':'stop','passed':result['state']=='completed' and not (await engine.inspect(ident))['State']['Running']})
    result=await op(ident,'start');record['checks'].append({'name':'start','passed':result['state']=='completed'})
    result=await op(ident,'remove');record['checks'].append({'name':'remove-preserves-data','passed':result['state']=='completed' and marker.exists() and hashlib.sha256(marker.read_bytes()).hexdigest()==expected and await engine.inspect(ident) is None})
   else:await op(ident,'remove')
  except Exception as e:record['error']=e.code if isinstance(e,Failure) else type(e).__name__
  finally:
   with contextlib.suppress(Exception):
    c=await engine.inspect(ident)
    if c:await engine.command(['stop','--time','3',c['Id']],10);await engine.command(['rm',c['Id']],20)
   record['seconds']=round(time.monotonic()-started,2);record['passed']=bool(record['checks']) and all(x['passed'] for x in record['checks']) and 'error' not in record;checks.append(record);print(json.dumps(record),flush=True);(a.output/'result.json').write_text(json.dumps({'passed':all(x['passed'] for x in checks),'apps':checks,'production_data_used':False,'physical_device_test':False},indent=2))
 engine.db.close();return 0 if all(x['passed'] for x in checks) else 1
if __name__=='__main__':raise SystemExit(asyncio.run(main()))
