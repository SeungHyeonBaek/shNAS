#!/usr/bin/env python3
import json, os, shutil, sqlite3, subprocess, sys, tempfile, time
from pathlib import Path
from parity import REPO, SECRET, create_fixture, env_for

DEV=REPO/'rust'/'target'/'debug'/'shnas'

def eq(label,a,b):
    if a!=b: raise AssertionError(f'{label}\nLEFT={a!r}\nRIGHT={b!r}')
    print('PASS',label)

def db(root):
    c=sqlite3.connect(root/'.shnas.db'); c.row_factory=sqlite3.Row; return c

def seed(root, uid):
    now=int(time.time())
    c=db(root)
    try:
        c.execute("INSERT OR REPLACE INTO notification_config(user_id,enabled,destination_env,updated) VALUES(?,1,'PARITY_WEBHOOK',?)",(uid,now))
        payload=json.dumps({'version':1,'payload':{'text':'worker parity'}},sort_keys=True,separators=(',',':'))
        c.execute("INSERT INTO notification_events(id,owner_id,kind,payload,delivery_key,state,created,updated,owner,lease_expires,lease_fence,attempts,max_attempts,retry_at,last_error) VALUES(?,?,?,?,?,'queued',?,?,NULL,0,0,0,2,0,NULL)",('notif-retry',uid,'parity',payload,'notif-1',now-2,now-2))
        c.execute("INSERT INTO notification_events(id,owner_id,kind,payload,delivery_key,state,created,updated,owner,lease_expires,lease_fence,attempts,max_attempts,retry_at,last_error) VALUES(?,?,?,?,?,'queued',?,?,NULL,0,0,0,1,0,NULL)",('notif-terminal',uid,'parity',payload,'notif-2',now-1,now-1))
        archive={'version':1,'operation':'find','submitter_id':uid,'scope':'shared','root':'shared'}
        bad={'version':1,'operation':'find','submitter_id':uid,'scope':'shared','root':'homes/'+uid}
        c.execute("INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,created,updated,lease_fence,retry_at,max_attempts,last_error) VALUES(?,?,'queued',?,NULL,0,0,?,?,0,0,3,NULL)",('archive-ok','archive_dedup',json.dumps(archive,separators=(',',':')),now-2,now-2))
        c.execute("INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,created,updated,lease_fence,retry_at,max_attempts,last_error) VALUES(?,?,'queued',?,NULL,0,0,?,?,0,0,1,NULL)",('archive-fail','archive_dedup',json.dumps(bad,separators=(',',':')),now-1,now-1))
        c.commit()
    finally: c.close()

def run_py(root, kind):
    if kind=='notification':
        code="""import os,sqlite3,nasctl;c=sqlite3.connect(os.environ['NAS_DB']);c.row_factory=sqlite3.Row;print(nasctl.run_notification_event_worker_once(c,'parity-notification'));c.close()"""
    else:
        code="""import os,sqlite3,nasctl;c=sqlite3.connect(os.environ['NAS_DB']);c.row_factory=sqlite3.Row;print(nasctl.run_archive_dedup_worker_once(c,'parity-archive'));c.close()"""
    e=env_for(root,0); e['NAS_ARCHIVE_DEDUP_ENABLED']='1'; e.pop('PARITY_WEBHOOK',None)
    p=subprocess.run([sys.executable,'-c',code],cwd=REPO,env=e,text=True,capture_output=True,check=True)
    return p.stdout.strip().splitlines()[-1]

def run_rs(root, command):
    cmd=['sudo','-n','docker','run','--rm','--network','host','--user',f'{os.getuid()}:{os.getgid()}','-v',f'{root}:/data','-v',f'{DEV}:/usr/local/bin/shnas:ro','-e','NAS_ROOT=/data','-e','NAS_DB=/data/.shnas.db','-e',f'NAS_SECRET={SECRET}','-e','NAS_ARCHIVE_DEDUP_ENABLED=1','shnas-rust:test','shnas',command]
    p=subprocess.run(cmd,cwd=REPO,text=True,capture_output=True,check=True)
    return json.loads(p.stdout)['state']

def notif_row(root, ident):
    c=db(root)
    try:
        r=c.execute('SELECT state,attempts,lease_fence,owner,lease_expires,retry_at,last_error FROM notification_events WHERE id=?',(ident,)).fetchone()
        return {'state':r['state'],'attempts':r['attempts'],'lease_fence':r['lease_fence'],'owner':r['owner'],'lease_expires':r['lease_expires'],'retry_pending':r['retry_at']>int(time.time()),'last_error':r['last_error']}
    finally:c.close()

def archive_row(root, ident):
    c=db(root)
    try:
        r=c.execute('SELECT state,attempts,lease_fence,owner,lease_expires,retry_at,last_error,result FROM worker_jobs WHERE id=?',(ident,)).fetchone()
        return {'state':r['state'],'attempts':r['attempts'],'lease_fence':r['lease_fence'],'owner':r['owner'],'lease_expires':r['lease_expires'],'retry_at':r['retry_at'],'last_error':r['last_error'],'result':json.loads(r['result']) if r['result'] else None}
    finally:c.close()

def main():
    if not DEV.is_file(): raise RuntimeError(f'missing Rust binary {DEV}')
    with tempfile.TemporaryDirectory(prefix='shnas-workers-parity-') as t:
        base=Path(t)/'base';base.mkdir();uid=create_fixture(base)
        py=Path(t)/'python';rs=Path(t)/'rust';shutil.copytree(base,py,copy_function=shutil.copy2);shutil.copytree(base,rs,copy_function=shutil.copy2)
        seed(py,uid);seed(rs,uid)

        eq('notification retry state',run_py(py,'notification'),run_rs(rs,'notification-worker-once'))
        eq('notification retry row',notif_row(py,'notif-retry'),notif_row(rs,'notif-retry'))
        eq('notification terminal state',run_py(py,'notification'),run_rs(rs,'notification-worker-once'))
        eq('notification terminal row',notif_row(py,'notif-terminal'),notif_row(rs,'notif-terminal'))

        eq('archive find state',run_py(py,'archive'),run_rs(rs,'archive-dedup-worker-once'))
        eq('archive find row',archive_row(py,'archive-ok'),archive_row(rs,'archive-ok'))
        eq('archive failure state',run_py(py,'archive'),run_rs(rs,'archive-dedup-worker-once'))
        eq('archive failure row',archive_row(py,'archive-fail'),archive_row(rs,'archive-fail'))
    print('PARITY WORKERS PASS')

if __name__=='__main__': main()
