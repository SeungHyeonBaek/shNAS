#!/usr/bin/env python3
import base64, contextlib, hashlib, hmac, json, os, shutil, subprocess, sys, tempfile, time
from pathlib import Path
from urllib.parse import quote
from parity import REPO, SECRET, USERNAME, PASSWORD, free_port, env_for, create_fixture, wait_health, request, request_binary, cookies, strip_dynamic, assert_eq, terminate, rust_cmd

KEY=bytes(range(32))
KEYRING=json.dumps({"1":base64.b64encode(KEY).decode()})

def controlled_env(root,port):
    env=env_for(root,port)
    env.update({"NAS_TOTP_KEYRING":KEYRING,"NAS_TOTP_ACTIVE_KEY_VERSION":"1"})
    return env

def totp(secret_b32):
    raw=base64.b32decode(secret_b32 + '='*((8-len(secret_b32)%8)%8))
    counter=int(time.time())//30
    digest=hmac.new(raw,counter.to_bytes(8,'big'),hashlib.sha1).digest();off=digest[-1]&15
    return str((int.from_bytes(digest[off:off+4],'big')&0x7fffffff)%1000000).zfill(6)

def stable_items(body):
    result=[]
    for x in body.get('items',[]):
        result.append({k:v for k,v in x.items() if k not in {'modified','revision','accessed'}})
    return result

