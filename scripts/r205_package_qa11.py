#!/usr/bin/env python3
"""Build and verify a non-production recovery-evidence candidate image. No deployment."""
from pathlib import Path
import hashlib,json,os,re,shutil,subprocess
ROOT=Path(__file__).resolve().parents[1]
OUT=Path('/home/ubuntu/shnas-validation-r205/qa11')
BASE='shnas-rust:all-features-20260917-r204-performance'
BASE_ID='sha256:4c82d3c5056300828f30e009316bee7bde48095a1e00331f6e64b8ec8c96cfcf'
IMAGE='shnas-rust:all-features-20260918-r205-quality-qa11'
WEB='/app/web-r205-quality-qa11'
def cmd(args):return subprocess.check_output(args,cwd=ROOT,text=True,timeout=120).strip()
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def read(p):return json.loads((OUT/p).read_text())
def require(value,message):
    if not value:raise RuntimeError(message)
def main():
    os.umask(0o077)
    require(cmd(['git','status','--porcelain'])=='','commit exact source before packaging')
    binary=ROOT/'.release-target/release-optimized/shnas';binary_hash=sha(binary);runtime=json.loads(cmd([str(binary),'version-info']))
    require(all(sha(ROOT/k)==v for k,v in json.loads((ROOT/'rust-source-manifest.json').read_text()).items()),'backend source does not match manifest')
    require(runtime['source_revision']==(ROOT/'rust-source-id').read_text().strip(),'binary source identity mismatch')
    require(cmd(['docker','image','inspect',BASE,'-f','{{.Id}}'])==BASE_ID,'unexpected base image')
    require('test result: ok. 566 passed; 0 failed' in (OUT/'rust-final.log').read_text(),'Rust suite not complete')
    for name in ['recovery-http-final.json','recovery-ui.json','apps-http-final.json','http-final.json','fulltext-final.json','quota-final.json','transport.json','upload-intent.json','apps-ui-race.json','assets-verify.json','shell-assets-final.json','vault.json','operations.json','architecture-final.json']:
        require(read(name)['passed'],'failed gate: '+name)
    require(read('apps-http-final.json')['binary_sha256']==binary_hash,'HTTP test binary mismatch')
    require(read('recovery-http-final.json')['binary_sha256']==binary_hash,'recovery test binary mismatch')
    require(read('recovery-ui.json')['app_sha256']==sha(ROOT/'web/app.js') and read('recovery-ui.json')['ui_sha256']==sha(ROOT/'web/recovery-r205.js'),'recovery UI source changed after test')
    require(read('fulltext-final.json')['binary_sha256']==binary_hash,'search test binary mismatch')
    require(read('apps-ui-race.json')['source_sha256']==sha(ROOT/'web/app.js'),'app UI source changed after test')
    require('Ran 25 tests' in (OUT/'extension-tests-final.log').read_text() and (OUT/'extension-tests-final.log').read_text().rstrip().endswith('OK'),'extension unit gate failed')
    context=OUT/'image-context';context.mkdir(exist_ok=False);shutil.copy2(binary,context/'shnas');shutil.copytree(ROOT/'web',context/'web')
    subprocess.run(['python3',str(ROOT/'scripts/precompress_assets.py'),str(context/'web'),'--manifest',str(context/'public-assets.json')],check=True)
    subprocess.run(['python3',str(ROOT/'scripts/verify_public_assets.py'),str(context/'web')],check=True)
    manifest={p.relative_to(context/'web').as_posix():sha(p) for p in sorted((context/'web').rglob('*')) if p.is_file()}
    (context/'web-sha256.json').write_text(json.dumps(manifest,sort_keys=True,indent=2)+'\n');shutil.copy2(ROOT/'rust-source-manifest.json',context/'rust-source-manifest.json')
    revision=cmd(['git','rev-parse','HEAD'])
    (context/'Dockerfile').write_text('\n'.join([f'FROM {BASE_ID}','USER root','COPY shnas /usr/local/bin/shnas',f'COPY web {WEB}','COPY public-assets.json /app/public-assets-r205.json','COPY web-sha256.json /app/web-sha256-r205.json','COPY rust-source-manifest.json /app/rust-source-manifest.json',f'ENV NAS_STATIC={WEB}',f'RUN chmod 0755 /usr/local/bin/shnas && chmod 0644 /app/public-assets-r205.json /app/web-sha256-r205.json /app/rust-source-manifest.json && find {WEB} -type d -exec chmod 0755 {{}} + && find {WEB} -type f -exec chmod 0644 {{}} +',f'LABEL org.opencontainers.image.revision="{revision}" com.shnas.release="r205-quality-qa11" com.shnas.release-approved="false"','USER nas','']))
    with (OUT/'image-build.log').open('w') as log:subprocess.run(['docker','build','--pull=false','--network=none','-t',IMAGE,str(context)],stdout=log,stderr=subprocess.STDOUT,check=True,timeout=300)
    image_id=cmd(['docker','image','inspect',IMAGE,'-f','{{.Id}}'])
    require(json.loads(cmd(['docker','run','--rm','--network','none',IMAGE,'shnas','version-info']))==runtime,'image runtime mismatch')
    require(cmd(['docker','run','--rm','--network','none',IMAGE,'sha256sum','/usr/local/bin/shnas']).split()[0]==binary_hash,'image binary mismatch')
    raw=cmd(['docker','run','--rm','--network','none',IMAGE,'sh','-c','cd "$NAS_STATIC" && find . -type f -exec sha256sum {} +'])
    actual={line.split('  ',1)[1].removeprefix('./'):line.split('  ',1)[0] for line in raw.splitlines()};require(actual==manifest,'image web content mismatch')
    receipt={'image':IMAGE,'image_id':image_id,'git_revision':revision,'runtime':runtime,'binary_sha256':binary_hash,'web_files_verified':len(actual),'web_manifest_sha256':sha(context/'web-sha256.json'),'production_changed':False,'release_approved':False,'scope':'candidate recovery evidence and request safety; not production deployment or remote backup recovery'}
    (OUT/'image-receipt.json').write_text(json.dumps(receipt,indent=2)+'\n');print(json.dumps(receipt,indent=2))
if __name__=='__main__':main()
