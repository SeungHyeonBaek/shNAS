#!/usr/bin/env python3
"""The text editor keeps what people write: old encodings, line ends, unsaved words, and files that
somebody else changed or deleted meanwhile."""
import argparse, os, sqlite3, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

ANN = 'a1b2c3d4-0000-4000-8000-000000000051'


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    p.add_argument('--channel', help='use an installed browser, such as chrome')
    p.add_argument('--shots', type=Path)
    a = p.parse_args()
    failed = []

    def check(name, ok, detail=''):
        print('ok  ' if ok else 'FAIL', name, '' if ok else detail, flush=True)
        failed.extend([] if ok else [name])

    with tempfile.TemporaryDirectory(prefix='shnas-text-') as temp, sync_playwright() as pw:
        root, port = Path(temp) / 'data', freeport()
        root.mkdir()
        serve = lambda: f.server(a.binary.resolve(), root, a.web.resolve(), port)
        with serve():
            pass
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,1073741824,'active',?,0,0)", (ANN, f.verifier(), int(time.time())))
        db.close()
        notes = root / 'homes' / ANN / 'notes'
        notes.mkdir(parents=True)
        write = lambda name, data: (notes / name).write_bytes(data)
        read = lambda name: (notes / name).read_bytes()
        write('old.txt', '제목: 안녕하세요\r\n둘째 줄\r\n'.encode('cp949'))
        write('bom.txt', b'\xef\xbb\xbfa\r\nb\r\n')
        write('plain.txt', b'one\ntwo\n')
        write('binary.txt', b'\x00\x01\x02 text')
        write('draft.txt', b'before')
        write('both.txt', b'mine')
        write('gone.txt', b'here')
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        errors = []
        with serve():
            context = browser.new_context(viewport={'width': 1100, 'height': 760}, locale='ko-KR', service_workers='block', bypass_csp=True)
            context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{ANN}','1')")
            page = context.new_page()
            page.set_default_timeout(15000)
            page.on('pageerror', lambda error: errors.append(str(error)))
            page.goto(f'http://127.0.0.1:{port}/')
            page.fill('#username', 'ann')
            page.fill('#password', f.PASSWORD)
            page.press('#password', 'Enter')
            page.wait_for_function('items.length===1')

            address = lambda name: f'http://127.0.0.1:{port}/assets/text.html?scope=home&path=notes%2F{name}'
            value = lambda: page.input_value('#textEditor')
            said = lambda: page.text_content('#editorStatus')
            shot = lambda name: a.shots and page.screenshot(path=str(a.shots / f'text-{name}.png'))

            def opened(name):
                page.goto(address(name))
                page.wait_for_selector('#editorSave:not([disabled])')

            def save(keys=False):
                page.keyboard.press('Control+s') if keys else page.click('#editorSave')
                page.wait_for_function("/^저장했습니다/.test(document.querySelector('#editorStatus').textContent)")

            # Files as Korean Windows wrote them
            page.click('.file-row[data-path="notes"] .file-name')
            page.wait_for_function("items.some(x=>x.name==='old.txt')")
            page.evaluate("openItem(items.find(x=>x.name==='old.txt'))")
            page.wait_for_selector('.viewer-text')
            check('the preview reads an old Korean file', '안녕하세요' in page.text_content('.viewer-text'), page.text_content('.viewer-text'))
            opened('old.txt')
            check('the editor reads an old Korean file', value() == '제목: 안녕하세요\n둘째 줄\n', repr(value()))
            check('and says that saving changes how it is written', 'UTF-8' in said(), said())
            shot('old')
            page.locator('#textEditor').press('Control+End')
            page.keyboard.type('셋째')
            save()
            check('no letter is lost by saving it', read('old.txt').decode() == '제목: 안녕하세요\r\n둘째 줄\r\n셋째', read('old.txt'))
            opened('bom.txt')
            page.locator('#textEditor').press('Control+End')
            page.keyboard.type('c')
            save(keys=True)
            check('line ends and the mark of Windows files stay, with Ctrl+S', read('bom.txt') == b'\xef\xbb\xbfa\r\nb\r\nc', read('bom.txt'))
            check('the title shows whether it is saved', page.title() == 'bom.txt', page.title())
            page.keyboard.type('d')
            check('the title marks unsaved words', page.title() == '• bom.txt', page.title())
            save(keys=True)
            page.goto(address('binary.txt'))
            page.wait_for_function("document.querySelector('#editorStatus.error')")
            check('a file that is not text cannot be damaged', page.is_disabled('#editorSave') and page.evaluate("document.querySelector('#textEditor').readOnly"), said())

            # Unsaved words
            opened('draft.txt')
            page.fill('#textEditor', 'before, and more')
            page.click('#editorBack')
            page.wait_for_selector('.editor-ask[open]')
            shot('leave')
            page.keyboard.press('Escape')
            check('leaving asks first', '/assets/text.html' in page.url and value() == 'before, and more')
            page.on('dialog', lambda dialog: dialog.accept())
            page.wait_for_timeout(900)
            page.reload()
            page.wait_for_selector('#editorSave:not([disabled])')
            check('unsaved words come back after the page was dropped', value() == 'before, and more' and page.is_visible('#editorRevert'), value())
            page.click('#editorRevert')
            page.locator('.editor-ask button').first.click()
            page.wait_for_function("document.querySelector('#textEditor').value==='before'")
            check('and can be given up for the file', value() == 'before' and not page.is_visible('#editorRevert'), value())
            page.fill('#textEditor', 'before, and more')
            page.click('#editorBack')
            page.locator('.editor-ask button').first.click()
            page.wait_for_url('**/?path=notes')
            check('the way back saves and opens the folder of the file', read('draft.txt') == b'before, and more', read('draft.txt'))
            check('nothing is kept in the browser then', page.evaluate("Object.keys(sessionStorage).filter(k=>k.startsWith('shnas-draft')).length") == 0)

            # Somebody else changes the file
            opened('both.txt')
            page.fill('#textEditor', 'mine, longer')
            write('both.txt', b'theirs')
            page.click('#editorSave')
            page.wait_for_selector('.editor-ask[open]')
            shot('conflict')
            check("somebody else's words are not written over", read('both.txt') == b'theirs')
            page.keyboard.press('Escape')
            page.wait_for_selector('#editorSave:not([disabled])')
            check('the text stays for now', value() == 'mine, longer' and read('both.txt') == b'theirs')
            page.wait_for_timeout(900)
            page.reload()
            page.wait_for_selector('#editorSave:not([disabled])')
            page.click('#editorSave')
            page.wait_for_selector('.editor-ask[open]')
            check('a text begun on the older file still asks after a reload', read('both.txt') == b'theirs')
            page.locator('.editor-ask button').nth(1).click()
            page.wait_for_function("/^저장했습니다/.test(document.querySelector('#editorStatus').textContent)")
            check('it replaces the file when told to', read('both.txt') == b'mine, longer')
            os.utime(notes / 'both.txt', (time.time() + 5, time.time() + 5))
            page.fill('#textEditor', 'again')
            save()
            check('a file that was only touched is no question', read('both.txt') == b'again')

            # An answer is lost on its way
            lost = lambda route: (route.fetch(), route.abort())
            page.route('**/text-save?*', lost)
            page.fill('#textEditor', 'arrived')
            page.click('#editorSave')
            page.wait_for_function("document.querySelector('#editorStatus.error')")
            page.unroute('**/text-save?*', lost)
            check('a lost connection is explained', '연결' in said() and read('both.txt') == b'arrived', said())
            page.fill('#textEditor', 'arrived, and more')
            save()
            check('one is not asked about words of one\'s own', read('both.txt') == b'arrived, and more')

            # Save as, and a name that is taken
            page.click('#editorSaveAs')
            page.wait_for_function("document.querySelector('.editor-save-picker [type=submit]')?.disabled===false")
            page.fill('.editor-save-picker input', 'plain.txt')
            page.click('.editor-save-picker [type=submit]')
            page.wait_for_function("document.querySelector('#editorStatus.error')")
            check('a name that is taken is explained and nothing is replaced', '같은 이름' in said() and read('plain.txt') == b'one\ntwo\n', said())

            # Typing while it is being saved on the way out
            page.route('**/text-save?*', lambda route: (page.wait_for_timeout(500), route.continue_()))
            page.fill('#textEditor', 'on the way out')
            page.click('#editorBack')
            page.locator('.editor-ask button').first.click()
            page.wait_for_timeout(100)
            check('nothing can be typed that would be lost', page.evaluate("document.querySelector('#textEditor').readOnly"))
            page.wait_for_url('**/?path=notes')
            page.unroute('**/text-save?*')
            check('leaving waits for the save', read('both.txt') == b'on the way out', read('both.txt'))

            # The file disappears
            opened('gone.txt')
            page.fill('#textEditor', 'still wanted')
            (notes / 'gone.txt').unlink()
            page.click('#editorSave')
            page.wait_for_function("document.querySelector('#editorStatus.error')")
            check('a missing file is explained', '다른 이름' in said(), said())
            page.wait_for_timeout(900)
            page.reload()
            page.wait_for_selector('#editorSave:not([disabled])')
            check('its words are back even after a reload', value() == 'still wanted' and '다른 이름' in said(), said())
            page.click('#editorSaveAs')
            page.wait_for_selector('.editor-save-picker[open]')
            page.wait_for_function("!document.querySelector('.editor-save-picker [type=submit]').disabled")
            page.fill('.editor-save-picker input', 'saved.txt')
            shot('picker')
            page.click('.editor-save-picker [type=submit]')
            page.wait_for_function("document.querySelector('#editorTitle').textContent==='saved.txt'")
            page.wait_for_selector('#editorSave:not([disabled])')
            check('its words are saved in a new file', read('saved.txt') == b'still wanted')
            page.fill('#textEditor', 'and more')
            save()
            check('the work goes on in the new file', read('saved.txt') == b'and more' and 'saved.txt' in page.url, page.url)

            # Signed out while writing
            page.fill('#textEditor', 'written late')
            cookies = context.cookies()
            context.clear_cookies()
            page.click('#editorSave')
            page.wait_for_function("document.querySelector('#editorStatus.error')")
            check('being signed out is explained and loses nothing', '로그인' in said() and value() == 'written late', said())
            context.add_cookies(cookies)
            save()
            check('saving works again after signing in', read('saved.txt') == b'written late')

            page.fill('#textEditor', 'written later')
            page.wait_for_timeout(900)
            context.clear_cookies()
            page.goto(f'http://127.0.0.1:{port}/')
            page.wait_for_selector('#loginForm:not(.hidden)')
            check('a session that ran out does not take the words along', page.evaluate("Object.keys(sessionStorage).filter(k=>k.startsWith('shnas-draft')).length") == 1)
            page.fill('#username', 'ann')
            page.fill('#password', f.PASSWORD)
            page.press('#password', 'Enter')
            page.wait_for_function('items.length===1')
            opened('saved.txt')
            check('they are back after signing in', value() == 'written later', value())
            save()
            page.evaluate("dispatchEvent(new Event('beforeprint'))")
            check('Ctrl+P prints the text too', page.evaluate("document.querySelector('#textPrint').textContent") == 'written later')
            page.fill('#textEditor', 'written late')
            save()
            page.evaluate("window.print=()=>{window.printed=document.querySelector('#textPrint').textContent}")
            page.click('#editorPrint')
            check('printing gets the whole text', page.evaluate('window.printed') == 'written late')
            page.emulate_media(media='print')
            check('and only the text', page.is_visible('#textPrint') and not page.is_visible('.special-editor-head'))
            page.emulate_media(media='screen')

            page.evaluate("localStorage.setItem('shnas-locale','en');localStorage.setItem('shnas-theme','dark')")
            page.set_viewport_size({'width': 390, 'height': 780})
            opened('plain.txt')
            check('the editor speaks English and is dark when asked', page.text_content('#editorSave') == 'Save' and page.evaluate("document.documentElement.dataset.theme") == 'dark')
            shot('phone')
            wide = page.evaluate("document.documentElement.scrollWidth>innerWidth||[...document.querySelectorAll('.special-editor-head>*')].some(x=>x.getClientRects().length&&x.getBoundingClientRect().right>innerWidth)")
            check('its bar fits a phone', not wide)
            # As people have it, with the rules for scripts on
            strict = browser.new_context(locale='ko-KR', service_workers='block', storage_state=context.storage_state())
            page, refused = strict.new_page(), []
            page.on('console', lambda message: message.type == 'error' and refused.append(message.text))
            page.goto(address('plain.txt'))
            page.locator('#editorSave:not([disabled])').wait_for()
            check('the rules for scripts let the editor work', value() == 'one\ntwo\n' and not refused, refused)
            check('no script error', not errors, errors)
        browser.close()
    print('all passed' if not failed else f'failed: {failed}')
    return bool(failed)


if __name__ == '__main__':
    sys.exit(main())
