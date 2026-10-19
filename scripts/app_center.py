#!/usr/bin/env python3
"""Curated app lifecycle service. No arbitrary image, mounts or shell from HTTP."""
from __future__ import annotations
import argparse,asyncio,contextlib,hashlib,hmac,ipaddress,json,os,platform,re,secrets,shutil,sqlite3,subprocess,tarfile,time
from pathlib import Path
from urllib.parse import urlsplit
from aiohttp import web,ClientSession,ClientTimeout,WSMsgType,DummyCookieJar
VERSION='r217-app-center';MIB=1024**2
ID=re.compile(r'^[a-z][a-z0-9-]{1,31}$');DIGEST=re.compile(r'^sha256:[0-9a-f]{64}$');KEY=re.compile(r'^[A-Za-z0-9_-]{8,100}$')
ERRORS={'invalid-request':400,'unknown-app':404,'app-busy':409,'plan-changed':409,'not-installed':409,'not-managed-container':409,'unsupported-platform':409,'permission-review-required':400,'insufficient-disk':507,'insufficient-memory':507,'queue-full':429,'image-pull-failed':502,'app-health-failed':502,'app-command-failed':502,'invalid-catalog':503,'unsafe-storage':503,'gateway-not-configured':409,'reauthentication-required':401,'forbidden':403,'csrf-invalid':403,'origin-invalid':403,'recovery-read-only':503,'backup-too-large':413,'idempotency-conflict':409}
class Failure(Exception):
 def __init__(self,code):self.code=code;super().__init__(code)
def fail(code):raise Failure(code)
def canonical(v):return json.dumps(v,sort_keys=True,separators=(',',':'),ensure_ascii=False)
def digest(v):return hashlib.sha256(canonical(v).encode()).hexdigest()
def now():return int(time.time())
def clean_directory(path,mode=0o700,uid=None,gid=None):
 path=Path(path)
 if not path.is_absolute() or '..' in path.parts:fail('unsafe-storage')
 fd=os.open('/',os.O_RDONLY|os.O_DIRECTORY)
 try:
  for i,part in enumerate(path.parts[1:]):
   try:child=os.open(part,os.O_RDONLY|os.O_DIRECTORY|os.O_NOFOLLOW,dir_fd=fd)
   except FileNotFoundError:
    os.mkdir(part,mode,dir_fd=fd);child=os.open(part,os.O_RDONLY|os.O_DIRECTORY|os.O_NOFOLLOW,dir_fd=fd)
    if i==len(path.parts)-2 and uid is not None:os.fchown(child,uid,gid if gid is not None else uid)
   except OSError:fail('unsafe-storage')
   os.close(fd);fd=child
  return os.fstat(fd)
 finally:os.close(fd)
def private_path(base,*parts):
 if any(not ID.fullmatch(p) for p in parts):fail('unsafe-storage')
 path=base.joinpath(*parts);clean_directory(path);return path

