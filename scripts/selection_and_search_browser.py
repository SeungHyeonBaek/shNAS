#!/usr/bin/env python3
"""Choosing files moves nothing and stays in reach, a search keeps what is there until its answer, and the keyboard
does what the roles of the page promise."""
import argparse, sqlite3, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

ANN = 'a1b2c3d4-0000-4000-8000-000000000062'
TOP = "document.querySelector('.file-row').getBoundingClientRect().top"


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

    with tempfile.TemporaryDirectory(prefix='shnas-choose-') as temp, sync_playwright() as pw:
        root, port = Path(temp) / 'data', freeport()
        root.mkdir()
        serve = lambda: f.server(a.binary.resolve(), root, a.web.resolve(), port)
        with serve():
            pass
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,1073741824,'active',?,0,0)", (ANN, f.verifier(), int(time.time())))
        db.close()
        home = root / 'homes' / ANN
        (home / 'folder' / 'inner').mkdir(parents=True)
        for number in range(60):
            (home / f'note {number:02}.txt').write_text(f'text {number}')
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        errors = []
        with serve():
            for width, height in ((1280, 800), (390, 844), (320, 640)):
                phone = width < 600
                context = browser.new_context(viewport={'width': width, 'height': height}, locale='ko-KR', service_workers='block', bypass_csp=True, has_touch=phone)
                context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{ANN}','1')")
                page = context.new_page()
                page.set_default_timeout(15000)
                page.on('pageerror', lambda error: errors.append(str(error)))
                page.goto(f'http://127.0.0.1:{port}/')
                page.fill('#username', 'ann')
                page.fill('#password', f.PASSWORD)
                page.press('#password', 'Enter')
                page.wait_for_function('items.length===61')
                page.wait_for_timeout(600)
                pick = lambda name: page.check(f'.file-row[data-path="{name}"] .file-select input', force=True)
                at = page.evaluate(TOP)
                pick('folder')
                page.wait_for_selector('#selectionActions:not([hidden])')
                check(f'{width}: choosing a file moves nothing', page.evaluate(TOP) == at, (at, page.evaluate(TOP)))
                pick('note 00.txt')
                page.evaluate("for(const x of document.querySelectorAll('#selectionActions>[hidden]'))x.hidden=false")  # with every add-on
                fits = page.evaluate("""()=>{const bar=document.querySelector('#selectionActions').getBoundingClientRect();
                    return [...document.querySelectorAll('#selectionActions>*')].filter(x=>x.getClientRects().length).every(x=>{const r=x.getBoundingClientRect();return r.left>=bar.left&&r.right<=bar.right&&r.top>=bar.top&&r.bottom<=bar.bottom})&&document.documentElement.scrollWidth<=innerWidth}""")
                check(f'{width}: every button is inside the bar', fits)
                a.shots and page.screenshot(path=str(a.shots / f'choose-{width}.png'))
                page.evaluate('scrollTo(0,1200)')
                page.wait_for_timeout(300)
                reach = page.evaluate("""()=>{const r=document.querySelector('#deleteSelected').getBoundingClientRect(),x=r.left+r.width/2,y=r.top+r.height/2;
                    return scrollY>200&&!!document.elementFromPoint(x,y)?.closest('#deleteSelected')}""")
                check(f'{width}: further down it is still in reach', reach, page.evaluate("[scrollY,document.querySelector('#deleteSelected').getBoundingClientRect().top]"))
                a.shots and page.screenshot(path=str(a.shots / f'choose-down-{width}.png'))
                page.evaluate("[...document.querySelectorAll('.file-row')].at(-1).querySelector('.more').click()")
                page.wait_for_selector('#rowMenu')
                page.keyboard.press('Escape')
                check(f'{width}: Escape closes a menu first', page.evaluate("!document.querySelector('#rowMenu')&&selected.size===2"))
                page.keyboard.press('Escape')
                check(f'{width}: and then lets go of the files', page.evaluate("selected.size===0&&document.querySelector('#selectionActions').hidden&&!document.querySelector('.file-select input:checked')"))
                page.evaluate('scrollTo(0,0)')
                pick('folder')
                page.click('#clearSelection')
                check(f'{width}: so does the button', page.evaluate("selected.size===0&&document.activeElement.id==='selectAll'"))

                if phone:
                    context.close()
                    continue
                waits = []
                page.route('**/api/v2/search?*', lambda route: waits.append(route))
                page.fill('#search', 'note 1')
                while not waits:
                    page.wait_for_timeout(20)
                check('the list stays until the first answer', page.evaluate("getComputedStyle(document.querySelector('#fileList')).display!=='none'&&document.querySelector('#fileList').getAttribute('aria-busy')==='true'"))
                waits.pop().continue_()
                page.wait_for_function("document.querySelectorAll('.search-result-row').length===15&&!document.querySelector('#searchResults').hasAttribute('aria-busy')")
                page.fill('#search', 'note 12')
                while not waits:
                    page.wait_for_timeout(20)
                check('and the results until the next one', page.evaluate("document.querySelectorAll('.search-result-row').length") == 15)
                waits.pop().continue_()
                page.wait_for_function("document.querySelectorAll('.search-result-row').length===1&&!document.querySelector('#searchResults').hasAttribute('aria-busy')")
                page.fill('#search', 'note 13')
                while not waits:
                    page.wait_for_timeout(20)
                page.fill('#search', '')
                page.wait_for_function("document.querySelector('#searchResults').classList.contains('hidden')&&!document.querySelector('#fileList').hasAttribute('aria-busy')")
                waits.pop().continue_()
                page.wait_for_timeout(300)
                check('an answer that is not wanted any more changes nothing', page.evaluate("document.querySelector('#searchResults').childElementCount===0&&items.length===61&&!document.querySelector('#fileList').classList.contains('hidden')"))
                page.unroute('**/api/v2/search?*')

                page.evaluate("path='folder/inner';loadFiles()")
                page.wait_for_function("document.querySelector('#crumbs [aria-current=page]')?.textContent==='inner'")
                check('the folder one is in is marked', page.locator('#crumbs [aria-current]').count() == 1)
                page.evaluate("path='';loadFiles()")
                page.wait_for_function('items.length===61')
                said = page.evaluate("""()=>({lists:[...document.querySelectorAll('.lifecycle-list[aria-live],.file-list[aria-live],.upload-queue[aria-live]')].length,
                    labels:document.querySelectorAll('label[role=button]').length,tabs:[...document.querySelectorAll('[role=tab]')].filter(x=>!document.getElementById(x.getAttribute('aria-controls'))).map(x=>x.outerHTML.slice(0,120)),
                    upload:document.querySelector('#fileInput').getAttribute('aria-label')})""")
                check('a screen reader does not read whole lists, and every button has its name', said == {'lists': 0, 'labels': 0, 'tabs': [], 'upload': '파일 업로드'}, said)
                page.evaluate("openViewer(items.find(x=>x.name==='note 05.txt'))")
                page.wait_for_function("viewerOpen()&&document.querySelector('#viewerBody').innerText.includes('text 5')")
                page.focus('.viewer-tab[data-viewer-tab=preview]')
                page.keyboard.press('Shift+Tab')  # arrive by the keyboard, as people do
                check('Shift+Tab goes round to the last button of the viewer', page.evaluate("document.activeElement.dataset.viewerTab!=='preview'&&document.activeElement.closest('#viewer')!==null"))
                page.keyboard.press('Tab')
                page.keyboard.press('ArrowRight')
                check('arrow keys change the tab, not the file', page.evaluate("[viewerTab,viewerPath,document.activeElement.dataset.viewerTab,document.querySelector('#viewerBody').getAttribute('aria-labelledby')]") == ['details', 'note 05.txt', 'details', 'viewerTab-details'],
                      page.evaluate("[viewerTab,viewerPath,document.activeElement.dataset.viewerTab]"))
                page.evaluate('closeViewer()')
                page.evaluate('''()=>{window.sent=0;const box=document.createElement('div');box.innerHTML='<div role=radiogroup><button role=radio>a</button><button role=radio>b</button></div>';document.body.append(box);for(const x of box.querySelectorAll('button'))x.onclick=()=>window.sent++;box.querySelector('button').focus()}''')
                page.keyboard.press('ArrowRight')
                check('arrow keys press nothing in a choice that is not named', page.evaluate('window.sent') == 0)
                context.close()
        browser.close()
        check('no script error', not errors, errors)
    print('FAILED: ' + ', '.join(failed) if failed else 'all passed')
    return bool(failed)


if __name__ == '__main__':
    sys.exit(main())
