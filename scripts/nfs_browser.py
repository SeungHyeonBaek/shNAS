#!/usr/bin/env python3
"""An administrator turns NFS on, names a computer for a folder and stops sharing it again. In a real
browser, with the worker that writes the settings and the NFS server that reads them."""
import argparse, json, os, shutil, socket, sqlite3, subprocess, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from page_contrast import faint_text
from r205_recovery_http import freeport

ADMIN = 'a1b2c3d4-0000-4000-8000-000000000031'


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

    with tempfile.TemporaryDirectory(prefix='shnas-nfs-ui-') as temp, sync_playwright() as pw:
        web, root, control, port, nfs_port = Path(temp) / 'web', Path(temp) / 'data', Path(temp) / 'control', freeport(), freeport()
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        root.mkdir()
        control.mkdir()
        extra = {'NAS_NFS_CONTROL': str(control), 'NAS_SMB_CONTROL': str(control)}
        with f.server(a.binary.resolve(), root, web, port, extra):
            pass
        for folder in ('shared', 'teams'):
            (root / folder).mkdir(exist_ok=True)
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
                started.append(subprocess.Popen([binary, 'nfs-server'], env=env | {'NAS_NFS_DATA': str(root), 'NAS_NFS_PORT': str(nfs_port)}, stdout=log, stderr=log))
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
                            page.screenshot(path=str(a.shots / f'nfs-{name}-{width}.png'))
                        page.set_viewport_size({'width': 1200, 'height': 900})

                def says(text):
                    page.wait_for_function('text=>document.querySelector("#nfsStatus").textContent.includes(text)', arg=text)

                def answers():
                    with socket.socket() as probe:
                        probe.settimeout(2)
                        return probe.connect_ex(('127.0.0.1', nfs_port)) == 0

                page.evaluate("setPage('admin')")
                page.click('.ui-section-nav [data-category=people]')
                says('꺼져 있습니다')
                check('nothing is open before it is turned on', not answers() and not page.query_selector('#nfsList article'))
                page.click('#nfsActions button')
                says('공유한 폴더가 없습니다')
                check('turned on without a folder it still listens to nobody', not answers())
                page.click('#nfsList button')
                page.fill('#nfsForm textarea', '8.8.8.8')
                shot('form')
                page.click('#nfsForm [type=submit]')
                page.fill('#stepUpForm [name=current_password]', f.PASSWORD)
                page.click('#stepUpForm [type=submit]')
                page.wait_for_selector('#nfsForm .error:not(:empty)')
                check('an address of the internet is refused, and what was typed stays', page.input_value('#nfsForm textarea') == '8.8.8.8' and '192.168' in page.inner_text('#nfsForm .error'), page.inner_text('#nfsForm'))
                page.fill('#nfsForm textarea', '192.168.0.10\n192.168.0.7/24')
                page.uncheck('#nfsForm [name=write]')
                page.click('#nfsForm [type=submit]')
                page.fill('#stepUpForm [name=current_password]', f.PASSWORD)
                page.click('#stepUpForm [type=submit]')
                page.wait_for_function('()=>document.querySelector("#nfsList small")?.textContent.includes("읽기 전용")&&!document.querySelector("#modal").open')
                detail = page.inner_text('#nfsList small')
                check('the folder is shared with these computers', '192.168.0.10' in detail and '192.168.0.0/24' in detail, detail)
                page.wait_for_function('()=>/켜져 있습니다|찾지 못했습니다/.test(document.querySelector("#nfsStatus").textContent)', timeout=30000)
                check('the server answers', answers())
                told = json.loads((control / 'nfs.json').read_text())
                check('and knows only what it needs', [set(told), told['exports'][0]['path'], told['exports'][0]['write']] == [{'v', 'network', 'exports'}, 'shared', False], told)
                check('every text can be read', not faint_text(page), faint_text(page))
                shot('shared')
                # A machine without an address in a home network, such as a CI runner, offers no instructions.
                page.evaluate("""()=>{const real=window.fetch;window.fetch=async(...args)=>{const reply=await real(...args);if(!String(args[0]?.url||args[0]).includes('/admin/nfs'))return reply;const body=await reply.json();(body.data??body).addresses=['192.168.0.5'];return new Response(JSON.stringify(body),{status:reply.status,headers:reply.headers});};return ShNASNfs.load();}""")
                page.click('#nfsList button:has-text("연결 방법")')
                page.click('.drive-systems button:has-text("Linux")')
                shown = page.inner_text('#modalBody')
                check('the command to connect can be copied', "'192.168.0.5:/shared' /mnt/nas" in shown and '/etc/fstab' in shown, shown)
                shot('how')
                page.keyboard.press('Escape')
                page.click('#nfsList button:has-text("설정")')
                page.click('#nfsForm button:has-text("공유 끝내기")')
                page.click('.ui-confirm-dialog button.danger, .ui-confirm-dialog button.lime')
                says('공유한 폴더가 없습니다')
                until = time.monotonic() + 20
                while answers() and time.monotonic() < until:
                    time.sleep(.5)
                check('after the last folder nobody is answered', not answers())
                check('no errors in the page', not errors, errors)
                context.close()
            except Exception:
                print((Path(temp) / 'log').read_text()[-2000:], file=sys.stderr)
                if a.shots:
                    page.screenshot(path=str(a.shots / 'nfs-failed.png'))
                raise
            finally:
                for process in started:
                    process.kill()
                    process.wait()
        browser.close()
    sys.exit(f'{len(failed)} failed' if failed else 0)


if __name__ == '__main__':
    main()
