#!/usr/bin/env python3
"""Files and links go to another app of the device through its share sheet. The sheet itself is played here."""
import argparse, sqlite3, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

ANN = 'a1b2c3d4-0000-4000-8000-000000000061'
# What Chrome does: it says yes to every file, refuses some at the end, and wants a fresh press when the one before is too long ago.
SHEET = '''window.sent=[];window.tooLate=false;window.cancels=false;window.refuses=false
navigator.canShare=data=>!!data.files?.length
navigator.share=async data=>{if(window.refuses)throw new DOMException('Permission denied','NotAllowedError');if(window.tooLate){window.tooLate=false;throw new DOMException('late','NotAllowedError')}if(window.cancels)throw new DOMException('no','AbortError');
 window.sent.push({url:data.url||'',files:await Promise.all((data.files||[]).map(async x=>[x.name,x.type,await x.text()]))})}'''

PHONE = 'Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36'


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

    with tempfile.TemporaryDirectory(prefix='shnas-send-') as temp, sync_playwright() as pw:
        root, port = Path(temp) / 'data', freeport()
        root.mkdir()
        serve = lambda: f.server(a.binary.resolve(), root, a.web.resolve(), port)
        with serve():
            pass
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,1073741824,'active',?,0,0)", (ANN, f.verifier(), int(time.time())))
        db.close()
        home = root / 'homes' / ANN
        (home / 'folder').mkdir(parents=True)
        for name in ('one.txt', 'two & 둘.txt', 'tool.exe'):
            (home / name).write_text('text of ' + name)
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        with serve():
            errors = []

            def signed_in(sheet):
                context = browser.new_context(viewport={'width': 390, 'height': 844}, locale='ko-KR', service_workers='block', bypass_csp=True, has_touch=True, user_agent=PHONE)
                context.add_init_script(sheet)
                context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{ANN}','1')")
                page = context.new_page()
                page.set_default_timeout(20000)
                page.on('pageerror', lambda error: errors.append(str(error)))
                page.goto(f'http://127.0.0.1:{port}/')
                page.fill('#username', 'ann')
                page.fill('#password', f.PASSWORD)
                page.press('#password', 'Enter')
                page.wait_for_function("items.length===4")
                return page

            def menu(name):
                page.evaluate("closeRowMenu()")
                page.click(f'.file-row[data-path="{name}"] .more')
                page.wait_for_selector('.row-menu-items')
            page = signed_in(SHEET)
            menu('tool.exe')
            check('what the device does not take is not offered', page.locator('#send').count() == 0)
            menu('folder')
            check('nor a folder', page.locator('#send').count() == 0)
            menu('one.txt')
            a.shots and page.screenshot(path=str(a.shots / 'send-menu.png'))
            page.click('#send')
            page.wait_for_function("sent.length===1&&!document.querySelector('.send-dialog')")
            check('one file goes with its name, kind and content', page.evaluate('sent[0].files') == [['one.txt', 'text/plain', 'text of one.txt']], page.evaluate('sent'))
            page.evaluate('window.tooLate=true')
            for name in ('one.txt', 'two & 둘.txt'):
                page.check(f'.file-row[data-path="{name}"] .file-select input', force=True)
            page.wait_for_selector('#sendSelected:not([hidden])')
            check('the bar of chosen files fits the phone', page.evaluate('document.documentElement.scrollWidth<=innerWidth'))
            a.shots and page.screenshot(path=str(a.shots / 'send-bar.png'))
            page.click('#sendSelected')
            page.wait_for_selector('.send-dialog .lime:not([hidden])')
            a.shots and page.screenshot(path=str(a.shots / 'send-again.png'))
            page.click('.send-dialog .lime')
            page.wait_for_function("sent.length===2&&!document.querySelector('.send-dialog')")
            check('a press that is too long ago is asked for again, and several go together', [x[0] for x in page.evaluate('sent[1].files')] == ['one.txt', 'two & 둘.txt'], page.evaluate('sent[1]'))
            page.evaluate('window.refuses=true')
            page.click('#sendSelected')
            page.click('.send-dialog .lime:not([hidden])')
            page.wait_for_function("document.querySelector('.send-dialog .lime').hidden")
            check('a refusal after a fresh press is told, not asked for again', '넘기지 못합니다' in page.inner_text('.send-dialog p'), page.inner_text('.send-dialog p'))
            page.click('.send-dialog button')
            page.evaluate('window.refuses=false')
            kinds = page.evaluate("['a.JPG','a.m4v','a.mp3','a.docx','a.heic','a.zip','a.mov','a','a.svg','a.weba'].map(name=>sendKind({name,type:'x/y'}))")
            check('the kinds are those Chrome passes on', kinds == ['image/jpeg', 'video/mp4', 'audio/mpeg', '', '', '', '', '', 'image/svg+xml', 'audio/webm'], kinds)
            check('and no more than it takes', page.evaluate("[sendable(Array(10).fill({name:'a.txt',size:1})),sendable(Array(11).fill({name:'a.txt',size:1})),sendable([{name:'a.mp4',size:6e7}])]") == [True, False, False])
            page.evaluate("tooLate=true;sendFiles([items.find(x=>x.name==='one.txt')])")
            page.wait_for_selector('.send-dialog .lime:not([hidden])')
            page.evaluate("ShNASSend.stop()")
            check('it goes with the session', page.locator('.send-dialog').count() == 0)
            page.check('.file-row[data-path="tool.exe"] .file-select input', force=True)
            page.wait_for_selector('#sendSelected', state='hidden')
            check('one that cannot go takes the button away', True)
            page.evaluate("selected.clear();loadFiles()")
            page.evaluate('window.cancels=true')
            menu('one.txt')
            page.click('#send')
            page.wait_for_function("!document.querySelector('.send-dialog')")
            check('closing the sheet is not an error', len(page.evaluate('sent')) == 2 and page.evaluate("!document.querySelector('.toast.bad')"))
            page.evaluate('window.cancels=false')
            page.route('**/api/v2/files/download?*', lambda route: route.fulfill(status=404, content_type='application/json', body='{"error":{"code":"not-found"}}'))
            menu('one.txt')
            page.click('#send')
            page.wait_for_function("document.querySelector('.send-dialog progress')?.hidden")
            said = page.inner_text('.send-dialog p')
            check('a file that is gone is told', len(said) > 5 and '가져오는' not in said, said)
            page.click('.send-dialog button')
            page.unroute('**/api/v2/files/download?*')
            menu('one.txt')
            page.click('#share')
            page.click('#shareForm button.lime')
            page.click('#shareItems button:has-text("보내기")')
            page.wait_for_function('sent.length===3')
            address = page.evaluate('sent[2].url')
            check('a link can be handed on as well', address.startswith(f'http://127.0.0.1:{port}/s/'), address)
            page.context.close()

            page = signed_in('delete Navigator.prototype.share;delete Navigator.prototype.canShare')
            menu('one.txt')
            check('a browser without a sheet shows nothing of it', page.locator('#send').count() == 0)
            check('no script error', not errors, errors)
        browser.close()
    print('FAILED: ' + ', '.join(failed) if failed else 'all passed')
    return bool(failed)


if __name__ == '__main__':
    sys.exit(main())
