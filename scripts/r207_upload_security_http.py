#!/usr/bin/env python3
"""Bounded upload regression using a fresh loopback process and disposable DB only."""
import argparse, hashlib, json, socket, sqlite3, tempfile, time, urllib.request
from pathlib import Path
from r205_foundation_http import Client, server, verifier

def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--binary',required=True,type=Path);p.add_argument('--web',required=True,type=Path);p.add_argument('--output',type=Path);args=p.parse_args()
    binary=args.binary.resolve();web=args.web.resolve();checks=[]
    with socket.socket() as sock:sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
    with tempfile.TemporaryDirectory(prefix='shnas-r207-fixture-') as td:
        root=Path(td)/'data';root.mkdir()
        with server(binary,root,web,port,extra_env={'NAS_HTTP_OFFLOAD_FILES':'0','NAS_DIRECT_DOWNLOAD':'1'}):pass
        with sqlite3.connect(root/'.shnas.db') as conn:
            for ident,guest in [('test-guest',1),('fixture-user',0),('capacity-owner',0)]:
                conn.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,'user',?,104857600,'active',?,?,0)",(ident,'guest' if guest else ident,verifier(),int(time.time()),guest))
                (root/'homes'/ident).mkdir(parents=True,exist_ok=True)
            conn.execute("INSERT INTO settings(name,value) VALUES('guest_access','1') ON CONFLICT(name) DO UPDATE SET value='1'")
            conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='resumable_upload'")
        (root/'shared').mkdir(exist_ok=True)
        with server(binary,root,web,port,extra_env={'NAS_HTTP_OFFLOAD_FILES':'0','NAS_DIRECT_DOWNLOAD':'1'}) as anonymous:
            def visitor(instance):
                c=Client(anonymous.base);status,body=c.request('POST','/api/v2/guest',{},headers={'X-NAS-Client-Instance':instance});assert status==200,(status,body);c.csrf=body['csrf'];return c
            a=visitor('r207-client-a-fixture');b=visitor('r207-client-b-fixture')
            def dto(name,key,path='r207',parallel=False):
                v={'v':1,'scope':'shared','path':path,'name':name,'total_bytes':4,'idempotency_key':key,'guest_file_password':'3141'}
                if parallel:v['part_size']=4*1024*1024
                return v
            status,cap=a.request('POST','/api/v2/upload-token',{'v':1});assert status==200 and cap.get('v')==1 and cap.get('enabled') is False;checks.append('direct-capability-disabled-in-backend')
            status,_=anonymous.request('GET','/api/v2/uploads/resumable/item',headers={'Authorization':'Bearer u1.fixture.invalid'});assert status==401;checks.append('retired-upload-bearer-rejected')
            first=dto('plain.txt','same-key');status,created=a.request('POST','/api/v2/uploads/resumable',first);assert status==201,(status,created);ident=created['id']
            assert a.request('POST','/api/v2/uploads/resumable',first)[1]['id']==ident
            assert b.request('GET','/api/v2/uploads/resumable?idempotency_key=same-key')[1]['found'] is False
            assert b.request('GET','/api/v2/uploads/resumable/'+ident)[0]==404
            assert b.request('DELETE','/api/v2/uploads/resumable/'+ident)[0]==404
            assert b.request('POST','/api/v2/uploads/resumable/complete',{'v':1,'id':ident})[0]==404
            assert b.request('POST','/api/v2/uploads/resumable',first)[0]==409
            headers={'Content-Type':'application/octet-stream','Content-Range':'bytes 0-3/4'}
            assert b.request('PUT','/api/v2/uploads/resumable/'+ident,data=b'evil',headers=headers)[0]==404
            checks.append('guest-session-isolation-status-lookup-put-complete-cancel-reclaim')
            assert a.request('PUT','/api/v2/uploads/resumable/'+ident,data=b'safe',headers=headers)[0]==200
            status,done=a.request('POST','/api/v2/uploads/resumable/complete',{'v':1,'id':ident});assert status==201,(status,done)
            assert (root/'shared'/done['path']).read_bytes()==b'safe'
            status,ticket=a.request('POST','/api/v2/files/download-ticket',{'v':1,'scope':'shared','path':done['path']});assert status==200,(status,ticket)
            url=ticket.get('url') or ticket.get('download_url');assert isinstance(url,str) and url.startswith('/'),ticket
            with a.opener.open(a.base+url,timeout=10) as response:assert response.read()==b'safe'
            checks.append('plain-upload-complete-and-ticket-download-integrity')
            status,parallel=a.request('POST','/api/v2/uploads/resumable',dto('parallel.txt','parallel',parallel=True));assert status==201
            ident=parallel['id'];assert b.request('PUT','/api/v2/uploads/resumable/'+ident+'?part=0',data=b'evil',headers=headers)[0]==404
            assert a.request('PUT','/api/v2/uploads/resumable/'+ident+'?part=0',data=b'part',headers=headers)[0]==200
            status,done=a.request('POST','/api/v2/uploads/resumable/complete',{'v':1,'id':ident});assert status==201,(status,done);assert (root/'shared'/done['path']).read_bytes()==b'part';checks.append('parallel-upload-integrity-and-session-isolation')
            ids=[]
            for i in range(8):
                status,created=a.request('POST','/api/v2/uploads/resumable',dto(f'pending-{i}.txt',f'pending-{i}'));assert status==201,(status,created);ids.append(created['id'])
            denied=dto('denied.txt','denied','must-not-exist/nested');status,body=a.request('POST','/api/v2/uploads/resumable',denied)
            assert status==429 and body['error']['code']=='upload-capacity-exceeded',(status,body);assert not (root/'shared/must-not-exist').exists();checks.append('eight-active-guest-uploads-and-no-denied-directory-side-effect')
            assert a.request('DELETE','/api/v2/uploads/resumable/'+ids[0])[0]==200
            assert a.request('POST','/api/v2/uploads/resumable',denied)[0]==201;checks.append('cancel-releases-session-capacity')
            assert b.request('POST','/api/v2/uploads/resumable',dto('b.txt','same-key'))[0]==201;checks.append('idempotency-keys-isolated-between-guest-sessions')
            c=Client(anonymous.base);c.login('fixture-user')
            def ordinary(name):return {'v':1,'scope':'home','path':'','name':name,'total_bytes':4}
            now=int(time.time())
            with sqlite3.connect(root/'.shnas.db') as conn:
                for i in range(32):conn.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated) VALUES(?,'fixture-user','home','',?,4,0,'created',?,?,?)",(f'fixture-owned-{i}',f'owned-{i}',now+3600,now,now))
            assert c.request('POST','/api/v2/uploads/resumable',ordinary('over-user'))[0]==429;checks.append('registered-user-32-active-bound')
            with sqlite3.connect(root/'.shnas.db') as conn:
                conn.execute("UPDATE upload_sessions SET state='revoked' WHERE owner_id='fixture-user'")
                guest_id=conn.execute("SELECT id FROM users WHERE guest=1").fetchone()[0]
                count=conn.execute("SELECT COUNT(*) FROM upload_sessions WHERE owner_id=? AND state IN ('created','uploading')",(guest_id,)).fetchone()[0]
                for i in range(64-count):conn.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated) VALUES(?,?,'shared','seed',?,4,0,'created',?,?,?)",(f'fixture-guest-{i}',guest_id,f'guest-{i}',now+3600,now,now))
            assert b.request('POST','/api/v2/uploads/resumable',dto('over-guests','over-guests'))[0]==429;checks.append('guest-aggregate-64-active-bound')
            with sqlite3.connect(root/'.shnas.db') as conn:
                count=conn.execute("SELECT COUNT(*) FROM upload_sessions WHERE state IN ('created','uploading') AND expires>?",(now,)).fetchone()[0]
                for i in range(256-count):conn.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated) VALUES(?,'capacity-owner','home','',?,4,0,'created',?,?,?)",(f'fixture-global-{i}',f'global-{i}',now+3600,now,now))
            assert c.request('POST','/api/v2/uploads/resumable',ordinary('over-global'))[0]==429;checks.append('global-256-active-bound')
            with sqlite3.connect(root/'.shnas.db') as conn:assert conn.execute('PRAGMA quick_check').fetchone()[0]=='ok'
            checks.append('fixture-db-integrity')
    result={'passed':True,'count':len(checks),'checks':checks,'scope':'disposable-loopback-process-only','binary_sha256':hashlib.sha256(binary.read_bytes()).hexdigest()}
    text=json.dumps(result,indent=2);print(text)
    if args.output:args.output.write_text(text+'\n')
if __name__=='__main__':main()
