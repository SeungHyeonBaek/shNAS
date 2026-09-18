#!/usr/bin/env python3
"""Verify an operator-trusted signed manifest and emit a sandboxed review plan.
Never installs, downloads, contacts a registry, attaches the core, or runs Docker.
The public key and minimum release sequence must come from operator policy,
not from the package. V1 deliberately supports stateless sidecars only.
Dependency: Python cryptography with Ed25519 support.
"""
from __future__ import annotations
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import time
from typing import Any
from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

CAPABILITIES={'scan.files','quarantine.write','documents.preview','documents.edit','documents.convert','search.enrich','calendar.google.sync'}
FIELDS={'manifest_version','core_api','id','name','version','sequence','expires_at','kind','capabilities','image','platforms','resources','service'}
MAX_MANIFEST=65536
class ManifestError(ValueError):pass

def require(ok:bool,code:str)->None:
    if not ok:raise ManifestError(code)

def read_regular(path:Path,limit:int)->bytes:
    # No symlink/device/FIFO target and no unchecked allocation from input size.
    fd=os.open(path,os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK|os.O_CLOEXEC)
    with os.fdopen(fd,'rb') as stream:
        require(stat.S_ISREG(os.fstat(stream.fileno()).st_mode),'regular-file-required')
        data=stream.read(limit+1)
    require(len(data)<=limit,'file-too-large')
    return data

def unique_object(pairs:list[tuple[str,Any]])->dict[str,Any]:
    out={}
    for key,value in pairs:
        require(key not in out,'duplicate-json-key');out[key]=value
    return out

def reject_constant(value:str)->None:raise ManifestError('non-finite-json-number')
def integer(value:Any,minimum:int,maximum:int,code:str)->int:
    require(type(value) is int and minimum<=value<=maximum,code);return value

def text(value:Any,minimum:int,maximum:int,code:str)->str:
    require(isinstance(value,str) and minimum<=len(value.encode('utf8'))<=maximum,code)
    require(not any(ord(c)<32 or ord(c)==127 or c=='$' for c in value),code)
    return value

def argv(value:Any,code:str)->list[str]:
    require(isinstance(value,list) and 1<=len(value)<=32,code)
    return [text(v,1,256,code) for v in value]

