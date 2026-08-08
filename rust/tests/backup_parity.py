#!/usr/bin/env python3
import base64, json, os, shutil, sqlite3, subprocess, sys, tempfile
from pathlib import Path
REPO=Path(__file__).resolve().parents[2]
KEY=bytes(range(32)); KEK=bytes(range(32,64))
def env():
    e=os.environ.copy();e['NAS_BACKUP_KEYRING_ENV']='NAS_BACKUP_KEYRING';e['NAS_BACKUP_KEK_ENV']='NAS_BACKUP_KEK';e['NAS_BACKUP_KEY_VERSION']='1';e['NAS_BACKUP_KEYRING']=base64.b64encode(json.dumps({'1':base64.b64encode(KEY).decode()},sort_keys=True).encode()).decode();e['NAS_BACKUP_KEK']=base64.b64encode(KEK).decode();return e
def fixture(root):
    root.mkdir();(root/'alpha.txt').write_text('alpha backup parity\n',encoding='utf-8');(root/'한국어').mkdir();(root/'한국어'/'파일.bin').write_bytes(bytes((i*19+7)%256 for i in range(1024*1024+333)));(root/'empty.bin').write_bytes(b'')
    c=sqlite3.connect(root/'state.db');c.execute('CREATE TABLE values1(k TEXT PRIMARY KEY,v TEXT)');c.execute('INSERT INTO values1 VALUES(?,?)',('한글','value'));c.commit();c.close()
def tree(root):
    out={}
    for p in sorted(root.rglob('*')):
        if p.is_file() and not p.name.startswith('.') and p.suffix not in ('.db', '.sqlite', '.sqlite3'):out[p.relative_to(root).as_posix()]=p.read_bytes()
    return out
def db_value(root):
    c=sqlite3.connect(root/'state.db');v=c.execute('SELECT v FROM values1 WHERE k=?',('한글',)).fetchone()[0];c.close();return v
def py_create(source,target,sid):
    code=r'''
import base64,json,os,nasctl
from pathlib import Path
keyring={int(k):base64.b64decode(v) for k,v in json.loads(base64.b64decode(os.environ['NAS_BACKUP_KEYRING'])).items()}
kek=base64.b64decode(os.environ['NAS_BACKUP_KEK'])
f=nasctl.maintenance_fence(Path(os.environ['SOURCE']).parent/'py-maint.lock','py-test',lambda _:False)
with f: print(nasctl.create_backup(os.environ['SOURCE'],os.environ['TARGET'],keyring,1,kek,os.environ['SID'],maintenance=f))
'''
    e=env();e.update({'SOURCE':str(source),'TARGET':str(target),'SID':sid});p=subprocess.run([sys.executable,'-c',code],cwd=REPO,env=e,text=True,capture_output=True)
    if p.returncode:
        files=[]
        for f in source.rglob('*'):
            if f.is_file(): files.append((f.relative_to(source).as_posix(),f.suffix,f.stat().st_size,f.read_bytes()[:16]))
        raise RuntimeError('python create failed\nFILES='+repr(files)+'\nSTDOUT='+p.stdout+'\nSTDERR='+p.stderr)
    return p.stdout.strip().splitlines()[-1]
def py_restore(target,sid,dest,verify=False):
    code=r'''
import base64,json,os,nasctl
from pathlib import Path
keyring={int(k):base64.b64decode(v) for k,v in json.loads(base64.b64decode(os.environ['NAS_BACKUP_KEYRING'])).items()}
kek=base64.b64decode(os.environ['NAS_BACKUP_KEK'])
f=nasctl.maintenance_fence(Path(os.environ['DEST']).parent/'py-restore-maint.lock','py-test',lambda _:False)
with f:
 print(nasctl.restore_backup(os.environ['TARGET'],os.environ['SID'],os.environ['DEST'],keyring,kek,maintenance=f,verify_only=os.environ.get('VERIFY')=='1'))
 if os.environ.get('VERIFY')!='1': print(nasctl.finalize_restore(os.environ['DEST'],f))
'''
    e=env();e.update({'TARGET':str(target),'SID':sid,'DEST':str(dest),'VERIFY':'1' if verify else '0'});return subprocess.run([sys.executable,'-c',code],cwd=REPO,env=e,text=True,capture_output=True,check=True).stdout
