#!/usr/bin/env python3
"""Run inside a disposable renderer container: synthetic data, loopback only.
No target URL, data mount, production credentials or host-process argument exists.
"""
import hashlib,http.client,io,json,os,socket,subprocess,time,zipfile
from pathlib import Path
SECRET='qa9-isolated-limits-test'
PORT=18090

def main():
    checks=[]
    def check(name,passed,detail=None):checks.append(dict(name=name,passed=bool(passed),detail=detail))
    env={k:v for k,v in os.environ.items() if not k.startswith(('NAS_','DOCRENDER_'))}
    env.update(DOCRENDER_SECRET=SECRET,DOCRENDER_HOST='127.0.0.1',DOCRENDER_PORT=str(PORT),DOCRENDER_TIMEOUT='2',DOCRENDER_MAX_BODY='65536',DOCRENDER_TEXT_MAX_BYTES='65536',DOCRENDER_MAX_OUTPUT_BYTES='1024',DOCRENDER_CONCURRENCY='1')
    proc=subprocess.Popen(['shnas','docrender'],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    def request(endpoint,body=b'fixture',suffix='.txt',secret=SECRET):
        conn=http.client.HTTPConnection('127.0.0.1',PORT,timeout=4)
        try:
            conn.request('POST',endpoint,body,{'Content-Type':'application/octet-stream','x-docrender-auth':secret,'x-docrender-suffix':suffix})
            res=conn.getresponse();raw=res.read(1048576);return res.status,raw,dict(res.getheaders())
        finally:conn.close()
    def archive(payload):
        stream=io.BytesIO()
        with zipfile.ZipFile(stream,'w',compression=zipfile.ZIP_DEFLATED) as z:z.writestr('item.txt',payload)
        return stream.getvalue()
    held=None
    try:
        for _ in range(100):
            try:
                status,body,_=request('/render/text',b'qa9-ready')
                if status==200:break
            except (OSError,http.client.HTTPException):pass
            if proc.poll() is not None:raise RuntimeError('fixture renderer exited')
            time.sleep(.05)
        else:raise RuntimeError('fixture renderer unavailable')
        check('startup-text-contract',json.loads(body).get('text')=='qa9-ready')
        # Occupy the only heavy-work slot with a bounded, deliberately stalled upload.
        held=socket.create_connection(('127.0.0.1',PORT),timeout=4)
        held.settimeout(4)
        headers=f'POST /render/pdf HTTP/1.1\r\nHost: 127.0.0.1\r\nx-docrender-auth: {SECRET}\r\nx-docrender-suffix: .rtf\r\nContent-Length: 100\r\nConnection: close\r\n\r\n'
        held.sendall(headers.encode());time.sleep(.15)
        start=time.monotonic();status,body,h=request('/render/archive',archive(b'small'),'.zip');elapsed=time.monotonic()-start
        check('excess-heavy-work-refused-without-queue',status==503 and json.loads(body).get('error')=='render-busy',{'status':status,'seconds':round(elapsed,3)})
        check('busy-response-includes-retry-advice',status==503 and h.get('retry-after')=='1')
        status,body,_=request('/render/text',b'qa9-lane-sentinel')
        check('text-readiness-not-starved-by-heavy-work',status==200 and json.loads(body).get('text')=='qa9-lane-sentinel')
        status,_,_=request('/render/pdf',b'fixture','.rtf',secret='incorrect')
        check('authentication-precedes-overload-check',status==403)
        try:response=held.recv(4096)
        except socket.timeout:response=b''
        check('stalled-body-has-a-finite-deadline',response.startswith(b'HTTP/1.1 504'),{'status_line':response.split(b'\r\n',1)[0].decode('ascii','replace')})
        held.close();held=None;time.sleep(.1)
        status,body,_=request('/render/archive',archive(b'small'),'.zip')
        check('heavy-slot-recovered-after-timeout',status==200 and 'entries' in json.loads(body))
        import base64
        conn=http.client.HTTPConnection('127.0.0.1',PORT,timeout=4)
        try:
            conn.request('POST','/render/member',archive(b'x'*2048),{'Content-Type':'application/octet-stream','x-docrender-auth':SECRET,'x-docrender-suffix':'.zip','x-docrender-member':base64.urlsafe_b64encode(b'item.txt').decode().rstrip('=')})
            res=conn.getresponse();status=res.status;body=res.read(4096)
        finally:conn.close()
        check('expanded-member-budget-is-enforced',status==413 and json.loads(body).get('error')=='member-too-large',{'status':status})
        status,body,_=request('/render/text',b'qa9-final-sentinel')
        check('renderer-remains-usable-after-rejections',status==200 and json.loads(body).get('text')=='qa9-final-sentinel')
    finally:
        if held:held.close()
        proc.terminate()
        try:proc.wait(timeout=3)
        except subprocess.TimeoutExpired:proc.kill();proc.wait(timeout=3)
    result={'passed':all(c['passed'] for c in checks),'count':len(checks),'checks':checks,'binary_sha256':hashlib.sha256(Path('/usr/local/bin/shnas').read_bytes()).hexdigest(),'scope':'disposable network-none container; synthetic loopback requests'}
    print(json.dumps(result,indent=2));return 0 if result['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
