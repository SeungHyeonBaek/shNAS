#!/usr/bin/env python3
"""Build a candidate-only image preserving all existing stylesheet bytes."""
from pathlib import Path
import hashlib,json,os,shutil,subprocess,tempfile,uuid,time,socket,urllib.request,gzip
R=Path(__file__).resolve().parents[1];O=Path('/home/ubuntu/shnas-validation-r205/qa15-vault')
BASE='shnas-rust:all-features-20260918-r205-quality-qa11';TAG='shnas-rust:all-features-20260920-qa15-vault'
BINARY='a2351eaab9502681ba6319b3784a665926e31e1dffc7ee505cc36f779ab0e8ee'
def run(args,**kw):return subprocess.run(args,check=True,**kw)
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
assert sha(R/'.release-target/release-optimized/shnas')==BINARY
report=json.loads((O/'verified/verified-browser.json').read_text());assert report['passed']
assert next(c['detail']['delivered'] for c in report['checks'] if c['name']=='browser-delivered-app-matches-selected-source')==sha(R/'web/app.js')
for name in ['app.js','index.html','sw.js','shnas-player.js']:
 p=R/'web'/name;assert gzip.decompress(p.with_name(p.name+'.gz').read_bytes())==p.read_bytes(),name
run(['node',str(R/'scripts/r205_vault_session_test.js')])
run(['python3',str(R/'scripts/r205_style_invariants.py')])
context=Path(tempfile.mkdtemp(prefix='image-context-',dir=O))
shutil.copytree(R/'web',context/'web')
commit=subprocess.check_output(['git','rev-parse','HEAD'],cwd=R,text=True).strip()
(context/'Dockerfile').write_text(f'FROM {BASE}\nCOPY --chown=10001:10001 web/ /app/web-qa15-vault/\nENV NAS_STATIC=/app/web-qa15-vault\nLABEL shnas.ui.commit="{commit}" shnas.ui.scope="vault-media-and-drag-fixes"\n')
manifest={str(p.relative_to(context/'web')):sha(p) for p in (context/'web').rglob('*') if p.is_file()}
with (O/'image-build.log').open('w') as log:run(['docker','build','--network=none','--pull=false','-t',TAG,str(context)],stdout=log,stderr=subprocess.STDOUT)
image=subprocess.check_output(['docker','image','inspect','-f','{{.Id}}',TAG],text=True).strip()
# Hash checks run with the image's ordinary user and no data or network access.
command="cd /app/web-qa15-vault && find . -type f -exec sha256sum {} +"
output=subprocess.check_output(['docker','run','--rm','--network=none','--read-only','--cap-drop=ALL',image,'sh','-c',command],text=True)
observed={}
for line in output.splitlines():
 h,name=line.split('  ',1);assert name.startswith('./');observed[name[2:]]=h
actual_binary=subprocess.check_output(['docker','run','--rm','--network=none','--read-only','--cap-drop=ALL',image,'sha256sum','/usr/local/bin/shnas'],text=True).split()[0]
assert observed==manifest and actual_binary==BINARY
receipt={'image':TAG,'image_id':image,'commit':commit,'binary_sha256':BINARY,'web_files_verified':len(manifest),'css_unchanged':18,'production_changed':False,'release_approved':False,'scope':'Candidate integration only; known recovery regressions and remote backup recovery remain outside this change.'}
(O/'image-receipt.json').write_text(json.dumps(receipt,indent=2));print(json.dumps(receipt,indent=2))
# Real browser exercises the packaged scripts, not a bind mount of source assets.
out=O/('image-browser-'+image.split(':')[-1][:12]);out.mkdir(exist_ok=True)
os.environ['QA15_EXPECTED_APP_SHA']=sha(R/'web/app.js')
name='shnas-qa15-vault-test-'+uuid.uuid4().hex[:8]
with tempfile.TemporaryDirectory(prefix='fixture-',dir=out) as temp:
 root=Path(temp)/'data';root.mkdir()
 with socket.socket() as sock:sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
 args=['docker','run','--rm','-d','--name',name,'--read-only','--tmpfs','/tmp:rw,nosuid,nodev,size=128m','--cpus','2','--memory','1g','--pids-limit','256','--cap-drop','ALL','--security-opt','no-new-privileges','--user',f'{os.getuid()}:{os.getgid()}','--mount',f'type=bind,src={root.resolve()},dst=/data','-p',f'127.0.0.1:{port}:8000']
 env={'NAS_ROOT':'/data','NAS_DB':'/data/.shnas.db','NAS_HOST':'0.0.0.0','NAS_PORT':'8000','NAS_USER':'qa-admin','NAS_PASSWORD':'r203-isolated-test-password','NAS_SECRET':'qa14-disposable-only-not-production','NAS_TOTAL_QUOTA_BYTES':'0','NAS_HTTP_OFFLOAD_FILES':'0','NAS_DIRECT_DOWNLOAD':'1'}
 for k,v in env.items():args.extend(['-e',k+'='+v])
 args.extend([image,'shnas','server']);started=False
 try:
  run(args,capture_output=True,text=True);started=True
  for _ in range(200):
   try:
    with urllib.request.urlopen(f'http://127.0.0.1:{port}/api/health',timeout=1) as r:
     if r.status==200:break
   except OSError:time.sleep(.1)
  else:raise RuntimeError('Fixture failed to start')
  homes=list((root/'homes').iterdir());assert len(homes)==1;home=homes[0]
  for f in ['작업 문서','사진','공유 준비']:(home/f).mkdir()
  for f in ['프로젝트 계획.txt','회의 메모.md','읽어주세요.txt','긴 이름의 파일을 읽을 수 있는지 확인하는 화면 검증 2026.txt']:(home/f).write_text('shNAS 화면 확인을 위한 임시 예제입니다.\n',encoding='utf8')
  for p in home.rglob('*'):os.utime(p,(1750000000,1750000000))
  with (out/'run.log').open('w') as log:run(['node',str(R/'scripts/r205_vault_ui_browser.js'),f'http://127.0.0.1:{port}',str(out),'image-integrated'],stdout=log,stderr=subprocess.STDOUT,timeout=240)
  report=json.loads((out/'image-integrated-browser.json').read_text());assert report['passed']
  receipt['packaged_browser_passed']=True;receipt['browser_checks']=len(report['checks']);receipt['browser_report']=str(out/'image-integrated-browser.json');(O/'image-receipt.json').write_text(json.dumps(receipt,indent=2))
  print(json.dumps({'packaged_browser_passed':True,'checks':len(report['checks']),'image_id':image}))
 finally:
  if started:
   result=subprocess.run(['docker','logs',name],capture_output=True,text=True);(out/'server.log').write_text(result.stdout+result.stderr)
   run(['docker','stop','-t','5',name],capture_output=True,text=True,timeout=15)
