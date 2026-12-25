#!/usr/bin/env python3
"""Calendars and contacts on a phone: the page that explains it, and what the apps then ask the server."""
import argparse, base64, http.client, json, socket, sqlite3, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from passkey_browser import tls_in_front
from r205_recovery_http import freeport

ANN = 'a1b2c3d4-0000-4000-8000-000000000031'
PRINCIPAL = '<propfind xmlns="DAV:"><prop><current-user-principal/><principal-URL/><resourcetype/></prop></propfind>'
HOME = '<A:propfind xmlns:A="DAV:"><A:prop><B:calendar-home-set xmlns:B="urn:ietf:params:xml:ns:caldav"/></A:prop></A:propfind>'
NEW = '''<x0:mkcalendar xmlns:x0="urn:ietf:params:xml:ns:caldav" xmlns:x1="DAV:" xmlns:x2="http://apple.com/ns/ical/"><x1:set><x1:prop>
<x1:displayname>Work &amp; home</x1:displayname><x2:calendar-color symbolic-color="custom">#FF2968FF</x2:calendar-color></x1:prop></x1:set></x0:mkcalendar>'''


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

    with tempfile.TemporaryDirectory(prefix='shnas-calendar-') as temp, sync_playwright() as pw:
        root, port = Path(temp) / 'data', freeport()
        root.mkdir()
        behind = {'NAS_TRUSTED_PROXIES': '127.0.0.1'}
        serve = lambda: f.server(a.binary.resolve(), root, a.web.resolve(), port, behind)
        with serve():
            pass

        def switches(webdav):
            with sqlite3.connect(root / '.shnas.db', timeout=20) as db:
                db.execute("UPDATE feature_flags SET enabled=? WHERE name='webdav'", (webdav,))
                db.execute("UPDATE feature_flags SET enabled=1 WHERE name='pim'")
            db.close()
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,1073741824,'active',?,0,0)", (ANN, f.verifier(), int(time.time())))
        db.close()
        switches(0)
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        with serve():
            origin = f'https://localhost:{tls_in_front(Path(temp), port)}'
            errors = []
            context = browser.new_context(viewport={'width': 390, 'height': 844}, locale='ko-KR', service_workers='block', bypass_csp=True, ignore_https_errors=True, user_agent='Mozilla/5.0 (iPhone; CPU iPhone OS 26_1 like Mac OS X)')
            context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{ANN}','1')")
            page = context.new_page()
            page.set_default_timeout(20000)
            page.on('pageerror', lambda error: errors.append(str(error)))
            shot = lambda name: a.shots and page.screenshot(path=str(a.shots / f'calendar-{name}.png'))
            page.goto(origin + '/')
            page.fill('#username', 'ann')
            page.fill('#password', f.PASSWORD)
            page.press('#password', 'Enter')
            page.wait_for_selector('#app:not(.hidden)')
            page.click('#calendarBottom')
            page.wait_for_selector('#connectCalendar')
            check('the button in the calendar can be hit and nothing is pushed aside', page.evaluate("(()=>{const b=document.querySelector('#connectCalendar').getBoundingClientRect();return b.width>=44&&b.height>=36&&document.documentElement.scrollWidth<=innerWidth})()"))
            shot('page')
            page.click('#connectCalendar')
            page.wait_for_selector('#modal .drive-steps li')
            said = page.inner_text('#modalBody')
            check('an iPhone is told where in its settings, without a visit to ours', 'CalDAV 계정 추가' in said and page.inner_text('.drive-systems .active') == 'iPhone, iPad' and origin.split('//')[1] in said and 'ann' in said, said)
            shot('iphone')
            page.click('.drive-systems button:has-text("Android")')
            check('Android gets the whole address', 'DAVx⁵' in page.inner_text('.drive-steps') and origin + '/' in page.inner_text('.drive-values'), page.inner_text('.drive-values'))
            page.click('#modalBody .card-actions button')
            page.wait_for_selector('#modal input[type=password]')
            page.fill('#modal input[type=password]', f.PASSWORD)
            page.press('#modal input[type=password]', 'Enter')
            page.wait_for_selector('.drive-secret')
            secret = page.inner_text('.drive-secret')
            check('a password can be made there, with WebDAV off', len(secret) > 20 and '지금만' in page.inner_text('#driveNote'), page.inner_text('#modalBody'))
            shot('password')
            page.click('#closeModal')
            page.evaluate("setPage('settings')")
            page.wait_for_selector('#internetDriveActions button', state='attached')
            labels = page.eval_on_selector_all('#internetDriveActions button', 'n=>n.map(x=>x.textContent).join()')
            check('the settings offer the same', labels == '캘린더·연락처 연결 방법,새 비밀번호,비밀번호 없애기', labels)

            basic = {'Authorization': 'Basic ' + base64.b64encode(f'ann:{secret}'.encode()).decode(), 'X-Forwarded-Proto': 'https', 'Content-Type': 'text/xml'}
            line = http.client.HTTPConnection('127.0.0.1', port, timeout=20)

            def ask(method, path, body='', **more):
                """The body a moment after the head, as phones send it, and always over the same connection."""
                line.putrequest(method, path)
                for name, value in (basic | {'Content-Length': str(len(body.encode())), 'Depth': '0'} | more).items():
                    line.putheader(name, value)
                line.endheaders()
                line.sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                time.sleep(.03)
                line.send(body.encode())
                answer = line.getresponse()
                return answer.status, answer.read().decode(), answer.headers
            status, _, headers = ask('PROPFIND', '/.well-known/caldav', PRINCIPAL)
            check('the server is found by its name alone', status == 307 and headers['Location'] == '/caldav/', (status, headers.items()))
            principal = f'/pim/principals/{ANN}/'
            refused = [ask('PROPFIND', '/caldav/', PRINCIPAL, Authorization='Basic YTpi')[0], ask('PROPFIND', '/caldav/', PRINCIPAL)[0]]
            check('a refused question leaves the connection as it was', refused == [401, 207], refused)
            status, told, _ = ask('PROPFIND', '/caldav/', PRINCIPAL)
            check('it says who is asking', f'<D:current-user-principal><D:href>{principal}<' in told, told)
            status, _, headers = ask('OPTIONS', principal)
            check('and what it can do', status == 204 and 'calendar-access' in headers['DAV'] and 'MKCALENDAR' in headers['Allow'], headers.items())
            told = ask('PROPFIND', principal, HOME)[1]
            check('and where the calendars are', f'<C:calendar-home-set><D:href>/caldav/{ANN}/<' in told and f'<D:principal-URL><D:href>{principal}<' in told, told)
            new = f'/caldav/{ANN}/8A1B0C9D-1111-4222-8333-444455556666/'
            made = ask('MKCALENDAR', new, NEW)[0]
            told = ask('PROPFIND', f'/caldav/{ANN}/', Depth='1')[1]
            check('a calendar made on the phone has its name and colour', made == 201 and 'Work &amp; home' in told and '>#FF2968FF<' in told, (made, told))
            page.evaluate("setPage('calendar')")
            page.wait_for_function("[...document.querySelectorAll('#calendarCollection option')].some(x=>x.textContent.includes('Work & home'))")
            check('and is in the page', True)
            check('no script error', not errors, errors)
        browser.close()
    print('FAILED: ' + ', '.join(failed) if failed else 'all passed')
    return bool(failed)


if __name__ == '__main__':
    sys.exit(main())
