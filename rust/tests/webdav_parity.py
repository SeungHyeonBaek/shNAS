#!/usr/bin/env python3
import base64, contextlib, fcntl, http.client, os, shutil, socket, struct, subprocess, sys, tempfile, time, xml.etree.ElementTree as ET
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parent))
from parity import REPO, SECRET, USERNAME, PASSWORD, create_fixture, env_for, free_port, terminate

def basic(): return 'Basic '+base64.b64encode(f'{USERNAME}:{PASSWORD}'.encode()).decode()
def headers(extra=None, auth=True, https=True):
    out={'Host':'nas.example'}
    if auth: out['Authorization']=basic()
    if https: out['X-Forwarded-Proto']='https'
    out.update(extra or {})
    return out

def req(port, method, path, body=b'', h=None):
    c=http.client.HTTPConnection('127.0.0.1',port,timeout=15)
    hh=dict(h or {})
    if body is not None and 'Content-Length' not in hh and 'Transfer-Encoding' not in hh: hh['Content-Length']=str(len(body))
    c.request(method,path,body,hh)
    r=c.getresponse(); data=r.read(); hs=r.getheaders(); st=r.status; c.close(); return st,data,hs

def hv(hs,name):
    name=name.lower()
    for k,v in hs:
        if k.lower()==name:return v
    return None

def wait(port):
    end=time.time()+20
    while time.time()<end:
        try:
            st,_,_=req(port,'OPTIONS','/dav/home/',b'',headers())
            if st in (200,401,403): return
        except OSError: pass
        time.sleep(.15)
    raise RuntimeError(f'webdav timeout {port}')

def eq(label,a,b):
    if a!=b: raise AssertionError(f'{label}\nPY={a!r}\nRS={b!r}')
    print('PASS',label)

def prop_semantic(body):
    ns={'D':'DAV:'};root=ET.fromstring(body);rows=[]
    for response in root.findall('D:response',ns):
        href=response.findtext('D:href','',ns);prop=response.find('D:propstat/D:prop',ns)
        length=prop.findtext('D:getcontentlength','',ns) if prop is not None else ''
        rt=prop.find('D:resourcetype/D:collection',ns) is not None if prop is not None else False
        rows.append((href,rt,length))
    return sorted(rows)

def put(port,path,payload,extra=None): return req(port,'PUT',path,payload,headers(extra))

