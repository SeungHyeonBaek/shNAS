#!/usr/bin/env python3
"""End to end: install with `setup.py --url`, then reach the real server through the real HTTPS front end.

Runs the web app, WebDAV and Caddy from the shipped compose files under a throwaway project name.
Only the Office editor is replaced, by a stub that reports what it was sent.
"""
import argparse, base64, hashlib, json, os, random, re, shutil, socket, subprocess, sys, tempfile, time
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
HOST, PROJECT, USER = 'nas.home.arpa', 'shnas-https-test', 'owner'
SPOOF = '198.51.100.77'
CHECKS = []


def check(name, ok, detail=''):
    assert ok, f'{name}: {detail}'
    CHECKS.append(name)


# The real App Center with one installed app. It runs as root, as its service does.
APP_CENTER = """
import json, sys
sys.path.insert(0, sys.argv[1])
import app_center
from pathlib import Path
folder, config = Path(sys.argv[2]), Path(sys.argv[3])
folder.mkdir(mode=0o755, exist_ok=True)
folder.chmod(0o755)
engine = app_center.Engine(json.loads(config.read_text()))
with engine.db:
    engine.db.execute("INSERT INTO installs(id,state,revision,recipe,options,updated) VALUES('memos','stopped',1,?,?,0)",
                      (app_center.canonical(engine.apps['memos']), app_center.canonical({'internet': False, 'library': False})))
engine.db.close()
sys.argv = ['app_center.py', '--config', str(config)]
app_center.main()
"""