def run_contract(py_port,rs_port,uid,py_root,rs_root):
    pl=request(py_port,'POST','/api/v2/login',{'username':USERNAME,'password':PASSWORD});rl=request(rs_port,'POST','/api/v2/login',{'username':USERNAME,'password':PASSWORD})
    pc,rc=cookies(pl[2]),cookies(rl[2]);pcs,rcs=pl[1]['csrf'],rl[1]['csrf'];ph={'Cookie':pc,'X-CSRF-Token':pcs};rh={'Cookie':rc,'X-CSRF-Token':rcs};pg={'Cookie':pc};rg={'Cookie':rc}

    for path,label in [('/api/v2/security/policy','security policy'),('/api/v2/security/status','security status'),('/api/v2/notifications/config','notification default'),('/api/v2/me/privacy','privacy'),('/api/v2/me/dav-password','dav status'),('/api/v2/shared/policy','shared policy')]:
        p=request(py_port,'GET',path,headers=pg);r=request(rs_port,'GET',path,headers=rg);assert_eq(label+' status',p[0],r[0]);assert_eq(label+' dto',strip_dynamic(p[1]),strip_dynamic(r[1]))

    profile={'display_name':'Parity Admin','email':'parity@example.com','timezone':'Asia/Seoul','locale':'ko'}
    p=request(py_port,'POST','/api/v2/me/profile',profile,ph);r=request(rs_port,'POST','/api/v2/me/profile',profile,rh);assert_eq('profile status',p[0],r[0]);assert_eq('profile dto',strip_dynamic(p[1]),strip_dynamic(r[1]))
    p=request(py_port,'POST','/api/v2/me/privacy',{'v':1,'enabled':True},ph);r=request(rs_port,'POST','/api/v2/me/privacy',{'v':1,'enabled':True},rh);assert_eq('privacy update status',p[0],r[0]);assert_eq('privacy update dto',strip_dynamic(p[1]),strip_dynamic(r[1]))

    notif={'v':1,'enabled':True,'provider':{'kind':'webhook','destination_env':'TEST_WEBHOOK_URL'}}
    p=request(py_port,'POST','/api/v2/notifications/config',notif,ph);r=request(rs_port,'POST','/api/v2/notifications/config',notif,rh);assert_eq('notification update status',p[0],r[0]);assert_eq('notification update dto',strip_dynamic(p[1]),strip_dynamic(r[1]))

    meta={'scope':'home','tags':['parity','alpha'],'favorite':True}
    p=request(py_port,'PATCH','/api/v2/files/'+quote('alpha.txt',safe=''),meta,ph);r=request(rs_port,'PATCH','/api/v2/files/'+quote('alpha.txt',safe=''),meta,rh);assert_eq('metadata status',p[0],r[0]);assert_eq('metadata dto',strip_dynamic(p[1]),strip_dynamic(r[1]))
    for path,label in [('/api/v2/search?scope=home&q=alpha','search'),('/api/v2/search?scope=home&q=alpha&tag=parity&favorite=1','search filter'),('/api/v2/tags?scope=home','tags'),('/api/v2/recent?scope=home&limit=10','recent'),('/api/v2/dashboard?scope=home','dashboard'),('/api/v2/files/duplicates?scope=home','duplicates')]:
        p=request(py_port,'GET',path,headers=pg);r=request(rs_port,'GET',path,headers=rg);assert_eq(label+' status',p[0],r[0])
        if label=='dashboard':
            assert_eq(label+' scope',p[1]['scope'],r[1]['scope']);assert_eq(label+' recent',stable_items({'items':p[1]['recent']}),stable_items({'items':r[1]['recent']}))
        elif label=='duplicates':
            norm=lambda b: sorted([{'size':g['size'],'count':g['count'],'reclaimable':g['reclaimable'],'paths':sorted(g['paths'])} for g in b['groups']],key=lambda g:g['paths'])
            assert_eq(label+' groups',norm(p[1]),norm(r[1]))
        elif 'items' in p[1]: assert_eq(label+' items',stable_items(p[1]),stable_items(r[1]))
        else: assert_eq(label+' dto',strip_dynamic(p[1]),strip_dynamic(r[1]))

    # group / team-folder lifecycle. IDs differ, feed each server its own id.
    pgc=request(py_port,'POST','/api/v2/groups',{'v':1,'name':'Parity Group'},ph);rgc=request(rs_port,'POST','/api/v2/groups',{'v':1,'name':'Parity Group'},rh);assert_eq('group create status',pgc[0],rgc[0]);pgi,rgi=pgc[1]['id'],rgc[1]['id']
    p=request(py_port,'POST','/api/v2/groups/members',{'v':1,'group_id':pgi,'user_id':uid,'member':True},ph);r=request(rs_port,'POST','/api/v2/groups/members',{'v':1,'group_id':rgi,'user_id':uid,'member':True},rh);assert_eq('group member status',p[0],r[0])
    pfc=request(py_port,'POST','/api/v2/folders',{'v':1,'name':'Parity Team'},ph);rfc=request(rs_port,'POST','/api/v2/folders',{'v':1,'name':'Parity Team'},rh);assert_eq('folder create status',pfc[0],rfc[0]);pfi,rfi=pfc[1]['id'],rfc[1]['id']
    p=request(py_port,'POST','/api/v2/folders/grant',{'v':1,'folder_id':pfi,'subject_kind':'group','subject_id':pgi,'access':'write'},ph);r=request(rs_port,'POST','/api/v2/folders/grant',{'v':1,'folder_id':rfi,'subject_kind':'group','subject_id':rgi,'access':'write'},rh);assert_eq('folder grant status',p[0],r[0])
    p=request(py_port,'POST','/api/v2/folders/quota',{'v':1,'folder_id':pfi,'quota_bytes':1048576},ph);r=request(rs_port,'POST','/api/v2/folders/quota',{'v':1,'folder_id':rfi,'quota_bytes':1048576},rh);assert_eq('folder quota status',p[0],r[0]);assert_eq('folder quota bytes',p[1]['quota_bytes'],r[1]['quota_bytes'])
    for path,label in [('/api/v2/directory','directory'),('/api/v2/groups','groups'),('/api/v2/folders','folders'),('/api/v2/admin/groups','admin groups'),('/api/v2/admin/folders','admin folders')]:
        p=request(py_port,'GET',path,headers=pg);r=request(rs_port,'GET',path,headers=rg);assert_eq(label+' status',p[0],r[0])
        # Compare names/access, not random IDs.
        if 'groups' in p[1]: assert_eq(label+' names',[(x['name'],len(x.get('members',[]))) for x in p[1]['groups']],[(x['name'],len(x.get('members',[]))) for x in r[1]['groups']])
        elif 'folders' in p[1]: assert_eq(label+' names',[(x['name'],x.get('quota_bytes'),x.get('access')) for x in p[1]['folders']],[(x['name'],x.get('quota_bytes'),x.get('access')) for x in r[1]['folders']])
        else: assert_eq(label+' dto',strip_dynamic(p[1]),strip_dynamic(r[1]))

    # Session/device surfaces.
    for path,label in [('/api/v2/sessions','sessions'),('/api/v2/devices','devices')]:
        p=request(py_port,'GET',path,headers=pg);r=request(rs_port,'GET',path,headers=rg);assert_eq(label+' status',p[0],r[0]);key=label;assert_eq(label+' count',len(p[1][key]),len(r[1][key]));assert_eq(label+' current',sum(bool(x.get('current')) for x in p[1][key]),sum(bool(x.get('current')) for x in r[1][key]))

    # Admin config surfaces.
    for path,label in [('/api/v2/admin/features','features'),('/api/v2/admin/retention','retention'),('/api/v2/admin/users','admin users'),('/api/v2/admin/security-advisor','advisor')]:
        p=request(py_port,'GET',path,headers=pg);r=request(rs_port,'GET',path,headers=rg);assert_eq(label+' status',p[0],r[0])
        if label=='features': assert_eq(label+' dto',strip_dynamic(p[1]),strip_dynamic(r[1]))
        elif label=='admin users': assert_eq(label+' names',[(x['username'],x['role'],x['state']) for x in p[1]['users']],[(x['username'],x['role'],x['state']) for x in r[1]['users']])
        elif label=='advisor': assert_eq(label+' findings',[(x['code'],x['severity']) for x in p[1]['findings']],[(x['code'],x['severity']) for x in r[1]['findings']])
        else: assert_eq(label+' policy',p[1]['policy'],r[1]['policy'])
    p=request(py_port,'POST','/api/v2/admin/features',{'name':'dedupe','enabled':True},ph);r=request(rs_port,'POST','/api/v2/admin/features',{'name':'dedupe','enabled':True},rh);assert_eq('feature toggle status',p[0],r[0]);assert_eq('feature toggle dto',strip_dynamic(p[1]),strip_dynamic(r[1]))
    p=request(py_port,'POST','/api/v2/admin/retention',{'v':1,'trash_days':7,'version_keep':4,'version_days':15},ph);r=request(rs_port,'POST','/api/v2/admin/retention',{'v':1,'trash_days':7,'version_keep':4,'version_days':15},rh);assert_eq('retention update status',p[0],r[0]);assert_eq('retention update policy',p[1]['policy'],r[1]['policy'])

    # DAV one-time password is random; verify shape + issued state and verifier compatibility indirectly.
    p=request(py_port,'POST','/api/v2/me/dav-password',{'v':1},ph);r=request(rs_port,'POST','/api/v2/me/dav-password',{'v':1},rh);assert_eq('dav issue status',p[0],r[0]);assert_eq('dav username',p[1]['username'],r[1]['username']);assert bool(p[1]['password']) and bool(r[1]['password']);print('PASS dav secret shape')
    p=request(py_port,'GET','/api/v2/me/dav-password',headers=pg);r=request(rs_port,'GET','/api/v2/me/dav-password',headers=rg);assert_eq('dav issued status',p[0],r[0]);assert_eq('dav issued bool',p[1]['issued'],r[1]['issued'])

    # TOTP enrol/confirm. Each server gets its own random secret and live code.
    pe=request(py_port,'POST','/api/v2/security/totp/enroll',{},ph);re=request(rs_port,'POST','/api/v2/security/totp/enroll',{},rh);assert_eq('totp enroll status',pe[0],re[0]);assert bool(pe[1]['secret']) and bool(re[1]['secret']);print('PASS totp secret shape')
    p=request(py_port,'POST','/api/v2/security/totp/confirm',{'code':totp(pe[1]['secret'])},ph);r=request(rs_port,'POST','/api/v2/security/totp/confirm',{'code':totp(re[1]['secret'])},rh);assert_eq('totp confirm status',p[0],r[0]);assert_eq('totp confirm enabled',p[1]['enabled'],r[1]['enabled']);assert_eq('recovery count',len(p[1]['recovery_codes']),len(r[1]['recovery_codes']))

    # Delete team/group at end.
    p=request_binary(py_port,'DELETE',f'/api/v2/folders/{pfi}?force=1',b'',ph);r=request_binary(rs_port,'DELETE',f'/api/v2/folders/{rfi}?force=1',b'',rh);assert_eq('folder delete status',p[0],r[0])
    p=request_binary(py_port,'DELETE',f'/api/v2/groups/{pgi}',b'',ph);r=request_binary(rs_port,'DELETE',f'/api/v2/groups/{rgi}',b'',rh);assert_eq('group delete status',p[0],r[0])


