#!/usr/bin/env python3
"""Read-only post-deployment checks: public assets, health, image and binary hashes."""
from pathlib import Path
import datetime,gzip,hashlib,json,re,subprocess,urllib.request
ROOT=Path('/home/ubuntu/my/shNAS');OUT=ROOT/'artifacts/r208'
receipt=json.loads((OUT/'package.json').read_text())
checks=[]
def check(name,ok,detail=None):
 checks.append({'name':name,'passed':bool(ok),'detail':detail})
def fetch(url):
 req=urllib.request.Request(url,headers={'Accept-Encoding':'gzip','User-Agent':'shNAS-r208-readonly-verification'})
 with urllib.request.urlopen(req,timeout=15) as r:
  body=r.read(3000000);encoding=r.headers.get('Content-Encoding','')
  if encoding=='gzip':body=gzip.decompress(body)
  return body,{'status':r.status,'encoding':encoding,'cache_control':r.headers.get('Cache-Control','')}
for origin in ['http://127.0.0.1:56534','https://shnas.cloud']:
 try:
  body,headers=fetch(origin+'/api/health');health=json.loads(body)
  check(origin+' health',health.get('status')=='ok' and health.get('recovery',{}).get('db_quick_check')=='ok',health)
  body,headers=fetch(origin+'/');check(origin+' release markup',b'r208-media-viewer' in body,headers)
  for name,expected in receipt['frontend_sha256'].items():
   body,headers=fetch(origin+'/assets/'+name+'?v=20261009-r208-media-viewer')
   wire_hash=hashlib.sha256(body).hexdigest();beacons=0
   # The public edge inserts its existing Cloudflare Insights script into HTML.
   # Remove only that exact provider script; all other bytes must still match.
   if name=='index.html' and origin=='https://shnas.cloud':
    body,beacons=re.subn(rb'<script\b[^>]*\bsrc="https://static\.cloudflareinsights\.com/beacon\.min\.js/[^\"]*"[^>]*></script>\n?',b'',body,count=1)
   actual=hashlib.sha256(body).hexdigest()
   check(origin+' '+name,actual==expected,{'sha256':actual,'wire_sha256':wire_hash,'edge_analytics_insertions':beacons,**headers})
 except Exception as error:check(origin+' reachable',False,str(error))
actual=subprocess.check_output(['docker','exec','shnas-web','sha256sum','/usr/local/bin/shnas'],text=True).split()[0]
check('backend binary unchanged',actual=='431d9919ba4b6461556b38a30822fafe5809706a29b57049e4c08aadb35b29a4',actual)
image_id=subprocess.check_output(['docker','inspect','shnas-web','--format','{{.Image}}'],text=True).strip()
check('running image equals tested package',image_id==receipt['image_id'],image_id)
report={'timestamp':datetime.datetime.now(datetime.timezone.utc).isoformat(),'checks':checks,'passed':all(c['passed'] for c in checks),'web_image':receipt['image'],'backend_rebuilt':False}
(OUT/'deployment.json').write_text(json.dumps(report,indent=2)+'\n')
print(json.dumps({'passed':report['passed'],'checks':len(checks),'failures':[c for c in checks if not c['passed']]},indent=2))
raise SystemExit(0 if report['passed'] else 1)