class Engine:
 def __init__(self,cfg):
  self.cfg=cfg;self.root=Path(cfg['state_root']);clean_directory(self.root);self.library_root=Path(cfg['library_root']);clean_directory(self.library_root,0o755)
  self.prefix=cfg.get('container_prefix','shnas-app-');self.namespace=cfg.get('namespace','shnas-app-center-v1')
  if not re.fullmatch(r'[a-z0-9-]{4,40}',self.prefix) or not re.fullmatch(r'[a-z0-9-]{4,60}',self.namespace):fail('invalid-catalog')
  self.arch={'aarch64':'arm64','x86_64':'amd64'}.get(platform.machine(),platform.machine());raw=json.loads(Path(cfg['catalog']).read_text());self.revision=raw['revision'];self.apps={}
  for app in raw['apps']:
   if not ID.fullmatch(app['id']) or app['id'] in self.apps:fail('invalid-catalog')
   if app.get('available') and (not re.fullmatch(r'(docker\.io|ghcr\.io|docker\.gitea\.com)/[a-z0-9][a-z0-9/_.-]+',app['image']) or not all(DIGEST.fullmatch(v) for v in app['digests'].values())):fail('invalid-catalog')
   if not 80<=app['port']<=65535 or not 64<=app['memory_mb']<=4096:fail('invalid-catalog')
   for name,mount in app['volumes'].items():
    if not ID.fullmatch(name) or not mount.startswith('/') or '..' in mount.split('/'):fail('invalid-catalog')
   app['recipe_hash']=digest(app);self.apps[app['id']]=app
  self.db_path=self.root/'state.sqlite'
  if self.db_path.is_symlink():fail('unsafe-storage')
  self.db=sqlite3.connect(self.db_path);self.db.row_factory=sqlite3.Row
  self.db.executescript("""PRAGMA journal_mode=WAL;PRAGMA synchronous=FULL;
  CREATE TABLE IF NOT EXISTS installs(id TEXT PRIMARY KEY,state TEXT NOT NULL,revision INTEGER NOT NULL,recipe TEXT NOT NULL,options TEXT NOT NULL,container_id TEXT,version TEXT,updated INTEGER NOT NULL,error TEXT NOT NULL DEFAULT '',retained INTEGER NOT NULL DEFAULT 0,backup TEXT);
  CREATE TABLE IF NOT EXISTS jobs(id TEXT PRIMARY KEY,request_key TEXT NOT NULL UNIQUE,actor TEXT NOT NULL,app_id TEXT NOT NULL,action TEXT NOT NULL,body_hash TEXT NOT NULL,state TEXT NOT NULL,stage TEXT NOT NULL,created INTEGER NOT NULL,updated INTEGER NOT NULL,error TEXT NOT NULL DEFAULT '');
  CREATE TABLE IF NOT EXISTS audit(seq INTEGER PRIMARY KEY,actor TEXT NOT NULL,app_id TEXT NOT NULL,action TEXT NOT NULL,job_id TEXT,created INTEGER NOT NULL);
  """);os.chmod(self.db_path,0o600)
  self.db.execute("UPDATE jobs SET state='failed',stage='interrupted',error='service-restarted',updated=? WHERE state IN ('queued','running')",(now(),))
  self.db.execute("UPDATE installs SET state='error',error='service-restarted',revision=revision+1 WHERE state IN ('installing','starting','stopping','updating','removing','backing-up')");self.db.commit()
  self.lock=asyncio.Lock();self.worker=asyncio.Semaphore(1);self.tasks=set();self.active={};self.health_cache={};self.closed=False
 def recipe(self,ident):
  if not isinstance(ident,str) or ident not in self.apps:fail('unknown-app')
  return self.apps[ident]
 def row(self,ident):
  r=self.db.execute('SELECT * FROM installs WHERE id=?',(ident,)).fetchone();return dict(r) if r else None
 async def command(self,args,timeout=30,missing_ok=False):
  p=await asyncio.create_subprocess_exec('docker',*args,stdout=asyncio.subprocess.PIPE,stderr=asyncio.subprocess.PIPE,env={'PATH':'/usr/bin:/usr/local/bin:/bin','HOME':str(self.root),'LANG':'C.UTF-8'})
  async def bounded(stream,limit):
   chunks=[];total=0
   while True:
    chunk=await stream.read(65536)
    if not chunk:break
    total+=len(chunk)
    if total>limit:fail('app-command-failed')
    chunks.append(chunk)
   return b''.join(chunks)
  tasks=[asyncio.create_task(bounded(p.stdout,4*MIB)),asyncio.create_task(bounded(p.stderr,MIB))]
  try:
   async with asyncio.timeout(timeout):out,err=await asyncio.gather(*tasks);await p.wait()
  except BaseException:
   for task in tasks:task.cancel()
   with contextlib.suppress(ProcessLookupError):p.kill()
   await p.wait();await asyncio.gather(*tasks,return_exceptions=True);raise
  if p.returncode:
   if missing_ok:return None
   fail('image-pull-failed' if args[0]=='pull' else 'app-command-failed')
  return out.decode(errors='replace').strip()
 async def inspect(self,ident):
  raw=await self.command(['container','inspect',self.prefix+ident],missing_ok=True)
  if raw is None:return None
  data=json.loads(raw)[0];labels=data['Config'].get('Labels') or {}
  if labels.get('com.shnas.appcenter.namespace')!=self.namespace or labels.get('com.shnas.appcenter.id')!=ident:fail('not-managed-container')
  return data
 def options(self,app,value,row=None):
  if value is None:value=json.loads(row['options']) if row else {}
  if not isinstance(value,dict) or set(value)-{'internet','library'} or any(type(v)!=bool for v in value.values()):fail('invalid-request')
  opts={'internet':value.get('internet',False),'library':value.get('library',False)}
  if opts['library'] and not app.get('library'):fail('permission-review-required')
  return opts
 def limits(self,app,action):
  free=shutil.disk_usage(self.root).free
  if action in ('install','update','backup') and free<max(3*1024**3,app['memory_mb']*MIB):fail('insufficient-disk')
  if action in ('install','start','update'):
   mem=next((int(x.split()[1])*1024 for x in Path('/proc/meminfo').read_text().splitlines() if x.startswith('MemAvailable:')),0)
   if mem<app['memory_mb']*MIB+768*MIB:fail('insufficient-memory')
  return {'disk_free_bytes':free}
 def plan(self,ident,action,options=None):
  app=self.recipe(ident);row=self.row(ident)
  if action not in ('install','start','stop','restart','remove','update','backup'):fail('invalid-request')
  if ident in self.active:fail('app-busy')
  if action in ('install','update') and (not app.get('available') or self.arch not in app.get('digests',{})):fail('unsupported-platform')
  if action=='install' and row and row['state']!='removed':fail('app-busy')
  if action!='install' and (not row or row['state']=='removed'):fail('not-installed')
  if action not in ('install','update') and row:app=json.loads(row['recipe'])
  opts=self.options(app,options,row)
  if action not in ('install','update') and row and opts!=json.loads(row['options']):fail('invalid-request')
  resources=self.limits(app,action)
  value={'v':1,'id':ident,'action':action,'options':opts,'recipe_hash':app['recipe_hash'],'current_revision':row['revision'] if row else 0,'image':app['image']+'@'+app['digests'][self.arch],'memory_mb':app['memory_mb'],'cpu':app['cpu'],'readonly_rootfs':app['readonly'],'mounts':list(app['volumes'].values()),'library':str(self.library_root/ident) if opts['library'] else None,'data_preserved':True,'update_backup':action=='update'}
  value['plan_id']=digest(value);value['resources']=resources;return value
 async def submit(self,body,actor,revalidate=None):
  if not isinstance(body,dict) or set(body)-{'v','id','action','options','expected_plan','request_id'} or body.get('v')!=1:fail('invalid-request')
  key=body.get('request_id','')
  if not isinstance(key,str) or not KEY.fullmatch(key):fail('invalid-request')
  fingerprint=digest(body);request_key=actor+':'+key
  async with self.lock:
   prior=self.db.execute('SELECT * FROM jobs WHERE request_key=?',(request_key,)).fetchone()
   if prior:
    if prior['body_hash']!=fingerprint:fail('idempotency-conflict')
    return self.job(prior['id'])
   if len(self.tasks)>=8:fail('queue-full')
   plan=self.plan(body.get('id'),body.get('action'),body.get('options'))
   if not isinstance(body.get('expected_plan'),str) or not hmac.compare_digest(body['expected_plan'],plan['plan_id']):fail('plan-changed')
   ident=plan['id'];job=secrets.token_hex(16);app=self.recipe(ident);row=self.row(ident)
   state={'install':'installing','start':'starting','stop':'stopping','restart':'starting','update':'updating','remove':'removing','backup':'backing-up'}[plan['action']]
   with self.db:
    self.db.execute("INSERT INTO installs(id,state,revision,recipe,options,updated) VALUES(?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET state=excluded.state,revision=excluded.revision,updated=excluded.updated,error=''",(ident,state,plan['current_revision']+1,canonical(app),canonical(plan['options']),now()))
    self.db.execute("INSERT INTO jobs(id,request_key,actor,app_id,action,body_hash,state,stage,created,updated) VALUES(?,?,?,?,?,?,'queued','waiting',?,?)",(job,request_key,actor,ident,plan['action'],fingerprint,now(),now()))
    self.db.execute('INSERT INTO audit(actor,app_id,action,job_id,created) VALUES(?,?,?,?,?)',(actor,ident,plan['action'],job,now()))
   self.active[ident]=job;t=asyncio.create_task(self.perform(job,app,plan,row,revalidate));self.tasks.add(t);t.add_done_callback(self.tasks.discard);return self.job(job)
 def job(self,ident):
  row=self.db.execute('SELECT id,app_id,action,state,stage,created,updated,error FROM jobs WHERE id=?',(ident,)).fetchone()
  if not row:fail('invalid-request')
  return {'v':1,**dict(row)}
 def stage(self,job,stage):
  with self.db:self.db.execute("UPDATE jobs SET state='running',stage=?,updated=? WHERE id=?",(stage,now(),job))
 async def backup(self,ident,job,container,resume=True):
  self.stage(job,'backup');running=bool(container and container['State']['Running'])
  if running:await self.command(['stop','--time','20',container['Id']],40)
  appdir=private_path(self.root/'volumes',ident);target=private_path(self.root/'backups',ident)/(str(now())+'-'+job+'.tar')
  def make():
   size=0;count=0
   for directory,dirs,names in os.walk(appdir,followlinks=False):
    for name in names:
     size+=(Path(directory)/name).lstat().st_size;count+=1
     if size>4*1024**3 or count>100000:fail('backup-too-large')
   if shutil.disk_usage(target.parent).free<size+2*1024**3:fail('insufficient-disk')
   try:
    with target.open('xb') as raw:
     os.chmod(target,0o600)
     with tarfile.open(fileobj=raw,mode='w',dereference=False) as tar:tar.add(appdir,arcname=ident)
     raw.flush();os.fsync(raw.fileno())
   except BaseException:
    with contextlib.suppress(FileNotFoundError):target.unlink()
    raise
  try:await asyncio.to_thread(make)
  except BaseException:
   if running:await self.command(['start',container['Id']],30)
   raise
  else:
   if running and resume:await self.command(['start',container['Id']],30)
  with self.db:self.db.execute('UPDATE installs SET backup=? WHERE id=?',(target.name,ident))
  return target.name
 async def prepare_storage(self,app,opts):
  base=private_path(self.root/'volumes',app['id']);uid,gid=map(int,app['user'].split(':'));mounts=[]
  for name,target in app['volumes'].items():
   path=base/name;created=not path.exists();clean_directory(path,uid=uid,gid=gid)
   if created:os.chown(path,uid,gid);os.chmod(path,0o750)
   mounts.append((str(path),target,False))
  if opts['library']:
   path=self.library_root/app['id'];created=not path.exists();clean_directory(path,0o770,1000,1000)
   if created:os.chown(path,1000,1000);os.chmod(path,0o770)
   mounts.append((str(path),app['library'],True))
  elif app.get('library'):
   empty=base/'empty-library';created=not empty.exists();clean_directory(empty,0o755,uid,gid)
   if created:os.chmod(empty,0o755)
   mounts.append((str(empty),app['library'],True))
  return mounts
 async def make_container(self,app,opts,reference):
  ident=app['id'];name=self.prefix+ident;network=name;labels=['--label','com.shnas.appcenter.namespace='+self.namespace,'--label','com.shnas.appcenter.id='+ident]
  found=await self.command(['network','inspect',network],missing_ok=True)
  if found:
   data=json.loads(found)[0]
   if (data.get('Labels') or {}).get('com.shnas.appcenter.namespace')!=self.namespace:fail('not-managed-container')
   if data.get('EnableIPv6'):fail('not-managed-container')
   if data['Internal']==opts['internet']:
    if data.get('Containers'):fail('app-busy')
    await self.command(['network','rm',data['Id']]);found=None
  if not found:
   argv=['network','create',*labels,'--driver','bridge','--ipv6=false','--opt','com.docker.network.bridge.name=snapp'+hashlib.sha256(network.encode()).hexdigest()[:9]]
   if not opts['internet']:argv.append('--internal')
   await self.command([*argv,network])
  mounts=await self.prepare_storage(app,opts);env=dict(app.get('env',{}));env['TZ']='Asia/Seoul'
  if app.get('bootstrap_secret'):
   path=private_path(self.root/'secrets',ident)/'initial-password'
   if not path.exists():
    with path.open('x') as f:f.write(secrets.token_urlsafe(24));os.chmod(path,0o600)
   if path.is_symlink() or not path.is_file():fail('unsafe-storage')
   env[app['bootstrap_secret']]=path.read_text()
  argv=['create','--name',name,*labels,'--label','com.shnas.appcenter.recipe='+app['recipe_hash'],'--restart','unless-stopped','--user',app['user'],'--cap-drop','ALL','--security-opt','no-new-privileges:true','--pids-limit','256','--memory',str(app['memory_mb'])+'m','--memory-swap',str(app['memory_mb'])+'m','--cpus',str(app['cpu']),'--log-opt','max-size=5m','--log-opt','max-file=2','--network',network,'--tmpfs','/tmp:rw,nosuid,nodev,size=128m,mode=1777']
  if app['readonly']:argv.append('--read-only')
  if not opts['internet']:argv+=['--dns','127.0.0.1']
  for host,target,readonly in mounts:argv+=['--mount',f'type=bind,src={host},dst={target}'+(',readonly' if readonly else '')]
  # Secrets are never exposed in docker CLI arguments.
  envfile=private_path(self.root/'secrets',ident)/'runtime-env'
  fd=os.open(envfile,os.O_WRONLY|os.O_CREAT|os.O_TRUNC|os.O_NOFOLLOW,0o600)
  with os.fdopen(fd,'w') as f:
   for key,value in sorted(env.items()):
    if not re.fullmatch('[A-Za-z_][A-Za-z0-9_]*',key) or any(c in str(value) for c in '\r\n\0'):fail('invalid-catalog')
    f.write(key+'='+str(value)+'\n')
  argv+=['--env-file',str(envfile)]
  for path in app.get('tmpfs',[]):
   if not re.fullmatch(r'/[a-zA-Z0-9_/-]+',path) or '..' in path.split('/'):fail('invalid-catalog')
   argv+=['--tmpfs',path+':rw,nosuid,nodev,size=64m,mode=1777']
  if app.get('entrypoint'):argv+=['--entrypoint',app['entrypoint']]
  argv+=[reference];argv+=app.get('command',[])
  try:return await self.command(argv,60)
  finally:
   with contextlib.suppress(FileNotFoundError):envfile.unlink()
 async def target(self,ident):
  app=self.recipe(ident);c=await self.inspect(ident)
  if not c or not c['State']['Running']:fail('not-installed')
  network=c['NetworkSettings']['Networks'].get(self.prefix+ident,{})
  address=network.get('IPAddress','')
  try:ip=ipaddress.ip_address(address)
  except ValueError:fail('app-command-failed')
  if not ip.is_private or ip.is_loopback or ip.is_link_local:fail('app-command-failed')
  return f'http://{address}:{app["port"]}'
 async def probe(self,app):
  try:
   url=await self.target(app['id'])
   async with ClientSession(timeout=ClientTimeout(total=3),trust_env=False) as c:
    async with c.get(url+app.get('health_path','/'),allow_redirects=False) as r:await r.content.read(2048);return 200<=r.status<400 or r.status in (401,403)
  except Exception:return False
 async def wait_health(self,app):
  until=time.monotonic()+self.cfg.get('health_timeout',90)
  while time.monotonic()<until:
   data=await self.inspect(app['id'])
   if data and data['State']['Running'] and await self.probe(app):return data
   await asyncio.sleep(1)
  fail('app-health-failed')
 async def perform(self,job,app,plan,old,revalidate):
  if plan['action'] not in ('install','update') and old:app=json.loads(old['recipe'])
  ident=app['id'];action=plan['action'];opts=plan['options'];final='error';error='';container_id=None;container=None
  try:
   async with self.worker:
    if self.closed:fail('reauthentication-required')
    if revalidate:await revalidate()
    self.limits(app,action);container=await self.inspect(ident)
    if action in ('install','update'):
     self.stage(job,'download');reference=plan['image']
     if await self.command(['image','inspect',reference],missing_ok=True) is None:await self.command(['pull',reference],600)
     image=json.loads(await self.command(['image','inspect',reference]))[0]
     if image['Architecture']!=self.arch:fail('unsupported-platform')
     if revalidate:await revalidate()
     if action=='update':await self.backup(ident,job,container,resume=False)
     if container:await self.command(['stop','--time','20',container['Id']],40);await self.command(['rm',container['Id']],30)
     self.stage(job,'create');container_id=await self.make_container(app,opts,reference)
     with self.db:self.db.execute('UPDATE installs SET recipe=?,options=?,retained=1 WHERE id=?',(canonical(app),canonical(opts),ident))
     if revalidate:await revalidate()
     self.stage(job,'starting');await self.command(['start',container_id],30);self.stage(job,'health-check');container=await self.wait_health(app);final='running'
     version='sha256:'+app['digests'][self.arch].split(':')[1][:12]
     with self.db:self.db.execute('UPDATE installs SET recipe=?,options=?,version=?,retained=1 WHERE id=?',(canonical(app),canonical(opts),version,ident))
    elif action in ('start','restart'):
     self.stage(job,'starting')
     if container is None:
      stored=json.loads(old['recipe']);container_id=await self.make_container(stored,opts,stored['image']+'@'+stored['digests'][self.arch])
     else:container_id=container['Id']
     await self.command(['restart' if action=='restart' else 'start',container_id],45);self.stage(job,'health-check');container=await self.wait_health(app);final='running'
    elif action=='stop':
     self.stage(job,'stopping')
     if container:await self.command(['stop','--time','20',container['Id']],40);container_id=container['Id']
     final='stopped'
    elif action=='remove':
     self.stage(job,'removing')
     if container:await self.command(['stop','--time','20',container['Id']],40);await self.command(['rm',container['Id']],30)
     raw=await self.command(['network','inspect',self.prefix+ident],missing_ok=True)
     if raw:
      data=json.loads(raw)[0]
      if (data.get('Labels') or {}).get('com.shnas.appcenter.namespace')!=self.namespace:fail('not-managed-container')
      await self.command(['network','rm',data['Id']],30)
     final='removed'
    elif action=='backup':
     await self.backup(ident,job,container);final='running' if container and container['State']['Running'] else 'stopped';container_id=container['Id'] if container else None
    if container_id is None and container and final!='removed':container_id=container['Id']
  except Failure as e:error=e.code
  except asyncio.CancelledError:error='service-restarted'
  except Exception as error_detail:
   error='app-command-failed'
   print('app-center-operation-error',ident,type(error_detail).__name__,flush=True)
  finally:
   if error and container_id and action in ('install','update','start','restart'):
    with contextlib.suppress(Exception):await self.command(['stop','--time','5',container_id],15)
   with self.db:
    self.db.execute('UPDATE installs SET state=?,error=?,container_id=?,updated=? WHERE id=?',(final,error,container_id,now(),ident))
    self.db.execute('UPDATE jobs SET state=?,stage=?,error=?,updated=? WHERE id=?',('failed' if error else 'completed','failed' if error else 'complete',error,now(),job))
   self.active.pop(ident,None)
 async def catalog(self,admin):
  apps=[]
  for app in self.apps.values():
   row=self.row(app['id']);installed=bool(row and row['state']!='removed');state=row['state'] if row else 'available'
   d={k:app.get(k) for k in ['id','name','category','summary','homepage','docs','setup','internet_reason','memory_mb','cpu','readonly','validation','image_bytes','upstream_version']}
   d.update(available=bool(app.get('available') and self.arch in app.get('digests',{})),runtime='container',installed=installed,state=state,retained_data=bool(row and row['retained']),version=row['version'] if row else None,update_available=bool(installed and json.loads(row['recipe']).get('recipe_hash')!=app['recipe_hash']),supports_library=bool(app.get('library')))
   if admin:d.update(error=row['error'] if row else '',options=json.loads(row['options']) if row else {'internet':False,'library':False},image_digest=app.get('digests',{}).get(self.arch),publisher_image=app['image'],local_port=self.cfg.get('port_base',56800)+app['index'],library_path=str(self.library_root/app['id']) if app.get('library') else None,has_initial_password=bool(app.get('bootstrap_secret') and installed),backup=row['backup'] if row else None)
   if installed and app['id'] not in self.active:
    try:
     c=await self.inspect(app['id']);d['runtime_state']='missing' if not c else c['State']['Status']
     if c and c['State']['Running']:
      cache=self.health_cache.get(app['id']);ok=cache[1] if cache and time.monotonic()-cache[0]<5 else await self.probe(app);self.health_cache[app['id']]=(time.monotonic(),ok);d['health']='ok' if ok else 'unavailable'
     else:
      d['health']='stopped'
      if d['state']=='running':d['state']='stopped' if c else 'error'
    except Failure:d['health']='unmanaged-conflict'
   apps.append(d)
  jobs=[dict(x) for x in self.db.execute('SELECT id,app_id,action,state,stage,created,updated,error FROM jobs ORDER BY created DESC LIMIT 30')] if admin else []
  return {'v':1,'revision':self.revision,'architecture':self.arch,'apps':apps,'jobs':jobs,'can_manage':admin,'disk_free_bytes':shutil.disk_usage(self.root).free if admin else None,'access':{'public_base':self.cfg.get('public_base',''),'configured':bool(self.cfg.get('public_base')),'mode':'separate-origin-gateway' if self.cfg.get('public_base') else 'private-only'},'data_policy':'remove-preserves-data'}

