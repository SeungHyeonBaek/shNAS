#!/usr/bin/env python3
"""Diagnostic uploads to a new disposable process only; keep failed status/code."""
from pathlib import Path
import argparse,collections,concurrent.futures,hashlib,http.client,json,os,socket,sqlite3,tempfile,time
import r203_http_regression as fixture

def main():
 p=argparse.ArgumentParser();p.add_argument('--binary',type=Path,required=True);p.add_argument('--web',type=Path,required=True);p.add_argument('--output',type=Path,required=True);a=p.parse_args()
 a.binary=a.binary.resolve();a.web=a.web.resolve();os.sched_setaffinity(0,set(sorted(os.sched_getaffinity(0))[:2]))
 with tempfile.TemporaryDirectory(prefix='shnas-quota-diagnostic-') as tmp:
  root=Path(tmp)/'data';root.mkdir()
  with socket.socket() as sock:sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
  with fixture.server(a.binary,root,a.web,port):pass
  with sqlite3.connect(root/'.shnas.db') as db:
   db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES('probe-user','probe-user','admin',?,1099511627776,'active',?,0,0)",(fixture.verifier(),int(time.time())))
  home=root/'homes/probe-user';home.mkdir();large=home/'large';large.mkdir()
  for i in range(10000):(large/f'entry-{i:05}.bin').write_bytes(b'test')
  payload=b'u'*65536;expected=hashlib.sha256(payload).digest()
  with fixture.server(a.binary,root,a.web,port) as client:
   client.login('probe-user');jar=next(h.cookiejar for h in client.opener.handlers if hasattr(h,'cookiejar'))
   headers={'Cookie':'; '.join(c.name+'='+c.value for c in jar),'X-CSRF-Token':client.csrf,'Content-Type':'application/octet-stream'}
   def worker(index):
    connection=http.client.HTTPConnection('127.0.0.1',port,timeout=30);rows=[]
    try:
     for n in range(128):
      name=f'diagnostic-{index}-{n}.bin';started=time.perf_counter()
      connection.request('PUT','/api/v2/files/upload?scope=home&path=&name='+name,body=payload,headers=headers)
      r=connection.getresponse();raw=r.read();row={'name':name,'status':r.status,'ms':(time.perf_counter()-started)*1000}
      if r.status!=201:
       try:
        v=json.loads(raw);err=v.get('error');code=err.get('code') if isinstance(err,dict) else err
       except (ValueError,AttributeError):code='unparseable-response'
       row['error_code']=str(code)[:100];vfs=os.statvfs(home);row['available_bytes']=vfs.f_bavail*vfs.f_frsize
      rows.append(row)
    finally:connection.close()
    return rows
   started=time.perf_counter()
   with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:rows=[v for part in pool.map(worker,range(4)) for v in part]
   elapsed=time.perf_counter()-started
   exact=True
   for row in rows:
    target=home/row['name']
    if row['status']==201:exact=exact and target.is_file() and hashlib.sha256(target.read_bytes()).digest()==expected
    else:exact=exact and not target.exists()
   with sqlite3.connect(root/'.shnas.db') as db:
    usage=db.execute("SELECT * FROM user_usage WHERE user_id='probe-user'").fetchall()
    reservations=db.execute('SELECT count(*),COALESCE(sum(bytes),0) FROM quota_reservations').fetchone()
   failures=[r for r in rows if r['status']!=201]
   result={'passed':not failures and exact,'requests':len(rows),'concurrency':4,'quota_bytes':1099511627776,'elapsed_seconds':elapsed,'statuses':dict(collections.Counter(str(r['status']) for r in rows)),'failures':failures,'published_files_exact':exact,'remaining_reservations':reservations,'usage_rows':usage,'binary_sha256':hashlib.sha256(a.binary.read_bytes()).hexdigest(),'data':'new temporary synthetic fixtures; no retries; no existing server accepted'}
   a.output.write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2));return 0 if result['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
