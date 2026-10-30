#!/usr/bin/env python3
"""r204 real-HTTP and populated-schema migration proofs, using only disposable data."""
import argparse,contextlib,gzip,hashlib,http.client,json,os,socket,sqlite3,subprocess,sys,tempfile,time,urllib.parse
from pathlib import Path
import r203_http_regression as fixture
from r204_benchmark import request


def environment(root,web,port):
    env={k:v for k,v in os.environ.items() if not k.startswith(('NAS_','COMPOSE_'))}
    env.update(NAS_ROOT=str(root),NAS_DB=str(root/'.shnas.db'),NAS_STATIC=str(web),NAS_HOST='127.0.0.1',NAS_PORT=str(port),NAS_SECRET=fixture.SECRET,NAS_BOOTSTRAP_TOKEN='r204-http-fixture',NAS_TOTAL_QUOTA_BYTES='0',NAS_HTTP_OFFLOAD_FILES='0',NAS_DIRECT_DOWNLOAD='1')
    return env

@contextlib.contextmanager
def server(binary,root,web,port):
    with tempfile.TemporaryFile() as log:
        process=subprocess.Popen([str(binary),'server'],env=environment(root,web,port),stdout=log,stderr=log)
        try:
            for _ in range(200):
                if process.poll() is not None:raise RuntimeError('disposable process exited')
                try:
                    if request(port,'GET','/api/health')[0]==200:break
                except OSError:pass
                time.sleep(.05)
            else:raise RuntimeError('disposable process unavailable')
            yield
        finally:
            process.terminate()
            try:process.wait(timeout=5)
            except subprocess.TimeoutExpired:process.kill();process.wait()

def counts(root):
    with sqlite3.connect(root/'.shnas.db') as conn:
        assert conn.execute('pragma quick_check').fetchone()[0]=='ok'
        assert not conn.execute('pragma foreign_key_check').fetchall()
        tables=[row[0] for row in conn.execute("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")]
        return {t:conn.execute('SELECT count(*) FROM "'+t.replace('"','""')+'"').fetchone()[0] for t in tables}

def main():
    p=argparse.ArgumentParser();p.add_argument('--binary',type=Path,required=True);p.add_argument('--baseline',type=Path,required=True);p.add_argument('--web',type=Path,required=True);p.add_argument('--output',type=Path,required=True);a=p.parse_args()
    binary=a.binary.resolve();baseline=a.baseline.resolve();web=a.web.resolve()
    runtime=json.loads(subprocess.check_output([str(binary),'version-info']));assert runtime['schema']==73 and runtime['version']=='2.2.2'
    foundational=subprocess.run([sys.executable,str(Path(__file__).with_name('r203_http_regression.py')),'--binary',str(binary),'--web',str(web)],capture_output=True,text=True,check=True)
    checks=json.loads(foundational.stdout)['checks']
    with tempfile.TemporaryDirectory(prefix='shnas-r204-http-') as tmp:
        root=Path(tmp)/'data';root.mkdir()
        with socket.socket() as sock:sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
        with server(baseline,root,web,port):pass
        with sqlite3.connect(root/'.shnas.db') as conn:
            for ident in ['ordinary','other']:
                conn.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,'user',?,10485760,'active',?,0,0)",(ident,ident,fixture.verifier(),int(time.time())))
                (root/'homes'/ident).mkdir(parents=True)
        directory=root/'homes/ordinary/listing';directory.mkdir()
        for i in range(67):(directory/f'item-{i:03}.txt').write_bytes(b'fixture payload')
        with server(baseline,root,web,port):
            old=fixture.Client(f'http://127.0.0.1:{port}');old.login('ordinary')
            status,page=old.request('GET','/api/v2/files/list?scope=home&path=listing&paged=1&limit=50');assert status==200 and page['total']==67
        before=counts(root)
        subprocess.run([str(binary),'migrate'],env=environment(root,web,port),capture_output=True,text=True,check=True)
        after=counts(root)
        for table,n in before.items():assert after[table]==n+(1 if table=='schema_migrations' else 0),table
        checks.append('populated-schema-72-to-73-preserves-all-table-row-counts')
        checks.append('upgraded-database-integrity-and-foreign-keys-valid')
        with server(binary,root,web,port):
            client=fixture.Client(f'http://127.0.0.1:{port}');client.login('ordinary')
            base='/api/v2/files/list?scope=home&path=listing&paged=1&limit=50'
            status,first=client.request('GET',base);assert status==200 and first['total']==67 and len(first['items'])==50
            cursor=first['next_cursor'];assert cursor.startswith('c2.')
            status,second=client.request('GET',base+'&cursor='+urllib.parse.quote(cursor,safe=''));assert status==200 and len(second['items'])==17
            paths=[r['path'] for r in first['items']+second['items']];assert len(set(paths))==67
            checks.append('http-keyset-pages-preserve-every-row-without-duplicates')
            assert client.request('GET',base+'&sort=size&cursor='+urllib.parse.quote(cursor,safe=''))[0]==400
            parts=cursor.split('.');parts[2]=('A' if parts[2][0]!='A' else 'B')+parts[2][1:]
            assert client.request('GET',base+'&cursor='+urllib.parse.quote('.'.join(parts),safe=''))[0]==400
            checks.append('http-signed-cursor-rejects-tampering-and-sort-mismatch')
            other=fixture.Client(f'http://127.0.0.1:{port}');other.login('other')
            assert other.request('GET','/api/v2/files/list?scope=home:ordinary&path=listing&paged=1&limit=50')[0]==403
            checks.append('http-other-user-home-remains-inaccessible')
            jar=next(h.cookiejar for h in client.opener.handlers if hasattr(h,'cookiejar'));headers={'Cookie':'; '.join(c.name+'='+c.value for c in jar)}
            download='/api/v2/files/download?scope=home&path=listing/item-000.txt'
            status,_,raw=request(port,'GET',download,headers);assert status==200 and raw==b'fixture payload'
            with sqlite3.connect(root/'.shnas.db') as conn:conn.execute("UPDATE sessions SET revoked=1 WHERE user_id='ordinary'")
            assert request(port,'GET',download,headers)[0]==401
            assert request(port,'GET',base,headers)[0]==401
            checks.append('cached-sql-does-not-cache-authority-after-session-revocation')
            for encoding in ['gzip','gzip;q=0']:
                status,h,body=request(port,'GET','/assets/app.js?v=r204',{'Accept-Encoding':encoding});h={k.lower():v for k,v in h.items()};assert status==200
                if encoding=='gzip':assert h.get('content-encoding')=='gzip';body=gzip.decompress(body)
                else:assert 'content-encoding' not in h
                assert body==(web/'app.js').read_bytes()
            checks.append('http-public-gzip-and-identity-are-byte-identical')
            status,h,body=request(port,'HEAD','/assets/sw.js');h={k.lower():v for k,v in h.items()};assert status==200 and not body and h['cache-control']=='no-cache' and h['service-worker-allowed']=='/'
            checks.append('service-worker-head-keeps-revalidation-and-root-scope')
            assert request(port,'GET','/assets/..%2Foutside')[0]==404
            assert request(port,'GET','/assets/.env')[0]==404
            checks.append('http-static-path-escape-and-hidden-file-denied')
    result={'passed':True,'runtime':runtime,'checks':checks,'count':len(checks),'migration_row_counts_preserved':True,'data':'temporary synthetic fixtures only'}
    a.output.write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2))
if __name__=='__main__':main()
