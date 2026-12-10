#!/usr/bin/env python3
"""Signed, central shNAS releases. Check/download are read-only to the running NAS.
Apply supports compatible web/App Center releases only; schema/binary changes need
an independently validated migration release and are deliberately refused here.
"""
from __future__ import annotations
import argparse,base64,contextlib,datetime,fcntl,gzip,hashlib,json,os,platform,re,shutil,sqlite3,subprocess,tempfile,time,urllib.error,urllib.request
from pathlib import Path
ORIGIN='https://shnas.cloud';CHANNELS=('stable','beta');LIMIT=512*1024**2
STATE=Path('/var/lib/shnas-updates')
def channel_url(name):
 if name not in CHANNELS:raise ValueError('unknown update channel')
 return ORIGIN+'/updates/'+name+'.json'
ROOT=Path(__file__).resolve().parents[1]
KEY=ROOT/'deploy/releases/official-ed25519.pem'
def run(argv,**kw):return subprocess.check_output(argv,stderr=subprocess.PIPE,**kw)
def sha(path):
 h=hashlib.sha256()
 with Path(path).open('rb') as f:
  for chunk in iter(lambda:f.read(1024**2),b''):h.update(chunk)
 return h.hexdigest()
def atomic(path,data,mode=0o600):
 path=Path(path);path.parent.mkdir(parents=True,exist_ok=True)
 if path.is_symlink():raise ValueError('symlink destination')
 fd,name=tempfile.mkstemp(prefix='.'+path.name+'-',dir=path.parent)
 try:
  with os.fdopen(fd,'wb') as f:f.write(data);f.flush();os.fsync(f.fileno())
  os.chmod(name,mode);os.replace(name,path)
 finally:
  with contextlib.suppress(FileNotFoundError):os.unlink(name)
class NoRedirect(urllib.request.HTTPRedirectHandler):
 def redirect_request(self,*args,**kwargs):raise ValueError('release redirects are not permitted')
def open_url(url):
 if not re.fullmatch(r'https://shnas\.cloud/updates/[a-zA-Z0-9/_.-]+',url) or '..' in url:raise ValueError('unexpected release URL')
 return urllib.request.build_opener(NoRedirect).open(urllib.request.Request(url,headers={'User-Agent':'shNAS-updater/1','Accept-Encoding':'identity'}),timeout=30)
def verify(envelope,key=KEY):
 if set(envelope)!={'signed','signature'}:raise ValueError('invalid release envelope')
 raw=base64.b64decode(envelope['signed'],validate=True);sig=bytes.fromhex(envelope['signature'])
 if len(raw)>49152 or len(sig)!=64:raise ValueError('invalid release size')
 with tempfile.TemporaryDirectory(prefix='shnas-signature-') as tmp:
  p=Path(tmp);(p/'data').write_bytes(raw);(p/'sig').write_bytes(sig)
  run(['openssl','pkeyutl','-verify','-pubin','-inkey',str(key),'-rawin','-in',str(p/'data'),'-sigfile',str(p/'sig')])
 m=json.loads(raw)
 if m.get('format')!=1 or m.get('channel') not in CHANNELS or type(m.get('sequence')) is not int or not 0<m['sequence']<1000000:raise ValueError('invalid release format')
 rollout=m.get('rollout',100)
 if type(rollout) is not int or not 1<=rollout<=100:raise ValueError('invalid rollout percentage')
 if type(m.get('expires')) is not int or not int(time.time())<m['expires']<=int(time.time())+100*86400:raise ValueError('release expired or invalid lifetime')
 for name,a in m['artifacts'].items():
  if not re.fullmatch(r'[a-z0-9-]{1,40}',name) or not re.fullmatch(r'[0-9a-f]{64}',a['sha256']) or type(a['bytes']) is not int or not 0<a['bytes']<=LIMIT:raise ValueError('invalid artifact')
  if not re.fullmatch(r'https://shnas\.cloud/updates/artifacts/[a-zA-Z0-9_.-]+',a['url']):raise ValueError('invalid artifact URL')
 if not re.fullmatch(r'sha256:[0-9a-f]{64}',m['server']['image_id']) or not re.fullmatch(r'shnas-rust:[a-zA-Z0-9_.-]+',m['server']['image_tag']):raise ValueError('invalid image identity')
 return m
