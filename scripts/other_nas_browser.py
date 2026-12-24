#!/usr/bin/env python3
"""Two NAS connect, one shares a folder, the other accepts it, opens it and downloads from it, and the share
ends. In a real browser against two real servers.

Both servers have to be reachable by a name with a dot at an address that is not this machine's loopback, as
the product refuses anything else: --host names it, for example a line in /etc/hosts."""
import argparse, shutil, sqlite3, subprocess, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_apps_http import clean_scanner
from r205_recovery_http import freeport

HELLO = 'hello from the other NAS\n'.encode() * 2000
NAMES = ('a&b 100% 사진.txt', 'note #1?.txt')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    p.add_argument('--host', default='nas.test')
    p.add_argument('--shots', type=Path)
    p.add_argument('--channel', help='use an installed browser, such as chrome')
    a = p.parse_args()
    failed, errors = [], []

    def check(name, ok, detail=''):
        print('ok  ' if ok else 'FAIL', name, '' if ok else detail, flush=True)
        failed.extend([] if ok else [name])

    with tempfile.TemporaryDirectory(prefix='shnas-two-') as temp, sync_playwright() as pw, clean_scanner(HELLO) as scanner:
        temp, web = Path(temp), Path(temp) / 'web'
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        ports = {'one': freeport(), 'two': freeport()}
        domain = {name: f'{a.host}:{port}' for name, port in ports.items()}
        keys = {'one': 'a1b2c3d4-0000-4000-8000-000000000031', 'two': 'a1b2c3d4-0000-4000-8000-000000000032'}

        def server(name):
            """A server that knows its own address and may talk to one on the same network without https."""
            return f.server(a.binary.resolve(), temp / name, web, ports[name], {
                'NAS_HOST': '0.0.0.0', 'NAS_FEDERATION_DOMAIN': domain[name], 'NAS_ANTIVIRUS_URL': 'http://' + scanner['endpoint'],
                'NAS_FEDERATION_ALLOW_PRIVATE_PEERS': '1', 'NAS_FEDERATION_ALLOW_PLAINTEXT_PEERS': '1'})
        for name in ports:
            (temp / name).mkdir()
            with server(name):
                pass
            with sqlite3.connect(temp / name / '.shnas.db') as db:
                db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
                db.execute("UPDATE feature_flags SET enabled=1 WHERE name='federation'")
                key = keys[name]
                db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,'admin',?,1073741824,'active',?,0,0)", (key, 'boss-' + name, f.verifier(), int(time.time())))
            db.close()
            home = temp / name / 'homes' / key
            home.mkdir(parents=True, exist_ok=True)
            if name == 'one':
                (home / 'Trip' / 'day 1').mkdir(parents=True)
                (home / 'Trip' / '.hidden').write_text('no')
                for file in NAMES:
                    (home / 'Trip' / 'day 1' / file).write_bytes(HELLO)
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        with server('one'), server('two'):
            def signed_in(name):
                context = browser.new_context(viewport={'width': 390, 'height': 844}, locale='ko-KR', service_workers='block', bypass_csp=True)
                context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{keys[name]}','1')")
                page = context.new_page()
                page.set_default_timeout(15000)
                page.on('pageerror', lambda error: errors.append(str(error)))
                page.goto(f'http://127.0.0.1:{ports[name]}/')
                page.fill('#loginForm [name=username]', 'boss-' + name)
                page.fill('#loginForm [name=password]', f.PASSWORD)
                page.press('#loginForm [name=password]', 'Enter')
                page.wait_for_selector('#app:not(.hidden)')
                page.evaluate("setPage('nas')")
                page.wait_for_selector('#nasBody h3')
                return page

            def shot(page, name):
                if a.shots:
                    page.wait_for_timeout(400)
                    page.screenshot(path=str(a.shots / f'nas-{name}.png'))
            body = lambda page: page.inner_text('#nasBody')
            one, two = signed_in('one'), signed_in('two')
            for page, other in ((one, 'two'), (two, 'one')):
                page.click('#nasBody >> text="NAS 연결"')
                page.fill('#nasForm input', domain[other])
                page.click('#nasForm button')
                page.wait_for_function("d=>document.querySelector('#nasBody').innerText.includes(d+'\\n')", arg=domain[other])
            check('each NAS has connected the other', domain['two'] in body(one) and domain['one'] in body(two))
            shot(one, 'connected')

            one.click('#nasBody >> text="NAS 연결"')
            one.fill('#nasForm input', domain['one'])
            one.click('#nasForm button')
            one.wait_for_function("document.querySelector('#nasForm .error').textContent")
            check('a NAS cannot connect itself, and the form says why', '이 NAS의 주소' in one.inner_text('#nasForm .error'), one.inner_text('#nasForm .error'))
            one.evaluate("document.querySelector('#modal').close()")

            one.evaluate("setPage('files')")
            one.wait_for_function("items.some(x=>x.name==='Trip')")
            one.evaluate("ShNASOtherNas.shareWith(items.find(x=>x.name==='Trip'))")
            one.wait_for_selector('#nasForm')
            shot(one, 'form')
            one.fill('#nasForm input', 'nobody@' + domain['two'])
            one.click('#nasForm button')
            one.wait_for_function("document.querySelector('#nasForm .error').textContent")
            check('a wrong name is refused in the form', '받지 않았습니다' in one.inner_text('#nasForm .error'), one.inner_text('#nasForm .error'))
            one.fill('#nasForm input', 'boss-two@' + domain['two'])
            one.click('#nasForm button')
            one.wait_for_function("!document.querySelector('#modal').open")

            two.reload()
            two.wait_for_selector('#nasBody h3')
            check('the share waits for an answer', '수락을 기다립니다' in body(two) and two.text_content('.nas-waiting') == '1', body(two))
            shot(two, 'waiting')
            share = two.evaluate("json('/api/v2/federation/incoming').then(x=>x.shares[0].id)")
            get = "async p=>{const r=await fetch(p);return [r.status,await r.text()]}"
            status, _ = two.evaluate(get, f'/api/v2/federation/incoming/{share}/list')
            check('nothing opens before it is accepted', status == 400, status)
            two.click('#nasBody >> text="수락"')
            two.click('#nasBody >> text="열기"')
            two.wait_for_selector('.nas-crumbs')
            check('the folder shows what is in it and no hidden file', 'day 1' in body(two) and 'hidden' not in body(two), body(two))
            two.click('#nasBody >> text="열기"')
            two.wait_for_function("document.querySelectorAll('.nas-crumbs button').length===3")
            check('names with special characters are right', all(name in body(two) for name in NAMES) and '48.8 KB' in body(two), body(two))
            shot(two, 'folder')

            address = lambda path: f'/api/v2/federation/incoming/{share}/file?path=' + path
            encoded = two.evaluate("p=>encodeURIComponent(p)", 'day 1/' + NAMES[0])
            status, answer = two.evaluate(get, address(encoded))
            check('a file that is not scanned yet is not given', status == 503 and 'federation-file-not-ready' in answer, (status, answer))
            env = {'NAS_ROOT': str(temp / 'one'), 'NAS_DB': str(temp / 'one' / '.shnas.db'), 'NAS_SECRET': f.SECRET, 'NAS_ANTIVIRUS_URL': 'http://' + scanner['endpoint']}
            two.evaluate(get, address(two.evaluate("p=>encodeURIComponent(p)", 'day 1/' + NAMES[1])))
            subprocess.run([str(a.binary.resolve()), 'catalog-worker-once'], env=env, check=True, capture_output=True, timeout=120)
            for index, name in enumerate(NAMES):
                with two.expect_download() as got:
                    two.locator('#nasBody .lifecycle-row', has_text=name).get_by_text('다운로드').click()
                check(f'"{name}" arrives whole', Path(got.value.path()).read_bytes() == HELLO and got.value.suggested_filename[:4] == name[:4], got.value.suggested_filename)
            part = two.evaluate("async p=>{const r=await fetch(p,{headers:{Range:'bytes=6-9'}});return [r.status,await r.text(),r.headers.get('content-type'),r.headers.get('content-disposition').split(';')[0]]}", address(encoded))
            check('a part of a file, always as a download', part == [206, 'from', 'application/octet-stream', 'attachment'], part)
            for bad in ('..%2F..%2F.shnas.db', 'day%201%2F..%2F..', '.hidden'):
                status, answer = two.evaluate(get, address(bad))
                check(f'"{bad}" is refused', status in (400, 410, 502), (status, answer))
            status, _ = one.evaluate(get, f'/api/v2/federation/incoming/{share}/list')
            check('nobody else opens it', status == 404, status)

            one.evaluate("setPage('nas')")
            one.click('#nasBody >> text="공유 끝내기"')
            one.click('[data-confirm-accept]')
            one.wait_for_function("!document.querySelector('#nasBody').innerText.includes('공유 끝내기')")
            two.click('.nas-crumbs button:nth-child(2)')
            two.wait_for_function("document.body.innerText.includes('공유를 끝냈거나')")
            check('an ended share says so', True)
            two.click('.nas-crumbs button:first-child')
            two.click('#nasBody >> text="목록에서 빼기"')
            two.click('[data-confirm-accept]')
            two.wait_for_function("document.querySelector('#nasBody').innerText.includes('받은 공유가 없습니다')")
            check('and it can be taken off the list', True)
            wide = two.evaluate('document.documentElement.scrollWidth<=innerWidth')
            check('nothing is wider than a phone', wide)
        check('the page has no script errors', not errors, errors)
        browser.close()
    print('FAILED: ' + ', '.join(failed) if failed else 'all good')
    return bool(failed)


if __name__ == '__main__':
    sys.exit(main())