class Service:
 def __init__(self,cfg,engine):
  self.cfg=cfg;self.engine=engine;self.client=None;self.limit=asyncio.Semaphore(20);self.tickets={};self.sessions={};self.origin=cfg['origin'].rstrip('/');self.base=cfg['backend'].rstrip('/');p=urlsplit(self.base)
  if p.scheme!='http' or p.hostname not in ('127.0.0.1','localhost') or p.path:fail('invalid-catalog')
  host=cfg.get('public_base','')
  if host and (not re.fullmatch(r'[a-z0-9.-]+',host) or host.endswith('.trycloudflare.com')):fail('invalid-catalog')
 async def startup(self,app):
  self.client=ClientSession(timeout=ClientTimeout(total=10),trust_env=False,cookie_jar=DummyCookieJar());self.private_runners=[]
  if self.cfg.get('private_listeners',True):
   for ident,recipe in self.engine.apps.items():
    async def private(request,ident=ident):
     try:
      port=self.cfg.get('port_base',56800)+self.engine.apps[ident]['index']
      if request.host not in ('127.0.0.1:'+str(port),'localhost:'+str(port)):fail('origin-invalid')
      if request.headers.get('Origin') and request.headers['Origin']!=request.scheme+'://'+request.host:fail('origin-invalid')
      return await self.forward(request,ident,request.host)
     except Exception:return web.Response(status=503,text='This app is not running. Open the shNAS App Center.',headers={'Cache-Control':'no-store'})
    local=web.Application(client_max_size=512*MIB);local.router.add_route('*','/{tail:.*}',private);runner=web.AppRunner(local,access_log=None);await runner.setup();await web.TCPSite(runner,'127.0.0.1',self.cfg.get('port_base',56800)+recipe['index']).start();self.private_runners.append(runner)
 async def cleanup(self,app):
  self.engine.closed=True
  for runner in getattr(self,'private_runners',[]):await runner.cleanup()
  for task in list(self.engine.tasks):task.cancel()
  if self.engine.tasks:await asyncio.gather(*self.engine.tasks,return_exceptions=True)
  await self.client.close();self.engine.db.close()
 async def authenticate(self,headers,write=False,admin=False):
  forwarded={k:headers[k] for k in ['Cookie','User-Agent','X-NAS-Client-Instance'] if k in headers}
  if not forwarded.get('Cookie') or len(forwarded['Cookie'])>8192:fail('reauthentication-required')
  forwarded.update({'Host':urlsplit(self.origin).hostname,'X-Forwarded-Proto':'https'})
  async with self.client.get(self.base+'/api/v2/me',headers=forwarded,allow_redirects=False) as r:
   if r.status!=200:fail('reauthentication-required')
   data=await r.json();user=data.get('user',{})
  if user.get('guest') or user.get('state')!='active' or user.get('must_change_password'):fail('forbidden')
  if admin and user.get('role')!='admin':fail('forbidden')
  async with self.client.get(self.base+('/api/v2/admin/features' if admin else '/api/v2/apps'),headers=forwarded,allow_redirects=False) as r:
   if r.status!=200:fail('forbidden')
   await r.content.read(65536)
  if write:
   if headers.get('Origin') and headers['Origin']!=self.origin:fail('origin-invalid')
   sent=headers.get('X-CSRF-Token','');expected=data.get('csrf','')
   if not sent or not expected or not hmac.compare_digest(sent,expected):fail('csrf-invalid')
   async with self.client.get(self.base+'/api/health') as r:
    health=await r.json();recovery=health.get('recovery',{})
    if r.status!=200 or recovery.get('read_only') or recovery.get('filesystem_read_only'):fail('recovery-read-only')
  return user,forwarded
 async def api(self,request):
  if self.limit.locked():return self.error('queue-full')
  async with self.limit:
   try:
    tail=request.path.removeprefix('/api/v2/app-center').strip('/');write=request.method=='POST';user,headers=await self.authenticate(request.headers,write,tail!='catalog')
    if request.method=='GET' and tail=='catalog':return self.json(await self.engine.catalog(user.get('role')=='admin'))
    if request.method=='GET' and tail.startswith('jobs/'):return self.json(self.engine.job(tail[5:]))
    if not write or request.content_type!='application/json':fail('invalid-request')
    body=await request.json()
    if not isinstance(body,dict) or body.get('v')!=1:fail('invalid-request')
    if tail=='plan':
     if set(body)-{'v','id','action','options'}:fail('invalid-request')
     return self.json(self.engine.plan(body.get('id'),body.get('action'),body.get('options')))
    if tail=='execute':
     async def revalidate():
      latest,_=await self.authenticate(headers,False,True)
      async with self.client.get(self.base+'/api/health') as health_response:
       health=await health_response.json()
       if health_response.status!=200 or health.get('recovery',{}).get('read_only') or health.get('recovery',{}).get('filesystem_read_only'):fail('recovery-read-only')
      if latest['id']!=user['id']:fail('forbidden')
     return self.json(await self.engine.submit(body,user['id'],revalidate),202)
    if tail=='credentials':
     if set(body)!={'v','id'}:fail('invalid-request')
     recipe=self.engine.recipe(body['id']);row=self.engine.row(body['id'])
     if not recipe.get('bootstrap_secret') or not row or row['state']=='removed':fail('not-installed')
     path=self.engine.root/'secrets'/body['id']/'initial-password'
     if path.is_symlink():fail('unsafe-storage')
     return self.json({'v':1,'username':'admin','password':path.read_text()})
    if tail=='launch':
     if set(body)!={'v','id'}:fail('invalid-request')
     ident=body['id'];self.engine.recipe(ident);row=self.engine.row(ident)
     if not row or row['state']!='running':fail('not-installed')
     if not self.cfg.get('public_base'):fail('gateway-not-configured')
     self.tickets={k:v for k,v in self.tickets.items() if v['expires']>now()}
     if len(self.tickets)>=128:fail('queue-full')
     token=secrets.token_urlsafe(32);self.tickets[digest(token)]={'id':ident,'actor':user['id'],'headers':headers,'expires':now()+60}
     return self.json({'v':1,'url':'https://'+ident+'.'+self.cfg['public_base']+'/_shnas_launch?ticket='+token,'expires':now()+60})
    fail('invalid-request')
   except Failure as e:return self.error(e.code)
   except (ValueError,TypeError,KeyError,web.HTTPRequestEntityTooLarge):return self.error('invalid-request')
   except Exception:return self.error('app-command-failed')
 def json(self,value,status=200):return web.json_response(value,status=status,headers={'Cache-Control':'no-store','X-Content-Type-Options':'nosniff','Referrer-Policy':'no-referrer','Content-Security-Policy':"default-src 'none'; frame-ancestors 'none'"})
 def error(self,code):return self.json({'v':1,'error':{'code':code,'message':code}},ERRORS.get(code,503))
 async def gateway(self,request):
  host=request.host.split(':')[0].lower();base=self.cfg.get('public_base','');ident=host.removesuffix('.'+base) if base and host.endswith('.'+base) else ''
  if ident not in self.engine.apps:return web.Response(status=404,text='App gateway is not configured.')
  try:
   if request.path=='/_shnas_launch':
    value=self.tickets.pop(digest(request.query.get('ticket','')),None)
    if not value or value['expires']<=now() or value['id']!=ident:fail('reauthentication-required')
    await self.authenticate(value['headers'],False,True);self.sessions={k:v for k,v in self.sessions.items() if v['expires']>now()}
    if len(self.sessions)>=256:fail('queue-full')
    token=secrets.token_urlsafe(32);self.sessions[digest(token)]={**value,'expires':now()+3600};r=web.Response(status=303,headers={'Location':'/','Cache-Control':'no-store','Referrer-Policy':'no-referrer'});r.set_cookie('__Host-shnas_app',token,max_age=3600,httponly=True,secure=True,samesite='Strict',path='/');return r
   session=self.sessions.get(digest(request.cookies.get('__Host-shnas_app','')))
   if not session or session['expires']<=now() or session['id']!=ident:fail('reauthentication-required')
   await self.authenticate(session['headers'],False,True);row=self.engine.row(ident)
   if not row or row['state']!='running':fail('not-installed')
   if request.headers.get('Origin') and request.headers['Origin']!='https://'+host:fail('origin-invalid')
   if request.headers.get('Sec-Fetch-Site')=='cross-site':fail('origin-invalid')
   return await self.forward(request,ident,host,session)
  except Failure:return web.Response(status=403,text='Open this app from the shNAS App Center to sign in.',headers={'Cache-Control':'no-store','Content-Security-Policy':"default-src 'none'"})
  except Exception:return web.Response(status=502,text='The app is unavailable.',headers={'Cache-Control':'no-store'})
 async def forward(self,request,ident,host,session=None):
  base=await self.engine.target(ident);target=base+request.raw_path
  blocked={'host','cookie','connection','upgrade','content-length','transfer-encoding','proxy-authorization','x-nas-client-instance'}
  forwarded={k:v for k,v in request.headers.items() if k.lower() not in blocked and not k.lower().startswith(('x-forwarded','cf-','x-shnas'))};forwarded.update({'Host':host,'X-Forwarded-Host':host,'X-Forwarded-Proto':'https' if session else request.scheme,'X-Forwarded-For':request.remote or '127.0.0.1'})
  cookies=[x.strip() for x in request.headers.get('Cookie','').split(';') if x.strip() and not x.strip().split('=',1)[0].lower().startswith(('nas_','__host-shnas','__secure-nas'))]
  if cookies:forwarded['Cookie']='; '.join(cookies)
  if request.headers.get('Upgrade','').lower()=='websocket':
   outgoing=await self.client.ws_connect(target,headers=forwarded,heartbeat=25,max_msg_size=8*MIB);incoming=web.WebSocketResponse(heartbeat=25,max_msg_size=8*MIB);await incoming.prepare(request)
   async def relay(source,dest):
    async for msg in source:
     if msg.type==WSMsgType.TEXT:await dest.send_str(msg.data)
     elif msg.type==WSMsgType.BINARY:await dest.send_bytes(msg.data)
     else:break
   async def guard():
    while not incoming.closed and not outgoing.closed:
     await asyncio.sleep(15)
     try:
      if self.engine.row(ident)['state']!='running':fail('forbidden')
      if session and session['expires']<=now():fail('forbidden')
      if session:await self.authenticate(session['headers'],False,True)
     except Exception:
      await incoming.close(code=1008);await outgoing.close(code=1008);return
   task=asyncio.create_task(guard())
   relays=[asyncio.create_task(relay(incoming,outgoing)),asyncio.create_task(relay(outgoing,incoming))]
   try:await asyncio.wait(relays,return_when=asyncio.FIRST_COMPLETED)
   finally:
    task.cancel()
    for relay_task in relays:relay_task.cancel()
    await asyncio.gather(task,*relays,return_exceptions=True)
    await outgoing.close();await incoming.close()
   return incoming
  async with self.client.request(request.method,target,headers=forwarded,data=request.content.iter_chunked(65536) if request.can_read_body else None,allow_redirects=False,timeout=ClientTimeout(total=None,sock_connect=5,sock_read=120),auto_decompress=False) as up:
   response=web.StreamResponse(status=up.status)
   for key,value in up.headers.items():
    if key.lower() not in ('set-cookie','connection','transfer-encoding','keep-alive','proxy-authenticate','upgrade') and not key.lower().startswith('x-accel-'):
     if key.lower()=='location' and value.startswith('http://127.0.0.1:'):value='/'+value.split('/',3)[-1]
     response.headers.add(key,value)
   for raw in up.headers.getall('Set-Cookie',[]):
    if raw.split('=',1)[0].lower().startswith(('nas_','__host-shnas','__secure-nas')):continue
    response.headers.add('Set-Cookie',re.sub(r';\s*Domain=[^;]*','',raw,flags=re.I))
   response.headers['Referrer-Policy']='no-referrer';await response.prepare(request)
   async for chunk in up.content.iter_chunked(65536):await response.write(chunk)
   return response
 def app(self):
  a=web.Application(client_max_size=32768);a.router.add_route('*','/api/v2/app-center/{tail:.*}',self.api);a.router.add_route('*','/{tail:.*}',self.gateway);a.on_startup.append(self.startup);a.on_cleanup.append(self.cleanup);return a

