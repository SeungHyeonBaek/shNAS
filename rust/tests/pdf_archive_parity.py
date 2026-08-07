#!/usr/bin/env python3
import io, json, os, shutil, subprocess, sys, tempfile, threading, zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parent))
from parity import REPO, USERNAME, PASSWORD, assert_eq, cookies, create_fixture, env_for, free_port, request, rust_cmd, strip_dynamic, terminate, wait_health
RESULT=b'%PDF-1.4\nRUST-PY-PARITY\n%%EOF\n'
records=[];record_lock=threading.Lock()
def parse_multipart(raw,ctype):
    boundary=ctype.split('boundary=',1)[1].strip().strip('"').encode();out=[]
    for part in raw.split(b'--'+boundary)[1:-1]:
        part=part.strip(b'\r\n');head,_,body=part.partition(b'\r\n\r\n');body=body[:-2] if body.endswith(b'\r\n') else body
        headers=head.decode('utf-8','replace').split('\r\n');disp=next((h for h in headers if h.lower().startswith('content-disposition:')),'');name='';filename=None
        for token in disp.split(';')[1:]:
            k,_,v=token.strip().partition('=');v=v.strip('"')
            if k=='name':name=v
            elif k=='filename':filename=v
        out.append((name,filename,body))
    return out
class FakePdf(BaseHTTPRequestHandler):
    port=0
    def log_message(self,*args):pass
    def do_POST(self):
        n=int(self.headers.get('Content-Length','0'));raw=self.rfile.read(n);ctype=self.headers.get('Content-Type','');parts=parse_multipart(raw,ctype)
        with record_lock:records.append((self.path,parts))
        body=RESULT;self.send_response(200);self.send_header('Content-Type','application/pdf');self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)
def sem_record(rec):
    path,parts=rec;return path,[(name,filename,body) for name,filename,body in parts]
def zip_semantic(raw):
    with zipfile.ZipFile(io.BytesIO(raw)) as z:
        names=sorted(z.namelist());contents={n:z.read(n) for n in names if not n.endswith('/')};return names,contents
