#!/usr/bin/env python3
"""Oracle r217 rollout: private app daemon + scoped gateway route + UI-only image; rollback on failure."""
from pathlib import Path
import subprocess,json,hashlib,gzip,tempfile,os,time,urllib.request,urllib.error
MAIN=Path('/home/ubuntu/my/shNAS');ROOT=Path('/home/ubuntu/shnas-r217-appcenter');OUT=Path('/home/ubuntu/shnas-r217-validation/completion')
UNIT='shnas-app-center.service';CONFIG=Path('/etc/shnas/app-center');CODE=Path('/usr/local/libexec/shnas/app-center');NGINX=Path('/etc/nginx/conf.d/shnas-gateway.conf')
def run(args):return subprocess.check_output(args,stderr=subprocess.STDOUT)
def sha(b):return hashlib.sha256(b).hexdigest()
def inspect():return json.loads(run(['docker','inspect','shnas-web']))[0]
def peers():return dict(x.split(maxsplit=1) for x in run(['docker','ps','-a','--format','{{.Names}} {{.ID}}']).decode().splitlines() if x.split()[0]!='shnas-web')
def http(path,public=False,encoding='identity'):
 if public:
  raw=run(['curl','-4','--silent','--show-error','--connect-timeout','5','--max-time','25','--compressed','-H','Cache-Control: no-cache','-H','Accept-Encoding: '+encoding,'-w','\n%{http_code}','https://shnas.cloud'+path]);data,code=raw.rsplit(b'\n',1);return int(code),data
 req=urllib.request.Request('http://127.0.0.1:56531'+path,headers={'Host':'shnas.cloud','Cache-Control':'no-cache','Accept-Encoding':encoding})
 try:response=urllib.request.urlopen(req,timeout=20)
 except urllib.error.HTTPError as error:response=error
 data=response.read()
 if response.headers.get('Content-Encoding')=='gzip':data=gzip.decompress(data)
 return response.status,data

def atomic(path,data,mode):
 path.parent.mkdir(parents=True,exist_ok=True);tmp=path.with_name(path.name+'.r217-tmp')
 if tmp.exists() or tmp.is_symlink():raise RuntimeError('unexpected staging file: '+str(tmp))
 with tmp.open('xb') as f:f.write(data);f.flush();os.fsync(f.fileno())
 tmp.chmod(mode);os.replace(tmp,path)

