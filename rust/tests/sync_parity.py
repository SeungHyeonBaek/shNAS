#!/usr/bin/env python3
import base64
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, unquote, urlsplit

REPO=Path(__file__).resolve().parents[2]
RUST_BIN=Path(os.environ.get('SHNAS_RUST_BIN', REPO/'rust'/'target'/'debug'/'shnas'))
USER='sync-parity'
PASSWORD='sync-parity-password'
BASIC='Basic '+base64.b64encode(f'{USER}:{PASSWORD}'.encode()).decode()
STAMP_RE=re.compile(r'\.conflict-\d{8}-\d{6}(?:-\d+)?')


def eq(label,a,b):
    if a!=b:
        raise AssertionError(f'{label}\nLEFT={a!r}\nRIGHT={b!r}')
    print('PASS',label)


class State:
    def __init__(self, files):
        self.lock=threading.Lock(); self.files={}; self.dirs={''}; self.counter=100
        for name,data in sorted(files.items()): self.set_file(name,data)
    def _parents(self,name):
        parts=name.split('/')[:-1]; cur=[]
        for part in parts:
            cur.append(part); self.dirs.add('/'.join(cur))
    def set_file(self,name,data):
        with self.lock:
            self.counter+=1; self.files[name]=(bytes(data),self.counter); self._parents(name)
    def delete_file(self,name):
        with self.lock: self.files.pop(name,None)
    def add_dir(self,name):
        with self.lock:
            parent=name.rsplit('/',1)[0] if '/' in name else ''
            if parent not in self.dirs: return 409
            if name in self.dirs: return 405
            self.dirs.add(name); return 201
    def listing(self,folder):
        with self.lock:
            if folder not in self.dirs: return None
            prefix=folder+'/' if folder else ''
            items={}
            for full,(data,modified) in self.files.items():
                if not full.startswith(prefix): continue
                tail=full[len(prefix):]
                if not tail: continue
                head,sep,_=tail.partition('/')
                if sep:
                    items.setdefault(head,{'name':head,'directory':True,'size':0,'modified':0})
                else:
                    items[head]={'name':head,'directory':False,'size':len(data),'modified':modified}
            for directory in self.dirs:
                if not directory.startswith(prefix) or directory==folder: continue
                tail=directory[len(prefix):]
                if tail and '/' not in tail:
                    items.setdefault(tail,{'name':tail,'directory':True,'size':0,'modified':0})
            return [items[k] for k in sorted(items)]
    def get_file(self,name):
        with self.lock: return self.files.get(name)
    def semantic(self):
        with self.lock: return {k:(v[0],v[1]) for k,v in sorted(self.files.items())}


