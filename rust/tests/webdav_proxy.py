#!/usr/bin/env python3
import base64,http.client,os,subprocess,tempfile,time
from pathlib import Path
from parity import REPO,USERNAME,PASSWORD,create_fixture,free_port,wait_health,terminate

def eq(label,a,b):
    if a!=b: raise AssertionError(f'{label}: {a!r} != {b!r}')
    print('PASS',label)

def basic(): return 'Basic '+base64.b64encode(f'{USERNAME}:{PASSWORD}'.encode()).decode()
def req(port,method,path,payload=b'',extra=None,auth=True):
    c=http.client.HTTPConnection('127.0.0.1',port,timeout=20)
    h={'Host':'nas.example','Content-Length':str(len(payload)),'User-Agent':'shnas-proxy-parity'}
    if auth:h['Authorization']=basic()
    h.update(extra or {})
    c.request(method,path,payload,h);r=c.getresponse();body=r.read();hs={k.lower():v for k,v in r.getheaders()};st=r.status;c.close();return st,body,hs

def main():
    with tempfile.TemporaryDirectory(prefix='shnas-dav-proxy-') as temp:
        root=Path(temp);create_fixture(root);backend=free_port();front_port=free_port();bn=f'shnas-dav-back-{os.getpid()}';fn=f'shnas-dav-front-{os.getpid()}'
        dev=REPO/'rust'/'target'/'debug'/'shnas'
        common=['sudo','-n','docker','run','--rm','--network','host','--user',f'{os.getuid()}:{os.getgid()}','-v',f'{root}:/data','-e','NAS_ROOT=/data','-e','NAS_DB=/data/.shnas.db','-e','NAS_SECRET=proxy-parity-secret']
        image=os.environ.get('SHNAS_RUST_IMAGE','shnas-rust:test')
        if dev.is_file() and 'SHNAS_RUST_IMAGE' not in os.environ: common += ['-v',f'{dev}:/usr/local/bin/shnas:ro']
        back=subprocess.Popen(common+['--name',bn,'-e','NAS_DAV_HOST=127.0.0.1','-e',f'NAS_DAV_PORT={backend}','-e','NAS_DAV_TRUSTED_PROXIES=127.0.0.1/32',image,'shnas','webdav'],stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        front_proc=subprocess.Popen(common+['--name',fn,'-e','NAS_HOST=127.0.0.1','-e',f'NAS_PORT={front_port}','-e',f'NAS_DAV_PROXY_URL=http://127.0.0.1:{backend}',image,'shnas','server'],stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        try:
            wait_health(front_port)
            end=time.time()+15
            while time.time()<end:
                try:
                    if req(front_port,'OPTIONS','/dav/home/',auth=False)[0]==401:break
                except OSError:pass
                time.sleep(.1)
            else: raise RuntimeError('dav backend timeout')
            st,_,h=req(front_port,'OPTIONS','/dav/home/',auth=False);eq('proxy challenge',st,401);eq('proxy DAV',h.get('dav'),'1,2');assert 'Basic realm=' in h.get('www-authenticate','');print('PASS proxy challenge header')
            st,_,_=req(front_port,'MKCOL','/dav/home/ProxyDir');eq('proxy mkcol',st,201)
            payload=b'proxy-dav-body-'+bytes(range(64))
            st,_,h=req(front_port,'PUT','/dav/home/ProxyDir/file.bin',payload,{'Content-Type':'application/octet-stream'});eq('proxy put',st,201);assert h.get('etag');print('PASS proxy etag')
            st,body,_=req(front_port,'GET','/dav/home/ProxyDir/file.bin');eq('proxy get',st,200);eq('proxy body',body,payload)
            st,body,h=req(front_port,'GET','/dav/home/ProxyDir/file.bin',extra={'Range':'bytes=5-20'});eq('proxy range passthrough status',st,200);eq('proxy range passthrough body',body,payload);eq('proxy range passthrough header',h.get('content-range'),None)
            st,_,_=req(front_port,'PUT','/dav/home/ProxyDir/chunked.bin',b'',{'Transfer-Encoding':'chunked'});eq('proxy chunked reject',st,400)
            st,_,_=req(front_port,'DELETE','/dav/home/ProxyDir/file.bin');eq('proxy delete file',st,204)
            st,_,_=req(front_port,'DELETE','/dav/home/ProxyDir');eq('proxy delete dir',st,204)
        finally:
            terminate(front_proc);terminate(back);subprocess.run(['sudo','-n','docker','rm','-f',fn,bn],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    print('WEBDAV PROXY PASS')
if __name__=='__main__':main()
