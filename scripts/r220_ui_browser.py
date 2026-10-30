#!/usr/bin/env python3
"""Regressions for default-theme isolation, responsive controls and motion.
Real frontend, synthetic loopback responses, no NAS account or file access.
"""
import argparse, contextlib, hashlib, http.server, json, mimetypes, threading, urllib.parse
from pathlib import Path
from playwright.sync_api import sync_playwright
from r214_ui_browser import ROWS, SETUP, SHOW

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--quick',action='store_true')
    parser.add_argument('--calendar-only',action='store_true',help='Measure calendar layout across all sizes without repeating unrelated commands')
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
        for width, height in ([(390,844),(1440,900)] if args.quick else [(320,568),(360,800),(390,844),(430,932),(768,1024),(844,390),(1440,900)]):
            for theme in ['light','dark']:
                tag = f'{width}-{theme}'
                ctx = browser.new_context(viewport={'width':width,'height':height}, has_touch=width<1000, is_mobile=width<1000, service_workers='block', locale='ko-KR')
                page = ctx.new_page();page.set_default_timeout(5000)
                js = []
                page.on('pageerror', lambda e: js.append(str(e)))
                page.route('**/*', lambda r: r.continue_() if r.request.url.startswith(base+'/') else r.abort())
                def check(name, value):
                    checks.append({'name':tag+' '+name,'passed':bool(value)})
                    if not value: print('FAIL '+tag+' '+name+' '+str(page.evaluate("({active:document.activeElement?.outerHTML?.slice(0,300),dialog:document.querySelector('#designCommand').open})")),flush=True)
                try:
                    page.goto(base, wait_until='domcontentloaded')
                    page.wait_for_function("typeof renderFiles==='function' && !!window.ShNASUIDetails")
                    page.wait_for_timeout(500)
                    page.evaluate("showLogin()")
                    page.screenshot(path=str(args.output/(tag+'-login.png')))
                    check('login uses real controls without decorative artwork',page.locator('[data-design-art],img[src*=vault-art]').count()==0)
                    check('login fits viewport',page.evaluate('document.documentElement.scrollWidth<=innerWidth+1'))
                    page.keyboard.press('Control+k')
                    check('quick actions cannot open logged out',not page.locator('#designCommand').evaluate('e=>e.open'))
                    check('logged-out shell and navigation hidden', page.locator('#app').is_hidden() and page.locator('#mobileUpload').is_hidden())
                    page.evaluate(SETUP, ROWS)
                    page.evaluate("theme=>{setCustomTheme('default');setTheme(theme);document.querySelector('#count').textContent='8개 항목';}", theme)
                    page.wait_for_timeout(100)
                    if not args.calendar_only:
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
                            page.locator('.design-density summary').click()
                            check('density controls are touch sized', page.locator('.density button').evaluate_all('es=>es.every(e=>e.getBoundingClientRect().width>=44&&e.getBoundingClientRect().height>=44)'))
                            page.keyboard.press('Escape');page.wait_for_timeout(80)
                            page.locator('#menu').click()
                            check('mobile drawer opens', page.locator('#rail').get_attribute('aria-hidden')=='false')
                            page.keyboard.press('Escape');page.wait_for_timeout(80)
                            check('drawer closes and restores focus', page.evaluate("document.querySelector('#rail').inert && document.activeElement.id==='menu'"))
                        else:
                            check('more tools reachable on desktop', page.locator('#toolsMenu').is_visible())
                        page.locator('.design-density summary').click()
                        page.locator('.density [data-density=roomy]').click()
                        check('density applies and closes with focus restored',page.evaluate("document.documentElement.dataset.density==='roomy'&&!document.querySelector('.design-density').open&&document.activeElement.matches('.design-density summary')"))
                        page.locator('.design-density summary').click();page.locator('.density [data-density=cozy]').click()
                        page.locator('#accountMenu').focus();page.wait_for_timeout(120);page.keyboard.press('Control+k')
                        check('keyboard opens quick actions and focuses search',page.evaluate("document.querySelector('#designCommand').open&&document.activeElement.id==='designCommandQuery'"))
                        page.wait_for_timeout(220);page.screenshot(path=str(args.output/(tag+'-command.png')))
                        box=page.locator('#designCommand').bounding_box()
                        check('command dialog fits viewport',box['x']>=0 and box['y']>=0 and box['x']+box['width']<=width+1 and box['y']+box['height']<=height+1)
                        page.keyboard.press('ArrowUp')
                        check('up arrow from search reaches final action',page.locator('.design-command-action').last.evaluate('e=>e===document.activeElement'))
                        page.keyboard.press('Escape');page.wait_for_timeout(80)
                        check('command Escape restores opener',page.evaluate("!document.querySelector('#designCommand').open&&document.activeElement.id==='accountMenu'"))
                        page.keyboard.press('Control+k');page.evaluate('window.shnasHandleMediaBack()');page.wait_for_timeout(80)
                        check('native Back closes quick actions first',not page.locator('#designCommand').evaluate('e=>e.open'))
                        page.keyboard.press('Control+k');page.locator('#designCommandQuery').fill('ZZZNOACTION')
                        check('no matching action besides file search',page.locator('.design-command-action').count()==1 and 'ZZZNOACTION' in page.locator('.design-command-action').first.inner_text())
                        page.locator('#designCommandQuery').fill('새 폴더');page.locator('.design-command-action',has_text='새 폴더').filter(has_not_text='파일에서 검색').first.click()
                        check('command invokes existing folder modal',page.locator('#modal').evaluate('e=>e.open') and not page.locator('#designCommand').evaluate('e=>e.open'))
                        page.keyboard.press('Escape');page.wait_for_timeout(80)
                        page.evaluate("document.querySelector('#newFolder').classList.add('hidden')");page.keyboard.press('Control+k');page.locator('#designCommandQuery').fill('새 폴더')
                        check('hidden capability is not exposed',page.locator('.design-command-action').filter(has_not_text='파일에서 검색').count()==0)
                        page.keyboard.press('Escape');page.wait_for_timeout(80);page.evaluate("document.querySelector('#newFolder').classList.remove('hidden')")
                        page.keyboard.press('Control+k');page.locator('#designCommandQuery').fill('파일 검색');page.keyboard.press('Enter');page.wait_for_timeout(50)
                        check('command search action focuses actual search',page.locator('#search').evaluate('e=>e===document.activeElement'))
                        page.evaluate("locale='en';applyLocale()");page.wait_for_timeout(50);page.keyboard.press('Control+k')
                        check('command labels follow language',page.locator('#designCommandTitle').inner_text()=='What would you like to do?')
                        page.keyboard.press('Escape');page.wait_for_timeout(80);page.evaluate("locale='ko';applyLocale()")
                        page.evaluate("document.querySelector('#viewer').classList.remove('hidden')");page.keyboard.press('Control+k')
                        check('media viewer owns shortcuts while open',not page.locator('#designCommand').evaluate('e=>e.open'))
                        page.evaluate("document.querySelector('#viewer').classList.add('hidden')")
                        if width<=768:
                            page.locator('#menu').click();page.locator('#designQuickStart').click()
                            check('touch drawer opens quick actions',page.locator('#designCommand').evaluate('e=>e.open'))
                            page.keyboard.press('Escape');page.wait_for_timeout(80);page.keyboard.press('Escape');page.wait_for_timeout(80)
                        else:
                            page.locator('#designCommandButton').click()
                            check('desktop launcher opens quick actions',page.locator('#designCommand').evaluate('e=>e.open'))
                            page.keyboard.press('Escape');page.wait_for_timeout(80)
                        page.locator('#newFolder').click()
                        check('modal has a short entrance', page.locator('#modal').evaluate("e=>getComputedStyle(e).animationName==='shnas-surface-enter'"))
                        page.keyboard.press('Escape');page.wait_for_timeout(80)
                        page.emulate_media(reduced_motion='reduce')
                        page.locator('#newFolder').click()
                        check('reduced motion removes modal entrance', page.locator('#modal').evaluate("e=>getComputedStyle(e).animationName==='none'"))
                        page.keyboard.press('Escape');page.wait_for_timeout(80)
                        page.evaluate("rowMenu('<button type=\"button\">작업 메뉴</button>',document.querySelector('#accountMenu'))")
                        check('reduced motion removes menu entrance', page.locator('#rowMenu').evaluate("e=>getComputedStyle(e).animationName==='none'"))
                        page.evaluate('closeRowMenu(false)')
                        page.keyboard.press('Control+k')
                        check('reduced motion removes command animation',page.locator('#designCommand').evaluate("e=>getComputedStyle(e).animationName==='none'"))
                        page.keyboard.press('Escape');page.wait_for_timeout(80)
                        page.emulate_media(reduced_motion='no-preference')
                        page.evaluate("document.querySelector('#mainContent').scrollTop=0;window.scrollTo(0,0)");page.mouse.move(0,0);page.wait_for_timeout(250)
                        page.screenshot(path=str(args.output/(tag+'-files.png')))
                        page.locator('#viewToggle').click();page.evaluate("document.querySelector('#mainContent').scrollTop=0;window.scrollTo(0,0)");page.mouse.move(0,0);page.wait_for_timeout(250);page.screenshot(path=str(args.output/(tag+'-grid.png')));page.locator('#viewToggle').click()
                    page.evaluate(SHOW,'calendar')
                    page.evaluate("pimCalendars=[{id:'fixture',display_name:'내 캘린더',color:'#24664d',read_only:false}];calendarCollectionId=pimSelect(document.querySelector('#calendarCollection'),pimCalendars,'fixture');calendarAnchor=new Date(2026,9,1);calendarSelectedDateKey='2026-10-18';pimEvents=[];renderCalendarWeekdays();renderCalendar();")
                    page.wait_for_timeout(240)
                    for language in ['ko','en']:
                        page.evaluate("lang=>{locale=lang;applyLocale();calendarAnchor=new Date(2026,lang==='en'?8:9,1);document.querySelector('#calendarRange').textContent=pimRangeLabel(calendarAnchor);renderCalendarWeekdays();renderCalendar();}",language)
                        page.wait_for_timeout(100)
                        geometry=page.evaluate("""()=>{
                            const ids=['calendarToday','calendarPrev','calendarRange','calendarNext'];
                            const boxes=ids.map(id=>{const e=document.getElementById(id),b=e.getBoundingClientRect();return {id,x:b.x,y:b.y,w:b.width,h:b.height,cy:b.y+b.height/2}});
                            const text=['calendarToday','calendarRange'].map(id=>{const e=document.getElementById(id),b=e.getBoundingClientRect(),r=document.createRange();r.selectNodeContents(e);const t=r.getBoundingClientRect();return {id,offset:Math.abs(t.y+t.height/2-b.y-b.height/2),fits:t.width<=b.width-2}});
                            const icons=['calendarPrev','calendarNext'].map(id=>{const b=document.getElementById(id).getBoundingClientRect(),s=document.querySelector('#'+id+' svg').getBoundingClientRect();return Math.abs(s.y+s.height/2-b.y-b.height/2)});
                            return {boxes,text,icons,fits:document.documentElement.scrollWidth<=innerWidth+1};
                        }""")
                        check(language+' calendar collection has its real label',page.locator('#calendarCollection option:checked').inner_text()=='내 캘린더')
                        check(language+' day cells remain inside calendar',page.locator('#calendarGrid .calendar-day-select').evaluate_all('es=>es.every(e=>{const a=e.getBoundingClientRect(),b=e.closest(".calendar-day").getBoundingClientRect();return a.width>=Math.min(44,b.width-2)-.6&&a.height>=44&&a.x>=b.x-1&&a.right<=b.right+1})'))
                        actions=page.locator('#newEvent,#refreshCalendar').evaluate_all('es=>es.map(e=>{const r=e.getBoundingClientRect();return r.y+r.height/2})')
                        check(language+' primary actions stay in one row',max(actions)-min(actions)<.6)
                        check(language+' calendar equal control heights',all(abs(b['h']-44)<.6 for b in geometry['boxes']))
                        check(language+' calendar controls share vertical center',max(b['cy'] for b in geometry['boxes'])-min(b['cy'] for b in geometry['boxes'])<.6)
                        check(language+' calendar labels vertically centered',all(t['offset']<=2 for t in geometry['text']))
                        check(language+' calendar labels fit their cells',all(t['fits'] for t in geometry['text']))
                        check(language+' calendar icons vertically centered',all(d<.6 for d in geometry['icons']))
                        check(language+' calendar fits viewport',geometry['fits'])
                        if not all(t['offset']<=2 and t['fits'] for t in geometry['text']):print(tag+' '+language+' geometry '+str(geometry),flush=True)
                        page.screenshot(path=str(args.output/(tag+'-calendar-'+language+'.png')))
                    page.evaluate("locale='ko';applyLocale()")
                    if not args.calendar_only:
                        page.evaluate(SHOW,'settings');page.evaluate('loadSettings()');page.wait_for_timeout(100);page.screenshot(path=str(args.output/(tag+'-settings.png')))
                        page.evaluate(SHOW,'files');page.evaluate(SETUP,ROWS)
                        page.evaluate("setCustomTheme('persona4')")
                        page.wait_for_function("document.querySelector('#shnasOptionalTheme')?.dataset.state==='ready'")
                        check('compact launcher respects Persona theme',page.locator('#designQuickStart').is_hidden())
                        check('explicit Persona theme still renders', page.locator('#persona4Frame').is_visible())
                        page.evaluate("setCustomTheme('default')")
                        page.wait_for_timeout(100)
                        check('switching back hides decoration again', page.locator('#persona4Frame').is_hidden())
                        check('files survive theme round trip', page.locator('#fileList>.file-row').count()==len(ROWS))
                        check('no JavaScript exceptions', not js)
                    else:
                        check('no JavaScript exceptions',not js)
                except Exception as error:
                    print(tag+' '+str(error), flush=True)
                    errors.append({'case':tag,'error':str(error),'javascript':js})
                    with contextlib.suppress(Exception): page.screenshot(path=str(args.output/(tag+'-failure.png')))
                finally: ctx.close()
        browser.close()
    server.shutdown()
    result = {'passed':not errors and all(c['passed'] for c in checks),'count':len(checks),'checks':checks,'errors':errors,'source_sha256':{name:hashlib.sha256((web/name).read_bytes()).hexdigest() for name in ['index.html','sw.js','ui-design-r220.css','ui-design-r220.js']},'physical_device_test':False,'calendar_only':args.calendar_only,'quick':args.quick}
    (args.output/'result.json').write_text(json.dumps(result,ensure_ascii=False,indent=2))
    print(json.dumps({'passed':result['passed'],'count':len(checks),'errors':errors},ensure_ascii=False))
    return 0 if result['passed'] else 1

if __name__=='__main__': raise SystemExit(main())
