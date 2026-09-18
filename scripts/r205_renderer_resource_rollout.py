#!/usr/bin/env python3
"""Reviewed stateless renderer-only rollout with config comparison and rollback.
No NAS data mount, DB migration, credential rotation or unrelated restart is allowed.
Run without --apply for the read-only preflight. Live secrets are never printed/saved.
"""
from pathlib import Path
import argparse
import datetime
import hashlib
import json
import os
import stat
import subprocess
import tempfile
import time

LIVE=Path('/home/ubuntu/my/shNAS')
OUT=Path('/home/ubuntu/shnas-validation-r205/qa9')
TAG='shnas-docrender-rust:r205-qa9-verified'
OLD='shnas-docrender-rust:r205-qa8-verified'
NAME='shnas-docrender'

def resolved_bytes(value):
    """Accept exact integer bytes from resolved JSON, including digit strings.
    Reject booleans, decimals, units and unknown forms instead of guessing.
    This normalizes representation only; callers still require exactly 2 GiB.
    """
    if type(value) is int and value >= 0:
        return value
    if isinstance(value,str) and value and value.isascii() and value.isdecimal():
        return int(value)
    raise ValueError('resolved memory limit is not exact nonnegative integer bytes')

def run(args, **kw):
    return subprocess.check_output(args, text=True, timeout=90, **kw).strip()

def inspect(name):
    return json.loads(run(['docker','inspect',name]))[0]

def snapshots():
    ids=run(['docker','ps','-q']).splitlines()
    rows=json.loads(run(['docker','inspect',*ids]))
    return {v['Name'].lstrip('/'):{'id':v['Id'],'image':v['Image'],'started':v['State']['StartedAt'],'restarts':v['RestartCount']} for v in rows}

def config(file):
    cmd=['docker','compose','--project-name','shnas','--project-directory',str(LIVE),'--env-file',str(LIVE/'.env'),'-f',str(file),'config','--format','json']
    return json.loads(run(cmd,cwd=LIVE))

def replace_file(path,content,mode):
    fd,tmp=tempfile.mkstemp(prefix='.qa9-renderer-compose-',dir=path.parent)
    try:
        os.fchmod(fd,mode)
        with os.fdopen(fd,'wb') as stream:
            stream.write(content);stream.flush();os.fsync(stream.fileno())
        os.replace(tmp,path)
        parent=os.open(path.parent,os.O_RDONLY|os.O_DIRECTORY)
        try:os.fsync(parent)
        finally:os.close(parent)
    finally:
        if os.path.exists(tmp):os.unlink(tmp)

def compose_up():
    return subprocess.run(['docker','compose','--project-name','shnas','--project-directory',str(LIVE),'-f',str(LIVE/'compose.yaml'),'up','-d','--no-deps','--pull','never','docrender'],cwd=LIVE,text=True,capture_output=True,timeout=90)

def wait_healthy(expected):
    deadline=time.monotonic()+65
    while time.monotonic()<deadline:
        v=inspect(NAME)
        if v['Image']!=expected:raise RuntimeError('unexpected renderer image after rollout')
        if v['State'].get('Health',{}).get('Status')=='healthy':return v
        if not v['State']['Running']:raise RuntimeError('renderer exited')
        time.sleep(2)
    raise RuntimeError('renderer readiness deadline exceeded')