def main():
 assert os.geteuid()==0,'requires sudo on Oracle';image=json.loads((OUT/'image.json').read_text());validation=json.loads((OUT/'validation.json').read_text());assert image['passed'] and validation['passed']
 for n,h in image['files'].items():assert sha((ROOT/'web'/n).read_bytes())==h,n
 for n,h in validation['agent_sources'].items():assert sha((ROOT/n).read_bytes())==h,n
 # Run Git as the repository owner; do not alter safe.directory globally.
 git=lambda root,args:run(['sudo','-u','ubuntu','git','-C',str(root),*args])
 assert not git(MAIN,['status','--porcelain']) and not git(ROOT,['status','--porcelain'])
 old=git(MAIN,['rev-parse','HEAD']).decode().strip();new=git(ROOT,['rev-parse','HEAD']).decode().strip();assert old.startswith('638a6e5')
 git(MAIN,['merge-base','--is-ancestor',old,new]);before=inspect();other=peers();assert before['Image']==image['base_image'] and before['HostConfig']['ReadonlyRootfs']
 binary=run(['docker','exec','shnas-web','sha256sum','/usr/local/bin/shnas']).decode().split()[0];assert binary==image['backend_sha256']
 installed=[(CODE/'app_center.py',ROOT/'scripts/app_center.py'),(CONFIG/'catalog.json',ROOT/'deploy/app-center/catalog.json'),(CONFIG/'config.json',ROOT/'deploy/app-center/config.example.json'),(Path('/etc/systemd/system/'+UNIT),ROOT/'deploy/app-center/shnas-app-center.service')]
 if any(path.exists() for path,_ in installed):
  # A previous failed attempt is retryable only when its rollback succeeded and
  # all installed files still exactly match this candidate. Never adopt others.
  failure=json.loads((OUT/'deployment-failure.json').read_text());assert failure['rollback_ok']
  for path,source in installed:assert path.is_file() and not path.is_symlink() and path.stat().st_uid==0 and sha(path.read_bytes())==sha(source.read_bytes()),('unowned installation',str(path))
 else:assert not CONFIG.exists() and not CODE.exists()
 activity=json.loads(run(['python3','/home/ubuntu/shnas-r216-validation/active_uploads.py']));assert activity['safe_to_restart'],activity
 backup=Path(tempfile.mkdtemp(prefix='rollout-',dir=OUT));backup.chmod(0o700);previous_gateway=NGINX.read_bytes();(backup/'nginx-before.conf').write_bytes(previous_gateway);(backup/'compose-before.yaml').write_bytes((MAIN/'compose.yaml').read_bytes())
 (backup/'before.json').write_text(json.dumps({'commit':old,'image':before['Image'],'container':before['Id'],'peers':other,'backend_sha256':binary},indent=2))
 marker='    location / {\n        proxy_pass http://127.0.0.1:56534;';gateway=previous_gateway.decode();assert gateway.count(marker)==1 and '/api/v2/app-center/' not in gateway
 gateway=gateway.replace(marker,(ROOT/'deploy/app-center/nginx-control.conf').read_text()+marker)
 compose=['docker','compose','--project-directory',str(MAIN),'-f',str(ROOT/'compose.yaml')];cfg=json.loads(run(compose+['config','--format','json']));web=cfg['services']['web'];env=dict(s.split('=',1) for s in before['Config']['Env'])
 assert web['image']==image['tag'] and web['read_only'] and all(env.get(k)==str(v) for k,v in web.get('environment',{}).items())
 for key,field in [('CapDrop','cap_drop'),('SecurityOpt','security_opt')]:assert before['HostConfig'][key]==web[field]
 changed_web=False;changed_gateway=False;created_service=False;checks=[]
 try:
  for path,mode in [(CONFIG,0o700),(CODE,0o755),(Path('/var/lib/shnas-app-center'),0o700),(Path('/var/lib/shnas-app-library'),0o755)]:
   assert not path.is_symlink();path.mkdir(parents=True,exist_ok=True);path.chmod(mode);os.chown(path,0,0)
  atomic(CODE/'app_center.py',(ROOT/'scripts/app_center.py').read_bytes(),0o644)
  atomic(CONFIG/'catalog.json',(ROOT/'deploy/app-center/catalog.json').read_bytes(),0o600)
  atomic(CONFIG/'config.json',(ROOT/'deploy/app-center/config.example.json').read_bytes(),0o600)
  atomic(Path('/etc/systemd/system/'+UNIT),(ROOT/'deploy/app-center/shnas-app-center.service').read_bytes(),0o644);created_service=True
  run(['systemd-analyze','verify','/etc/systemd/system/'+UNIT]);run(['systemctl','daemon-reload']);run(['systemctl','enable','--now',UNIT])
  for _ in range(100):
   try:
    request=urllib.request.Request('http://127.0.0.1:56770/api/v2/app-center/catalog');urllib.request.urlopen(request,timeout=2)
   except urllib.error.HTTPError as error:
    if error.code==401:break
   except Exception:pass
   time.sleep(.1)
  assert run(['systemctl','is-active',UNIT]).decode().strip()=='active'
  atomic(NGINX,gateway.encode(),0o644);changed_gateway=True;run(['nginx','-t']);run(['systemctl','reload','nginx'])
  # nginx reload acknowledges HUP before the new worker is accepting requests.
  # Keep the full route identity check, but allow its worker handover to settle.
  for _ in range(80):
   code,data=http('/api/v2/app-center/catalog')
   try:identity=json.loads(data).get('error',{}).get('code')
   except ValueError:identity='non-json'
   if code==401 and identity=='reauthentication-required':break
   time.sleep(.1)
  assert code==401 and identity=='reauthentication-required',('app-center-route',code,identity)
  checks.append({'name':'anonymous-package-management-denied','status':code})
  print('App-center daemon active; authenticated-only gateway route ready. Public app domains remain disabled.',flush=True)
  with (OUT/'compose-up.log').open('w') as log:
   changed_web=True;p=subprocess.run(compose+['up','-d','--no-deps','--wait','--wait-timeout','90','--timeout','60','web'],stdout=log,stderr=subprocess.STDOUT,timeout=180)
  assert p.returncode==0;after=inspect();assert after['Image']==image['image'] and after['State']['Health']['Status']=='healthy'
  for key in ['ReadonlyRootfs','CapDrop','SecurityOpt']:assert after['HostConfig'][key]==before['HostConfig'][key]
  mounts=lambda c:sorted((m['Source'],m['Destination'],m['RW']) for m in c['Mounts'])
  assert mounts(before)==mounts(after) and after['Config']['User']==before['Config']['User'] and dict(s.split('=',1) for s in after['Config']['Env'])==env
  assert run(['docker','exec','shnas-web','sha256sum','/usr/local/bin/shnas']).decode().split()[0]==binary
  for name,expected in image['files'].items():
   path='/' if name=='index.html' else '/assets/'+name
   for public,encoding in [(False,'identity'),(False,'gzip'),(True,'gzip')]:
    code,data=http(path+'?v=20261020-r217-appcenter',public,encoding);assert code==200 and sha(data)==expected,(name,public,code);checks.append({'asset':name,'public':public,'encoding':encoding,'status':code,'sha256':expected})
   print('Verified UI asset '+name,flush=True)
  code,data=http('/api/v2/app-center/catalog',True);assert code==401 and json.loads(data)['error']['code']=='reauthentication-required';checks.append({'name':'public-anonymous-package-management-denied','status':code})
  code,data=http('/api/health');assert code==200 and json.loads(data)['status']=='ok';assert peers()==other
  assert json.loads((CONFIG/'config.json').read_text())['public_base']==''
  git(MAIN,['merge','--ff-only',new]);receipt={'passed':True,'commit':new,'previous_commit':old,'image':image['tag'],'image_id':image['image'],'checks':checks,'backend_unchanged':True,'backend_sha256':binary,'other_containers_unchanged':True,'readonly_rootfs':True,'runtime_configuration_unchanged':True,'new_database_migration':False,'app_center_service':UNIT,'app_center_active':True,'access':'private-only','public_app_gateway_configured':False,'catalog_packages':validation['catalog_packages'],'auto_installed_apps':0,'backup':str(backup),'local_pc_files_written':False,'source_hashes':validation['agent_sources']};(OUT/'live-deployment.json').write_text(json.dumps(receipt,ensure_ascii=False,indent=2));print(json.dumps({'passed':True,'commit':new,'checks':len(checks),'access':'private-only'}),flush=True)
 except Exception as error:
  rollback_ok=True
  if changed_web:
   rollback=['docker','compose','--project-directory',str(MAIN),'-f',str(backup/'compose-before.yaml')]
   with (OUT/'rollback-web.log').open('w') as log:p=subprocess.run(rollback+['up','-d','--no-deps','--wait','--wait-timeout','90','--timeout','60','web'],stdout=log,stderr=subprocess.STDOUT,timeout=180)
   rollback_ok=p.returncode==0 and inspect()['Image']==image['base_image']
  if changed_gateway:atomic(NGINX,previous_gateway,0o644);run(['nginx','-t']);run(['systemctl','reload','nginx'])
  if created_service:subprocess.run(['systemctl','disable','--now',UNIT],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
  (OUT/'deployment-failure.json').write_text(json.dumps({'passed':False,'error':str(error),'rollback_ok':rollback_ok,'backup':str(backup)},indent=2));raise
if __name__=='__main__':main()
