#!/usr/bin/env python3
"""Recovery evidence and drill transaction contracts on disposable local fixtures."""
from pathlib import Path
import argparse,hashlib,json,sqlite3,tempfile,time,socket,concurrent.futures,statistics
import r203_http_regression as f

def freeport():
    with socket.socket() as s:s.bind(('127.0.0.1',0));return s.getsockname()[1]
def main():
    p=argparse.ArgumentParser();p.add_argument('--binary',type=Path,required=True);p.add_argument('--web',type=Path,required=True);p.add_argument('--output',type=Path,required=True);a=p.parse_args();binary=a.binary.resolve();web=a.web.resolve();checks=[]
    def check(n,ok,detail=None):checks.append({'name':n,'passed':bool(ok),'detail':detail})
    with tempfile.TemporaryDirectory(prefix='shnas-qa11-recovery-') as temp:
        root=Path(temp)/'data';root.mkdir();port=freeport();database=root/'.shnas.db'
        with f.server(binary,root,web,port):pass
        with sqlite3.connect(database) as db:
            for user,role in [('qa11-admin','admin'),('qa11-user','user')]:
                db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,?,?,1073741824,'active',?,0,0)",(user,user,role,f.verifier(),int(time.time())))
                (root/'homes'/user).mkdir(parents=True,exist_ok=True)
        def sql(s,args=()):
            with sqlite3.connect(database) as db:return db.execute(s,args).fetchall()
        def seed():
            now=int(time.time());target='file://'+str(Path(temp)/'synthetic-backup')
            with sqlite3.connect(database) as db:
                db.execute("INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,next_run,created,created_by,repository_id,source_owner_id,deleted,last_state) VALUES('schedule','home',?,3600,2,1,?,?,'qa11-admin','repo','qa11-admin',0,'succeeded')",(target,now+3600,now))
                db.execute("INSERT INTO backup_runs(id,schedule_id,scope,target,state,started,finished,repository_id,snapshot_id,source_owner_id,files,logical_bytes,format_version,pruned) VALUES('run','schedule','home',?,'succeeded',?,?,'repo','snapshot','qa11-admin',2,20,3,0)",(target,now-100,now-90))
            return now,target
        with f.server(binary,root,web,port) as anon:
            admin=f.Client(anon.base);admin.login('qa11-admin');user=f.Client(anon.base);user.login('qa11-user')
            route='/api/v2/admin/recovery-evidence'
            check('anonymous-report-denied',anon.request('GET',route)[0]==401)
            check('nonadmin-report-denied',user.request('GET',route)[0]==403)
            code,empty=admin.request('GET',route);check('no-schedules-is-not-configured',code==200 and empty.get('status')=='not-configured')
            now,target=seed();before=sql('SELECT count(*) FROM audit_log');_,e=admin.request('GET',route)
            check('report-is-read-only',sql('SELECT count(*) FROM audit_log')==before and sql('SELECT count(*) FROM backup_restore_drills')==[(0,)])
            check('report-disclaims-remote-verification',e.get('remote_checked') is False and e.get('evidence_source')=='local-catalog')
            check('backup-only-is-not-restore-tested',e['summary']['unverified']==1 and e['schedules'][0]['restore_test'] is None)
            body={'v':1,'target':target,'snapshot_id':'snapshot'}
            csrf=admin.csrf;admin.csrf='';check('drill-csrf-required',admin.request('POST','/api/v2/admin/backups/drill',body)[0]==403);admin.csrf=csrf
            check('nonadmin-drill-denied',user.request('POST','/api/v2/admin/backups/drill',body)[0]==403)
            clients=[]
            for _ in range(4):c=f.Client(anon.base);c.login('qa11-admin');clients.append(c)
            with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:results=list(pool.map(lambda c:c.request('POST','/api/v2/admin/backups/drill',body),clients))
            check('four-concurrent-drills-share-one-job',all(code==202 for code,_ in results) and len({x['id'] for _,x in results})==1)
            check('deduplicated-drill-has-one-audit',sql("SELECT count(*) FROM audit_log WHERE action='backup.drill.queued'")==[(1,)])
            check('only-one-active-drill',sql("SELECT count(*) FROM backup_restore_drills WHERE state IN ('queued','running')")==[(1,)])
            sql("UPDATE backup_restore_drills SET state='succeeded',created=?,started=?,finished=?,files=2,logical_bytes=20,format_version=3,verify_ms=1,restore_ms=2,rto_ms=3",(now-80,now-79,now-70))
            _,e=admin.request('GET',route);check('exact-restore-evidence-counted',e['summary']['latest_tested']==1 and e['schedules'][0]['latest_backup_tested'] is True)
            sql("UPDATE backup_restore_drills SET repository_id='different'");_,e=admin.request('GET',route);check('wrong-repository-proof-rejected',e['schedules'][0]['restore_test'] is None)
            sql("UPDATE backup_restore_drills SET repository_id='repo',restore_ms=NULL");_,e=admin.request('GET',route);check('incomplete-success-not-proof',e['schedules'][0]['restore_test'] is None)
            sql("UPDATE backup_restore_drills SET restore_ms=2");sql("UPDATE backup_runs SET pruned=1")
            _,e=admin.request('GET',route);check('pruned-backup-and-proof-excluded',e['summary']['missing']==1 and e['schedules'][0]['restore_test'] is None)
            _,ready=admin.request('GET','/api/v2/admin/readiness');check('readiness-uses-retained-recovery-points',ready['backups']['stale']==1 and ready['backups']['last_success'] is None)
            code,rejected=admin.request('POST','/api/v2/admin/backups/drill',body);check('pruned-snapshot-drill-rejected',code==400 and 'backup-snapshot-not-cataloged' in json.dumps(rejected))
            sql('UPDATE backup_runs SET pruned=0')
            sql("CREATE TRIGGER fail_drill_audit BEFORE INSERT ON audit_log WHEN NEW.action='backup.drill.queued' BEGIN SELECT RAISE(ABORT,'qa11-synthetic-audit-failure'); END")
            count=sql('SELECT count(*) FROM backup_restore_drills');code,res=admin.request('POST','/api/v2/admin/backups/drill',body);check('audit-failure-leaves-no-new-drill',code>=400 and sql('SELECT count(*) FROM backup_restore_drills')==count)
            sql('DROP TRIGGER fail_drill_audit')
            sql("CREATE TRIGGER fail_restore_audit BEFORE INSERT ON audit_log WHEN NEW.action='backup.restore.verify' BEGIN SELECT RAISE(ABORT,'qa11-synthetic-audit-failure'); END")
            code,res=admin.request('POST','/api/v2/admin/backups/restore',{**body,'mode':'verify'});check('audit-failure-leaves-no-restore-request',code>=400 and sql('SELECT count(*) FROM restore_requests')==[(0,)])
            sql('DROP TRIGGER fail_restore_audit')
            sql("UPDATE backup_schedules SET last_state='failed'")
            sql("INSERT INTO backup_runs(id,schedule_id,scope,target,state,started,finished,repository_id,snapshot_id,source_owner_id,detail) VALUES('failed','schedule','home',?,'failed',?,?,'repo','failed-snapshot','qa11-admin','backup-auth-required: TOKEN-SHOULD-NOT-LEAK')",(target,now-10,now-5))
            _,e=admin.request('GET',route);check('remediation-is-safe-and-actionable',e['schedules'][0]['next_action']=='reauthorize-backup-target' and 'TOKEN-SHOULD-NOT-LEAK' not in json.dumps(e) and target not in json.dumps(e))
            with sqlite3.connect(database) as db:
                for i in range(32):
                    db.execute("INSERT INTO backup_restore_drills(id,schedule_id,repository_id,target,snapshot_id,scope,source_owner_id,backup_finished,state,created,updated) VALUES(?,'schedule','repo',?,?,'home','qa11-admin',?,'queued',?,?)",('bounded-'+str(i),target,'different-'+str(i),now-90,now,now))
            before_count=sql('SELECT count(*) FROM backup_restore_drills');before_audit=sql('SELECT count(*) FROM audit_log')
            code,res=admin.request('POST','/api/v2/admin/backups/drill',body)
            check('full-drill-queue-rejected',code==400 and 'backup-drill-queue-full' in json.dumps(res))
            check('queue-rejection-has-no-write-side-effects',sql('SELECT count(*) FROM backup_restore_drills')==before_count and sql('SELECT count(*) FROM audit_log')==before_audit)
            durations=[]
            for _ in range(50):
                start=time.perf_counter();code,_=admin.request('GET',route);durations.append((time.perf_counter()-start)*1000);assert code==200
            check('repeated-read-only-report-succeeds',len(durations)==50)
        check('fixture-db-integrity',sql('PRAGMA quick_check')==[('ok',)] and not sql('PRAGMA foreign_key_check'))
    result={'passed':all(x['passed'] for x in checks),'count':len(checks),'checks':checks,'binary_sha256':hashlib.sha256(binary.read_bytes()).hexdigest(),'report_latency_sample':{'requests':50,'median_ms':statistics.median(durations),'max_ms':max(durations),'scope':'one synthetic schedule, sequential loopback, not a comparative benchmark'}}
    a.output.write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2));return 0 if result['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
