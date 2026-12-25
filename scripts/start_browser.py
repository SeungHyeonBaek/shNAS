#!/usr/bin/env python3
"""How the page starts and moves, in a real browser: the first answers are asked for together, tools of
the administrator come after the files, and what opens also closes smoothly."""
import argparse, sqlite3, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

ADMIN = 'a1b2c3d4-0000-4000-8000-000000000034'
FRAMES = """(act)=>new Promise(done=>{const seen=[];act=new Function(act);act();const from=performance.now();
(function look(){const node=document.querySelector('#modal'),style=getComputedStyle(node);seen.push([style.display,+style.opacity]);performance.now()-from<450?requestAnimationFrame(look):done(seen)})()})"""


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    p.add_argument('--channel', help='use an installed browser, such as chrome')
    a = p.parse_args()
    binary, failed = a.binary.resolve(), []

    def check(name, ok, detail=''):
        print('ok  ' if ok else 'FAIL', name, '' if ok else detail, flush=True)
        failed.extend([] if ok else [name])

    with tempfile.TemporaryDirectory(prefix='shnas-start-') as temp, sync_playwright() as pw:
        root, port = Path(temp) / 'data', freeport()
        root.mkdir()
        with f.server(binary, root, a.web.resolve(), port):
            pass
        home = root / 'homes' / ADMIN
        for folder in ('one/inside', 'two'):
            (home / folder).mkdir(parents=True)
        for name in ('a.txt', 'b.txt'):
            (home / name).write_text(name)
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'root1','admin',?,1073741824,'active',?,0,0)", (ADMIN, f.verifier(), int(time.time())))
            db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
        db.close()
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        with f.server(binary, root, a.web.resolve(), port):
            context = browser.new_context(viewport={'width': 1200, 'height': 900}, locale='ko-KR', service_workers='block', bypass_csp=True)
            context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{ADMIN}','1')")
            page, errors, asked = context.new_page(), [], []
            page.set_default_timeout(20000)
            page.on('pageerror', lambda error: errors.append(str(error)))
            page.on('request', lambda request: asked.append(request.url.split('/', 3)[3].split('?')[0]))
            tools = ('assets/storage-native.js', 'assets/app-center-r217.js', 'assets/connect-kit-r264.js', 'assets/setup-checklist-r232.js')
            rows = "()=>document.querySelectorAll('#fileList .file-row').length===4"
            page.goto(f'http://127.0.0.1:{port}/')
            page.wait_for_selector('#loginForm [name=username]')
            page.wait_for_load_state('networkidle')
            check('signing in needs no tools and asks for no files', not set(tools) & set(asked) and 'api/v2/files/list' not in asked, asked)
            page.fill('#loginForm [name=username]', 'root1')
            page.fill('#loginForm [name=password]', f.PASSWORD)
            page.press('#loginForm [name=password]', 'Enter')
            page.wait_for_function(rows)
            page.wait_for_function("()=>window.shnasOpenSetupChecklist&&window.ShNASAppCenter")
            check('the tools come by themselves afterwards', True)

            # Every answer takes a while here, so what waits for another one is seen.
            waiting, most, order = set(), 0, []

            def later(route):
                nonlocal most
                name = route.request.url.split('/', 3)[3].split('?')[0]
                waiting.add(name)
                order.append((name, sorted(waiting)))
                route.continue_()
            asked.clear()
            context.route('**/api/v2/**', later)
            page.on('requestfinished', lambda request: waiting.discard(request.url.split('/', 3)[3].split('?')[0]))
            page.reload()
            page.wait_for_function(rows)
            first = [name for name, _ in order][:4]
            check('account, folders and files are asked for first', set(first) == {'api/v2/me', 'api/v2/folders', 'api/v2/files/list', 'api/v2/vault'}, first)
            check('and once', all([name for name, _ in order].count(name) == 1 for name in ('api/v2/files/list', 'api/v2/folders')), order)
            check('who is signed in is not asked how to sign in', not {'api/v2/oidc/config', 'api/v2/ldap/config', 'api/v2/security/policy'} & set(asked), asked)
            early = [name for name in asked if name.startswith('assets/')]
            check('files are shown before the tools are fetched', asked.index('api/v2/files/list') < min([asked.index(tool) for tool in tools if tool in asked] or [999]), early)
            context.unroute('**/api/v2/**')

            page.locator('.file-row[data-path=one] .file-name').click()
            page.wait_for_function("()=>document.querySelectorAll('#fileList .file-row').length===1")
            page.reload()
            page.wait_for_function("()=>document.querySelector('#fileList .file-row')?.dataset.path==='one/inside'")
            check('the same folder is open after loading again', True)
            page.goto(f'http://127.0.0.1:{port}/')
            page.wait_for_function(rows)
            check('and another address shows its own files', page.evaluate('path') == '')
            count = page.inner_text('#count')
            page.evaluate("applyLocale()")
            check('the number of files stays', count == page.inner_text('#count') == '4개 항목', (count, page.inner_text('#count')))

            opened = page.evaluate(FRAMES, "modal('<h2 id=modalTitle>x</h2><p>y</p>')")
            closed = page.evaluate(FRAMES, "document.querySelector('#modal').close()")
            check('a dialog comes in steps', opened[-1] == ['flex', 1] and any(0 < opacity < 1 for _, opacity in opened), opened)
            # Only where a browser can keep it on top until it is gone.
            check('and leaves in steps', not page.evaluate("CSS.supports('overlay','auto')") or closed[-1][0] == 'none' and any(display != 'none' and 0 < opacity < 1 for display, opacity in closed), closed)
            menu = "()=>document.querySelector('.file-row[data-path=\"a.txt\"] .more').click()"
            page.evaluate(menu)
            page.wait_for_selector('#rowMenu')
            names = page.evaluate("""()=>{const item=document.querySelector('#rowMenu button[id]'),name=item.id;closeRowMenu();
              const old=[...document.querySelectorAll('.row-menu')];
              return [old.length,old.every(x=>x.inert&&!x.id&&!x.querySelector('[id]')),!!document.querySelector('#rowMenu'),item.id===name&&!item.isConnected]}""")
            check('a menu is gone at once and only a picture of it fades', names == [1, True, False, True], names)
            page.wait_for_function("()=>!document.querySelector('.row-menu')")
            check('and is gone soon after', True)

            still = browser.new_context(locale='ko-KR', reduced_motion='reduce', service_workers='block', bypass_csp=True, storage_state=context.storage_state())
            quiet = still.new_page()
            quiet.goto(f'http://127.0.0.1:{port}/')
            quiet.wait_for_function(rows)
            gone = quiet.evaluate("()=>{document.querySelector('.file-row .more').click();const was=!!document.querySelector('#rowMenu');closeRowMenu();return [was,!!document.querySelector('.row-menu')]}")
            check('nothing moves for who does not want it', gone == [True, False], gone)
            still.close()

            # A phone that changes networks loses one of the tools; opening the settings gets it back.
            lost = []

            def lose(route):
                lost.append(1)
                route.abort() if len(lost) == 1 else route.continue_()
            context.route('**/assets/connect-kit-*', lose)
            page.reload()
            page.wait_for_function("()=>window.ShNASAppCenter")
            page.evaluate("setPage('settings')")
            page.wait_for_function("()=>window.shnasNetworkDrive&&window.shnasInternetDrive&&document.querySelector('#networkDrive button')&&document.querySelector('#internetDrive button')")
            check('a tool that got lost is fetched again, with what builds on it', len(lost) == 2, lost)
            tabs = page.evaluate("()=>{const node=document.querySelector('#settingsPage');node.dataset.settling='1';const seen=[...node.children].map(x=>[x.className,getComputedStyle(x).transitionProperty,x.matches('.ui-settings-browser')]);const still=getComputedStyle(node.querySelector('.ui-settings-browser')).opacity;delete node.dataset.settling;return [seen.filter(x=>x[2]).length,still]}")
            check('the tabs stay while a page is filled', tabs == [1, '1'], tabs)

            def slow(route):
                time.sleep(.8)
                route.continue_()
            context.route('**/assets/photo-library-*', slow)
            page.goto(f'http://127.0.0.1:{port}/?page=photos')
            page.wait_for_function("()=>window.ShNASPhotoLibrary?.active()")
            check('photos open by their address, however late their script comes', page.is_hidden('#loginForm'))
            context.route('**/assets/backup-locations-*', slow)
            page.goto(f'http://127.0.0.1:{port}/?page=admin')
            page.evaluate("document.querySelector('#manageBackupLocations').click()")
            page.wait_for_selector('#backupLocationsDialog[open]')
            check('a button waits for its tool', True)
            page.evaluate("document.querySelector('#backupLocationsDialog').close()")
            check('its content stays until it is gone', page.evaluate("document.querySelector('#backupLocationsDialog .backup-locations-body').children.length") > 0)
            page.wait_for_function("()=>!document.querySelector('#backupLocationsDialog .backup-locations-body').children.length")

            check('the last folder is remembered', page.evaluate("localStorage.getItem('shnas.start')") is not None)
            page.evaluate("privacyMode=true;applyPrivacyShell()")
            check('but not in privacy mode', page.evaluate("localStorage.getItem('shnas.start')") is None)
            page.evaluate("privacyMode=false;applyPrivacyShell()")

            page.evaluate('signOut()')
            page.wait_for_selector('#loginForm [name=username]')
            check('signing out forgets what was open', page.evaluate("localStorage.getItem('shnas.start')") is None)
            check('no errors in the page', not errors, errors)
            context.close()
        browser.close()
    raise SystemExit(f'failed: {failed}' if failed else 0)


if __name__ == '__main__':
    main()