def fetch_channel(name):
 with open_url(channel_url(name)) as r:raw=r.read(65537)
 if len(raw)>65536:raise ValueError('manifest too large')
 m=verify(json.loads(raw))
 if m['channel']!=name:raise ValueError('manifest channel does not match its feed')
 return m
def newest(manifests):
 # A beta NAS also follows stable, so it never stays behind a newer stable fix.
 return max(manifests,key=lambda m:m['sequence'])
def fetch(channel='stable'):
 if channel=='stable':return fetch_channel('stable')
 try:beta=fetch_channel('beta')
 except urllib.error.HTTPError as e:
  # No beta published yet: a beta NAS simply follows stable.
  if e.code!=404:raise
  return fetch_channel('stable')
 return newest([beta,fetch_channel('stable')])
def install_id(state,create=False):
 # Random per-NAS identifier, kept locally; only used to pick a rollout bucket.
 path=Path(state)/'install-id'
 with contextlib.suppress(FileNotFoundError):
  value=path.read_text().strip()
  if re.fullmatch(r'[0-9a-f]{32}',value):return value
 if not create:return None
 value=os.urandom(16).hex();atomic(path,(value+'\n').encode());return value
def rollout_bucket(iid,version):return int(hashlib.sha256((iid+':'+version).encode()).hexdigest()[:8],16)%100
def eligible(m,iid):
 rollout=m.get('rollout',100)
 if rollout>=100:return True
 return iid is not None and rollout_bucket(iid,m['version'])<rollout
def selected_channel(state,override=None):
 if override:return override
 with contextlib.suppress(FileNotFoundError):
  value=(Path(state)/'channel').read_text().strip()
  if value in CHANNELS:return value
 return 'stable'
def download(m,name,directory):
 a=m['artifacts'][name];path=Path(directory)/Path(a['url']).name;path.parent.mkdir(parents=True,exist_ok=True)
 if path.is_file() and not path.is_symlink() and path.stat().st_size==a['bytes'] and sha(path)==a['sha256']:return path
 fd,tmp=tempfile.mkstemp(prefix='.download-',dir=path.parent)
 try:
  with os.fdopen(fd,'wb') as f,open_url(a['url']) as r:
   total=0;h=hashlib.sha256()
   while chunk:=r.read(1024**2):
    total+=len(chunk)
    if total>a['bytes']:raise ValueError('artifact exceeds signed size')
    h.update(chunk);f.write(chunk)
   if total!=a['bytes'] or h.hexdigest()!=a['sha256']:raise ValueError('artifact hash mismatch')
   f.flush();os.fsync(f.fileno())
  os.replace(tmp,path);return path
 finally:
  with contextlib.suppress(FileNotFoundError):os.unlink(tmp)
def check_quiet(data,appstate):
 with sqlite3.connect(f'file:{data}/.shnas.db?mode=ro',uri=True,timeout=3) as db:
  cols={r[1] for r in db.execute('PRAGMA table_info(upload_sessions)')};checked=False
  for field,cut in [('lease_until',int(time.time())),('lease_expires',int(time.time())),('updated',int(time.time())-120),('last_activity',int(time.time())-120)]:
   if field in cols:
    checked=True
    if db.execute("SELECT COUNT(*) FROM upload_sessions WHERE state IN ('created','uploading') AND "+field+'>?',(cut,)).fetchone()[0]:raise ValueError('active uploads; retry later')
  if not checked:raise ValueError('unknown upload lease schema')
 with sqlite3.connect(f'file:{appstate}/state.sqlite?mode=ro',uri=True,timeout=3) as db:
  if db.execute("SELECT COUNT(*) FROM jobs WHERE state IN ('queued','running')").fetchone()[0]:raise ValueError('app operation active; retry later')
