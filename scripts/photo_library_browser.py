#!/usr/bin/env python3
"""Photos that were put into folders behind the back of the web app are in "Photos", by the day they
were taken. Runs the real server and the real catalogue and media workers, and looks in a browser."""
import argparse, os, shutil, signal, sqlite3, struct, subprocess, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import gallery_viewer_browser as g
import r203_http_regression as f
from r205_recovery_http import freeport

ADMIN = 'a1b2c3d4-0000-4000-8000-000000000002'


def photo(shade, taken='', at=None):
    """A picture that says when and where it was taken, the way a camera writes it (EXIF in a PNG)."""
    picture = g.png(shade)
    if not taken:
        return picture
    parts = [(0x8769, struct.pack('<HHHII', 1, 0x9003, 2, 20, 0) + bytes(4), taken.encode() + b'\0')]
    if at:
        numbers = b''.join(struct.pack('<6I', int(abs(x)), 1, round(abs(x) % 1 * 60 * 10000), 10000, 0, 1) for x in at)
        north, east = b'NS'[at[0] < 0], b'EW'[at[1] < 0]
        parts.append((0x8825, struct.pack('<HHHIBxxx', 4, 1, 2, 2, north) + struct.pack('<HHII', 2, 5, 3, 0) + struct.pack('<HHIBxxx', 3, 2, 2, east) + struct.pack('<HHII', 4, 5, 3, 24) + bytes(4), numbers))
    front = 8 + 2 + 12 * len(parts) + 4
    head, rest = b'II*\0' + struct.pack('<IH', 8, len(parts)), b''
    for tag, entries, content in parts:
        start = front + len(rest)
        head += struct.pack('<HHII', tag, 4, 1, start)
        # What does not fit into an entry lies behind the block; the entries so far count from there.
        fixed = bytearray(entries)
        for entry in range(2, len(entries) - 4, 12):
            kind, count, value = struct.unpack_from('<HII', fixed, entry + 2)
            if kind == 5 or count > 4:
                struct.pack_into('<I', fixed, entry + 8, start + len(entries) + value)
        rest += bytes(fixed) + content + bytes(len(content) % 2)
    tiff = head + bytes(4) + rest
    at = picture.index(b'IDAT') - 4
    return picture[:at] + struct.pack('>I', len(tiff)) + b'eXIf' + tiff + struct.pack('>I', g.zlib.crc32(b'eXIf' + tiff)) + picture[at:]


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

    with tempfile.TemporaryDirectory(prefix='shnas-photos-') as temp, sync_playwright() as pw:
        web, root, port, binary = Path(temp) / 'web', Path(temp) / 'data', freeport(), a.binary.resolve()
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        root.mkdir()
        with f.server(binary, root, web, port):
            pass
        home = root / 'homes' / g.USER
        files = {
            'old/first.png': photo(10, '2019:03:02 09:00:00', (48.8584, 2.2945)), 'trip/noon.png': photo(20, '2024:08:15 12:00:00', (33.4996, 126.5312)),
            'trip/evening.png': photo(30, '2024:08:15 20:00:00', (33.4589, 126.9425)), 'trip/next.png': photo(40, '2024:08:16 07:00:00'),
            'chat/KakaoTalk_20230512_153012345.png': photo(50), 'note.txt': b'hello',
        }
        for name, content in files.items():
            (home / name).parent.mkdir(parents=True, exist_ok=True)
            (home / name).write_bytes(content)
        (root / 'shared/party.png').write_bytes(photo(60, '2022:01:01 00:30:00'))
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
            db.execute("UPDATE feature_flags SET enabled=1 WHERE name='media'")
            for user, name, role in ((g.USER, 'ann', 'user'), (ADMIN, 'boss', 'admin')):
                db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,?,?,1073741824,'active',?,0,0)", (user, name, role, f.verifier(), int(time.time())))
        db.close()
        env = {k: v for k, v in os.environ.items() if not k.startswith(('NAS_', 'COMPOSE_'))}
        env |= {'NAS_ROOT': str(root), 'NAS_DB': str(root / '.shnas.db'), 'NAS_STATIC': str(web), 'NAS_SECRET': f.SECRET, 'NAS_TOTAL_QUOTA_BYTES': '0', 'NAS_WORKER_MODE': '1', 'TZ': 'Asia/Seoul'}
        with f.server(binary, root, web, port):
            with (Path(temp) / 'workers.log').open('wb') as log:
                workers = [subprocess.Popen([str(binary), role], env=env | {'NAS_WORKER_ID': role}, stdout=log, stderr=log, start_new_session=True) for role in ('catalog-worker', 'media-worker')]
            try:
                def indexed():
                    with sqlite3.connect(f'file:{root}/.shnas.db?mode=ro', uri=True) as db:
                        return db.execute('SELECT count(*) FROM media_assets WHERE captured_at IS NOT NULL').fetchone()[0]
                started = time.monotonic()
                while indexed() < 6 and time.monotonic() - started < 60:
                    time.sleep(.2)
                check('the workers find every photo without an upload', indexed() == 6, (indexed(), (Path(temp) / 'workers.log').read_text()[-2000:]))
                browser = pw.chromium.launch(headless=True, channel=a.channel)
                for width, height, touch in ((1280, 900, False), (390, 844, True)):
                    context = browser.new_context(viewport={'width': width, 'height': height}, has_touch=touch, is_mobile=touch, locale='ko-KR', timezone_id='Asia/Seoul', service_workers='block', bypass_csp=True)
                    page, errors, label = context.new_page(), [], f'{width}px'
                    page.set_default_timeout(12000)
                    page.on('pageerror', lambda error: errors.append(str(error)))
                    shot = lambda name: a.shots and page.screenshot(path=str(a.shots / f'photos-{width}-{name}.png'))
                    listed = lambda: page.eval_on_selector_all('#fileList .media-card[data-media-path], #fileList .gallery-day', "n=>n.map(x=>x.dataset.mediaPath||'# '+x.textContent.replace(/[()]/g,''))")
                    shown = lambda count: page.wait_for_function("n=>document.querySelectorAll('#fileList .media-card[data-media-path]').length===n", arg=count)
                    page.goto(f'http://127.0.0.1:{port}/')
                    page.fill('#loginForm [name=username]', 'ann')
                    page.fill('#loginForm [name=password]', f.PASSWORD)
                    page.press('#loginForm [name=password]', 'Enter')
                    page.wait_for_selector('#app:not(.hidden)')
                    page.wait_for_function("items.some(x=>x.name==='trip')")
                    page.add_style_tag(content='#toast{display:none!important}')
                    page.evaluate("document.querySelector('dialog[open]')?.close()")

                    photos = page.locator('.bottom [data-photos]' if touch else '#rail [data-photos]')
                    files_button = page.locator('.bottom [data-page=files]' if touch else '#rail [data-page=files]')
                    photos.click()
                    shown(5)
                    check(f'{label}: photos of all folders, by the day they were taken', listed() == [
                        '# 2024년 8월 16일 금', 'trip/next.png', '# 2024년 8월 15일 목', 'trip/evening.png', 'trip/noon.png',
                        '# 2023년 5월 12일 금', 'chat/KakaoTalk_20230512_153012345.png', '# 2019년 3월 2일 토', 'old/first.png'], listed())
                    check(f'{label}: the menu and the title say so', photos.get_attribute('aria-current') == 'page' and files_button.get_attribute('aria-current') == 'false' and page.locator('#title').text_content() == '사진')
                    page.wait_for_selector('#galleryMonth:not([hidden])')
                    check(f'{label}: the bar counts them', page.locator('.gallery-bar>strong').text_content() == '사진·동영상 5개')
                    shot('all')
                    check(f'{label}: nothing is wider than the screen', page.evaluate('document.documentElement.scrollWidth<=innerWidth'))
                    page.select_option('#galleryMonth', '2023-05')
                    shown(2)
                    check(f'{label}: a month is one choice away', listed()[1] == 'chat/KakaoTalk_20230512_153012345.png' and page.locator('#galleryMonth').input_value() == '2023-05', listed())
                    page.select_option('#galleryMonth', '')
                    shown(5)

                    page.reload()
                    shown(5)
                    check(f'{label}: loading the page again stays in the photos', 'page=photos' in page.url)
                    page.click('#scope-shared')
                    shown(1)
                    check(f'{label}: the photos of another space', listed() == ['# 2022년 1월 1일 토', 'party.png'], listed())
                    page.click('#scope-home')
                    shown(5)

                    page.evaluate("actions({name:'noon.png',path:'trip/noon.png',type:'image/png',directory:false},document.querySelector('.media-card[data-media-path=\"trip/noon.png\"]'))")
                    page.click('#showFolder')
                    page.wait_for_function("path==='trip'&&items.length===3")
                    check(f'{label}: from a photo to its folder', page.locator('.file-row').count() == 3 and files_button.get_attribute('aria-current') == 'page', page.url)
                    photos.click()
                    shown(5)
                    files_button.click()
                    page.wait_for_function("!gallery&&document.querySelector('#title').textContent!=='사진'")
                    check(f'{label}: and back to the files', page.locator('#galleryMonth').count() == 0)
                    page.go_back()
                    shown(5)
                    check(f'{label}: the back button returns to the photos', photos.get_attribute('aria-current') == 'page')

                    # Places: the cities without a map service, one with its photos, and back.
                    busy = []

                    def at_first(route):
                        busy.append(route.request.url)
                        route.fulfill(status=503, body='') if len(busy) == 1 else route.continue_()
                    answers = []
                    page.on('response', lambda reply: answers.append((round(time.monotonic(), 1), reply.status, reply.url.split('?')[1][-60:])) if '/files/thumbnail' in reply.url else None)
                    page.route('**/api/v2/files/thumbnail?**', at_first)
                    page.click('#photoPlaces')
                    page.wait_for_selector('.place-card')
                    cities = page.eval_on_selector_all('.place-about', 'n=>n.map(x=>x.innerText.replace(/\\s*\\n\\s*/g," / "))')
                    check(f'{label}: the places photos were taken in', cities == ['제주 / 대한민국 · 2개', '파리 / 프랑스 · 1개'], cities)
                    try:
                        page.wait_for_function("[...document.querySelectorAll('.place-picture img')].filter(x=>x.complete&&x.naturalWidth).length===2")
                    except Exception:
                        print('asked', busy, 'answered', answers, 'now', round(time.monotonic(), 1), 'pictures', page.eval_on_selector_all('.place-picture', 'n=>n.map(x=>x.innerHTML)'), flush=True)
                        raise
                    check(f'{label}: a picture that was not ready comes a moment later', len(busy) == 3, busy)
                    page.unroute('**/api/v2/files/thumbnail?**')
                    shot('places')
                    check(f'{label}: the places fit', page.evaluate("(x=>x.scrollWidth<=x.clientWidth)(document.querySelector('dialog[open]'))"))
                    page.click('.place-card:has-text("제주")')
                    shown(2)
                    check(f'{label}: the photos of one place', [x for x in listed() if x[0] != '#'] == ['trip/evening.png', 'trip/noon.png'], listed())
                    page.wait_for_function("document.querySelector('.gallery-bar>strong').textContent==='사진·동영상 2개'")
                    page.wait_for_function("document.querySelector('#photoPlaces').textContent==='제주'&&document.querySelector('#photoPlaces').getAttribute('aria-pressed')==='true'")
                    shot('place')
                    page.click('.album-chip:has-text("전체")')
                    shown(5)

                    # Albums: choose photos, put them into a new album, look at it, take one out, delete it.
                    chips = lambda: page.eval_on_selector_all('.album-row .album-chip', 'n=>n.map(x=>x.textContent)')
                    card = lambda name: page.locator(f'.media-card[data-media-path="{name}"]')
                    page.click('#pickPhotos')
                    card('trip/noon.png').click()
                    card('old/first.png').click()
                    check(f'{label}: a click chooses a photo', page.locator('.picker-tools strong').text_content() == '2장 선택' and page.locator('.media-card[aria-pressed=true]').count() == 2 and page.locator('dialog[open]').count() == 0)
                    top = page.evaluate("()=>{const main=document.querySelector('.picker-tools');scrollTo(0,99999);const r=main.getBoundingClientRect();scrollTo(0,0);return r.top>=0&&r.bottom<=innerHeight;}")
                    check(f'{label}: the tools stay in sight and fit', top and page.evaluate('document.documentElement.scrollWidth<=innerWidth'))
                    shot('choose')
                    page.click('.picker-tools button:has-text("앨범에 넣기")')
                    page.click('#albumChoices button:has-text("새 앨범")')
                    page.fill('#albumName input', '제주 여행')
                    shot('name')
                    page.click('#albumName button[type=submit]')
                    page.wait_for_function("[...document.querySelectorAll('.album-chip')].some(x=>x.textContent==='제주 여행 2')&&!document.querySelector('dialog[open]')")
                    check(f'{label}: the new album is in the row', chips() == ['전체', '장소', '제주 여행 2', '+ 새 앨범'] and page.locator('dialog[open]').count() == 0, chips())
                    page.click('.album-chip:has-text("제주 여행")')
                    shown(2)
                    check(f'{label}: an album shows its photos', [x for x in listed() if x[0] != '#'] == ['trip/noon.png', 'old/first.png'], listed())
                    page.wait_for_function("document.querySelector('.gallery-bar>strong').textContent==='사진·동영상 2개'")
                    shot('album')
                    page.click('#pickPhotos')
                    card('old/first.png').click()
                    page.click('.picker-tools button:has-text("앨범에서 빼기")')
                    shown(1)
                    page.click('.album-manage button:has-text("이름 변경")')
                    page.fill('#albumName input', '제주')
                    page.click('#albumName button[type=submit]')
                    page.wait_for_function("[...document.querySelectorAll('.album-chip')].some(x=>x.textContent==='제주 1')")
                    page.click('#scope-shared')
                    shown(1)
                    check(f'{label}: another space has its own albums', chips() == ['전체', '+ 새 앨범'], chips())
                    page.click('#scope-home')
                    shown(5)
                    page.click('.album-chip:has-text("제주")')
                    shown(1)
                    page.click('.album-manage button:has-text("앨범 삭제")')
                    shot('delete')
                    page.locator('dialog[open] button.danger, dialog[open] button.lime').last.click()
                    shown(5)
                    page.wait_for_function("![...document.querySelectorAll('.album-chip')].some(x=>x.textContent.startsWith('제주'))")
                    check(f'{label}: deleting an album keeps the photos', chips() == ['전체', '장소', '+ 새 앨범'], chips())
                    check(f'{label}: no script error', not errors, errors)
                    context.close()
                browser.close()
            finally:
                for worker in workers:
                    if worker.poll() is None:
                        os.killpg(worker.pid, signal.SIGTERM)
                        worker.wait(timeout=20)
    print('FAILED: ' + ', '.join(failed) if failed else 'all passed')
    return bool(failed)


if __name__ == '__main__':
    sys.exit(main())
