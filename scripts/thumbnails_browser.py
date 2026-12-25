#!/usr/bin/env python3
"""Small pictures in the list and the gallery: a few at a time, near the screen first, again when the server was busy,
never the original instead, and from the browser's own store the second time."""
import argparse
import json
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

ANN = 'annannannannannannannannan'
THUMB = re.compile(r'/files/thumbnail\?')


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
        trip = root / 'homes' / ANN / 'trip'
        trip.mkdir(parents=True)
        for number in range(120):
            (trip / f'p{number:03}.png').write_bytes(png(number * 2))
        odd = root / 'homes' / ANN / 'odd'
        odd.mkdir()
        (odd / 'drawing.svg').write_text('<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="red"/></svg>')
        (odd / 'large.svg').write_text('<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><!--' + 'x' * (2 << 20) + '--></svg>')
        (odd / 'broken.jpg').write_bytes(b'\xff\xd8\xff' + b'x' * 500)
        (odd / 'torn.jpg').write_bytes(b'\xff\xd8\xff' + b'x' * (2 << 20))
        (odd / 'renamed.png').write_bytes(png(7))
        browser = play.chromium.launch(headless=True, channel=a.channel)
        with f.server(binary, root, web, port):
            context = browser.new_context(viewport={'width': 1280, 'height': 800}, locale='en-US', service_workers='block', bypass_csp=True)
            page, errors, asked, originals = context.new_page(), [], [], []
            page.set_default_timeout(20000)
            page.on('pageerror', lambda error: errors.append(str(error)))
            page.on('request', lambda request: asked.append(request.url) if THUMB.search(request.url) else originals.append(request.url) if '/files/preview' in request.url else None)
            until = lambda expression: page.wait_for_function(expression)

            def arrives(requests):
                for _ in range(200):
                    if requests:
                        return
                    page.wait_for_timeout(50)
            page.goto(f'http://127.0.0.1:{port}/?path=trip')
            page.wait_for_selector('#login:not(.hidden) [name=username]')
            page.fill('#loginForm [name=username]', 'ann')
            page.fill('#loginForm [name=password]', f.PASSWORD)

            # The server is busy the first time each picture is asked for, and tells how many come at once.
            page.evaluate("""()=>{
                window.open_=0;window.most=0;const set=Object.getOwnPropertyDescriptor(HTMLImageElement.prototype,'src');
                Object.defineProperty(HTMLImageElement.prototype,'src',{...set,set(value){if(String(value).includes('/files/thumbnail')){open_++;setTimeout(()=>{most=Math.max(most,open_)});const end=()=>{open_--};this.addEventListener('load',end,{once:true});this.addEventListener('error',end,{once:true});}set.set.call(this,value);}});
            }""")
            seen = set()

            def busy(route):
                url = route.request.url
                if url in seen:
                    return route.continue_()
                seen.add(url)
                route.fulfill(status=503, body='{}')
            page.route(THUMB, busy)
            page.press('#loginForm [name=password]', 'Enter')
            page.wait_for_selector('.file-row[data-path="trip/p000.png"]')
            until("()=>[...document.querySelectorAll('.file-row')].slice(0,8).every(x=>x.querySelector('.has-thumb img')?.naturalWidth)")
            check('list: pictures come although the server was busy', True)
            check('list: a few at a time', page.evaluate('most') in range(2, 7), page.evaluate('most'))
            check('list: no original instead', not originals, originals[:3])
            check('list: only near the screen', len(seen) < 45, len(seen))
            page.unroute(THUMB)

            # A picture that is there keeps its place when the list is loaded again.
            page.evaluate("()=>{document.querySelector('.file-row .has-thumb img').mark=1;return loadFiles()}")
            check('list: loaded again, the pictures stay', page.evaluate("document.querySelector('.file-row .has-thumb img').mark") == 1)

            # Scrolled past: only what one stops at is fetched.
            asked.clear()
            hold = []
            page.route(THUMB, lambda route: hold.append(route))
            page.evaluate("setGallery(true)")
            page.wait_for_selector('.media-card')
            page.wait_for_timeout(300)
            check('gallery: a few at a time', len(hold) <= 6, len(hold))
            for _ in range(30):
                page.evaluate("[...document.querySelectorAll('.media-card')].at(-1).scrollIntoView({behavior:'instant'})")
                page.wait_for_timeout(20)
            page.unroute(THUMB)
            for route in hold:
                try:
                    route.continue_()
                except Exception:  # the page gave this request up meanwhile
                    pass
            until("()=>[...document.querySelectorAll('.media-card')].at(-1).querySelector('img')?.naturalWidth")
            check('gallery: what one scrolled to comes first', page.evaluate("[...document.querySelectorAll('.media-card img')].length") < 100, page.evaluate("[...document.querySelectorAll('.media-card img')].length"))
            check('gallery: one address for each picture, no jobs', not page.evaluate("performance.getEntriesByType('resource').some(x=>x.name.includes('/media/derivatives'))"))

            # The second visit takes them from the browser.
            page.evaluate("[...document.querySelectorAll('.media-card')][0].scrollIntoView({behavior:'instant'})")
            until("()=>document.querySelectorAll('.media-card').length>=12&&[...document.querySelectorAll('.media-card')].slice(0,12).every(x=>x.querySelector('img')?.naturalWidth)")
            page.evaluate("performance.clearResourceTimings()")
            page.evaluate("setGallery(false)")
            page.wait_for_selector('.file-row .has-thumb img')
            page.evaluate("setGallery(true)")
            until("()=>document.querySelectorAll('.media-card').length>=12&&[...document.querySelectorAll('.media-card')].slice(0,12).every(x=>x.querySelector('img')?.naturalWidth)")
            sent = page.evaluate("performance.getEntriesByType('resource').filter(x=>/p0(0.|1[01])\\.png/.test(x.name)&&x.transferSize>0).length")
            check('gallery: seen before, nothing is sent again', sent == 0, sent)

            # Nothing is fetched behind an open photo.
            page.evaluate("()=>{document.querySelector('.media-card').click()}")
            page.wait_for_selector('#viewer:not(.hidden)')
            asked.clear()
            page.evaluate("ShNASThumbnails.watch(document.querySelectorAll('.media-card')[1],{url:'/api/v2/files/thumbnail?scope=home&path=trip/p077.png&v=77',show(){window.shown=1}})")
            page.wait_for_timeout(400)
            check('behind an open photo nothing is fetched', not [x for x in asked if 'v=77' in x], asked)
            page.evaluate("closeViewer()")
            until("()=>window.shown===1")
            check('and it goes on when the photo is closed', True)

            # A place that is asked for anew forgets what was asked before, whatever becomes of that.
            held = []
            page.route(re.compile('v=old'), lambda route: held.append(route))
            page.evaluate("""()=>{const card=document.querySelectorAll('.media-card')[2];window.got=[];
                ShNASThumbnails.watch(card,{url:'/api/v2/files/thumbnail?scope=home&path=trip/p078.png&v=old',show(){got.push('old')},fail(){got.push('old failed')}});}""")
            arrives(held)
            page.evaluate("""()=>ShNASThumbnails.watch(document.querySelectorAll('.media-card')[2],{url:'/api/v2/files/thumbnail?scope=home&path=trip/p078.png&v=new',show(){got.push('new')},fail(){got.push('new failed')}})""")
            until("()=>got.length>0")
            check('the old request was on its way', len(held) == 1, len(held))
            for route in held:
                route.fulfill(status=404, body='{}')
            page.wait_for_timeout(500)
            check('only the newer request for a place counts', page.evaluate('got') == ['new'], page.evaluate('got'))
            page.unroute(re.compile('v=old'))

            # Which failures are worth another try.
            tries = []
            answer = {}

            def refuse(route):
                tries.append(route.request.url)
                route.fulfill(status=answer['status'], content_type='application/json', body=json.dumps({'error': {'code': answer['code']}}))
            page.route('**/api/v2/files/thumbnail*v=no*', refuse)
            for status, code, most, again in ((503, 'render-sandbox-unavailable', 2, False), (503, 'antivirus-scan-unavailable', 2, True), (400, 'thumbnail-failed', 2, False), (400, 'render-timeout', 2, True), (502, '', 4, None), (503, 'scheduler-interactive-busy', 4, None)):
                tries.clear()
                answer.update(status=status, code=code)
                page.evaluate(f"""()=>{{window.told=null;ShNASThumbnails.watch(document.querySelectorAll('.media-card')[3],{{url:'/api/v2/files/thumbnail?scope=home&path=x&v=no{code}',fail(again){{told=again}}}})}}""")
                page.wait_for_timeout(1500)
                check(f'{status} {code or "without a code"}: ' + ('tried again' if again is None else 'final'), len(tries) == most and page.evaluate('told') == again, (len(tries), page.evaluate('told')))
            page.unroute('**/api/v2/files/thumbnail*v=no*')

            # A photo renamed before its picture came.
            slow = []
            page.route('**/api/v2/files/thumbnail*p070.png*', lambda route: slow.append(route))
            page.evaluate("[...document.querySelectorAll('.media-card')].find(x=>x.dataset.mediaPath.endsWith('p070.png')).scrollIntoView({behavior:'instant'})")
            arrives(slow)
            asked.clear()
            check('a photo without its picture yet', len(slow) == 1 and page.evaluate("ShNASGallery.rename('trip/p070.png','odd/renamed.png','renamed.png')"), len(slow))
            until("()=>[...document.querySelectorAll('.media-card')].some(x=>x.dataset.mediaPath==='odd/renamed.png'&&x.querySelector('img')?.naturalWidth)")
            check('renamed, it is asked for by its new name', bool([x for x in asked if 'renamed' in x]), asked)
            for route in slow:
                route.abort()
            page.unroute('**/api/v2/files/thumbnail*p070.png*')

            # What the server does not make small.
            originals.clear()
            asked.clear()
            page.evaluate("()=>{setGallery(false);path='odd';syncRoute(true);return loadFiles()}")
            page.wait_for_selector('.file-row[data-path="odd/torn.jpg"]')
            until("()=>document.querySelector(`.file-row[data-path='odd/drawing.svg'] .has-thumb img`)?.naturalWidth")
            page.wait_for_timeout(1500)
            check('a small drawing shows itself', len([x for x in originals if 'drawing.svg' in x]) == 1 and not [x for x in originals if 'large' in x or 'torn' in x], originals)
            check('a large one and a torn photo keep their icon', page.locator('.has-thumb').count() == 2, page.locator('.has-thumb').count())
            page.evaluate("loadFiles()")
            page.wait_for_timeout(500)
            check('and are not asked for again and again', len([x for x in asked if 'torn' in x or 'broken' in x]) <= 4 and not [x for x in asked if 'svg' in x], asked)
            check('no script error', not errors, errors)
            context.close()
        browser.close()
    print('all passed' if not failed else f'{len(failed)} failed')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