def apply_release(m,repo,state,ignore_rollout=False):
 if os.geteuid()!=0:raise ValueError('apply requires root')
 repo=repo.resolve();state=state.resolve();state.mkdir(parents=True,exist_ok=True);os.chmod(state,0o700)
 with (state/'update.lock').open('a') as lock:
  fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
  receipt=state/'installed.json'
  if not ignore_rollout and not eligible(m,install_id(state,create=True)):raise ValueError('this NAS is not in the current staged rollout; retry later or use --ignore-rollout')
  if receipt.exists() and json.loads(receipt.read_text())['sequence']>=m['sequence']:raise ValueError('this release is already installed or older')
  spec=m['server'];arch={'aarch64':'arm64','x86_64':'amd64'}.get(platform.machine())
  if spec['architecture']!=arch or spec.get('migration')!='none':raise ValueError('unsupported architecture or migration')
  before=json.loads(run(['docker','inspect','shnas-web']))[0]
  if before['Image'] not in spec['compatible_from']:raise ValueError('current image is not in the tested upgrade paths')
  if run(['docker','exec','shnas-web','sha256sum','/usr/local/bin/shnas']).decode().split()[0]!=spec['backend_sha256']:raise ValueError('backend migration gate required')
  compose=repo/'compose.yaml';oldcompose=compose.read_bytes();agent=Path('/usr/local/libexec/shnas/app-center/app_center.py');oldagent=agent.read_bytes();helper=agent.with_name('app_center_manifest.py');oldhelper=helper.read_bytes() if helper.exists() else None
  cfg=json.loads(Path('/etc/shnas/app-center/config.json').read_text());data=next(Path(x['Source']) for x in before['Mounts'] if x['Destination']=='/data');check_quiet(data,cfg['state_root'])
  if shutil.disk_usage(state).free<3*1024**3:raise ValueError('need 3 GiB free space')
  imagefile=download(m,'server-image',state/'downloads');agentfile=download(m,'app-center',state/'downloads');helperfile=download(m,'app-center-manifest',state/'downloads') if 'app-center-manifest' in m['artifacts'] else None
  run(['docker','load','--input',str(imagefile)])
  loaded=json.loads(run(['docker','image','inspect',spec['image_tag']]))[0]
  if loaded['Id']!=spec['image_id'] or loaded['Architecture']!=arch:raise ValueError('loaded image mismatch')
  binary=run(['docker','run','--rm','--read-only','--network','none','--entrypoint','sha256sum',spec['image_tag'],'/usr/local/bin/shnas']).decode().split()[0]
  if binary!=spec['backend_sha256']:raise ValueError('candidate backend changed')
  text=oldcompose.decode();pattern=r'(?m)^(  web:\n    image: )[^\n]+'
  text,count=re.subn(pattern,lambda match:match[1]+spec['image_tag'],text)
  if count!=1:raise ValueError('unrecognized compose web layout')
  composecmd=['docker','compose','--project-directory',str(repo),'-f',str(compose)]
  backup=state/('rollback-'+str(m['sequence'])+'-'+str(time.time_ns()));backup.mkdir(mode=0o700);atomic(backup/'compose.yaml',oldcompose);atomic(backup/'app_center.py',oldagent)
  if oldhelper is not None:atomic(backup/'app_center_manifest.py',oldhelper)
  check_quiet(data,cfg['state_root']);switched=False
  def identity(c):return {'env':sorted(c['Config']['Env']),'user':c['Config']['User'],'mounts':sorted((x['Source'],x['Destination'],x['RW']) for x in c['Mounts']),'readonly':c['HostConfig']['ReadonlyRootfs'],'caps':c['HostConfig']['CapDrop'],'security':c['HostConfig']['SecurityOpt'],'ports':c['HostConfig']['PortBindings']}
  try:
   run(['systemctl','stop','shnas-app-center.service']);switched=True
   with sqlite3.connect(f"file:{cfg['state_root']}/state.sqlite?mode=ro",uri=True) as src,sqlite3.connect(backup/'app-center.sqlite') as dst:src.backup(dst)
   if helperfile:atomic(helper,helperfile.read_bytes(),0o644)
   atomic(agent,agentfile.read_bytes(),0o644);atomic(compose,text.encode(),compose.stat().st_mode&0o777)
   run(composecmd+['config','--quiet']);run(['systemctl','start','shnas-app-center.service'])
   run(composecmd+['up','-d','--no-deps','--wait','--wait-timeout','90','--timeout','60','web'],timeout=180)
   after=json.loads(run(['docker','inspect','shnas-web']))[0]
   if after['Image']!=spec['image_id'] or after['State'].get('Health',{}).get('Status')!='healthy' or identity(before)!=identity(after):raise ValueError('runtime verification failed')
   if run(['systemctl','is-active','shnas-app-center.service']).strip()!=b'active':raise ValueError('app center did not start')
   atomic(receipt,json.dumps({'sequence':m['sequence'],'image':after['Image'],'backup':str(backup),'installed_at':int(time.time())},indent=2).encode());print('Installed '+m['version']+'; rollback saved in '+str(backup))
  except BaseException:
   if switched:
    atomic(agent,oldagent,0o644)
    if oldhelper is None:helper.unlink(missing_ok=True)
    else:atomic(helper,oldhelper,0o644)
    atomic(compose,oldcompose,0o644);run(['systemctl','restart','shnas-app-center.service']);run(composecmd+['up','-d','--no-deps','--wait','--wait-timeout','90','web'],timeout=180)
   raise

