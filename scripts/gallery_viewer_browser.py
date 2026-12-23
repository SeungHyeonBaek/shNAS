#!/usr/bin/env python3
"""Drive the web app in a real browser against a real server: what the gallery lists, what can be
done with an open file, and that files dropped on an encrypted folder are encrypted."""
import argparse, json, shutil, sqlite3, struct, sys, tempfile, time, zlib
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

USER = 'a1b2c3d4-0000-4000-8000-000000000001'
VAULT = '8c3574d3-1a7f-4ed6-91d2-66a40940fa9f'
DROP = '''([name,bytes])=>{const data=new DataTransfer();data.items.add(new File([new Uint8Array(bytes)],name,{type:'image/png'}));
 for(const type of ['dragenter','dragover','drop'])document.querySelector('#fileList').dispatchEvent(new DragEvent(type,{bubbles:true,cancelable:true,dataTransfer:data}))}'''


def png(shade):
    chunk = lambda kind, data: struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data))
    return b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', 64, 64, 8, 0, 0, 0, 0)) + chunk(b'IDAT', zlib.compress((b'\0' + bytes([shade % 256]) * 64) * 64)) + chunk(b'IEND', b'')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    p.add_argument('--shots', type=Path)
    p.add_argument('--channel', help='use an installed browser, such as chrome')
    p.add_argument('--view', choices=('desktop', 'phone'), help='check one of the two only')
    a = p.parse_args()
    failed = []

    def check(name, ok, detail=''):
        print('ok  ' if ok else 'FAIL', name, '' if ok else detail, flush=True)
        failed.extend([] if ok else [name])

    def explain(page, traffic, errors):
        """What was on the screen and which requests had no answer when a step did not finish."""
        print('STATE', page.evaluate('''() => ({viewer: document.querySelector('#viewer')?.className, title: document.querySelector('#viewerTitle')?.textContent, menu: document.querySelector('#rowMenu')?.innerText,
            modal: document.querySelector('#modal')?.open && document.querySelector('#modal').innerText.slice(0, 300), toast: document.querySelector('#toast')?.textContent, focus: document.activeElement?.id || document.activeElement?.tagName})'''))
        print('ERRORS', errors, *traffic[-40:], sep='\n  ', flush=True)

    with tempfile.TemporaryDirectory(prefix='shnas-gallery-') as temp, sync_playwright() as pw:
        # Without compressed copies a working folder may hold from an earlier build.
        web = Path(temp) / 'web'
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        for width, height, touch in ((1280, 900, False), (390, 844, True)):
            if a.view and (a.view == 'phone') != touch:
                continue
            root, port = Path(temp) / f'data{width}', freeport()
            root.mkdir()
            with f.server(a.binary.resolve(), root, web, port):
                pass
            home = root / 'homes' / USER
            for path in ('one.png', 'two.png', 'three.png', 'trip/inside.png', f'__shnas_secure_folder__/{VAULT}/left.png'):
                (home / path).parent.mkdir(parents=True, exist_ok=True)
                (home / path).write_bytes(png(len(path) * 5))
            (home / 'note.txt').write_text('hello')
            with sqlite3.connect(root / '.shnas.db') as db:
                db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
                db.execute("UPDATE feature_flags SET enabled=1 WHERE name='media'")
                db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,1073741824,'active',?,0,0)", (USER, f.verifier(), int(time.time())))
            db.close()
            with f.server(a.binary.resolve(), root, web, port):
                context = browser.new_context(viewport={'width': width, 'height': height}, has_touch=touch, is_mobile=touch, locale='ko-KR', service_workers='block', bypass_csp=True)
                page, errors = context.new_page(), []
                traffic, begun = [], time.monotonic()
                note = lambda kind, request: '/api/' in request.url and '/media/derivatives/' not in request.url and traffic.append(f"{time.monotonic() - begun:7.2f} {kind} {request.method} {request.url.split('/', 3)[3][:110]}")
                page.on('request', lambda request: note('sent    ', request))
                page.on('requestfinished', lambda request: note('answered', request))
                page.on('requestfailed', lambda request: note('failed  ', request))
                page.set_default_timeout(12000)
                page.on('pageerror', lambda error: errors.append(str(error)))
                label = f'{width}px'
                shot = lambda name: a.shots and page.screenshot(path=str(a.shots / f'{width}-{name}.png'))
                cards = lambda: page.eval_on_selector_all('#fileList .media-card[data-media-path]', 'n=>n.map(x=>x.dataset.mediaPath)')
                folders = lambda: page.eval_on_selector_all('#fileList .media-folder', 'n=>n.map(x=>x.dataset.folderPath)')
                title = lambda: page.locator('#viewerTitle').text_content()

                def menu():
                    page.evaluate('showViewerChrome()')
                    if touch:
                        page.evaluate("document.querySelector('#viewerMore').click()")
                        page.locator('[data-focus-action="file-menu"]').click()
                    else:
                        page.locator('#viewerActions').click()
                    page.wait_for_selector('#rowMenu')

                def press(selector):
                    """Right click, or what a phone reports after a long press."""
                    page.locator(selector).first.scroll_into_view_if_needed()
                    page.wait_for_timeout(250)  # scrolling closes a menu
                    box = page.locator(selector).first.bounding_box()
                    x, y = box['x'] + box['width'] / 2, box['y'] + box['height'] / 2
                    if touch:
                        page.evaluate("([x,y])=>document.elementFromPoint(x,y).dispatchEvent(new PointerEvent('contextmenu',{bubbles:true,cancelable:true,pointerType:'touch',clientX:x,clientY:y}))", [x, y])
                    else:
                        page.mouse.click(x, y, button='right')
                    page.wait_for_selector('#rowMenu')
                    return page.evaluate("([x,y])=>{const r=document.querySelector('#rowMenu').getBoundingClientRect(),near=Math.min(Math.abs(r.left-x),Math.abs(r.right-x))<=innerWidth/2;return [document.querySelector('.row-menu-title').textContent,near&&r.top>=0&&r.left>=0&&r.bottom<=innerHeight&&r.right<=innerWidth]}", [x, y])

                try:
                    page.goto(f'http://127.0.0.1:{port}/')
                    page.locator('#username').fill('ann')
                    page.locator('#password').fill(f.PASSWORD)
                    page.locator('#loginForm button[type=submit], #loginForm button.lime').first.click()
                    try:
                        page.wait_for_selector('#fileList .file-row')
                    except Exception:
                        shot('sign-in')
                        print(page.locator('#loginError').text_content(), errors)
                        raise

                    # The folder an old mistake left behind is an ordinary folder.
                    page.evaluate(f"path='__shnas_secure_folder__/{VAULT}';syncRoute(true);loadFiles()")
                    page.wait_for_function("items.length===1&&items[0].name==='left.png'")
                    check(f'{label} a real folder with the old name can be opened', page.evaluate('path').endswith(VAULT))
                    page.evaluate("path='';syncRoute(true);loadFiles()")
                    page.wait_for_function("items.some(x=>x.name==='trip')")

                    # The gallery lists what the folder lists.
                    toggle = lambda: page.evaluate("document.querySelector('#galleryToggle').click()")
                    toggle()
                    page.wait_for_function("document.querySelectorAll('.media-card[data-media-path]').length>=3")
                    check(f'{label} gallery shows only this folder', sorted(cards()) == ['one.png', 'three.png', 'two.png'], cards())
                    check(f'{label} gallery shows its folders', sorted(folders()) == ['__shnas_secure_folder__', 'trip'], folders())
                    shot('gallery')
                    page.evaluate("path='';galleryLibrary=me.id+'\\0'+scope;loadFiles()")
                    page.wait_for_selector('#galleryLeaveLibrary')
                    shot('library')
                    page.evaluate("path='trip';syncRoute(true);loadFiles()")
                    page.wait_for_function("document.querySelector('.media-card[data-media-path]')?.dataset.mediaPath==='trip/inside.png'")
                    check(f'{label} opening a folder ends the photo library', page.locator('#galleryLeaveLibrary').count() == 0)
                    page.evaluate("path='';syncRoute(true);loadFiles()")
                    page.wait_for_function("document.querySelectorAll('.media-card[data-media-path]').length===3")
                    check(f'{label} and it stays ended', sorted(cards()) == ['one.png', 'three.png', 'two.png'], cards())

                    # The menu of an item without opening it.
                    seen = press('.media-card[data-media-path="two.png"]')
                    shot('card-menu')
                    check(f'{label} a photo in the gallery has a menu', seen == ['two.png', True], seen)
                    page.locator('.media-card[data-media-path="two.png"]').click(position={'x': 5, 'y': 5})
                    check(f'{label} a click beside the menu only closes it', page.locator('#rowMenu').count() == 0 and not page.evaluate('viewerOpen()'))
                    seen = press('.media-folder[data-folder-path="trip"]')
                    check(f'{label} a folder in the gallery has one too', seen == ['trip', True], seen)
                    page.keyboard.press('Escape')
                    press('.media-card[data-media-path="three.png"]')
                    page.locator('#rowMenu #rename').click()
                    page.wait_for_timeout(100)
                    seen = page.locator('#prompt input').evaluate('n=>[n===document.activeElement,n.value.slice(n.selectionStart,n.selectionEnd)]')
                    check(f'{label} the name is selected without its ending', seen == [True, 'three'], seen)
                    page.locator('#prompt input').fill('drei.png')
                    page.locator('#prompt button.lime').click()
                    page.wait_for_selector('.media-card[data-media-path="drei.png"]')
                    check(f'{label} renamed from the gallery', (home / 'drei.png').is_file() and sorted(cards()) == ['drei.png', 'one.png', 'two.png'], cards())
                    page.wait_for_function("!document.querySelector('#modal').open")
                    (home / 'drei.png').rename(home / 'three.png')
                    page.evaluate('loadFiles()')
                    page.wait_for_selector('.media-card[data-media-path="three.png"]')

                    # Actions on the open photo.
                    page.locator('.media-card[data-media-path="one.png"]').click()
                    page.wait_for_function("document.querySelector('#viewerTitle').textContent==='one.png'")
                    page.wait_for_timeout(400)
                    menu()
                    shot('menu')
                    check(f'{label} the menu is on screen', page.evaluate("()=>{const r=document.querySelector('#rowMenu').getBoundingClientRect(),e=document.elementFromPoint(r.x+r.width/2,r.y+30);return r.top>=0&&r.bottom<=innerHeight&&r.left>=0&&r.right<=innerWidth&&!!e.closest('#rowMenu')}"))
                    page.keyboard.press('Escape')
                    check(f'{label} Escape closes the menu, not the photo', page.locator('#rowMenu').count() == 0 and title() == 'one.png' and page.evaluate('viewerOpen()'))
                    menu()
                    page.locator('#rowMenu #rename').click()
                    page.locator('#prompt input').fill('uno.png')
                    page.locator('#prompt button.lime').click()
                    page.wait_for_function("document.querySelector('#viewerTitle').textContent==='uno.png'")
                    check(f'{label} renamed while open', (home / 'uno.png').is_file() and page.evaluate('viewerOpen()'))
                    page.wait_for_function("!document.querySelector('#modal').open")
                    menu()
                    page.locator('#rowMenu #delete').click()
                    page.locator('[data-confirm-accept]').click()
                    page.wait_for_function("viewerOpen()&&document.querySelector('#viewerTitle').textContent!=='uno.png'")
                    check(f'{label} deleted while open, the next photo follows', not (home / 'uno.png').exists() and title() in ('two.png', 'three.png'), title())
                    rest = {'two.png', 'three.png'} - {title()}
                    page.wait_for_timeout(300)
                    if touch:
                        page.evaluate("document.querySelector('#viewerMore').click()")
                        shot('sheet')
                        page.locator('[data-focus-action="delete"]').click()
                    else:
                        page.keyboard.press('Delete')
                    page.locator('[data-confirm-accept]').click()
                    page.wait_for_function('name=>document.querySelector("#viewerTitle").textContent===name', arg=[*rest][0])
                    page.wait_for_timeout(300)
                    page.evaluate('closeViewer()')
                    page.wait_for_function("document.querySelectorAll('.media-card[data-media-path]').length===1")
                    check(f'{label} the gallery shows what is left', set(cards()) == rest, cards())
                    toggle()
                    page.wait_for_selector('#fileList .file-row')

                    seen = press('.file-row[data-path="note.txt"]')
                    shot('row-menu')
                    check(f'{label} and so does a row of the list', seen == ['note.txt', True], seen)
                    page.keyboard.press('Escape')

                    # A document from the list: move it away.
                    page.evaluate("openViewer(items.find(x=>x.name==='note.txt'))")
                    page.wait_for_function("document.querySelector('#viewerTitle').textContent==='note.txt'")
                    page.locator('#viewerActions').click()
                    page.locator('#rowMenu #move').click()
                    page.locator('#pickerList [data-open="trip"]').click()
                    page.wait_for_function("document.querySelector('#pickerStatus').textContent.includes('trip')||document.querySelectorAll('#pickerList [data-open]').length===0")
                    page.locator('#pickerConfirm').click()
                    page.wait_for_function("document.querySelector('#viewer').classList.contains('hidden')||document.querySelector('#viewerTitle').textContent!=='note.txt'")
                    check(f'{label} moved while open', (home / 'trip/note.txt').is_file() and not (home / 'note.txt').exists())
                    page.evaluate('viewerOpen()&&closeViewer()')
                    page.wait_for_function("!items.some(x=>x.name==='note.txt')")

                    # A file dropped on an encrypted folder.
                    page.evaluate('createVaultFromHome()')
                    for name, value in (('name', 'secret'), ('passphrase', 'a long passphrase'), ('confirm', 'a long passphrase')):
                        page.locator(f'#vaultCreateForm [name={name}]').fill(value)
                    page.locator('#vaultCreateForm button[type=submit], #vaultCreateForm button.lime').first.click()
                    page.wait_for_function("vaultFolders.length===1&&!document.querySelector('#modal').open", timeout=15000)
                    if page.evaluate('!vaultBrowsePath()'):
                        page.evaluate("document.querySelector('#modal').open&&document.querySelector('#modal').close()")
                        page.wait_for_function('items.some(x=>x.encrypted_vault)')
                        page.evaluate('openItem(items.find(x=>x.encrypted_vault))')
                        page.locator('#vaultUnlockForm [name=passphrase]').fill('a long passphrase')
                        page.locator('#vaultUnlockForm button.lime').click()
                    page.wait_for_function('!!vaultKey&&!!vaultBrowsePath()', timeout=15000)
                    page.wait_for_timeout(500)
                    plain = [*png(77)]
                    page.evaluate(DROP, ['hidden.png', plain])
                    page.wait_for_function("items.some(x=>x.encrypted_vault_item&&x.name==='hidden.png')", timeout=15000)
                    stored = [path for path in root.rglob('*') if path.is_file() and bytes(plain) in path.read_bytes()]
                    check(f'{label} a file dropped on an encrypted folder is stored encrypted', not stored, stored)
                    toggle()
                    page.wait_for_selector('[data-vault-gallery]')
                    seen = press('[data-vault-gallery]')
                    check(f'{label} an encrypted photo has its menu', seen == ['hidden.png', True], seen)
                    page.keyboard.press('Escape')
                    page.locator('[data-vault-gallery]').first.click()
                    page.wait_for_function("viewerOpen()&&document.querySelector('#viewerTitle').textContent==='hidden.png'")
                    page.wait_for_timeout(500)
                    menu()
                    shot('vault')
                    page.locator('#rowMenu #delete').click()
                    page.locator('[data-confirm-accept]').click()
                    page.wait_for_function('!viewerOpen()&&!vaultMeta.items.length')
                    check(f'{label} deleted from the encrypted folder while open', page.locator('[data-vault-gallery]').count() == 0)
                    create = """async path=>{const r=await fetch('/api/v2/uploads/resumable',{method:'POST',headers:{'Content-Type':'application/json','X-CSRF-Token':csrf},body:JSON.stringify({v:1,scope:'home',path,name:'x.png',total_bytes:4,idempotency_key:crypto.randomUUID()})});return [r.status,await r.text()]}"""
                    usual, former = (page.evaluate(create, path) for path in ('trip', f'__shnas_secure_folder__/{VAULT}'))
                    check(f'{label} the server refuses an unencrypted upload from an old page', usual[0] in (200, 201) and former[0] in (400, 403), [usual, former])
                    check(f'{label} no script errors', not errors, errors)
                except Exception:
                    explain(page, traffic, errors)
                    raise
                context.close()
        browser.close()
    print(json.dumps({'passed': not failed}))
    sys.exit(bool(failed))


if __name__ == '__main__':
    main()
