#!/usr/bin/env python3
"""Run app-center UI inside the verified candidate with synthetic data only."""
from pathlib import Path
import argparse,hashlib,json,os,socket,subprocess,tempfile,time,urllib.request,uuid

def main():
    p=argparse.ArgumentParser();p.add_argument('--output',type=Path,required=True);a=p.parse_args();a.output.mkdir(parents=True,exist_ok=True)
    repo=Path(__file__).resolve().parents[1];receipt=json.loads((a.output.parent/'image-receipt.json').read_text());image=receipt['image_id']
    name='shnas-qa10-app-ui-'+uuid.uuid4().hex[:10]
    with tempfile.TemporaryDirectory(prefix='image-fixture-',dir=a.output) as temp:
        root=Path(temp)/'data';root.mkdir()
        with socket.socket() as sock:sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
        args=['docker','run','--rm','-d','--name',name,'--read-only','--tmpfs','/tmp:rw,nosuid,nodev,size=128m','--cpus','2','--memory','1g','--pids-limit','256','--cap-drop','ALL','--security-opt','no-new-privileges','--user',f'{os.getuid()}:{os.getgid()}','--mount',f'type=bind,src={root.resolve()},dst=/data','-p',f'127.0.0.1:{port}:8000']
        env={'NAS_ROOT':'/data','NAS_DB':'/data/.shnas.db','NAS_HOST':'0.0.0.0','NAS_PORT':'8000','NAS_USER':'qa-admin','NAS_PASSWORD':'r203-isolated-test-password','NAS_SECRET':'qa10-disposable-image-fixture-only','NAS_TOTAL_QUOTA_BYTES':'0','NAS_HTTP_OFFLOAD_FILES':'0','NAS_DIRECT_DOWNLOAD':'1'}
        for k,v in env.items():args.extend(['-e',k+'='+v])
        args.extend([image,'shnas','server']);started=False
        try:
            subprocess.run(args,check=True,capture_output=True,text=True,timeout=30);started=True
            for _ in range(200):
                try:
                    with urllib.request.urlopen(f'http://127.0.0.1:{port}/api/health',timeout=1) as res:
                        if res.status==200:break
                except OSError:time.sleep(.1)
            else:raise RuntimeError('test image startup failed')
            homes=list((root/'homes').iterdir());assert len(homes)==1;home=homes[0]
            for folder in ['작업 문서','사진','공유 준비']:(home/folder).mkdir()
            for file in ['프로젝트 계획.txt','회의 메모.md','읽어주세요.txt']:(home/file).write_text('synthetic browser content',encoding='utf8')
            binary_hash=subprocess.check_output(['docker','exec',name,'sha256sum','/usr/local/bin/shnas'],text=True).split()[0];assert binary_hash==receipt['binary_sha256']
            test_env=dict(os.environ,QA10_APP_HASH=hashlib.sha256((repo/'web/app.js').read_bytes()).hexdigest())
            result=subprocess.run(['node',str(repo/'scripts/r205_apps_browser.js'),f'http://127.0.0.1:{port}',str(a.output.resolve()),'qa10-image'],env=test_env,capture_output=True,text=True,timeout=220)
            (a.output/'browser-run.log').write_text(result.stdout+result.stderr)
            if result.returncode:raise RuntimeError('candidate image browser test failed')
            report=json.loads((a.output/'qa10-image-browser.json').read_text());assert report['passed']
            print(json.dumps({'passed':True,'image_id':image,'binary_sha256':binary_hash,'total':len(report['checks']),'synthetic_data':True},indent=2))
        finally:
            if started:
                logs=subprocess.run(['docker','logs',name],capture_output=True,text=True,timeout=15);(a.output/'server.log').write_text(logs.stdout+logs.stderr)
                subprocess.run(['docker','stop','-t','5',name],capture_output=True,text=True,timeout=15,check=True)
if __name__=='__main__':main()
