#!/usr/bin/env python3
"""The settings and admin pages show one topic at a time, their search and links find every section,
and the result of deleting a file can be seen and undone. In a real browser against a real server."""
import argparse, json, shutil, sqlite3, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import expect, sync_playwright
import r203_http_regression as f
from page_contrast import faint_text
from r205_recovery_http import freeport

ADMIN = 'a1b2c3d4-0000-4000-8000-000000000002'
SEEN = "[...document.querySelectorAll('%s h3')].filter(n=>n.offsetParent&&n.closest('.admin-section,.setting-card')).map(n=>n.id||n.dataset.i18n)"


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

    with tempfile.TemporaryDirectory(prefix='shnas-pages-') as temp, sync_playwright() as pw:
        web = Path(temp) / 'web'
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        for width, height, language in ((1280, 900, 'ko-KR'), (390, 844, 'en-US')):
            root, port, label = Path(temp) / f'data{width}', freeport(), f'{width}px'
            root.mkdir()
            with f.server(binary, root, web, port):
                pass
            with sqlite3.connect(root / '.shnas.db') as db:
                db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'root1','admin',?,1073741824,'active',?,0,0)", (ADMIN, f.verifier(), int(time.time())))
                db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
            db.close()
            home = root / 'homes' / ADMIN
            home.mkdir(parents=True, exist_ok=True)
            (home / 'note.txt').write_text('hello')
            about = home.stat()
            with sqlite3.connect(root / '.shnas.db') as db:  # what the catalog worker measures
                db.execute("INSERT INTO quota_shadow(namespace,kind,used_bytes,state,checked_at,observed_seq,root_device,root_inode) VALUES(?,'scope-v1',900000000,'fresh',?,0,?,?)", (f'home:{ADMIN}', int(time.time()), about.st_dev, about.st_ino))
            db.close()
            (root / '.storage-health').mkdir(exist_ok=True)
            (root / '.storage-health/device-inventory.json').write_text(json.dumps({  # what the pool agent of the host reports
                'v': 1, 'observed': int(time.time()), 'tools': {'encryption': True, 'healing': True}, 'arrays': {'': {'problem': 'replace'}},  # '': the pool ordered below has no device yet
               
                'devices': [{'name': f'/dev/sd{x}', 'size_bytes': 4 << 40, 'in_use': False, 'system': False, 'filesystem': 'ext4' if x == 'c' else ''} for x in 'bc']}))
            with f.server(binary, root, web, port):
                context, errors = browser.new_context(viewport={'width': width, 'height': height}, locale=language, service_workers='block'), []
                context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{ADMIN}','1')")
                page = context.new_page()
                page.set_default_timeout(12000)
                page.on('pageerror', lambda error: errors.append(str(error)))
                texts = []
                page.on('request', lambda request: texts.append(request.url.split('/strings-')[1][:2]) if '/strings-' in request.url else None)
                shot = lambda name: a.shots and page.screenshot(path=str(a.shots / f'{width}-{name}.png'))
                try:
                    # A connection that breaks while the page loads: it loads again by itself, once.
                    # Counted by page: some browsers ask twice for a file before they give up.
                    lost, address = [2], f'http://127.0.0.1:{port}/'
                    broken = lambda route: route.abort('connectionreset') if lost[0] >= 0 else route.continue_()
                    context.on('request', lambda request: lost.__setitem__(0, lost[0] - 1) if request.resource_type == 'document' and request.is_navigation_request() else None)
                    context.route('**/assets/app-ui-r217.js*', broken)
                    page.goto(address)
                    page.locator('.splash-retry button').wait_for()
                    shot('not-loaded')
                    page.click('.splash-retry button')
                    # Before the styles arrive the hidden form counts as visible, so the page itself has to open it.
                    page.wait_for_selector('#login:not(.hidden) [name=username]')
                    check(f'{label}: a page that loaded in part can be loaded again', page.locator('#splash:not(.hidden)').count() == 0)
                    page.evaluate('sessionStorage.clear()')
                    lost[0] = 1
                    page.goto(address)
                    page.wait_for_selector('#login:not(.hidden) [name=username]')
                    check(f'{label}: the first time it does so by itself', lost[0] == -1, lost)
                    context.unroute('**/assets/app-ui-r217.js*')
                    errors.clear()
                    page.fill('#loginForm [name=username]', 'root1')
                    page.fill('#loginForm [name=password]', f.PASSWORD)
                    page.click('#loginForm button[type=submit]')
                    page.wait_for_selector('#app:not(.hidden)')

                    page.wait_for_selector('#fileList .file-row')
                    page.evaluate("void loadUIFeature('actions').then(()=>ShNASFileActions.deleteFiles(items.filter(x=>x.name==='note.txt')))")
                    page.click('[data-confirm-accept]')
                    undo = page.locator('[data-undo-trash]')
                    undo.wait_for()
                    time.sleep(.4)
                    box = undo.bounding_box()
                    check(f'{label}: the button to undo a deletion is on the screen', 0 <= box['y'] and box['y'] + box['height'] <= height and box['x'] + box['width'] <= width, box)
                    shot('undo')
                    undo.click()
                    page.wait_for_selector('#fileList .file-row')
                    check(f'{label}: undoing brings the file back', (home / 'note.txt').read_text() == 'hello')

                    def readable(name):
                        for theme in ('light', 'dark'):
                            page.evaluate("theme=>setTheme(theme)", theme)
                            page.wait_for_timeout(400)  # colours fade over
                            faint = faint_text(page)
                            check(f'{label}: all text of {name} can be read, {theme}', not faint, faint)
                        page.evaluate("setTheme('light')")

                    readable('the file list')
                    # What is on the screen in every frame until it is complete: never the sections of another tab.
                    page.evaluate('''()=>{window.other=new Set();const end=performance.now()+2000;(function look(){
                      for(const x of %s)if(!['advisorHeading','monitorHeading','updateHeading'].includes(x))other.add(x);
                      if(performance.now()<end)requestAnimationFrame(look)})()}''' % (SEEN % '#adminPage'))
                    page.evaluate("setPage('admin')")
                    page.wait_for_selector('#adminPage .ui-section-nav [data-category=people]')
                    page.wait_for_load_state('networkidle')
                    page.wait_for_selector('#monitorHeading')
                    page.wait_for_timeout(300)
                    check(f'{label}: nothing of another tab flashes by', not page.evaluate('[...other]'), page.evaluate('[...other]'))
                    seen = page.evaluate(SEEN % '#adminPage')
                    check(f'{label}: the admin page opens with an overview', set(seen) <= {'advisorHeading', 'monitorHeading', 'updateHeading'} and 'monitorHeading' in seen, seen)
                    shot('admin-overview')
                    if language == 'en-US':
                        korean = page.evaluate("[...document.querySelectorAll('#adminPage *')].filter(n=>!n.children.length&&/[가-힣]/.test(n.textContent)).map(n=>n.textContent.trim())")
                        check(f'{label}: the English admin page has no Korean text', not korean, korean)
                    every, found = set(), {}
                    for tab in page.eval_on_selector_all('#adminPage .ui-section-nav [data-category]', 'n=>n.map(x=>x.dataset.category)'):
                        page.click(f'#adminPage .ui-section-nav [data-category={tab}]')
                        found[tab] = page.evaluate(SEEN % '#adminPage')
                        every |= set(found[tab]) if tab != 'all' else set()
                        shot(f'admin-{tab}')
                    readable('the admin page')
                    page.click('#adminPage .ui-section-nav [data-category=storage]')
                    page.click('#createPool')
                    page.fill('#poolForm [name=name]', 'tank')
                    for box in page.locator('#poolForm [name=device]').all():
                        box.check()
                    page.check('#poolForm [name=encrypted]')
                    expect(page.locator('#poolEncryptKit')).to_be_visible()
                    readable('the dialog for a new pool')
                    shot('pool')
                    page.click('#poolForm [type=submit]')
                    page.wait_for_selector('#poolList article, #poolList .pool-chip, #poolList b')
                    with sqlite3.connect(root / '.shnas.db') as db:
                        order = db.execute("SELECT encrypted,payload,engine,level,p.filesystem FROM storage_pools p JOIN storage_pool_intents i ON i.pool_id=p.id").fetchall()
                    db.close()
                    check(f'{label}: an encrypted pool is ordered from the page', len(order) == 1 and order[0][0] == 1 and json.loads(order[0][1])['encrypted'] is True and order[0][2:] == ('btrfs', 'raid1', 'btrfs'), order)
                    shown = page.inner_text('#poolList')
                    check(f'{label}: the list says that it is encrypted', ('암호화됨' if language == 'ko-KR' else 'Encrypted') in shown and ('자가 복구' if language == 'ko-KR' else 'Self-healing') in shown, shown)
                    check(f'{label}: a disk that could not be replaced is reported', 'journalctl -u shnas-pool-replace-tank' in shown and ('바꾸지 못했습니다' if language == 'ko-KR' else 'could not take the place') in shown, shown)
                    check(f'{label}: people come first under their tab', found['people'][:1] == ['admin.users'], found)
                    page.click('#adminPage .ui-section-nav [data-category=people]')
                    users = page.inner_text('#users')
                    check(f'{label}: the list of people shows names and used space, not codes', 'root1' in users and ('중 858' in users or '858.3 MB of' in users) and ADMIN not in users and 'password_change' not in users, users)
                    squeezed = page.eval_on_selector_all('#users b', 'n=>n.filter(x=>x.getClientRects().length!==1&&x.offsetHeight>30).map(x=>x.textContent)')
                    check(f'{label}: names of people stay on one line', page.locator('#users b').count() == 2 and not squeezed, squeezed)
                    check(f'{label}: the tabs together hold every section', every == set(found['all']) and 'advanced' not in found, (set(found['all']) ^ every, found.get('advanced')))
                    page.click('#adminPage .ui-section-nav [data-category=people]')
                    page.fill('#adminPage .ui-settings-query', '디스크' if language == 'ko-KR' else 'Disks')
                    check(f'{label}: the search finds a section of another tab and hides the rest', 'diskHeading' in page.evaluate(SEEN % '#adminPage') and 'admin.users' not in page.evaluate(SEEN % '#adminPage'), page.evaluate(SEEN % '#adminPage'))
                    page.evaluate("shnasGoToSection('#backupHeading')")
                    expect(page.locator('#backupHeading')).to_be_in_viewport()
                    check(f'{label}: a link to a section opens its tab', page.get_attribute('#adminPage [data-category=backup]', 'aria-current') == 'true')

                    page.click('#adminPage .ui-section-nav [data-category=security]')
                    page.wait_for_selector('#auditList article')
                    log = page.inner_text('#auditList')
                    check(f'{label}: the log names people, not codes', 'root1' in log and ADMIN not in log, log[:300])
                    with sqlite3.connect(root / '.shnas.db') as db:
                        db.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(NULL,'signup.requested','stranger','{}',?)", (int(time.time()),))
                    db.close()
                    page.evaluate('loadAudit()')
                    page.wait_for_function("document.querySelector('#auditList article').textContent.includes('stranger')")
                    check(f'{label}: nobody is named for a request without an account', page.locator('#auditList article small').first.inner_text().count(' · ') == 1, page.locator('#auditList article').first.inner_text())
                    page.click('#adminPage .ui-section-nav [data-category=storage]')
                    disks = page.inner_text('#diskStatus')
                    check(f'{label}: every reason about a disk is in words', 'smart.' not in disks and ' · ' in disks, disks)
                    page.click('#adminPage .ui-section-nav [data-category=apps]')
                    # A switch that is seen, named, and changes what the server does.
                    toggle = page.get_by_role('switch', name='파일 업로드' if language == 'ko-KR' else 'File upload')
                    before = toggle.get_attribute('aria-checked')
                    toggle.click()
                    page.wait_for_function("was=>document.querySelector('[data-feature=resumable_upload]').getAttribute('aria-checked')!==was", arg=before)
                    page.locator('[data-feature=resumable_upload]').click()
                    page.wait_for_function("was=>document.querySelector('[data-feature=resumable_upload]').getAttribute('aria-checked')===was", arg=before)
                    page.wait_for_load_state('networkidle')
                    held = page.evaluate("[document.activeElement?.dataset?.feature||'',document.activeElement?.getAttribute('aria-checked')]")
                    check(f'{label}: a feature is turned off and on with its switch, which keeps the keyboard', held == ['resumable_upload', before], held)
                    shape = page.evaluate("[...new Set([...document.querySelectorAll('#featureList .switch')].map(x=>x.offsetWidth+'x'+x.offsetHeight))]")
                    check(f'{label}: every switch has the same shape', shape == ['46x28'], shape)
                    about = page.text_content('#appsList')
                    check(f'{label}: apps are described in the language of the page', ('여럿이 함께' in about) if language == 'ko-KR' else ('documents together' in about), about[:300])
                    page.evaluate("setPage('settings')")
                    page.wait_for_selector('#settingsPage .ui-section-nav [data-category=connect]')
                    tabs = {}
                    for tab in page.eval_on_selector_all('#settingsPage .ui-section-nav [data-category]', 'n=>n.map(x=>x.dataset.category)'):
                        page.click(f'#settingsPage .ui-section-nav [data-category={tab}]')
                        tabs[tab] = page.evaluate(SEEN % '#settingsPage')
                        shot(f'settings-{tab}')
                    readable('the settings')
                    if language == 'en-US':
                        korean = page.evaluate("[...document.querySelectorAll('#settingsPage *')].filter(n=>!n.children.length&&/[가-힣]/.test(n.textContent)).map(n=>n.textContent.trim())")
                        check(f'{label}: the English settings have no Korean text but the name of the language', set(korean) <= {'한국어'}, korean)
                    check(f'{label}: no settings tab is empty', all(tabs.values()), tabs)
                    own, other = ('ko', 'en') if language == 'ko-KR' else ('en', 'ko')
                    check(f'{label}: only the texts of the own language were loaded', set(texts) == {own}, texts)
                    title = {'ko': '설정', 'en': 'Settings'}
                    for name in (other, own):
                        page.click('#settingsPage .ui-section-nav [data-category=general]')
                        page.click(f'#localeChoice [data-value={name}]')
                        page.wait_for_function("name=>document.documentElement.lang===name", arg=name)
                        check(f'{label}: the page speaks {name} once it is chosen', page.text_content('#title') == title[name] and page.locator(f'#localeChoice [data-value={name}]').get_attribute('aria-checked') == 'true', page.text_content('#title'))
                    check(f'{label}: network and internet drive are under "Connect devices"', {'networkDriveHeading', 'internetDriveHeading'} <= set(tabs['connect']), tabs['connect'])
                    page.click('#settingsPage .ui-section-nav [data-category=general]')
                    page.evaluate("shnasGoToSection('#securityHeading')")
                    expect(page.locator('#securityHeading')).to_be_in_viewport()
                    check(f'{label}: a link into the settings opens its tab too', page.get_attribute('#settingsPage [data-category=security]', 'aria-current') == 'true')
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
