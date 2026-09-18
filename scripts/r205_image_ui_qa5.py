#!/usr/bin/env python3
"""Exercise QA5's packaged web UI with a temporary, unprivileged data tree.
No existing server URL, data root, credential, or production image is accepted.
"""
from pathlib import Path
import argparse,hashlib,json,os,socket,subprocess,tempfile,time,urllib.request,uuid
IMAGE='shnas-rust:all-features-20260918-r205-quality-qa5'
ROOT=Path('/home/ubuntu/shnas-r205-quality')
OUT=Path('/home/ubuntu/shnas-validation-r205/qa5')
def main():
 OUT.joinpath('screens-image').mkdir(exist_ok=True)
 name='shnas-qa5-ui-'+uuid.uuid4().hex[:12]
 image_id=subprocess.check_output(['docker','image','inspect',IMAGE,'-f','{{.Id}}'],text=True).strip()
 receipt=json.loads((OUT/'image-receipt.json').read_text());assert receipt['image_id']==image_id
 with tempfile.TemporaryDirectory(prefix='shnas-qa5-browser-',dir=OUT) as tmp:
  data=Path(tmp)/'data';data.mkdir(mode=0o700)
  with socket.socket() as sock:sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
  args=['docker','run','--rm','--name',name,'--cpus','1','--memory','2g','--pids-limit','256','--cap-drop','ALL','--security-opt','no-new-privileges','--read-only','--tmpfs','/tmp:rw,nosuid,nodev,size=256m','--user',f'{os.getuid()}:{os.getgid()}','--publish',f'127.0.0.1:{port}:8000','--mount',f'type=bind,src={data},dst=/data']
  env={'NAS_ROOT':'/data','NAS_DB':'/data/.shnas.db','NAS_HOST':'0.0.0.0','NAS_PORT':'8000','NAS_USER':'qa-admin','NAS_PASSWORD':'r203-isolated-test-password','NAS_SECRET':'qa5-temporary-ui-only-not-production','NAS_TOTAL_QUOTA_BYTES':'0','NAS_HTTP_OFFLOAD_FILES':'0','NAS_DIRECT_DOWNLOAD':'1'}
  for key,value in env.items():args.extend(['-e',f'{key}={value}'])
  args+=['--entrypoint','/usr/local/bin/shnas',IMAGE,'server']
  with (OUT/'image-browser-server.log').open('w') as log:
   process=subprocess.Popen(args,stdout=log,stderr=log)
   try:
    for _ in range(200):
     if process.poll() is not None:raise RuntimeError('QA image server exited; see isolated log')
     try:
      with urllib.request.urlopen(f'http://127.0.0.1:{port}/api/health',timeout=1) as r:
       if r.status==200:break
     except OSError:time.sleep(.1)
    else:raise RuntimeError('QA server readiness timeout')
    homes=list((data/'homes').iterdir());assert len(homes)==1
    home=homes[0]
    for folder in ['작업 문서','사진','공유 준비']:(home/folder).mkdir()
    for file in ['프로젝트 계획.txt','회의 메모.md','읽어주세요.txt','긴 이름의 파일을 읽을 수 있는지 확인하는 화면 검증 2026.txt']:(home/file).write_text('shNAS 화면 확인을 위한 임시 예제입니다.\n',encoding='utf8')
    for i in range(8):(home/'작업 문서'/f'문서-{i+1:02}.txt').write_text('synthetic content '+str(i))
    with (OUT/'browser-image.log').open('w') as browser_log:
     result=subprocess.run(['node',str(ROOT/'scripts/r205_browser_qa5.js'),f'http://127.0.0.1:{port}',str(OUT/'screens-image'),'qa5-image'],stdout=browser_log,stderr=subprocess.STDOUT,timeout=200)
    report=json.loads((OUT/'screens-image/qa5-image-browser.json').read_text());report.update(image=IMAGE,image_id=image_id,unprivileged_uid=os.getuid(),production_changed=False)
    (OUT/'browser-image.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n')
    print(json.dumps({'passed':report['passed'],'total':len(report['checks']),'failed':[c['name'] for c in report['checks'] if not c['passed']],'image_id':image_id},indent=2))
    if result.returncode:raise RuntimeError('packaged browser checks failed')
   finally:
    subprocess.run(['docker','stop','--time','5',name],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,timeout=15)
    try:process.wait(timeout=10)
    except subprocess.TimeoutExpired:process.terminate();process.wait(timeout=5)
if __name__=='__main__':main()
