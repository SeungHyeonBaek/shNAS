#!/usr/bin/env python3
"""The secure folder in a real browser against a real server: made, filled, looked at, changed, locked
and deleted. In between, everything the server keeps is searched for a name or a content in the clear."""
import argparse, io, json, os, shutil, sqlite3, sys, tempfile, time, zipfile
from pathlib import Path
from playwright.sync_api import TimeoutError, sync_playwright
import gallery_viewer_browser as g
import r203_http_regression as f
from r205_recovery_http import freeport

PASSPHRASE = 'correct horse battery staple'
SECRET = 'plain-words-nobody-may-read'


def archive():
    out = io.BytesIO()
    with zipfile.ZipFile(out, 'w', zipfile.ZIP_DEFLATED) as z:
        z.writestr('inner-letter.txt', SECRET + ' in a zip')
    return out.getvalue()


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

    with tempfile.TemporaryDirectory(prefix='shnas-vault-') as temp, sync_playwright() as pw:
        web = Path(temp) / 'web'
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        for width, height, touch in ((1280, 900, False), (390, 844, True)):
            root, port, label = Path(temp) / f'data{width}', freeport(), f'{width}px'
            root.mkdir()
            with f.server(a.binary.resolve(), root, web, port):
                pass
            with sqlite3.connect(root / '.shnas.db') as db:
                db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,1073741824,'active',?,0,0)", (g.USER, f.verifier(), int(time.time())))
            db.close()
            (root / 'homes' / g.USER).mkdir(parents=True, exist_ok=True)
            (root / 'homes' / g.USER / 'plain.txt').write_text('not secret')
            with f.server(a.binary.resolve(), root, web, port):
                context = browser.new_context(viewport={'width': width, 'height': height}, has_touch=touch, is_mobile=touch, locale='ko-KR', service_workers='block', accept_downloads=True, bypass_csp=True)
                page, errors, loaded = context.new_page(), [], []
                page.set_default_timeout(15000)
                page.on('pageerror', lambda error: errors.append(str(error)))
                page.on('request', lambda request: loaded.append(request.url) if '/assets/vault-' in request.url else None)
                shot = lambda name: a.shots and page.screenshot(path=str(a.shots / f'vault-{width}-{name}.png'))
                names = lambda: page.evaluate('()=>items.map(x=>x.name).sort()')

                def listed(*want):
                    try:
                        page.wait_for_function('want=>JSON.stringify(items.map(x=>x.name).sort())===want', arg=json.dumps(sorted(want), ensure_ascii=False, separators=(',', ':')))
                    except TimeoutError:
                        raise AssertionError(f'{label}: {names()} instead of {sorted(want)} in {page.evaluate("path")!r}') from None
                menu = lambda name: page.evaluate("name=>actions(items.find(x=>x.name===name),document.querySelector('#fileList').firstElementChild)", name)
                accept = lambda: page.click('[data-confirm-accept]')

                def sign_in():
                    page.fill('#loginForm [name=username]', 'ann')
                    page.fill('#loginForm [name=password]', f.PASSWORD)
                    page.press('#loginForm [name=password]', 'Enter')
                    page.wait_for_selector('#app:not(.hidden)')
                    page.wait_for_function("items.some(x=>x.name==='plain.txt')")
                    page.evaluate("document.querySelector('dialog[open]')?.close()")

                def unlock(passphrase):
                    page.fill('#vaultUnlockForm [name=passphrase]', passphrase)
                    page.click('#vaultUnlockForm button[type=submit]')

                def in_the_clear(*words):
                    """Files and database pages that hold one of the words."""
                    found = []
                    for base, _, files in os.walk(root):
                        for name in files:
                            content = (Path(base) / name).read_bytes()
                            found += [f'{word} in {name}' for word in words if word.encode() in content or word in name]
                    return found

                page.goto(f'http://127.0.0.1:{port}/')
                sign_in()

                page.wait_for_load_state('networkidle')
                check(f'{label}: its code is not loaded by a page that does not use it', not loaded, loaded)
                page.click('#newVaultFolder')
                page.fill('#vaultCreateForm [name=name]', '금고')
                page.fill('#vaultCreateForm [name=passphrase]', PASSPHRASE)
                page.fill('#vaultCreateForm [name=confirm]', PASSPHRASE + 'x')
                page.click('#vaultCreateForm button')
                check(f'{label}: two different passphrases make no folder', page.locator('#vaultModalStatus').text_content() != '' and page.locator('#vaultCreateForm').count() == 1)
                page.fill('#vaultCreateForm [name=confirm]', PASSPHRASE)
                page.click('#vaultCreateForm button')
                listed('plain.txt', '금고')
                check(f'{label}: the new folder is in the list', True)

                page.evaluate("openItem(items.find(x=>x.encrypted_vault))")
                unlock('wrong passphrase!')
                page.wait_for_selector('#vaultModalStatus.error')
                check(f'{label}: a wrong passphrase stays outside', page.evaluate("path===''&&!vaultKey"))
                shot('unlock')
                if touch:  # what the phone app offers the page; it uploads in the background with the key it gets here
                    page.evaluate('()=>{window.handed=[];window.ShNASAndroid={prepareVault:(id,key)=>window.handed.push([id,atob(key).length])}}')
                unlock(PASSPHRASE)
                page.wait_for_function('vaultBrowsePath()&&vaultKey')
                listed()
                if touch:
                    handed = page.evaluate('[window.handed.at(-1),String(vaultFolderId())]')
                    check(f'{label}: the phone app gets the key of this folder', handed[0] == [handed[1], 32], handed)
                    page.evaluate('()=>{delete window.ShNASAndroid}')

                page.set_input_files('#fileInput', [
                    {'name': 'hidden-picture.png', 'mimeType': 'image/png', 'buffer': g.png(120)},
                    {'name': 'hidden-letter.txt', 'mimeType': 'text/plain', 'buffer': SECRET.encode()},
                    {'name': 'hidden-box.zip', 'mimeType': 'application/zip', 'buffer': archive()}])
                listed('hidden-box.zip', 'hidden-letter.txt', 'hidden-picture.png')
                shot('files')
                check(f'{label}: nothing is wider than the screen', page.evaluate('document.documentElement.scrollWidth<=innerWidth'))
                clear = in_the_clear(SECRET, 'hidden-picture', 'hidden-letter', 'hidden-box', PASSPHRASE)
                check(f'{label}: the server keeps no name, content or passphrase in the clear', not clear, clear)

                page.evaluate("openItem(items.find(x=>x.name==='hidden-picture.png'))")
                page.wait_for_function("[...document.querySelectorAll('#viewer img, .viewer img, dialog img')].some(x=>x.src.startsWith('blob:')&&x.naturalWidth>0)")
                check(f'{label}: a picture opens', True)
                shot('picture')
                page.evaluate('closeViewer()')
                page.evaluate("openItem(items.find(x=>x.name==='hidden-letter.txt'))")
                page.wait_for_function("word=>document.body.innerText.includes(word)", arg=SECRET)
                check(f'{label}: a text opens', True)
                page.evaluate('closeViewer()')

                menu('hidden-letter.txt')
                with page.expect_download() as download:
                    page.click('.row-menu-items #download')
                check(f'{label}: a download is the file that went in', Path(download.value.path()).read_bytes() == SECRET.encode() and download.value.suggested_filename == 'hidden-letter.txt')
                menu('hidden-letter.txt')
                page.click('.row-menu-items #rename')
                page.fill('#prompt input', 'hidden-note.txt')
                page.press('#prompt input', 'Enter')
                listed('hidden-box.zip', 'hidden-note.txt', 'hidden-picture.png')
                menu('hidden-note.txt')
                page.click('.row-menu-items #tags')
                page.fill('#prompt input', 'hidden-tag')
                page.press('#prompt input', 'Enter')
                page.wait_for_function("items.find(x=>x.name==='hidden-note.txt')?.tags?.includes('hidden-tag')")
                menu('hidden-note.txt')
                page.click('.row-menu-items #copy')
                page.fill('#vaultTargetForm [name=subpath]', 'hidden-sub')
                page.click('#vaultTargetForm button[type=submit]')
                listed('hidden-box.zip', 'hidden-note.txt', 'hidden-picture.png', 'hidden-sub')
                menu('hidden-box.zip')
                page.click('.row-menu-items #extract')
                page.wait_for_function("items.some(x=>/inner-letter|hidden-box$/.test(x.name))")
                check(f'{label}: rename, label, copy into a folder and unpack', True)
                everything = names()
                page.evaluate("openItem(items.find(x=>x.name==='hidden-sub'))")
                listed('hidden-note.txt')
                check(f'{label}: the folder inside holds the copy', True)
                clear = in_the_clear(SECRET, 'hidden-', 'inner-letter', PASSPHRASE)
                check(f'{label}: still nothing in the clear', not clear, clear)

                page.evaluate('setGallery(true)')
                page.evaluate("path=vaultFolderPath(vaultFolderId());void loadFiles()")
                page.wait_for_function("[...document.querySelectorAll('#fileList img')].some(x=>x.src.startsWith('blob:')&&x.naturalWidth>0)")
                check(f'{label}: the gallery shows the picture', True)
                shot('gallery')
                page.evaluate('setGallery(false)')
                listed(*everything)

                page.click('#lockVaultBrowse')
                listed('plain.txt', '금고')
                left = page.evaluate('''words=>{
                    const has=text=>words.some(word=>String(text).includes(word)),found=[];
                    for(const node of document.querySelectorAll('body *')){
                        if([...node.attributes].some(x=>has(x.value))||[...node.childNodes].some(x=>x.nodeType===3&&has(x.data))||has(node.value||''))
                            found.push(node.tagName+' in '+(node.parentElement.closest('[id]')?.id||'body')+': '+node.outerHTML.slice(0,90));
                    }
                    if(vaultKey)found.push('the key');
                    if(vaultNames.size)found.push('names in memory');
                    if(has(JSON.stringify({...localStorage,...sessionStorage})))found.push('browser storage');
                    if(has(document.title)||has(location.href))found.push('the address or the title');
                    return found;}''', [SECRET, 'hidden-', 'inner-letter'])
                check(f'{label}: locking leaves nothing behind in the page', not left, left)

                page.evaluate("openItem(items.find(x=>x.encrypted_vault))")
                unlock(PASSPHRASE)
                listed(*everything)
                page.reload()
                page.wait_for_selector('#app:not(.hidden)')
                page.wait_for_function('me&&!vaultKey')
                check(f'{label}: loading the page again locks it', 'hidden-' not in page.content())
                page.evaluate("document.querySelector('dialog[open]')?.close();path='';void loadFiles()")
                listed('plain.txt', '금고')
                page.evaluate("openItem(items.find(x=>x.encrypted_vault))")
                unlock(PASSPHRASE)
                listed(*everything)
                check(f'{label}: and the passphrase brings everything back', True)

                # The dialog is open when the address of the locked folder is restored, as at a slow start.
                page.evaluate("lockVault(false);path='';syncRoute();void loadFiles()")
                listed('plain.txt', '금고')
                held = []
                page.route('**/api/v2/vault?**', lambda route: held.append(route))
                page.evaluate("openItem(items.find(x=>x.encrypted_vault))")
                page.wait_for_selector('#vaultUnlockForm')
                page.evaluate("()=>{path=vaultFolderPath(vaultSessionId);void loadFiles()}")
                while not held:
                    page.wait_for_timeout(50)
                for route in list(held):
                    route.continue_()
                page.unroute('**/api/v2/vault?**')
                page.wait_for_function("path===''")
                unlock(PASSPHRASE)
                listed(*everything)
                check(f'{label}: a late answer does not lead out of the folder', page.evaluate('!!vaultBrowsePath()'))

                page.evaluate("lockVault(false);path='';syncRoute();void loadFiles()")
                listed('plain.txt', '금고')
                page.evaluate("openItem(items.find(x=>x.encrypted_vault))")
                page.fill('#vaultUnlockForm [name=passphrase]', PASSPHRASE)
                during = '''async(what)=>{const real=SubtleCrypto.prototype.decrypt;let done=0;
                    SubtleCrypto.prototype.decrypt=function(...given){if(!done++)(what==='close'?()=>document.querySelector('#modal').close():()=>lockVault(false))();return real.apply(this,given)};
                    document.querySelector('#vaultUnlockForm button[type=submit]').click();
                    while(!done)await new Promise(r=>setTimeout(r,20));
                    await new Promise(r=>setTimeout(r,400));SubtleCrypto.prototype.decrypt=real}'''
                page.evaluate(during, 'lock')
                check(f'{label}: nor does it open when everything is locked meanwhile, and one can try again', page.evaluate("path===''&&!vaultKey&&!document.querySelector('#vaultUnlockForm button').disabled"))
                page.fill('#vaultUnlockForm [name=passphrase]', PASSPHRASE)
                page.evaluate(during, 'close')
                check(f'{label}: a dialog closed while the key is made opens nothing', page.evaluate("path===''&&!vaultKey"))
                page.evaluate("openItem(items.find(x=>x.encrypted_vault))")
                unlock(PASSPHRASE)
                listed(*everything)

                menu('hidden-picture.png')
                page.click('.row-menu-items #delete')
                accept()
                listed(*(x for x in everything if x != 'hidden-picture.png'))
                page.evaluate('leaveVaultBrowse()')
                listed('plain.txt', '금고')
                menu('금고')
                page.click('.row-menu-items #delete')
                accept()
                page.fill('dialog[open] input[type=password]', PASSPHRASE)
                page.press('dialog[open] input[type=password]', 'Enter')
                listed('plain.txt')
                check(f'{label}: a file and then the whole folder can be deleted', True)
                check(f'{label}: no script error', not errors, errors)
                context.close()
        browser.close()
    print('FAILED: ' + ', '.join(failed) if failed else 'all passed')
    return bool(failed)


if __name__ == '__main__':
    sys.exit(main())
