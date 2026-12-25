#!/usr/bin/env python3
"""HTTP regression against a disposable shNAS process, never an existing server.
Usage: python3 scripts/r203_http_regression.py --binary /path/to/shnas --web web
"""
import argparse
import contextlib
import hashlib
import base64
import http.cookiejar
import json
import os
from pathlib import Path
import signal
import socket
import sqlite3
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

PASSWORD='r203-isolated-test-password'
SECRET='r203-isolated-fixture-secret-material-never-production'

def verifier():
    salt=b'r203fixture-salt'
    digest=hashlib.pbkdf2_hmac('sha256',PASSWORD.encode(),salt,310000)
    return 'pbkdf2_sha256$310000$'+base64.b64encode(salt).decode()+'$'+base64.b64encode(digest).decode()

class Client:
    def __init__(self,base):
        self.base=base;self.csrf='';self.opener=urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
    def request(self,method,path,payload=None,data=None,headers=None):
        hdr=dict(headers or {})
        if payload is not None:data=json.dumps(payload).encode();hdr['Content-Type']='application/json'
        if self.csrf:hdr['X-CSRF-Token']=self.csrf
        req=urllib.request.Request(self.base+path,data=data,method=method,headers=hdr)
        try:response=self.opener.open(req,timeout=20)
        except urllib.error.HTTPError as error:response=error
        raw=response.read(2*1024**2)
        try:body=json.loads(raw)
        except ValueError:body=None
        return response.status,body
    def login(self,username):
        status,body=self.request('POST','/api/v2/login',{'username':username,'password':PASSWORD})
        assert status==200,(status,body)
        self.csrf=body['csrf']

def environment(root,web,port,extra=None):
    env={k:v for k,v in os.environ.items() if not k.startswith(('NAS_','COMPOSE_'))}
    env.update(NAS_ROOT=str(root),NAS_DB=str(root/'.shnas.db'),NAS_STATIC=str(web),NAS_HOST='127.0.0.1',NAS_PORT=str(port),NAS_SECRET=SECRET,NAS_BOOTSTRAP_TOKEN='r203-fixture-bootstrap-only',NAS_TOTAL_QUOTA_BYTES='0')
    env.update(extra or {})
    return env

@contextlib.contextmanager
def server(binary,root,web,port,extra=None):
    env=environment(root,web,port,extra)
    with tempfile.TemporaryFile() as log:
        process=subprocess.Popen([str(binary),'server'],env=env,stdout=log,stderr=log,start_new_session=True)
        try:
            client=Client(f'http://127.0.0.1:{port}')
            for _ in range(200):
                if process.poll() is not None:raise RuntimeError('isolated-server-exited')
                try:
                    if client.request('GET','/api/health')[0]==200:break
                except (OSError,urllib.error.URLError):pass
                time.sleep(.1)
            else:raise RuntimeError('isolated-server-start-timeout')
            yield client
        finally:
            if process.poll() is None:
                os.killpg(process.pid,signal.SIGTERM)
                try:process.wait(timeout=5)
                except subprocess.TimeoutExpired:os.killpg(process.pid,signal.SIGKILL);process.wait()

def main():
    parser=argparse.ArgumentParser();parser.add_argument('--binary',required=True,type=Path);parser.add_argument('--web',required=True,type=Path);args=parser.parse_args()
    binary=args.binary.resolve();web=args.web.resolve();checks=[];runtime=json.loads(subprocess.check_output([str(binary),'version-info']))
    with socket.socket() as listener:listener.bind(('127.0.0.1',0));port=listener.getsockname()[1]
    with tempfile.TemporaryDirectory(prefix='shnas-r203-http-') as tmp:
        root=Path(tmp)/'data';root.mkdir()
        with server(binary,root,web,port):pass
        conn=sqlite3.connect(root/'.shnas.db')
        for ident,name,role,guest in [('test-admin','test-admin','admin',0),('test-user','test-user','user',0),('test-guest','guest','user',1)]:
            conn.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,?,?,100,'active',?, ?,0)",(ident,name,role,verifier(),int(time.time()),guest))
            (root/'homes'/ident).mkdir(parents=True,exist_ok=True)
        conn.execute("INSERT INTO settings(name,value) VALUES('guest_access','1') ON CONFLICT(name) DO UPDATE SET value='1'")
        (root/'shared').mkdir(exist_ok=True);(root/'shared/guest.txt').write_text('fixture')
        import hmac
        pin=hmac.new(SECRET.encode(),b'shNAS/guest-file-password/v1\0' + b'9237',hashlib.sha256).hexdigest()
        conn.execute("INSERT INTO guest_file_credentials(path,owner_id,verifier,created) VALUES('guest.txt','test-guest',?,?)",(pin,int(time.time())))
        conn.commit();conn.close()
        with server(binary,root,web,port) as anonymous:
            assert anonymous.request('GET','/api/v2/admin/readiness')[0]==401;checks.append('anonymous-readiness-denied')
            status,health=anonymous.request('GET','/api/health');assert status==200 and health['version']==runtime['version'];checks.append('runtime-version-consistent')
            user=Client(anonymous.base);user.login('test-user')
            assert user.request('GET','/api/v2/admin/readiness')[0]==403;checks.append('user-readiness-denied')
            admin=Client(anonymous.base);admin.login('test-admin')
            status,ready=admin.request('GET','/api/v2/admin/readiness');assert status==200 and ready['runtime']['schema']==runtime['schema'];checks.append('admin-readiness-available')
            for name,size,expected in [('a',50,201),('b',40,201),('c',20,507)]:
                status,body=user.request('PUT',f'/api/v2/files/upload?scope=home&path=&name={name}',data=b'x'*size)
                assert status==expected,(name,status,body)
            assert sum(p.stat().st_size for p in (root/'homes/test-user').iterdir() if p.is_file() and not p.name.startswith('.'))==90
            checks.append('http-quota-admission-does-not-overshoot')
            csrf=user.csrf;user.csrf=''
            status,_=user.request('PUT','/api/v2/files/upload?scope=home&path=&name=no-csrf',data=b'x')
            assert status==403;user.csrf=csrf;checks.append('csrf-enforced')
            visitor=Client(anonymous.base);status,body=visitor.request('POST','/api/v2/guest',{});assert status==200;visitor.csrf=body['csrf']
            for _ in range(5):
                status,_=visitor.request('POST','/api/v2/files/guest-edit',{'v':1,'scope':'shared','path':'guest.txt'},headers={'X-Shnas-Guest-File-Password':'0000'})
                assert status==403,status
            status,_=visitor.request('POST','/api/v2/files/guest-edit',{'v':1,'scope':'shared','path':'guest.txt'},headers={'X-Shnas-Guest-File-Password':'0000'})
            assert status==429,status;checks.append('http-guest-pin-throttled')
            assert (root/'shared/guest.txt').read_text()=='fixture';checks.append('denied-requests-preserve-file')
    print(json.dumps({'passed':True,'checks':checks,'count':len(checks)},ensure_ascii=False,indent=2))
if __name__=='__main__':main()