def main():
    parser=argparse.ArgumentParser();parser.add_argument('--apply',action='store_true');args=parser.parse_args()
    os.umask(0o077)
    tests=json.loads((OUT/'verified-package/contract.json').read_text())
    assert tests['passed'] and tests['count']>=24, 'renderer contract must pass'
    resources=json.loads((OUT/'verified-package/limits.json').read_text())
    assert resources['passed'] and resources['count']>=9,'resource checks must pass'
    v=inspect(NAME)
    assert v['Config']['Image']==OLD and v['State']['Running'],'unexpected live renderer'
    assert not v['Mounts'],'renderer must have no data volumes or binds'
    assert v['Config']['Cmd']==['shnas','docrender'] and v['Config']['Entrypoint'] is None
    assert v['Config']['User']=='nas' and v['HostConfig']['ReadonlyRootfs']
    expected=json.loads(run(['docker','image','inspect',TAG]))[0]
    receipt=json.loads((OUT/'verified-package/receipt.json').read_text())
    assert receipt['verified'] and receipt['image_id']==expected['Id'],'image is not the verified renderer package'
    assert expected['Config']['User']=='nas'
    assert not expected['Config'].get('Volumes')
    got=run(['docker','run','--rm','--network','none','--read-only','--entrypoint','sha256sum',TAG,'/usr/local/bin/shnas']).split()[0]
    assert got==tests['binary_sha256'],'untested runtime binary'
    source=LIVE/'compose.yaml';before=source.read_bytes();mode=stat.S_IMODE(source.stat().st_mode)
    text=before.decode()
    old_image=f'    image: {OLD}'
    assert text.count(old_image)==1
    block=text.split('\n  docrender:\n',1)[1].split('\n  office:',1)[0]
    assert '/usr/local/bin/shnas-renderer-health.py' in block,'readiness changed'
    assert not any(k in block for k in ['    mem_limit:','    memswap_limit:','    cpus:','    pids_limit:','    init:']),'existing limits require separate review'
    resource_lines='\n    mem_limit: 2g\n    memswap_limit: 2g\n    cpus: 2.0\n    pids_limit: 256\n    init: true'
    new=text.replace(old_image,f'    image: {TAG}'+resource_lines,1).encode()
    candidate=OUT/'compose.renderer.candidate.yaml';candidate.write_bytes(new)
    old_config=config(source);new_config=config(candidate)
    old_service=old_config['services']['docrender'];new_service=new_config['services']['docrender']
    assert {k:x for k,x in old_config['services'].items() if k!='docrender'}=={k:x for k,x in new_config['services'].items() if k!='docrender'}
    differences=[k for k in set(old_service)|set(new_service) if old_service.get(k)!=new_service.get(k)]
    assert set(differences)=={'image','mem_limit','memswap_limit','cpus','pids_limit','init'},differences
    assert resolved_bytes(new_service['mem_limit'])==2147483648 and resolved_bytes(new_service['memswap_limit'])==2147483648
    assert float(new_service['cpus'])==2.0 and new_service['pids_limit']==256 and new_service['init'] is True
    live_env=dict(x.split('=',1) for x in v['Config']['Env'] if '=' in x)
    assert all(str(value)==live_env.get(key) for key,value in new_service.get('environment',{}).items()),'resolved renderer environment differs from live'
    assert not new_service.get('volumes') and not new_service.get('ports')
    # Avoid interrupting an active external conversion observed at preflight.
    processes=[line.split(None,1)[1] for line in run(['docker','top',NAME,'-eo','pid,comm']).splitlines()[1:]]
    assert not any(p.strip() in {'gs','soffice','soffice.bin','magick','bsdtar'} for p in processes),'active document conversion; rollout not started'
    before_services=snapshots()
    plan={'at':datetime.datetime.now(datetime.timezone.utc).isoformat(),'renderer_before':before_services[NAME],
          'renderer_target_tag':TAG,'renderer_target_id':expected['Id'],'changed_config_fields':sorted(differences),
          'before_compose_sha256':hashlib.sha256(before).hexdigest(),'after_compose_sha256':hashlib.sha256(new).hexdigest(),
          'services_observed':len(before_services),'data_mounts':0,'environment_unchanged':True,'application_db_migration':False}
    (OUT/'renderer-rollout-plan.json').write_text(json.dumps(plan,indent=2)+'\n')
    print(json.dumps(plan,indent=2),flush=True)
    if not args.apply:return 0
    backup=OUT/'compose.before-renderer.yaml'
    if backup.exists():raise RuntimeError('backup already exists; refuse ambiguous repeated rollout')
    backup.write_bytes(before);os.chmod(backup,mode)
    assert source.read_bytes()==before and inspect(NAME)['Id']==v['Id'],'live state changed after preflight'
    receipt=dict(plan,applied=False,rollback=False)
    try:
        replace_file(source,new,mode)
        result=compose_up();(OUT/'renderer-compose-up.log').write_text(result.stdout+result.stderr)
        if result.returncode:raise RuntimeError('renderer-only compose update failed')
        after=wait_healthy(expected['Id'])
        readiness=subprocess.run(['docker','exec',NAME,'python3','/usr/local/bin/shnas-renderer-health.py'],text=True,capture_output=True,timeout=10)
        if readiness.returncode:raise RuntimeError('authenticated text readiness failed')
        bounds=after['HostConfig']
        assert bounds['Memory']==2147483648 and bounds['MemorySwap']==2147483648
        assert bounds['NanoCpus']==2000000000 and bounds['PidsLimit']==256 and bounds['Init'] is True
        current=snapshots()
        retained={k:value for k,value in before_services.items() if k!=NAME}
        assert all(current.get(k)==value for k,value in retained.items()),'unrelated service changed'
        receipt.update(applied=True,renderer_after=current[NAME],health=after['State']['Health']['Status'],memory_bytes=bounds['Memory'],nano_cpus=bounds['NanoCpus'],pids_limit=bounds['PidsLimit'],init_enabled=bounds['Init'],unrelated_services_preserved=len(retained),all_unrelated_services_preserved=True)
    except Exception as error:
        replace_file(source,before,mode)
        result=compose_up();(OUT/'renderer-rollback.log').write_text(result.stdout+result.stderr)
        receipt.update(rollback=True,error=type(error).__name__+': '+str(error),rollback_exit=result.returncode)
        if result.returncode==0:
            restored=wait_healthy(v['Image']);receipt['rollback_healthy']=restored['State']['Health']['Status']=='healthy'
        raise
    finally:
        receipt['finished_at']=datetime.datetime.now(datetime.timezone.utc).isoformat()
        (OUT/'renderer-rollout-result.json').write_text(json.dumps(receipt,indent=2)+'\n')
        print(json.dumps(receipt,indent=2))
    return 0

if __name__=='__main__':raise SystemExit(main())
