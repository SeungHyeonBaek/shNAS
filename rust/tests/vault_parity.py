#!/usr/bin/env python3
import base64, hashlib, json, os, shutil, subprocess, sys, tempfile
from pathlib import Path
from parity import REPO, SECRET, USERNAME, PASSWORD, free_port, env_for, create_fixture, wait_health, request, request_binary, cookies, assert_eq, terminate, rust_cmd

def B(data):return base64.b64encode(data).decode()
def request_early(port,path,length,headers):
    import http.client
    conn=http.client.HTTPConnection("127.0.0.1",port,timeout=10);conn.putrequest("PUT",path)
    for k,v in {**headers,"Content-Length":str(length)}.items():conn.putheader(k,v)
    conn.endheaders();res=conn.getresponse();data=res.read();status=res.status;conn.close();return status,json.loads(data or b"{}")

def stable_listing(body):
    vaults=[]
    for v in body.get('vaults',[]):
        vaults.append({k:v[k] for k in ('name','salt','iterations','check_nonce','check_ciphertext','crypto_version','key_nonce','key_ciphertext')})
        vaults[-1]['items']=[{k:i[k] for k in ('id','name_nonce','name_ciphertext','plaintext_size','chunk_size','chunk_count','ciphertext_size','state','thumbnail')} for i in v.get('items',[])]
    return {'exists':body.get('exists'), 'vaults':vaults}

