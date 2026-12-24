#!/usr/bin/env python3
"""Somebody gets a password for SFTP, sees how to connect, and takes it back. In a real browser, with the
worker that writes the accounts. The server itself needs a container (sftp_e2e.py); what it would say
about itself is written here."""
import argparse, json, os, shutil, sqlite3, subprocess, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from page_contrast import faint_text
from r205_recovery_http import freeport

ADMIN = 'a1b2c3d4-0000-4000-8000-000000000033'


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    p.add_argument('--shots', type=Path)
    p.add_argument('--channel', help='use an installed browser, such as chrome')
    a = p.parse_args()
    binary, failed = str(a.binary.resolve()), []

    def check(name, ok, detail=''):
        print('ok  ' if ok else 'FAIL', name, '' if ok else detail, flush=True)
        failed.extend([] if ok else [name])

    with tempfile.TemporaryDirectory(prefix='shnas-sftp-ui-') as temp, sync_playwright() as pw:
        web, root, control, status, port = Path(temp) / 'web', Path(temp) / 'data', Path(temp) / 'control', Path(temp) / 'status', freeport()
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        root.mkdir()
        control.mkdir()
        status.mkdir()
        extra = {'NAS_SFTP_CONTROL': str(control), 'NAS_SFTP_STATUS': str(status), 'NAS_NFS_CONTROL': temp, 'NAS_SMB_CONTROL': temp, 'NAS_DLNA_CONTROL': temp, 'NAS_COMPONENTS': 'sftp'}
        with f.server(a.binary.resolve(), root, web, port, extra):
            pass
        for folder in ('shared', f'homes/{ADMIN}'):
            (root / folder).mkdir(exist_ok=True, parents=True)
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'root1','admin',?,1073741824,'active',?,0,0)", (ADMIN, f.verifier(), int(time.time())))
            db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
        db.close()
        env = {k: v for k, v in os.environ.items() if not k.startswith(('NAS_', 'COMPOSE_'))} | extra
        worker = env | {'NAS_ROOT': str(root), 'NAS_DB': str(root / '.shnas.db'), 'NAS_STATIC': str(web), 'NAS_SECRET': f.SECRET, 'NAS_TOTAL_QUOTA_BYTES': '0', 'NAS_WORKER_MODE': '1', 'NAS_WORKER_ID': 'test'}
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        started = []
        with f.server(a.binary.resolve(), root, web, port, extra), open(Path(temp) / 'log', 'wb') as log:
            try:
                started.append(subprocess.Popen([binary, 'notification-worker'], env=worker, stdout=log, stderr=log))
                errors = []
                context = browser.new_context(viewport={'width': 1200, 'height': 900}, locale='ko-KR', service_workers='block', bypass_csp=True)
                context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{ADMIN}','1')")
                page = context.new_page()
                page.set_default_timeout(20000)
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
                            page.locator('#sftpHeading').scroll_into_view_if_needed()
                            page.screenshot(path=str(a.shots / f'sftp-{name}-{width}.png'))
                        page.set_viewport_size({'width': 1200, 'height': 900})

                def says(*texts):
                    page.wait_for_function('texts=>texts.some(text=>document.querySelector("#sftpStatus").textContent.includes(text))', arg=list(texts), timeout=20000)

                def server(**more):
                    """What the server says about itself every half minute."""
                    value = {'v': 1, 'time': int(time.time()), 'listening': True, 'problem': '', 'addresses': ['192.168.0.5', 'fd00::5'], 'port': 2222,
                             'host_keys': [{'type': 'ED25519', 'sha256': 'A' * 43}, {'type': 'RSA', 'sha256': 'B' * 43}]} | more
                    (status / 'new').write_text(json.dumps(value))
                    (status / 'new').replace(status / 'status.json')

                def told(done, seconds=15):
                    until = time.monotonic() + seconds
                    while True:
                        text = (control / 'access.json').read_text() if (control / 'access.json').exists() else '{}'
                        if done(json.loads(text)) or time.monotonic() > until:
                            return json.loads(text)
                        time.sleep(.2)

                def make(kind):
                    page.click('#sftpActions button:has-text("비밀번호")')
                    page.click(f'.sftp-choice:has-text("{kind}")')
                    page.fill('#stepUpForm [name=current_password]', f.PASSWORD)
                    page.click('#stepUpForm [type=submit]')
                    return page.wait_for_selector('.drive-secret').inner_text()

                page.evaluate("setPage('settings')")
                page.click('.ui-section-nav [data-category=connect]')
                says('꺼져 있습니다')
                check('off at first, and an administrator can turn it on', page.locator('#sftpActions button').all_inner_texts() == ['켜기'])
                server(listening=False)
                page.click('#sftpActions button')
                says('비밀번호를 만들면')
                check('nobody has an account yet', told(lambda now: now.get('on')) == {'v': 1, 'on': True, 'accounts': []}, told(lambda now: True))
                shot('ready')
                page.click('#sftpActions button')
                page.wait_for_selector('.sftp-choice')
                check('it asks what for', page.locator('.sftp-choice').count() == 2)
                check('every text of the question can be read', not faint_text(page), faint_text(page))
                shot('ask')
                page.keyboard.press('Escape')
                # The port opens only once somebody has a password.
                first = make('내가 쓸 프로그램')
                now = told(lambda now: now['accounts'])
                check('the server learns who may come in', [one['name'] for one in now['accounts']] == ['root1'] and first not in json.dumps(now), now)
                check('and what they find there', {one['name']: one['write'] for one in now['accounts'][0]['grant']['folders']} == {'home': True, 'shared': True} and now['accounts'][0]['grant']['keep_deleted'], now)
                guide = page.inner_text('#modalBody')
                check('address, port, name and fingerprint are there', all(text in guide for text in ('192.168.0.5', '2222', 'root1', 'SHA256:' + 'A' * 43)), guide)
                check('every text of the guide can be read', not faint_text(page), faint_text(page))
                shot('guide')
                server()
                page.click('.drive-systems button:has-text("rclone")')
                guide = page.inner_text('#modalBody')
                check('rclone has commands of its own', 'rclone config create nas sftp host=192.168.0.5 port=2222 user=root1 shell_type=none' in guide, guide)
                check('and the password is in none of them, for the history of the shell', not any(first in text for text in page.locator('.drive-value code:not(.drive-secret)').all_inner_texts()))
                shot('rclone')
                page.click('.drive-systems button:has-text("restic")')
                guide = page.inner_text('#modalBody')
                check('so has restic, and says which password it needs', 'restic -r rclone:nas:restic init' in guide and '백업 프로그램' in guide, guide)
                page.keyboard.press('Escape')
                says('에 만든 비밀번호로')
                check('the folders are shown under names people know', page.locator('#sftpFolders b').all_inner_texts() == ['공유 폴더', '내 파일'], page.locator('#sftpFolders b').all_inner_texts())
                shot('issued')
                before = now['accounts'][0]['password']
                second = make('백업 프로그램')
                now = told(lambda now: now['accounts'][0]['password'] != before)
                check('a new password for a backup program does not keep what it deletes', second != first and not now['accounts'][0]['grant']['keep_deleted'], now)
                page.keyboard.press('Escape')
                says('바로 없어집니다')
                server(problem='port-in-use', listening=False)
                page.evaluate('shnasSftp.refresh()')
                says('2222번 포트')
                server()
                page.evaluate('shnasSftp.refresh()')
                page.click('#sftpActions button:has-text("연결 끊기")')
                page.click('.ui-confirm-dialog button.lime, .ui-confirm-dialog button.danger')
                says('비밀번호를 만들면')
                check('taken back, the account is gone', told(lambda now: not now['accounts'])['accounts'] == [])
                check('no errors in the page', not errors, errors)
                context.close()
            except Exception:
                print((Path(temp) / 'log').read_text()[-2000:], file=sys.stderr)
                raise
            finally:
                for process in started:
                    process.terminate()
                    process.wait(20)
                browser.close()
    raise SystemExit(f'failed: {failed}' if failed else 0)


if __name__ == '__main__':
    main()