def handler_for(state):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self,*args): pass
        def send_bytes(self,status,body=b'',ctype='application/json',headers=None):
            self.send_response(status); self.send_header('Content-Type',ctype); self.send_header('Content-Length',str(len(body))); self.send_header('Connection','close')
            for k,v in (headers or {}).items(): self.send_header(k,v)
            self.end_headers()
            if body: self.wfile.write(body)
        def send_json(self,status,value,headers=None): self.send_bytes(status,json.dumps(value,separators=(',',':')).encode(),'application/json',headers)
        def auth_api(self):
            if self.headers.get('Cookie','').find('sid=sync-parity')<0:
                self.send_json(401,{'error':{'code':'auth-required','message':'auth-required'}}); return False
            return True
        def dav_name(self):
            path=unquote(urlsplit(self.path).path)
            prefix='/dav/home'
            if path==prefix or path==prefix+'/': return ''
            if not path.startswith(prefix+'/'): return None
            return path[len(prefix)+1:].strip('/')
        def dav_auth(self):
            if self.headers.get('Authorization')!=BASIC:
                self.send_bytes(401,b'unauthorized','text/plain'); return False
            return True
        def do_POST(self):
            if urlsplit(self.path).path!='/api/v2/login': return self.send_json(404,{'error':{'code':'not-found'}})
            length=int(self.headers.get('Content-Length','0')); body=json.loads(self.rfile.read(length) or b'{}')
            if body.get('username')!=USER or body.get('password')!=PASSWORD:
                return self.send_json(401,{'error':{'code':'invalid-credentials','message':'invalid-credentials'}})
            self.send_json(200,{'csrf':'csrf-sync-parity'}, {'Set-Cookie':'sid=sync-parity; Path=/; HttpOnly'})
        def do_GET(self):
            parsed=urlsplit(self.path)
            if parsed.path=='/api/v2/files/list':
                if not self.auth_api(): return
                q=parse_qs(parsed.query); folder=q.get('path',[''])[0]
                items=state.listing(folder)
                if items is None: return self.send_json(404,{'error':{'code':'not-found','message':'not-found'}})
                return self.send_json(200,{'items':items})
            if parsed.path=='/api/v2/files/download':
                if not self.auth_api(): return
                q=parse_qs(parsed.query); name=q.get('path',[''])[0]; row=state.get_file(name)
                if row is None: return self.send_json(404,{'error':{'code':'not-found','message':'not-found'}})
                return self.send_bytes(200,row[0],'application/octet-stream')
            self.send_json(404,{'error':{'code':'not-found'}})
        def do_MKCOL(self):
            if not self.dav_auth(): return
            name=self.dav_name()
            if name is None: return self.send_bytes(404,b'not found','text/plain')
            status=state.add_dir(name); self.send_bytes(status,b'' if status<400 else b'exists','text/plain')
        def do_PUT(self):
            if not self.dav_auth(): return
            name=self.dav_name()
            if name is None: return self.send_bytes(404,b'not found','text/plain')
            length=int(self.headers.get('Content-Length','0')); data=self.rfile.read(length)
            parent=name.rsplit('/',1)[0] if '/' in name else ''
            if parent not in state.dirs: return self.send_bytes(409,b'parent missing','text/plain')
            state.set_file(name,data); self.send_bytes(204,b'','text/plain')
        def do_DELETE(self):
            if not self.dav_auth(): return
            name=self.dav_name()
            if name is None or state.get_file(name) is None: return self.send_bytes(404,b'not found','text/plain')
            state.delete_file(name); self.send_bytes(204,b'','text/plain')
    return Handler


def start_server(state):
    server=ThreadingHTTPServer(('127.0.0.1',0),handler_for(state)); threading.Thread(target=server.serve_forever,daemon=True).start(); return server


def run_client(kind,root,port,extra=()):
    common=['--server',f'http://127.0.0.1:{port}','--username',USER,'--local',str(root if kind=='python' else '/work'),'--once',*extra]
    if kind=='python':
        env=os.environ.copy(); env['SHNAS_PASSWORD']=PASSWORD
        cmd=[sys.executable,str(REPO/'sync_client.py'),*common]
    else:
        if not RUST_BIN.is_file(): raise RuntimeError(f'missing Rust binary: {RUST_BIN}')
        cmd=['sudo','-n','docker','run','--rm','--network','host','--user',f'{os.getuid()}:{os.getgid()}','-v',f'{root}:/work','-v',f'{RUST_BIN}:/usr/local/bin/shnas:ro','-e',f'SHNAS_PASSWORD={PASSWORD}','shnas-rust:test','shnas','sync',*common]
        env=None
    p=subprocess.run(cmd,cwd=REPO,env=env,text=True,capture_output=True,timeout=60)
    if p.returncode:
        raise RuntimeError(f'{kind} sync failed rc={p.returncode}\nSTDOUT={p.stdout}\nSTDERR={p.stderr}')
    return p.stdout


def normalize_actions(text):
    return [STAMP_RE.sub('.conflict-<STAMP>',line.rstrip()) for line in text.splitlines() if line.strip()]


def tree(root):
    out=[]
    for path in sorted(root.rglob('*')):
        if path.is_symlink() or not path.is_file() or path.name=='.shnas-sync.json': continue
        rel=path.relative_to(root).as_posix(); rel=STAMP_RE.sub('.conflict-<STAMP>',rel)
        out.append((rel,path.read_bytes()))
    return out


