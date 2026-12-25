#!/usr/bin/env python3
"""Notifications without a key made by hand: one press in the settings, a message a device can open, and what it then shows."""
import argparse, base64, hashlib, hmac, http.server, json, sqlite3, ssl, subprocess, sys, tempfile, threading, time
from pathlib import Path
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.asymmetric.utils import encode_dss_signature
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

ANN, ROOT = 'a1b2c3d4-0000-4000-8000-000000000041', 'a1b2c3d4-0000-4000-8000-000000000042'
SECRET = b'0123456789abcdef'
# A test browser has no push service of its own, so what it would hand out is put in its place.
SERVICE = '''(() => {
 let made = null
 PushManager.prototype.getSubscription = async () => made
 PushManager.prototype.subscribe = async options => {
  window.pushKey = btoa(String.fromCharCode(...new Uint8Array(options.applicationServerKey)))
  made = {endpoint: '%s', options, unsubscribe: async () => {made = null; return true},
   toJSON: () => ({endpoint: '%s', keys: {p256dh: '%s', auth: '%s'}})}
  return made
 }
})()'''


def b64(raw):
    return base64.urlsafe_b64encode(raw).rstrip(b'=').decode()


def unb64(text):
    return base64.urlsafe_b64decode(text + '=' * (-len(text) % 4))


def point(key):
    return key.public_key().public_bytes(serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint)


def expand(salt, key, info, length):
    return hmac.new(hmac.new(salt, key, hashlib.sha256).digest(), info + b'\1', hashlib.sha256).digest()[:length]


def opened(device, body):
    """RFC 8291 from the side of the browser."""
    salt, sender = body[:16], body[21:21 + body[20]]
    shared = device.exchange(ec.ECDH(), ec.EllipticCurvePublicKey.from_encoded_point(ec.SECP256R1(), sender))
    key = expand(SECRET, shared, b'WebPush: info\0' + point(device) + sender, 32)
    plain = AESGCM(expand(salt, key, b'Content-Encoding: aes128gcm\0', 16)).decrypt(expand(salt, key, b'Content-Encoding: nonce\0', 12), body[21 + body[20]:], None)
    return json.loads(plain.rstrip(b'\0')[:-1])


def signed(header):
    """The claims of the sender, once its signature is found to be right."""
    parts = dict(part.strip().split('=', 1) for part in header.removeprefix('vapid ').split(','))
    head, claims, signature = parts['t'].split('.')
    raw = unb64(signature)
    ec.EllipticCurvePublicKey.from_encoded_point(ec.SECP256R1(), unb64(parts['k'])).verify(
        encode_dss_signature(int.from_bytes(raw[:32], 'big'), int.from_bytes(raw[32:], 'big')), f'{head}.{claims}'.encode(), ec.ECDSA(hashes.SHA256()))
    return parts['k'], json.loads(unb64(claims))


