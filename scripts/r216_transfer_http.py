#!/usr/bin/env python3
"""Bounded transfer integrity/throughput tests. Only disposable server and generated files."""
from pathlib import Path
import argparse,concurrent.futures,hashlib,io,json,os,socket,sqlite3,time,urllib.parse,urllib.request,urllib.error,zipfile
from r205_foundation_http import Client,server,verifier

def main():
 p=argparse.ArgumentParser();p.add_argument('--binary',type=Path,required=True);p.add_argument('--web',type=Path,required=True);p.add_argument('--output',type=Path,required=True);p.add_argument('--jobs',action='store_true');a=p.parse_args();a.output.mkdir(parents=True,exist_ok=True)
 import tempfile
 checks=[];timings=[]
 def check(name,ok,detail=None):checks.append({'name':name,'passed':bool(ok),'detail':detail});print(('PASS ' if ok else 'FAIL ')+name+('' if ok else ' '+repr(detail)[:400]),flush=True)
 with tempfile.TemporaryDirectory(prefix='transfer-http-',dir=a.output) as tmp:
  root=Path(tmp)/'data';root.mkdir()
  with socket.socket() as s:s.bind(('127.0.0.1',0));port=s.getsockname()[1]
  env={'NAS_HTTP_OFFLOAD_FILES':'0','NAS_DIRECT_DOWNLOAD':'1'}
  with server(a.binary.resolve(),root,a.web.resolve(),port,extra_env=env):pass
  with sqlite3.connect(root/'.shnas.db') as c:
   for uid in ['transfer-a','transfer-b']:
    c.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");c.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,'user',?,2147483648,'active',?,0,0)",(uid,uid,verifier(),int(time.time())));(root/'homes'/uid).mkdir(parents=True,exist_ok=True)
   c.execute("UPDATE feature_flags SET enabled=1 WHERE name='resumable_upload'")
  with server(a.binary.resolve(),root,a.web.resolve(),port,extra_env=env) as anon:
   u=Client(anon.base);u.login('transfer-a');b=Client(anon.base);b.login('transfer-b')
   def raw(method,path,data=None,headers=None,client=u):
    h=dict(headers or {});h['X-CSRF-Token']=client.csrf;req=urllib.request.Request(client.base+path,data=data,headers=h,method=method)
    try:r=client.opener.open(req,timeout=120)
    except urllib.error.HTTPError as e:r=e
    with r:return r.status,{k.lower():v for k,v in r.headers.items()},r.read()
   for size in [0,1,8*1024**2,64*1024**2]:
    data=os.urandom(size);part=4*1024**2;name=f'검증-{size}.bin';body={'v':1,'scope':'home','path':'','name':name,'total_bytes':size,'part_size':part,'idempotency_key':'test-'+str(size)}
    status,d=u.request('POST','/api/v2/uploads/resumable',body);assert status==201,(status,d);id=d['id'];url=d['upload_url'];check(f'{size} idempotent create',u.request('POST','/api/v2/uploads/resumable',body)[1]['id']==id)
    check(f'{size} cross-user status denied',b.request('GET',url+'?parts=1')[0]==404)
    started=time.monotonic()
    def send(i):
     import http.client,urllib.parse
     start=i*part;end=min(size,start+part);parsed=urllib.parse.urlsplit(u.base);connection=http.client.HTTPConnection(parsed.hostname,parsed.port,timeout=90);headers={'Content-Type':'application/octet-stream','Content-Range':f'bytes {start}-{end-1}/{size}','X-CSRF-Token':u.csrf,'Cookie':'; '.join(c.name+'='+c.value for c in next(h.cookiejar for h in u.opener.handlers if hasattr(h,"cookiejar")))}
     try:
      try:connection.request('PUT',url+'?part='+str(i),data[start:end],headers)
      except BrokenPipeError:pass
      response=connection.getresponse();status=response.status;reply=response.read();
      if status!=200:print('PART FAILURE',size,i,status,reply.decode(errors='replace')[:1000],flush=True)
      return status
     finally:connection.close()
    indices=list(range((size+part-1)//part));
    with concurrent.futures.ThreadPoolExecutor(max_workers=3) as pool:results=list(pool.map(send,reversed(indices)))
    check(f'{size} out-of-order parts accepted',all(x==200 for x in results))
    if indices:check(f'{size} duplicate part is idempotent',send(indices[0])==200)
    status,d=u.request('POST','/api/v2/uploads/resumable/complete',{'v':1,'id':id});check(f'{size} commit acknowledged',status==201 and d.get('state')=='complete',d if status!=201 else None)
    timings.append({'kind':'parallel_upload','bytes':size,'seconds':time.monotonic()-started});check(f'{size} stored SHA256 exact',hashlib.sha256((root/'homes/transfer-a'/d['path']).read_bytes()).digest()==hashlib.sha256(data).digest())
    status,ticket=u.request('POST','/api/v2/files/download-ticket',{'v':1,'scope':'home','path':d['path']});check(f'{size} unscanned ticket fails closed',status==503 and ticket.get('error',{}).get('code')=='antivirus-scan-unavailable',ticket);ticketurl='/api/v2/files/download?'+urllib.parse.urlencode({'scope':'home','path':d['path']})
    started=time.monotonic();status,h,got=raw('GET',ticketurl);timings.append({'kind':'ticket_download','bytes':size,'seconds':time.monotonic()-started});check(f'{size} download SHA256 exact',status==200 and hashlib.sha256(got).digest()==hashlib.sha256(data).digest())
    if size:
     status,h,got=raw('GET',ticketurl,headers={'Range':'bytes=0-0'});check(f'{size} one-byte range',status==206 and got==data[:1])
     status,h,got=raw('GET',ticketurl,headers={'Range':'bytes=-1'});check(f'{size} suffix range',status==206 and got==data[-1:])
     status,h,got=raw('GET',ticketurl,headers={'Range':'bytes=0-0','If-Range':'"changed-file"'});check(f'{size} stale If-Range returns full body',status==200 and got==data)
     status,h,got=raw('GET',ticketurl,headers={'Range':f'bytes={size}-'});check(f'{size} unsatisfiable range contains total',status==416 and h.get('content-range')==f'bytes */{size}',{'status':status,'headers':h})
     status,h,got=raw('HEAD',ticketurl,headers={'Range':'bytes=0-0'});check(f'{size} HEAD ignores Range',status==200 and int(h.get('content-length',-1))==size and not got,{'status':status,'headers':h})
    again=u.request('POST','/api/v2/uploads/resumable/complete',{'v':1,'id':id});check(f'{size} lost commit response safe to retry',again[1].get('state')=='complete')
   body={'v':1,'scope':'home','path':'','name':'cancel.bin','total_bytes':1024,'part_size':4*1024**2};status,d=u.request('POST','/api/v2/uploads/resumable',body);assert status==201
   check('incomplete cannot publish',u.request('POST','/api/v2/uploads/resumable/complete',{'v':1,'id':d['id']})[0]!=201)
   check('cancel acknowledged',u.request('DELETE',d['upload_url'])[0]==200);check('cancel cannot publish later',u.request('POST','/api/v2/uploads/resumable/complete',{'v':1,'id':d['id']})[0]!=201)
   home=root/'homes/transfer-a';(home/'A').mkdir();(home/'B').mkdir();(home/'A/same.txt').write_text('first');(home/'B/same.txt').write_text('second');(home/'A/empty').mkdir();(home/'A/link').symlink_to('/etc/passwd')
   body=json.dumps({'v':1,'scope':'home','paths':['A/same.txt','B/same.txt']}).encode();status,h,got=raw('POST','/api/v2/files/archive',body,{'Content-Type':'application/json'});
   if status==200:
    z=zipfile.ZipFile(io.BytesIO(got));check('archive never drops equal basenames',len(z.namelist())==2 and set(z.read(n) for n in z.namelist())=={b'first',b'second'},z.namelist())
   else:check('archive never drops equal basenames',False,(status,got[:300]))
   body=json.dumps({'v':1,'scope':'home','paths':['A']}).encode();status,h,got=raw('POST','/api/v2/files/archive',body,{'Content-Type':'application/json'});z=zipfile.ZipFile(io.BytesIO(got));check('archive preserves empty dirs and excludes symlinks','A/empty/' in z.namelist() and 'A/link' not in z.namelist())
   data=os.urandom(16*1024**2);(home/'media.mp4').write_bytes(data);started=time.monotonic();status,h,got=raw('POST','/api/v2/files/archive',json.dumps({'v':1,'scope':'home','paths':['media.mp4']}).encode(),{'Content-Type':'application/json'});timings.append({'kind':'archive_compressed_media','bytes':len(data),'seconds':time.monotonic()-started});z=zipfile.ZipFile(io.BytesIO(got));check('media ZIP content exact',z.read('media.mp4')==data);check('compressed media not redundantly deflated',z.getinfo('media.mp4').compress_type==zipfile.ZIP_STORED)
   if a.jobs:
    selection={'v':1,'scope':'home','paths':['A/same.txt','B/same.txt'],'idempotency_key':'archive-fixture-key'}
    code,job=u.request('POST','/api/v2/files/archive-jobs',selection);assert code in [200,202],(code,job);jid=job['id']
    check('archive create retry returns same job',u.request('POST','/api/v2/files/archive-jobs',selection)[1]['id']==jid)
    check('archive create conflict rejected',u.request('POST','/api/v2/files/archive-jobs',{**selection,'paths':['media.mp4']})[0]==409)
    check('archive jobs hidden from other principal',b.request('GET','/api/v2/files/archive-jobs/'+jid)[0]==404)
    for _ in range(300):
     code,job=u.request('GET','/api/v2/files/archive-jobs/'+jid)
     if job.get('state') in ['ready','failed']:break
     time.sleep(.02)
    check('archive prepared asynchronously',job.get('state')=='ready',job.get('error'));assert job['state']=='ready'
    status,h,whole=raw('GET',job['url']);z=zipfile.ZipFile(io.BytesIO(whole));check('prepared ZIP has both equal basenames',set(z.read(n) for n in z.namelist())=={b'first',b'second'},z.namelist())
    check('archive capability guessed signature denied',raw('GET',job['url'][:-1]+'!')[0]==404)
    status,h,none=raw('HEAD',job['url'],headers={'Range':'bytes=0-0'});check('archive HEAD full length',status==200 and int(h['content-length'])==len(whole) and not none)
    def range_request(i):
     start=i*5;end=min(len(whole)-1,start+50);code,headers,data=raw('GET',job['url'],headers={'Range':f'bytes={start}-{end}'});return code==206 and data==whole[start:end+1]
    with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:check('concurrent archive ranges never share file offsets',all(pool.map(range_request,range(8))))
    check('lost archive create can be looked up',u.request('GET','/api/v2/files/archive-jobs?key=archive-fixture-key')[1].get('job',{}).get('id')==jid)
    check('cancel prepared archive acknowledged',u.request('DELETE','/api/v2/files/archive-jobs/'+jid)[0]==200);check('cancel revokes archive capability',raw('GET',job['url'])[0]==404)
    check('ZIP temporary paths never exposed',not list((root/'.archive-downloads').iterdir()))
    # Large offsets without allocating/transferring a 5 GiB payload: sparse fixture.
    big=home/'range-over-4g.bin';big_size=5*1024**3
    with big.open('wb') as f:f.seek(big_size-1);f.write(b'Z')
    ticket={'url':'/api/v2/files/download?'+urllib.parse.urlencode({'scope':'home','path':big.name})}
    code,headers,data=raw('HEAD',ticket['url']);check('5GiB sparse file HEAD uses 64-bit length',code==200 and int(headers.get('content-length',-1))==big_size)
    code,headers,data=raw('GET',ticket['url'],headers={'Range':f'bytes={big_size-16}-'});check('range beyond 4GiB returns exact tail',code==206 and data==bytes(15)+b'Z')
    code,headers,data=raw('GET',ticket['url'],headers={'If-Match':'"different-version"'});check('If-Match rejects changed representation',code==412 and not data)
    big.unlink()
    # The source account/session is revalidated even for a valid bearer URL.
    selection['idempotency_key']='archive-revoke-key';code,job=u.request('POST','/api/v2/files/archive-jobs',selection);assert code in [200,202]
    for _ in range(300):
     code,job=u.request('GET','/api/v2/files/archive-jobs/'+job['id'])
     if job.get('state')=='ready':break
     time.sleep(.02)
    assert job['state']=='ready'
    with sqlite3.connect(root/'.shnas.db') as c:c.execute("UPDATE users SET state='disabled' WHERE id='transfer-a'")
    check('disabled account cannot download prepared ZIP',raw('GET',job['url'])[0]==404)
   with sqlite3.connect(root/'.shnas.db') as c:check('fixture database intact',c.execute('PRAGMA quick_check').fetchone()[0]=='ok')
 report={'passed':all(c['passed'] for c in checks),'count':len(checks),'checks':checks,'timings':timings,'binary_sha256':hashlib.sha256(a.binary.read_bytes()).hexdigest(),'scope':'synthetic loopback fixture, not WAN or physical-device throughput'};(a.output/'result.json').write_text(json.dumps(report,ensure_ascii=False,indent=2));print(json.dumps({'passed':report['passed'],'count':len(checks),'failed':[c['name'] for c in checks if not c['passed']]}))
 return 0 if report['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
