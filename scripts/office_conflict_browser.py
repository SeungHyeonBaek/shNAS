#!/usr/bin/env python3
"""Office documents and a document server that saves them: people who open the same file edit it
together, two people's own files stay apart, and a file changed elsewhere is never overwritten.
The document server is a small stand-in that signs its messages as the real one does."""
import argparse, base64, hashlib, hmac, http.server, json, shutil, socketserver, sqlite3, struct, sys, tempfile, threading, time, os, subprocess, urllib.parse
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

PEOPLE = {'anna': 'a1b2c3d4-0000-4000-8000-000000000041', 'boris': 'a1b2c3d4-0000-4000-8000-000000000042'}
JWT = 'office-secret-of-this-test-only-0123456789'


def signed(payload):
    part = lambda value: base64.urlsafe_b64encode(json.dumps(value).encode()).rstrip(b'=').decode()
    text = part({'alg': 'HS256', 'typ': 'JWT'}) + '.' + part(payload)
    mac = hmac.new(JWT.encode(), text.encode(), hashlib.sha256).digest()
    return text + '.' + base64.urlsafe_b64encode(mac).rstrip(b'=').decode()


class Scanner(socketserver.StreamRequestHandler):
    """Says that every file is clean."""
    def handle(self):
        if self.rfile.read(10) != b'zINSTREAM\0':
            return
        while size := struct.unpack('>I', self.rfile.read(4))[0]:
            self.rfile.read(size)
        self.wfile.write(b'stream: OK\0')


