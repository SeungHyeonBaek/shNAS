#!/usr/bin/env python3
"""The menu of a file, the storage bar next to the pages, and the note about the scanner, in a real browser.

    cd scripts && python3 file_menu_browser.py --binary ../rust/target/debug/shnas --web ../web
"""
import argparse, sqlite3, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

ANN = 'a1b2c3d4-0000-4000-8000-000000000096'
GB = 1024 ** 3


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    p.add_argument('--channel')
    a = p.parse_args()
    failed = []

    def check(name, ok, detail=''):
        print('ok  ' if ok else 'FAIL', name, '' if ok else detail, flush=True)
        failed.extend([] if ok else [name])

    with tempfile.TemporaryDirectory(prefix='shnas-menu-') as temp, sync_playwright() as play:
        root, port = Path(temp) / 'data', freeport()
        root.mkdir()
        with f.server(a.binary.resolve(), root, a.web.resolve(), port):
            pass
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,?,'active',?,0,0)", (ANN, f.verifier(), 100 * GB, int(time.time())))
        db.close()
        home = root / 'homes' / ANN
        (home / 'trip').mkdir(parents=True)
        (home / 'letter.pdf').write_bytes(b'%PDF-1.4\n')
        browser = play.chromium.launch(channel=a.channel)
        with f.server(a.binary.resolve(), root, a.web.resolve(), port, {'NAS_COMPONENTS': 'pdf'}):
            page = browser.new_context(viewport={'width': 1280, 'height': 800}, locale='en-US', bypass_csp=True).new_page()
            errors = []
            page.on('pageerror', lambda error: errors.append(str(error)))
            used = [50]

            def usage(route):
                # The worker that measures it does not run here.
                answer = route.fetch()
                route.fulfill(response=answer, json=answer.json() | {'used': used[0] * GB, 'usage_observation': {'state': 'fresh'}})
            page.route('**/api/v2/storage?scope=home*', usage)

            def sign_in():
                page.wait_for_selector('#login:not(.hidden) [name=username]')
                page.fill('#loginForm [name=username]', 'ann')
                page.fill('#loginForm [name=password]', f.PASSWORD)
                page.press('#loginForm [name=password]', 'Enter')
                page.wait_for_selector('.file-row[data-path="letter.pdf"]')
            page.goto(f'http://127.0.0.1:{port}/')
            check('the storage bar is not there before anybody signs in', not page.is_visible('#railStorage'))
            sign_in()
            page.wait_for_selector('#railStorage:not([hidden])')
            level = "document.querySelector('#railStorage i').dataset.level+' '+getComputedStyle(document.querySelector('#railStorage i')).backgroundColor"
            half = page.evaluate(level)
            check('it says how much is used', page.inner_text('#railStorage small') == '50.0 GB of 100.0 GB used', page.inner_text('#railStorage small'))
            colours = [half]
            for used[0] in (85, 97):
                page.evaluate('loadQuota()')
                page.wait_for_function("text=>document.querySelector('#railStorage small').textContent.startsWith(text)", arg=str(used[0]))
                colours.append(page.evaluate(level))
            check('and changes its colour when little is left', [c.split()[0] for c in colours] == ['ok', 'warn', 'critical'] and len({c.split(' ', 1)[1] for c in colours}) == 3, colours)

            # Also when the page starts in another folder than one's own. The measured size is made up here too.
            def account(route):
                answer = route.fetch()
                told = answer.json()
                told['user']['usage_bytes'] = 40 * GB
                route.fulfill(response=answer, json=told)
            page.route('**/api/v2/me', account)
            page.goto(f'http://127.0.0.1:{port}/?scope=shared')
            page.wait_for_function("scope==='shared'")
            page.wait_for_load_state('networkidle')
            check('it is there too when the page starts in the shared folder', page.inner_text('#railStorage small') == '40.0 GB of 100.0 GB used', page.evaluate("document.querySelector('#railStorage').outerHTML"))
            page.unroute('**/api/v2/me')
            page.goto(f'http://127.0.0.1:{port}/')
            page.wait_for_selector('.file-row[data-path="letter.pdf"]')
            page.locator('.file-row[data-path="letter.pdf"] .more').click()
            page.wait_for_selector('#rowMenu #pdfDocumentTools')
            shown = page.evaluate("[...document.querySelectorAll('#rowMenu .row-menu-items>*')].map(e=>e.tagName==='HR'?'-':e.id)")
            check('the menu of a file is in groups', ' '.join(shown) == 'download share - rename move copy pdfDocumentTools - metadata tags versions details - delete', shown)
            check('every entry has an icon that exists', page.evaluate("[...document.querySelectorAll('#rowMenu button')].every(b=>{const use=b.querySelector('svg use');return use&&document.querySelector(use.getAttribute('href'))})"))
            check('every entry is one for a screen reader too', page.evaluate("[...document.querySelectorAll('#rowMenu button')].every(b=>b.getAttribute('role')==='menuitem')"))
            # A list drawn anew scrolls a moment later without moving; only what really moves closes the menu.
            page.evaluate("document.querySelector('#mainContent').dispatchEvent(new Event('scroll'));window.dispatchEvent(new Event('resize'))")
            check('the menu stays when nothing moved', page.locator('#rowMenu').count() == 1)
            check('the whole menu is on the screen', page.evaluate("(()=>{const b=document.querySelector('#rowMenu').getBoundingClientRect();return b.top>=0&&b.bottom<=innerHeight})()"))
            reached = []
            for _ in range(len(shown) - shown.count('-')):
                reached.append(page.evaluate('document.activeElement.id'))
                page.keyboard.press('ArrowDown')
            check('the arrow keys go through all of it in that order', reached == [name for name in shown if name != '-'], reached)
            page.keyboard.press('Escape')
            page.locator('.file-row[data-path="trip"] .more').click()
            check('a folder has its own', page.evaluate("[...document.querySelectorAll('#rowMenu button')].map(b=>b.id).join(' ')") == 'download request rename move copy details delete')
            page.evaluate("document.querySelector('#fileList').style.marginTop='60px';document.querySelector('#mainContent').dispatchEvent(new Event('scroll'))")
            page.wait_for_function("!document.querySelector('#rowMenu:not(.leaving)')")
            check('a menu goes when the list moves away under it', True)
            page.evaluate("document.querySelector('#fileList').style.marginTop=''")
            page.keyboard.press('Escape')

            page.evaluate("setLocalePreference('ko')")
            page.wait_for_function("document.querySelector('#railStorage small').textContent.includes('중')")
            check('the bar speaks the chosen language', True)
            page.evaluate("setLocalePreference('en')")
            page.wait_for_function("document.querySelector('#railStorage small').textContent.includes(' of ')")

            page.set_viewport_size({'width': 390, 'height': 800})
            meta = page.inner_text('.file-row[data-path="trip"] .file-mobile-meta')
            check('a folder on a phone shows only what is known', meta and '—' not in meta, meta)
            page.locator('.file-row[data-path="letter.pdf"] .more').click()
            page.click('#rowMenu #share')
            page.wait_for_selector('#shareScanner')
            check('the note about the scanner fits on a phone', page.evaluate("(()=>{const n=document.querySelector('#shareScanner');return n.scrollWidth<=n.clientWidth+1&&n.getBoundingClientRect().right<=innerWidth})()"))
            page.keyboard.press('Escape')
            page.click('#accountMenu')
            page.click('#accountSignOut')
            page.wait_for_selector('#login:not(.hidden)')
            check('nothing about the space stays after signing out', page.evaluate("document.querySelector('#railStorage').hidden"))
            check('the page has no script errors', not errors, errors)
        browser.close()
    print(f'failed: {failed}' if failed else 'all good')
    raise SystemExit(bool(failed))


if __name__ == '__main__':
    main()