def publish(a):
 out=a.output.resolve();out.mkdir(parents=True,exist_ok=True);art=out/'artifacts';art.mkdir(exist_ok=True)
 info=json.loads(run(['docker','image','inspect',a.image]))[0];stem='r'+str(a.sequence);tag=info['RepoTags'][0]
 # The image id is part of the immutable name; a rebuilt image never reuses a stale archive.
 image=art/(stem+'-'+info['Architecture']+'-'+info['Id'].split(':',1)[1][:16]+'.docker.tar.gz')
 if not image.exists():
  fd,tmp=tempfile.mkstemp(prefix='.image-',dir=art)
  try:
   with os.fdopen(fd,'wb') as raw,gzip.GzipFile(fileobj=raw,mode='wb',mtime=0) as gz:
    proc=subprocess.Popen(['docker','save',a.image],stdout=subprocess.PIPE,stderr=subprocess.PIPE)
    while chunk:=proc.stdout.read(1024**2):gz.write(chunk)
    if proc.wait():raise ValueError('docker save failed')
   os.chmod(tmp,0o644);os.replace(tmp,image)
  finally:
   with contextlib.suppress(FileNotFoundError):os.unlink(tmp)
 artifacts={}
 for name,path in [('server-image',image),('app-center',a.agent),('app-center-manifest',a.agent.with_name('app_center_manifest.py')),('android-apk',a.apk),('updater',Path(__file__)),('public-key',KEY)]:
  filename={'app-center':stem+'-app-center.py','app-center-manifest':stem+'-app-center-manifest.py','android-apk':'android-'+str(a.apk_code)+'.apk','updater':stem+'-official-update.py','public-key':'official-ed25519.pem'}.get(name,path.name);dest=art/filename
  if dest!=path:
   if dest.exists() and sha(dest)!=sha(path):raise ValueError('immutable artifact already differs: '+filename)
   if not dest.exists():atomic(dest,path.read_bytes(),0o644)
  artifacts[name]={'url':ORIGIN+'/updates/artifacts/'+filename,'bytes':dest.stat().st_size,'sha256':sha(dest)}
 binary=run(['docker','run','--rm','--read-only','--network','none','--entrypoint','sha256sum',a.image,'/usr/local/bin/shnas']).decode().split()[0]
 if not 1<=a.rollout<=100:raise ValueError('--rollout must be 1..100')
 m={'format':1,'channel':a.channel,'rollout':a.rollout,'sequence':a.sequence,'version':stem,'published':int(time.time()),'expires':int(time.time())+90*86400,'notes':a.notes.read_text().splitlines(),'server':{'architecture':info['Architecture'],'image_id':info['Id'],'image_tag':tag,'compatible_from':a.compatible_from,'backend_sha256':binary,'migration':'none'},'android':{'version':a.apk_version,'version_code':a.apk_code},'artifacts':artifacts}
 raw=json.dumps(m,sort_keys=True,separators=(',',':'),ensure_ascii=False).encode()
 with tempfile.TemporaryDirectory() as tmp:
  p=Path(tmp);(p/'payload').write_bytes(raw);sig=run(['openssl','pkeyutl','-sign','-inkey',str(a.key),'-rawin','-in',str(p/'payload')])
 envelope={'signed':base64.b64encode(raw).decode(),'signature':sig.hex()};verify(envelope);data=json.dumps(envelope,indent=2).encode()+b'\n';atomic(out/(stem+'.json'),data,0o644);atomic(out/(a.channel+'.json'),data,0o644);print(json.dumps({'version':stem,'channel':a.channel,'rollout':a.rollout,'architecture':info['Architecture'],'artifacts':{k:v['bytes'] for k,v in artifacts.items()}}))
