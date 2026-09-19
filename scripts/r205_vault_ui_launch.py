#!/usr/bin/env python3
"""Run UI checks against normal first-start provisioning in a new private directory.
No existing database is opened or altered by this launcher.
"""
from pathlib import Path
import argparse,os,subprocess,tempfile,socket,time,urllib.request,json,hashlib
p=argparse.ArgumentParser();p.add_argument('--binary',required=True,type=Path);p.add_argument('--web',required=True,type=Path);p.add_argument('--output',required=True,type=Path);p.add_argument('--label',default='before');a=p.parse_args()
a.output.mkdir(parents=True,exist_ok=True)
with tempfile.TemporaryDirectory(prefix='ui-fixture-',dir=a.output) as tmp:
 root=Path(tmp)/'data';root.mkdir()
 with socket.socket() as s:s.bind(('127.0.0.1',0));port=s.getsockname()[1]
 env={k:v for k,v in os.environ.items() if not k.startswith(('NAS_','COMPOSE_'))}
 env.update(NAS_ROOT=str(root),NAS_DB=str(root/'.shnas.db'),NAS_STATIC=str(a.web.resolve()),NAS_HOST='127.0.0.1',NAS_PORT=str(port),NAS_USER='qa-admin',NAS_PASSWORD='r203-isolated-test-password',NAS_SECRET='r205-disposable-ui-fixture-not-for-production',NAS_TOTAL_QUOTA_BYTES='0',NAS_HTTP_OFFLOAD_FILES='0',NAS_DIRECT_DOWNLOAD='1')
 with (a.output/(a.label+'-server.log')).open('w') as log:
  server=subprocess.Popen([str(a.binary.resolve()),'server'],env=env,stdout=log,stderr=log)
  try:
   for _ in range(200):
    if server.poll() is not None:raise RuntimeError('isolated server exited')
    try:
     with urllib.request.urlopen(f'http://127.0.0.1:{port}/api/health',timeout=1) as r:
      if r.status==200:break
    except OSError:time.sleep(.1)
   else:raise RuntimeError('server start timed out')
   homes=list((root/'homes').iterdir());assert len(homes)==1 and homes[0].is_dir()
   home=homes[0]
   for name in ['작업 문서','사진','공유 준비']:(home/name).mkdir()
   for name in ['프로젝트 계획.txt','회의 메모.md','읽어주세요.txt','긴 이름의 파일을 읽을 수 있는지 확인하는 화면 검증 2026.txt']:(home/name).write_text('shNAS 화면 확인을 위한 임시 예제입니다.\n',encoding='utf8')
   for i in range(8):(home/'작업 문서'/f'문서-{i+1:02}.txt').write_text('synthetic content '+str(i))
   for entry in home.rglob('*'):
    os.utime(entry,(1750000000,1750000000))
   os.environ['QA15_EXPECTED_APP_SHA']=hashlib.sha256((a.web/'app.js').read_bytes()).hexdigest()
   result=subprocess.run(['node',str(Path(__file__).with_name('r205_vault_ui_browser.js')),f'http://127.0.0.1:{port}',str(a.output.resolve()),a.label],timeout=240)
   if result.returncode:raise RuntimeError('browser checks failed')
  finally:
   server.terminate()
   try:server.wait(timeout=10)
   except subprocess.TimeoutExpired:server.kill();server.wait(timeout=5)