class Documents(http.server.BaseHTTPRequestHandler):
    results = {}

    def do_GET(self):
        editor = b'window.DocsAPI={DocEditor:class{constructor(place,config){window.opened=config}}}'
        body = editor if self.path.endswith('/api.js') else self.results.get(self.path)
        self.send_response(200 if body else 404)
        self.send_header('Content-Type', 'text/javascript' if body is editor else 'application/octet-stream')
        self.end_headers()
        self.wfile.write(body or b'')

    def log_message(self, *_):
        pass


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    p.add_argument('--channel', help='use an installed browser, such as chrome')
    a = p.parse_args()
    failed = []

    def check(name, ok, detail=''):
        print('ok  ' if ok else 'FAIL', name, '' if ok else detail, flush=True)
        failed.extend([] if ok else [name])

    socketserver.ThreadingTCPServer.allow_reuse_address = True
    with tempfile.TemporaryDirectory(prefix='shnas-office-') as temp, sync_playwright() as pw, \
            socketserver.ThreadingTCPServer(('127.0.0.1', 0), Scanner) as scanner, \
            http.server.ThreadingHTTPServer(('127.0.0.1', 0), Documents) as documents:
        for server in (scanner, documents):
            server.daemon_threads = True
            threading.Thread(target=server.serve_forever, daemon=True).start()
        web, root, port = Path(temp) / 'web', Path(temp) / 'data', freeport()
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        root.mkdir()
        office = f'http://127.0.0.1:{documents.server_port}'
        extra = {'NAS_OFFICE_INTERNAL_URL': office, 'NAS_OFFICE_PUBLIC_URL': office, 'NAS_OFFICE_JWT_SECRET': JWT, 'NAS_OFFICE_CALLBACK_BASE': f'http://127.0.0.1:{port}'}
        with f.server(a.binary.resolve(), root, web, port, extra):
            pass
        with sqlite3.connect(root / '.shnas.db') as db:
            for name, number in PEOPLE.items():
                db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,'user',?,1073741824,'active',?,0,0)", (number, name, f.verifier(), int(time.time())))
            db.execute("INSERT INTO app_installs(app_id,state,version,settings,granted,endpoint,health,health_checked,last_error,installed_by,installed,updated) SELECT id,'installed',version,'{}',capabilities,?,'ok',0,'',NULL,0,0 FROM app_catalog WHERE id='clamav'", (f'127.0.0.1:{scanner.server_address[1]}',))
        db.close()
        homes = {name: root / 'homes' / number for name, number in PEOPLE.items()}
        env = {k: v for k, v in os.environ.items() if not k.startswith(('NAS_', 'COMPOSE_'))} | extra
        env |= {'NAS_ROOT': str(root), 'NAS_DB': str(root / '.shnas.db'), 'NAS_STATIC': str(web), 'NAS_SECRET': f.SECRET, 'NAS_TOTAL_QUOTA_BYTES': '0', 'NAS_WORKER_MODE': '1', 'NAS_WORKER_ID': 'test'}
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        with f.server(a.binary.resolve(), root, web, port, extra), open(Path(temp) / 'log', 'wb') as log:
            workers = [subprocess.Popen([str(a.binary.resolve()), kind], env=env, stdout=log, stderr=log) for kind in ('catalog-worker',)]
            try:
                people = {}
                for name in PEOPLE:
                    people[name] = f.Client(f'http://127.0.0.1:{port}')
                    people[name].login(name)
                    homes[name].mkdir(parents=True, exist_ok=True)

                def opened(name, path='plan.docx'):
                    for _ in range(120):  # until the file has been scanned
                        status, body = people[name].request('POST', '/api/v2/files/office-session', {'v': 1, 'scope': 'home', 'path': path, 'mode': 'edit', 'lang': 'ko'})
                        if status == 200:
                            return body
                        time.sleep(.5)
                    raise AssertionError((status, body))

                def save(session, text, status=6):
                    Documents.results['/result'] = text.encode()
                    config = session['config']
                    token = signed({'key': config['document']['key'], 'status': status, 'url': office + '/result'})
                    where = urllib.parse.urlsplit(config['editorConfig']['callbackUrl'])
                    return f.Client(f'http://127.0.0.1:{port}').request('POST', f'{where.path}?{where.query}', {'token': token})

                for name in PEOPLE:
                    (homes[name] / 'plan.docx').write_text('the same new document')
                anna, boris = opened('anna'), opened('boris')
                check('the same new document of two people is edited apart', anna['key'] != boris['key'])
                check('a save arrives', save(anna, 'one') == (200, {'error': 0}) and (homes['anna'] / 'plan.docx').read_text() == 'one')
                check('and only in the file of its owner', (homes['boris'] / 'plan.docx').read_text() == 'the same new document')
                check('who opens it now joins the open session', opened('anna')['key'] == anna['key'])

                context = browser.new_context(locale='ko-KR', service_workers='block', bypass_csp=True)
                page, errors = context.new_page(), []
                page.on('pageerror', lambda error: errors.append(str(error)))
                page.goto(f'http://127.0.0.1:{port}/')
                page.fill('#loginForm [name=username]', 'anna')
                page.fill('#loginForm [name=password]', f.PASSWORD)
                page.press('#loginForm [name=password]', 'Enter')
                page.wait_for_selector('#app:not(.hidden)')
                with page.expect_response(lambda answer: '/office-place' in answer.url and answer.ok):
                    page.goto(f'http://127.0.0.1:{port}/office.html?scope=home&path=plan.docx&mode=edit')
                check('the page joins it too', page.evaluate('window.opened.document.key') == anna['key'])

                (homes['anna'] / 'plan.docx').write_text('changed on the network drive')
                save(anna, 'two')
                copy = homes['anna'] / 'plan (편집본).docx'
                check('a file changed elsewhere stays', (homes['anna'] / 'plan.docx').read_text() == 'changed on the network drive')
                check('and the edits are next to it', copy.exists() and copy.read_text() == 'two', os.listdir(homes['anna']))
                page.wait_for_function("document.querySelector('#officeStatus').textContent.includes('plan (편집본).docx')", timeout=20000)
                check('which the open editor says', True)
                check('no errors in the page', not errors, errors)
                save(anna, 'three', 2)
                check('the last save goes to the same copy', copy.read_text() == 'three' and len(list(homes['anna'].glob('*.docx'))) == 2, os.listdir(homes['anna']))
                forged = json.loads(json.dumps(anna))
                forged['config']['editorConfig']['callbackUrl'] = forged['config']['editorConfig']['callbackUrl'].replace(PEOPLE['anna'], PEOPLE['boris'])
                check('nobody saves into the file of somebody else', save(forged, 'forged')[0] == 403 and (homes['boris'] / 'plan.docx').read_text() == 'the same new document')
            finally:
                for worker in workers:
                    worker.terminate()
                    worker.wait()
                browser.close()
                for server in (scanner, documents):
                    server.shutdown()
    print(f'{len(failed)} failed' if failed else 'all good')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
