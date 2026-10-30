#!/usr/bin/env python3
"""Same-host authenticated read comparison with a pinned File Browser binary.
Neither server can be an existing service; both use disposable synthetic data.
No claim that these products provide identical authorization/durability features.
"""
import argparse, hashlib, json, os, socket, sqlite3, subprocess, tempfile, time
from pathlib import Path
import r203_http_regression as fixture
from r204_benchmark import bench, request


def main():
    p=argparse.ArgumentParser();p.add_argument('--shnas',type=Path,required=True);p.add_argument('--filebrowser',type=Path,required=True);p.add_argument('--web',type=Path,required=True);p.add_argument('--output',type=Path,required=True);a=p.parse_args()
    a.shnas=a.shnas.resolve();a.filebrowser=a.filebrowser.resolve();a.web=a.web.resolve()
    cpus=sorted(os.sched_getaffinity(0))[:2];os.sched_setaffinity(0,set(cpus))
    out={'conditions':{'affinity':cpus,'transport':'loopback HTTP/1.1 keepalive','auth':'real login session/token; noauth is forbidden','files_per_directory':1000,'cache':'warm','shared_host':True,'trials':3,'load':'closed-loop; zero retries','limit':'versions/features differ; only successful authenticated reads are comparable'},'results':[]}
    out['versions']={'shnas':json.loads(subprocess.check_output([str(a.shnas),'version-info'])),'filebrowser':subprocess.check_output([str(a.filebrowser),'version'],text=True).strip()}
    out['binary_sha256']={n:hashlib.sha256(p.read_bytes()).hexdigest() for n,p in [('shnas',a.shnas),('filebrowser',a.filebrowser)]}
    for trial in range(3):
      # Alternate order rather than giving the candidate consistently warmer caches.
      for product in (['filebrowser','shnas'] if trial%2==0 else ['shnas','filebrowser']):
       with tempfile.TemporaryDirectory(prefix='shnas-r204-peer-') as tmp:
        root=Path(tmp);data=root/'data';data.mkdir();port=0
        with socket.socket() as s:s.bind(('127.0.0.1',0));port=s.getsockname()[1]
        if product=='shnas':
            with fixture.server(a.shnas,data,a.web,port):pass
            conn=sqlite3.connect(data/'.shnas.db');conn.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES('perf-user','perf-user','admin',?,1099511627776,'active',?,0,0)",(fixture.verifier(),int(time.time())));conn.commit();conn.close()
            home=data/'homes/perf-user';home.mkdir(parents=True)
        else:home=data
        folder=home/'listing';folder.mkdir()
        for i in range(1000):(folder/f'file-{i:05d}.bin').write_bytes(b'list-fixture')
        small=bytes(range(256))*256;(home/'small.bin').write_bytes(small);(home/'large.bin').write_bytes(small*128)
        env={k:v for k,v in os.environ.items() if not k.startswith(('NAS_','FB_','COMPOSE_'))}
        env['GOMAXPROCS']='2'
        if product=='shnas':
            env.update(NAS_ROOT=str(data),NAS_DB=str(data/'.shnas.db'),NAS_STATIC=str(a.web),NAS_HOST='127.0.0.1',NAS_PORT=str(port),NAS_SECRET=fixture.SECRET,NAS_BOOTSTRAP_TOKEN='r204-fixture',NAS_TOTAL_QUOTA_BYTES='0',NAS_HTTP_OFFLOAD_FILES='0',NAS_DIRECT_DOWNLOAD='1')
            cmd=[str(a.shnas),'server'];ready='/api/health';listpath='/api/v2/files/list?scope=home&path=listing';smallpath='/api/v2/files/download?scope=home&path=small.bin';largepath='/api/v2/files/download?scope=home&path=large.bin'
        else:
            hashed=subprocess.check_output([str(a.filebrowser),'hash',fixture.PASSWORD],text=True).strip();config=root/'settings.json';config.write_text('{}')
            cmd=[str(a.filebrowser),'--config',str(config),'--database',str(root/'filebrowser.db'),'--root',str(data),'--address','127.0.0.1','--port',str(port),'--username','perf-user','--password',hashed,'--disableExec'];ready='/';listpath='/api/resources/listing/';smallpath='/api/raw/small.bin';largepath='/api/raw/large.bin'
        log=tempfile.TemporaryFile();process=subprocess.Popen(cmd,env=env,stdout=log,stderr=log,cwd=root)
        try:
            for _ in range(200):
                if process.poll() is not None:
                    log.seek(0);raise RuntimeError(product+' exited: '+log.read().decode()[-1000:])
                try:
                    if request(port,'GET',ready)[0]==200:break
                except OSError:pass
                time.sleep(.05)
            else:raise RuntimeError(product+' unavailable')
            assert request(port,'GET',smallpath)[0] in (401,403),'anonymous file read must be denied'
            if product=='shnas':
                client=fixture.Client(f'http://127.0.0.1:{port}');client.login('perf-user');jar=next(x.cookiejar for x in client.opener.handlers if hasattr(x,'cookiejar'));headers={'Cookie':'; '.join(c.name+'='+c.value for c in jar)}
            else:
                status,_,token=request(port,'POST','/api/login',{'Content-Type':'application/json'},json.dumps({'username':'perf-user','password':fixture.PASSWORD}))
                assert status==200,(product,'login status',status)
                headers={'X-Auth':token.decode().strip().strip('"')}
            status,_,raw=request(port,'GET',smallpath,headers);assert status==200 and raw==small,(product,'byte integrity')
            status,_,body=request(port,'GET',listpath,headers);listing=json.loads(body);assert status==200,(product,'listing status',status)
            assert len(listing['items'])==1000,(product,'same number of entries required')
            names={r['name'] for r in listing['items']};assert names=={f'file-{i:05d}.bin' for i in range(1000)}
            rows=[]
            for name,path,count,c,size in [('list-1000-full-c1',listpath,96,1,None),('list-1000-full-c8',listpath,96,8,None),('download-64KiB-c1',smallpath,384,1,65536),('download-64KiB-c8',smallpath,384,8,65536),('download-8MiB-c4',largepath,32,4,8*1024**2)]:
                rows.append(bench(port,process.pid,name,path,headers,count,c,size=size))
            out['results'].append({'product':product,'trial':trial+1,'workloads':rows})
            print(json.dumps({'product':product,'trial':trial+1,'rps':{r['workload']:round(r['requests_per_second'],1) for r in rows},'all_success':all(r['successful'] for r in rows)}),flush=True)
        finally:
            process.terminate()
            try:process.wait(timeout=10)
            except subprocess.TimeoutExpired:process.kill();process.wait()
            log.close()
    a.output.write_text(json.dumps(out,indent=2)+'\n');assert all(r['successful'] for t in out['results'] for r in t['workloads'])
if __name__=='__main__':main()
