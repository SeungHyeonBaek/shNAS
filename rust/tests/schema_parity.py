#!/usr/bin/env python3
import contextlib, os, sqlite3, stat, subprocess, sys, tempfile, time
from pathlib import Path
from parity import REPO, SECRET, USERNAME, PASSWORD, env_for, free_port, rust_cmd, wait_health, request, terminate

FEATURES={
    'NAS_USER':USERNAME,
    'NAS_PASSWORD':PASSWORD,
    'NAS_FEATURE_RESUMABLE_UPLOAD':'1',
    'NAS_FEATURE_WEBDAV':'1',
    'NAS_FEATURE_MEDIA':'0',
    'NAS_FEATURE_BACKUP':'0',
    'NAS_FEATURE_RESTORE':'0',
    'NAS_FEATURE_SMART_INGEST':'0',
    'NAS_FEATURE_DEDUPE':'0',
}

def eq(label,a,b):
    if a!=b: raise AssertionError(f'{label}\nPY={a!r}\nRS={b!r}')
    print('PASS',label)

def schema(root):
    c=sqlite3.connect(root/'.shnas.db')
    try:
        return c.execute("SELECT type,name,sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY CASE type WHEN 'table' THEN 0 WHEN 'index' THEN 1 ELSE 2 END,name").fetchall()
    finally:c.close()

def snapshot(root):
    c=sqlite3.connect(root/'.shnas.db'); c.row_factory=sqlite3.Row
    try:
        versions=[r[0] for r in c.execute('SELECT version FROM schema_migrations ORDER BY version')]
        flags=dict(c.execute('SELECT name,enabled FROM feature_flags ORDER BY name'))
        user=dict(c.execute("SELECT username,role,quota_bytes,state,must_change_password,session_epoch,guest,password_changed,last_seen,display_name,email,timezone,locale,privacy_mode FROM users").fetchone())
        uid=c.execute('SELECT id FROM users').fetchone()[0]
    finally:c.close()
    return versions,flags,user,uid

def start_python(root,port):
    return subprocess.Popen([sys.executable,str(REPO/'server.py')],cwd=REPO,env=env_for(root,port),stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)

def start_rust(root,port,name,command='server'):
    cmd=rust_cmd(name,root,port,FEATURES)
    cmd[-1]=command
    return subprocess.Popen(cmd,cwd=REPO,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)

def login(port):
    return request(port,'POST','/api/v2/login',{'username':USERNAME,'password':PASSWORD})

def fresh_pair(temp):
    py_root=Path(temp)/'python'; rs_root=Path(temp)/'rust'; py_root.mkdir(); rs_root.mkdir()
    py_port,rs_port=free_port(),free_port(); py=None; rs=None; worker=None
    rs_name=f'shnas-schema-rs-{os.getpid()}'; worker_name=f'shnas-schema-worker-{os.getpid()}'
    try:
        py=start_python(py_root,py_port)
        # Start a schema-using worker at the same time as the web server. This
        # exercises the migration flock: either process may create schema 46,
        # but only the web server may bootstrap the administrator/home.
        worker=start_rust(rs_root,0,worker_name,'media-worker')
        rs=start_rust(rs_root,rs_port,rs_name,'server')
        wait_health(py_port); wait_health(rs_port)
        time.sleep(.2)
        if worker.poll() is not None:
            raise RuntimeError('Rust worker exited during concurrent fresh initialization: '+(worker.stderr.read() if worker.stderr else ''))
        eq('fresh schema sqlite_master',schema(py_root),schema(rs_root))
        py_state=snapshot(py_root); rs_state=snapshot(rs_root)
        eq('fresh migration versions',py_state[0],rs_state[0]); eq('fresh migration version range',py_state[0],list(range(1,47)))
        eq('fresh feature flags',py_state[1],rs_state[1]); eq('fresh bootstrap user',py_state[2],rs_state[2])
        eq('fresh home count',len(list((py_root/'homes').iterdir())),len(list((rs_root/'homes').iterdir())))
        eq('fresh home mode',stat.S_IMODE((py_root/'homes'/py_state[3]).stat().st_mode),stat.S_IMODE((rs_root/'homes'/rs_state[3]).stat().st_mode))
        eq('fresh home mode expected',stat.S_IMODE((rs_root/'homes'/rs_state[3]).stat().st_mode),0o700)
        eq('fresh db mode',stat.S_IMODE((py_root/'.shnas.db').stat().st_mode),stat.S_IMODE((rs_root/'.shnas.db').stat().st_mode))
        eq('fresh db mode expected',stat.S_IMODE((rs_root/'.shnas.db').stat().st_mode),0o600)
        p,r=login(py_port),login(rs_port); eq('fresh login status',p[0],r[0]); eq('fresh login status expected',r[0],200)
        eq('fresh login restricted',p[1]['restricted'],r[1]['restricted'])
    finally:
        terminate(py); terminate(rs); terminate(worker)
        for name in (rs_name,worker_name): subprocess.run(['sudo','-n','docker','rm','-f',name],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)

def unsafe_root_pair(temp):
    py_root=Path(temp)/'python-unsafe';rs_root=Path(temp)/'rust-unsafe';py_root.mkdir();rs_root.mkdir()
    (py_root/'legacy.txt').write_text('do not adopt');(rs_root/'legacy.txt').write_text('do not adopt')
    py_port,rs_port=free_port(),free_port(); py=start_python(py_root,py_port); name=f'shnas-schema-unsafe-{os.getpid()}'; rs=start_rust(rs_root,rs_port,name)
    try:
        py_rc=py.wait(timeout=15); rs_rc=rs.wait(timeout=15)
        eq('unsafe root python rejects',py_rc!=0,True); eq('unsafe root rust rejects',rs_rc!=0,True)
        py_err=py.stderr.read() if py.stderr else '';rs_err=rs.stderr.read() if rs.stderr else ''
        eq('unsafe root python reason','migration-required' in py_err,True);eq('unsafe root rust reason','migration-required' in rs_err,True)
    finally:
        terminate(py);terminate(rs);subprocess.run(['sudo','-n','docker','rm','-f',name],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)

def main():
    with tempfile.TemporaryDirectory(prefix='shnas-schema-parity-') as temp:
        fresh_pair(temp);unsafe_root_pair(temp)
    print('PARITY SCHEMA PASS')

if __name__=='__main__':main()
