#!/usr/bin/env python3
"""Freeze a QA image; never deploy services or grant release approval."""
from pathlib import Path
import hashlib,json,os,shutil,subprocess
ROOT=Path('/home/ubuntu/shnas-r205-quality')
OUT=Path('/home/ubuntu/shnas-validation-r205/resume-20260917')
BASE='shnas-rust:all-features-20260917-r204-performance'
BASE_ID='sha256:4c82d3c5056300828f30e009316bee7bde48095a1e00331f6e64b8ec8c96cfcf'
IMAGE='shnas-rust:all-features-20260917-r205-quality-qa2'
def cmd(args):return subprocess.check_output(args,cwd=ROOT,text=True).strip()
def main():
 os.umask(0o077)
 assert cmd(['git','status','--porcelain'])=='','commit the exact source first'
 version=json.loads(cmd([str(ROOT/'.release-target/release-optimized/shnas'),'version-info']))
 manifest=json.loads((ROOT/'rust-source-manifest.json').read_text())
 assert all(hashlib.sha256((ROOT/k).read_bytes()).hexdigest()==v for k,v in manifest.items())
 assert version['source_revision']==(ROOT/'rust-source-id').read_text().strip()
 assert version['release']=='r205-quality' and version['schema']==73
 assert cmd(['docker','image','inspect',BASE,'-f','{{.Id}}'])==BASE_ID
 for filename in ['http.json','screens/focus-fixed-browser.json']:
  assert json.loads((OUT/filename).read_text())['passed']
 context=OUT/'qa2-image-context';context.mkdir(exist_ok=False)
 shutil.copy2(ROOT/'.release-target/release-optimized/shnas',context/'shnas')
 shutil.copytree(ROOT/'web',context/'web')
 subprocess.run(['python3',str(ROOT/'scripts/precompress_assets.py'),str(context/'web'),'--manifest',str(context/'public-assets.json')],check=True)
 web_manifest={p.relative_to(context/'web').as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted((context/'web').rglob('*')) if p.is_file()}
 (context/'web-sha256.json').write_text(json.dumps(web_manifest,sort_keys=True,indent=2)+'\n')
 revision=cmd(['git','rev-parse','HEAD'])
 dockerfile='\n'.join([f'FROM {BASE}','USER root','COPY shnas /usr/local/bin/shnas','COPY web /app/web-r205-quality-qa2','COPY public-assets.json /app/public-assets-r205.json','COPY web-sha256.json /app/web-sha256-r205.json','ENV NAS_STATIC=/app/web-r205-quality-qa2','RUN chmod 0755 /usr/local/bin/shnas && chmod 0644 /app/public-assets-r205.json /app/web-sha256-r205.json && find /app/web-r205-quality-qa2 -type d -exec chmod 0755 {} + && find /app/web-r205-quality-qa2 -type f -exec chmod 0644 {} +',f'LABEL org.opencontainers.image.version="2.2.3" org.opencontainers.image.revision="{revision}" com.shnas.release="r205-quality-qa2" com.shnas.release-approved="false"','USER nas',''])
 (context/'Dockerfile').write_text(dockerfile)
 with (OUT/'image-build-qa2.log').open('w') as log:
  subprocess.run(['docker','build','--pull=false','--network=none','-t',IMAGE,str(context)],check=True,stdout=log,stderr=subprocess.STDOUT)
 assert json.loads(cmd(['docker','run','--rm','--network','none',IMAGE,'shnas','version-info']))==version
 receipt={'image':IMAGE,'image_id':cmd(['docker','image','inspect',IMAGE,'-f','{{.Id}}']),'git_revision':revision,'runtime':version,'binary_sha256':hashlib.sha256((context/'shnas').read_bytes()).hexdigest(),'web_manifest_sha256':hashlib.sha256((context/'web-sha256.json').read_bytes()).hexdigest(),'release_approved':False,'production_changed':False,'open_failed_upload_scenarios':9}
 (OUT/'qa-image-receipt-qa2.json').write_text(json.dumps(receipt,indent=2)+'\n');print(json.dumps(receipt,indent=2))
if __name__=='__main__':main()
