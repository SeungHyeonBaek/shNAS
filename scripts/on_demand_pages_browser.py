#!/usr/bin/env python3
"""Pages whose code arrives only when they are opened, in a real browser against a real server:
events and contacts can be made, changed, found and deleted, every storage pool dialog opens, and the
settings, the password question before a delicate step and the PDF tools work once their files are there."""
import argparse, base64, json, shutil, sqlite3, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import expect, sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

USER = 'a1b2c3d4-0000-4000-8000-000000000001'

ADMIN = 'a1b2c3d4-0000-4000-8000-000000000002'
GB = 1_000_000_000
# What the server answers on a machine with one mirror and two free disks.
POOLS = {'v': 1, 'agent': {'stale': False}, 'intents': [],
         'devices': [{'name': name, 'size_bytes': size * GB, 'eligible': free, 'in_use': not free, 'system': False} for name, size, free in (('sdb', 4000, False), ('sdc', 4000, False), ('sdd', 4000, True), ('sde', 3000, True))],
         'pools': [{'id': 'pool-1', 'name': 'tank', 'level': 'raid1', 'device': '/dev/md/tank', 'state': 'active', 'health': 'healthy', 'usable_bytes': 4000 * GB, 'raw_bytes': 8000 * GB, 'fault_tolerance': 1,
                    'mount_point': None, 'attach_state': 'detached', 'members': [{'device': 'sdb', 'role': 'active'}, {'device': 'sdc', 'role': 'active'}]}]}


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

    with tempfile.TemporaryDirectory(prefix='shnas-pim-') as temp, sync_playwright() as pw:
        web = Path(temp) / 'web'
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        for width, height, language in ((1280, 900, 'ko-KR'), (390, 844, 'en-US')):
            root, port, label = Path(temp) / f'data{width}', freeport(), f'{width}px'
            root.mkdir()
            with f.server(a.binary.resolve(), root, web, port):
                pass
            with sqlite3.connect(root / '.shnas.db') as db:
                db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,1073741824,'active',?,0,0)", (USER, f.verifier(), int(time.time())))
                db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'root1','admin',?,1073741824,'active',?,0,0)", (ADMIN, f.verifier(), int(time.time())))
                db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
            db.close()
            home = root / 'homes' / USER
            home.mkdir(parents=True, exist_ok=True)
            (home / 'paper.pdf').write_bytes(b'%PDF-1.4\n%%EOF\n')
            second_factor = {'NAS_TOTP_KEYRING': json.dumps({'1': base64.b64encode(bytes([7]) * 32).decode()}), 'NAS_TOTP_ACTIVE_KEY_VERSION': '1'}
            with f.server(a.binary.resolve(), root, web, port, second_factor):
                errors, scripts = [], []

                def signed_in(name, query='', prepare=lambda context: None):
                    context = browser.new_context(viewport={'width': width, 'height': height}, locale=language, service_workers='block')
                    prepare(context)
                    page = context.new_page()
                    page.set_default_timeout(12000)
                    page.on('pageerror', lambda error: errors.append(str(error)))
                    page.on('request', lambda request: scripts.append(request.url.split('/assets/')[1].split('-r')[0]) if '/assets/pim-' in request.url or '/assets/storage-pools-' in request.url else None)
                    page.goto(f'http://127.0.0.1:{port}/{query}')
                    page.fill('#loginForm [name=username]', name)
                    page.fill('#loginForm [name=password]', f.PASSWORD)
                    page.click('#loginForm button[type=submit]')
                    page.wait_for_selector('#app:not(.hidden)')
                    page.wait_for_load_state('networkidle')
                    return page

                # A text that is missing shows its own key, such as "calendar.today".
                missing = lambda where, words: page.evaluate("([where,words])=>[...document.querySelectorAll(where)].filter(n=>!n.children.length&&new RegExp('^('+words+')\\.[\\w.-]+$').test(n.textContent.trim())).map(n=>n.textContent)", [where, words])
                shot = lambda name: a.shots and page.screenshot(path=str(a.shots / f'{width}-{name}.png'))
                sent = lambda: page.click('#modal form button[type=submit]')
                closed = lambda: expect(page.locator('#modal')).not_to_be_visible()
                page = signed_in('ann')
                try:
                    check(f'{label}: the file list does not load the calendar code', not scripts, scripts)

                    page.evaluate("setPage('calendar')")
                    page.wait_for_selector('#calendarGrid .calendar-day')
                    check(f'{label}: the calendar shows six weeks', page.locator('#calendarGrid .calendar-day').count() == 42)
                    page.click('#newEvent')
                    page.fill('#eventForm [name=title]', 'Dentist')
                    sent()
                    page.wait_for_selector('#eventList [data-event-edit]')
                    closed()
                    check(f'{label}: a new event is on its day', 'Dentist' in page.inner_text('#eventList'), page.inner_text('#eventList'))
                    shot('calendar')
                    inside = page.evaluate("(()=>{const a=document.querySelector('#eventList article'),box=a.getBoundingClientRect();return [...a.querySelectorAll('button')].every(b=>b.getBoundingClientRect().right<=box.right&&b.getBoundingClientRect().left>=box.left)})()")
                    check(f'{label}: the buttons of an event stay inside its card', inside)
                    page.click('#eventList [data-event-edit]')
                    page.fill('#eventForm [name=title]', 'Dentist moved')
                    sent()
                    expect(page.locator('#eventList')).to_contain_text('Dentist moved')
                    closed()
                    check(f'{label}: an event can be changed', page.locator('#eventList [data-event-edit]').count() >= 1)
                    page.click('#eventList [data-event-delete]')
                    page.locator('dialog[open] button').last.click()
                    expect(page.locator('#eventList [data-event-delete]')).to_have_count(0)
                    check(f'{label}: an event can be deleted', True)

                    page.evaluate("setPage('contacts')")
                    page.wait_for_selector('#contactsEmpty:not(.hidden)')
                    for name in ('Kim Bora', 'Lee Jun'):
                        page.click('#newContact')
                        page.fill('#contactForm [name=full_name]', name)
                        sent()
                        expect(page.locator('#contactList')).to_contain_text(name)
                        closed()
                    shot('contacts')
                    page.fill('#contactSearch', 'Bora')
                    expect(page.locator('#contactList .contact-card')).to_have_count(1)
                    check(f'{label}: contacts can be made and found', 'Kim Bora' in page.inner_text('#contactList'))
                    raw = missing('#calendarPage *,#contactsPage *', 'calendar|contacts|googleCalendar')
                    check(f'{label}: every calendar and contact text is there', not raw, raw)

                    check(f'{label}: only the calendar code arrived so far, once', scripts == ['pim'], scripts)
                    page.context.close()
                    lost = []
                    page = signed_in('ann', prepare=lambda context: context.route('**/assets/settings-r296.js*', lambda route: (lost.append(1), route.abort('connectionreset')) if len(lost) < 2 else route.continue_()))
                    # Lost once while the page was idle; the first time the settings are opened it is lost again.
                    while not lost:
                        page.wait_for_timeout(50)
                    page.wait_for_function("()=>!toolFiles.has(TOOL_FILES.find(file=>file.startsWith('settings-')))")
                    page.evaluate("setPage('settings')")
                    page.wait_for_selector('.toast.bad', state='attached')
                    page.evaluate("setPage('files')")
                    page.evaluate("setPage('settings')")
                    page.wait_for_selector('#localeChoice button', state='attached')
                    check(f'{label}: settings whose code was lost on the way open the next time', len(lost) == 2 and not errors, (lost, errors))
                    raw = missing('#settingsPage *', 'settings|security|sync|team|backup|notify|profile|snapshot')
                    for button, form in (('#createMyFolder', '#modal form input'), ('#createMyGroup', '#modal form input'), ('#settingsPassword', '#modal form [type=password]'), ('#createSnapshot', '#modal form'), ('#scheduleSnapshot', '#modal form'), ('#notificationSettings', '#modal form'), ('#syncTokenCreate', '#modal form')):
                        page.evaluate("name=>{document.querySelector('#modal').close();document.querySelector(name).click()}", button)
                        page.wait_for_selector(form)
                        raw += missing('#modal *', 'settings|security|sync|team|backup|notify|profile|snapshot|field|action')
                    check(f'{label}: every form of the settings opens with all its texts', not raw, raw)
                    page.evaluate("document.querySelector('#modal').close();document.querySelector('#totpEnroll').click()")
                    page.fill('#stepUpForm [name=current_password]', f.PASSWORD)
                    page.click('#stepUpForm button[type=submit]')
                    page.wait_for_function("()=>document.querySelector('#totpQr')?.naturalWidth>0")
                    check(f'{label}: after the password the code for the second factor is drawn', len(page.input_value('#totpSecret')) >= 16)
                    shot('totp')
                    page.evaluate("document.querySelector('#modal').close()")
                    page.wait_for_function("()=>!totpEnrollmentId")
                    check(f'{label}: closing it takes the secret off the page', page.evaluate("()=>!document.querySelector('#totpSecret')?.value"))

                    page.evaluate("setPage('files')")
                    # This machine may have no converter, and then the tools are not offered.
                    page.evaluate("()=>{pdfToolsInstalled=true}")
                    row = page.locator('.file-row[data-path="paper.pdf"]')
                    row.locator('.more').click()
                    page.click('#pdfDocumentTools')
                    page.wait_for_selector('#pdfToolForm')
                    asked = []
                    for choice in page.eval_on_selector_all('#pdfToolForm [name=operation] option', 'n=>n.map(x=>x.value)'):
                        page.select_option('#pdfToolForm [name=operation]', choice)
                        asked.append(page.input_value('#pdfToolForm [name=name]'))
                    raw = missing('#modal *', 'pdf|action')
                    check(f'{label}: the PDF tools open from the menu of a file', len(set(asked)) > 5 and not raw, (asked, raw))
                    shot('pdf')
                    page.context.close()

                    # The desktop app opens the NAS with a code in the address.
                    asks = {'v': 2, 'name': 'Laptop', 'ttl_days': 90, 'user_code': 'ABCD-EFGH', 'state': 'pending', 'scope': 'home', 'scope_name': 'ann', 'expires': int(time.time()) + 600}
                    page = signed_in('ann', '?sync_enroll=ABCD-EFGH', lambda context: context.route('**/api/v2/sync/enroll/status*', lambda route: route.fulfill(json=asks)))
                    expect(page.locator('#modal')).to_contain_text('Laptop')
                    check(f'{label}: a link from the desktop app asks whether to connect it', not errors, errors)
                    shot('enroll')
                    page.click('#closeModal')
                    page.reload()
                    page.wait_for_selector('.file-row')
                    page.wait_for_timeout(1500)
                    check(f'{label}: closing the question ends it, also for the next person in this tab', 'sync_enroll' not in page.url and page.locator('#modal[open]').count() == 0, page.url)
                    page.context.close()
                    page = signed_in('ann')
                    page.goto(f'http://127.0.0.1:{port}/?page=calendar&google_calendar=denied')
                    page.wait_for_selector('.toast.bad', state='attached')
                    page.wait_for_function("()=>!location.search.includes('google_calendar')")
                    check(f'{label}: coming back from Google tells how it went, once', page.locator('.toast.bad').count() == 1 and page.evaluate("currentPage") == 'calendar')

                    page.context.close()
                    page = signed_in('root1')
                    scripts.clear()
                    # One tool never arrives and the forms of the administration come last: nothing else may miss.
                    page.route('**/assets/storage-moves.js*', lambda route: route.abort('connectionreset'))
                    page.route('**/assets/admin-forms-r296.js*', lambda route: (time.sleep(1.5), route.continue_()))
                    page.reload()
                    page.wait_for_selector('#app:not(.hidden)')
                    page.evaluate("setPage('settings')")
                    page.evaluate("document.querySelector('#profileForm').requestSubmit()")
                    page.wait_for_selector('#localeChoice button', state='attached')
                    check(f'{label}: a form pressed before its code is there sends nothing', 'display_name' not in page.url, page.url)
                    page.evaluate("setPage('admin')")
                    page.wait_for_selector('#users [data-user]', state='attached')
                    page.evaluate("userActions(adminUsers.find(u=>u.username==='ann'))")
                    check(f'{label}: administration opens without an unrelated tool, and a user can be signed out everywhere', page.locator('#modal #revokeUserSessions').count() == 1 and page.locator('#modal #resetTotp').count() == 1)
                    page.evaluate("document.querySelector('#modal').close();userActions(adminUsers.find(u=>u.id===me.id))")
                    check(f'{label}: oneself too, but not the second factor', page.locator('#modal #revokeUserSessions').count() == 1 and page.locator('#modal #resetTotp').count() == 0)
                    page.evaluate("document.querySelector('#modal').close()")
                    page.unroute('**/assets/storage-moves.js*')
                    page.unroute('**/assets/admin-forms-r296.js*')
                    page.route('**/api/v2/admin/storage/pools', lambda route: route.fulfill(json=POOLS))
                    page.evaluate("setPage('admin')")
                    page.wait_for_selector('#poolList [data-pool-delete]', state='attached')
                    raw = missing('#adminPage *', 'pool')
                    page.evaluate("document.querySelector('#createPool').click()")
                    page.wait_for_selector('#poolForm')
                    for name in ('sdd', 'sde'):
                        page.check(f'#poolForm input[value={name}]')
                    text = page.inner_text('#poolPreview')
                    check(f'{label}: a mirror of 4 TB and 3 TB previews the smaller disk', '2.7 TB' in text.splitlines()[0], text)
                    bar = page.eval_on_selector_all('#poolPreview .pool-bar>*', 'n=>n.map(x=>Math.round(x.getBoundingClientRect().width/x.parentNode.getBoundingClientRect().width*100))')
                    check(f'{label}: the bar shows usable, mirrored and lost space', bar == [43, 43, 14], bar)
                    raw += missing('#modal *', 'pool')
                    shot('pool')
                    opened = []
                    for button in ('replace', 'grow', 'spare', 'attach', 'detach', 'delete'):
                        page.evaluate("document.querySelector('#modal').close()")
                        # Buttons depend on the pool's state; each dialog must open from its own.
                        page.evaluate("name=>{const b=document.createElement('button');b.dataset['pool'+name[0].toUpperCase()+name.slice(1)]='pool-1';document.querySelector('#poolList').append(b);b.click();b.remove()}", button)
                        page.wait_for_selector('#modal[open] #modalTitle')
                        opened.append(page.inner_text('#modalTitle'))
                        raw += missing('#modal *', 'pool')
                    check(f'{label}: the six pool dialogs open', len(set(opened)) == 6, opened)
                    check(f'{label}: every pool text is there', not raw, raw)
                    check(f'{label}: the pool code arrived once', scripts == ['storage-pools'], scripts)
                    check(f'{label}: no script error', not errors, errors)
                except Exception as error:
                    shot('failed')
                    print('STATE', page.evaluate("({modal:document.querySelector('dialog[open]')?.innerText,toast:document.querySelector('#toast')?.textContent})"), errors)
                    check(f'{label}: finished', False, str(error)[:600])
                page.context.close()
        browser.close()
    print(f'{len(failed)} failed' if failed else 'all passed')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
