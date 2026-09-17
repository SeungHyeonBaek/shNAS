#!/usr/bin/env python3
"""Package the verified r204 candidate. Never start or replace a production service.

Requires the final backend hash, behavioral tests and completed benchmark gate.
Produces an image plus versioned Compose manifests in the isolated worktree.
"""
from pathlib import Path
import hashlib,json,os,re,shutil,subprocess
ROOT=Path('/home/ubuntu/shnas-r204-perf')
OUT=Path('/home/ubuntu/shnas-performance-r204')
BASE='shnas-rust:all-features-20260917-r203-hardening'
BASE_ID='sha256:8257b41245e35e7cfc6f9b3ed3520e17eb43419dd33a9f0bf1bc798d83d6c45a'
IMAGE='shnas-rust:all-features-20260917-r204-performance'
EXPECTED='sha256:f4ba5816ee0821c3596d806ec92fdaa1c5bdb94170c668b418a8c00c169f9623'
os.umask(0o077)

def command(args,**kwargs):return subprocess.run(args,cwd=ROOT,check=True,text=True,capture_output=True,**kwargs)

def main():
    assert ROOT.joinpath('.git').is_file()
    binary=ROOT/'.release-target/release-optimized/shnas'
    runtime=json.loads(command([str(binary),'version-info']).stdout)
    assert runtime['source_revision']==EXPECTED==(ROOT/'rust-source-id').read_text().strip()
    manifest=json.loads((ROOT/'rust-source-manifest.json').read_text())
    assert all(hashlib.sha256((ROOT/p).read_bytes()).hexdigest()==h for p,h in manifest.items())
    tests=(OUT/'tests-compact.log').read_text()
    assert 'test result: ok. 496 passed; 0 failed;' in tests
    http=json.loads((OUT/'http-final.json').read_text());gate=json.loads((OUT/'performance-gate.json').read_text());performance=json.loads((OUT/'performance-summary.json').read_text());peer=json.loads((OUT/'peer-comparison.json').read_text())
    assert http['passed'] and gate['passed'] and http['runtime']==runtime==performance['candidate']==peer['versions']['shnas']
    assert json.loads(command(['docker','image','inspect',BASE]).stdout)[0]['Id']==BASE_ID
    for result in peer['results']:
        assert all(row['successful'] for row in result['workloads'])
    stage=ROOT/'deploy/releases/r204';stage.mkdir(parents=True,exist_ok=True)
    for name in ['compose.yaml','compose.override.yaml']:
        source=ROOT/'deploy/releases/r203'/name
        content=source.read_text().replace(BASE,IMAGE)
        assert BASE not in content
        (stage/name).write_text(content)
    summary={'v':1,'release':runtime,'tests':{'rust_passed':496,'rust_failed':0,'http_passed':http['count'],'architecture':'see architecture.json','ui_contract_checks':49},'benchmark_gate_passed':gate['passed'],'production_changed':False,'evidence_directory':str(OUT),'peer':peer['versions']['filebrowser'],'limits':['File Browser comparison is workload-specific; not all-product superiority','read benchmarks use same-host loopback and a shared CPU affinity','large transfer and small-write throughput must be reported even without improvement']}
    (stage/'validation.json').write_text(json.dumps(summary,indent=2)+'\n')
    # Keep generated caches ignored without repeated lines from preparatory runs.
    ignore=ROOT/'.gitignore';lines=ignore.read_text().splitlines();seen=set();clean=[]
    for line in lines:
        if line and line in seen:continue
        clean.append(line)
        if line:seen.add(line)
    ignore.write_text('\n'.join(clean)+'\n')
    command(['git','add','--','rust/src/catalog.rs','rust-source-id','rust-source-manifest.json','.gitignore','scripts/r204_performance_gate.py','scripts/r204_package.py','deploy/releases/r204'])
    if (ROOT/'docs/R204_PERFORMANCE.md').is_file():command(['git','add','--','docs/R204_PERFORMANCE.md'])
    command(['git','commit','-m','perf: bound deep-path cursors and package verified r204 performance candidate'])
    revision=command(['git','rev-parse','HEAD']).stdout.strip()
    context=OUT/'runtime-context';context.mkdir(mode=0o700,exist_ok=False)
    shutil.copy2(binary,context/'shnas')
    shutil.copytree(ROOT/'web',context/'web')
    command(['python3',str(ROOT/'scripts/precompress_assets.py'),str(context/'web'),'--manifest',str(context/'public-assets.json')])
    shutil.copy2(stage/'compose.yaml',context/'compose.yaml');shutil.copy2(ROOT/'rust-source-manifest.json',context/'rust-source-manifest.json')
    dockerfile=f'''FROM {BASE}
USER root
COPY shnas /usr/local/bin/shnas
COPY web /app/web
COPY public-assets.json /app/public-assets.json
COPY compose.yaml /app/compose.yaml
COPY rust-source-manifest.json /app/rust-source-manifest.json
RUN chmod 0755 /usr/local/bin/shnas && find /app/web -type d -exec chmod 0755 {{}} + && find /app/web -type f -exec chmod 0644 {{}} +
LABEL org.opencontainers.image.version="2.2.2" org.opencontainers.image.revision="{revision}" com.shnas.rust-source="{EXPECTED}" com.shnas.base-image-id="{BASE_ID}" com.shnas.release="r204-performance"
USER nas
'''
    (context/'Dockerfile').write_text(dockerfile)
    with (OUT/'image-build.log').open('w') as log:
        result=subprocess.run(['docker','build','--pull=false','-t',IMAGE,str(context)],cwd=ROOT,stdout=log,stderr=subprocess.STDOUT,text=True)
    assert result.returncode==0,'candidate image build failed: consult image-build.log'
    image=json.loads(command(['docker','image','inspect',IMAGE]).stdout)[0]
    check=json.loads(command(['docker','run','--rm','--network','none',IMAGE,'shnas','version-info']).stdout)
    assert check==runtime
    command(['docker','compose','--project-directory',str(ROOT),'--env-file','/home/ubuntu/my/shNAS/.env','-f',str(stage/'compose.yaml'),'-f',str(stage/'compose.override.yaml'),'config','--quiet'])
    receipt={'image':IMAGE,'image_id':image['Id'],'git_revision':revision,'runtime':runtime,'binary_sha256':hashlib.sha256(binary.read_bytes()).hexdigest(),'production_changed':False,'validated':True}
    (OUT/'release-receipt.json').write_text(json.dumps(receipt,indent=2)+'\n')
    patch=command(['git','diff','--binary','ae59a6b','HEAD','--','rust','scripts','Dockerfile','.dockerignore','.gitignore','.github','deploy/releases/r204','docs/R204_PERFORMANCE.md','rust-source-id','rust-source-manifest.json']).stdout
    (OUT/'r204-performance.patch').write_text(patch)
    print(json.dumps(receipt,indent=2))
if __name__=='__main__':main()
