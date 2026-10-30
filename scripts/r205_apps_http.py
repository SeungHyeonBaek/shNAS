#!/usr/bin/env python3
"""Application authorization tests on private temporary fixtures and loopback only.

The bounded INSTREAM peer below is a protocol fixture, not a malware engine.
The production AV worker must still copy, scan and seal the actual RTF bytes
before the legacy Office session is allowed to delegate a public read.
"""
from pathlib import Path
import argparse,contextlib,hashlib,json,os,signal,socket,sqlite3,subprocess,tempfile,threading,time
import r203_http_regression as fixture

DOCUMENT=b'{\\rtf1 synthetic document}'

def freeport():
    with socket.socket() as s:s.bind(('127.0.0.1',0));return s.getsockname()[1]

@contextlib.contextmanager
def clean_scanner(expected):
    """Accept only the fixture payload, bounded to 32 streams of <=1 MiB each."""
    state={'streams':0,'bytes':0,'errors':[],'kind':'synthetic INSTREAM protocol fixture; no malware detection'}
    stop=threading.Event()
    with socket.socket() as listener:
        listener.bind(('127.0.0.1',0));listener.listen(4);listener.settimeout(.1)
        state['endpoint']=f'127.0.0.1:{listener.getsockname()[1]}'
        def read_exact(peer,length,deadline):
            result=bytearray()
            while len(result)<length:
                remaining=deadline-time.monotonic()
                if remaining<=0:raise TimeoutError('fixture-stream-deadline')
                peer.settimeout(min(remaining,3))
                data=peer.recv(length-len(result))
                if not data:raise ValueError('fixture-truncated-stream')
                result.extend(data)
            return bytes(result)
        def accept():
            connections=0
            while not stop.is_set():
                try:peer,_=listener.accept()
                except socket.timeout:continue
                except OSError:
                    if not stop.is_set():state['errors'].append('fixture-listener-error')
                    return
                with peer:
                    connections+=1
                    if connections>32:state['errors'].append('fixture-connection-limit');return
                    try:
                        deadline=time.monotonic()+10
                        if read_exact(peer,10,deadline)!=b'zINSTREAM\0':raise ValueError('fixture-protocol-command')
                        payload=bytearray()
                        while True:
                            length=int.from_bytes(read_exact(peer,4,deadline),'big')
                            if length==0:break
                            if length>32768 or len(payload)+length>1024*1024:raise ValueError('fixture-stream-size-limit')
                            payload.extend(read_exact(peer,length,deadline))
                        if bytes(payload)!=expected:raise ValueError('fixture-unexpected-payload')
                        peer.sendall(b'stream: OK\0')
                        state['streams']+=1;state['bytes']+=len(payload)
                    except (OSError,ValueError) as error:
                        # Never print payloads or credentials from failed requests.
                        state['errors'].append(type(error).__name__)
        thread=threading.Thread(target=accept,name='synthetic-instream',daemon=True);thread.start()
        try:yield state
        finally:
            stop.set();thread.join(timeout=11)
            if thread.is_alive():raise RuntimeError('fixture-scanner-shutdown-timeout')

def environment(root,web,port):
    env={k:v for k,v in os.environ.items() if not k.startswith(('NAS_','COMPOSE_','SHNAS_'))}
    env.update(NAS_ROOT=str(root),NAS_DB=str(root/'.shnas.db'),NAS_STATIC=str(web),NAS_HOST='127.0.0.1',NAS_PORT=str(port),NAS_SECRET=fixture.SECRET,NAS_TOTAL_QUOTA_BYTES='0',NAS_OFFICE_INTERNAL_URL='http://office:8080',NAS_OFFICE_PUBLIC_URL='http://office:8080',NAS_OFFICE_CALLBACK_BASE='http://web:8000',NAS_OFFICE_JWT_SECRET='synthetic-office-signing-secret-not-production',NAS_DOCRENDER_URL='http://renderer:8090',NAS_DOCRENDER_SECRET='synthetic-render-only')
    return env

