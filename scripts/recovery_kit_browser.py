#!/usr/bin/env python3
"""An administrator makes the recovery kit in a real browser, and the file opens with scripts/recovery_kit.py."""
import argparse, shutil, sqlite3, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import expect, sync_playwright
import r203_http_regression as f, recovery_kit
from backup_locations_http import backup_keys, worker
from r205_recovery_http import freeport

ADMIN = 'a1b2c3d4-0000-4000-8000-000000000002'
PASSWORD = '열두 글자가 넘는 비밀번호'


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    p.add_argument('--shots', type=Path)
    p.add_argument('--channel', help='use an installed browser, such as chrome')
    a = p.parse_args()
    binary, failed = a.binary.resolve(), []

    def check(name, ok, detail=''):
        print('ok  ' if ok else 'FAIL', name, '' if ok else detail, flush=True)
        failed.extend([] if ok else [name])

    with tempfile.TemporaryDirectory(prefix='shnas-kit-') as temp, sync_playwright() as pw:
        web = Path(temp) / 'web'
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        for width, height, language in ((1280, 900, 'ko-KR'), (390, 844, 'en-US')):
            root, port, label, keys = Path(temp) / f'data{width}', freeport(), f'{width}px', backup_keys()
            root.mkdir()
            with f.server(binary, root, web, port):
                pass
            with sqlite3.connect(root / '.shnas.db') as db:
                db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'root1','admin',?,1073741824,'active',?,0,0)", (ADMIN, f.verifier(), int(time.time())))
                db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
            db.close()
            with f.server(binary, root, web, port), worker(binary, root, web, keys):
                context, errors = browser.new_context(viewport={'width': width, 'height': height}, locale=language, service_workers='block', accept_downloads=True), []
                # The first-run checklist opens on its own and would cover the button.
                context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{ADMIN}','1')")
                page = context.new_page()
                page.set_default_timeout(15000)
                page.on('pageerror', lambda error: errors.append(str(error)))
                shot = lambda name: a.shots and page.screenshot(path=str(a.shots / f'{width}-kit-{name}.png'))
                try:
                    page.goto(f'http://127.0.0.1:{port}/')
                    page.fill('#loginForm [name=username]', 'root1')
                    page.fill('#loginForm [name=password]', f.PASSWORD)
                    page.click('#loginForm button[type=submit]')
                    page.wait_for_selector('#app:not(.hidden)')
                    page.wait_for_load_state('networkidle')
                    page.keyboard.press('Escape')
                    page.evaluate("setPage('admin');shnasGoToSection('#backupHeading')")
                    page.locator('#makeRecoveryKit').scroll_into_view_if_needed()
                    shot('button')
                    page.click('#makeRecoveryKit')
                    page.fill('#kitForm [name=password]', PASSWORD)
                    page.fill('#kitForm [name=again]', PASSWORD + '!')
                    page.click('#kitForm button[type=submit]')
                    expect(page.locator('#kitError')).not_to_be_empty()
                    shot('form')
                    check(f'{label}: a typing mistake is caught before anything is sent', page.locator('#stepUpForm').count() == 0)
                    page.fill('#kitForm [name=again]', PASSWORD)
                    page.click('#kitForm button[type=submit]')
                    page.fill('#stepUpForm [name=current_password]', f.PASSWORD)
                    with page.expect_download() as download:
                        page.click('#stepUpForm button[type=submit]')
                    page.wait_for_selector('.kit-command')
                    shot('done')
                    name = download.value.suggested_filename
                    kit = recovery_kit.unlock(Path(download.value.path()).read_text(), PASSWORD)
                    check(f'{label}: the downloaded file opens and holds the backup keys', all(recovery_kit.plain(kit['settings'][key]) == value for key, value in keys.items()), sorted(kit['settings']))
                    check(f'{label}: the page tells how to use that file', name in page.inner_text('.kit-command'), name)
                    raw = page.evaluate("[...document.querySelectorAll('#modal *')].filter(n=>!n.children.length&&/^(kit|backup|error)\\.[\\w.-]+$/.test(n.textContent.trim())).map(n=>n.textContent)")
                    check(f'{label}: every text is there', not raw, raw)
                    wide = page.evaluate("document.documentElement.scrollWidth-document.documentElement.clientWidth")
                    check(f'{label}: nothing is wider than the screen', wide <= 0, wide)
                    check(f'{label}: no script error', not errors, errors)
                except Exception as error:
                    shot('failed')
                    print('STATE', page.evaluate("({modal:document.querySelector('dialog[open]')?.innerText,toast:document.querySelector('#toast')?.textContent})"), errors)
                    check(f'{label}: finished', False, str(error)[:600])
                context.close()
        browser.close()
    print(f'{len(failed)} failed' if failed else 'all passed')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