def verify_plan(raw:bytes,signature:bytes,trusted_key:bytes,*,platform:str,minimum_sequence:int,now:int|None=None)->dict[str,Any]:
    require(type(minimum_sequence) is int and minimum_sequence>=1,'operator-minimum-sequence-required')
    require(platform in {'linux/arm64','linux/amd64'},'unsupported-host-platform')
    require(0<len(raw)<=MAX_MANIFEST,'manifest-size-invalid')
    require(len(signature)==64 and len(trusted_key)==32,'invalid-ed25519-material')
    try:Ed25519PublicKey.from_public_bytes(trusted_key).verify(signature,raw)
    except (ValueError,InvalidSignature) as exc:raise ManifestError('signature-invalid') from exc
    try:m=json.loads(raw.decode('utf8'),object_pairs_hook=unique_object,parse_constant=reject_constant)
    except (ValueError,UnicodeError,RecursionError) as exc:raise ManifestError('manifest-json-invalid') from exc
    require(isinstance(m,dict) and set(m)==FIELDS,'unknown-or-missing-manifest-fields')
    require(type(m['manifest_version']) is int and m['manifest_version']==1,'manifest-version-unsupported')
    require(type(m['core_api']) is int and m['core_api']==1,'core-api-incompatible')
    ident=text(m['id'],2,64,'invalid-id');require(re.fullmatch(r'[a-z][a-z0-9]*(?:[-_][a-z0-9]+)*',ident) is not None,'invalid-id')
    text(m['name'],1,128,'invalid-name');version=text(m['version'],5,32,'invalid-version')
    require(re.fullmatch(r'(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-[a-z0-9][a-z0-9.-]*)?',version) is not None,'invalid-version')
    seq=integer(m['sequence'],minimum_sequence,2**53-1,'release-rollback-rejected')
    at=int(time.time()) if now is None else now
    integer(m['expires_at'],at+1,at+366*86400,'manifest-expired-or-overlong')
    require(m['kind'] in ('viewer','scanner','editor','integration'),'invalid-kind')
    caps=m['capabilities'];require(isinstance(caps,list) and 1<=len(caps)<=len(CAPABILITIES),'invalid-capabilities')
    require(all(isinstance(c,str) and c in CAPABILITIES for c in caps),'unknown-capability')
    require(len(set(caps))==len(caps),'duplicate-capability')
    image=text(m['image'],71,256,'invalid-image')
    require(re.fullmatch(r'(?:sha256:|[a-z0-9][a-z0-9./_:-]*@sha256:)[0-9a-f]{64}',image) is not None,'image-digest-required')
    platforms=m['platforms'];require(isinstance(platforms,list) and all(isinstance(x,str) for x in platforms),'invalid-platforms')
    require(1<=len(platforms)<=2 and len(set(platforms))==len(platforms) and set(platforms)<= {'linux/arm64','linux/amd64'} and platform in platforms,'platform-incompatible')
    resources=m['resources'];require(isinstance(resources,dict) and set(resources)=={'memory_mb','cpu_millis','pids','tmp_mb'},'invalid-resource-fields')
    memory=integer(resources['memory_mb'],64,4096,'invalid-memory-limit')
    cpu=integer(resources['cpu_millis'],100,4000,'invalid-cpu-limit')
    pids=integer(resources['pids'],16,512,'invalid-pids-limit')
    tmp=integer(resources['tmp_mb'],16,min(512,memory//2),'invalid-tmp-limit')
    service=m['service'];require(isinstance(service,dict) and set(service)=={'port','uid','gid','command','healthcheck'},'invalid-service-fields')
    port=integer(service['port'],1024,65535,'invalid-service-port')
    uid=integer(service['uid'],1000,65534,'non-root-user-required');gid=integer(service['gid'],1000,65534,'non-root-group-required')
    command=argv(service['command'],'invalid-command');health=argv(service['healthcheck'],'invalid-healthcheck')
    digest=hashlib.sha256(raw).hexdigest();key_digest=hashlib.sha256(trusted_key).hexdigest()
    name='extension-'+ident;network='isolated-'+ident
    generated={'image':image,'platform':platform,'pull_policy':'never','user':f'{uid}:{gid}',
        'read_only':True,'privileged':False,'cap_drop':['ALL'],'security_opt':['no-new-privileges:true'],
        'init':True,'mem_limit':memory*1048576,'memswap_limit':memory*1048576,'cpus':cpu/1000,'pids_limit':pids,
        'tmpfs':[f'/tmp:rw,nosuid,nodev,noexec,size={tmp}m,mode=1777'],'working_dir':'/tmp','command':command,
        'expose':[str(port)],'networks':[network],'restart':'no','stop_grace_period':'10s',
        'logging':{'driver':'local','options':{'max-size':'10m','max-file':'3'}},
        'healthcheck':{'test':['CMD',*health],'interval':'30s','timeout':'5s','start_period':'10s','retries':3},
        'labels':{'com.shnas.extension':ident,'com.shnas.manifest-sha256':digest,'com.shnas.signer-sha256':key_digest}}
    compose={'name':'shnas-extension-'+ident,'services':{name:generated},'networks':{network:{'internal':True}}}
    return {'v':1,'dry_run':True,'signature_verified':True,'trusted_key_sha256':key_digest,'manifest_sha256':digest,
        'id':ident,'version':version,'sequence':seq,'minimum_sequence':minimum_sequence,'platform':platform,
        'capabilities':sorted(caps),'compose':compose,'core_connection_required':True,
        'notes':['Operator review required before execution.','No explicit host-data, Docker-socket, device or volume mount is generated.',
                 'Internal network is not an egress firewall against a compromised host.','V1 supports stateless sidecars; no shell hooks or automatic installation.',
                 'Inspect image VOLUME declarations and verify signatures/SBOM; maintain trusted-key revocation and minimum-sequence policy separately.']}

def main()->int:
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('manifest',type=Path);p.add_argument('--signature',type=Path,required=True)
    p.add_argument('--trusted-key',type=Path,required=True,help='operator provisioned raw 32-byte Ed25519 public key')
    p.add_argument('--minimum-sequence',type=int,required=True)
    p.add_argument('--platform',choices=['linux/arm64','linux/amd64'],required=True)
    args=p.parse_args()
    try:
        result=verify_plan(read_regular(args.manifest,MAX_MANIFEST),read_regular(args.signature,64),read_regular(args.trusted_key,32),platform=args.platform,minimum_sequence=args.minimum_sequence)
    except (OSError,ValueError,TypeError) as exc:
        print(json.dumps({'v':1,'passed':False,'error':str(exc)},ensure_ascii=False));return 1
    print(json.dumps(result,indent=2,ensure_ascii=False));return 0
if __name__=='__main__':raise SystemExit(main())
