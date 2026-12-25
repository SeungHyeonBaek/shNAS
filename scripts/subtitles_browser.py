#!/usr/bin/env python3
"""Subtitles beside a film come up by themselves, in the encodings and forms people have. Needs ffmpeg for the film."""
import argparse, shutil, sqlite3, subprocess, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

ANN = 'a1b2c3d4-0000-4000-8000-000000000051'
SMI = '<SAMI><BODY>\r\n<SYNC Start=0><P Class=ENCC>Hello\r\n<SYNC Start=0><P Class=KRCC>안녕하세요<br>둘째 줄\r\n<SYNC Start=8000><P Class=KRCC>&nbsp;\r\n</BODY></SAMI>'
SRT = '1\n00:00:00,000 --> 00:00:08,000\n{}\n'
SHOWN = """[...viewerPlayer.media.textTracks].filter(t=>t.mode==='showing').map(t=>document.querySelector('.sp-caption-track').selectedOptions[0].textContent+'|'+[...(t.cues||[])].map(c=>c.text).join())"""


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

    with tempfile.TemporaryDirectory(prefix='shnas-subtitles-') as temp, sync_playwright() as pw:
        root, port = Path(temp) / 'data', freeport()
        root.mkdir()
        serve = lambda: f.server(a.binary.resolve(), root, a.web.resolve(), port)
        with serve():
            pass
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,1073741824,'active',?,0,0)", (ANN, f.verifier(), int(time.time())))
        db.close()
        films = root / 'homes' / ANN / 'films'
        films.mkdir(parents=True)
        subprocess.run(['ffmpeg', '-v', 'error', '-y', '-f', 'lavfi', '-i', 'testsrc=s=320x180:r=10:d=9', '-c:v', 'libvpx-vp9', '-deadline', 'realtime', str(films / '영화.webm')], check=True, timeout=60)
        shutil.copy(films / '영화.webm', films / 'plain.webm')
        shutil.copy(films / '영화.webm', films / 'bad.webm')
        (films / '영화.smi').write_bytes(SMI.encode('cp949'))
        (films / '영화.en.srt').write_text(SRT.format('In English'))
        (films / '영화 2.srt').write_text(SRT.format('of another film'))
        (films / 'plain.2.srt').write_text(SRT.format('of part two'))
        (films / 'bad.srt').write_bytes(b'\xff\xff\xff not text')

        browser = pw.chromium.launch(headless=True, channel=a.channel)
        with serve() as server:
            server.login('ann')
            status, told = server.request('GET', '/api/v2/files/subtitles?scope=home&path=films/%EC%98%81%ED%99%94.webm')
            check('the server names what is beside the film', status == 200 and told['subtitles'] == [{'name': '영화.smi', 'words': ''}, {'name': '영화.en.srt', 'words': 'en'}], (status, told))
            check('and nothing to those who are not signed in', f.Client(server.base).request('GET', '/api/v2/files/subtitles?scope=home&path=films/plain.webm')[0] == 401)
            check('nor for what is not a file', [server.request('GET', '/api/v2/files/subtitles?scope=home&path=' + x)[0] for x in ('films', 'films/none.webm')] == [404, 404])

            errors = []
            context = browser.new_context(viewport={'width': 390, 'height': 844}, locale='ko-KR', service_workers='block', bypass_csp=True, has_touch=True)
            context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{ANN}','1')")
            page = context.new_page()
            page.set_default_timeout(20000)
            page.on('pageerror', lambda error: errors.append(str(error)))
            page.goto(f'http://127.0.0.1:{port}/?page=files&scope=home&path=films')
            page.fill('#username', 'ann')
            page.fill('#password', f.PASSWORD)
            page.press('#password', 'Enter')
            page.wait_for_function("items.length===8")

            def watch(name):
                page.evaluate("name=>openViewer(items.find(x=>x.name===name))", name)
                page.wait_for_function("name=>viewerPlayer?.root.isConnected&&document.querySelector('.sp-caption-track')&&viewerPlayer.media.readyState>=2&&viewerPlayer.media.currentSrc.includes(encodeURIComponent(name))", arg=name)
                page.wait_for_load_state('networkidle')

            def leave():
                page.evaluate("closeViewer()")
                page.wait_for_function("!viewerOpen()")
            watch('영화.webm')
            page.wait_for_function(f"{SHOWN}.join().includes('안녕')")
            shown = page.evaluate(SHOWN)
            check('the subtitles come up by themselves, in the encoding of old Korean files', shown == ['자막 파일 · SMI · 한국어|안녕하세요\n둘째 줄'], shown)
            page.evaluate("viewerPlayer.media.muted=true;void viewerPlayer.media.play().catch(()=>{})")
            page.wait_for_function("viewerPlayer.media.textTracks[0].activeCues.length===1")
            a.shots and page.screenshot(path=str(a.shots / 'playing.png'))
            page.evaluate("viewerPlayer.media.pause()")
            line = page.evaluate("viewerPlayer.media.textTracks[0].cues[0].line")
            check('and are right below the picture while it plays upright', 60 < line < 70, line)
            page.evaluate("document.querySelector('.sp-settings').hidden=false")
            choices = page.eval_on_selector_all('.sp-caption-track option', 'n=>n.map(x=>x.textContent)')
            check('each language and file can be chosen', choices == ['끄기', '자막 파일 · SMI · 한국어', 'en · SRT', '자막 파일 · SMI · English'], choices)
            a.shots and page.screenshot(path=str(a.shots / 'subtitles.png'))
            page.select_option('.sp-caption-track', label='en · SRT')
            page.wait_for_function(f"{SHOWN}.join().includes('In English')")
            check('another file is read when it is chosen', len(page.evaluate(SHOWN)) == 1, page.evaluate(SHOWN))
            page.select_option('.sp-caption-track', label='자막 파일 · SMI · English')
            page.wait_for_function(f"{SHOWN}.join().includes('Hello')")
            page.fill('.sp-caption-offset', '1')
            page.press('.sp-caption-offset', 'Tab')
            check('and its timing can be moved', page.evaluate("[...viewerPlayer.media.textTracks].find(t=>t.mode==='showing').cues[0].startTime") == 1)
            page.select_option('.sp-caption-track', label='en · SRT')
            page.select_option('.sp-caption-encoding', 'utf-8')
            check('the encoding is for what is shown', 'In English' in page.evaluate(SHOWN)[0], page.evaluate(SHOWN))
            page.select_option('.sp-caption-size', '200')
            page.evaluate("document.querySelector('.sp-settings').hidden=true;viewerPlayer.media.currentTime=1;void viewerPlayer.media.play().catch(()=>{})")
            page.wait_for_function("[...viewerPlayer.media.textTracks].some(t=>t.mode==='showing'&&t.activeCues.length)")
            a.shots and page.screenshot(path=str(a.shots / 'large.png'))
            page.evaluate("viewerPlayer.media.pause();document.querySelector('.sp-settings').hidden=false")
            ruled = page.evaluate("getComputedStyle(viewerPlayer.media).getPropertyValue('--subtitle-size')+[...document.styleSheets].flatMap(x=>[...x.cssRules]).filter(x=>x.selectorText?.includes('::cue')).map(x=>x.style.fontSize)")
            check('and so is the size', ruled == '2calc(20px * var(--subtitle-size,1))' or ruled.replace(' ', '') == '2calc(20px*var(--subtitle-size,1))', ruled)
            page.select_option('.sp-caption-track', label='끄기')
            leave()
            watch('영화.webm')
            page.wait_for_function("document.querySelectorAll('.sp-caption-track option').length>=3")
            check('who turned them off keeps them off', page.evaluate(SHOWN) == [], page.evaluate(SHOWN))
            page.evaluate("document.querySelector('.sp-settings').hidden=false")
            page.select_option('.sp-caption-track', label='자막 파일 · SMI')
            page.wait_for_function(f"{SHOWN}.join().includes('안녕')")
            leave()
            watch('plain.webm')
            page.wait_for_function("document.querySelectorAll('.sp-caption-track option').length===2")
            check('what may be of another film is offered, not shown', page.evaluate(SHOWN) == [], page.evaluate(SHOWN))
            leave()
            watch('bad.webm')
            page.wait_for_function("document.body.innerText.includes('bad.srt')")
            check('one that cannot be read is told by name, and the film plays', page.evaluate("viewerPlayer.media.error===null") and page.evaluate(SHOWN) == [])
            page.set_input_files('.sp-subtitle-file', str(films / '영화.smi'))
            page.wait_for_function(f"{SHOWN}.join().includes('안녕')")
            page.evaluate("document.querySelector('.sp-settings').hidden=false")
            page.select_option('.sp-caption-track', label='끄기')
            page.set_input_files('.sp-subtitle-file', str(films / '영화.en.srt'))
            page.wait_for_function(f"{SHOWN}.join().includes('In English')")
            check('a second one takes the place of the first', '안녕' not in page.evaluate(SHOWN)[0], page.evaluate(SHOWN))
            check('a file of this device can still be opened', page.evaluate(SHOWN)[0].startswith('직접 연 자막'), page.evaluate(SHOWN))
            check('no script error', not errors, errors)
        browser.close()
    print('FAILED: ' + ', '.join(failed) if failed else 'all passed')
    return bool(failed)


if __name__ == '__main__':
    sys.exit(main())
