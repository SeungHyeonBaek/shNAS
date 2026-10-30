#!/usr/bin/env python3
"""Same-host authenticated API comparison, synthetic data, no production targets.
Measures only app catalog and Office session construction (not Office conversion).
"""
from pathlib import Path
import argparse,collections,concurrent.futures,hashlib,http.client,json,os,sqlite3,statistics,tempfile,time
import r203_http_regression as fixture
from r205_apps_http import freeport,serve

def login(port):
    c=http.client.HTTPConnection('127.0.0.1',port,timeout=15)
    c.request('POST','/api/v2/login',json.dumps({'username':'qa10-admin','password':fixture.PASSWORD}),{'Content-Type':'application/json'})
    r=c.getresponse();raw=r.read();assert r.status==200,(r.status,raw[:100]);body=json.loads(raw)
    cookies='; '.join(v.split(';',1)[0] for k,v in r.getheaders() if k.lower()=='set-cookie');c.close()
    return {'Cookie':cookies,'X-CSRF-Token':body['csrf'],'Content-Type':'application/json'}

def run(binary,web):
    with tempfile.TemporaryDirectory(prefix='shnas-app-perf-') as d:
        root=Path(d)/'data';root.mkdir();port=freeport()
        with fixture.server(binary,root,web,port):pass
        with sqlite3.connect(root/'.shnas.db') as db:
            db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES('qa10-admin','qa10-admin','admin',?,1073741824,'active',?,0,0)",(fixture.verifier(),int(time.time())))
        home=root/'homes/qa10-admin';home.mkdir(parents=True,exist_ok=True);(home/'test.rtf').write_text('{\\rtf1 benchmark synthetic document}')
        result={}
        with serve(binary,root,web,port):
            headers=login(port)
            for name,method,path,body in [('apps_catalog','GET','/api/v2/apps',None),('office_session','POST','/api/v2/files/office-session',json.dumps({'v':1,'scope':'home','path':'test.rtf','mode':'edit'}))]:
                warm=http.client.HTTPConnection('127.0.0.1',port,timeout=15)
                for _ in range(16):warm.request(method,path,body,headers);r=warm.getresponse();r.read();assert r.status==200
                warm.close()
                def worker(deadline):
                    times=[];codes=[];c=http.client.HTTPConnection('127.0.0.1',port,timeout=15)
                    try:
                        while time.perf_counter()<deadline:
                            t=time.perf_counter()
                            try:c.request(method,path,body,headers);r=c.getresponse();data=r.read();code=r.status
                            except OSError:code=0;c.close();c=http.client.HTTPConnection('127.0.0.1',port,timeout=15)
                            times.append((time.perf_counter()-t)*1000);codes.append(code)
                    finally:c.close()
                    return times,codes
                start=time.perf_counter();deadline=start+3
                with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:rows=list(pool.map(worker,[deadline]*4))
                elapsed=time.perf_counter()-start;times=sorted(v for row in rows for v in row[0]);codes=[v for row in rows for v in row[1]];successful=codes.count(200)
                result[name]={'requests':len(codes),'success':successful,'errors':len(codes)-successful,'seconds':elapsed,'success_rps':successful/elapsed,'p50_ms':statistics.median(times),'p95_ms':times[min(len(times)-1,int(.95*len(times)))],'status_counts':dict(collections.Counter(codes))}
        return result

def main():
    p=argparse.ArgumentParser();p.add_argument('--before',type=Path,required=True);p.add_argument('--after',type=Path,required=True);p.add_argument('--web',type=Path,required=True);p.add_argument('--output',type=Path,required=True);a=p.parse_args()
    before=a.before.resolve();after=a.after.resolve();web=a.web.resolve()
    cpus=sorted(os.sched_getaffinity(0))[:2];os.sched_setaffinity(0,cpus)
    rows=[]
    for i in range(3):
        for label,binary in ([('before',before),('after',after)] if i%2==0 else [('after',after),('before',before)]):
            value=run(binary,web);rows.append({'round':i+1,'variant':label,'metrics':value});print(json.dumps(rows[-1]),flush=True)
    summary={}
    for metric in ['apps_catalog','office_session']:
        summary[metric]={}
        for label in ['before','after']:
            m=[r['metrics'][metric] for r in rows if r['variant']==label]
            summary[metric][label]={'median_success_rps':statistics.median(x['success_rps'] for x in m),'median_p95_ms':statistics.median(x['p95_ms'] for x in m),'total_errors':sum(x['errors'] for x in m),'requests':sum(x['requests'] for x in m)}
    report={'rounds':rows,'summary':summary,'affinity':cpus,'concurrency':4,'minimum_seconds_per_case':3,'authentication':True,'retries':0,'same_web_assets':True,'before_sha256':hashlib.sha256(before.read_bytes()).hexdigest(),'after_sha256':hashlib.sha256(after.read_bytes()).hexdigest(),'scope':'short same-host loopback API check; warm caches; not NAS throughput, WAN/TLS or competitor comparison; shared host and no confidence interval'}
    a.output.write_text(json.dumps(report,indent=2)+'\n');print(json.dumps(summary,indent=2))
if __name__=='__main__':main()
