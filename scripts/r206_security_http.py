#!/usr/bin/env python3
"""Security regressions against a disposable local process, never production."""
from __future__ import annotations
import argparse
import json
from pathlib import Path
import socket
import sqlite3
import tempfile
import time
from r205_foundation_http import Client, PASSWORD, server, verifier


def main() -> None:
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary',required=True,type=Path)
    parser.add_argument('--web',required=True,type=Path)
    parser.add_argument('--output',type=Path)
    args=parser.parse_args();binary=args.binary.resolve();web=args.web.resolve();checks=[]
    with socket.socket() as listener:
        listener.bind(('127.0.0.1',0));port=listener.getsockname()[1]
    with tempfile.TemporaryDirectory(prefix='shnas-r206-isolated-') as tmp:
        root=Path(tmp)/'data';root.mkdir()
        with server(binary,root,web,port):
            pass
        with sqlite3.connect(root/'.shnas.db') as conn:
            for name in ['fixtureuser','rateuser']:
                conn.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,must_change_password) VALUES(?,?, 'user',?,1048576,'active',?,0)",(name,name,verifier(),int(time.time())))
                (root/'homes'/name).mkdir(parents=True,exist_ok=True)
        with server(binary,root,web,port) as client:
            signup_password='Long-Blue-River!875'
            receipts=[];elapsed=[]
            for name in ['fixtureuser','FRESH-person','fresh-PERSON']:
                began=time.monotonic()
                status,body=client.request('POST','/api/v2/signup',{'v':1,'username':name,'password':signup_password})
                elapsed.append(round(1000*(time.monotonic()-began),2))
                assert status==201,(status,body)
                assert body['state']=='pending' and len(body['id'])==32
                receipts.append({k:v for k,v in body.items() if k not in ['id','request_id']})
            assert receipts[0]==receipts[1]==receipts[2]
            with sqlite3.connect(root/'.shnas.db') as conn:
                assert conn.execute('SELECT count(*) FROM signup_requests').fetchone()[0]==1
            checks.append('signup-existing-new-and-pending-have-identical-public-shape')
            checks.append('signup-case-variants-do-not-create-duplicates')
            for payload in [{'unknown':1},{'username':[]},['invalid'],None]:
                status,body=client.request('POST','/api/v2/ldap/login',payload if payload is not None else {},headers={'Content-Type':'application/json'})
                assert status==403,(status,body)
                assert body['error']['code']=='ldap-disabled'
                assert 'totpCode' not in json.dumps(body)
            status,body=client.request('POST','/api/v2/ldap/login',data=b'{invalid',headers={'Content-Type':'application/json'})
            assert status==403 and body['error']['code']=='ldap-disabled'
            checks.append('disabled-ldap-never-exposes-deserializer-schema')
            for payload in [{'username':{}},{'password':[]}]:
                status,body=client.request('POST','/api/v2/login',payload)
                assert status==400 and body['error']['code']=='invalid-login-request',(status,body)
            checks.append('malformed-login-has-generic-json-error')
            user=Client(client.base);user.login('fixtureuser')
            status,body=user.request('GET','/api/v2/me');assert status==200,(status,body)
            checks.append('normal-password-login-and-session-still-work')
            for path in ['..x','a/./b']:
                status,body=user.request('GET','/api/v2/files/list?scope=home&path='+path)
                raw=json.dumps(body)
                assert status>=400,(status,body)
                assert 'os error' not in raw and '/data/' not in raw and 'SELECT ' not in raw,raw
            checks.append('filesystem-errors-do-not-disclose-native-diagnostics')
            for n in range(1,11):
                status,body=client.request('POST','/api/v2/login',{'username':' RateUser ' if n%2 else 'RATEUSER','password':'not-the-fixture-password'},headers={'CF-Connecting-IP':f'198.51.100.{n}'})
                assert status==401,(n,status,body)
            status,body=client.request('POST','/api/v2/login',{'username':'rateuser','password':'not-the-fixture-password'},headers={'CF-Connecting-IP':'203.0.113.77'})
            assert status==429,(status,body)
            checks.append('account-budget-cannot-be-reset-by-ip-or-case-rotation')
            for n in range(30):
                status,body=client.request('POST','/api/v2/login',{'username':f'nonexistent-fixture-{n}','password':'unrelated-password'},headers={'CF-Connecting-IP':'192.0.2.99'})
                assert status==401,(n,status,body)
            status,body=client.request('POST','/api/v2/login',{'username':'one-more-name','password':'unrelated-password'},headers={'CF-Connecting-IP':'192.0.2.99'})
            assert status==429,(status,body)
            checks.append('ip-budget-cannot-be-reset-by-username-rotation')
        with server(binary,root,web,port) as client:
            status,body=client.request('POST','/api/v2/login',{'username':'rateuser','password':'unrelated-password'},headers={'CF-Connecting-IP':'203.0.113.88'})
            assert status==429,(status,body)
            status,body=client.request('POST','/api/v2/login',{'username':'after-restart','password':'unrelated-password'},headers={'CF-Connecting-IP':'192.0.2.99'})
            assert status==429,(status,body)
            checks.append('account-and-ip-budgets-survive-server-restart')
    result={'passed':True,'count':len(checks),'checks':checks,'signup_observed_ms':elapsed,'scope':'disposable-fixture-only'}
    text=json.dumps(result,ensure_ascii=False,indent=2)
    if args.output:
        args.output.parent.mkdir(parents=True,exist_ok=True);args.output.write_text(text+'\n')
    print(text)


if __name__=='__main__':
    main()