def main():
    pp=rp=None;name=f'shnas-rust-control-{os.getpid()}'
    with tempfile.TemporaryDirectory(prefix='shnas-rust-control-') as temp:
        base=Path(temp)/'base';base.mkdir();uid=create_fixture(base);home=base/'homes'/uid
        payload=bytes((i*11+7)%256 for i in range(8192));(home/'dup-a.bin').write_bytes(payload);(home/'dup-b.bin').write_bytes(payload)
        pyroot,rsroot=Path(temp)/'python',Path(temp)/'rust';shutil.copytree(base,pyroot,copy_function=shutil.copy2);shutil.copytree(base,rsroot,copy_function=shutil.copy2)
        pport,rport=free_port(),free_port();pp=subprocess.Popen([sys.executable,str(REPO/'server.py')],cwd=REPO,env=controlled_env(pyroot,pport),stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        cmd=['sudo','-n','docker','run','--rm','--name',name,'--network','host','--user',f'{os.getuid()}:{os.getgid()}','-v',f'{rsroot}:/data','-e','NAS_ROOT=/data','-e','NAS_DB=/data/.shnas.db','-e','NAS_HOST=127.0.0.1','-e',f'NAS_PORT={rport}','-e',f'NAS_SECRET={SECRET}','-e','NAS_FEATURE_RESUMABLE_UPLOAD=1','-e','NAS_FEATURE_WEBDAV=1','-e',f'NAS_TOTP_KEYRING={KEYRING}','-e','NAS_TOTP_ACTIVE_KEY_VERSION=1','shnas-rust:test','shnas','server']
        rp=subprocess.Popen(cmd,cwd=REPO,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        try:wait_health(pport);wait_health(rport);run_contract(pport,rport,uid,pyroot,rsroot)
        finally:terminate(pp);terminate(rp);subprocess.run(['sudo','-n','docker','rm','-f',name],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    print('PARITY CONTROL PASS')
if __name__=='__main__':main()
