import contextlib
import http.server
import io,json,unittest
import os
from pathlib import Path
import subprocess
import sys
import threading
import time
from unittest.mock import patch
from r205_renderer_health import ready,SENTINEL,NoRedirect,DEADLINE_SECONDS


def healthy():
    return {'status':'ok','sandbox':{'available':True},
            'office':{'available':True,'engine':'libreofficekit',
                      'preflight':'synthetic-document-at-startup'}}


class Response(io.BytesIO):
    def __init__(self,body,status=200):super().__init__(body);self.status=status
class Tests(unittest.TestCase):
    def check_body(self,body,status=200):
        with patch('urllib.request.build_opener') as factory:
            factory.return_value.open.side_effect=[Response(json.dumps(healthy()).encode()),Response(body,status)]
            return ready(8090,'synthetic-only')
    def test_expected_contract(self):self.assertTrue(self.check_body(json.dumps({'v':1,'text':SENTINEL,'truncated':False}).encode()))
    def test_current_text_protocol_contract(self):self.assertTrue(self.check_body(json.dumps({'v':2,'text':SENTINEL,'truncated':False,'method':'plain','segments':[]}).encode()))
    def test_unknown_or_boolean_protocol_is_rejected(self):
        for version in (True,3,'2'):
            with self.subTest(version=version):self.assertFalse(self.check_body(json.dumps({'v':version,'text':SENTINEL,'truncated':False}).encode()))
    def test_liveness_is_insufficient(self):self.assertFalse(self.check_body(b'{"status":"ok"}'))
    def test_error_status_rejected(self):self.assertFalse(self.check_body(b'{"error":"not-found"}',404))
    def test_wrong_text_rejected(self):self.assertFalse(self.check_body(b'{"v":1,"text":"old","truncated":false}'))
    def test_truncation_rejected(self):self.assertFalse(self.check_body(json.dumps({'v':1,'text':SENTINEL,'truncated':True}).encode()))
    def test_oversized_response_rejected(self):self.assertFalse(self.check_body(b' '*4097))
    def test_invalid_json_rejected(self):self.assertFalse(self.check_body(b'invalid'))
    def test_non_object_rejected(self):self.assertFalse(self.check_body(b'[]'))
    def test_sandbox_and_actual_office_readiness_are_required_before_text(self):
        variants=[{'status':'ok'}]
        for key,field,value in [('sandbox','available',False),('sandbox','available',1),
                                ('office','available',False),('office','engine','soffice'),
                                ('office','preflight','presence-only')]:
            value_body=healthy();value_body[key][field]=value;variants.append(value_body)
        for body in variants:
            with self.subTest(body=body),patch('urllib.request.build_opener') as factory:
                factory.return_value.open.return_value=Response(json.dumps(body).encode())
                self.assertFalse(ready(8090,'synthetic-only'))
                self.assertEqual(factory.return_value.open.call_count,1)
    def test_invalid_health_response_is_rejected_before_text(self):
        for body,status in [(json.dumps(healthy()).encode(),503),(b' '*4097,200),(b'[]',200),(b'invalid',200)]:
            with self.subTest(status=status,body=body[:32]),patch('urllib.request.build_opener') as factory:
                factory.return_value.open.return_value=Response(body,status)
                self.assertFalse(ready(8090,'synthetic-only'))
                self.assertEqual(factory.return_value.open.call_count,1)
    def test_budget_is_shared_between_stages(self):
        with patch('urllib.request.build_opener') as factory,patch('r205_renderer_health.time.monotonic',side_effect=[100,100,100.1,105]):
            factory.return_value.open.return_value=Response(json.dumps(healthy()).encode())
            self.assertFalse(ready(8090,'synthetic-only'))
            self.assertEqual(factory.return_value.open.call_count,1)
    def test_bad_configuration_makes_no_request(self):
        with patch('urllib.request.build_opener') as factory:
            for port,secret in [(8090,''),(0,'x'),(65536,'x'),(True,'x')]:self.assertFalse(ready(port,secret))
            factory.assert_not_called()
    def test_redirect_is_not_followed(self):self.assertIsNone(NoRedirect().redirect_request(None,None,302,'',{},'https://outside.invalid'))
    def test_current_compose_uses_verified_renderer(self):
        from pathlib import Path
        raw=(Path(__file__).resolve().parents[1]/'compose.yaml').read_text()
        block=raw.split('\n  docrender:\n',1)[1].split('\n  office:',1)[0]
        self.assertIn('image: shnas-docrender-rust:r205-qa9-verified',block)
    def test_current_compose_requires_extraction_readiness(self):
        from pathlib import Path
        raw=(Path(__file__).resolve().parents[1]/'compose.yaml').read_text()
        block=raw.split('\n  docrender:\n',1)[1].split('\n  office:',1)[0]
        self.assertIn('/usr/local/bin/shnas-renderer-health.py',block)
        self.assertNotIn('127.0.0.1:8090/health',block)
    def test_current_compose_memory_limit_and_no_extra_swap(self):
        from pathlib import Path
        raw=(Path(__file__).resolve().parents[1]/'compose.yaml').read_text()
        block=raw.split('\n  docrender:\n',1)[1].split('\n  office:',1)[0]
        self.assertIn('    mem_limit: 2g',block)
        self.assertIn('    memswap_limit: 2g',block)
    def test_current_compose_cpu_pid_and_init_bounds(self):
        from pathlib import Path
        raw=(Path(__file__).resolve().parents[1]/'compose.yaml').read_text()
        block=raw.split('\n  docrender:\n',1)[1].split('\n  office:',1)[0]
        for expected in ['    cpus: 2.0','    pids_limit: 256','    init: true']:self.assertIn(expected,block)
    def test_candidate_packaging_has_no_historical_runtime_fallback(self):
        # The previous manifest produced an image with neither Python nor the
        # script invoked by Compose, and copied an unrelated historical server.
        raw=(Path(__file__).resolve().parents[1]/'Dockerfile.docrender').read_text()
        directives=[line.strip() for line in raw.replace('\\\n',' ').splitlines()
                    if line.strip() and not line.lstrip().startswith('#')]
        runtime_args=[line for line in directives if line.startswith('ARG SHNAS_RUST_IMAGE')]
        self.assertEqual(runtime_args,['ARG SHNAS_RUST_IMAGE'])
        self.assertIn('FROM ${SHNAS_RUST_IMAGE} AS rustbin',directives)
        final_stage=directives[max(i for i,line in enumerate(directives) if line.startswith('FROM ')):]
        self.assertTrue(any(line.startswith('RUN apk add ') and 'python3' in line.split() for line in final_stage))
        self.assertIn('COPY scripts/r205_renderer_health.py /usr/local/bin/shnas-renderer-health.py',final_stage)


