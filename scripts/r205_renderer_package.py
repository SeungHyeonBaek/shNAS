#!/usr/bin/env python3
"""Build and test a stateless renderer image; never deploy application services.
The existing converter toolchain is pinned and the server binary must match its
source manifest. Verification runs in a disposable container without any mounts.
"""
from pathlib import Path
import argparse
import hashlib
import json
import os
import shutil
import subprocess

ROOT=Path(__file__).resolve().parents[1]
BASE_ID='sha256:77c2df50c604ee78f41a65ef71034d20af24b1ff22a43f3a92de0e8737c6df82'

def require(condition,message):
    if not condition:raise RuntimeError(message)

def digest(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def output(args):return subprocess.check_output(args,cwd=ROOT,text=True,timeout=90).strip()

def main():
    parser=argparse.ArgumentParser()
    parser.add_argument('--output',type=Path,required=True)
    parser.add_argument('--tag',default='shnas-docrender-rust:r205-qa9-verified')
    args=parser.parse_args()
    require(args.tag.startswith('shnas-docrender-rust:'),'renderer image tag required')
    require(output(['git','status','--porcelain'])=='','commit source before packaging')
    binary=ROOT/'.release-target/release-optimized/shnas'
    manifest=json.loads((ROOT/'rust-source-manifest.json').read_text())
    require(all(digest(ROOT/name)==value for name,value in manifest.items()),'backend source manifest mismatch')
    runtime=json.loads(output([str(binary),'version-info']))
    require(runtime['source_revision']==(ROOT/'rust-source-id').read_text().strip(),'binary/source identity mismatch')
    require(output(['docker','image','inspect',BASE_ID,'-f','{{.Id}}'])==BASE_ID,'converter base unavailable')
    args.output.mkdir(parents=True,exist_ok=False)
    context=args.output/'context';context.mkdir()
    shutil.copy2(binary,context/'shnas')
    shutil.copy2(ROOT/'scripts/r205_renderer_health.py',context/'health.py')
    revision=output(['git','rev-parse','HEAD'])
    (context/'Dockerfile').write_text('\n'.join([
        f'FROM {BASE_ID}', 'USER root', 'COPY shnas /usr/local/bin/shnas',
        'COPY health.py /usr/local/bin/shnas-renderer-health.py',
        'RUN chmod 0755 /usr/local/bin/shnas /usr/local/bin/shnas-renderer-health.py',
        f'LABEL org.opencontainers.image.revision="{revision}" com.shnas.rust-source="{runtime["source_revision"]}"',
        'USER nas',
        'HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 CMD ["python3", "/usr/local/bin/shnas-renderer-health.py"]',
        'CMD ["shnas", "docrender"]','']))
    with (args.output/'build.log').open('w') as log:
        subprocess.run(['docker','build','--pull=false','--network=none','-t',args.tag,str(context)],stdout=log,stderr=subprocess.STDOUT,check=True,timeout=180)
    image_id=output(['docker','image','inspect',args.tag,'-f','{{.Id}}'])
    command=['docker','run','--rm','-i','--init','--network','none','--read-only','--tmpfs','/tmp:rw,nosuid,nodev,size=384m',
        '--cpus','1','--memory','1g','--memory-swap','1g','--pids-limit','256','--cap-drop','ALL','--security-opt','no-new-privileges',
        '--entrypoint','python3',image_id,'-']
    code=(ROOT/'scripts/r205_renderer_contract.py').read_text()
    result=subprocess.run(command,input=code,text=True,capture_output=True,timeout=150)
    (args.output/'contract.log').write_text(result.stdout+result.stderr)
    tests=json.loads(result.stdout)
    (args.output/'contract.json').write_text(json.dumps(tests,indent=2)+'\n')
    limits_source=(ROOT/'scripts/r205_renderer_limits.py').read_text()
    limits_run=subprocess.run(command,input=limits_source,text=True,capture_output=True,timeout=60)
    (args.output/'limits.log').write_text(limits_run.stdout+limits_run.stderr)
    limits=json.loads(limits_run.stdout)
    (args.output/'limits.json').write_text(json.dumps(limits,indent=2)+'\n')
    info=json.loads(output(['docker','run','--rm','--network','none','--read-only','--entrypoint','/usr/local/bin/shnas',image_id,'version-info']))
    actual=output(['docker','run','--rm','--network','none','--read-only','--entrypoint','sha256sum',image_id,'/usr/local/bin/shnas']).split()[0]
    valid=result.returncode==0 and tests['passed'] and tests['count']>=24 and tests['binary_sha256']==actual==digest(binary) and info==runtime
    valid=valid and limits_run.returncode==0 and limits['passed'] and limits['count']>=9 and limits['binary_sha256']==actual
    receipt={'image':args.tag,'image_id':image_id,'base_image_id':BASE_ID,'git_revision':revision,'runtime':runtime,
        'binary_sha256':actual,'health_sha256':digest(context/'health.py'),
        'contract_sha256':digest(ROOT/'scripts/r205_renderer_contract.py'),
        'tests':{'passed':tests['passed'],'count':tests['count']},'verified':valid,
        'resource_tests':{'passed':limits['passed'],'count':limits['count']},
        'resource_test_sha256':digest(ROOT/'scripts/r205_renderer_limits.py'),
        'production_changed':False,'scope':'renderer component only; converter toolchain unchanged'}
    (args.output/'receipt.json').write_text(json.dumps(receipt,indent=2)+'\n')
    print(json.dumps(receipt,indent=2))
    require(valid,'renderer image did not pass release contract')

if __name__=='__main__':main()
