#!/usr/bin/env python3
"""Read/write only fresh synthetic fixtures; no existing server or data-root argument."""
from pathlib import Path
import argparse,hashlib,json,os,socket,sqlite3,subprocess,tempfile,time
import r203_http_regression as fixture

def main():
 p=argparse.ArgumentParser();p.add_argument('--binary',type=Path,required=True);p.add_argument('--web',type=Path,required=True);p.add_argument('--output',type=Path,required=True);a=p.parse_args()
 binary=a.binary.resolve();web=a.web.resolve();checks=[]
 def check(name,condition,detail=None):checks.append({'name':name,'passed':bool(condition),'detail':detail})
 with tempfile.TemporaryDirectory(prefix='shnas-qa6-fulltext-http-') as tmp:
  root=Path(tmp)/'data';root.mkdir()
  with socket.socket() as sock:sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
  with fixture.server(binary,root,web,port):pass
  with sqlite3.connect(root/'.shnas.db') as db:
   for ident in ['qa6-owner','qa6-peer']:
    db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,'user',?,1073741824,'active',?,0,0)",(ident,ident,fixture.verifier(),int(time.time())))
    (root/'homes'/ident).mkdir(parents=True,exist_ok=True)
  # Larger than the maximum legacy catalog text budget (262144 bytes),
  # smaller than the fulltext extractor budget. This isolates the FTS path.
  padding=' neutralpadding'*22000
  source=root/'homes/qa6-owner/report.txt';source.write_text('originaltoken confidential fixture body'+padding,encoding='utf8')
  small=root/'homes/qa6-owner/small.txt';small.write_text('catalogtoken unchanged small fixture',encoding='utf8')
  env={k:v for k,v in os.environ.items() if not k.startswith(('NAS_','COMPOSE_'))}
  env.update(NAS_ROOT=str(root),NAS_DB=str(root/'.shnas.db'),NAS_STATIC=str(web),NAS_HOST='127.0.0.1',NAS_SECRET=fixture.SECRET,NAS_TOTAL_QUOTA_BYTES='0')
  def index():
   result=subprocess.run([str(binary),'catalog-worker-once'],env=env,capture_output=True,text=True,timeout=45)
   if result.returncode:raise RuntimeError('isolated catalog worker failed: '+result.stderr[-1000:])
   return json.loads(result.stdout)
  index()
  with sqlite3.connect(root/'.shnas.db') as db:
   legacy=db.execute("SELECT search_text FROM file_catalog WHERE namespace='home:qa6-owner' AND path='report.txt'").fetchone()
   check('large-fixture-excludes-legacy-content-index',source.stat().st_size>262144 and legacy==('',))
  with fixture.server(binary,root,web,port) as anonymous:
   owner=fixture.Client(anonymous.base);owner.login('qa6-owner');peer=fixture.Client(anonymous.base);peer.login('qa6-peer')
   status,body=owner.request('GET','/api/v2/search?scope=home&q=originaltoken');items=(body or {}).get('items',[])
   check('body-search-returns-file-and-snippet',status==200 and any(x.get('path')=='report.txt' and 'originaltoken' in x.get('snippet','') for x in items),{'status':status,'count':len(items)})
   check('anonymous-fulltext-query-denied',anonymous.request('GET','/api/v2/search?scope=home&q=originaltoken')[0]==401)
   status,body=peer.request('GET','/api/v2/search?scope=home&q=originaltoken');check('peer-cannot-search-owner-body',status==200 and not (body or {}).get('items',[]))
   # Model the interval after catalog invalidation but before text extraction.
   with sqlite3.connect(root/'.shnas.db') as db:
    affected=db.execute("UPDATE file_catalog SET modified_ns=modified_ns+1 WHERE namespace='home:qa6-owner' AND path='report.txt'").rowcount
    revisions=db.execute("SELECT f.namespace,f.path,f.modified_ns,d.modified_ns,f.search_text FROM file_catalog f LEFT JOIN fulltext_documents d ON f.namespace=d.namespace AND f.path=d.path WHERE f.path='report.txt'").fetchall()
   status,body=owner.request('GET','/api/v2/search?scope=home&q=originaltoken');check('http-hides-stale-body-before-reindex',status==200 and not (body or {}).get('items',[]),{'status':status,'updated_rows':affected,'revisions':revisions,'response':body})
   # Keep the real catalog/FD identity and age only the FTS observation.
   # An unchanged small file remains discoverable through its current legacy
   # body index, while the obsolete FTS snippet must still be excluded.
   with sqlite3.connect(root/'.shnas.db') as db:
    stale_rows=db.execute("UPDATE fulltext_documents SET modified_ns=modified_ns-1 WHERE namespace='home:qa6-owner' AND path='small.txt'").rowcount
    catalog_identity=db.execute("SELECT size,modified_ns,ctime_ns,device,inode FROM file_catalog WHERE namespace='home:qa6-owner' AND path='small.txt'").fetchone()
   metadata=small.stat()
   assert catalog_identity==(metadata.st_size,metadata.st_mtime_ns,metadata.st_ctime_ns,metadata.st_dev,metadata.st_ino),'current legacy fixture does not match its actual file'
   small_status,small_body=owner.request('GET','/api/v2/search?scope=home&q=catalogtoken')
   small_items=(small_body or {}).get('items',[])
   check('legacy-small-file-remains-searchable-without-stale-fts-snippet',stale_rows==1 and small_status==200 and len(small_items)==1 and small_items[0].get('path')=='small.txt' and small_items[0].get('match_kind')=='metadata' and 'snippet' not in small_items[0],{'status':small_status,'stale_fts_rows':stale_rows,'count':len(small_items)})
   # A fabricated catalog identity is not evidence of the current file, even
   # when a legacy body token matches. Rejection also invalidates its text and
   # queues observation, which the production worker below will repair.
   with sqlite3.connect(root/'.shnas.db') as db:
    db.execute("UPDATE file_catalog SET modified_ns=modified_ns+1 WHERE namespace='home:qa6-owner' AND path='small.txt'")
   mismatch_status,mismatch_body=owner.request('GET','/api/v2/search?scope=home&q=catalogtoken')
   check('mismatched-catalog-identity-does-not-publish-a-legacy-result',mismatch_status==200 and not (mismatch_body or {}).get('items',[]),{'status':mismatch_status})
   source.write_text('replacementtoken newly indexed contents'+padding,encoding='utf8');index()
   status,body=owner.request('GET','/api/v2/search?scope=home&q=replacementtoken');check('modified-source-is-reindexed',status==200 and any(x.get('path')=='report.txt' for x in (body or {}).get('items',[])))
   status,body=owner.request('GET','/api/v2/search?scope=home&q=originaltoken');check('reindex-removes-previous-body-match',status==200 and not (body or {}).get('items',[]))
  with fixture.server(binary,root,web,port) as owner:
   owner.login('qa6-owner');status,body=owner.request('GET','/api/v2/search?scope=home&q=replacementtoken');check('index-survives-restart',status==200 and len((body or {}).get('items',[]))==1)
   source.unlink();index();status,body=owner.request('GET','/api/v2/search?scope=home&q=replacementtoken');check('removed-file-has-no-search-result',status==200 and not (body or {}).get('items',[]))
  with sqlite3.connect(root/'.shnas.db') as db:
   check('database-integrity-clean',db.execute('PRAGMA quick_check').fetchone()[0]=='ok' and not db.execute('PRAGMA foreign_key_check').fetchall())
 result={'passed':all(c['passed'] for c in checks),'count':len(checks),'checks':checks,'binary_sha256':hashlib.sha256(binary.read_bytes()).hexdigest(),'runtime':json.loads(subprocess.check_output([str(binary),'version-info'])),'data':'fresh temporary synthetic fixtures only; stale-revision interval explicitly simulated'}
 a.output.write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2));return 0 if result['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
