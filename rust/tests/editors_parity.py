#!/usr/bin/env python3
import base64, hashlib, hmac, http.client, json, os, shutil, subprocess, sys, tempfile, threading, time, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parent))
from parity import REPO, SECRET, USERNAME, PASSWORD, assert_eq, cookies, create_fixture, env_for, free_port, request, request_binary, rust_cmd, strip_dynamic, terminate, wait_health
OFFICE_SECRET='office-parity-secret'
EDITED=b'edited from office\n'
PDFDATA=b'%PDF-1.4\nparity\n%%EOF\n'
CONVERTED=b'PNG-PARITY-DATA'

class FakeOffice(BaseHTTPRequestHandler):
    port=0
    def log_message(self,*args): pass
    def do_GET(self):
        if self.path.startswith('/edited'): body=EDITED;ct='application/octet-stream'
        elif self.path.startswith('/pdf'): body=PDFDATA;ct='application/pdf'
        elif self.path.startswith('/converted'): body=CONVERTED;ct='image/png'
        else: self.send_response(404);self.end_headers();return
        self.send_response(200);self.send_header('Content-Type',ct);self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)
    def do_POST(self):
        if not self.path.startswith('/converter'): self.send_response(404);self.end_headers();return
        n=int(self.headers.get('Content-Length','0'));raw=self.rfile.read(n);json.loads(raw or b'{}')
        body=json.dumps({'error':0,'endConvert':True,'fileUrl':f'http://127.0.0.1:{self.port}/converted'}).encode()
        self.send_response(200);self.send_header('Content-Type','application/json');self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)

def jwt(payload):
    enc=lambda obj: base64.urlsafe_b64encode(json.dumps(obj,sort_keys=True,separators=(',',':')).encode()).rstrip(b'=').decode()
    head=enc({'alg':'HS256','typ':'JWT'});body=enc(payload);sig=base64.urlsafe_b64encode(hmac.new(OFFICE_SECRET.encode(),f'{head}.{body}'.encode(),hashlib.sha256).digest()).rstrip(b'=').decode();return f'{head}.{body}.{sig}'

def path_only(url):
    p=urllib.parse.urlsplit(url);return p.path+('?' + p.query if p.query else '')

def stable_session(body):
    b=strip_dynamic(body)
    for k in ('grant','expires','content_url','save_url','save_as_url'): b.pop(k,None)
    return b

