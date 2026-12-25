#!/usr/bin/env python3
"""A long file list: it says when the rest does not come, "select all" means all, loading it again keeps the rows,
the place and what is ticked, a folder opens at its top and going back leads to where one was."""
import argparse
import re
import sqlite3
import sys
import tempfile
import time
from pathlib import Path

from playwright.sync_api import sync_playwright

import r203_http_regression as f
from gallery_viewer_browser import png
from r205_recovery_http import freeport

ANN = 'annannannannannannannannann'


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    p.add_argument('--channel', help='use an installed browser, such as chrome')
    a = p.parse_args()
    failed = []

    def check(name, good, detail=''):
        print('ok  ' if good else 'FAIL', name, '' if good else detail)
        if not good:
            failed.append(name)
    with tempfile.TemporaryDirectory() as temp, sync_playwright() as play:
        root, port, binary, web = Path(temp) / 'data', freeport(), a.binary.resolve(), a.web.resolve()
        root.mkdir()
        with f.server(binary, root, web, port):
            pass
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,?,'active',?,0,0)", (ANN, f.verifier(), 10 << 30, int(time.time())))
        db.close()
        home = root / 'homes' / ANN
        (home / 'many' / 'inside').mkdir(parents=True)
        for number in range(1300):
            (home / 'many' / f'n{number:04}.bin').write_bytes(b'x')
        for number in range(60):
            (home / 'many' / 'inside' / f'i{number:02}.bin').write_bytes(b'x')
        (home / 'photos').mkdir()
        for number in range(1, 8):
            (home / 'photos' / f'p{number}.png').write_bytes(png(number * 20))
        browser = play.chromium.launch(headless=True, channel=a.channel)
        with f.server(binary, root, web, port):
            for label, width, height in (('1280px', 1280, 800), ('390px', 390, 844)):
                context = browser.new_context(viewport={'width': width, 'height': height}, locale='en-US', service_workers='block', bypass_csp=True)
                page, errors, asked = context.new_page(), [], []
                page.set_default_timeout(12000)
                page.on('pageerror', lambda error: errors.append(str(error)))
                page.on('request', lambda request: asked.append(request.url) if '/files/list' in request.url else None)
                page.goto(f'http://127.0.0.1:{port}/?path=many')
                page.wait_for_selector('#login:not(.hidden) [name=username]')
                page.fill('#loginForm [name=username]', 'ann')
                page.fill('#loginForm [name=password]', f.PASSWORD)
                page.press('#loginForm [name=password]', 'Enter')
                page.wait_for_selector('.file-row[data-path="many/n0000.bin"]')
                rows = lambda: page.locator('#fileList .file-row').count()
                there = lambda name: page.locator(f'.file-row[data-path="many/{name}"]')
                # How far down the page is, whichever part of it scrolls.
                down = lambda: page.evaluate("Math.max(document.scrollingElement.scrollTop,document.querySelector('#mainContent').scrollTop)")
                top = lambda name: page.evaluate("name=>Math.round(document.querySelector(`.file-row[data-path='many/${name}']`).getBoundingClientRect().top)", name)

                def until(expression, arg=None):
                    page.wait_for_function(expression, arg=arg)

                def to_the_end(done):
                    for _ in range(100):
                        if page.evaluate(done):
                            return
                        page.evaluate("[...document.querySelectorAll('#fileList .file-row')].at(-1).scrollIntoView()")
                        page.wait_for_timeout(60)
                    check(f'{label}: the list goes on to {done}', False, rows())

                # The second page is lost.
                lose = [2]

                def lost(route):
                    lose[0] -= 1
                    route.abort('connectionreset') if lose[0] >= 0 else route.continue_()
                page.route(re.compile(r'/files/list\?.*cursor='), lost)
                to_the_end("!!document.querySelector('.file-more-failed')")
                check(f'{label}: the end of the list says that the rest did not come', 'could not be loaded' in page.inner_text('.file-more-failed') and rows() == 100, rows())
                page.click('.file-more-failed button')
                page.wait_for_selector('.file-more-failed')
                page.click('.file-more-failed button')
                until("()=>document.querySelectorAll('#fileList .file-row').length>100")
                check(f'{label}: and goes on when asked to', page.locator('.file-more-failed').count() == 0)
                page.unroute(re.compile(r'/files/list\?.*cursor='))

                # The folder changes while it is being read.
                page.reload()
                page.wait_for_selector('.file-row[data-path="many/n0000.bin"]')
                (home / 'many' / 'a-new-one.bin').write_bytes(b'x')
                time.sleep(3.2)  # until then the server takes the folder for unchanged
                asked.clear()
                to_the_end("!!document.querySelector('.file-row[data-path=\"many/a-new-one.bin\"]')")
                to_the_end("document.querySelectorAll('#fileList .file-row').length>100")
                order = page.evaluate("[...document.querySelectorAll('#fileList .file-row')].map(x=>x.dataset.path)")
                check(f'{label}: a folder that changed meanwhile is read again without a gap or a double', len(set(order)) == len(order) and order[:3] == ['many/inside', 'many/a-new-one.bin', 'many/n0000.bin'] and order[3:] == [f'many/n{n:04}.bin' for n in range(1, len(order) - 2)], order[:6])

                # All of them.
                page.evaluate("document.querySelector('#selectAll').click()")
                until("()=>selected.size===1302")
                check(f'{label}: "select all" means the files that are not drawn yet as well', page.evaluate("document.querySelector('#selectAll').checked&&document.querySelector('#selectionCount').textContent") == '1302 selected', page.inner_text('#selectionCount'))
                page.evaluate("document.querySelector('#selectAll').click()")

                # A file that sorts before them arrives: none of the ticked ones may lose its tick.
                page.evaluate("document.querySelector('#selectAll').click()")
                until("()=>selected.size===1302&&!document.querySelector('#selectAll').hasAttribute('aria-busy')")
                (home / 'many' / 'a-newer-one.bin').write_bytes(b'x')
                time.sleep(3.2)
                page.evaluate("loadFiles()")
                page.wait_for_selector('.file-row[data-path="many/a-newer-one.bin"]', state='attached')
                check(f'{label}: a new file takes the tick from no other', page.evaluate("selected.size") == 1302 and page.evaluate("!selected.has('many/a-newer-one.bin')&&selected.has('many/n1299.bin')"), page.evaluate("selected.size"))
                (home / 'many' / 'a-newer-one.bin').unlink()
                time.sleep(3.2)

                # "Select all" while the pages do not come, and taken back.
                page.reload()
                page.wait_for_selector('.file-row[data-path="many/n0000.bin"]')
                page.route(re.compile(r'/files/list\?.*cursor='), lambda route: route.fulfill(status=500, body='{}'))
                page.focus('#selectAll')
                page.keyboard.press('Space')
                page.wait_for_selector('.toast, #toast:not(.hidden)', state='attached')
                until("()=>!document.querySelector('#selectAll').hasAttribute('aria-busy')")
                check(f'{label}: when not all can be read, nothing is selected', page.evaluate("selected.size===0&&!document.querySelector('#selectAll').checked"))
                check(f'{label}: and the keyboard stays on the box', page.evaluate("document.activeElement.id") == 'selectAll', page.evaluate("document.activeElement.outerHTML.slice(0,80)"))
                page.unroute(re.compile(r'/files/list\?.*cursor='))
                page.evaluate("()=>{const box=document.querySelector('#selectAll');box.click();box.click()}")
                page.wait_for_timeout(1200)
                check(f'{label}: taking the tick back stops it', page.evaluate("selected.size") == 0, page.evaluate("selected.size"))

                # The same list again.
                page.reload()
                page.wait_for_selector('.file-row[data-path="many/n0000.bin"]')
                to_the_end("document.querySelectorAll('#fileList .file-row').length>=500")
                there('n0400.bin').scroll_into_view_if_needed()
                page.wait_for_timeout(200)
                page.evaluate("()=>{for(const name of ['n0399.bin','n0400.bin']){const row=document.querySelector(`.file-row[data-path='many/${name}']`);row.querySelector('input').click();row.mark=1}document.querySelector(`.file-row[data-path='many/n0400.bin'] .file-name`).focus({preventScroll:true})}")
                before, shown = top('n0400.bin'), rows()
                (home / 'many' / 'n0400b.bin').write_bytes(b'x')
                for number in range(5):
                    (home / 'many' / f'above-{number}.bin').write_bytes(b'x')
                (home / 'many' / 'n0399.bin').write_bytes(b'longer')
                (home / 'many' / 'n0410.bin').unlink()
                time.sleep(3.2)
                page.evaluate("loadFiles()")
                page.wait_for_selector('.file-row[data-path="many/n0400b.bin"]', state='attached')
                page.wait_for_timeout(200)
                check(f'{label}: a list that is loaded again stays where it is', abs(top('n0400.bin') - before) < 2 and shown <= rows() <= shown + 500, (top('n0400.bin'), before, rows(), shown))
                check(f'{label}: what did not change is not drawn again', page.evaluate("document.querySelector(`.file-row[data-path='many/n0400.bin']`).mark") == 1)
                check(f'{label}: what did change is', there('n0410.bin').count() == 0 and page.evaluate("document.querySelector(`.file-row[data-path='many/n0399.bin'] .size`).textContent") == '6 B', page.evaluate("document.querySelector(`.file-row[data-path='many/n0399.bin'] .size`).textContent"))
                check(f'{label}: ticked files stay ticked', page.evaluate("[...selected].sort().join()") == 'many/n0399.bin,many/n0400.bin' and page.evaluate("[...document.querySelectorAll('#fileList input:checked')].length") == 2)
                check(f'{label}: and the keyboard stays where it was', page.evaluate("document.activeElement.closest('.file-row')?.dataset.path") == 'many/n0400.bin')
                # When the server fails (without a connection the last answer is shown), the list is still there.
                page.route(re.compile(r'/files/list\?'), lambda route: route.fulfill(status=500, body='{}'))
                page.evaluate("loadFiles()")
                page.wait_for_selector('#listError:not(.hidden)')
                check(f'{label}: a list that cannot be loaded again is not thrown away', rows() >= shown, rows())
                page.unroute(re.compile(r'/files/list\?'))
                # One is deleted.
                page.evaluate("selected.clear();ShNASFileList.marks();applyLocalDelete(items.find(x=>x.path==='many/n0405.bin'))")
                check(f'{label}: a deleted file goes and nothing else moves', there('n0405.bin').count() == 0 and abs(top('n0400.bin') - before) < 2 and page.evaluate("document.querySelector(`.file-row[data-path='many/n0400.bin']`).mark") == 1)

                # Another look at the same files is no other list.
                page.evaluate("()=>{selected.add('many/n0400.bin');ShNASFileList.marks();document.querySelector('#viewToggle').click();document.querySelector('#viewToggle').click();document.querySelector('#viewToggle').click()}")
                shown = rows()
                page.evaluate("loadFiles()")
                check(f'{label}: icons or lines, the ticks and rows stay', page.evaluate("selected.size") == 1 and rows() >= shown, (rows(), shown))
                page.evaluate("()=>{selected.clear();ShNASFileList.marks();document.querySelector('#viewToggle').click()}")
                spent = page.evaluate("()=>{const rows=fileRenderRows.slice(100,300).map(x=>x),start=performance.now(),kept=items,total=fileListTotal;for(const x of rows)applyLocalDelete(x);const spent=performance.now()-start;items=kept;fileListTotal=total;renderFiles();return spent}")
                check(f'{label}: 200 of {shown} files leave the list quickly', spent < 4000, spent)

                # Another page of the app in between.
                to_the_end("!!document.querySelector('.file-row[data-path=\"many/n0400.bin\"]')")
                page.evaluate("async()=>{await loadUIFeature('vault');const row=document.querySelector(`.file-row[data-path='many/n0400.bin']`);row.querySelector('input').click();setPage('settings')}")
                page.wait_for_timeout(300)
                page.evaluate("setPage('files')")
                page.wait_for_timeout(300)
                before, shown = page.evaluate('items.length'), rows()
                page.evaluate("loadFiles()")
                check(f'{label}: a visit to the settings changes nothing in the list', page.evaluate("selected.size") == 1 and rows() >= shown, (page.evaluate('selected.size'), rows(), shown))
                page.evaluate("setPage('settings')")
                page.wait_for_timeout(300)
                page.evaluate("()=>{setPage('files');selected.clear();ShNASFileList.marks()}")
                to_the_end(f"items.length>{before}")
                check(f'{label}: and it still goes on to its end', page.evaluate('items.length') > before)

                # Into a folder, and back.
                page.evaluate("loadFiles()")
                page.wait_for_selector('.file-row[data-path="many/n0405.bin"]', state='attached')
                there('n0300.bin').scroll_into_view_if_needed()
                page.wait_for_timeout(200)
                was = top('n0300.bin')
                page.evaluate("openItem(items.find(x=>x.path==='many/inside'))")
                page.wait_for_selector('.file-row[data-path="many/inside/i00.bin"]')
                check(f'{label}: a folder opens at its top', down() == 0, down())
                page.go_back()
                page.wait_for_selector('.file-row[data-path="many/n0300.bin"]', state='attached')
                until("()=>ShNASUX.diagnostics().animations===0&&!document.querySelector('#fileList').inert")
                page.wait_for_timeout(400)
                check(f'{label}: going back leads to where one was', abs(top('n0300.bin') - was) < 3, (top('n0300.bin'), was))
                # Back without a connection: what the browser kept is shown.
                page.evaluate("openItem(items.find(x=>x.path==='many/inside'))")
                page.wait_for_selector('.file-row[data-path="many/inside/i00.bin"]')
                page.route(re.compile(r'/files/list\?'), lambda route: route.abort('internetdisconnected'))
                page.go_back()
                page.wait_for_selector('.file-row[data-path="many/n0000.bin"]', state='attached')
                check(f'{label}: going back without a connection shows what was kept', rows() >= 100 and page.evaluate("document.querySelector('#listError').classList.contains('hidden')"), rows())
                page.unroute(re.compile(r'/files/list\?'))
                page.evaluate("loadFiles()")

                # Another folder from a search result, with files ticked and an answer that never comes.
                page.evaluate("()=>{const row=document.querySelector(`.file-row[data-path='many/n0001.bin']`);row.querySelector('input').click()}")
                page.evaluate("async()=>{searchActive=true;document.querySelector('#search').value='i05';await headerSearch()}")
                page.wait_for_selector('[data-search-open="many/inside/i05.bin"]')
                page.route(re.compile(r'/files/list\?'), lambda route: route.fulfill(status=500, body='{}'))
                page.evaluate("document.querySelector(`[data-search-open='many/inside/i05.bin']`).click()")
                page.wait_for_selector('#listError:not(.hidden)')
                check(f'{label}: another folder keeps neither files nor ticks of the last one', page.evaluate("path==='many/inside'&&selected.size===0&&items.length===0") and rows() == 0, (page.evaluate('[path,selected.size,items.length]'), rows()))
                page.unroute(re.compile(r'/files/list\?'))

                # A page of the folder that comes after "Recent" was opened.
                page.evaluate("()=>{path='';syncRoute(true);return loadFiles()}")
                page.wait_for_selector('.file-row[data-path="many"]')
                page.evaluate("""async()=>{
                    fileListCursor='x';const real=window.fetch;let give;
                    window.fetch=(url,...rest)=>String(url).includes('cursor=x')?new Promise(done=>{give=()=>done(new Response(JSON.stringify({items:[{path:'late',name:'late',modified:1}],total:9}),{headers:{'Content-Type':'application/json'}}))}):real(url,...rest);
                    const page=loadNextFilePage(fileRenderToken).catch(()=>{});await loadMetadataView('recent');give();await page;window.fetch=real;
                }""")
                check(f'{label}: a late page is not added to "Recent"', page.evaluate("!items.some(x=>x.path==='late')&&!fileListCursor&&!fileListPaged"))
                page.goto(f'http://127.0.0.1:{port}/?path=many')
                page.wait_for_selector('.file-row[data-path="many/n0000.bin"]')

                # What is ticked is always something one can see.
                page.route(re.compile(r'/files/list\?.*inside'), lambda route: (page.wait_for_timeout(500), route.continue_()))
                page.evaluate("()=>{openItem(items.find(x=>x.path==='many/inside'));document.querySelector('#selectAll').click()}")
                page.wait_for_selector('.file-row[data-path="many/inside/i00.bin"]')
                check(f'{label}: "select all" in a folder one is leaving selects nothing', page.evaluate('selected.size') == 0, page.evaluate('selected.size'))
                page.unroute(re.compile(r'/files/list\?.*inside'))
                page.evaluate("()=>{document.querySelector('#selectAll').click();setGallery(true)}")
                page.wait_for_timeout(500)
                check(f'{label}: and the gallery begins with nothing selected', page.evaluate('selected.size') == 0 and rows() == 0, (page.evaluate('selected.size'), rows()))
                page.evaluate("setGallery(false)")
                page.go_back()
                page.wait_for_selector('.file-row[data-path="many/n0000.bin"]')
                old = page.evaluate("async()=>{await offlineWrite('api','/api/v2/files/list?old',{body:new ArrayBuffer(1),saved:1});offlineDroppedAt=0;await offlineDropOld();await new Promise(done=>setTimeout(done,200));return offlineRead('api','/api/v2/files/list?old')}")
                check(f'{label}: answers too old to be shown are not kept', old is None)

                # Sorting the other way with the key.
                page.evaluate("document.activeElement?.blur()")
                page.keyboard.press('s')
                until("()=>[...document.querySelectorAll('#fileList .file-row')].some(x=>x.dataset.path==='many/n1299.bin')")
                check(f'{label}: the key for sorting turns the whole list round', page.evaluate("[...document.querySelectorAll('#fileList .file-row:not([data-directory=\"1\"])')][0].dataset.path") == 'many/n1299.bin')
                # Photos: the one on the screen first, then its neighbours, first those one is moving to.
                page.goto(f'http://127.0.0.1:{port}/?path=photos')
                page.wait_for_selector('.file-row[data-path="photos/p7.png"]')
                fetched, slow = [], [True]
                page.on('request', lambda request: fetched.append(re.search(r'p\d', request.url)[0]) if re.search(r'/files/preview\?.*p\d\.png', request.url) else None)

                def late(route):
                    if slow[0]:
                        page.wait_for_timeout(600)
                        early.extend(fetched)
                        slow[0] = False
                    route.continue_()
                early = []
                page.route(re.compile(r'/files/preview\?.*p4\.png'), late)
                page.evaluate("()=>{openItem(items.find(x=>x.path==='photos/p4.png'))}")
                until("()=>[...viewerCache.keys()].length===4&&[...viewerCache.values()].every(x=>x.complete)")
                check(f'{label}: the photo on the screen comes first', early == ['p4'] and fetched == ['p4', 'p5', 'p6', 'p3'], (early, fetched))
                page.evaluate("()=>{document.querySelector('#viewerPrev').click()}")
                until("()=>[...viewerCache].some(([url,image])=>url.includes('p1.png')&&image.complete)")
                page.wait_for_timeout(100)
                check(f'{label}: and then the ones one is moving to', fetched[4:] == ['p2', 'p1'], fetched)
                check(f'{label}: no script error', not errors, errors)
                context.close()
                for name in ('a-new-one.bin', 'n0400b.bin', *(f'above-{n}.bin' for n in range(5))):
                    (home / 'many' / name).unlink()
                (home / 'many' / 'n0410.bin').write_bytes(b'x')
                (home / 'many' / 'n0399.bin').write_bytes(b'x')
        browser.close()
    print('all passed' if not failed else f'{len(failed)} failed')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