@contextlib.contextmanager
def loopback_renderer(mode):
    """A real transport fixture; it does not claim to run a conversion engine."""
    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self,*_args):
            pass

        def respond(self,status,body,trickle=False):
            raw=json.dumps(body).encode()
            self.send_response(status)
            self.send_header('Content-Type','application/json')
            self.send_header('Content-Length',str(len(raw)))
            self.end_headers()
            try:
                if trickle:
                    for byte in raw:
                        self.wfile.write(bytes([byte]));self.wfile.flush();time.sleep(.2)
                else:
                    self.wfile.write(raw)
            except (BrokenPipeError,ConnectionResetError):
                pass

        def do_GET(self):
            self.server.requests.append(('GET',self.path))
            if self.path!='/health':
                self.respond(404,{});return
            body=healthy()
            if mode=='unavailable':body['office']['available']=False
            self.respond(503 if mode=='unavailable' else 200,body,mode=='trickle')

        def do_POST(self):
            self.server.requests.append(('POST',self.path))
            length=int(self.headers.get('Content-Length','0'))
            data=self.rfile.read(min(length,4096))
            valid=(self.path=='/render/text' and self.headers.get('x-docrender-auth')=='synthetic-only'
                   and self.headers.get('x-docrender-suffix')=='.txt' and data==SENTINEL.encode())
            self.server.authenticated_text=valid
            self.respond(200 if valid else 403,{'v':2,'text':SENTINEL,'truncated':False})

    server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler)
    server.requests=[];server.authenticated_text=False
    thread=threading.Thread(target=server.serve_forever,daemon=True);thread.start()
    try:
        yield server
    finally:
        server.shutdown();server.server_close();thread.join(timeout=2)


class StandaloneHealthTests(unittest.TestCase):
    def check_cli(self,server):
        script=Path(__file__).with_name('r205_renderer_health.py')
        return subprocess.run([sys.executable,str(script)],env={
            'PATH':os.defpath,'DOCRENDER_PORT':str(server.server_port),
            'DOCRENDER_SECRET':'synthetic-only'},stdout=subprocess.PIPE,stderr=subprocess.PIPE,
            timeout=DEADLINE_SECONDS+3)

    def test_cli_checks_both_stages_and_authenticates_text(self):
        with loopback_renderer('ready') as server:
            result=self.check_cli(server)
            self.assertEqual(result.returncode,0,result.stderr.decode())
            self.assertEqual(server.requests,[('GET','/health'),('POST','/render/text')])
            self.assertTrue(server.authenticated_text)
            self.assertEqual(result.stdout,b'')

    def test_cli_never_uses_working_text_to_override_unavailable_office(self):
        with loopback_renderer('unavailable') as server:
            self.assertEqual(self.check_cli(server).returncode,1)
            self.assertEqual(server.requests,[('GET','/health')])

    def test_cli_absolute_deadline_stops_a_trickling_body(self):
        with loopback_renderer('trickle') as server:
            started=time.monotonic();result=self.check_cli(server);elapsed=time.monotonic()-started
            self.assertEqual(result.returncode,1)
            self.assertGreaterEqual(elapsed,DEADLINE_SECONDS-.8)
            self.assertLess(elapsed,DEADLINE_SECONDS+2)
            self.assertEqual(server.requests,[('GET','/health')])
            self.assertEqual(result.stderr,b'')

if __name__=='__main__':unittest.main()