@contextlib.contextmanager
def serve(binary,root,web,port):
    env=environment(root,web,port)
    with tempfile.TemporaryFile() as log:
        p=subprocess.Popen([str(binary),'server'],env=env,stdout=log,stderr=log,start_new_session=True)
        try:
            c=fixture.Client(f'http://127.0.0.1:{port}')
            for _ in range(200):
                if p.poll() is not None:log.seek(0);raise RuntimeError('fixture startup failed: '+log.read().decode()[-1000:])
                try:
                    if c.request('GET','/api/health')[0]==200:break
                except OSError:pass
                time.sleep(.05)
            else:raise RuntimeError('fixture startup timeout')
            yield c
        finally:
            if p.poll() is None:
                os.killpg(p.pid,signal.SIGTERM)
                try:p.wait(timeout=5)
                except subprocess.TimeoutExpired:os.killpg(p.pid,signal.SIGKILL);p.wait()
def main():
    parser=argparse.ArgumentParser();parser.add_argument('--binary',required=True,type=Path);parser.add_argument('--web',required=True,type=Path);parser.add_argument('--output',required=True,type=Path);a=parser.parse_args();binary=a.binary.resolve();web=a.web.resolve();checks=[]
    def check(name,ok,detail=None):checks.append({'name':name,'passed':bool(ok),'detail':detail})
    with tempfile.TemporaryDirectory(prefix='shnas-qa10-app-http-') as d:
        root=Path(d)/'data';root.mkdir();port=freeport();port2=freeport()
        with fixture.server(binary,root,web,port):pass
        with sqlite3.connect(root/'.shnas.db') as db:
            for ident,role in [('qa10-admin','admin'),('qa10-user','user')]:
                db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,?,?,1073741824,'active',?,0,0)",(ident,ident,role,fixture.verifier(),int(time.time())))
                home=root/'homes'/ident;home.mkdir(parents=True,exist_ok=True);(home/'test.rtf').write_bytes(DOCUMENT)
        with clean_scanner(DOCUMENT) as scanner,serve(binary,root,web,port) as anon,serve(binary,root,web,port2) as second:
            admin=fixture.Client(anon.base);admin.login('qa10-admin');user=fixture.Client(anon.base);user.login('qa10-user');admin2=fixture.Client(second.base);admin2.login('qa10-admin')
            body={'v':1,'id':'rhwp','endpoint':'renderer:8090','granted':['documents.preview']}
            check('anonymous-app-plan-denied',anon.request('POST','/api/v2/admin/apps/plan',body)[0]==401)
            check('nonadmin-app-plan-denied',user.request('POST','/api/v2/admin/apps/plan',body)[0]==403)
            saved=admin.csrf;admin.csrf='';check('csrf-required-for-plan',admin.request('POST','/api/v2/admin/apps/plan',body)[0]==403);admin.csrf=saved
            def snapshot():
                with sqlite3.connect(root/'.shnas.db') as db:return [db.execute('SELECT * FROM app_installs ORDER BY app_id').fetchall(),db.execute('SELECT count(*) FROM audit_log').fetchone()]
            before=snapshot();code,plan=admin.request('POST','/api/v2/admin/apps/plan',body)
            check('plan-returned-for-admin',code==200 and isinstance(plan,dict) and plan.get('dry_run') is True,{'status':code})
            check('plan-has-no-install-or-audit-side-effects',snapshot()==before)
            token=(plan or {}).get('plan_id','missing-before-version')
            code,result=admin.request('POST','/api/v2/admin/apps/install',{**body,'expected_plan':token});check('reviewed-install-succeeds',code==200,{'status':code})
            code,result=admin.request('POST','/api/v2/admin/apps/install',{'v':1,'id':'rhwp','endpoint':'renderer:8090'})
            check('omitted-grants-update-preserves-restriction',code==200 and (result or {}).get('granted')==['documents.preview'])
            code,listed=user.request('GET','/api/v2/apps');check('user-catalog-no-internal-endpoints',code==200 and all('endpoint' not in row and 'last_error' not in row for row in (listed or {}).get('apps',[])))
            check('admin-catalog-retains-endpoints',any(row.get('endpoint')=='renderer:8090' for row in admin.request('GET','/api/v2/apps')[1].get('apps',[])))
            for endpoint in ['169.254.169.254:80','2130706433:80','0x7f000001:80','http://renderer:8090']:
                check('unsafe-app-endpoint-denied:'+endpoint,admin.request('POST','/api/v2/admin/apps/install',{**body,'endpoint':endpoint})[0]==400)
            _,plan=admin.request('POST','/api/v2/admin/apps/plan',body)
            admin.request('POST','/api/v2/admin/apps/state',{'id':'rhwp','enabled':False});unchanged=snapshot()
            code,result=admin.request('POST','/api/v2/admin/apps/install',{**body,'expected_plan':(plan or {}).get('plan_id','stale')})
            check('stale-plan-rejected-without-reenable',code==400 and 'app-plan-changed' in json.dumps(result) and snapshot()==unchanged,{'status':code})
            office={'v':1,'scope':'home','path':'test.rtf','mode':'edit'}
            code,result=admin2.request('POST','/api/v2/files/office-session',office)
            check('office-without-scanner-fails-closed',code==503 and (result or {}).get('error',{}).get('code')=='antivirus-scan-unavailable',{'status':code})
            code,_=admin.request('POST','/api/v2/admin/apps/install',{'v':1,'id':'clamav','endpoint':scanner['endpoint'],'granted':['scan.files']})
            check('synthetic-scanner-installed-through-admin-api',code==200,{'status':code})
            code,result=admin2.request('POST','/api/v2/files/office-session',office)
            check('office-unscanned-source-fails-closed',code==503 and (result or {}).get('error',{}).get('code')=='antivirus-scan-pending',{'status':code})
            worker=subprocess.run([str(binary),'catalog-worker-once'],env=environment(root,web,port),capture_output=True,timeout=120)
            try:summary=json.loads(worker.stdout)
            except (ValueError,UnicodeError):summary={}
            check('production-worker-scans-the-synthetic-bytes',worker.returncode==0 and summary.get('antivirus_scans',0)>=1 and scanner['streams']>=1 and not scanner['errors'],{'exit':worker.returncode,'worker_scans':summary.get('antivirus_scans'),'instreams':scanner['streams'],'bytes':scanner['bytes'],'errors':list(scanner['errors'])})
            code,result=admin2.request('POST','/api/v2/files/office-session',office)
            check('legacy-adopted-office-session-works',code==200,{'status':code,'error':(result or {}).get('error',{}).get('code')})
            admin.request('POST','/api/v2/admin/apps/state',{'id':'onlyoffice','enabled':False})
            code,result=admin2.request('POST','/api/v2/files/office-session',office)
            check('disable-visible-in-another-process',code>=400 and 'office-disabled' in json.dumps(result),{'status':code})
            check('disabled-app-does-not-use-env-fallback',admin.request('POST','/api/v2/files/office-session',office)[0]>=400)
            check('uninstall-succeeds',admin.request('POST','/api/v2/admin/apps/uninstall',{'id':'onlyoffice'})[0]==200)
        with serve(binary,root,web,port) as client:
            client.login('qa10-admin');_,listed=client.request('GET','/api/v2/apps')
            entry=next(x for x in listed.get('apps',[]) if x['id']=='onlyoffice')
            check('uninstalled-app-not-readopted-after-restart',entry['installed'] is False)
            check('uninstalled-office-blocked-after-restart',client.request('POST','/api/v2/files/office-session',office)[0]>=400)
        with sqlite3.connect(root/'.shnas.db') as db:check('database-integrity-preserved',db.execute('PRAGMA quick_check').fetchone()[0]=='ok' and not db.execute('PRAGMA foreign_key_check').fetchall())
    result={'passed':all(c['passed'] for c in checks),'count':len(checks),'checks':checks,'binary_sha256':hashlib.sha256(binary.read_bytes()).hexdigest(),'runtime':json.loads(subprocess.check_output([str(binary),'version-info'])),'scanner':{k:v for k,v in scanner.items() if k!='endpoint'},'scope':'temporary synthetic data; two loopback processes; real AV worker and immutable clean artifact; bounded mock INSTREAM peer, not an actual malware engine; no production credentials or writes'}
    a.output.write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2));return 0 if result['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