def manifest(root):
    value=json.loads((root/'.shnas-sync.json').read_text())
    return {'version':value['version'],'files':{k:{x:y for x,y in v.items() if x!='local_mtime_ns'} for k,v in sorted(value['files'].items())}}


def write_local(root,name,data):
    path=root/name; path.parent.mkdir(parents=True,exist_ok=True); path.write_bytes(data)


def prepare_local(root):
    files={
        'both.txt':b'base',
        'delete-local.txt':b'keep-local',
        'delete-remote.txt':b'keep-remote',
        'local-only.txt':b'local-v1',
        'nested/local-nested.txt':b'nested-local',
        'same-size.txt':b'AAAA',
    }
    for name,data in files.items(): write_local(root,name,data)


def two_way_sequence():
    remote={
        'both.txt':b'base',
        'delete-local.txt':b'keep-local',
        'delete-remote.txt':b'keep-remote',
        'remote-only.txt':b'remote-v1',
        'same-size.txt':b'BBBB',
    }
    states=[State(remote),State(remote)]; servers=[start_server(states[0]),start_server(states[1])]
    try:
        with tempfile.TemporaryDirectory(prefix='shnas-sync-parity-') as temp:
            pyroot=Path(temp)/'python'; rsroot=Path(temp)/'rust'; pyroot.mkdir(); rsroot.mkdir(); prepare_local(pyroot); prepare_local(rsroot)
            a=run_client('python',pyroot,servers[0].server_port); b=run_client('rust',rsroot,servers[1].server_port)
            eq('sync initial actions',normalize_actions(a),normalize_actions(b)); eq('sync initial local tree',tree(pyroot),tree(rsroot)); eq('sync initial remote state',states[0].semantic(),states[1].semantic()); eq('sync initial manifest',manifest(pyroot),manifest(rsroot))
            eq('same-size initial local preserved',(pyroot/'same-size.txt').read_bytes(),b'AAAA'); eq('same-size initial remote preserved',states[0].get_file('same-size.txt')[0],b'BBBB')

            for root in (pyroot,rsroot):
                write_local(root,'local-only.txt',b'local-v2'); write_local(root,'both.txt',b'local-both-v2'); (root/'delete-remote.txt').unlink()
            for state in states:
                state.set_file('remote-only.txt',b'remote-v2'); state.set_file('both.txt',b'remote-both-v2'); state.delete_file('delete-local.txt')
            a=run_client('python',pyroot,servers[0].server_port,('--delete',)); b=run_client('rust',rsroot,servers[1].server_port,('--delete',))
            eq('sync changed actions',normalize_actions(a),normalize_actions(b)); eq('sync changed local tree',tree(pyroot),tree(rsroot)); eq('sync changed remote state',states[0].semantic(),states[1].semantic()); eq('sync changed manifest',manifest(pyroot),manifest(rsroot))
            eq('sync conflict remote wins',(pyroot/'both.txt').read_bytes(),b'remote-both-v2'); conflicts=[p for p in pyroot.iterdir() if '.conflict-' in p.name]; eq('sync conflict count',len(conflicts),1); eq('sync conflict local copy',conflicts[0].read_bytes(),b'local-both-v2')
            eq('sync local deletion mirrored',(pyroot/'delete-local.txt').exists(),False); eq('sync remote deletion mirrored',states[0].get_file('delete-remote.txt'),None)

            for root in (pyroot,rsroot): write_local(root,'local-only.txt',b'dry-local')
            before_py=(tree(pyroot),manifest(pyroot),states[0].semantic()); before_rs=(tree(rsroot),manifest(rsroot),states[1].semantic())
            a=run_client('python',pyroot,servers[0].server_port,('--dry-run',)); b=run_client('rust',rsroot,servers[1].server_port,('--dry-run',))
            eq('sync dry-run actions',normalize_actions(a),normalize_actions(b)); eq('sync dry-run python unchanged',(tree(pyroot),manifest(pyroot),states[0].semantic()),before_py); eq('sync dry-run rust unchanged',(tree(rsroot),manifest(rsroot),states[1].semantic()),before_rs)
    finally:
        for server in servers: server.shutdown(); server.server_close()


