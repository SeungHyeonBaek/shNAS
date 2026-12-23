#!/usr/bin/env python3
"""Pages whose code arrives only when they are opened, in a real browser against a real server:
events and contacts can be made, changed, found and deleted, and every storage pool dialog opens."""
import argparse, shutil, sqlite3, sys, tempfile, time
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
            with f.server(a.binary.resolve(), root, web, port):
                errors, scripts = [], []

                def signed_in(name):
                    context = browser.new_context(viewport={'width': width, 'height': height}, locale=language, service_workers='block')
                    page = context.new_page()
                    page.set_default_timeout(12000)
                    page.on('pageerror', lambda error: errors.append(str(error)))
                    page.on('request', lambda request: scripts.append(request.url.split('/assets/')[1].split('-r')[0]) if '/assets/pim-' in request.url or '/assets/storage-pools-' in request.url else None)
                    page.goto(f'http://127.0.0.1:{port}/')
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

                    page.context.close()
                    page = signed_in('root1')
                    check(f'{label}: only the calendar code arrived so far, once', scripts == ['pim'], scripts)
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
                    check(f'{label}: the pool code arrived once', scripts == ['pim', 'storage-pools'], scripts)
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
