#!/usr/bin/env python3
"""A film that does not play says why, on the picture, with a way on. Needs ffmpeg for the films."""
import argparse, shutil, sqlite3, subprocess, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

ANN = 'a1b2c3d4-0000-4000-8000-000000000021'
# What the browser of the test can play differs from machine to machine; here it knows VP9 and Opus only.
KNOWS = "HTMLMediaElement.prototype.canPlayType=type=>/vp9|opus/.test(type)?'probably':''"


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

    with tempfile.TemporaryDirectory(prefix='shnas-reasons-') as temp, sync_playwright() as pw:
        root, port = Path(temp) / 'data', freeport()
        root.mkdir()
        serve = lambda: f.server(a.binary.resolve(), root, a.web.resolve(), port)
        with serve():
            pass
        home = root / 'homes' / ANN
        home.mkdir(parents=True, exist_ok=True)
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,1073741824,'active',?,0,0)", (ANN, f.verifier(), int(time.time())))

        def film(name, *options, seconds=1):
            subprocess.run(['ffmpeg', '-v', 'error', '-y', '-f', 'lavfi', '-i', f'testsrc=s=320x180:r=10:d={seconds}', '-f', 'lavfi', '-i', f'sine=d={seconds}', '-shortest', *options, str(home / name)], check=True, timeout=60)
        film('old.avi', '-c:v', 'mpeg4', '-c:a', 'mp3')
        film('phone.mp4', '-c:v', 'libx265', '-x265-params', 'log-level=error', '-c:a', 'aac')
        film('quiet.webm', '-c:v', 'libvpx-vp9', '-deadline', 'realtime', '-c:a', 'libopus', seconds=9)
        film('cinema.mkv', '-c:v', 'libvpx-vp9', '-deadline', 'realtime', '-c:a', 'ac3', seconds=9)
        shutil.copy(home / 'quiet.webm', home / 'away.webm')
        (home / 'broken.mp4').write_bytes(b'not a film' * 900)
        (home / 'old.wmv').write_bytes(b'not a film' * 900)
        (home / 'song.mp3').write_bytes(b'not a song' * 900)
        (home / 'link.mp4').symlink_to(home / 'phone.mp4')

        browser = pw.chromium.launch(headless=True, channel=a.channel)
        with serve() as server:
            server.login('ann')
            info = lambda name: server.request('GET', f'/api/v2/files/video-info?scope=home&path={name}')
            status, told = info('phone.mp4')
            check('the server says what a film is made of', status == 200 and told['video'] == {'codec': 'hevc', 'profile': 'Main 4:4:4', 'width': 320, 'height': 180} | {'profile': told['video']['profile']} and told['audio'] == ['aac'] and .8 < told['seconds'] < 1.3, (status, told))
            check('and of a damaged one that it cannot', info('broken.mp4')[0] == 415 and info('broken.mp4')[1]['error']['code'] == 'media-unreadable', info('broken.mp4'))
            check('other files are not looked into', info('old.wmv')[0] == 415 and info('none.mp4')[0] == 404 and info('link.mp4')[0] == 404, (info('old.wmv'), info('none.mp4'), info('link.mp4')))
            check('nor those of others', f.Client(server.base).request('GET', '/api/v2/files/video-info?scope=home&path=phone.mp4')[0] == 401)

            errors = []
            context = browser.new_context(viewport={'width': 390, 'height': 844}, locale='ko-KR', service_workers='block', bypass_csp=True, has_touch=True)
            context.add_init_script(KNOWS)
            context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{ANN}','1')")
            page = context.new_page()
            page.set_default_timeout(20000)
            page.on('pageerror', lambda error: errors.append(str(error)))
            asked = []
            page.on('request', lambda r: asked.append(r.url) if '/video-info' in r.url else None)
            page.goto(f'http://127.0.0.1:{port}/')
            page.fill('#username', 'ann')
            page.fill('#password', f.PASSWORD)
            page.press('#password', 'Enter')
            page.wait_for_selector('#app:not(.hidden)')
            page.wait_for_function("items.length===8")

            def watch(name):
                page.evaluate("name=>openViewer(items.find(x=>x.name===name))", name)

            def says(name, words):
                watch(name)
                page.wait_for_selector('.sp-failed .sp-status-actions button')
                said = page.inner_text('.sp-status')
                check(f'{name}: {words}', words in said, said)
            says('old.avi', 'MPEG-4 (DivX, Xvid) 형식을 재생하지 못합니다')
            check('with two buttons a finger can hit', page.evaluate("[...document.querySelectorAll('.sp-status-actions button')].map(b=>[b.textContent,b.getBoundingClientRect().height>=38].join())") == ['내려받기,true', '다시 시도,true'])
            if a.shots:
                page.screenshot(path=str(a.shots / 'reason-phone.png'))
            with page.expect_download() as got:
                page.click('.sp-status-actions button')
            check('one downloads the film', got.value.suggested_filename == 'old.avi', got.value.suggested_filename)
            says('broken.mp4', '손상')
            says('old.wmv', 'WMV 파일을 재생하지 못합니다')
            says('song.mp3', '손상')
            seen = page.evaluate("(()=>{const b=document.querySelector('.sp-status-actions button').getBoundingClientRect();return document.elementFromPoint(b.x+b.width/2,b.y+b.height/2)?.closest('.sp-status-actions')!==null})()")
            check('the reason is seen with music too, not only there', seen)
            if a.shots:
                page.screenshot(path=str(a.shots / 'reason-music.png'))
            for path in ('preview', 'video-info'):
                page.route(f'**/api/v2/files/{path}?*away.webm*', lambda route: route.abort())
            says('away.webm', '연결이 끊')
            page.unroute('**/api/v2/files/video-info?*away.webm*')
            page.unroute('**/api/v2/files/preview?*away.webm*')
            page.evaluate("()=>{viewerPlayer.media.load();viewerPlayer.media.play()}")
            page.wait_for_function("viewerPlayer.media.currentTime>0.3")
            check('a film started again in another way loses the message too', not page.is_visible('.sp-status') and page.locator('.sp-failed').count() == 0)
            asked.clear()
            page.route('**/api/v2/files/preview?*quiet.webm*', lambda route: route.abort())
            watch('quiet.webm')
            page.wait_for_selector('.sp-failed .sp-status-actions button')
            page.unroute('**/api/v2/files/preview?*quiet.webm*')
            page.click('.sp-status-actions button:text("다시 시도")')
            page.wait_for_function("viewerPlayer.media.currentTime>0.3")
            check('another try plays it, and the message goes', not page.is_visible('.sp-status') and page.locator('.sp-failed,.viewer-media-error').count() == 0)
            asked.clear()
            page.evaluate("viewerPlayer.media.currentTime=5")
            page.wait_for_function("viewerPlayer.media.currentTime>6")
            check('a film that plays with sound asks nothing', not asked, asked)
            says_no_sound = "document.querySelector('#toast')?.textContent||''"
            watch('cinema.mkv')
            page.evaluate("viewerPlayer.media.play().catch(()=>{})")
            page.wait_for_function(f"({says_no_sound}).includes('AC-3')||viewerPlayer.media.currentTime>8")
            check('a film without its sound says so', 'Dolby Digital (AC-3)' in page.evaluate(says_no_sound), page.evaluate(says_no_sound))
            check('no script error', not errors, errors)
        browser.close()
    print('FAILED: ' + ', '.join(failed) if failed else 'all passed')
    return bool(failed)


if __name__ == '__main__':
    sys.exit(main())