def main():
    pp=rp=None; rn=f'shnas-rust-dav-{os.getpid()}'
    with tempfile.TemporaryDirectory(prefix='shnas-rust-dav-') as temp:
        base=Path(temp)/'base';base.mkdir();uid=create_fixture(base)
        # Add a file large enough to exercise COPY quota accounting and a clean DAV source.
        home=base/'homes'/uid;(home/'dav-source.bin').write_bytes(bytes((i*13+5)%256 for i in range(32768)))
        import sqlite3
        c=sqlite3.connect(base/'.shnas.db');c.execute("UPDATE feature_flags SET enabled=1 WHERE name='webdav'");c.commit();c.execute('PRAGMA wal_checkpoint(TRUNCATE)');c.close()
        pyroot,rsroot=Path(temp)/'python',Path(temp)/'rust';shutil.copytree(base,pyroot,copy_function=shutil.copy2);shutil.copytree(base,rsroot,copy_function=shutil.copy2)
        pport,rport=free_port(),free_port()
        penv=env_for(pyroot,0);penv.update({'NAS_FEATURE_WEBDAV':'1','NAS_DAV_HOST':'127.0.0.1','NAS_DAV_PORT':str(pport),'NAS_DAV_TRUSTED_PROXIES':'127.0.0.1/32'})
        pp=subprocess.Popen([sys.executable,str(REPO/'webdav.py')],cwd=REPO,env=penv,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        dev=REPO/'rust'/'target'/'debug'/'shnas'
        cmd=['sudo','-n','docker','run','--rm','--name',rn,'--network','host','--user',f'{os.getuid()}:{os.getgid()}','-v',f'{rsroot}:/data','-v',f'{dev}:/usr/local/bin/shnas:ro','-e','NAS_ROOT=/data','-e','NAS_DB=/data/.shnas.db','-e',f'NAS_SECRET={SECRET}','-e','NAS_DAV_HOST=127.0.0.1','-e',f'NAS_DAV_PORT={rport}','-e','NAS_DAV_TRUSTED_PROXIES=127.0.0.1/32','shnas-rust:test','shnas','webdav']
        rp=subprocess.Popen(cmd,cwd=REPO,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        try:
            wait(pport);wait(rport)
            p=req(pport,'OPTIONS','/dav/home/',b'',headers(auth=False));r=req(rport,'OPTIONS','/dav/home/',b'',headers(auth=False));eq('challenge status',p[0],r[0]);eq('challenge realm',hv(p[2],'www-authenticate'),hv(r[2],'www-authenticate'));eq('challenge dav',hv(p[2],'dav'),hv(r[2],'dav'))
            p=req(pport,'OPTIONS','/dav/home/',b'',headers(https=False));r=req(rport,'OPTIONS','/dav/home/',b'',headers(https=False));eq('untrusted tls status',p[0],r[0]);eq('untrusted tls expected',p[0],403)
            p=req(pport,'OPTIONS','/dav/home/',b'',headers());r=req(rport,'OPTIONS','/dav/home/',b'',headers());eq('options status',p[0],r[0]);eq('options allow',hv(p[2],'allow'),hv(r[2],'allow'))

            xml=b'<?xml version="1.0"?><D:propfind xmlns:D="DAV:"><D:allprop/></D:propfind>'
            p=req(pport,'PROPFIND','/dav/home/',xml,headers({'Depth':'1','Content-Type':'application/xml'}));r=req(rport,'PROPFIND','/dav/home/',xml,headers({'Depth':'1','Content-Type':'application/xml'}));eq('propfind status',p[0],r[0]);eq('propfind semantic',prop_semantic(p[1]),prop_semantic(r[1]))
            p=req(pport,'PROPFIND','/dav/home/',xml,headers({'Depth':'infinity'}));r=req(rport,'PROPFIND','/dav/home/',xml,headers({'Depth':'infinity'}));eq('propfind bad depth',p[0],r[0])
            p=req(pport,'PROPFIND','/dav/home/',b'<bad',headers({'Depth':'0'}));r=req(rport,'PROPFIND','/dav/home/',b'<bad',headers({'Depth':'0'}));eq('propfind bad xml',p[0],r[0])

            p=req(pport,'MKCOL','/dav/home/DavDir',b'',headers());r=req(rport,'MKCOL','/dav/home/DavDir',b'',headers());eq('mkcol status',p[0],r[0])
            payload=b'first dav payload\n'
            p=put(pport,'/dav/home/DavDir/file.txt',payload);r=put(rport,'/dav/home/DavDir/file.txt',payload);eq('put create status',p[0],r[0]);assert hv(p[2],'etag') and hv(r[2],'etag');print('PASS put create etag')
            eq('put create python bytes',(pyroot/'homes'/uid/'DavDir/file.txt').read_bytes(),payload);eq('put create rust bytes',(rsroot/'homes'/uid/'DavDir/file.txt').read_bytes(),payload)
            p=req(pport,'GET','/dav/home/DavDir/file.txt',b'',headers());r=req(rport,'GET','/dav/home/DavDir/file.txt',b'',headers());eq('get status',p[0],r[0]);eq('get bytes',p[1],r[1])
            p=req(pport,'HEAD','/dav/home/DavDir/file.txt',b'',headers());r=req(rport,'HEAD','/dav/home/DavDir/file.txt',b'',headers());eq('head status',p[0],r[0]);eq('head length',hv(p[2],'content-length'),hv(r[2],'content-length'))
            p=put(pport,'/dav/home/DavDir/file.txt',b'bad',{'If-Match':'"stale"'});r=put(rport,'/dav/home/DavDir/file.txt',b'bad',{'If-Match':'"stale"'});eq('stale etag status',p[0],r[0])
            petag=hv(req(pport,'HEAD','/dav/home/DavDir/file.txt',b'',headers())[2],'etag');retag=hv(req(rport,'HEAD','/dav/home/DavDir/file.txt',b'',headers())[2],'etag')
            newer=b'second dav payload\n';p=put(pport,'/dav/home/DavDir/file.txt',newer,{'If-Match':petag});r=put(rport,'/dav/home/DavDir/file.txt',newer,{'If-Match':retag});eq('put replace status',p[0],r[0]);eq('put replace bytes',(pyroot/'homes'/uid/'DavDir/file.txt').read_bytes(),(rsroot/'homes'/uid/'DavDir/file.txt').read_bytes())

            # Null-resource LOCK, locked write refusal, token-authorized write, UNLOCK.
            lock_body=b'<?xml version="1.0"?><D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockinfo>'
            p=req(pport,'LOCK','/dav/home/DavDir/locked.txt',lock_body,headers({'Content-Type':'application/xml'}));r=req(rport,'LOCK','/dav/home/DavDir/locked.txt',lock_body,headers({'Content-Type':'application/xml'}));eq('lock create status',p[0],r[0]);pt=hv(p[2],'lock-token');rt=hv(r[2],'lock-token');assert pt and rt;print('PASS lock tokens')
            p=put(pport,'/dav/home/DavDir/locked.txt',b'locked');r=put(rport,'/dav/home/DavDir/locked.txt',b'locked');eq('locked write status',p[0],r[0]);eq('locked write expected',p[0],423)
            p=put(pport,'/dav/home/DavDir/locked.txt',b'allowed',{'If':f'({pt})'});r=put(rport,'/dav/home/DavDir/locked.txt',b'allowed',{'If':f'({rt})'});eq('token write status',p[0],r[0])
            p=req(pport,'UNLOCK','/dav/home/DavDir/locked.txt',b'',headers({'Lock-Token':pt}));r=req(rport,'UNLOCK','/dav/home/DavDir/locked.txt',b'',headers({'Lock-Token':rt}));eq('unlock status',p[0],r[0])

            # COPY then MOVE with same-authority destination.
            dest='http://nas.example/dav/home/DavDir/copy.txt';p=req(pport,'COPY','/dav/home/DavDir/file.txt',b'',headers({'Destination':dest,'Depth':'infinity'}));r=req(rport,'COPY','/dav/home/DavDir/file.txt',b'',headers({'Destination':dest,'Depth':'infinity'}));eq('copy status',p[0],r[0]);eq('copy bytes',(pyroot/'homes'/uid/'DavDir/copy.txt').read_bytes(),(rsroot/'homes'/uid/'DavDir/copy.txt').read_bytes())
            dest='http://nas.example/dav/home/DavDir/moved.txt';p=req(pport,'MOVE','/dav/home/DavDir/copy.txt',b'',headers({'Destination':dest,'Depth':'infinity'}));r=req(rport,'MOVE','/dav/home/DavDir/copy.txt',b'',headers({'Destination':dest,'Depth':'infinity'}));eq('move status',p[0],r[0]);eq('move bytes',(pyroot/'homes'/uid/'DavDir/moved.txt').read_bytes(),(rsroot/'homes'/uid/'DavDir/moved.txt').read_bytes())
            p=req(pport,'COPY','/dav/home/DavDir/file.txt',b'',headers({'Destination':'http://evil.example/dav/home/evil.txt','Depth':'infinity'}));r=req(rport,'COPY','/dav/home/DavDir/file.txt',b'',headers({'Destination':'http://evil.example/dav/home/evil.txt','Depth':'infinity'}));eq('cross authority status',p[0],r[0])
            p=req(pport,'GET','/dav/home/.uploads/secret',b'',headers());r=req(rport,'GET','/dav/home/.uploads/secret',b'',headers());eq('private component status',p[0],r[0])
            p=req(pport,'GET','/dav/home/%2e%2e/shared/shared.txt',b'',headers());r=req(rport,'GET','/dav/home/%2e%2e/shared/shared.txt',b'',headers());eq('traversal status',p[0],r[0])

            # Transfer-Encoding must be rejected; send header with empty body so client library doesn't frame chunks.
            p=req(pport,'PUT','/dav/home/DavDir/chunked.txt',b'',headers({'Transfer-Encoding':'chunked'}));r=req(rport,'PUT','/dav/home/DavDir/chunked.txt',b'',headers({'Transfer-Encoding':'chunked'}));eq('chunked rejected status',p[0],r[0])
            # A foreign OFD write lock (the shape Samba exposes) must block PUT on both servers.
            def locked_put(port, target):
                fd=os.open(target,os.O_RDWR); layout=struct.pack('hhqqi',fcntl.F_WRLCK,os.SEEK_SET,0,0,0); fcntl.fcntl(fd,getattr(fcntl,'F_OFD_SETLK',37),layout)
                try:return put(port,'/dav/home/DavDir/file.txt',b'smb blocked')
                finally:
                    with contextlib.suppress(OSError):fcntl.fcntl(fd,getattr(fcntl,'F_OFD_SETLK',37),struct.pack('hhqqi',fcntl.F_UNLCK,os.SEEK_SET,0,0,0))
                    os.close(fd)
            p=locked_put(pport,pyroot/'homes'/uid/'DavDir/file.txt');r=locked_put(rport,rsroot/'homes'/uid/'DavDir/file.txt');eq('foreign ofd lock status',p[0],r[0]);eq('foreign ofd lock expected',p[0],423)
            p=req(pport,'DELETE','/dav/home/DavDir/moved.txt',b'',headers());r=req(rport,'DELETE','/dav/home/DavDir/moved.txt',b'',headers());eq('delete file status',p[0],r[0])
            p=req(pport,'DELETE','/dav/home/DavDir',b'',headers());r=req(rport,'DELETE','/dav/home/DavDir',b'',headers());eq('delete collection status',p[0],r[0])
        finally:
            terminate(pp);terminate(rp);subprocess.run(['sudo','-n','docker','rm','-f',rn],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    print('PARITY WEBDAV PASS')
if __name__=='__main__':main()
