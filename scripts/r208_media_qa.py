#!/usr/bin/env python3
"""Disposable loopback browser regression: never mounts production NAS data."""
from pathlib import Path
import json,os,socket,struct,subprocess,sys,tempfile,time,urllib.request,uuid,zlib
ROOT=Path('/home/ubuntu/my/shNAS')
OUT=Path('/home/ubuntu/shnas-validation-r208');OUT.mkdir(exist_ok=True)
BASE='shnas-rust:all-features-20261003-r207-upload-security'
CANDIDATE='shnas-rust:all-features-20261009-r208-media-viewer'
def png(path,w,h):
 def chunk(tag,data):return struct.pack('!I',len(data))+tag+data+struct.pack('!I',zlib.crc32(tag+data)&0xffffffff)
 rows=[]
 for y in range(h):
  row=bytes(v for x in range(w) for v in ((x//80*31)%256,(y//80*37)%256,120 if (x//80+y//80)%2 else 220))
  rows.append(b'\0'+row)
 path.write_bytes(b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('!IIBBBBB',w,h,8,2,0,0,0))+chunk(b'IDAT',zlib.compress(b''.join(rows)))+chunk(b'IEND',b''))
def run(label):
 assert label in ['baseline','after','packaged']
 name='shnas-r208-qa-'+uuid.uuid4().hex[:10]
 image=CANDIDATE if label=='packaged' else BASE
 screens=OUT/label;screens.mkdir(exist_ok=True)
 with tempfile.TemporaryDirectory(prefix='r208-disposable-',dir=OUT) as tmp:
  data=Path(tmp)/'data';data.mkdir(mode=0o700)
  with socket.socket() as sock:sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
  args=['docker','run','--rm','--name',name,'--cpus','1','--memory','2g','--pids-limit','256','--cap-drop','ALL','--security-opt','no-new-privileges','--read-only','--tmpfs','/tmp:rw,nosuid,nodev,size=256m','--user',f'{os.getuid()}:{os.getgid()}','--publish',f'127.0.0.1:{port}:8000','--mount',f'type=bind,src={data},dst=/data']
  if label=='after':args+=['--mount',f'type=bind,src={ROOT}/web,dst=/app/web,readonly']
  env={'NAS_ROOT':'/data','NAS_DB':'/data/.shnas.db','NAS_HOST':'0.0.0.0','NAS_PORT':'8000','NAS_USER':'qa-admin','NAS_PASSWORD':'r203-isolated-test-password','NAS_SECRET':'r208-disposable-fixture-only-not-production','NAS_TOTAL_QUOTA_BYTES':'0','NAS_HTTP_OFFLOAD_FILES':'0','NAS_DIRECT_DOWNLOAD':'1'}
  for k,v in env.items():args+=['-e',k+'='+v]
  args+=['--entrypoint','/usr/local/bin/shnas',image,'server']
  with (screens/'server.log').open('w') as serverlog:
   process=subprocess.Popen(args,stdout=serverlog,stderr=serverlog)
   try:
    for _ in range(200):
     if process.poll() is not None:raise RuntimeError('fixture exited; inspect server.log')
     try:
      with urllib.request.urlopen(f'http://127.0.0.1:{port}/api/health',timeout=1) as r:
       if r.status==200:break
     except OSError:time.sleep(.1)
    else:raise RuntimeError('fixture readiness timeout')
    homes=list((data/'homes').iterdir());assert len(homes)==1;home=homes[0]
    png(home/'r208-landscape.png',1600,1000);png(home/'r208-portrait.png',700,1400);png(home/'r208-small.png',64,64)
    subprocess.run(['ffmpeg','-hide_banner','-loglevel','error','-f','lavfi','-i','testsrc2=size=320x180:rate=12','-t','24','-c:v','libvpx','-b:v','180k','-threads','1','-an',str(home/'r208-video.webm')],check=True,timeout=30)
    with (screens/'browser.log').open('w') as log:
     result=subprocess.run(['node',str(ROOT/'scripts/r208_media_browser.js'),f'http://127.0.0.1:{port}',str(screens),label],stdout=log,stderr=subprocess.STDOUT,timeout=150)
    report=json.loads((screens/(label+'-browser.json')).read_text())
    print(json.dumps({'label':label,'passed':report['passed'],'count':len(report['checks']),'failures':[c for c in report['checks'] if not c['passed']],'errors':report['errors']},ensure_ascii=False),flush=True)
    if result.returncode:raise RuntimeError('browser checks failed: '+label)
   finally:
    subprocess.run(['docker','stop','--time','3',name],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,timeout=15)
    try:process.wait(timeout=6)
    except subprocess.TimeoutExpired:process.terminate();process.wait(timeout=3)
if __name__=='__main__':
 for label in sys.argv[1:] or ['baseline','after']:run(label)

