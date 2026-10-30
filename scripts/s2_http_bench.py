# shNAS HTTP baseline (docs/benchmarks). Set BENCH_BASE to the server or its nginx front end; prints JSON.
import os
import hmac,hashlib,struct,time,base64,json,os,statistics,threading,subprocess
from pathlib import Path
import urllib.request,urllib.parse,http.cookiejar
B=os.environ.get('BENCH_BASE','http://127.0.0.1:18191')
env=dict(l.split('=',1) for l in Path('/tmp/f1.env').read_text().splitlines() if '=' in l)
sec=Path('/tmp/f1.totp').read_text().strip()
def code():
  s=base64.b32decode(sec+'='*((8-len(sec)%8)%8));h=hmac.new(s,struct.pack('>Q',int(time.time())//30),hashlib.sha1).digest();o=h[-1]&15
  return '%06d'%((struct.unpack('>I',h[o:o+4])[0]&0x7fffffff)%1000000)
jar=http.cookiejar.CookieJar();op=urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar))
def req(method,path,data=None,headers=None):
  h={'Origin':B,**(headers or {})}
  r=urllib.request.Request(B+path,data=data,method=method,headers=h)
  with op.open(r,timeout=600) as resp:return resp.status,resp.read()
time.sleep(31-time.time()%30)
st,body=req('POST','/api/v2/login',json.dumps({'username':env['NAS_USER'],'password':env['NAS_PASSWORD'],'totp_code':code()}).encode(),{'Content-Type':'application/json'})
me=json.loads(req('GET','/api/v2/me')[1]);csrf=me['csrf']
H={'X-CSRF-Token':csrf}
res={'host':'m8 (12 vCPU, 5.7GiB, Hyper-V)','image':subprocess.run(['docker','inspect','-f','{{.Config.Image}}','shnas-f1'],capture_output=True,text=True).stdout.strip()}
def q(path):return urllib.parse.quote(path)
def pct(a,p):a=sorted(a);return round(a[min(len(a)-1,int(len(a)*p))]*1000,1)
# upload 256MiB
blob=os.urandom(256*1024*1024);big=f'bench256-{int(time.time())}.bin'
t=time.time();st,_=req('PUT',f'/api/v2/files/upload?scope=home&path=&name={big}',blob,{**H,'Content-Type':'application/octet-stream'});up=time.time()-t
t=time.time();st2,data=req('GET',f'/api/v2/files/download?scope=home&path={big}');down=time.time()-t
res['upload_256MiB_MiBps']=round(256/up,1);res['download_256MiB_MiBps']=round(256/down,1);res['download_ok']=hashlib.sha256(data).digest()==hashlib.sha256(blob).digest()
del blob,data
# 4KiB files c1 and c8
small=os.urandom(4096)
def put(i,lat):
  t=time.time();req('PUT',f'/api/v2/files/upload?scope=home&path=bench4k&name=f{i}.bin',small,{**H,'Content-Type':'application/octet-stream'});lat.append(time.time()-t)
try:req('POST','/api/v2/files/mkdir',json.dumps({'scope':'home','path':'','name':'bench4k'}).encode(),{**H,'Content-Type':'application/json'})
except Exception as e:res['mkdir_err']=str(e)[:80]
for c in (1,8):
  lat=[];n=400;base=c*10000;t=time.time()
  def worker(k):
    for i in range(k,n,c):put(base+i,lat)
  ts=[threading.Thread(target=worker,args=(k,)) for k in range(c)];[x.start() for x in ts];[x.join() for x in ts]
  el=time.time()-t;res[f'put4k_c{c}']={'ops_s':round(n/el,1),'p50_ms':pct(lat,.5),'p99_ms':pct(lat,.99)}
# list: bench4k now has 800 files; list latency
lat=[]
for _ in range(30):
  t=time.time();req('GET','/api/v2/files/list?scope=home&path=bench4k');lat.append(time.time()-t)
res['list_800_p50_ms']=pct(lat,.5);res['list_800_p95_ms']=pct(lat,.95)
print(json.dumps(res,ensure_ascii=False))
