#!/usr/bin/env python3
"""Disposable authenticated benchmark; cannot target an existing server.
Reports closed-loop completion latency, not an internet/production SLA.
"""
import argparse, concurrent.futures, hashlib, http.client, json, os
from pathlib import Path
import socket, sqlite3, subprocess, tempfile, time, urllib.parse
import r203_http_regression as fixture

def percentile(values,p):
    a=sorted(values);x=(len(a)-1)*p;i=int(x);j=min(i+1,len(a)-1)
    return a[i]+(a[j]-a[i])*(x-i)

def usage(pid):
    fields=Path(f'/proc/{pid}/stat').read_text().split();ticks=os.sysconf('SC_CLK_TCK')
    return (int(fields[13])+int(fields[14]))/ticks

def rss(pid):
    for line in Path(f'/proc/{pid}/status').read_text().splitlines():
        if line.startswith('VmRSS:'):return int(line.split()[1])*1024
    return 0

def request(port,method,path,headers=None,data=None):
    c=http.client.HTTPConnection('127.0.0.1',port,timeout=30)
    try:
        c.request(method,path,body=data,headers=headers or {});r=c.getresponse();body=r.read()
        return r.status,dict(r.getheaders()),body
    finally:c.close()

def bench(port,pid,name,path,headers,count,concurrency,method='GET',size=None,duration=3.0):
    cpu=usage(pid);begin=time.perf_counter();deadline=begin+(duration if method=='GET' else 0)
    def worker(i,n):
        conn=http.client.HTTPConnection('127.0.0.1',port,timeout=30);rows=[]
        try:
            j=0
            while (j<n or time.perf_counter()<deadline) and j<100000:
                j+=1
                target=path if method=='GET' else path+f'upload-{i:02d}-{j:05d}.bin'
                data=b'u'*(size or 0) if method=='PUT' else None
                started=time.perf_counter()
                try:
                    conn.request(method,target,body=data,headers=headers);response=conn.getresponse();raw=response.read()
                    status=response.status
                    if method=='GET' and size is not None and status==200 and len(raw)!=size:status=598
                    rows.append((1000*(time.perf_counter()-started),status,len(raw)))
                except (OSError,http.client.HTTPException):
                    rows.append((1000*(time.perf_counter()-started),599,0));conn.close()
        finally:conn.close()
        return rows
    with concurrent.futures.ThreadPoolExecutor(max_workers=concurrency) as pool:
        futures=[pool.submit(worker,i,count//concurrency+(i<count%concurrency)) for i in range(concurrency)]
        rows=[row for f in futures for row in f.result()]
    elapsed=time.perf_counter()-begin;lat=[r[0] for r in rows];statuses={}
    for _,s,_ in rows:statuses[str(s)]=statuses.get(str(s),0)+1
    out={'workload':name,'requests':len(rows),'minimum_requests':count,'concurrency':concurrency,'elapsed_seconds':elapsed,
         'requests_per_second':len(rows)/elapsed,'latency_ms':{k:percentile(lat,p) for k,p in [('p50',.5),('p95',.95),('p99',.99)]},
         'statuses':statuses,'bytes':sum(r[2] for r in rows),'cpu_seconds':usage(pid)-cpu,'rss_bytes_after':rss(pid)}
    out['successful']=all(s in ('200','201','206') for s in statuses)
    return out

def main():
    p=argparse.ArgumentParser();p.add_argument('--binary',type=Path,required=True);p.add_argument('--web',type=Path,required=True)
    p.add_argument('--output',type=Path,required=True);p.add_argument('--label',required=True);p.add_argument('--entries',type=int,default=10000)
    p.add_argument('--requests',type=int,default=192);p.add_argument('--trials',type=int,default=3)
    a=p.parse_args();assert 1000<=a.entries<=100000 and 16<=a.requests<=1000 and 1<=a.trials<=5
    a.binary=a.binary.resolve();a.web=a.web.resolve();cpus=sorted(os.sched_getaffinity(0))[:2]
    os.sched_setaffinity(0,set(cpus));all_results=[]
    for trial in range(a.trials):
      with tempfile.TemporaryDirectory(prefix='shnas-r204-bench-') as tmp:
        root=Path(tmp)/'data';root.mkdir()
        with socket.socket() as s:s.bind(('127.0.0.1',0));port=s.getsockname()[1]
        with fixture.server(a.binary,root,a.web,port):pass
        conn=sqlite3.connect(root/'.shnas.db')
        conn.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES('perf-user','perf-user','admin',?,1099511627776,'active',?,0,0)",(fixture.verifier(),int(time.time())))
        conn.commit();conn.close()
        home=root/'homes/perf-user';home.mkdir(parents=True);large=home/'large';large.mkdir()
        for i in range(a.entries):(large/f'file-{i:07d}.bin').write_bytes(b'test')
        small=(bytes(range(256))*256);(home/'small.bin').write_bytes(small)
        (home/'large.bin').write_bytes(small*128)
        env={k:v for k,v in os.environ.items() if not k.startswith(('NAS_','COMPOSE_'))}
        env.update(NAS_ROOT=str(root),NAS_DB=str(root/'.shnas.db'),NAS_STATIC=str(a.web),NAS_HOST='127.0.0.1',NAS_PORT=str(port),NAS_SECRET=fixture.SECRET,NAS_BOOTSTRAP_TOKEN='r204-fixture',NAS_TOTAL_QUOTA_BYTES='0',NAS_HTTP_OFFLOAD_FILES='0',NAS_DIRECT_DOWNLOAD='1',NAS_LIST_LEGACY_MAX_ENTRIES='2000')
        log=tempfile.TemporaryFile();process=subprocess.Popen([str(a.binary),'server'],env=env,stdout=log,stderr=log)
        try:
            for _ in range(200):
                if process.poll() is not None:raise RuntimeError('fixture exited')
                try:
                    if request(port,'GET','/api/health')[0]==200:break
                except OSError:pass
                time.sleep(.05)
            else:raise RuntimeError('fixture not ready')
            client=fixture.Client(f'http://127.0.0.1:{port}');client.login('perf-user')
            jar=next(x.cookiejar for x in client.opener.handlers if hasattr(x,'cookiejar'))
            headers={'Cookie':'; '.join(c.name+'='+c.value for c in jar),'X-CSRF-Token':client.csrf}
            base='/api/v2/files/list?scope=home&path=large&paged=1&limit=300&sort=name'
            started=time.perf_counter();status,_,body=request(port,'GET',base,headers);first=json.loads(body)
            cold_ms=1000*(time.perf_counter()-started);assert status==200 and first['total']==a.entries
            cursor=first['next_cursor'];seen={r['path'] for r in first['items']};deep=base
            started=time.perf_counter()
            while cursor:
                deep=base+'&cursor='+urllib.parse.quote(cursor,safe='')
                status,_,body=request(port,'GET',deep,headers);page=json.loads(body);assert status==200
                for row in page['items']:assert row['path'] not in seen;seen.add(row['path'])
                cursor=page['next_cursor']
            walk_ms=1000*(time.perf_counter()-started);assert len(seen)==a.entries
            status,_,raw=request(port,'GET','/api/v2/files/download?scope=home&path=small.bin',headers)
            assert status==200 and hashlib.sha256(raw).digest()==hashlib.sha256(small).digest()
            workloads=[('list-first-c1',base,1,None),('list-first-c8',base,8,None),('list-deep-c8',deep,8,None),('download-64KiB-c1','/api/v2/files/download?scope=home&path=small.bin',1,len(small)),('download-64KiB-c8','/api/v2/files/download?scope=home&path=small.bin',8,len(small)),('static-app-gzip-c8','/assets/shnas.css?v=r204-benchmark',8,None)]
            results=[]
            for name,path,c,size in workloads:
                hdr=dict(headers) if not name.startswith('static') else {'Accept-Encoding':'gzip'}
                request(port,'GET',path,hdr)
                results.append(bench(port,process.pid,name,path,hdr,a.requests,c,size=size))
            results.append(bench(port,process.pid,'download-8MiB-c4','/api/v2/files/download?scope=home&path=large.bin',headers,24,4,size=8*1024**2))
            results.append(bench(port,process.pid,'upload-64KiB-c4','/api/v2/files/upload?scope=home&path=&name=',headers,32,4,method='PUT',size=65536))
            all_results.append({'trial':trial+1,'cold_directory_ms':cold_ms,'remaining_directory_walk_ms':walk_ms,'workloads':results})
            print(json.dumps({'label':a.label,'trial':trial+1,'cold_directory_ms':round(cold_ms,2),'rps':{r['workload']:round(r['requests_per_second'],1) for r in results},'successful':all(r['successful'] for r in results)}),flush=True)
        finally:
            process.terminate()
            try:process.wait(timeout=10)
            except subprocess.TimeoutExpired:process.kill();process.wait()
            log.close()
    out={'label':a.label,'binary_sha256':hashlib.sha256(a.binary.read_bytes()).hexdigest(),'entries':a.entries,'affinity':cpus,'trials':all_results,'conditions':{'transport':'loopback HTTP/1.1 keepalive','dataset':'synthetic','durability':'default, unchanged','cache':'warm per workload; first directory scan separately reported','load':'closed-loop; no automatic retry','shared_host':True,'minimum_read_workload_seconds':3.0}}
    a.output.write_text(json.dumps(out,indent=2)+'\n')
    assert all(w['successful'] for t in all_results for w in t['workloads']),'request failures; no performance win may be claimed'
if __name__=='__main__':main()