def rust(args,work,e=None,check=True):
    dev=REPO/'rust'/'target'/'debug'/'shnas';ee=env();ee.update(e or {});cmd=['sudo','-n','docker','run','--rm','--user',f'{os.getuid()}:{os.getgid()}','-v',f'{work}:/work','-v',f'{dev}:/usr/local/bin/shnas:ro','-e','NAS_BACKUP_TEST_MODE=1']
    for k in ('NAS_BACKUP_KEYRING_ENV','NAS_BACKUP_KEK_ENV','NAS_BACKUP_KEY_VERSION','NAS_BACKUP_KEYRING','NAS_BACKUP_KEK'):cmd+=['-e',f'{k}={ee[k]}']
    cmd+=['shnas-rust:test','shnas',*args];return subprocess.run(cmd,cwd=REPO,text=True,capture_output=True,check=check)
def eq(label,a,b):
    if a!=b:raise AssertionError(f'{label}\nA={a!r}\nB={b!r}')
    print('PASS',label)
def chunks(target):return sorted(p.relative_to(target).as_posix() for p in (target/'chunks').rglob('*') if p.is_file())
def main():
    with tempfile.TemporaryDirectory(prefix='shnas-backup-parity-') as t:
        work=Path(t);src=work/'source';fixture(src);original=tree(src)
        py_target=work/'python-backup';py_target.mkdir();eq('python snapshot id',py_create(src,py_target,'python-snap'),'python-snap')
        rust_dest=work/'rust-from-python';rust_dest.mkdir();(rust_dest/'old.txt').write_text('old');r=rust(['backup-test-restore','/work/python-backup','python-snap','/work/rust-from-python'],work);eq('rust restore state',json.loads(r.stdout)['state'],'committed');r=rust(['backup-test-finalize','/work/rust-from-python'],work);eq('rust finalize state',json.loads(r.stdout)['state'],'finalized');eq('python to rust files',tree(rust_dest),original);eq('python to rust sqlite',db_value(rust_dest),'value')
        verify_dest=work/'verify-only';verify_dest.mkdir();(verify_dest/'keep.txt').write_text('keep');r=rust(['backup-test-restore','/work/python-backup','python-snap','/work/verify-only','verify'],work);eq('rust verify state',json.loads(r.stdout)['state'],'verified');eq('verify leaves destination',(verify_dest/'keep.txt').read_text(),'keep')
        rs_target=work/'rust-backup';rs_target.mkdir();r=rust(['backup-test-create','/work/source','/work/rust-backup','rust-snap'],work);eq('rust snapshot id',json.loads(r.stdout)['snapshot'],'rust-snap');py_dest=work/'python-from-rust';py_dest.mkdir();(py_dest/'old.txt').write_text('old');py_restore(rs_target,'rust-snap',py_dest);eq('rust to python files',tree(py_dest),original);eq('rust to python sqlite',db_value(py_dest),'value')
        before=chunks(rs_target);r=rust(['backup-test-create','/work/source','/work/rust-backup','rust-snap-2'],work);after=chunks(rs_target);eq('rust deduplicates chunks',after,before)
        # Manifest generated by Rust must also be authenticated and readable by Python directly.
        code=r'''
import base64,json,os,nasctl
keyring={int(k):base64.b64decode(v) for k,v in json.loads(base64.b64decode(os.environ['NAS_BACKUP_KEYRING'])).items()}
print(nasctl._read_authenticated_manifest(nasctl.BackupTarget(os.environ['TARGET']),os.environ['SID'],keyring)['snapshot'])
''';e=env();e.update({'TARGET':str(rs_target),'SID':'rust-snap-2'});p=subprocess.run([sys.executable,'-c',code],cwd=REPO,env=e,text=True,capture_output=True,check=True);eq('python authenticates rust manifest',p.stdout.strip(),'rust-snap-2')
    print('PARITY BACKUP FORMAT PASS')
if __name__=='__main__':main()
