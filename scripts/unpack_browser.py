#!/usr/bin/env python3
"""Somebody unpacks an archive from the menu of a file, sees how far it is, stops it, and reads why it failed.
In a real browser against a real server; only the slow archive is played by the test."""
import argparse, json, shutil, sqlite3, sys, tempfile, time, zipfile
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from locked_zip import locked_zip
from r205_recovery_http import freeport

USER = 'a1b2c3d4-0000-4000-8000-000000000072'


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    p.add_argument('--shots', type=Path)
    p.add_argument('--channel', help='use an installed browser, such as chrome')
    a = p.parse_args()
    failed = []

    def check(name, ok, detail=''):
        print('ok  ' if ok else 'FAIL', name, '' if ok else detail, flush=True)
        failed.extend([] if ok else [name])

    with tempfile.TemporaryDirectory(prefix='shnas-unpack-') as temp, sync_playwright() as pw:
        web, root, port = Path(temp) / 'web', Path(temp) / 'data', freeport()
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        home = root / 'homes' / USER
        home.mkdir(parents=True)
        with f.server(a.binary.resolve(), root, web, port):
            pass
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'one','user',?,1073741824,'active',?,0,0)", (USER, f.verifier(), int(time.time())))
        db.close()
        with zipfile.ZipFile(home / '여행.zip', 'w') as pack:
            for number in range(3):
                pack.writestr(f'바다 {number}.txt', b'sea')
        (home / 'broken.zip').write_bytes(b'not a zip')
        (home / 'locked.zip').write_bytes(locked_zip({'secret.txt': b'secret'}, b'open sesame'))
        for name in ('slow.7z', 'old.rar', 'backup.tar.gz', 'only.gz', 'words.txt'):
            (home / name).write_bytes(b'x')
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        with f.server(a.binary.resolve(), root, web, port):
            errors = []
            context = browser.new_context(viewport={'width': 1200, 'height': 900}, locale='ko-KR', service_workers='block', bypass_csp=True)
            context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{USER}','1')")
            page = context.new_page()
            page.set_default_timeout(15000)
            page.on('pageerror', lambda error: errors.append(str(error)))
            page.goto(f'http://127.0.0.1:{port}/')
            page.fill('#loginForm [name=username]', 'one')
            page.fill('#loginForm [name=password]', f.PASSWORD)
            page.press('#loginForm [name=password]', 'Enter')
            page.wait_for_selector('#app:not(.hidden)')
            page.evaluate("setPage('files')")
            page.wait_for_function("items.some(x=>x.name==='words.txt')")

            def shot(name):
                if a.shots:
                    for width in (1200, 390):
                        page.set_viewport_size({'width': width, 'height': 900})
                        page.wait_for_timeout(400)
                        page.screenshot(path=str(a.shots / f'unpack-{name}-{width}.png'))
                    page.set_viewport_size({'width': 1200, 'height': 900})

            def menu(name):
                page.evaluate("name=>actions(items.find(x=>x.name===name),document.querySelector('main'))", name)
                page.wait_for_selector('#details')
            offered = {}
            for name in ('여행.zip', 'slow.7z', 'old.rar', 'backup.tar.gz', 'only.gz', 'words.txt'):
                menu(name)
                offered[name] = page.locator('#extract').count() == 1
                page.evaluate('closeRowMenu()')
            check('the menu offers it for archives only', offered == {'여행.zip': True, 'slow.7z': True, 'old.rar': True, 'backup.tar.gz': True, 'only.gz': False, 'words.txt': False}, offered)

            menu('여행.zip')
            page.click('#extract')
            page.wait_for_selector('[data-unpack] >> text="열기"')
            said = page.inner_text('[data-unpack] > span')
            check('it says where the files are', '“여행” 폴더에 3개를 풀었습니다.' in said, said)
            page.wait_for_function("items.some(x=>x.name==='여행'&&x.directory)")
            check('the list shows the new folder', True)
            shot('done')
            page.click('[data-unpack] >> text="열기"')
            page.wait_for_function("path==='여행'&&items.length===3")
            check('one click opens it', page.locator('[data-unpack]').count() == 0)

            page.evaluate("path='';syncRoute(true);loadFiles()")
            page.wait_for_function("items.some(x=>x.name==='broken.zip')")
            menu('broken.zip')
            page.click('#extract')
            page.wait_for_selector('[data-unpack] >> text="닫기"')
            said = page.inner_text('[data-unpack] > span')
            check('a broken archive is explained', said.startswith('압축 파일을 읽을 수 없습니다.'), said)
            page.click('[data-unpack] >> text="닫기"')

            menu('locked.zip')
            page.click('#extract')
            page.fill('#unpackForm [name=password]', 'wrong')
            shot('password')
            page.click('#unpackForm button')
            page.wait_for_function("document.querySelector('#unpackHint')?.textContent.includes('맞지 않습니다')")
            check('a wrong password is asked again', page.locator('[data-unpack]').count() == 0)
            page.fill('#unpackForm [name=password]', 'open sesame')
            page.press('#unpackForm [name=password]', 'Enter')
            page.wait_for_selector('[data-unpack] >> text="열기"')
            check('the right one opens it', (home / 'locked' / 'secret.txt').read_bytes() == b'secret')
            page.click('[data-unpack] >> text="닫기"')
            menu('locked.zip')
            page.click('#extract')
            page.wait_for_selector('#unpackForm')
            page.keyboard.press('Escape')
            page.wait_for_selector('#unpackForm', state='hidden')
            check('closing the question leaves everything as it was', page.locator('[data-unpack]').count() == 0 and not (home / 'locked (1)').exists())

            stopped = []

            def slow(route):
                running = {'v': 1, 'id': 'slow', 'state': 'running', 'entries': 1234, 'bytes': 56 << 20}
                if route.request.method == 'DELETE':
                    stopped.append(True)
                elif stopped:
                    running = {'v': 1, 'id': 'slow', 'state': 'failed', 'error': 'archive-cancelled'}
                route.fulfill(status=202 if route.request.method == 'POST' else 200, content_type='application/json', body=json.dumps(running))
            page.route('**/api/v2/files/extract', slow)
            page.route('**/api/v2/files/extract/*', slow)
            menu('slow.7z')
            page.click('#extract')
            page.wait_for_function("document.querySelector('[data-unpack]>span')?.textContent.includes('1,234개')")
            check('a long one shows how far it is', True)
            shot('running')
            wide = page.evaluate('document.documentElement.scrollWidth<=innerWidth')
            page.click('[data-unpack] >> text="취소"')
            page.wait_for_selector('[data-unpack]', state='detached')
            check('it can be stopped', stopped == [True], stopped)
            check('nothing is wider than the page', wide)
            check('the page has no script errors', not errors, errors)
        browser.close()
    print('all good' if not failed else f'failed: {failed}')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