def main():
 p=argparse.ArgumentParser();subs=p.add_subparsers(dest='command',required=True)
 c=subs.add_parser('check');d=subs.add_parser('download');d.add_argument('--output',type=Path,required=True);d.add_argument('--component',choices=['server','android'],default='server')
 ap=subs.add_parser('apply');ap.add_argument('--repo',type=Path,required=True);ap.add_argument('--ignore-rollout',action='store_true',help='install now even if this NAS is outside the staged rollout')
 for x in (c,d,ap):x.add_argument('--state',type=Path,default=STATE);x.add_argument('--channel',choices=CHANNELS,help='default: the channel saved in STATE/channel, else stable')
 ch=subs.add_parser('channel',help='show or save the update channel for this NAS');ch.add_argument('name',nargs='?',choices=CHANNELS);ch.add_argument('--state',type=Path,default=STATE)
 pub=subs.add_parser('publish');pub.add_argument('--image',required=True);pub.add_argument('--sequence',type=int,required=True);pub.add_argument('--compatible-from',action='append',required=True);pub.add_argument('--agent',type=Path,required=True);pub.add_argument('--apk',type=Path,required=True);pub.add_argument('--apk-version',required=True);pub.add_argument('--apk-code',type=int,required=True);pub.add_argument('--notes',type=Path,required=True);pub.add_argument('--key',type=Path,required=True);pub.add_argument('--output',type=Path,required=True);pub.add_argument('--channel',choices=CHANNELS,default='stable');pub.add_argument('--rollout',type=int,default=100,help='percent of NAS installs offered this release')
 a=p.parse_args()
 if a.command=='publish':publish(a);return
 if a.command=='channel':
  if a.name:atomic(a.state/'channel',(a.name+'\n').encode(),0o644)
  print(selected_channel(a.state));return
 channel=selected_channel(a.state,a.channel);m=fetch(channel)
 if a.command=='check':
  out={k:m[k] for k in ('version','sequence','channel','notes','server','android')};out['rollout']=m.get('rollout',100);out['following']=channel
  out['offered']=eligible(m,install_id(a.state));print(json.dumps(out,ensure_ascii=False,indent=2))
 elif a.command=='download':
  for name in (['android-apk'] if a.component=='android' else [n for n in ('server-image','app-center','app-center-manifest') if n in m['artifacts']]):print(download(m,name,a.output))
 else:apply_release(m,a.repo,a.state,a.ignore_rollout)
if __name__=='__main__':main()