def main():
    pp=rp=None;rn=f'shnas-rust-pdf-{os.getpid()}';fake_port=free_port();FakePdf.port=fake_port;fake=ThreadingHTTPServer(('127.0.0.1',fake_port),FakePdf);threading.Thread(target=fake.serve_forever,daemon=True).start()
    with tempfile.TemporaryDirectory(prefix='shnas-rust-pdf-') as temp:
        base=Path(temp)/'base';base.mkdir();uid=create_fixture(base);home=base/'homes'/uid
        (home/'one.pdf').write_bytes(b'%PDF-one');(home/'two.pdf').write_bytes(b'%PDF-two')
        import sqlite3
        c=sqlite3.connect(base/'.shnas.db');c.execute('PRAGMA wal_checkpoint(TRUNCATE)');c.close()
        pyroot,rsroot=Path(temp)/'python',Path(temp)/'rust';shutil.copytree(base,pyroot,copy_function=shutil.copy2);shutil.copytree(base,rsroot,copy_function=shutil.copy2)
        pport,rport=free_port(),free_port();extra={'NAS_PDF_ENGINE_URL':f'http://127.0.0.1:{fake_port}'};penv=env_for(pyroot,pport);penv.update(extra)
        pp=subprocess.Popen([sys.executable,str(REPO/'server.py')],cwd=REPO,env=penv,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True);rp=subprocess.Popen(rust_cmd(rn,rsroot,rport,extra),cwd=REPO,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        try:
            wait_health(pport);wait_health(rport);pl=request(pport,'POST','/api/v2/login',{'username':USERNAME,'password':PASSWORD});rl=request(rport,'POST','/api/v2/login',{'username':USERNAME,'password':PASSWORD});ph={'Cookie':cookies(pl[2]),'X-CSRF-Token':pl[1]['csrf']};rh={'Cookie':cookies(rl[2]),'X-CSRF-Token':rl[1]['csrf']}
            # Archive streaming: compare logical ZIP tree and bytes.
            body={'v':1,'scope':'home','paths':['Folder','alpha.txt']};p=request(pport,'POST','/api/v2/files/archive',body,ph,raw=True);r=request(rport,'POST','/api/v2/files/archive',body,rh,raw=True);assert_eq('archive create status',p[0],r[0]);assert_eq('archive semantic',zip_semantic(p[1]),zip_semantic(r[1]))
            # Merge PDF: exact engine endpoint, form fields, filenames and input bytes.
            merge={'v':1,'scope':'home','paths':['one.pdf','two.pdf'],'operation':'merge','options':{'toc':True},'destination':'','name':'combined'}
            start=len(records);p=request(pport,'POST','/api/v2/files/pdf-tool',merge,ph);r=request(rport,'POST','/api/v2/files/pdf-tool',merge,rh);assert_eq('pdf merge status',p[0],r[0]);assert_eq('pdf merge dto',strip_dynamic(p[1]),strip_dynamic(r[1]));assert_eq('pdf merge bytes',(pyroot/'homes'/uid/'combined.pdf').read_bytes(),(rsroot/'homes'/uid/'combined.pdf').read_bytes());assert_eq('pdf merge expected',(pyroot/'homes'/uid/'combined.pdf').read_bytes(),RESULT)
            with record_lock: pair=records[start:start+2]
            assert_eq('pdf merge engine requests',len(pair),2);assert_eq('pdf merge multipart',sem_record(pair[0]),sem_record(pair[1]))
            # Rotate maps option to exact Stirling form field.
            rotate={'v':1,'scope':'home','paths':['one.pdf'],'operation':'rotate','options':{'angle':180},'destination':'','name':'rotated.pdf'}
            start=len(records);p=request(pport,'POST','/api/v2/files/pdf-tool',rotate,ph);r=request(rport,'POST','/api/v2/files/pdf-tool',rotate,rh);assert_eq('pdf rotate status',p[0],r[0]);assert_eq('pdf rotate dto',strip_dynamic(p[1]),strip_dynamic(r[1]));
            with record_lock:pair=records[start:start+2]
            assert_eq('pdf rotate multipart',sem_record(pair[0]),sem_record(pair[1]))
            # Repeated language fields are significant for OCR.
            ocr={'v':1,'scope':'home','paths':['one.pdf'],'operation':'ocr','options':{'languages':['eng','kor'],'deskew':True,'clean':False,'force':False},'destination':'','name':'ocr'}
            start=len(records);p=request(pport,'POST','/api/v2/files/pdf-tool',ocr,ph);r=request(rport,'POST','/api/v2/files/pdf-tool',ocr,rh);assert_eq('pdf ocr status',p[0],r[0]);
            with record_lock:pair=records[start:start+2]
            assert_eq('pdf ocr multipart',sem_record(pair[0]),sem_record(pair[1]))
            # Values inside the documented rotate range are valid, even when not quarter turns.
            valid=dict(rotate);valid['name']='angle13';valid['options']={'angle':13};start=len(records);p=request(pport,'POST','/api/v2/files/pdf-tool',valid,ph);r=request(rport,'POST','/api/v2/files/pdf-tool',valid,rh);assert_eq('pdf angle13 status',p[0],r[0]);assert_eq('pdf angle13 dto',strip_dynamic(p[1]),strip_dynamic(r[1]));
            with record_lock:pair=records[start:start+2]
            assert_eq('pdf angle13 multipart',sem_record(pair[0]),sem_record(pair[1]))
            # Out-of-range and boolean numeric options are rejected before contacting the engine.
            bad=dict(rotate);bad['name']='bad';bad['options']={'angle':999};before=len(records);p=request(pport,'POST','/api/v2/files/pdf-tool',bad,ph);r=request(rport,'POST','/api/v2/files/pdf-tool',bad,rh);assert_eq('pdf invalid option status',p[0],r[0]);assert_eq('pdf invalid option expected',p[0],422);assert_eq('pdf invalid option engine untouched',len(records),before)
            bad_bool=dict(rotate);bad_bool['name']='bad-bool';bad_bool['options']={'angle':True};before=len(records);p=request(pport,'POST','/api/v2/files/pdf-tool',bad_bool,ph);r=request(rport,'POST','/api/v2/files/pdf-tool',bad_bool,rh);assert_eq('pdf bool option status',p[0],r[0]);assert_eq('pdf bool option expected',p[0],422);assert_eq('pdf bool option engine untouched',len(records),before)
        finally:
            terminate(pp);terminate(rp);subprocess.run(['sudo','-n','docker','rm','-f',rn],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    fake.shutdown();fake.server_close();print('PARITY PDF ARCHIVE PASS')
if __name__=='__main__':main()
