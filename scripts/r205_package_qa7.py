#!/usr/bin/env python3
"""Freeze a diagnostic QA image. Never deploy or approve a production release.
Current transport regressions must pass and match the exact application hash.
"""
from pathlib import Path
import hashlib,json,os,shutil,subprocess
ROOT=Path('/home/ubuntu/shnas-r205-quality')
OUT=Path('/home/ubuntu/shnas-validation-r205/qa7')
BASE='shnas-rust:all-features-20260917-r204-performance'
BASE_ID='sha256:4c82d3c5056300828f30e009316bee7bde48095a1e00331f6e64b8ec8c96cfcf'
IMAGE='shnas-rust:all-features-20260918-r205-quality-qa7'
WEB='/app/web-r205-quality-qa7'
def cmd(args):return subprocess.check_output(args,cwd=ROOT,text=True).strip()
def digest(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def read(name):return json.loads((OUT/name).read_text())
def main():
 os.umask(0o077)
 assert cmd(['git','status','--porcelain'])=='','commit exact source first'
 binary=ROOT/'.release-target/release-optimized/shnas'
 runtime=json.loads(cmd([str(binary),'version-info']))
 manifest=json.loads((ROOT/'rust-source-manifest.json').read_text())
 assert all(digest(ROOT/k)==v for k,v in manifest.items())
 assert runtime['source_revision']==(ROOT/'rust-source-id').read_text().strip()
 assert runtime['source_revision']=='sha256:324d3da722f39883ba6bdced87119eb0e241e02061e088f008f3dbf0f9cb7c67'
 assert digest(binary)=='44448322dbe84c5e078e4004a5474a7e82a06658910b2654bde846c714f03e0b'
 assert cmd(['docker','image','inspect',BASE,'-f','{{.Id}}'])==BASE_ID
 for name in ['fulltext-http-final.json','http-native.json','screens-native/qa7-native-browser.json','upload-intent.json','vault.json','operations.json','assets-final.json','shell-assets.json']:
  assert read(name)['passed'],name
 transport=read('transport-after-expanded.json')
 failures=[r['name'] for r in transport['checks'] if not r['passed']]
 assert transport['passed'] and transport['count']>=36 and not failures
 assert transport['source_sha256']==digest(ROOT/'web/app.js'),'untested application source'
 context=OUT/'image-context';context.mkdir(exist_ok=False)
 shutil.copy2(binary,context/'shnas')
 shutil.copytree(ROOT/'web',context/'web')
 subprocess.run(['python3',str(ROOT/'scripts/precompress_assets.py'),str(context/'web'),'--manifest',str(context/'public-assets.json')],check=True)
 subprocess.run(['python3',str(ROOT/'scripts/verify_public_assets.py'),str(context/'web')],check=True)
 shutil.copy2(ROOT/'rust-source-manifest.json',context/'rust-source-manifest.json')
 web_manifest={p.relative_to(context/'web').as_posix():digest(p) for p in sorted((context/'web').rglob('*')) if p.is_file()}
 (context/'web-sha256.json').write_text(json.dumps(web_manifest,sort_keys=True,indent=2)+'\n')
 revision=cmd(['git','rev-parse','HEAD'])
 lines=[f'FROM {BASE}','USER root','COPY shnas /usr/local/bin/shnas',f'COPY web {WEB}','COPY public-assets.json /app/public-assets-r205.json','COPY web-sha256.json /app/web-sha256-r205.json','COPY rust-source-manifest.json /app/rust-source-manifest.json',f'ENV NAS_STATIC={WEB}',f'RUN chmod 0755 /usr/local/bin/shnas && chmod 0644 /app/public-assets-r205.json /app/web-sha256-r205.json /app/rust-source-manifest.json && find {WEB} -type d -exec chmod 0755 {{}} + && find {WEB} -type f -exec chmod 0644 {{}} +',f'LABEL org.opencontainers.image.version="2.2.3" org.opencontainers.image.revision="{revision}" com.shnas.release="r205-quality-qa7" com.shnas.release-approved="false" com.shnas.rust-source="{runtime["source_revision"]}"','USER nas','']
 (context/'Dockerfile').write_text('\n'.join(lines))
 with (OUT/'image-build.log').open('w') as log:
  subprocess.run(['docker','build','--pull=false','--network=none','-t',IMAGE,str(context)],check=True,stdout=log,stderr=subprocess.STDOUT)
 assert json.loads(cmd(['docker','run','--rm','--network','none',IMAGE,'shnas','version-info']))==runtime
 raw=cmd(['docker','run','--rm','--network','none',IMAGE,'sh','-c','cd "$NAS_STATIC" && find . -type f -exec sha256sum {} +'])
 actual={line.split('  ',1)[1].removeprefix('./'):line.split('  ',1)[0] for line in raw.splitlines()}
 assert actual==web_manifest,'image assets differ from validated package'
 actual_binary=cmd(['docker','run','--rm','--network','none',IMAGE,'sha256sum','/usr/local/bin/shnas']).split()[0]
 assert actual_binary==digest(binary)
 receipt={'image':IMAGE,'image_id':cmd(['docker','image','inspect',IMAGE,'-f','{{.Id}}']),'git_revision':revision,'runtime':runtime,'binary_sha256':actual_binary,'web_manifest_sha256':digest(context/'web-sha256.json'),'image_assets_verified':len(actual),'release_approved':False,'production_changed':False,'native_quality_gates_passed':True,'known_transport_failures':failures,'transport_test_total':transport['count'],'native_tests':{'http':read('http-native.json')['count'],'browser':len(read('screens-native/qa7-native-browser.json')['checks']),'upload_intent':read('upload-intent.json')['count']}}
 (OUT/'image-receipt.json').write_text(json.dumps(receipt,indent=2)+'\n');print(json.dumps(receipt,indent=2))
if __name__=='__main__':main()