def firewall():
 def rule(chain,parts):
  base=['iptables','-w','5']
  if subprocess.run(base+['-C',chain,*parts],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL).returncode:subprocess.run(base+['-I',chain,'1',*parts],check=True,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
 rule('INPUT',['-i','snapp+','-m','conntrack','!','--ctstate','ESTABLISHED,RELATED','-j','DROP'])
 for cidr in ['0.0.0.0/8','10.0.0.0/8','100.64.0.0/10','127.0.0.0/8','169.254.0.0/16','172.16.0.0/12','192.168.0.0/16','224.0.0.0/4','240.0.0.0/4']:rule('DOCKER-USER',['-i','snapp+','-d',cidr,'-m','conntrack','!','--ctstate','ESTABLISHED,RELATED','-j','DROP'])
def main():
 p=argparse.ArgumentParser();p.add_argument('--config',required=True,type=Path);p.add_argument('--firewall-only',action='store_true');a=p.parse_args()
 if a.firewall_only:firewall();return
 cfg=json.loads(a.config.read_text())
 if cfg.get('firewall',True):firewall()
 service=Service(cfg,Engine(cfg));web.run_app(service.app(),host='127.0.0.1',port=cfg.get('listen_port',56770),access_log=None,print=None,shutdown_timeout=20)
if __name__=='__main__':main()
