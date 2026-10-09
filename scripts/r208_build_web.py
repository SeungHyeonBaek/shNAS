#!/usr/bin/env python3
"""Package only the six changed frontend files on the unchanged r207 backend."""
from pathlib import Path
import gzip,hashlib,json,shutil,subprocess,tempfile
ROOT=Path('/home/ubuntu/my/shNAS')
BASE='shnas-rust:all-features-20261003-r207-upload-security'
TAG='shnas-rust:all-features-20261009-r208-media-viewer'
FILES=['app.js','shnas-player.js','index.html','sw.js','shnas-image-viewer.js','shnas-image-viewer.css']
OUT=ROOT/'artifacts/r208';OUT.mkdir(parents=True,exist_ok=True)
with tempfile.TemporaryDirectory(prefix='r208-web-package-') as tmp:
 context=Path(tmp);web=context/'web';web.mkdir()
 hashes={}
 for name in FILES:
  data=(ROOT/'web'/name).read_bytes();(web/name).write_bytes(data)
  (web/(name+'.gz')).write_bytes(gzip.compress(data,compresslevel=9,mtime=0))
  hashes[name]=hashlib.sha256(data).hexdigest()
 dockerfile='FROM '+BASE+'\nUSER root\nCOPY web/ /app/web/\nRUN '+ ' && '.join('rm -f /app/web/'+f+'.br' for f in FILES)+' && chmod 0644 '+ ' '.join('/app/web/'+f+' /app/web/'+f+'.gz' for f in FILES)+'\nUSER nas\n'
 (context/'Dockerfile').write_text(dockerfile)
 subprocess.run(['docker','build','-t',TAG,str(context)],check=True)
 receipt={'image':TAG,'base':BASE,'frontend_sha256':hashes,'image_id':subprocess.check_output(['docker','image','inspect',TAG,'--format','{{.Id}}'],text=True).strip(),'backend_rebuilt':False}
 (OUT/'package.json').write_text(json.dumps(receipt,indent=2)+'\n')
 print(json.dumps(receipt,indent=2))

