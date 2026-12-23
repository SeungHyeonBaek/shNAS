#!/usr/bin/env python3
"""Calendar and contacts in a real browser against a real server: the code arrives only when one
of the pages is opened, and events and contacts can be made, changed, found and deleted."""
import argparse, shutil, sqlite3, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import expect, sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

USER = 'a1b2c3d4-0000-4000-8000-000000000001'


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
            db.close()
            with f.server(a.binary.resolve(), root, web, port):
                context = browser.new_context(viewport={'width': width, 'height': height}, locale=language, service_workers='block')
                page, errors, scripts = context.new_page(), [], []
                page.set_default_timeout(12000)
                page.on('pageerror', lambda error: errors.append(str(error)))
                page.on('request', lambda request: scripts.append(request.url) if '/assets/pim-' in request.url else None)
                shot = lambda name: a.shots and page.screenshot(path=str(a.shots / f'{width}-{name}.png'))
                sent = lambda: page.click('#modal form button[type=submit]')
                closed = lambda: expect(page.locator('#modal')).not_to_be_visible()
                try:
                    page.goto(f'http://127.0.0.1:{port}/')
                    page.fill('#loginForm [name=username]', 'ann')
                    page.fill('#loginForm [name=password]', f.PASSWORD)
                    page.click('#loginForm button[type=submit]')
                    page.wait_for_selector('#app:not(.hidden)')
                    page.wait_for_load_state('networkidle')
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
                    # A text that is missing shows its own key, such as "calendar.today".
                    raw = page.evaluate("[...document.querySelectorAll('#calendarPage *,#contactsPage *')].filter(n=>!n.children.length&&/^(calendar|contacts|googleCalendar)\\.\\w+$/.test(n.textContent.trim())).map(n=>n.textContent)")
                    check(f'{label}: every text is there', not raw, raw)
                    check(f'{label}: the calendar code arrived once', len(scripts) == 1, scripts)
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