def simple_direction(direction):
    remote={'both.txt':b'remote-side','remote-only.txt':b'remote-only'}
    states=[State(remote),State(remote)]; servers=[start_server(states[0]),start_server(states[1])]
    try:
        with tempfile.TemporaryDirectory(prefix=f'shnas-sync-{direction}-') as temp:
            pyroot=Path(temp)/'python'; rsroot=Path(temp)/'rust'; pyroot.mkdir(); rsroot.mkdir()
            for root in (pyroot,rsroot):
                write_local(root,'both.txt',b'local-side-longer'); write_local(root,'local-only.txt',b'local-only')
            extra=('--direction',direction)
            a=run_client('python',pyroot,servers[0].server_port,extra); b=run_client('rust',rsroot,servers[1].server_port,extra)
            eq(f'sync {direction} actions',normalize_actions(a),normalize_actions(b)); eq(f'sync {direction} local tree',tree(pyroot),tree(rsroot)); eq(f'sync {direction} remote state',states[0].semantic(),states[1].semantic()); eq(f'sync {direction} manifest',manifest(pyroot),manifest(rsroot))
    finally:
        for server in servers: server.shutdown(); server.server_close()


def remote_root_sequence():
    states=[State({}),State({})]; servers=[start_server(states[0]),start_server(states[1])]
    try:
        with tempfile.TemporaryDirectory(prefix='shnas-sync-root-') as temp:
            pyroot=Path(temp)/'python'; rsroot=Path(temp)/'rust'; pyroot.mkdir(); rsroot.mkdir()
            for root in (pyroot,rsroot): write_local(root,'local.txt',b'rooted-local')
            extra=('--remote-path','base/nested')
            a=run_client('python',pyroot,servers[0].server_port,extra); b=run_client('rust',rsroot,servers[1].server_port,extra)
            eq('sync remote-root actions',normalize_actions(a),normalize_actions(b)); eq('sync remote-root local tree',tree(pyroot),tree(rsroot)); eq('sync remote-root remote state',states[0].semantic(),states[1].semantic()); eq('sync remote-root manifest',manifest(pyroot),manifest(rsroot)); eq('sync remote-root target',states[0].get_file('base/nested/local.txt')[0],b'rooted-local')
    finally:
        for server in servers: server.shutdown(); server.server_close()


def interval_validation():
    with tempfile.TemporaryDirectory(prefix='shnas-sync-interval-') as temp:
        root=Path(temp)
        env=os.environ.copy(); env['SHNAS_PASSWORD']=PASSWORD
        p=subprocess.run([sys.executable,str(REPO/'sync_client.py'),'--server','http://127.0.0.1:1','--username',USER,'--local',str(root),'--interval','5'],cwd=REPO,env=env,text=True,capture_output=True)
        r=subprocess.run(['sudo','-n','docker','run','--rm','--network','host','--user',f'{os.getuid()}:{os.getgid()}','-v',f'{root}:/work','-v',f'{RUST_BIN}:/usr/local/bin/shnas:ro','-e',f'SHNAS_PASSWORD={PASSWORD}','shnas-rust:test','shnas','sync','--server','http://127.0.0.1:1','--username',USER,'--local','/work','--interval','5'],cwd=REPO,text=True,capture_output=True)
        eq('sync interval python nonzero',p.returncode!=0,True); eq('sync interval rust nonzero',r.returncode!=0,True); eq('sync interval python message','at least 10 seconds' in p.stderr,True); eq('sync interval rust message','at least 10 seconds' in r.stderr,True)


def main():
    two_way_sequence(); simple_direction('pull'); simple_direction('push'); remote_root_sequence(); interval_validation(); print('SYNC_PARITY_OK')

if __name__=='__main__': main()
