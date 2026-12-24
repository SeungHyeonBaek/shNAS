#!/usr/bin/env python3
"""Features in the App Center, in a real browser. The test plays the host's program: it reads what the
server asks for and writes what that program would report. scripts/components_test.py runs the program itself."""
import argparse, json, sqlite3, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

ANN, BOSS = 'a1b2c3d4-0000-4000-8000-000000000091', 'a1b2c3d4-0000-4000-8000-000000000092'


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    p.add_argument('--shots', type=Path)
    p.add_argument('--channel', help='use an installed browser, such as chrome')
    a = p.parse_args()
    binary, web, failed = a.binary.resolve(), a.web.resolve(), []

    def check(name, ok, detail=''):
        print('ok  ' if ok else 'FAIL', name, '' if ok else detail, flush=True)
        failed.extend([] if ok else [name])

    with tempfile.TemporaryDirectory(prefix='shnas-parts-') as temp, sync_playwright() as pw:
        root, port = Path(temp) / 'data', freeport()
        root.mkdir()
        with f.server(binary, root, web, port):
            pass
        for person in (ANN, BOSS):
            (root / 'homes' / person).mkdir(parents=True)
            (root / 'homes' / person / 'letter.docx').write_bytes(b'PK')
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
            for key, name, role in ((ANN, 'ann', 'user'), (BOSS, 'boss', 'admin')):
                db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,?,?,1073741824,'active',?,0,0)", (key, name, role, f.verifier(), int(time.time())))
        db.close()
        desk = root / '.updater'
        (desk / 'inbox').mkdir(parents=True)

        def report(**values):
            fresh = desk / 'new'
            fresh.write_text(json.dumps({'v': 1, 'changed': int(time.time()), **values}))
            fresh.replace(desk / 'components.json')
        # Addresses as compose.yaml gives them, whether the service is there or not.
        # An app that was connected and lost its service when it was left out.
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO app_installs(app_id,state,version,settings,granted,endpoint,health,health_checked,last_error,installed_by,installed,updated) SELECT id,'installed',version,'{}',capabilities,'shnas-clamav:3310','unknown',0,'',NULL,1,1 FROM app_catalog WHERE id='clamav'")
        db.close()
        settings = {'NAS_COMPONENTS': 'smb', 'NAS_SOURCE_BUILD': '1', 'NAS_DOCRENDER_URL': 'http://docrender:8090', 'NAS_DOCRENDER_SECRET': 'x' * 40, 'NAS_OFFICE_INTERNAL_URL': 'http://office',
                    'NAS_OFFICE_PUBLIC_URL': '/office-server', 'NAS_OFFICE_CALLBACK_BASE': 'http://shnas-web:8080', 'NAS_OFFICE_JWT_SECRET': 'y' * 40, 'NAS_PDF_ENGINE_URL': 'http://pdf-engine:8080'}
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        errors = []

        def signed_in(name, key):
            context = browser.new_context(viewport={'width': 1200, 'height': 900}, locale='ko-KR', service_workers='block', bypass_csp=True)
            context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{key}','1')")
            page = context.new_page()
            page.set_default_timeout(15000)
            page.on('pageerror', lambda error: errors.append(str(error)))
            page.goto(f'http://127.0.0.1:{port}/')
            page.fill('#loginForm [name=username]', name)
            page.fill('#loginForm [name=password]', f.PASSWORD)
            page.press('#loginForm [name=password]', 'Enter')
            page.wait_for_selector('#app:not(.hidden)')
            page.wait_for_function('()=>window.shnasComponents')
            return page

        def shot(page, name):
            for width in (1200, 390):
                page.set_viewport_size({'width': width, 'height': 900})
                page.wait_for_timeout(300)
                wide = page.evaluate('document.documentElement.scrollWidth-innerWidth')
                check(f'{name} fits {width}px', wide <= 0, wide)
                if a.shots:
                    page.screenshot(path=str(a.shots / f'parts-{name}-{width}.png'))
            page.set_viewport_size({'width': 1200, 'height': 900})

        with f.server(binary, root, web, port, settings):
            boss = signed_in('boss', BOSS)
            # A new NAS wants two-step sign-in from its administrator before anything else.
            with sqlite3.connect(root / '.shnas.db') as db:
                db.execute("UPDATE settings SET value='1' WHERE name='admin_mfa_required'")
            boss.evaluate("setPage('appcenter')")
            boss.wait_for_function("()=>!document.querySelector('#components').hidden")
            check('the page says that two-step sign-in comes first', boss.get_by_text('2단계 인증 설정하기').is_visible() and not boss.locator('#components .ac-card').count())
            with sqlite3.connect(root / '.shnas.db') as db:
                db.execute("UPDATE settings SET value='0' WHERE name='admin_mfa_required'")
            db.close()
            boss.evaluate("setPage('files')")
            boss.wait_for_function("()=>currentPage==='files'&&items.length")
            tools = "()=>availablePdfTools([{name:'a.pdf'}]).length"
            check('PDF tools that are not there are not in the menu', boss.evaluate(tools) == 0)
            part = lambda name: boss.locator(f'#components [data-part={name}]')
            boss.evaluate("setPage('appcenter')")
            boss.wait_for_selector('#components .ac-card')
            states = boss.evaluate("()=>Object.fromEntries([...document.querySelectorAll('#components [data-part]')].map(x=>[x.dataset.part,x.querySelector('.ac-state').textContent]))")
            check('every feature is there, and only the chosen one is installed', len(states) == 8 and [name for name, state in states.items() if state == '설치됨'] == ['smb'], states)
            check('what is not there is not offered', boss.evaluate('[capabilities.document_preview,capabilities.document_editing]') == [False, False])
            shot(boss, 'list')

            part('office').get_by_text('설치', exact=True).click()
            said = boss.inner_text('.ui-confirm-dialog')
            check('the question names what comes along and what it costs', all(word in said for word in ('백신', 'Office', '1.4GB', '5.8GB')), said)
            boss.click('[data-confirm-accept]')
            boss.wait_for_selector('#components .update-progress')
            sent = json.loads((desk / 'inbox/request.json').read_text())
            check('the request holds a name and nothing else', sent == {'action': 'component', 'name': 'office', 'installed': True}, sent)
            check('one thing at a time', part('pdf').locator('button').is_disabled())
            report(state='preparing', name='office', installed=True)
            (desk / 'inbox/request.json').unlink()
            boss.wait_for_function("()=>document.querySelector('#componentsStatus').textContent.includes('준비')")
            shot(boss, 'working')
            report(state='idle', name='office', installed=True, error={'code': 'rolled-back', 'detail': 'web is <b>restarting</b>'})
            boss.wait_for_selector('#components [role=alert]')
            check('a failure is explained, with the details below', '되돌렸습니다' in boss.inner_text('#components [role=alert]') and '<b>' in boss.text_content('#components pre'))
            check('and it can be tried again', part('office').get_by_text('설치', exact=True).is_enabled())

            boss.evaluate("setPage('admin')")
            boss.wait_for_function("()=>document.querySelector('#nfsActions button')")
            check('a page that needs a feature leads to it', '설치되지 않았습니다' in boss.text_content('#nfsStatus'), boss.text_content('#nfsStatus'))
            boss.evaluate("document.querySelector('#nfsActions button').click()")
            boss.wait_for_function("()=>document.activeElement?.dataset.part==='nfs'")
            boss.evaluate("setPage('files')")
            boss.wait_for_function("()=>currentPage==='files'&&items.some(x=>x.name==='letter.docx')")
            boss.evaluate("shareForm(items.find(x=>x.name==='letter.docx'))")
            boss.wait_for_selector('#shareScanner')
            boss.click('#shareScanner button')
            boss.wait_for_function("()=>document.activeElement?.dataset.part==='antivirus'")
            check('a share link says that it needs the scanner', True)
            boss.evaluate("setPage('admin')")
            boss.evaluate("loadApps()")
            boss.wait_for_selector('[data-app-offer=antivirus]', state='attached')
            check('the list of apps leads there too, without a code', 'component-left-out' not in boss.text_content('#appsList') and not boss.locator('[data-app-state=clamav]').count())

            ann = signed_in('ann', ANN)
            ann.evaluate("setPage('appcenter')")
            ann.wait_for_timeout(700)
            check('others see no installer', ann.is_hidden('#components'))
            ann.evaluate("setPage('files')")
            ann.wait_for_function("()=>items.some(x=>x.name==='letter.docx')")
            ann.evaluate("shareForm(items.find(x=>x.name==='letter.docx'))")
            ann.wait_for_selector('#shareScanner')
            check('and are told whom to ask', '관리자에게' in ann.inner_text('#shareScanner') and not ann.locator('#shareScanner button').count())

            # The connection drops while the server is replaced by one that has the feature.
            boss.evaluate("setPage('appcenter')")
            part('documents').get_by_text('설치', exact=True).click()
            boss.click('[data-confirm-accept]')
            boss.wait_for_selector('#components .update-progress')
            report(state='switching', name='documents', installed=True)
            (desk / 'inbox/request.json').unlink()
            boss.wait_for_function("()=>document.querySelector('#componentsStatus').textContent.includes('적용')")
        boss.wait_for_timeout(3000)
        check('the page waits while the server is away', boss.is_visible('#components .update-progress'))
        report(state='idle', name='documents', installed=True, error=None)
        with f.server(binary, root, web, port, {**settings, 'NAS_COMPONENTS': 'smb,documents'}):
            boss.wait_for_function("()=>document.querySelector('[data-part=documents] .ac-state').textContent==='설치됨'")
            boss.wait_for_function('()=>capabilities.document_preview')
            check('and shows the feature when it is back', True)
            with sqlite3.connect(f'file:{root}/.shnas.db?mode=ro', uri=True) as db:
                kept = db.execute("SELECT actor_id,detail FROM audit_log WHERE action='component.add.requested' ORDER BY id").fetchall()
            db.close()
            check('what was asked for is recorded, with who asked', kept == [(BOSS, 'office, antivirus'), (BOSS, 'documents')], kept)
        # An install from before there was a choice has everything.
        with f.server(binary, root, web, port, {**{key: value for key, value in settings.items() if key != 'NAS_COMPONENTS'}, 'NAS_SOURCE_BUILD': '0'}):
            boss.reload()
            boss.wait_for_selector('#components .ac-card')
            states = boss.evaluate("()=>Object.fromEntries([...document.querySelectorAll('#components [data-part]')].map(x=>[x.dataset.part,x.querySelector('.ac-state').textContent]))")
            check('an older install has everything it had, and nothing that came later', [name for name, state in states.items() if state != '설치됨'] == ['sftp'], states)
            check('with its PDF tools', boss.evaluate(tools) > 0)
            check('without an installer the page shows the command', boss.is_visible('#components .update-command'))
        check('no errors in the page', not errors, errors)
        browser.close()
    raise SystemExit(f'failed: {failed}' if failed else 0)


if __name__ == '__main__':
    main()