def free_ports(count):
    """Neighbouring free ports below the range the system lends to outgoing connections (from 32768)."""
    for base in random.sample(range(20000, 32000, 10), 200):
        held = []
        try:
            for port in range(base, base + count):
                probe = socket.socket()
                held.append(probe)
                probe.bind(('0.0.0.0', port))
            return range(base, base + count)
        except OSError:
            continue
        finally:
            for probe in held:
                probe.close()
    raise SystemExit('no free ports')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--image', default='ubuntu:24.04', help='glibc image able to run --binary')
    a = p.parse_args()
    http, https, web, dav, office = free_ports(5)
    temp = Path(tempfile.mkdtemp(prefix='shnas-https-'))
    repo = temp / 'repo'
    data = temp / 'data'
    (repo / 'scripts').mkdir(parents=True)
    for name in ('.env.example', 'compose.yaml', 'compose.build.yaml', 'compose.https.yaml', 'compose.apps.yaml', 'compose.components.yaml', 'office-entrypoint.sh', 'scripts/setup.py', 'scripts/components.py', 'scripts/update.py', 'rust/src/components.json'):
        (repo / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(REPO / name, repo / name)
    shutil.copytree(REPO / 'deploy/caddy', repo / 'deploy/caddy')
    done = subprocess.run([sys.executable, 'scripts/setup.py', '--url', f'https://{HOST}', '--self-signed', '--port', str(web), '--data-root', str(data), '--user', USER], cwd=repo, capture_output=True, text=True, check=True)
    password = re.search(r'password: (\S+)', done.stdout)[1]
    (temp / 'office.caddy').write_text(':80 {\n\trespond "path={path} host={header.X-Forwarded-Host} for={header.X-Forwarded-For} cf={header.CF-Connecting-IP}."\n}\n')
    app = f'image: {a.image}, volumes: ["{a.binary.resolve()}:/usr/local/bin/shnas:ro", "{REPO / "web"}:/app/web:ro"], user: "1000:1000"'
    env_app = '{NAS_ROOT: /data, NAS_DB: /data/.shnas.db, NAS_STATIC: /app/web, NAS_HOST: 0.0.0.0, NAS_PORT: "8080"}'
    (temp / 'test.yaml').write_text(f'''services:
  web: {{container_name: {PROJECT}-web, {app}, environment: {env_app}, healthcheck: {{test: ["CMD", "true"], interval: 1s, start_period: 0s}}}}
  webdav: {{container_name: {PROJECT}-webdav, {app}, environment: {env_app}}}
  office:
    container_name: {PROJECT}-office
    image: caddy@{re.search(r"caddy@(sha256:[0-9a-f]+)", (repo / "compose.https.yaml").read_text())[1]}
    entrypoint: ["caddy", "run", "--config", "/office.caddy", "--adapter", "caddyfile"]
    volumes: ["{temp}/office.caddy:/office.caddy:ro"]
    healthcheck: {{test: ["CMD", "true"], interval: 1s, start_period: 0s}}
''')
    env = {k: v for k, v in os.environ.items() if not k.startswith(('NAS_', 'COMPOSE_'))}
    env |= {'COMPOSE_PROJECT_NAME': PROJECT, 'COMPOSE_FILE': f'compose.yaml:compose.build.yaml:compose.https.yaml:compose.apps.yaml:{temp}/test.yaml',
            'NAS_HTTP_PORT': str(http), 'NAS_HTTPS_PORT': str(https), 'NAS_WEBDAV_PORT': str(dav), 'NAS_OFFICE_PORT': str(office)}
    compose = lambda *args, **kw: subprocess.run(['docker', 'compose', *args], cwd=repo, env=env, capture_output=True, text=True, **kw)

    def curl(path, *args, scheme='https', body=None, host=HOST):
        port = https if scheme == 'https' else http
        shown = subprocess.run(['curl', '-sS', '-k', '-m', '40', '-i', '--connect-to', f'{host}:{443 if scheme == "https" else 80}:127.0.0.1:{port}', *args, f'{scheme}://{host}{path}'], capture_output=True, input=body)
        head, _, content = shown.stdout.partition(b'\r\n\r\n')
        while content.startswith(b'HTTP/'):  # 100 Continue
            head, _, content = content.partition(b'\r\n\r\n')
        lines = head.decode('latin-1').split('\r\n')
        code = int(lines[0].split()[1]) if lines[0] else 0
        fields = {}
        for k, _, v in (line.partition(':') for line in lines[1:]):
            fields[k.lower()] = '\n'.join(filter(None, (fields.get(k.lower()), v.strip())))
        return code, fields, content

    center = None
    try:
        # The container runs as uid 1000; a throwaway folder may simply be open to it.
        subprocess.run(['docker', 'run', '--rm', '-v', f'{data}:/data', a.image, 'chown', '-R', '1000:1000', '/data'], check=True, capture_output=True)
        apps = f'apps.{HOST}'
        config = temp / 'app-center.json'
        config.write_text(json.dumps({'state_root': str(temp / 'center'), 'library_root': str(temp / 'library'), 'catalog': str(REPO / 'scripts/fixtures/app_center_test_catalog.json'),
                                      'origin': f'https://{HOST}', 'backend': f'http://127.0.0.1:{web}', 'listen_port': 0, 'public_base': apps, 'private_listeners': False,
                                      'firewall': False, 'socket': str(data / '.app-center/control.sock')}))
        modules = os.pathsep.join(path for path in sys.path if path.endswith('-packages'))
        root = ['sudo', '-n', 'env', f'PYTHONPATH={modules}'] if os.geteuid() else ['env', f'PYTHONPATH={modules}']
        center = subprocess.Popen([*root, sys.executable, '-B', '-c', APP_CENTER, str(REPO / 'scripts'), str(data / '.app-center'), str(config)])
        up = compose('up', '-d', '--no-deps', '--no-build', 'web', 'webdav', 'office', 'https')
        assert up.returncode == 0, up.stderr[-1500:]
        for _ in range(80):
            if curl('/api/health')[0] == 200:
                break
            time.sleep(0.5)
        code, head, _ = curl('/')
        check('the page opens over https', code == 200, (code, compose('logs', '--tail', '15').stdout[-1500:]))
        check('no other site is trusted by the page', 'shnas.cloud' not in head['content-security-policy'], head)
        check('a self-signed address is not pinned to https', head.get('strict-transport-security') == 'max-age=0', head)
        code, head, _ = curl('/', scheme='http')
        check('plain http is redirected', code in (301, 308) and head['location'].startswith(f'https://{HOST}'), (code, head))
        for page in ('hwp-preview.html', 'rhwp-studio-r186.html', 'vendor/rhwp/index.html'):
            code, head, _ = curl('/assets/' + page)
            check(f'{page} may be embedded by shNAS only', code == 200 and head['x-frame-options'] == 'SAMEORIGIN' and "frame-ancestors 'self'" in head['content-security-policy'], (code, head))
        check('other pages may not be framed', curl('/')[1]['x-frame-options'] == 'DENY')
        spoof = ['-H', f'CF-Connecting-IP: {SPOOF}', '-H', f'X-Forwarded-For: {SPOOF}', '-H', f'X-Real-IP: {SPOOF}']
        code, _, body = curl('/office-server/doc', *spoof)
        body = body.decode()
        check('the Office editor is reached under the same address', code == 200 and f'path=/doc host={HOST}/office-server ' in body, (code, body))
        check('visitors cannot choose the address shNAS sees', SPOOF not in body and body.endswith('cf=.'), body)
        login = json.dumps({'username': USER, 'password': password}).encode()
        code, head, body = curl('/api/v2/login', *spoof, '-H', 'Content-Type: application/json', '--data-binary', '@-', body=login)
        check('the first administrator signs in', code == 200, (code, body[:300]))
        cookies = head['set-cookie'].split('\n')
        check('every sign-in cookie is https only', cookies and all('; Secure' in value for value in cookies), [value.split('=')[0] for value in cookies])
        session = next(value.split(';')[0] for value in cookies if value.startswith('__Host-nas_session='))
        check('the session works', curl('/api/v2/me', '-H', f'Cookie: {session}')[0] == 200)
        check('a session planted by a subdomain is ignored', curl('/api/v2/me', '-H', 'Cookie: ' + session.removeprefix('__Host-'))[0] == 401)
        find = f'''import sqlite3;c=sqlite3.connect('file:{data}/.shnas.db?mode=ro',uri=True)
print(sum('{SPOOF}' in str(row) for (t,) in c.execute("select name from sqlite_master where type='table'").fetchall() for row in c.execute('select * from "'+t+'"')))'''
        reader = ['sudo', '-n'] if os.geteuid() and not os.access(data / '.shnas.db', os.R_OK) else []
        seen = subprocess.run([*reader, sys.executable, '-c', find], capture_output=True, text=True)
        check('a spoofed address is never recorded', seen.stdout.strip() == '0', seen.stdout + seen.stderr[-300:])
        code, _, body = curl('/api/v2/passkeys/auth/start', '-H', 'Content-Type: application/json', '--data-binary', '@-', body=json.dumps({'v': 1, 'username': USER}).encode())
        check('passkeys belong to this address', code == 200 and json.loads(body)['options']['rpId'] == HOST, (code, body[:300]))
        basic = ['-H', 'Authorization: Basic ' + base64.b64encode(f'{USER}:{password}'.encode()).decode()]
        code, _, body = curl('/dav/', '-X', 'PROPFIND', '-H', 'Depth: 1', *basic)
        # 401 asks for a usable password (this one must be changed first); 403 would mean the
        # connection itself is not trusted as https.
        check('WebDAV accepts the front end as https', code == 401, (code, body[:300]))
        plain = subprocess.run(['curl', '-s', '-o', os.devnull, '-w', '%{http_code}', '-X', 'PROPFIND', *basic, f'http://127.0.0.1:{dav}/dav/'], capture_output=True, text=True)
        check('WebDAV refuses a password sent without https', plain.stdout == '403', plain.stdout)
        for _ in range(40):
            code, head, body = curl('/', host=f'memos.{apps}')
            if code:
                break
            time.sleep(0.5)
        check('an installed app has a certificate and asks for a sign-in', code == 403 and b'App Center' in body, (code, body, compose('logs', '--tail', '15', 'https').stdout[-1500:]))
        check('no certificate is made for other names', [curl('/', host=f'{name}.{apps}')[0] for name in ('navidrome', 'made-up')] == [0, 0])
        check('an app address does not reach app management', curl('/api/v2/app-center/catalog', '-H', f'Cookie: {session}', host=f'memos.{apps}')[0] == 403)
        check('the certificate check is not public', curl(f'/_shnas_certificate?domain=memos.{apps}')[0] != 200 or b'<' in curl(f'/_shnas_certificate?domain=memos.{apps}')[2])
        print(json.dumps({'passed': True, 'count': len(CHECKS)}))
    finally:
        if center:
            subprocess.run([*root[:2], 'pkill', '-TERM', '-f', str(config)] if os.geteuid() else ['pkill', '-TERM', '-f', str(config)])
            center.wait(30)
        compose('down', '-v', '--timeout', '2')
        subprocess.run(['docker', 'run', '--rm', '-v', f'{temp}:/t', a.image, 'rm', '-rf', '/t/data', '/t/center', '/t/library'], capture_output=True)
        shutil.rmtree(temp, ignore_errors=True)


if __name__ == '__main__':
    main()
