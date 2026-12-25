#!/usr/bin/env python3
"""A text is saved twice and an earlier version comes back, notifications offer what the account may use,
a new password ends everything that was connected, and an administrator who lost it gets in again from the server. In a real browser against a real server."""
import argparse, re, shutil, sqlite3, subprocess, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

PEOPLE = {'ann': ('user', 'a1b2c3d4-0000-4000-8000-000000000011'), 'root1': ('admin', 'a1b2c3d4-0000-4000-8000-000000000012')}
NEW_PASSWORD = 'quite-another-long-phrase-7'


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

    with tempfile.TemporaryDirectory(prefix='shnas-account-') as temp, sync_playwright() as pw:
        web, root, port = Path(temp) / 'web', Path(temp) / 'data', freeport()
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        root.mkdir()
        with f.server(a.binary.resolve(), root, web, port):
            pass
        with sqlite3.connect(root / '.shnas.db') as db:
            for name, (role, key) in PEOPLE.items():
                db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,?,?,1073741824,'active',?,0,0)", (key, name, role, f.verifier(), int(time.time())))
                (root / 'homes' / key).mkdir(parents=True, exist_ok=True)
            db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
            db.execute("INSERT INTO dav_passwords(id,owner_id,verifier,created,revoked) VALUES('connected',?,?,1,0)", (PEOPLE['ann'][1], f.verifier()))
        db.close()
        note = root / 'homes' / PEOPLE['ann'][1] / 'note.txt'
        note.write_text('first')
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        with f.server(a.binary.resolve(), root, web, port):
            errors = []

            def signed_in(name, password=f.PASSWORD):
                context = browser.new_context(viewport={'width': 390, 'height': 844}, locale='ko-KR', service_workers='block', bypass_csp=True)
                context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{PEOPLE[name][1]}','1')")
                page = context.new_page()
                page.set_default_timeout(15000)
                page.on('pageerror', lambda error: errors.append(str(error)))
                page.goto(f'http://127.0.0.1:{port}/')
                page.fill('#loginForm [name=username]', name)
                page.fill('#loginForm [name=password]', password)
                page.press('#loginForm [name=password]', 'Enter')
                page.wait_for_selector('#app:not(.hidden)')
                return page
            shot = lambda page, name: a.shots and (page.wait_for_timeout(400), page.screenshot(path=str(a.shots / f'account-{name}.png')))

            page = signed_in('ann')
            editor = page.context.new_page()
            editor.set_default_timeout(15000)
            editor.goto(f'http://127.0.0.1:{port}/assets/text.html?scope=home&path=note.txt')
            editor.wait_for_function("document.querySelector('#textEditor').value==='first'")
            for text in ('second', 'third'):
                editor.fill('#textEditor', text)
                with editor.expect_response(lambda r: 'text-save' in r.url) as saved:
                    editor.click('#editorSave')
                editor.wait_for_function("!document.querySelector('#editorSave').disabled")
                check(f'the text editor saves "{text}"', saved.value.ok and note.read_text() == text, editor.text_content('#editorStatus'))
            editor.close()

            page.evaluate("loadFiles()")
            page.wait_for_function("items.some(x=>x.name==='note.txt')")
            page.evaluate("versionHistory(items.find(x=>x.name==='note.txt'))")
            page.wait_for_function("document.querySelectorAll('[data-version]').length===2")
            shot(page, 'versions')
            page.locator('[data-version]').last.click()
            page.click('[data-confirm-accept]')
            page.wait_for_function("!document.querySelector('#modal').open")
            check('the first version is back', note.read_text() == 'first', note.read_text())
            page.evaluate("versionHistory(items.find(x=>x.name==='note.txt'))")
            page.wait_for_function("document.querySelectorAll('[data-version]').length===3")
            check('and what it replaced is a version now', True)
            page.evaluate("document.querySelector('#modal').close()")

            channels = "[...document.querySelectorAll('#notificationForm [name=channel] option')].map(x=>x.value)"
            page.evaluate("loadTools().then(()=>document.querySelector('#notificationSettings').click())")
            page.wait_for_selector('#notificationForm')
            check('a person is offered the browser only', page.evaluate(channels) == ['web_push'], page.evaluate(channels))
            shot(page, 'notifications-user')
            page.evaluate("document.querySelector('#modal').close()")
            admin = signed_in('root1')
            admin.evaluate("loadTools().then(()=>document.querySelector('#notificationSettings').click())")
            admin.wait_for_selector('#notificationForm')
            check('an admin is offered mail and a webhook as well', sorted(admin.evaluate(channels)) == ['email', 'web_push', 'webhook'])
            admin.select_option('#notificationForm [name=channel]', 'email')
            shot(admin, 'notifications-admin')
            admin.context.close()

            second = signed_in('ann')
            page.evaluate('openPasswordChange()')
            page.wait_for_selector('#passwordChangeForm')
            shot(page, 'password')
            page.fill('#passwordChangeForm [name=current]', f.PASSWORD)
            page.fill('#passwordChangeForm [name=next]', NEW_PASSWORD)
            page.click('#passwordChangeForm button[type=submit]')
            page.wait_for_selector('#loginForm [name=username]')
            status = second.evaluate("fetch('/api/v2/files?scope=home').then(r=>r.status)")
            check('a new password signs out the other browser', status == 401, status)
            with sqlite3.connect(root / '.shnas.db') as db:
                left = db.execute("SELECT count(*) FROM dav_passwords WHERE revoked=0 AND owner_id=?", (PEOPLE['ann'][1],)).fetchone()[0]
            db.close()
            check('and disconnects the drives', left == 0, left)
            again = signed_in('ann', NEW_PASSWORD)
            check('the new password signs in', again.evaluate("me.username") == 'ann')

            # The only administrator has lost everything: a command on the server gives a code for the sign-in page.
            def on_the_server(*words):
                return subprocess.run([a.binary.resolve(), 'account-reset', *words], env=f.environment(root, web, port), capture_output=True, text=True, timeout=60)
            boss = signed_in('root1')
            check('the command without a name lists the administrators', 'root1' in on_the_server().stdout.split() and 'ann' not in on_the_server().stdout.split())
            check('a name nobody has is refused', on_the_server('nobody').returncode != 0)
            answer = on_the_server('root1')
            code = re.search(r'^  ((?:[A-Z2-7]{4}-){5}[A-Z2-7]{4})$', answer.stdout, re.M)
            check('it prints a code', bool(code), answer.stdout + answer.stderr)
            check('who was signed in is signed out', boss.evaluate("fetch('/api/v2/files?scope=home').then(r=>r.status)") == 401)
            boss.goto(f'http://127.0.0.1:{port}/')
            boss.wait_for_selector('#login:not(.hidden) #username')
            boss.fill('#username', 'root1')
            boss.fill('#password', f.PASSWORD)
            boss.press('#password', 'Enter')
            boss.wait_for_function("document.querySelector('#loginError').textContent!==''")
            check('the old password is gone', not boss.is_visible('#app'))
            boss.click('#showReset')
            boss.click('.reset-owner summary')
            shot(boss, 'reset')
            check('the page names the command', 'account-reset' in boss.inner_text('.reset-owner code') and boss.evaluate("document.documentElement.scrollWidth<=innerWidth"))
            boss.click('#showRedeemFromRequest')
            boss.fill('#redeemUsername', 'root1')
            boss.fill('#redeemToken', code[1].lower().replace('-', ''))
            boss.fill('#redeemPassword', NEW_PASSWORD)
            boss.fill('#redeemConfirm', NEW_PASSWORD)
            boss.click('#resetRedeemForm button[type=submit]')
            boss.wait_for_selector('#loginForm:not(.hidden)')
            check('and the code makes a new one', signed_in('root1', NEW_PASSWORD).evaluate("me.role") == 'admin')
            check('no script error', not errors, errors)
        browser.close()
    print('FAILED: ' + ', '.join(failed) if failed else 'all passed')
    return bool(failed)


if __name__ == '__main__':
    sys.exit(main())