def relay(folder, got):
    subprocess.run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '2', '-subj', '/CN=localhost', '-addext', 'subjectAltName=DNS:localhost', '-addext', 'basicConstraints=critical,CA:FALSE', '-keyout', folder / 'key.pem', '-out', folder / 'cert.pem'], check=True, capture_output=True)

    class Relay(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            got.append((self.headers['Authorization'], self.rfile.read(int(self.headers['Content-Length']))))
            self.send_response(201)
            self.send_header('Content-Length', '0')
            self.end_headers()

        def log_message(self, *_):
            pass
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Relay)
    secure = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    secure.load_cert_chain(folder / 'cert.pem', folder / 'key.pem')
    server.socket = secure.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server.server_port


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    p.add_argument('--shots', type=Path)
    p.add_argument('--channel', help='use an installed browser, such as chrome')
    a = p.parse_args()
    failed, got = [], []

    def check(name, ok, detail=''):
        print('ok  ' if ok else 'FAIL', name, '' if ok else detail, flush=True)
        failed.extend([] if ok else [name])

    with tempfile.TemporaryDirectory(prefix='shnas-push-') as temp, sync_playwright() as pw:
        binary, root, port = a.binary.resolve(), Path(temp) / 'data', freeport()
        root.mkdir()
        endpoint = f'https://localhost:{relay(Path(temp), got)}/push/one'
        settings = {'NAS_PUSH_CA_FILE': str(Path(temp) / 'cert.pem'), 'NAS_PUBLIC_ORIGIN': 'https://nas.example.org', 'NAS_VAPID_PRIVATE_KEY': '', 'NAS_VAPID_SUBJECT': ''}
        serve = lambda: f.server(binary, root, a.web.resolve(), port, settings)
        with serve():
            pass
        with sqlite3.connect(root / '.shnas.db') as db:
            for key, name, role in ((ANN, 'ann', 'user'), (ROOT, 'root1', 'admin')):
                db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,?,?,1073741824,'active',?,0,0)", (key, name, role, f.verifier(), int(time.time())))
            db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
        db.close()
        (root / 'shared' / 'plans').mkdir(parents=True)
        (root / 'shared' / 'plans' / 'trip.txt').write_text('trip')
        device = ec.generate_private_key(ec.SECP256R1())

        def work():
            """One turn of the worker; what arrived, opened as the device would."""
            before = len(got)
            subprocess.run([binary, 'notification-worker-once'], env=f.environment(root, a.web.resolve(), port, settings), check=True, capture_output=True, timeout=60)
            return [opened(device, body) for _, body in got[before:]]

        # The small headless browser never shows a notification.
        browser = pw.chromium.launch(headless=True, channel=a.channel or 'chromium')
        with serve() as other:
            errors = []

            def signed_in(**more):
                context = browser.new_context(viewport={'width': 390, 'height': 844}, bypass_csp=True, **{'locale': 'ko-KR', **more})
                context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{ANN}','1')")
                page = context.new_page()
                page.set_default_timeout(20000)
                page.on('pageerror', lambda error: errors.append(str(error)))
                return context, page

            def settings_open(page):
                page.goto(f'http://127.0.0.1:{port}/')
                page.fill('#username', 'ann')
                page.fill('#password', f.PASSWORD)
                page.press('#password', 'Enter')
                page.wait_for_selector('#app:not(.hidden)')
                page.evaluate("loadTools().then(()=>document.querySelector('#notificationSettings').click())")
                page.wait_for_selector('#notificationForm')
            shot = lambda page, name: a.shots and page.screenshot(path=str(a.shots / f'push-{name}.png'))

            context, page = signed_in()
            context.grant_permissions(['notifications'], origin=f'http://127.0.0.1:{port}')
            context.add_init_script(SERVICE % (endpoint, endpoint, b64(point(device)), b64(SECRET)))
            settings_open(page)
            shot(page, 'before')
            page.click('#notifyPushEnable')
            page.wait_for_function("document.querySelector('#notifyPushState').textContent.includes('1')")
            page.wait_for_function("document.querySelector('#notificationForm').enabled.checked")
            shot(page, 'on')
            # The test message is asked for after both; wait until it is in the queue.
            for _ in range(100):
                with sqlite3.connect(f'file:{root}/.shnas.db?mode=ro', uri=True) as db:
                    queued = db.execute("SELECT count(*) FROM notification_events").fetchone()[0]
                db.close()
                if queued:
                    break
                time.sleep(.1)
            told = work()
            check('one press is enough: a first message arrives', [x['kind'] for x in told] == ['notification.test'], told)
            key, claims = signed(got[0][0]) if got else ('', {})
            check('the page and the push service see the same sender', bool(key) and unb64(key) == base64.b64decode(page.evaluate('pushKey')), key)
            check('whose contact is the address of this NAS', claims.get('sub') == 'https://nas.example.org' and claims.get('aud') == endpoint.removesuffix('/push/one'), claims)

            other.login('root1')
            status = other.request('POST', '/api/v2/comments', {'v': 1, 'scope': 'shared', 'path': 'plans/trip.txt', 'body': '@ann look'})
            mention = work()
            check('a mention names who, what and where', status[0] in (200, 201) and mention and mention[0]['facts']['author'] == 'root1' and mention[0]['facts']['name'] == 'trip.txt' and mention[0]['url'] == '/?page=files&scope=shared&path=plans', (status, mention))

            page.evaluate("navigator.serviceWorker.ready.then(()=>true)")
            line = context.new_cdp_session(page)
            found = []
            line.on('ServiceWorker.workerRegistrationUpdated', lambda event: found.extend(x['registrationId'] for x in event['registrations']))
            line.send('ServiceWorker.enable')
            page.wait_for_timeout(300)

            def shown(message):
                # A browser that is asked for its notices while it puts one up may forget that one, though it
                # was shown. So it is asked a little later, and told again: one tag is one notice.
                for _ in range(5):
                    line.send('ServiceWorker.deliverPushMessage', {'origin': f'http://127.0.0.1:{port}', 'registrationId': found[0], 'data': json.dumps(message)})
                    for _ in range(4):
                        page.wait_for_timeout(400)
                        # As a string, so that the promise is waited for once and not taken for a yes.
                        all_shown = page.evaluate("navigator.serviceWorker.ready.then(r=>r.getNotifications()).then(all=>all.map(n=>({title:n.title,body:n.body,tag:n.tag,url:n.data.url})))")
                        if any(n['tag'] == message['tag'] for n in all_shown):
                            return all_shown
                return []
            seen = shown(mention[0]) if mention else []
            check('the device tells it in its language', any((n['title'], n['body']) == ('root1님이 나를 불렀습니다', 'trip.txt') and n['url'] == mention[0]['url'] for n in seen), seen)
            pool = {'title': 'shNAS', 'body': 'x', 'kind': 'storage-pool.health', 'url': '//elsewhere.test/', 'lang': 'en', 'facts': {'pool': 'main', 'health': 'lost'}}
            seen = shown({**pool, 'tag': 'pool:1'})
            seen = shown({**pool, 'tag': 'pool:2', 'facts': {'pool': 'second', 'health': 'needs_disk'}})
            titles = sorted(n['title'] for n in seen if n['tag'].startswith('pool'))
            check('the language of the account goes first, and two pools are two notices', titles == ['main: storage is not responding', 'second: check the disks'], titles)
            check('a notice opens only this NAS', all(n['url'].startswith('/') and not n['url'].startswith('//') for n in seen), seen)
            seen = shown({'title': 'shNAS', 'body': 'Something new', 'tag': 'later', 'kind': 'from.a.later.version'})
            check('a kind it does not know is told in the words of the server', any(n['body'] == 'Something new' for n in seen), seen)

            page.evaluate("document.querySelector('#modal').close()")
            page.evaluate("window.stays=1;scope='shared';path='plans';loadFiles().then(()=>{openViewer(items[0]);scope='home';path=''})")
            page.wait_for_function("viewerOpen()")
            # What the service worker sends on a press: the page goes there without being loaded again.
            worker = context.service_workers[0]
            worker.evaluate("url=>self.clients.matchAll({type:'window'}).then(all=>all[0].postMessage({type:'open-place',url}))", mention[0]['url'])
            page.wait_for_function("scope==='shared'&&path==='plans'&&items.some(x=>x.name==='trip.txt')")
            check('a pressed notice leads to the folder, and what the page was doing goes on', page.evaluate('window.stays') == 1 and not page.evaluate('viewerOpen()'))
            page.evaluate("document.querySelector('#notificationSettings').click()")
            page.wait_for_selector('#notificationForm')
            page.wait_for_function("document.querySelector('#notifyPushState').textContent.includes('1')")
            page.click('#notifyPushRemove')
            page.wait_for_function("!document.querySelector('#notifyPushState').textContent.includes('1')")
            with sqlite3.connect(f'file:{root}/.shnas.db?mode=ro', uri=True) as db:
                left = db.execute('SELECT count(*) FROM push_subscriptions').fetchone()[0]
            db.close()
            page.wait_for_function("!document.querySelector('#notificationForm').enabled.checked")
            check('without a device the setting is off too, so nothing is lost unheard', left == 0 and other.request('GET', '/api/health')[0] == 200, left)
            context.close()

            context, page = signed_in(user_agent='Mozilla/5.0 (iPhone; CPU iPhone OS 26_1 like Mac OS X)')
            context.add_init_script('delete window.PushManager')
            settings_open(page)
            said = page.inner_text('#notifyPushFields')
            check('an iPhone in Safari is told the step before it', '홈 화면에 추가' in said and not page.is_visible('#notifyPushEnable'), said)
            shot(page, 'iphone')
            context.close()
            check('no script error', not errors, errors)
        browser.close()
    print('FAILED: ' + ', '.join(failed) if failed else 'all passed')
    return bool(failed)


if __name__ == '__main__':
    sys.exit(main())