def run_contract(pp,rp,uid,pyroot,rsroot):
    pl=request(pp,'POST','/api/v2/login',{'username':USERNAME,'password':PASSWORD});rl=request(rp,'POST','/api/v2/login',{'username':USERNAME,'password':PASSWORD})
    pc,rc=cookies(pl[2]),cookies(rl[2]);ph={'Cookie':pc,'X-CSRF-Token':pl[1]['csrf']};rh={'Cookie':rc,'X-CSRF-Token':rl[1]['csrf']};pg={'Cookie':pc};rg={'Cookie':rc}
    p=request(pp,'GET','/api/v2/vault',headers=pg);r=request(rp,'GET','/api/v2/vault',headers=rg);assert_eq('vault empty status',p[0],r[0]);assert_eq('vault empty',stable_listing(p[1]),stable_listing(r[1]))
    folder={'v':1,'name':'Parity Vault','salt':B(bytes(range(16))),'iterations':600000,'check_nonce':B(bytes(range(12))),'check_ciphertext':B(bytes(range(32))),'crypto_version':2,'key_nonce':B(bytes(range(12,24))),'key_ciphertext':B(bytes((i*3)%256 for i in range(64)))}
    p=request(pp,'POST','/api/v2/vault',folder,ph);r=request(rp,'POST','/api/v2/vault',folder,rh);assert_eq('vault create status',p[0],r[0]);pvid,rvid=p[1]['id'],r[1]['id'];assert_eq('vault create listing',stable_listing(p[1]),stable_listing(r[1]))
    plain=5*1024*1024+123;chunk=4*1024*1024;count=2;item='ParityVaultItem_20260807_A';nonce=bytes(range(12));cipher=bytes((i*7+1)%256 for i in range(48))
    dto={'v':1,'id':item,'name_nonce':B(nonce),'name_ciphertext':B(cipher),'plaintext_size':plain,'chunk_size':chunk,'chunk_count':count}
    p=request(pp,'POST','/api/v2/vault/items',{**dto,'vault_id':pvid},ph);r=request(rp,'POST','/api/v2/vault/items',{**dto,'vault_id':rvid},rh);assert_eq('vault item create status',p[0],r[0]);
    for k in ('state','plaintext_size','chunk_size','chunk_count','ciphertext_size'):assert_eq('vault item create '+k,p[1][k],r[1][k])
    p=request(pp,'GET',f'/api/v2/vault/items/{item}/upload-status',headers=pg);r=request(rp,'GET',f'/api/v2/vault/items/{item}/upload-status',headers=rg);assert_eq('vault status initial',p[0],r[0]);assert_eq('vault received initial',p[1]['received_parts'],r[1]['received_parts'])
    parts=[]
    for idx,plen in enumerate((chunk,plain-chunk)):
        size=plen+28;parts.append(bytes((i*(idx+5)+17)%256 for i in range(size)))
    for idx in (1,0):
        payload=parts[idx];digest=hashlib.sha256(payload).hexdigest();base={'Content-Type':'application/octet-stream','X-SHNAS-Vault-Part-SHA256':digest}
        p=request_binary(pp,'PUT',f'/api/v2/vault/items/{item}?part={idx}',payload,{**ph,**base});r=request_binary(rp,'PUT',f'/api/v2/vault/items/{item}?part={idx}',payload,{**rh,**base});assert_eq(f'vault part {idx} status',p[0],r[0]);assert_eq(f'vault part {idx} size',p[1]['size'],r[1]['size'])
    payload=parts[0];digest=hashlib.sha256(payload).hexdigest();p=request_early(pp,f'/api/v2/vault/items/{item}?part=0',len(payload),{**ph,'X-SHNAS-Vault-Part-SHA256':digest});r=request_early(rp,f'/api/v2/vault/items/{item}?part=0',len(payload),{**rh,'X-SHNAS-Vault-Part-SHA256':digest});assert_eq('vault duplicate status',p[0],r[0]);assert_eq('vault duplicate marker',p[1].get('already_present'),r[1].get('already_present'))
    p=request(pp,'GET',f'/api/v2/vault/items/{item}/upload-status',headers=pg);r=request(rp,'GET',f'/api/v2/vault/items/{item}/upload-status',headers=rg);assert_eq('vault status received',p[1]['received_parts'],r[1]['received_parts'])
    p=request(pp,'POST',f'/api/v2/vault/items/{item}/complete',{'v':1},ph);r=request(rp,'POST',f'/api/v2/vault/items/{item}/complete',{'v':1},rh);assert_eq('vault complete status',p[0],r[0]);assert_eq('vault complete dto',{k:p[1][k] for k in ('state','ciphertext_size')},{k:r[1][k] for k in ('state','ciphertext_size')})
    expected=parts[0]+parts[1]
    p=request_binary(pp,'GET',f'/api/v2/vault/items/{item}',b'',pg,False);r=request_binary(rp,'GET',f'/api/v2/vault/items/{item}',b'',rg,False);assert_eq('vault get status',p[0],r[0]);assert_eq('vault get bytes',p[1],r[1]);assert_eq('vault get payload',p[1],expected)
    p=request_binary(pp,'GET',f'/api/v2/vault/items/{item}',b'',{**pg,'Range':'bytes=100-999'},False);r=request_binary(rp,'GET',f'/api/v2/vault/items/{item}',b'',{**rg,'Range':'bytes=100-999'},False);assert_eq('vault range status',p[0],r[0]);assert_eq('vault range payload',p[1],r[1]);assert_eq('vault range expected',p[1],expected[100:1000])
    new_nonce=bytes(range(20,32));new_cipher=bytes((i*9)%256 for i in range(52));p=request(pp,'PATCH',f'/api/v2/vault/items/{item}/metadata',{'v':1,'name_nonce':B(new_nonce),'name_ciphertext':B(new_cipher)},ph);r=request(rp,'PATCH',f'/api/v2/vault/items/{item}/metadata',{'v':1,'name_nonce':B(new_nonce),'name_ciphertext':B(new_cipher)},rh);assert_eq('vault metadata status',p[0],r[0])
    thumb=bytes((i*13+4)%256 for i in range(4096));p=request_binary(pp,'PUT',f'/api/v2/vault/items/{item}/thumbnail',thumb,ph);r=request_binary(rp,'PUT',f'/api/v2/vault/items/{item}/thumbnail',thumb,rh);assert_eq('vault thumb put status',p[0],r[0]);assert_eq('vault thumb size',p[1]['size'],r[1]['size'])
    p=request_binary(pp,'GET',f'/api/v2/vault/items/{item}/thumbnail',b'',pg,False);r=request_binary(rp,'GET',f'/api/v2/vault/items/{item}/thumbnail',b'',rg,False);assert_eq('vault thumb get status',p[0],r[0]);assert_eq('vault thumb bytes',p[1],r[1]);assert_eq('vault thumb payload',p[1],thumb)
    p=request(pp,'GET','/api/v2/vault',headers=pg);r=request(rp,'GET','/api/v2/vault',headers=rg);assert_eq('vault listing final',stable_listing(p[1]),stable_listing(r[1]))
    p=request(pp,'POST',f'/api/v2/vault/{pvid}/rename',{'v':1,'name':'Renamed Vault'},ph);r=request(rp,'POST',f'/api/v2/vault/{rvid}/rename',{'v':1,'name':'Renamed Vault'},rh);assert_eq('vault rename status',p[0],r[0]);assert_eq('vault rename name',p[1]['name'],r[1]['name'])
    p=request_binary(pp,'DELETE',f'/api/v2/vault/items/{item}',b'',ph);r=request_binary(rp,'DELETE',f'/api/v2/vault/items/{item}',b'',rh);assert_eq('vault item delete status',p[0],r[0]);assert_eq('vault item delete dto',{k:p[1][k] for k in ('v','deleted','id')},{k:r[1][k] for k in ('v','deleted','id')})
    p=request_binary(pp,'DELETE',f'/api/v2/vault/{pvid}',b'',ph);r=request_binary(rp,'DELETE',f'/api/v2/vault/{rvid}',b'',rh);assert_eq('vault folder delete status',p[0],r[0]);assert_eq('vault folder delete bool',p[1]['deleted'],r[1]['deleted'])
    p=request(pp,'GET','/api/v2/vault',headers=pg);r=request(rp,'GET','/api/v2/vault',headers=rg);assert_eq('vault empty final',stable_listing(p[1]),stable_listing(r[1]))

def main():
    pp=rp=None;name=f'shnas-rust-vault-{os.getpid()}'
    with tempfile.TemporaryDirectory(prefix='shnas-rust-vault-') as temp:
        base=Path(temp)/'base';base.mkdir();uid=create_fixture(base);pyroot,rsroot=Path(temp)/'python',Path(temp)/'rust';shutil.copytree(base,pyroot,copy_function=shutil.copy2);shutil.copytree(base,rsroot,copy_function=shutil.copy2);pport,rport=free_port(),free_port();pp=subprocess.Popen([sys.executable,str(REPO/'server.py')],cwd=REPO,env=env_for(pyroot,pport),stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True);cmd=rust_cmd(name,rsroot,rport,{});rp=subprocess.Popen(cmd,cwd=REPO,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,text=True,start_new_session=True)
        try:wait_health(pport);wait_health(rport);run_contract(pport,rport,uid,pyroot,rsroot)
        finally:terminate(pp);terminate(rp);subprocess.run(['sudo','-n','docker','rm','-f',name],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    print('PARITY VAULT PASS')
if __name__=='__main__':main()
