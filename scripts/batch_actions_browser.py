#!/usr/bin/env python3
"""Moving, copying and deleting many files: how far it is, a way to stop, and an honest result."""
import argparse, sqlite3, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

ANN = 'a1b2c3d4-0000-4000-8000-000000000021'
SHOWN, RESULT = '.ui-action-progress', '.ui-action-result:not(.ui-action-progress)'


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

    with tempfile.TemporaryDirectory(prefix='shnas-batch-') as temp, sync_playwright() as pw:
        root, port = Path(temp) / 'data', freeport()
        root.mkdir()
        serve = lambda: f.server(a.binary.resolve(), root, a.web.resolve(), port)
        with serve():
            pass
        home = root / 'homes' / ANN
        (home / 'box').mkdir(parents=True)
        for n in range(8):
            (home / f'n{n}.txt').write_text(str(n))
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,1073741824,'active',?,0,0)", (ANN, f.verifier(), int(time.time())))
        shared = root / 'shared'
        shared.mkdir(exist_ok=True)
        (shared / 'n4.txt').write_text('another one')
        there = lambda folder: sorted(x.name for x in folder.glob('*.txt'))
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        with serve():
            errors, held = [], []
            context = browser.new_context(viewport={'width': 390, 'height': 844}, locale='ko-KR', service_workers='block', bypass_csp=True)
            context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{ANN}','1')")
            page = context.new_page()
            page.set_default_timeout(15000)
            page.on('pageerror', lambda error: errors.append(str(error)))
            page.goto(f'http://127.0.0.1:{port}/')
            page.fill('#username', 'ann')
            page.fill('#password', f.PASSWORD)
            page.press('#password', 'Enter')
            page.wait_for_selector('.file-row[data-path="n7.txt"]')
            page.evaluate("loadUIFeature('actions')")
            names = lambda first, last: [f'n{n}.txt' for n in range(first, last)]
            hold = lambda path: page.route(path, lambda route: held.append(route))

            def go_on(count):
                """Lets so many of the held requests through, one after the other."""
                for _ in range(count):
                    for _ in range(200):
                        if held:
                            break
                        page.wait_for_timeout(25)
                    held.pop(0).continue_()

            def start(mode, some):
                page.evaluate("names=>{selected=new Set(names);ShNASFileList.marks()}", some)
                page.evaluate("([mode,names])=>{window.over=null;ShNASFileActions.transferFiles(mode,names,'box').then(x=>{over=x})}", [mode, some])

            start('move', names(0, 1))
            page.wait_for_selector(RESULT)
            check('quick work shows only its result', page.locator(SHOWN).count() == 0 and there(home / 'box') == ['n0.txt'])
            page.click(RESULT + ' .ui-result-close')

            hold('**/api/v2/files/move')
            start('move', names(1, 5))
            page.wait_for_selector(SHOWN)
            check('it says how far it is and with which file', '옮기는 중 1 / 4' in page.inner_text(SHOWN) and 'n1.txt' in page.inner_text(SHOWN), page.inner_text(SHOWN))
            go_on(1)
            page.wait_for_function("document.querySelector('.ui-action-progress').textContent.includes('2 / 4')")
            check('and goes on', page.evaluate("document.querySelector('.ui-action-progress progress').value") == 1)
            if a.shots:
                page.screenshot(path=str(a.shots / 'batch.png'))
            page.evaluate("ShNASFileActions.transferFiles('move',['n7.txt'],'box')")
            page.wait_for_function("document.querySelector('#toast').textContent.includes('앞의 작업')")
            check('a second one meanwhile is told to wait', True)
            leave = page.evaluate("(()=>{const e=new Event('beforeunload',{cancelable:true});dispatchEvent(e);return e.defaultPrevented})()")
            check('the browser asks before the page is left', leave)
            page.click(SHOWN + ' [data-stop-batch]')
            go_on(1)
            page.wait_for_selector(RESULT)
            said = page.inner_text(RESULT)
            check('after stopping it says what was done and what was not', '2개 이동 완료' in said and '2개는 그대로' in said and page.locator(SHOWN).count() == 0, said)
            check('and that is true', there(home / 'box') == names(0, 3) and there(home) == names(3, 8), (there(home / 'box'), there(home)))
            check('what is left stays ticked', page.evaluate("[...selected].sort().join()") == 'n3.txt,n4.txt', page.evaluate("[...selected].join()"))
            check('and the page may be left again', not page.evaluate("(()=>{const e=new Event('beforeunload',{cancelable:true});dispatchEvent(e);return e.defaultPrevented})()"))
            page.click(RESULT + ' .ui-result-close')

            start('move', names(3, 5))
            page.wait_for_selector(SHOWN)
            page.evaluate("selectScope('shared')")
            page.wait_for_selector('.file-row[data-path="n4.txt"]')
            page.evaluate("openViewer(items.find(x=>x.name==='n4.txt'))")
            go_on(2)
            page.wait_for_selector(RESULT)
            check('it goes on when another space is opened', there(home / 'box') == names(0, 5) and '2개 이동 완료' in page.inner_text(RESULT), there(home / 'box'))
            check('a file of that name there stays open and listed', page.evaluate("viewerPath==='n4.txt'&&items.some(x=>x.name==='n4.txt')"))
            page.evaluate("closeViewer()")
            page.click(RESULT + ' .ui-result-close')
            page.evaluate("selectScope('home')")
            page.wait_for_selector('.file-row[data-path="n7.txt"]')
            page.unroute('**/api/v2/files/move')

            hold('**/api/v2/files/delete?*')
            page.evaluate("()=>{ShNASFileActions.deleteFiles(items.filter(x=>/^n[567]/.test(x.name)))}")
            page.click('[data-confirm-accept]')
            page.wait_for_selector(SHOWN)
            check('deleting shows it too', '휴지통으로 옮기는 중 1 / 3' in page.inner_text(SHOWN), page.inner_text(SHOWN))
            page.click(SHOWN + ' [data-stop-batch]')
            go_on(1)
            page.wait_for_selector(RESULT + ' [data-undo-trash]')
            check('only the first is gone', len(there(home)) == 2, there(home))
            page.click('[data-undo-trash]')
            page.wait_for_function("document.querySelector('.ui-action-result').textContent.includes('복원했습니다')")
            check('and it can be taken back', there(home) == names(5, 8), there(home))
            page.unroute('**/api/v2/files/delete?*')

            hold('**/api/v2/files/copy')
            start('copy', ['n5.txt'])
            page.wait_for_selector(SHOWN)
            check('one large file shows that it is worked on, with nothing to stop', '복사하는 중' in page.inner_text(SHOWN) and '/' not in page.inner_text(SHOWN) and not page.is_visible(SHOWN + ' [data-stop-batch]'), page.inner_text(SHOWN))
            page.evaluate("showLogin()")
            check('nothing of it stays after signing out', page.locator('.ui-action-result').count() == 0)
            check('no script error', not errors, errors)
        browser.close()
    print('FAILED: ' + ', '.join(failed) if failed else 'all passed')
    return bool(failed)


if __name__ == '__main__':
    sys.exit(main())
