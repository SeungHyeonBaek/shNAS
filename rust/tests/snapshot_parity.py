#!/usr/bin/env python3
import os, shutil, subprocess, sys, tempfile
from pathlib import Path
from parity import REPO, SECRET, USERNAME, PASSWORD, free_port, env_for, create_fixture, wait_health, request, request_binary, cookies, assert_eq, terminate, rust_cmd

def norm_snapshots(body):
    return sorted([{k:x[k] for k in ('label','scope','files','bytes','state')} for x in body.get('snapshots',[])],key=lambda x:x['label'])
def norm_schedules(body):
    return sorted([{k:x.get(k) for k in ('scope','interval_seconds','keep_count','enabled','last_state')} for x in body.get('schedules',[])],key=lambda x:x['scope'])
def norm_backups(body):
    return sorted([{k:x.get(k) for k in ('scope','target','interval_seconds','keep_count','enabled','last_state')} for x in body.get('schedules',[])],key=lambda x:x['target'])

def run_contract(pp,rp,uid,pyroot,rsroot):
    pl=request(pp,'POST','/api/v2/login',{'username':USERNAME,'password':PASSWORD});rl=request(rp,'POST','/api/v2/login',{'username':USERNAME,'password':PASSWORD});pc,rc=cookies(pl[2]),cookies(rl[2]);ph={'Cookie':pc,'X-CSRF-Token':pl[1]['csrf']};rh={'Cookie':rc,'X-CSRF-Token':rl[1]['csrf']};pg={'Cookie':pc};rg={'Cookie':rc}
    p=request(pp,'GET','/api/v2/snapshots?scope=home',headers=pg);r=request(rp,'GET','/api/v2/snapshots?scope=home',headers=rg);assert_eq('snapshot empty status',p[0],r[0]);assert_eq('snapshot empty',norm_snapshots(p[1]),norm_snapshots(r[1]))
    p=request(pp,'POST','/api/v2/snapshots',{'v':1,'scope':'home','label':'Parity Base'},ph);r=request(rp,'POST','/api/v2/snapshots',{'v':1,'scope':'home','label':'Parity Base'},rh);assert_eq('snapshot create status',p[0],r[0]);psid,rsid=p[1]['id'],r[1]['id'];for_key=('label','scope','files','bytes','state');assert_eq('snapshot create dto',{k:p[1][k] for k in for_key},{k:r[1][k] for k in for_key})
    p=request(pp,'GET','/api/v2/snapshots?scope=home',headers=pg);r=request(rp,'GET','/api/v2/snapshots?scope=home',headers=rg);assert_eq('snapshot list',norm_snapshots(p[1]),norm_snapshots(r[1]))
    p=request(pp,'POST','/api/v2/snapshots/schedule',{'v':1,'scope':'home','interval_seconds':3600,'keep_count':3,'enabled':True},ph);r=request(rp,'POST','/api/v2/snapshots/schedule',{'v':1,'scope':'home','interval_seconds':3600,'keep_count':3,'enabled':True},rh);assert_eq('snapshot schedule status',p[0],r[0]);psch,rsch=p[1]['id'],r[1]['id'];assert_eq('snapshot schedule fields',{k:p[1][k] for k in ('scope','interval_seconds','keep_count','enabled')},{k:r[1][k] for k in ('scope','interval_seconds','keep_count','enabled')})
    # Change live files then restore the base snapshot. Restore creates a rollback snapshot.
    (pyroot/'homes'/uid/'alpha.txt').write_text('changed-python',encoding='utf-8');(rsroot/'homes'/uid/'alpha.txt').write_text('changed-rust',encoding='utf-8');(pyroot/'homes'/uid/'new-after.txt').write_text('new',encoding='utf-8');(rsroot/'homes'/uid/'new-after.txt').write_text('new',encoding='utf-8')
    p=request(pp,'POST','/api/v2/snapshots/restore',{'v':1,'id':psid},ph);r=request(rp,'POST','/api/v2/snapshots/restore',{'v':1,'id':rsid},rh);assert_eq('snapshot restore status',p[0],r[0]);assert_eq('snapshot restore files',p[1]['files'],r[1]['files']);assert_eq('snapshot restore bytes',p[1]['bytes'],r[1]['bytes']);assert_eq('snapshot restored alpha',(pyroot/'homes'/uid/'alpha.txt').read_bytes(),(rsroot/'homes'/uid/'alpha.txt').read_bytes());assert_eq('snapshot removed post file',(pyroot/'homes'/uid/'new-after.txt').exists(),(rsroot/'homes'/uid/'new-after.txt').exists())
    p=request(pp,'GET','/api/v2/snapshots?scope=home',headers=pg);r=request(rp,'GET','/api/v2/snapshots?scope=home',headers=rg);assert_eq('snapshot post restore count',len(p[1]['snapshots']),len(r[1]['snapshots']));assert_eq('snapshot schedule list',norm_schedules(p[1]),norm_schedules(r[1]))
    p=request_binary(pp,'DELETE',f'/api/v2/snapshots/schedule/{psch}',b'',ph);r=request_binary(rp,'DELETE',f'/api/v2/snapshots/schedule/{rsch}',b'',rh);assert_eq('snapshot schedule delete status',p[0],r[0]);assert_eq('snapshot schedule delete bool',p[1]['deleted'],r[1]['deleted'])
    p=request_binary(pp,'DELETE',f'/api/v2/snapshots/{psid}',b'',ph);r=request_binary(rp,'DELETE',f'/api/v2/snapshots/{rsid}',b'',rh);assert_eq('snapshot delete status',p[0],r[0]);assert_eq('snapshot delete bool',p[1]['deleted'],r[1]['deleted'])

    p=request(pp,'GET','/api/v2/admin/backups',headers=pg);r=request(rp,'GET','/api/v2/admin/backups',headers=rg);assert_eq('backup empty status',p[0],r[0]);assert_eq('backup empty schedules',norm_backups(p[1]),norm_backups(r[1]))
    body={'v':1,'scope':'home','target':'gdrive:parity','interval_seconds':3600,'keep_count':5};p=request(pp,'POST','/api/v2/admin/backups',body,ph);r=request(rp,'POST','/api/v2/admin/backups',body,rh);assert_eq('backup create status',p[0],r[0]);pbid,rbid=p[1]['id'],r[1]['id'];assert_eq('backup create fields',{k:p[1][k] for k in ('scope','target','interval_seconds','keep_count','enabled')},{k:r[1][k] for k in ('scope','target','interval_seconds','keep_count','enabled')})
    p=request(pp,'POST','/api/v2/admin/backups/toggle',{'v':1,'id':pbid,'enabled':False},ph);r=request(rp,'POST','/api/v2/admin/backups/toggle',{'v':1,'id':rbid,'enabled':False},rh);assert_eq('backup toggle off status',p[0],r[0]);assert_eq('backup toggle off',p[1]['enabled'],r[1]['enabled'])
    p=request(pp,'POST','/api/v2/admin/backups/run',{'v':1,'id':pbid},ph);r=request(rp,'POST','/api/v2/admin/backups/run',{'v':1,'id':rbid},rh);assert_eq('backup disabled run status',p[0],r[0])
    p=request(pp,'POST','/api/v2/admin/backups/toggle',{'v':1,'id':pbid,'enabled':True},ph);r=request(rp,'POST','/api/v2/admin/backups/toggle',{'v':1,'id':rbid,'enabled':True},rh);assert_eq('backup toggle on status',p[0],r[0])
    p=request(pp,'POST','/api/v2/admin/backups/run',{'v':1,'id':pbid},ph);r=request(rp,'POST','/api/v2/admin/backups/run',{'v':1,'id':rbid},rh);assert_eq('backup run status',p[0],r[0]);assert_eq('backup run state',p[1]['state'],r[1]['state'])
    p=request(pp,'POST','/api/v2/admin/backups/restore',{'v':1,'target':'gdrive:parity','snapshot_id':'snap-001','mode':'verify'},ph);r=request(rp,'POST','/api/v2/admin/backups/restore',{'v':1,'target':'gdrive:parity','snapshot_id':'snap-001','mode':'verify'},rh);assert_eq('restore request status',p[0],r[0]);assert_eq('restore request fields',{k:p[1][k] for k in ('target','snapshot_id','mode','state')},{k:r[1][k] for k in ('target','snapshot_id','mode','state')})
    p=request(pp,'GET','/api/v2/admin/backups',headers=pg);r=request(rp,'GET','/api/v2/admin/backups',headers=rg);assert_eq('backup list schedules',norm_backups(p[1]),norm_backups(r[1]));assert_eq('backup restore count',len(p[1]['restores']),len(r[1]['restores']))
    p=request_binary(pp,'DELETE',f'/api/v2/admin/backups/{pbid}',b'',ph);r=request_binary(rp,'DELETE',f'/api/v2/admin/backups/{rbid}',b'',rh);assert_eq('backup delete status',p[0],r[0])

def main():
    pp=rp=None;name=f'shnas-rust-snapshot-{os.getpid()}'
    with tempfile.TemporaryDirectory(prefix='shnas-rust-snapshot-') as temp:
        base=Path(temp)/'base';base.mkdir();uid=create_fixture(base);pyroot,rsroot=Path(temp)/'python',Path(temp)/'rust';shutil.copytree(base,pyroot,copy_function=shutil.copy2);shutil.copytree(base,rsroot,copy_function=shutil.copy2);pport,rport=free_port(),free_port();pp=subprocess.Popen([sys.executable,str(REPO/'server.py')],cwd=REPO,env=env_for(pyroot,pport),stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True);rp=subprocess.Popen(rust_cmd(name,rsroot,rport,{}),cwd=REPO,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        try:wait_health(pport);wait_health(rport);run_contract(pport,rport,uid,pyroot,rsroot)
        finally:terminate(pp);terminate(rp);subprocess.run(['sudo','-n','docker','rm','-f',name],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    print('PARITY SNAPSHOT PASS')
if __name__=='__main__':main()