def main():
    pp=rp=None;rn=f'shnas-rust-edit-{os.getpid()}'
    fake_port=free_port();FakeOffice.port=fake_port;fake=ThreadingHTTPServer(('127.0.0.1',fake_port),FakeOffice);thread=threading.Thread(target=fake.serve_forever,daemon=True);thread.start()
    with tempfile.TemporaryDirectory(prefix='shnas-rust-edit-') as temp:
        base=Path(temp)/'base';base.mkdir();uid=create_fixture(base);home=base/'homes'/uid
        (home/'note.txt').write_text('original text\n',encoding='utf-8');(home/'sample.hwp').write_bytes(b'HWP-PARITY-ORIGINAL');(home/'office.txt').write_text('office original\n',encoding='utf-8')
        import sqlite3
        c=sqlite3.connect(base/'.shnas.db');c.execute('PRAGMA wal_checkpoint(TRUNCATE)');c.close()
        pyroot,rsroot=Path(temp)/'python',Path(temp)/'rust';shutil.copytree(base,pyroot,copy_function=shutil.copy2);shutil.copytree(base,rsroot,copy_function=shutil.copy2)
        pport,rport=free_port(),free_port();office_env={'NAS_OFFICE_PUBLIC_URL':f'http://127.0.0.1:{fake_port}/office-server','NAS_OFFICE_INTERNAL_URL':f'http://127.0.0.1:{fake_port}','NAS_OFFICE_CALLBACK_BASE':'http://web:8080','NAS_OFFICE_JWT_SECRET':OFFICE_SECRET}
        penv=env_for(pyroot,pport);penv.update(office_env)
        pp=subprocess.Popen([sys.executable,str(REPO/'server.py')],cwd=REPO,env=penv,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        rp=subprocess.Popen(rust_cmd(rn,rsroot,rport,office_env),cwd=REPO,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        try:
            wait_health(pport);wait_health(rport)
            pl=request(pport,'POST','/api/v2/login',{'username':USERNAME,'password':PASSWORD});rl=request(rport,'POST','/api/v2/login',{'username':USERNAME,'password':PASSWORD});ph={'Cookie':cookies(pl[2]),'X-CSRF-Token':pl[1]['csrf']};rh={'Cookie':cookies(rl[2]),'X-CSRF-Token':rl[1]['csrf']};pg={'Cookie':ph['Cookie']};rg={'Cookie':rh['Cookie']}
            # Text editor session/content/save/conflict/save-as.
            body={'v':1,'scope':'home','path':'note.txt'};p=request(pport,'POST','/api/v2/files/text-session',body,ph);r=request(rport,'POST','/api/v2/files/text-session',body,rh);assert_eq('text session status',p[0],r[0]);assert_eq('text session stable',stable_session(p[1]),stable_session(r[1]))
            pcontent=p[1]['content_url'];rcontent=r[1]['content_url'];psave=p[1]['save_url'];rsave=r[1]['save_url']
            p0=request(pport,'GET',pcontent,headers=pg,raw=True);r0=request(rport,'GET',rcontent,headers=rg,raw=True);assert_eq('text content status',p0[0],r0[0]);assert_eq('text content bytes',p0[1],r0[1])
            new=b'updated text parity\n';p1=request_binary(pport,'POST',psave,new,ph);r1=request_binary(rport,'POST',rsave,new,rh);assert_eq('text save status',p1[0],r1[0]);assert_eq('text save dto',strip_dynamic(p1[1]),strip_dynamic(r1[1]));assert_eq('text stored bytes',(pyroot/'homes'/uid/'note.txt').read_bytes(),(rsroot/'homes'/uid/'note.txt').read_bytes())
            p2=request(pport,'GET',pcontent,headers=pg,raw=True);r2=request(rport,'GET',rcontent,headers=rg,raw=True);assert_eq('text stale grant conflict',p2[0],r2[0]);assert_eq('text stale expected',p2[0],409)
            p=request(pport,'POST','/api/v2/files/text-session',body,ph);r=request(rport,'POST','/api/v2/files/text-session',body,rh);psa=p[1]['save_as_url']+'&'+urllib.parse.urlencode({'name':'copy.txt','directory':'','format':'txt'});rsa=r[1]['save_as_url']+'&'+urllib.parse.urlencode({'name':'copy.txt','directory':'','format':'txt'});copy=b'copy text parity\n';p3=request_binary(pport,'POST',psa,copy,ph);r3=request_binary(rport,'POST',rsa,copy,rh);assert_eq('text save-as status',p3[0],r3[0]);assert_eq('text save-as dto',strip_dynamic(p3[1]),strip_dynamic(r3[1]));assert_eq('text save-as bytes',(pyroot/'homes'/uid/'copy.txt').read_bytes(),(rsroot/'homes'/uid/'copy.txt').read_bytes())
            # HWP native save and save-as do not require external conversion.
            hb={'v':1,'scope':'home','path':'sample.hwp'};p=request(pport,'POST','/api/v2/files/hwp-session',hb,ph);r=request(rport,'POST','/api/v2/files/hwp-session',hb,rh);assert_eq('hwp session status',p[0],r[0]);assert_eq('hwp session stable',stable_session(p[1]),stable_session(r[1]));hnew=b'HWP-PARITY-UPDATED';p4=request_binary(pport,'POST',p[1]['save_url'],hnew,ph);r4=request_binary(rport,'POST',r[1]['save_url'],hnew,rh);assert_eq('hwp save status',p4[0],r4[0]);assert_eq('hwp stored bytes',(pyroot/'homes'/uid/'sample.hwp').read_bytes(),(rsroot/'homes'/uid/'sample.hwp').read_bytes())
            p=request(pport,'POST','/api/v2/files/hwp-session',hb,ph);r=request(rport,'POST','/api/v2/files/hwp-session',hb,rh);psa=p[1]['save_as_url']+'&'+urllib.parse.urlencode({'name':'native.hwpx','directory':'','format':'hwpx'});rsa=r[1]['save_as_url']+'&'+urllib.parse.urlencode({'name':'native.hwpx','directory':'','format':'hwpx'});native=b'HWPX-PARITY';p5=request_binary(pport,'POST',psa,native,ph);r5=request_binary(rport,'POST',rsa,native,rh);assert_eq('hwp save-as status',p5[0],r5[0]);assert_eq('hwp save-as bytes',(pyroot/'homes'/uid/'native.hwpx').read_bytes(),(rsroot/'homes'/uid/'native.hwpx').read_bytes())
            # OnlyOffice session and signed grant content.
            ob={'v':1,'scope':'home','path':'office.txt','mode':'edit','lang':'ko'};p=request(pport,'POST','/api/v2/files/office-session',ob,ph);r=request(rport,'POST','/api/v2/files/office-session',ob,rh);assert_eq('office session status',p[0],r[0]);assert_eq('office server',p[1]['server'],r[1]['server']);assert_eq('office key',p[1]['key'],r[1]['key']);assert_eq('office mode',p[1]['mode'],r[1]['mode']);assert_eq('office document type',p[1]['config']['documentType'],r[1]['config']['documentType']);assert_eq('office file type',p[1]['config']['document']['fileType'],r[1]['config']['document']['fileType'])
            purl=path_only(p[1]['config']['document']['url']);rurl=path_only(r[1]['config']['document']['url']);pc=request(pport,'GET',purl,raw=True);rc=request(rport,'GET',rurl,raw=True);assert_eq('office content status',pc[0],rc[0]);assert_eq('office content bytes',pc[1],rc[1])
            # Document-server callback with independent valid JWTs but each server's own grant URL.
            claim={'payload':{'status':2,'url':f'http://127.0.0.1:{fake_port}/edited'}};callback_body={'token':jwt(claim)};pcb=path_only(p[1]['config']['editorConfig']['callbackUrl']);rcb=path_only(r[1]['config']['editorConfig']['callbackUrl']);p6=request(pport,'POST',pcb,callback_body);r6=request(rport,'POST',rcb,callback_body);assert_eq('office callback status',p6[0],r6[0]);assert_eq('office callback dto',p6[1],r6[1]);assert_eq('office callback bytes',(pyroot/'homes'/uid/'office.txt').read_bytes(),(rsroot/'homes'/uid/'office.txt').read_bytes());assert_eq('office callback expected',(pyroot/'homes'/uid/'office.txt').read_bytes(),EDITED)
            # Save-as from document server result.
            p=request(pport,'POST','/api/v2/files/office-session',ob,ph);r=request(rport,'POST','/api/v2/files/office-session',ob,rh);save_body={'v':1,'source_url':f'http://127.0.0.1:{fake_port}/edited','name':'office-copy.docx','file_type':'docx','directory':''};p7=request(pport,'POST',p[1]['save_as_url'],save_body,ph);r7=request(rport,'POST',r[1]['save_as_url'],save_body,rh);assert_eq('office save-as status',p7[0],r7[0]);assert_eq('office save-as dto',strip_dynamic(p7[1]),strip_dynamic(r7[1]));assert_eq('office save-as bytes',(pyroot/'homes'/uid/'office-copy.docx').read_bytes(),(rsroot/'homes'/uid/'office-copy.docx').read_bytes())
            # Converter save: fake converter returns a deterministic image payload.
            conv_body={'v':1,'source_url':f'http://127.0.0.1:{fake_port}/pdf','source_type':'pdf','name':'converted.png','file_type':'png','directory':''};p8=request(pport,'POST',p[1]['convert_save_url'],conv_body,ph);r8=request(rport,'POST',r[1]['convert_save_url'],conv_body,rh);assert_eq('office convert status',p8[0],r8[0]);assert_eq('office convert dto',strip_dynamic(p8[1]),strip_dynamic(r8[1]));assert_eq('office convert bytes',(pyroot/'homes'/uid/'converted.png').read_bytes(),(rsroot/'homes'/uid/'converted.png').read_bytes());assert_eq('office convert expected',(pyroot/'homes'/uid/'converted.png').read_bytes(),CONVERTED)
        finally:
            terminate(pp);terminate(rp);subprocess.run(['sudo','-n','docker','rm','-f',rn],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    fake.shutdown();fake.server_close();print('PARITY EDITORS PASS')
if __name__=='__main__':main()
