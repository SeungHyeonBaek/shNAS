#!/usr/bin/env python3
"""End to end: install with `setup.py --home`, then open the NAS by its number from the home network.

Runs the web app, WebDAV and Caddy from the shipped compose files under a throwaway project name.
This machine plays three visitors by the network it connects through: a device at home, someone on
the internet, and one whose address Docker hides. With --office the real editor runs too and a
document is typed into in a browser and saved (needs Playwright, 4 GB of memory and some minutes).
"""
import argparse, io, json, os, re, shutil, subprocess, sys, tempfile, time, zipfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
PROJECT, USER = 'shnas-home-test', 'owner'
HOME, INTERNET = '192.168.213', '203.0.113'
CHECKS = []


def check(name, ok, detail=''):
    assert ok, f'{name}: {detail}'
    CHECKS.append(name)
    print('ok  ', name, flush=True)


def run(*argv, **kw):
    return subprocess.run(argv, capture_output=True, text=True, **kw)


def document(text):
    file = io.BytesIO()
    with zipfile.ZipFile(file, 'w') as z:
        z.writestr('[Content_Types].xml', '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>')
        z.writestr('_rels/.rels', '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr('word/document.xml', f'<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>')
    return file.getvalue()


# Speaks the scanner's protocol: length-prefixed pieces until an empty one, then a verdict.
SCANNER = '''use IO::Socket::INET;
my $server = IO::Socket::INET->new(LocalPort => 3310, Listen => 5, ReuseAddr => 1) or die;
while (my $client = $server->accept) {
  my ($word, $size, $piece) = ("");
  while (read($client, my $byte, 1)) { last if $byte eq "\\0" || $byte eq "\\n"; $word .= $byte }
  if ($word =~ /INSTREAM/) {
    while (read($client, $size, 4) == 4) { my $n = unpack("N", $size) or last; read($client, $piece, $n) }
    print $client "stream: OK\\0";
  } else { print $client $word =~ /PING/ ? "PONG\\0" : "ClamAV test\\0" }
  close $client;
}
'''


def words(content):
    with zipfile.ZipFile(io.BytesIO(content)) as z:
        return re.sub(r'<[^>]+>', '', z.read('word/document.xml').decode())


def type_words(site, user, password):
    from playwright.sync_api import sync_playwright
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        # The warning about the certificate is what a person clicks away once.
        page = browser.new_context(viewport={'width': 1280, 'height': 900}, ignore_https_errors=True, locale='en-US').new_page()
        page.set_default_timeout(90000)
        page.goto(site)
        page.fill('#username', user)
        page.fill('#password', password)
        page.click('#loginForm button[type=submit]')
        page.wait_for_selector('#fileList .file-row')
        page.goto(site + '/assets/office.html?scope=home&path=letter.docx&mode=edit')
        editor = page.frame_locator('iframe[name=frameEditor]')
        editor.locator('#editor_sdk').wait_for()
        time.sleep(15)
        editor.locator('#editor_sdk').click(position={'x': 500, 'y': 300})
        page.keyboard.press('Control+End')
        page.keyboard.type(' and more words', delay=60)
        time.sleep(5)
        page.close()  # the editor hands the document back some seconds after the last one leaves
        browser.close()


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--image', default='ubuntu:24.04', help='glibc image able to run --binary')
    p.add_argument('--port-base', type=int, default=58450)
    p.add_argument('--office', action='store_true', help='also edit a document with the real editor')
    a = p.parse_args()
    http, https, web, dav, office = range(a.port_base, a.port_base + 5)
    temp = Path(tempfile.mkdtemp(prefix='shnas-home-'))
    repo, data, site = temp / 'repo', temp / 'data', f'{HOME}.2'
    (repo / 'scripts').mkdir(parents=True)
    for name in ('.env.example', 'compose.yaml', 'compose.build.yaml', 'compose.https.yaml', 'compose.components.yaml', 'office-entrypoint.sh', 'scripts/setup.py', 'scripts/components.py', 'scripts/update.py', 'rust/src/components.json'):
        (repo / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(REPO / name, repo / name)
    shutil.copytree(REPO / 'deploy/caddy', repo / 'deploy/caddy')
    done = run(sys.executable, 'scripts/setup.py', '--home', site, '--features', 'antivirus,office', '--port', str(web), '--data-root', str(data), '--user', USER, cwd=repo)
    assert done.returncode == 0, done.stderr
    check('setup shows the address to open', f'open https://{site}\n' in done.stdout, done.stdout)
    password = re.search(r'password: (\S+)', done.stdout)[1]
    settings = dict(line.split('=', 1) for line in (repo / '.env').read_text().splitlines() if '=' in line and not line.startswith('#'))
    app = f'image: {a.image}, volumes: ["{a.binary.resolve()}:/usr/local/bin/shnas:ro", "{REPO / "web"}:/app/web:ro"], user: "1000:1000"'
    env_app = '{NAS_ROOT: /data, NAS_DB: /data/.shnas.db, NAS_STATIC: /app/web, NAS_HOST: 0.0.0.0, NAS_PORT: "8080"}'
    caddy = re.search(r'caddy@sha256:[0-9a-f]+', (repo / 'compose.https.yaml').read_text())[0]
    (temp / 'office.caddy').write_text(':80 {\n\trespond "path={path} host={header.X-Forwarded-Host}."\n}\n')
    (temp / 'scanner.pl').write_text(SCANNER)
    stub = '' if a.office else f'''
    image: {caddy}
    entrypoint: ["caddy", "run", "--config", "/office.caddy", "--adapter", "caddyfile"]
    volumes: ["{temp}/office.caddy:/office.caddy:ro"]
    healthcheck: {{test: ["CMD", "true"], interval: 1s, start_period: 0s}}'''
    (temp / 'test.yaml').write_text(f'''services:
  web: {{container_name: {PROJECT}-web, {app}, environment: {env_app}, healthcheck: {{test: ["CMD", "true"], interval: 1s, start_period: 0s}}}}
  webdav: {{container_name: {PROJECT}-webdav, {app}, environment: {env_app}}}
  catalog-worker: {{container_name: {PROJECT}-worker, {app}}}
  clamav:
    container_name: {PROJECT}-clamav
    image: {a.image}
    user: "1000:1000"
    entrypoint: ["perl", "/scanner.pl"]
    volumes: ["{temp}/scanner.pl:/scanner.pl:ro"]
  office:
    container_name: {PROJECT}-office{stub}
''')
    env = {k: v for k, v in os.environ.items() if not k.startswith(('NAS_', 'COMPOSE_'))}
    env |= {'COMPOSE_PROJECT_NAME': PROJECT, 'COMPOSE_FILE': f'compose.yaml:compose.build.yaml:compose.components.yaml:compose.https.yaml:{temp}/test.yaml',
            'NAS_HTTP_PORT': f'127.0.0.1:{http}', 'NAS_HTTPS_PORT': f'127.0.0.1:{https}', 'NAS_WEBDAV_PORT': str(dav), 'NAS_OFFICE_PORT': str(office)}
    compose = lambda *args: run('docker', 'compose', *args, cwd=repo, env=env)

    def curl(url, *args):
        shown = subprocess.run(['curl', '-sS', '-m', '20', '-w', '\n%{http_code}', *args, url], capture_output=True)
        body, _, code = shown.stdout.rpartition(b'\n')
        return int(code or 0), body, shown.stderr.decode()

    networks = {HOME: f'{PROJECT}-lan', INTERNET: f'{PROJECT}-wan'}
    try:
        subprocess.run(['docker', 'run', '--rm', '-v', f'{data}:/data', a.image, 'chown', '-R', '1000:1000', '/data'], check=True, capture_output=True)
        up = compose('up', '-d', '--no-deps', '--no-build', 'web', 'webdav', 'office', 'https', 'catalog-worker', 'clamav')
        assert up.returncode == 0, up.stderr[-1500:]
        for prefix, name in networks.items():
            made = run('docker', 'network', 'create', '--subnet', f'{prefix}.0/24', name)
            assert made.returncode == 0, made.stderr
            joined = run('docker', 'network', 'connect', '--ip', f'{prefix}.2', name, f'{PROJECT}-https')
            assert joined.returncode == 0, joined.stderr
        for _ in range(80):
            if curl(f'https://{site}/api/health', '-k')[0] == 200:
                break
            time.sleep(0.5)
        code, body, error = curl(f'https://{site}/', '-k')
        check('a device at home opens the page', code == 200 and b'loginForm' in body, (code, error, compose('logs', '--tail', '15', 'https').stdout[-2500:]))
        code, body, _ = curl(f'http://{site}/x', '-o', os.devnull, '-w', '%{redirect_url}\n%{http_code}')
        check('plain http leads to https', (code, body) == (308, f'https://{site}/x'.encode()), (code, body))

        code, ca, _ = curl(f'http://{site}/shnas-home.crt')
        check('the certificate can be fetched and holds no private key', code == 200 and b'BEGIN CERTIFICATE' in ca and b'PRIVATE' not in ca, (code, ca[:200]))
        (temp / 'home.crt').write_bytes(ca)
        trusted = ('--cacert', str(temp / 'home.crt'))
        check('with it installed there is no warning', curl(f'https://{site}/', *trusted)[0] == 200, curl(f'https://{site}/', *trusted)[2])
        for path in ('/root.key', '/shnas-home.crt/../root.key', '/shnas-home.crt/../../../../../../etc/caddy/Caddyfile'):
            code, body, _ = curl(f'http://{site}{path}', '--path-as-is')
            check(f'{path} is not served', code != 200 and b'PRIVATE' not in body, (code, body[:100]))

        gateway = settings['NAS_NETWORK_PREFIX'] + '.2'
        for who, address in (('someone on the internet', f'{INTERNET}.2'), ('a visitor whose address is hidden', gateway)):
            for scheme in ('https', 'http'):
                check(f'{who} gets nothing over {scheme}', curl(f'{scheme}://{address}/', '-k')[:2] == (0, b''), curl(f'{scheme}://{address}/', '-k'))
        spoof = ('-H', 'X-Forwarded-For: 192.168.0.9', '-H', 'X-Real-IP: 192.168.0.9')
        check('claiming a home address does not help', curl(f'https://{INTERNET}.2/', '-k', *spoof)[0] == 0)
        check('a web site elsewhere cannot use its name for this machine', curl(f'https://evil.example/', '-k', '--resolve', f'evil.example:443:{site}')[0] == 0)
        check('a name of the home network works', curl(f'https://shnas.local/', '-k', '--resolve', f'shnas.local:443:{site}')[0] == 200)

        code, body, _ = curl(f'https://{site}/api/v2/login', '-k', '-D', str(temp / 'head'), '-H', 'Content-Type: application/json', '-H', f'Origin: https://{site}', '-d', json.dumps({'username': USER, 'password': password}))
        named = curl('https://shnas.local/api/v2/login', '-k', '--resolve', f'shnas.local:443:{site}', '-H', 'Content-Type: application/json', '-H', 'Origin: https://shnas.local', '-d', json.dumps({'username': USER, 'password': password}))
        check('and also at the name', named[0] == 200, named)
        cookies = [line for line in (temp / 'head').read_text().splitlines() if line.lower().startswith('set-cookie:')]
        check('the first administrator signs in', code == 200, (code, body[:300]))
        check('every sign-in cookie is https only', cookies and all('; Secure' in line for line in cookies), len(cookies))
        code, body, _ = curl(f'https://{site}/dav/', '-k', '-X', 'PROPFIND', '-H', 'Depth: 0', '-u', f'{USER}:{password}')
        check('WebDAV accepts the front end as https', code == 401, (code, body[:200]))
        secret = 'a password for this throwaway test 2026'
        code, body, _ = curl(f'http://127.0.0.1:{web}/api/v2/login', '-c', str(temp / 'jar'), '-H', 'Content-Type: application/json', '-d', json.dumps({'username': USER, 'password': password}))
        token = json.loads(body)['csrf']
        code, body, _ = curl(f'http://127.0.0.1:{web}/api/v2/me/password', '-b', str(temp / 'jar'), '-H', f'X-CSRF-Token: {token}', '-H', 'Content-Type: application/json', '-d', json.dumps({'v': 1, 'current_password': password, 'new_password': secret}))
        assert code == 200, body
        (temp / 'letter.docx').write_bytes(document('first words'))
        token = json.loads(curl(f'http://127.0.0.1:{web}/api/v2/login', '-c', str(temp / 'jar'), '-H', 'Content-Type: application/json', '-d', json.dumps({'username': USER, 'password': secret}))[1])['csrf']
        code, body, _ = curl(f'http://127.0.0.1:{web}/api/v2/files/upload?scope=home&path=&name=letter.docx', '-b', str(temp / 'jar'), '-H', f'X-CSRF-Token: {token}', '-T', str(temp / 'letter.docx'))
        assert code == 201, (code, body)
        post = lambda path, value: curl(f'http://127.0.0.1:{web}/api/v2/{path}', '-b', str(temp / 'jar'), '-H', f'X-CSRF-Token: {token}', '-H', 'Content-Type: application/json', '-d', json.dumps({'v': 1, 'scope': 'home', 'path': 'letter.docx', **value}))

        def scanned(ask):
            began = time.monotonic()
            while True:
                code, body, _ = ask()
                if b'antivirus-scan-pending' not in body or time.monotonic() > began + 60:
                    print(f'     (scanned after {time.monotonic() - began:.1f} s)')
                    return code, body
                time.sleep(0.5)
        code, body, _ = post('shares', {'expires_in': 3600})
        link = f"https://{site}{json.loads(body)['url']}"
        code, body = scanned(lambda: curl(link, '-k'))
        check('a share link works right after the installation', code == 200 and words(body) == 'first words', (code, body[:300]))
        code, body = scanned(lambda: post('files/office-session', {'mode': 'edit', 'lang': 'en'}))
        check('documents can be edited right after the installation', code == 200 and json.loads(body)['server'] == '/office-server', (code, body[:300]))
        if a.office:
            for _ in range(120):
                if curl(f'https://{site}/office-server/healthcheck', '-k')[:2] == (200, b'true'):
                    break
                time.sleep(2)
            type_words(f'https://{site}', USER, secret)
            until, seen = time.monotonic() + 90, ''
            while 'more words' not in seen and time.monotonic() < until:
                time.sleep(2)
                seen = words(curl(f'http://127.0.0.1:{web}/api/v2/files/download?scope=home&path=letter.docx', '-b', str(temp / 'jar'))[1])
            check('a document edited in the browser is saved', 'first words' in seen and 'and more words' in seen, (seen, compose('logs', '--tail', '30', 'web').stdout[-1500:]))
        else:
            code, body, _ = curl(f'https://{site}/office-server/doc', '-k')
            check('the Office editor is reached at the same address', code == 200 and body == f'path=/doc host={site}/office-server.'.encode(), (code, body))
        print(json.dumps({'passed': True, 'count': len(CHECKS)}))
    finally:
        for name in networks.values():
            run('docker', 'network', 'disconnect', '-f', name, f'{PROJECT}-https')
            run('docker', 'network', 'rm', name)
        compose('down', '-v', '--timeout', '2')
        run('docker', 'run', '--rm', '-v', f'{temp}:/t', a.image, 'rm', '-rf', '/t/data')
        shutil.rmtree(temp, ignore_errors=True)


if __name__ == '__main__':
    main()
