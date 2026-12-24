#!/usr/bin/env python3
"""An administrator sees what the clean-up would take before turning it on, and a file goes into Shared
with a time and without one. In a real browser against a real server."""
import argparse, shutil, sqlite3, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

ADMIN = 'a1b2c3d4-0000-4000-8000-000000000021'
DAY = 86400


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

    with tempfile.TemporaryDirectory(prefix='shnas-retention-') as temp, sync_playwright() as pw:
        web, root, port = Path(temp) / 'web', Path(temp) / 'data', freeport()
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        root.mkdir()
        with f.server(a.binary.resolve(), root, web, port):
            pass
        now = int(time.time())
        shared, home = root / 'shared', root / 'homes' / ADMIN
        with sqlite3.connect(root / '.shnas.db') as db:
            check('a new installation starts with the clean-up', db.execute("SELECT value FROM settings WHERE name='retention:auto'").fetchone() == ('1',))
            # From here on it is an installation that was there before.
            db.execute("DELETE FROM settings WHERE name='retention:auto'")
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'root1','admin',?,1073741824,'active',?,0,0)", (ADMIN, f.verifier(), now))
            db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
            (home / '.trash').mkdir(parents=True)
            shared.mkdir(exist_ok=True)
            for name, age in (('old', 40), ('new', 2)):
                (home / '.trash' / name).write_text(name)
                db.execute("INSERT INTO trash VALUES(?,?,'home',?,?,3,?)", (name, ADMIN, f'{name}.txt', f'.trash/{name}', now - age * DAY))
            for name, expires in (('past.txt', now - 60), ('later.txt', now + 7200)):
                (shared / name).write_text(name)
                db.execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES(?,?,?)", (name, ADMIN, now - 3600))
                db.execute("INSERT INTO shared_expiries(path,owner_id,expires,created) VALUES(?,?,?,?)", (name, ADMIN, expires, now - 3600))
        db.close()
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        with f.server(a.binary.resolve(), root, web, port):
            errors = []
            context = browser.new_context(viewport={'width': 1200, 'height': 900}, locale='ko-KR', service_workers='block', bypass_csp=True)
            context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{ADMIN}','1')")
            page = context.new_page()
            page.set_default_timeout(15000)
            page.on('pageerror', lambda error: errors.append(str(error)))
            page.goto(f'http://127.0.0.1:{port}/')
            page.fill('#loginForm [name=username]', 'root1')
            page.fill('#loginForm [name=password]', f.PASSWORD)
            page.press('#loginForm [name=password]', 'Enter')
            page.wait_for_selector('#app:not(.hidden)')

            def shot(name):
                if a.shots:
                    for width in (1200, 390):
                        page.set_viewport_size({'width': width, 'height': 900})
                        page.wait_for_timeout(400)
                        page.screenshot(path=str(a.shots / f'retention-{name}-{width}.png'))
                    page.set_viewport_size({'width': 1200, 'height': 900})

            def open_shared():
                page.evaluate("setPage('files');selectScope('shared',true)")
                page.wait_for_function("scope==='shared'&&items.some(x=>x.name==='later.txt')")

            open_shared()
            page.wait_for_timeout(300)
            check('no time is offered or shown while nothing keeps to it', page.locator('#retentionBar').is_hidden() and page.locator('#fileRows .expiry, .file-row .expiry').count() == 0)

            page.evaluate("setPage('admin')")
            page.evaluate("shnasGoToSection('#retentionHeading')")
            page.wait_for_function("document.querySelector('#retentionDue').textContent!==''")
            due = page.text_content('#retentionDue')
            check('the page says that it is off and what is over', '꺼져' in due and '휴지통 1건' in due and '공유 파일 1건' in due, due)
            check('the switch is off', not page.is_checked('#retentionForm [name=automatic]'))
            shot('off')
            page.check('#retentionForm [name=automatic]')
            page.click('#retentionForm button')
            page.wait_for_selector('[data-confirm-accept]')
            said = page.evaluate("document.querySelector('[data-confirm-accept]').closest('dialog,[role=dialog],[role=alertdialog]').textContent")
            check('it says what will go before it is turned on', '휴지통 1건' in said and '공유 파일 1건' in said, said)
            shot('confirm')
            page.click('[data-confirm-accept]')
            page.wait_for_function("document.querySelector('#retentionDue').textContent.includes('한 시간 안에')")
            check('nothing has gone yet', (home / '.trash/old').is_file() and (shared / 'past.txt').is_file())
            page.click('#retentionRun')
            page.click('[data-confirm-accept]')
            page.wait_for_function("document.querySelector('#retentionRun').disabled")
            check('only what was over is gone', not (home / '.trash/old').exists() and (home / '.trash/new').is_file() and not (shared / 'past.txt').exists() and (shared / 'later.txt').is_file())
            shot('on')

            open_shared()
            page.wait_for_selector('#retentionBar:not(.hidden)')
            check('keeping is the first choice', page.get_attribute('#retentionChoice [data-retain="0"]', 'aria-checked') == 'true')
            check('a file with a time says so', page.locator('.file-row[data-path="later.txt"] .expiry').count() == 1)
            page.set_input_files('#fileInput', files=[{'name': 'kept.txt', 'mimeType': 'text/plain', 'buffer': b'kept'}])
            page.wait_for_function("items.some(x=>x.name==='kept.txt')")
            page.click('#retentionChoice [data-retain="3600"]')
            page.set_input_files('#fileInput', files=[{'name': 'hour.txt', 'mimeType': 'text/plain', 'buffer': b'hour'}])
            page.wait_for_function("items.some(x=>x.name==='hour.txt')")
            shot('shared')
            seen = {name: page.evaluate("name=>items.find(x=>x.name===name).expires||0", name) for name in ('kept.txt', 'hour.txt')}
            check('one stays and the other has an hour', seen['kept.txt'] == 0 and 3400 < seen['hour.txt'] - time.time() <= 3600, seen)
            for name in ('kept.txt', 'hour.txt'):
                page.evaluate("name=>void deleteFileEntry(items.find(x=>x.name===name))", name)
                page.wait_for_selector('[data-confirm-accept]')
                asked = page.evaluate("document.querySelector('[data-confirm-accept]').closest('dialog,[role=dialog],[role=alertdialog]').textContent")
                page.click('[data-confirm-accept]')
                page.wait_for_function("name=>!items.some(x=>x.name===name)", arg=name)
                check(f'deleting {name} in Shared says that it goes to the trash', '휴지통으로' in asked and '되돌릴 수 없' not in asked and not (shared / name).exists(), asked)
                if name == 'kept.txt':
                    page.click('[data-undo-trash]')
                    page.wait_for_function("items.some(x=>x.name==='kept.txt')")
                    check('and undo brings it back', (shared / name).read_text() == 'kept')
            page.evaluate("setPage('trash')")
            page.click('#trashScopes [data-scope=shared]')
            page.wait_for_function("document.querySelector('#trashList').textContent.includes('past.txt')")
            check('both files from Shared are in the trash', 'hour.txt' in page.text_content('#trashList'))
            shot('trash')
            check('no script error', not errors, errors)
        browser.close()
    print('FAILED: ' + ', '.join(failed) if failed else 'all passed')
    return bool(failed)


if __name__ == '__main__':
    sys.exit(main())
