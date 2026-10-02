"""Exercise the deployed upload limits against an isolated echo server, never NAS data."""
import collections, http.client, http.server, json, socket, subprocess, tempfile, threading, time
from pathlib import Path
root=Path('/home/ubuntu/shnas-r205-quality')
class Echo(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers.get('Content-Length','0')))
        self.send_response(200);self.send_header('Content-Length','2');self.end_headers();self.wfile.write(b'{}')
    do_GET=do_POST
    def log_message(self,*args):pass
backend=http.server.ThreadingHTTPServer(('127.0.0.1',0),Echo)
threading.Thread(target=backend.serve_forever,daemon=True).start()
probe=socket.socket();probe.bind(('127.0.0.1',0));port=probe.getsockname()[1];probe.close()
limits=(root/'deploy/nginx/01-shnas-upload-limits.conf').read_text()
gateway=(root/'deploy/nginx/shnas-gateway.conf').read_text()
start=gateway.index('    # r207: uploads use')
end=gateway.index('    set_real_ip_from',start)
# Reuse the deployed block, substituting only the disposable echo upstream.
block=gateway[start:end].replace('http://127.0.0.1:56534',f'http://127.0.0.1:{backend.server_port}')
results={}
with tempfile.TemporaryDirectory(prefix='shnas-r207-nginx-test-') as td:
    td=Path(td)
    config='worker_processes 1;\ndaemon off;\npid '+str(td/'nginx.pid')+';\nerror_log '+str(td/'error.log')+';\nevents { worker_connections 128; }\nhttp {\naccess_log off;\n'+limits+'\nserver { listen 127.0.0.1:'+str(port)+'; limit_req_status 429; proxy_http_version 1.1;\n'+block+'\nlocation / { return 200 "ok"; }\n}\n}\n'
    (td/'nginx.conf').write_text(config)
    subprocess.run(['nginx','-p',str(td),'-c',str(td/'nginx.conf'),'-t'],check=True,capture_output=True)
    process=subprocess.Popen(['nginx','-p',str(td),'-c',str(td/'nginx.conf')],stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
    def request(method,path,body=b'',headers=None):
        conn=http.client.HTTPConnection('127.0.0.1',port,timeout=4)
        try:
            conn.request(method,path,body=body,headers=headers or {})
            response=conn.getresponse();data=response.read();return response.status,dict(response.getheaders()),data
        finally:conn.close()
    try:
        for _ in range(30):
            try:request('GET','/health-fixture');break
            except OSError:time.sleep(.05)
        statuses=[request('POST','/api/v2/uploads/resumable')[0] for _ in range(18)]
        assert 200 in statuses and 429 in statuses,statuses
        results['create_rate_limit']=dict(collections.Counter(statuses))
        status,headers,data=request('POST','/api/v2/uploads/resumable')
        assert status==429 and headers.get('Retry-After')=='2' and json.loads(data)['error']['code']=='upload-throttled'
        results['retry_after_and_json']='passed'
        assert request('GET','/health-fixture')[0]==200
        results['non_upload_unaffected']='passed'
        status,headers,data=request('GET','/api/v2/upload-token');assert status==200 and json.loads(data)=={'v':1,'enabled':False}
        results['capability_disabled']='passed'
        assert request('GET','/api/v2/uploads/resumable/item',headers={'Authorization':'Bearer u1.fixture.invalid'})[0]==401
        results['retired_capability_denied']='passed'
        status,_,_=request('PUT','/api/v2/uploads/resumable/fixture',headers={'Content-Length':str(41*1024*1024)})
        assert status==413,status
        results['oversized_chunk_rejected_without_body']='passed'
    finally:
        process.terminate()
        try:process.wait(timeout=5)
        except subprocess.TimeoutExpired:process.kill();process.wait()
        backend.shutdown();backend.server_close()
(root/'artifacts/r207/ingress-fixture.json').write_text(json.dumps(results,indent=2)+'\n')
print(json.dumps(results,indent=2))
