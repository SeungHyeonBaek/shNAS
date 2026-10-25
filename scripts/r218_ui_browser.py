#!/usr/bin/env python3
"""Regressions for default-theme isolation, responsive controls and motion.
Real frontend, synthetic loopback responses, no NAS account or file access.
"""
import argparse, contextlib, hashlib, http.server, json, mimetypes, threading, urllib.parse
from pathlib import Path
from playwright.sync_api import sync_playwright
from r214_ui_browser import ROWS, SETUP

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    web = Path(__file__).resolve().parents[1] / 'web'
    checks, errors = [], []

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args): pass
        def do_GET(self):
            path = urllib.parse.urlsplit(self.path).path
            status, kind = 200, 'application/json'
            if path.startswith('/api/'):
                status, data = 403, b'{"error":{"code":"fixture-only"}}'
            else:
                target = (web / ('index.html' if path == '/' else path.removeprefix('/assets/'))).resolve()
                if target.is_relative_to(web) and target.is_file():
                    data, kind = target.read_bytes(), mimetypes.guess_type(target.name)[0] or 'application/octet-stream'
                else: status, data = 404, b''
            self.send_response(status)
            self.send_header('Content-Type', kind)
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            with contextlib.suppress(BrokenPipeError): self.wfile.write(data)

    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f'http://127.0.0.1:{server.server_port}'
    with sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path='/snap/bin/chromium', args=['--disable-dev-shm-usage','--no-proxy-server'])
        for width, height in [(320,568),(360,800),(390,844),(430,932),(768,1024),(844,390),(1440,900)]:
            for theme in ['light','dark']:
                tag = f'{width}-{theme}'
                ctx = browser.new_context(viewport={'width':width,'height':height}, has_touch=width<1000, is_mobile=width<1000, service_workers='block', locale='ko-KR')
                page = ctx.new_page()
                js = []
                page.on('pageerror', lambda e: js.append(str(e)))
                page.route('**/*', lambda r: r.continue_() if r.request.url.startswith(base+'/') else r.abort())
                def check(name, value):
                    checks.append({'name':tag+' '+name,'passed':bool(value)})
                    if not value: print('FAIL '+tag+' '+name+' '+str(page.locator('.head-actions .search').evaluate("e=>({box:e.getBoundingClientRect().toJSON(),style:getComputedStyle(e).cssText,transform:getComputedStyle(e).transform,translate:getComputedStyle(e).translate,position:getComputedStyle(e).position,left:getComputedStyle(e).left})")), flush=True)
                try:
                    page.goto(base, wait_until='domcontentloaded')
                    page.wait_for_function("typeof renderFiles==='function' && !!window.ShNASUIDetails")
                    page.wait_for_timeout(500)
                    page.evaluate("showLogin()")
                    check('logged-out shell and navigation hidden', page.locator('#app').is_hidden() and page.locator('#mobileUpload').is_hidden())
                    page.evaluate(SETUP, ROWS)
                    page.evaluate("theme=>{setCustomTheme('default');setTheme(theme);document.querySelector('#count').textContent='8개 항목';}", theme)
                    page.wait_for_timeout(100)
                    check('optional decorations hidden without theme stylesheet', page.locator('.p4-home-frame:visible,.p4-rail-team:visible,.p4-auth-lobby:visible,.p4-console:visible,.p4-subpage-cover:visible').count()==0)
                    check('first file is discoverable without decorative scrolling', page.locator('#fileList>.file-row').first.bounding_box()['y'] < (height-80 if height>500 else 500))
                    check('page fits viewport', page.evaluate('document.documentElement.scrollWidth<=innerWidth+1'))
                    check('hidden capability controls stay hidden', page.evaluate("[...document.querySelectorAll('#app .hidden,#app [hidden]')].every(e=>!e.getClientRects().length)"))
                    check('search is a single surface', page.locator('#search').evaluate("e=>getComputedStyle(e).borderTopWidth==='0px' && getComputedStyle(e).backgroundColor==='rgba(0, 0, 0, 0)'"))
                    search = page.locator('.head-actions .search').bounding_box()
                    check('search stays inside gutters', search['x']>=12 and search['x']+search['width']<=width-12)
                    page.locator('#search').fill('fixture')
                    clear = page.locator('.ui-search-clear').bounding_box()
                    check('search clear has a 44px target', clear['width']>=43.5 and clear['height']>=43.5)
                    page.locator('.ui-search-clear').click()
                    if width<=768:
                        check('sort label is readable', page.locator('.col-sort[data-sort=name] span').bounding_box()['width']>=20)
                        account = page.locator('#accountMenu').bounding_box()
                        check('account stays in title row above full-width search', account['y']+account['height']<=search['y'])
                        check('density controls are touch sized', page.locator('.density button').evaluate_all('es=>es.every(e=>e.getBoundingClientRect().width>=44&&e.getBoundingClientRect().height>=44)'))
                        page.locator('#menu').click()
                        check('mobile drawer opens', page.locator('#rail').get_attribute('aria-hidden')=='false')
                        page.keyboard.press('Escape')
                        check('drawer closes and restores focus', page.evaluate("document.querySelector('#rail').inert && document.activeElement.id==='menu'"))
                    else:
                        check('mobile tools hidden on desktop', page.locator('#toolsMenu').is_hidden())
                    page.locator('#newFolder').click()
                    check('modal has a short entrance', page.locator('#modal').evaluate("e=>getComputedStyle(e).animationName==='shnas-surface-enter'"))
                    page.keyboard.press('Escape')
                    page.emulate_media(reduced_motion='reduce')
                    page.locator('#newFolder').click()
                    check('reduced motion removes modal entrance', page.locator('#modal').evaluate("e=>getComputedStyle(e).animationName==='none'"))
                    page.keyboard.press('Escape')
                    page.evaluate("rowMenu('<button type=\"button\">작업 메뉴</button>',document.querySelector('#accountMenu'))")
                    check('reduced motion removes menu entrance', page.locator('#rowMenu').evaluate("e=>getComputedStyle(e).animationName==='none'"))
                    page.evaluate('closeRowMenu(false)')
                    page.emulate_media(reduced_motion='no-preference')
                    page.screenshot(path=str(args.output/(tag+'-files.png')))
                    page.evaluate("setCustomTheme('persona4')")
                    page.wait_for_function("document.querySelector('#shnasOptionalTheme')?.dataset.state==='ready'")
                    check('explicit Persona theme still renders', page.locator('#persona4Frame').is_visible())
                    page.evaluate("setCustomTheme('default')")
                    page.wait_for_timeout(100)
                    check('switching back hides decoration again', page.locator('#persona4Frame').is_hidden())
                    check('files survive theme round trip', page.locator('#fileList>.file-row').count()==len(ROWS))
                    check('no JavaScript exceptions', not js)
                except Exception as error:
                    print(tag+' '+str(error), flush=True)
                    errors.append({'case':tag,'error':str(error),'javascript':js})
                    with contextlib.suppress(Exception): page.screenshot(path=str(args.output/(tag+'-failure.png')))
                finally: ctx.close()
        browser.close()
    server.shutdown()
    result = {'passed':not errors and all(c['passed'] for c in checks),'count':len(checks),'checks':checks,'errors':errors,'source_sha256':{name:hashlib.sha256((web/name).read_bytes()).hexdigest() for name in ['index.html','sw.js','ui-refinement-r218.css']},'physical_device_test':False}
    (args.output/'result.json').write_text(json.dumps(result,ensure_ascii=False,indent=2))
    print(json.dumps({'passed':result['passed'],'count':len(checks),'errors':errors},ensure_ascii=False))
    return 0 if result['passed'] else 1

if __name__=='__main__': raise SystemExit(main())
