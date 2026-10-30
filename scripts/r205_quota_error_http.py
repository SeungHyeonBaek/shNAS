#!/usr/bin/env python3
"""Prove unavailable quota sources stay distinct from actual limits, in temp data."""
from pathlib import Path
import argparse,json,socket,sqlite3,tempfile,time
import r203_http_regression as fixture

def main():
 p=argparse.ArgumentParser();p.add_argument('--binary',type=Path,required=True);p.add_argument('--web',type=Path,required=True);p.add_argument('--output',type=Path,required=True);a=p.parse_args()
 checks=[]
 def record(name,passed,detail=None):checks.append({'name':name,'passed':bool(passed),'detail':detail})
 with tempfile.TemporaryDirectory(prefix='shnas-quota-errors-') as tmp:
  root=Path(tmp)/'data';root.mkdir()
  with socket.socket() as sock:sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
  with fixture.server(a.binary.resolve(),root,a.web.resolve(),port):pass
  with sqlite3.connect(root/'.shnas.db') as db:
   db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES('quota-user','quota-user','user',?,100,'active',?,0,0)",(fixture.verifier(),int(time.time())))
  home=root/'homes/quota-user';home.mkdir()
  with fixture.server(a.binary.resolve(),root,a.web.resolve(),port) as client:
   client.login('quota-user');status,_=client.request('PUT','/api/v2/files/upload?scope=home&path=&name=first',data=b'x'*40);record('initial-valid-write',status==201)
   vault=root/'.vaults';vault.mkdir(exist_ok=True);invalid=vault/'quota-user';invalid.write_bytes(b'not a directory')
   status,body=client.request('PUT','/api/v2/files/upload?scope=home&path=&name=unavailable',data=b'x')
   record('unavailable-source-is-503-not-quota-exhausted',status==503,{'status':status,'error':body.get('error') if isinstance(body,dict) else None})
   record('unavailable-source-does-not-publish-file',not (home/'unavailable').exists())
   invalid.rename(root/'invalid-vault-source-fixture');invalid.mkdir()
   status,_=client.request('PUT','/api/v2/files/upload?scope=home&path=&name=recovered',data=b'x'*40);record('valid-source-recovers-without-restart',status==201)
   status,_=client.request('PUT','/api/v2/files/upload?scope=home&path=&name=overquota',data=b'x'*30);record('real-quota-excess-still-507',status==507)
   record('refused-overquota-preserves-existing-bytes',(home/'first').read_bytes()==b'x'*40 and (home/'recovered').read_bytes()==b'x'*40 and not (home/'overquota').exists())
   with sqlite3.connect(root/'.shnas.db') as db:remaining=db.execute('SELECT count(*) FROM quota_reservations').fetchone()[0]
   record('no-reservation-leaks',remaining==0)
 result={'passed':all(c['passed'] for c in checks),'count':len(checks),'checks':checks,'data':'disposable synthetic process; no production root accepted'}
 a.output.write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2));return 0 if result['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
