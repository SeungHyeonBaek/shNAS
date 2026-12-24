#!/usr/bin/env python3
"""An administrator shows a folder on the television and hides it again. In a real browser, with the
worker that writes the settings and the media server that reads them."""
import argparse, json, os, shutil, socket, sqlite3, subprocess, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from page_contrast import faint_text
from r205_recovery_http import freeport

ADMIN = 'a1b2c3d4-0000-4000-8000-000000000032'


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

    with tempfile.TemporaryDirectory(prefix='shnas-tv-ui-') as temp, sync_playwright() as pw:
        web, root, control, port, tv_port = Path(temp) / 'web', Path(temp) / 'data', Path(temp) / 'control', freeport(), freeport()
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        root.mkdir()
        control.mkdir()
        extra = {'NAS_DLNA_CONTROL': str(control), 'NAS_NFS_CONTROL': str(control), 'NAS_SMB_CONTROL': str(control)}
        with f.server(a.binary.resolve(), root, web, port, extra):
            pass
        for folder in ('shared', 'teams/t1'):
            (root / folder).mkdir(exist_ok=True, parents=True)
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'root1','admin',?,1073741824,'active',?,0,0)", (ADMIN, f.verifier(), int(time.time())))
            db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
            db.execute("INSERT INTO team_folders(id,name,storage,created) VALUES('t1','영화 <b>','t1',1)")
        db.close()
        env = {k: v for k, v in os.environ.items() if not k.startswith(('NAS_', 'COMPOSE_'))} | extra
        worker = env | {'NAS_ROOT': str(root), 'NAS_DB': str(root / '.shnas.db'), 'NAS_STATIC': str(web), 'NAS_SECRET': f.SECRET, 'NAS_TOTAL_QUOTA_BYTES': '0', 'NAS_WORKER_MODE': '1', 'NAS_WORKER_ID': 'test'}
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        started = []
        with f.server(a.binary.resolve(), root, web, port, extra), open(Path(temp) / 'log', 'wb') as log:
            try:
                started.append(subprocess.Popen([binary, 'notification-worker'], env=worker, stdout=log, stderr=log))
                started.append(subprocess.Popen([binary, 'dlna-server'], env=env | {'NAS_DLNA_DATA': str(root), 'NAS_DLNA_PORT': str(tv_port)}, stdout=log, stderr=log))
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
                            page.locator('#tvHeading').scroll_into_view_if_needed()
                            page.screenshot(path=str(a.shots / f'tv-{name}-{width}.png'))
                        page.set_viewport_size({'width': 1200, 'height': 900})

                def says(*texts):
                    page.wait_for_function('texts=>texts.some(text=>document.querySelector("#tvStatus").textContent.includes(text))', arg=list(texts), timeout=40000)

                def answers():
                    with socket.socket() as probe:
                        probe.settimeout(2)
                        return probe.connect_ex(('127.0.0.1', tv_port)) == 0

                def folder(name):
                    return page.locator('#tvList article', has_text=name)

                page.evaluate("setPage('admin')")
                page.click('.ui-section-nav [data-category=people]')
                says('꺼져 있습니다')
                check('nothing is open before a folder is chosen', not answers() and not page.query_selector('#tvActions button'))
                shot('off')
                folder('영화 <b>').get_by_role('button').click()
                asked = page.wait_for_selector('.ui-confirm-dialog[open], .ui-confirm-dialog')
                check('it says who will see the folder', '누구나' in asked.inner_text(), asked.inner_text())
                shot('ask')
                page.click('.ui-confirm-dialog button.lime, .ui-confirm-dialog button.danger')
                page.fill('#stepUpForm [name=current_password]', f.PASSWORD)
                page.click('#stepUpForm [type=submit]')
                # A machine without an address in a home network, such as a CI runner, is told so.
                says('켜져 있습니다', '찾지 못했습니다')
                check('the question for the password is gone', not page.query_selector('#modal[open]'))
                check('the server answers', answers())
                told = json.loads((control / 'dlna.json').read_text())
                check('and knows only the chosen folder', [folder['path'] for folder in told['folders']] == ['teams/t1'], told)
                check('the page shows which', '보이지 않음' in folder('공유 파일').inner_text() and '읽기 전용' in folder('영화 <b>').inner_text())
                check('every text can be read', not faint_text(page), faint_text(page))
                shot('on')
                page.click('#tvActions button:has-text("끄기")')
                says('꺼져 있습니다')
                until = time.monotonic() + 20
                while answers() and time.monotonic() < until:
                    time.sleep(.3)
                check('turned off, nobody is answered', not answers())
                check('while off it does not say that a folder is on the TV', '켜면' in folder('영화 <b>').inner_text())
                page.click('#tvActions button:has-text("켜기")')
                page.fill('#stepUpForm [name=current_password]', f.PASSWORD)
                page.click('#stepUpForm [type=submit]')
                says('켜져 있습니다', '찾지 못했습니다')
                check('turned on again with the same folder', answers())
                folder('영화 <b>').get_by_role('button').click()
                says('TV에 보이는 폴더가 없습니다')
                until = time.monotonic() + 20
                while answers() and time.monotonic() < until:
                    time.sleep(.3)
                check('after the last folder nobody is answered', not answers())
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
