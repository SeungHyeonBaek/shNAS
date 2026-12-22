#!/usr/bin/env python3
"""End to end: install with `setup.py --url`, then reach the real server through the real HTTPS front end.

Runs the web app, WebDAV and Caddy from the shipped compose files under a throwaway project name.
Only the Office editor is replaced, by a stub that reports what it was sent.
"""
import argparse, base64, hashlib, json, os, re, shutil, subprocess, sys, tempfile, time
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
HOST, PROJECT, USER = 'nas.home.arpa', 'shnas-https-test', 'owner'
SPOOF = '198.51.100.77'
CHECKS = []


def check(name, ok, detail=''):
    assert ok, f'{name}: {detail}'
    CHECKS.append(name)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--image', default='ubuntu:24.04', help='glibc image able to run --binary')
    p.add_argument('--port-base', type=int, default=58440)
    a = p.parse_args()
    http, https, web, dav, office = range(a.port_base, a.port_base + 5)
    temp = Path(tempfile.mkdtemp(prefix='shnas-https-'))
    repo = temp / 'repo'
    data = temp / 'data'
    (repo / 'scripts').mkdir(parents=True)
    for name in ('.env.example', 'compose.yaml', 'compose.build.yaml', 'compose.https.yaml', 'office-entrypoint.sh', 'scripts/setup.py', 'deploy/caddy/Caddyfile'):
        (repo / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(REPO / name, repo / name)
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
    env |= {'COMPOSE_PROJECT_NAME': PROJECT, 'COMPOSE_FILE': f'compose.yaml:compose.build.yaml:compose.https.yaml:{temp}/test.yaml',
            'NAS_HTTP_PORT': str(http), 'NAS_HTTPS_PORT': str(https), 'NAS_WEBDAV_PORT': str(dav), 'NAS_OFFICE_PORT': str(office)}
    compose = lambda *args, **kw: subprocess.run(['docker', 'compose', *args], cwd=repo, env=env, capture_output=True, text=True, **kw)

    def curl(path, *args, scheme='https', body=None):
        port = https if scheme == 'https' else http
        shown = subprocess.run(['curl', '-sS', '-k', '-m', '40', '-i', '--connect-to', f'{HOST}:{443 if scheme == "https" else 80}:127.0.0.1:{port}', *args, f'{scheme}://{HOST}{path}'], capture_output=True, input=body)
        head, _, content = shown.stdout.partition(b'\r\n\r\n')
        while content.startswith(b'HTTP/'):  # 100 Continue
            head, _, content = content.partition(b'\r\n\r\n')
        lines = head.decode('latin-1').split('\r\n')
        code = int(lines[0].split()[1]) if lines[0] else 0
        return code, {k.lower(): v.strip() for k, _, v in (line.partition(':') for line in lines[1:])}, content

    try:
        # The container runs as uid 1000; a throwaway folder may simply be open to it.
        subprocess.run(['docker', 'run', '--rm', '-v', f'{data}:/data', a.image, 'chown', '-R', '1000:1000', '/data'], check=True, capture_output=True)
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
        check('the session cookie is https only', 'secure' in head['set-cookie'].lower(), head['set-cookie'].split(';')[1:])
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
        print(json.dumps({'passed': True, 'count': len(CHECKS)}))
    finally:
        compose('down', '-v', '--timeout', '2')
        subprocess.run(['docker', 'run', '--rm', '-v', f'{temp}:/t', a.image, 'rm', '-rf', '/t/data'], capture_output=True)
        shutil.rmtree(temp, ignore_errors=True)


if __name__ == '__main__':
    main()
