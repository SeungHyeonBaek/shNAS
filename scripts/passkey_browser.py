#!/usr/bin/env python3
"""A passkey is made on the security page, signs in without a password and is removed again. In a real browser with a
virtual authenticator against a real server behind TLS, because browsers have passkeys only there."""
import argparse, itertools, shutil, socket, sqlite3, ssl, subprocess, sys, tempfile, threading, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

ANN = 'a1b2c3d4-0000-4000-8000-000000000021'


def pump(source, target):
    try:
        while data := source.recv(65536):
            target.sendall(data)
    except OSError:
        pass
    for end in (source, target):
        try:
            end.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass


def tls_in_front(folder, port):
    """Answers https on a port of its own and hands the bytes to the server."""
    subprocess.run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '2', '-subj', '/CN=localhost', '-addext', 'subjectAltName=DNS:localhost', '-keyout', folder / 'key.pem', '-out', folder / 'cert.pem'], check=True, capture_output=True)
    secure = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    secure.load_cert_chain(folder / 'cert.pem', folder / 'key.pem')
    listener = socket.create_server(('127.0.0.1', 0))

    def serve(raw):
        try:
            client = secure.wrap_socket(raw, server_side=True)
            server = socket.create_connection(('127.0.0.1', port))
        except OSError:
            raw.close()
            return
        threading.Thread(target=pump, args=(server, client), daemon=True).start()
        pump(client, server)

    def accept():
        while True:
            threading.Thread(target=serve, args=(listener.accept()[0],), daemon=True).start()
    threading.Thread(target=accept, daemon=True).start()
    return listener.getsockname()[1]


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

    with tempfile.TemporaryDirectory(prefix='shnas-passkey-') as temp, sync_playwright() as pw:
        web, root, port = Path(temp) / 'web', Path(temp) / 'data', freeport()
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        root.mkdir()
        with f.server(a.binary.resolve(), root, web, port):
            pass
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,1073741824,'active',?,0,0)", (ANN, f.verifier(), int(time.time())))
            db.execute("INSERT INTO dav_passwords(id,owner_id,verifier,created,revoked) VALUES('connected',?,?,1,0)", (ANN, f.verifier()))
        db.close()
        (root / 'homes' / ANN).mkdir(parents=True, exist_ok=True)
        origin = f'https://localhost:{tls_in_front(Path(temp), port)}'
        browser = pw.chromium.launch(headless=True, channel=a.channel, args=['--ignore-certificate-errors'])
        errors = []

        def opened(address, phone=False, fingerprint=True):
            context = browser.new_context(viewport={'width': 390, 'height': 844} if phone else {'width': 1280, 'height': 900}, locale='ko-KR', service_workers='block', bypass_csp=True, ignore_https_errors=True)
            context.add_init_script("if(navigator.credentials){window.asked=0;const real=navigator.credentials.get.bind(navigator.credentials);navigator.credentials.get=options=>{window.asked++;return real(options)}}")
            context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{ANN}','1')")
            page = context.new_page()
            page.set_default_timeout(15000)
            page.on('pageerror', lambda error: errors.append(str(error)))
            keys = context.new_cdp_session(page)
            keys.send('WebAuthn.enable')
            page.keys = keys
            page.finger = keys.send('WebAuthn.addVirtualAuthenticator', {'options': {'protocol': 'ctap2', 'transport': 'internal', 'hasResidentKey': True, 'hasUserVerification': True, 'isUserVerified': True, 'automaticPresenceSimulation': True}})['authenticatorId'] if fingerprint else None
            page.goto(address)
            page.wait_for_selector('#login:not(.hidden) #username')
            return page

        def password(page):
            page.fill('#username', 'ann')
            page.fill('#password', f.PASSWORD)
            page.press('#password', 'Enter')
            page.wait_for_selector('#app:not(.hidden)')

        def held(page, path):
            """Keeps the next request to that address waiting until it is let go or cut."""
            waiting = []
            page.route('**' + path, lambda route: waiting.append(route), times=1)

            def caught():
                for _ in range(150):
                    if waiting:
                        return waiting[0]
                    page.wait_for_timeout(100)
                raise RuntimeError('no request to ' + path)
            return caught

        def security(page):
            page.evaluate("setPage('settings')")
            page.click('#settingsPage .ui-section-nav [data-category=security]')
            page.wait_for_function("document.querySelector('#passkeyState')?.textContent!==''||document.querySelector('[data-passkey]')")

        def shot(page, name, target=None):
            if a.shots:
                a.shots.mkdir(parents=True, exist_ok=True)
                page.wait_for_timeout(400)
                (page.locator(target) if target else page).screenshot(path=str(a.shots / f'passkey-{name}.png'))

        with f.server(a.binary.resolve(), root, web, port):
            page = opened(f'http://127.0.0.1:{port}/')
            password(page)
            security(page)
            check('no address: no button at sign-in, no card for a member', page.locator('#passkeyLogin').count() == 0 and not page.is_visible('#passkeyCard'))
            page.context.close()

        with f.server(a.binary.resolve(), root, web, port, {'NAS_PUBLIC_ORIGIN': origin}):
            page = opened(f'http://127.0.0.1:{port}/')
            password(page)
            security(page)
            check('another address: says where it works', origin in page.text_content('#passkeyState') and not page.is_visible('#passkeyAdd') and page.locator('#passkeyLogin').count() == 0, page.text_content('#passkeyState'))
            page.context.close()

            page = opened(origin + '/')
            page.wait_for_selector('#passkeyLogin')
            page.click('#passkeyLogin')
            check('without a name it asks for the name', page.text_content('#loginError') == '사용자 이름을 먼저 입력하세요.' and page.evaluate("document.activeElement.id") == 'username')
            shot(page, 'login')
            page.fill('#username', 'ann')
            page.click('#passkeyLogin')
            page.wait_for_function("document.querySelector('#loginError').textContent!==''&&!document.querySelector('#passkeyLogin').disabled")
            nobody = page.text_content('#loginError')
            page.fill('#username', 'nobody')
            page.click('#passkeyLogin')
            page.wait_for_function("document.querySelector('#loginError').textContent!==''&&!document.querySelector('#passkeyLogin').disabled")
            check('no passkey yet: a plain sentence, the same for a name nobody has', '패스키' in nobody and page.text_content('#loginError') == nobody, (nobody, page.text_content('#loginError')))

            # The password was quicker: no passkey is asked for over the open page.
            hasty = opened(origin + '/')
            hasty.wait_for_selector('#passkeyLogin')
            hasty.fill('#username', 'ann')
            waiting = held(hasty, '/api/v2/passkeys/auth/start')
            hasty.click('#passkeyLogin')
            late = waiting()
            password(hasty)
            try:
                late.continue_()
            except Exception:  # The page has given the request up, which is what it should do.
                pass
            hasty.wait_for_timeout(600)
            check('signing in with the password gives the passkey up', hasty.evaluate('window.asked') == 0 and hasty.is_visible('#app') and hasty.is_enabled('#passkeyLogin'), hasty.evaluate('window.asked'))

            # A window closed while the server is slow stays closed.
            security(hasty)
            waiting = held(hasty, '/api/v2/passkeys/register/start')
            hasty.click('#passkeyAdd')
            hasty.fill('#stepUpForm [name=current_password]', f.PASSWORD)
            hasty.press('#stepUpForm [name=current_password]', 'Enter')
            late = waiting()
            hasty.click('#stepUpCancel')
            closed = not hasty.evaluate("document.querySelector('#modal').open")
            with hasty.expect_response('**/api/v2/passkeys/register/start'):
                late.continue_()
            hasty.wait_for_timeout(500)
            check('cancelled while it was slow: closed, and it stays closed', closed and not hasty.evaluate("document.querySelector('#modal').open"), closed)

            # The same, and something else is confirmed by then: that window is left alone.
            waiting = held(hasty, '/api/v2/passkeys/register/start')
            hasty.click('#passkeyAdd')
            hasty.fill('#stepUpForm [name=current_password]', f.PASSWORD)
            hasty.press('#stepUpForm [name=current_password]', 'Enter')
            late = waiting()
            hasty.click('#stepUpCancel')
            # The window that is just closing still has its form.
            hasty.evaluate("document.querySelector('#stepUpForm').id='closing'")
            hasty.evaluate("void requestStepUp('dav-password').catch(()=>{})")
            hasty.fill('#stepUpForm [name=current_password]', 'half ty')
            late.abort()
            hasty.wait_for_function("document.querySelector('#toast').textContent.includes('네트워크')")
            check('another window opened meanwhile is left alone', hasty.evaluate("document.querySelector('#modal').open") and hasty.input_value('#stepUpForm [name=current_password]') == 'half ty')
            hasty.click('#stepUpCancel')
            hasty.wait_for_function("!document.querySelector('#toast').textContent.includes('네트워크')")

            # The server did not get the new passkey: it says so and begins again.
            def begin():
                hasty.fill('#stepUpForm [name=current_password]', f.PASSWORD)
                hasty.press('#stepUpForm [name=current_password]', 'Enter')
                hasty.wait_for_selector('#passkeyForm')
            hasty.click('#passkeyAdd')
            begin()
            waiting = held(hasty, '/api/v2/passkeys/register/finish')
            hasty.click('#passkeyForm button')
            waiting().abort()
            hasty.wait_for_function("document.querySelector('#passkeyError')?.textContent!==''")
            check('not stored: the button begins again', hasty.is_enabled('#passkeyForm button') and hasty.text_content('#passkeyForm button') == '처음부터 다시', hasty.text_content('#passkeyForm button'))
            hasty.click('#passkeyForm button')
            begin()
            waiting = held(hasty, '/api/v2/passkeys/register/finish')
            hasty.click('#passkeyForm button')
            late = waiting()
            hasty.click('#closeModal')
            late.abort()
            hasty.wait_for_function("document.querySelector('#toast').textContent.includes('네트워크')")
            check('not stored after the window was closed: still said', True)
            hasty.context.close()

            other = opened(origin + '/')
            password(other)
            password(page)
            security(page)
            check('none yet', page.text_content('#passkeyState') == '아직 등록한 패스키가 없습니다.', page.text_content('#passkeyState'))
            page.click('#passkeyAdd')
            page.wait_for_selector('#stepUpForm [name=current_password]')
            check('it says beforehand what ends', 'WebDAV' in page.text_content('#modalBody') and '로그아웃' in page.text_content('#modalBody'))
            shot(page, 'confirm')
            page.fill('#stepUpForm [name=current_password]', f.PASSWORD)
            page.press('#stepUpForm [name=current_password]', 'Enter')
            page.wait_for_selector('#passkeyForm')
            shot(page, 'make')

            # Cancelled in the browser: another try with the same window works.
            page.keys.send('WebAuthn.setUserVerified', {'authenticatorId': page.finger, 'isUserVerified': False})
            page.evaluate("()=>{const real=navigator.credentials.create.bind(navigator.credentials);let first=true;navigator.credentials.create=options=>{if(first){first=false;return Promise.reject(new DOMException('cancelled','NotAllowedError'))}return real(options)}}")
            page.fill('#passkeyForm [name=label]', '내 <b>노트북</b>')
            page.click('#passkeyForm button')
            page.wait_for_function("document.querySelector('#passkeyError')?.textContent!==''")
            check('cancelled: it can be tried again', page.is_enabled('#passkeyForm button') and '만들지' in page.text_content('#passkeyError'), page.text_content('#passkeyError'))
            page.keys.send('WebAuthn.setUserVerified', {'authenticatorId': page.finger, 'isUserVerified': True})
            page.click('#passkeyForm button')
            page.wait_for_selector('[data-passkey]')
            check('it is in the list by its name', page.text_content('#passkeyList b') == '내 <b>노트북</b>', page.text_content('#passkeyList'))
            check('and a second way in is advised', '인증 앱' in page.text_content('#passkeyState'), page.text_content('#passkeyState'))
            shot(page, 'card', '#passkeyCard')
            check('this browser stays signed in', page.evaluate("json('/api/v2/passkeys').then(x=>x.passkeys.length)") == 1)
            check('the other one does not', other.evaluate("fetch('/api/v2/passkeys').then(x=>x.status)") == 401)
            other.context.close()
            with sqlite3.connect(root / '.shnas.db') as db:
                check('the WebDAV password ended, as it said', db.execute("SELECT revoked FROM dav_passwords WHERE id='connected'").fetchone() == (1,))

            away = opened(f'http://127.0.0.1:{port}/')
            password(away)
            security(away)
            away.click('[data-passkey]')
            away.click('[data-confirm-accept]')
            away.wait_for_selector('#stepUpForm')
            check('another address: confirming says where it works', away.locator('#stepUpPasskey').count() == 0 and origin in (away.text_content('#stepUpObstacle') or ''), away.text_content('#stepUpForm'))
            shot(away, 'elsewhere')
            away.context.close()

            # Sign out and in again without the password.
            # The server refuses a passkey whose count of uses did not grow: it may be a copy.
            uses = itertools.count(int(time.time()), 100)
            key = page.keys.send('WebAuthn.getCredentials', {'authenticatorId': page.finger})['credentials'][0]

            def in_again(remember, phone=False):
                fresh = opened(origin + '/', phone)
                fresh.keys.send('WebAuthn.addCredential', {'authenticatorId': fresh.finger, 'credential': {**key, 'signCount': next(uses)}})
                fresh.wait_for_selector('#passkeyLogin')
                fresh.fill('#username', 'ann')
                if remember:
                    fresh.check('#rememberLogin')
                fresh.click('#passkeyLogin')
                fresh.wait_for_selector('#app:not(.hidden)')
                return fresh
            for remember in (False, True):
                fresh = in_again(remember, phone=remember)
                kept = {x['name']: x['expires'] > 0 for x in fresh.context.cookies() if 'session' in x['name'] or x['name'] == 'nas_csrf'}
                check(f'signed in without a password, {"kept" if remember else "forgotten when the browser closes"}', len(kept) == 2 and set(kept.values()) == {remember}, kept)
                if not remember:
                    security(fresh)
                    before = fresh.locator('#passkeyList [data-passkey]').count()
                    fresh.evaluate('showLogin()')
                    check('after signing out the names of the passkeys are gone', before == 1 and fresh.locator('#passkeyList > *').count() == 0 and fresh.text_content('#passkeyState') == '', before)
                    fresh.context.close()
            security(fresh)
            check('phone: the card fits', fresh.evaluate("document.documentElement.scrollWidth<=innerWidth"))
            check('when it was used last is shown', '마지막 사용' in fresh.text_content('#passkeyList'), fresh.text_content('#passkeyList'))
            shot(fresh, 'phone', '#passkeyCard')

            # Somebody else holds the device but cannot unlock it.
            locked = opened(origin + '/')
            locked.keys.send('WebAuthn.addCredential', {'authenticatorId': locked.finger, 'credential': {**key, 'signCount': next(uses)}})
            locked.keys.send('WebAuthn.setUserVerified', {'authenticatorId': locked.finger, 'isUserVerified': False})
            locked.wait_for_selector('#passkeyLogin')
            locked.fill('#username', 'ann')
            locked.click('#passkeyLogin')
            locked.wait_for_function("document.querySelector('#loginError').textContent!==''")
            check('a device that is not unlocked does not sign in', not locked.is_visible('#app'))
            locked.context.close()

            # The first passkey confirms the removal of itself.
            fresh.click('[data-passkey]')
            fresh.click('[data-confirm-accept]')
            fresh.wait_for_selector('#stepUpPasskey')
            fresh.click('#stepUpPasskey')
            fresh.wait_for_function("!document.querySelector('[data-passkey]')&&document.querySelector('#passkeyState').textContent==='아직 등록한 패스키가 없습니다.'")
            check('removed', fresh.evaluate("json('/api/v2/passkeys').then(x=>x.passkeys.length)") == 0)
            gone = opened(origin + '/')
            gone.keys.send('WebAuthn.addCredential', {'authenticatorId': gone.finger, 'credential': {**key, 'signCount': next(uses)}})
            gone.wait_for_selector('#passkeyLogin')
            gone.fill('#username', 'ann')
            gone.click('#passkeyLogin')
            gone.wait_for_function("document.querySelector('#loginError').textContent!==''")
            check('and it no longer signs in', not gone.is_visible('#app'))
        check('no script error', not errors, errors)
        browser.close()
    print('all passed' if not failed else f'{len(failed)} failed')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
