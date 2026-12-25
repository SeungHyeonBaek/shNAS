#!/usr/bin/env python3
"""An upload goes on after a lost connection, a session the server gave up and a page the phone closed;
it never starts by itself while another tab is sending it, and the screen stays on meanwhile."""
import argparse, os, shutil, sqlite3, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

ANN = 'a1b2c3d4-0000-4000-8000-000000000021'
# Waiting between attempts takes seconds; the test does not have to. A stand-in for the screen lock counts.
QUICK = """(()=>{const wait=window.setTimeout;window.setTimeout=(fn,ms,...rest)=>wait(fn,ms>=400&&ms<=15000?ms/40:ms,...rest);
window.lit=[];Object.defineProperty(navigator,'wakeLock',{configurable:true,value:{request:async()=>{lit.push('on');const lock=new EventTarget();lock.release=async()=>{lit.push('off')};return lock}}});
// The second part finds no server. Cut here and without its 8 MB: a watched browser takes seconds to copy them each time.
const {open,send}=XMLHttpRequest.prototype;
XMLHttpRequest.prototype.open=function(method,url,...rest){this.cut=window.cut&&String(url).endsWith('part=1');return open.call(this,method,this.cut?'http://127.0.0.1:9/':url,...rest)};
XMLHttpRequest.prototype.send=function(body){return send.call(this,this.cut?null:body)}})()"""
SECOND = '**/api/v2/uploads/resumable/*?part=1'
STATES = "uploads.map(u=>u.status).join()"
KEPT = "stored=>offlineDb().then(db=>new Promise(done=>{const ask=db.transaction('uploads').objectStore('uploads').getAllKeys();ask.onsuccess=()=>done(ask.result.length)}))"
WAKE = "document.dispatchEvent(new Event('visibilitychange'))"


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

    with tempfile.TemporaryDirectory(prefix='shnas-resume-') as temp, sync_playwright() as pw:
        web, root, port = Path(temp) / 'web', Path(temp) / 'data', freeport()
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        root.mkdir()
        with f.server(a.binary.resolve(), root, web, port):
            pass
        home = root / 'homes' / ANN
        home.mkdir(parents=True, exist_ok=True)

        def sql(text, *values):
            with sqlite3.connect(root / '.shnas.db', timeout=20) as db:
                rows = db.execute(text, values).fetchall()
            db.close()
            return rows
        sql("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,1073741824,'active',?,0,0)", ANN, f.verifier(), int(time.time()))
        files = {}
        for name in ('lost', 'paused', 'expired', 'closed', 'dropped'):
            files[name] = Path(temp) / f'{name}.bin'
            files[name].write_bytes(os.urandom(20 * 1024 * 1024))
        files['small'] = Path(temp) / 'small.bin'
        files['small'].write_bytes(os.urandom(4000))
        same = lambda name: (home / f'{name}.bin').is_file() and (home / f'{name}.bin').read_bytes() == files[name].read_bytes()

        browser = pw.chromium.launch(headless=True, channel=a.channel)
        with f.server(a.binary.resolve(), root, web, port):
            errors = []
            # Not a private window: Safari keeps no files there.
            context = pw.chromium.launch_persistent_context(str(Path(temp) / 'profile'), headless=True, channel=a.channel, viewport={'width': 390, 'height': 844}, locale='ko-KR', service_workers='block', bypass_csp=True, has_touch=True, is_mobile=True)
            context.add_init_script(QUICK)
            context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{ANN}','1')")

            def opened(sign_in=False):
                page = context.new_page()
                page.set_default_timeout(60000)
                page.on('pageerror', lambda error: errors.append(str(error)))
                page.sent = []
                page.on('request', lambda r: page.sent.append(r.url.split('/')[-1]) if r.method in ('PUT', 'POST') and '/uploads/resumable' in r.url else None)
                page.goto(f'http://127.0.0.1:{port}/')
                if sign_in:
                    page.fill('#loginForm [name=username]', 'ann')
                    page.fill('#loginForm [name=password]', f.PASSWORD)
                    page.press('#loginForm [name=password]', 'Enter')
                page.wait_for_selector('#app:not(.hidden)')
                page.wait_for_load_state('networkidle')
                return page
            state = lambda page, wanted: page.wait_for_function(f"{STATES}==='{wanted}'")
            pick = lambda page, *names: page.set_input_files('#fileInput', [files[name] for name in names])
            parts = lambda page, part: sum(url.endswith(f'part={part}') for url in page.sent)

            def kept(page, wanted):
                """Waits until that many files are kept in the browser. wait_for_function takes a promise for a yes."""
                for _ in range(100):
                    if page.evaluate(KEPT) == wanted:
                        return
                    page.wait_for_timeout(100)
                raise SystemExit(f'FAILED: {wanted} files kept, there are {page.evaluate(KEPT)}')
            clear = lambda page: page.evaluate("uploads=uploads.filter(u=>u.status!=='done');renderUploads()")
            shot = lambda page, name: a.shots and (page.wait_for_timeout(300), page.screenshot(path=str(a.shots / f'resume-{name}.png')))

            page = opened(sign_in=True)
            page.evaluate('window.cut=true')
            pick(page, 'lost')
            page.wait_for_function("lit.join()==='on'")
            check('the screen stays on while a file is sent, and the page says why', page.is_visible('#uploadPanelHint'))
            state(page, 'failed')
            page.wait_for_function("lit.join()==='on,off'")
            check('and may go dark afterwards', not page.is_visible('#uploadPanelHint'))
            page.evaluate('window.cut=false')
            page.evaluate(WAKE)
            state(page, 'done')
            check('after a lost connection the upload goes on by itself', same('lost'))
            check('without sending what had arrived', parts(page, 0) == 1, page.sent)
            clear(page)

            page.evaluate('window.cut=true')
            pick(page, 'dropped')
            state(page, 'failed')
            page.route('**/api/v2/uploads/resumable/*', lambda route: route.abort())
            page.click('#uploadQueue [data-cancel]')
            page.wait_for_function("uploads[0].status==='failed'&&!uploads[0].canceling")
            page.unroute('**/api/v2/uploads/resumable/*')
            page.evaluate('window.cut=false')
            page.evaluate(WAKE)
            page.wait_for_timeout(400)
            check('what was cancelled without a connection is not sent later', page.evaluate(STATES) == 'failed' and not same('dropped'), page.evaluate(STATES))
            page.click('#uploadQueue [data-cancel]')
            page.wait_for_function("uploads.length===0")
            page.route('**/api/v2/me', lambda route: route.abort())
            page.evaluate("dispatchEvent(new Event('online'))")
            page.wait_for_timeout(400)
            check('a page in use stays open without a connection', page.is_visible('#app') and page.evaluate("me.username") == 'ann')
            page.unroute('**/api/v2/me')

            held = []
            page.route(SECOND, lambda route: held.append(route))
            pick(page, 'paused')
            page.wait_for_function("uploads[0]?.offset>0")
            page.click('#uploadQueue [data-pause]')
            page.evaluate(WAKE)
            page.wait_for_timeout(500)
            check('a pause stays a pause', page.evaluate(STATES) == 'paused', page.evaluate(STATES))
            page.unroute(SECOND)
            page.click('#uploadPanelResumeAll')
            state(page, 'done')
            clear(page)

            page.route(SECOND, lambda route: held.append(route))
            pick(page, 'expired')
            page.wait_for_function("uploads[0]?.offset>0")
            page.click('#uploadQueue [data-pause]')
            page.unroute(SECOND)
            sql("UPDATE upload_sessions SET state='expired' WHERE name='expired.bin'")
            page.click('#uploadPanelResumeAll')
            state(page, 'done')
            check('what the server gave up is sent again', same('expired') and not (home / 'expired (1).bin').exists())
            clear(page)
            check('finished files are not kept in the browser', page.evaluate(KEPT) == 0)

            page.route(SECOND, lambda route: held.append(route))
            page.route('**/api/v2/files/upload?*', lambda route: held.append(route))
            pick(page, 'closed', 'small')
            page.wait_for_function("uploads.length===2&&uploads[0].offset>0")
            kept(page, 2)
            for moment in ('in progress', 'that went on after a reload'):
                other = opened()
                other.wait_for_timeout(800)
                check(f'another tab leaves an upload {moment} alone', other.evaluate("uploads.length") == 0 and other.evaluate(KEPT) == 2)
                other.close()
                page.reload()
                page.wait_for_function("uploads.length===2&&uploads[0].status==='uploading'&&uploads[0].offset>0")
                page.wait_for_timeout(500)
            # The first try is made while the server cannot be reached, long after the last visit.
            page.evaluate("offlineClear('api')")
            page.close()
            page = context.new_page()
            page.route('**/api/v2/me', lambda route: route.abort())
            page.goto(f'http://127.0.0.1:{port}/')
            page.wait_for_selector('#login:not(.hidden)')
            check('without a connection nothing is thrown away', page.evaluate(KEPT) == 2, page.evaluate(KEPT))
            page.close()
            page = opened()
            state(page, 'paused,paused')
            check('after the page was closed the files are offered again', page.is_visible('#uploadPanel') and '재개' in page.inner_text('#uploadQueue'), page.inner_text('#uploadPanel'))
            check('and nothing is sent unasked', not page.sent, page.sent)
            check('every name can be read and nothing overlaps', page.evaluate("""[...document.querySelectorAll('.upload-row')].every(row=>{
                const box=[...row.children].map(node=>node.getBoundingClientRect()).filter(at=>at.width&&at.height),name=row.querySelector('b').getBoundingClientRect();
                return name.width>120&&box.every((a,i)=>box.every((b,k)=>k<=i||a.right<=b.left+1||b.right<=a.left+1||a.bottom<=b.top+1||b.bottom<=a.top+1))})"""))
            shot(page, 'offered')
            page.click('#uploadPanelResumeAll')
            state(page, 'done,done')
            check('they arrive complete', same('closed') and same('small'))
            # The second part may have slipped through while the page was closing.
            check('and what had arrived is not sent again', parts(page, 0) == 0 and parts(page, 1) <= 1, page.sent)
            clear(page)

            page.route(SECOND, lambda route: held.append(route))
            pick(page, 'dropped')
            page.wait_for_function("uploads[0]?.offset>0")
            kept(page, 1)
            page.close()
            page = opened()
            state(page, 'paused')
            page.evaluate("offlineWrite('uploads','from-an-older-version',{kind:'file',name:'x',size:1,file:new File(['x'],'x')})")
            page.click('#uploadPanelCancelAll')
            page.click('[data-confirm-accept]')
            page.wait_for_function("uploads.length===0")
            check('they can be dropped instead', sql("SELECT state FROM upload_sessions WHERE name='dropped.bin'")[0][0] == 'revoked', sql("SELECT state FROM upload_sessions WHERE name='dropped.bin'"))
            page.close()
            page = opened()
            kept(page, 0)
            check('and files nobody can claim are cleared away', page.evaluate("uploads.length") == 0)

            # Uploads to a secure folder that nobody can finish: only an incomplete one is removed on the server.
            asked = []

            def vault(route):
                item = route.request.url.split('/items/')[1].split('/')[0]
                if route.request.method == 'DELETE':
                    asked.append(item)
                    return route.fulfill(json={'v': 1, 'deleted': True})
                parts_there, status = {'half': ([0], 'uploading'), 'all': ([0, 1], 'uploading'), 'done': ([0, 1], 'complete')}[item]
                return route.fulfill(json={'v': 1, 'id': item, 'state': status, 'chunk_count': 2, 'received_parts': parts_there})
            page.evaluate("Promise.all(['half','all','done'].map(item=>offlineWrite('uploads','vault:'+item,{kind:'vault',item,owner:me.id,page:'closed',saved:Date.now()})))")
            page.route('**/api/v2/vault/items/**', vault)
            page.reload()
            kept(page, 1)
            check('space held by a half-sent secret is given back, finished ones are not touched', asked == ['half'], asked)
            page.evaluate("""()=>{pumpUploads=()=>{};saveQueue=()=>{};uploads=Array.from({length:300},(_,i)=>({kind:'file',name:`p${i}`,size:9,scope:'home',path:'',key:'k'+i,percent:0,offset:0,status:'queued',file:null,speedBps:0,speedUpdatedAt:0,error:''}));setUploadPanelDismissed(false);setUploadPanelExpanded(true);renderUploads()}""")
            page.wait_for_function("document.querySelectorAll('.upload-row').length===300")
            drawn = page.evaluate("""async()=>{const rows=[...document.querySelectorAll('.upload-row')];let draws=0;let moves=0;new MutationObserver(all=>{draws++;moves+=all.reduce((n,x)=>n+x.addedNodes.length,0)}).observe(document.querySelector('#uploadQueue'),{childList:true});
             for(let i=0;i<40;i++){uploads[i].status='done';uploads[i].percent=100;renderUploads();await null}
             for(let i=0;i<3;i++)await new Promise(r=>setTimeout(r,300));const now=[...document.querySelectorAll('.upload-row')];
             const told={draws,moves,changed:rows.filter((row,i)=>row!==now[i]).length,done:document.querySelectorAll('.upload-row[data-state=done]').length};uploads=[];renderUploads();return {...told,left:document.querySelectorAll('.upload-row').length}}""")
            check('of a long list only what changed is drawn, and not for every file', drawn['changed'] == 40 and drawn['done'] == 40 and drawn['draws'] <= 3 and drawn['moves'] == 40 and drawn['left'] == 0, drawn)
            pressed = page.evaluate("""async()=>{uploads=Array.from({length:100},(_,i)=>({kind:'file',name:`p${i}`,size:9,scope:'home',path:'',key:'k'+i,percent:0,offset:0,status:'queued',file:null,speedBps:0,speedUpdatedAt:0,error:''}));drawUploads();
             const real=cancelUpload,asked=[];cancelUpload=index=>asked.push(uploads[index]?.name);
             const button=document.querySelectorAll('.upload-row [data-cancel]')[10],gone=document.querySelectorAll('.upload-row [data-cancel]')[3];
             uploads.splice(3,1);renderUploads();button.click();gone.click();cancelUpload=real;uploads=[];drawUploads();return asked}""")
            check('a button is for its own file, also just after another one left the list', pressed == ['p10'], pressed)
            check('no script error', not errors, errors)

            plain = browser.new_context(service_workers='block', bypass_csp=True)
            plain.add_init_script("delete Crypto.prototype.randomUUID;Object.defineProperty(navigator,'locks',{value:undefined})")
            page = plain.new_page()
            page.goto(f'http://127.0.0.1:{port}/')
            page.wait_for_selector('#login:not(.hidden) #username')
            check('the sign-in page opens where there is no https', page.evaluate("typeof ShNASUploadResume.recover") == 'function')
        browser.close()
    print('FAILED: ' + ', '.join(failed) if failed else 'all passed')
    return bool(failed)


if __name__ == '__main__':
    sys.exit(main())
