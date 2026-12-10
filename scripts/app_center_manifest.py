"""Shared App Center primitives and the local addon manifest contract.

Addon authors can validate a manifest without running the service:
    python3 scripts/app_center.py --check-manifest my-app.shnas.json
The format is documented in docs/addons.md.
"""
from __future__ import annotations
import hashlib,json,os,re,time
from pathlib import Path
from urllib.parse import urlsplit
VERSION='r223-local-addons';MIB=1024**2
ID=re.compile(r'^[a-z][a-z0-9-]{1,31}$');DIGEST=re.compile(r'^sha256:[0-9a-f]{64}$');KEY=re.compile(r'^[A-Za-z0-9_-]{8,100}$')
IMAGE=re.compile(r'(docker\.io|ghcr\.io|docker\.gitea\.com)/[a-z0-9][a-z0-9/_.-]+')
ERRORS={'invalid-request':400,'unknown-app':404,'app-busy':409,'plan-changed':409,'not-installed':409,'not-managed-container':409,'unsupported-platform':409,'permission-review-required':400,'insufficient-disk':507,'insufficient-memory':507,'queue-full':429,'image-pull-failed':502,'app-health-failed':502,'app-command-failed':502,'invalid-catalog':503,'unsafe-storage':503,'gateway-not-configured':409,'reauthentication-required':401,'forbidden':403,'csrf-invalid':403,'origin-invalid':403,'recovery-read-only':503,'backup-too-large':413,'idempotency-conflict':409}
ERRORS.update({'invalid-manifest':400,'addon-conflict':409,'addon-limit':409,'version-not-newer':409,'addon-storage-changed':409})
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

MANIFEST_FIELDS={'v','id','name','version','summary','category','image','digests','port','user','memory_mb','cpu','volumes','env','homepage','docs','release_notes'}
def version_tuple(value):
 if not isinstance(value,str) or not re.fullmatch(r'(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})',value):fail('invalid-manifest')
 return tuple(map(int,value.split('.')))
def addon_manifest(value):
 if not isinstance(value,dict) or set(value)-MANIFEST_FIELDS or type(value.get('v')) is not int or value['v']!=1 or len(canonical(value).encode())>24576:fail('invalid-manifest')
 m=dict(value)
 for key,limit in [('id',32),('name',80),('summary',400),('image',200),('user',20),('release_notes',4000),('homepage',500),('docs',500)]:
  v=m.get(key,'' if key in ('release_notes','homepage','docs') else None)
  if not isinstance(v,str) or len(v)>limit or (not v.strip() and key not in ('release_notes','homepage','docs')) or any(ord(c)<32 and not (key=='release_notes' and c=='\n') for c in v):fail('invalid-manifest')
  m[key]=v
 if not ID.fullmatch(m['id']) or m.get('category') not in ('media','productivity','knowledge','sharing','developer'):fail('invalid-manifest')
 version_tuple(m.get('version'))
 if not IMAGE.fullmatch(m['image']):fail('invalid-manifest')
 if not re.fullmatch(r'[1-9][0-9]{0,5}:[1-9][0-9]{0,5}',m['user']):fail('invalid-manifest')
 for key,lo,hi in [('port',80,65535),('memory_mb',64,4096)]:
  if type(m.get(key)) is not int or not lo<=m[key]<=hi:fail('invalid-manifest')
 if type(m.get('cpu')) not in (int,float) or not .1<=m['cpu']<=2:fail('invalid-manifest')
 ds=m.get('digests')
 if not isinstance(ds,dict) or not ds or set(ds)-{'arm64','amd64'} or any(not isinstance(v,str) or not DIGEST.fullmatch(v) for v in ds.values()):fail('invalid-manifest')
 for key in ('homepage','docs'):
  if m[key]:
   try:u=urlsplit(m[key]);valid=u.scheme=='https' and u.hostname and not u.username and not u.password and u.port in (None,443)
   except ValueError:valid=False
   if not valid:fail('invalid-manifest')
 volumes=m.setdefault('volumes',{});env=m.setdefault('env',{})
 if not isinstance(volumes,dict) or len(volumes)>4 or any(not ID.fullmatch(k) or (not isinstance(v,str) or not re.fullmatch(r'/[a-zA-Z0-9_/-]{1,120}',v) or '..' in v.split('/') or not (v in ('/data','/config','/app/data') or v.startswith(('/home/app/','/var/lib/','/var/opt/','/opt/data/')))) for k,v in volumes.items()) or len(set(volumes.values()))!=len(volumes):fail('invalid-manifest')
 if not isinstance(env,dict) or len(env)>32 or any(not re.fullmatch(r'[A-Za-z_][A-Za-z0-9_]{0,63}',k) or not isinstance(v,str) or len(v)>2048 or any(c in v for c in '\r\n\0') for k,v in env.items()):fail('invalid-manifest')
 return m
def addon_recipe(m,slot):
 app={**m,'index':slot,'readonly':True,'available':True,'validation':'local-manifest','source':'local-addon','upstream_version':m['version'],'setup':'이 NAS에만 등록한 로컬 애드온입니다. 제작자와 이미지 내용을 확인하세요.','internet_reason':'기본은 인터넷 차단입니다. 앱에 필요한 경우에만 허용하세요.'}
 app['recipe_hash']=digest(app);return app
