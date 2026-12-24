#!/usr/bin/env python3
"""Public links in a real browser: a file shows only its own links, links in Shared can be ended, and an
administrator sets rules, sees every open link and ends one."""
import argparse, shutil, sqlite3, sys, tempfile, time
from pathlib import Path
from playwright.sync_api import sync_playwright
import r203_http_regression as f
from r205_recovery_http import freeport

ANN, BOSS = 'a1b2c3d4-0000-4000-8000-000000000081', 'a1b2c3d4-0000-4000-8000-000000000082'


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

    with tempfile.TemporaryDirectory(prefix='shnas-links-') as temp, sync_playwright() as pw:
        web, root, port = Path(temp) / 'web', Path(temp) / 'data', freeport()
        shutil.copytree(a.web, web, ignore=shutil.ignore_patterns('*.gz', '*.br'))
        root.mkdir()
        with f.server(a.binary.resolve(), root, web, port):
            pass
        (root / 'homes' / ANN).mkdir(parents=True)
        (root / 'homes' / ANN / 'diary.txt').write_text('diary')
        for name in ('party.txt', 'other.txt'):
            (root / 'shared' / name).write_text(name)
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
            for key, name, role in ((ANN, 'ann', 'user'), (BOSS, 'boss', 'admin')):
                db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,?,?,1073741824,'active',?,0,0)", (key, name, role, f.verifier(), int(time.time())))
            for name in ('party.txt', 'other.txt'):
                db.execute('INSERT INTO shared_path_owners(path,owner_id,created) VALUES(?,?,1)', (name, ANN))
        db.close()
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        with f.server(a.binary.resolve(), root, web, port):
            errors = []

            def signed_in(name, key):
                context = browser.new_context(viewport={'width': 1200, 'height': 900}, locale='ko-KR', service_workers='block', bypass_csp=True)
                context.add_init_script(f"localStorage.setItem('shnas.setup.muted.{key}','1')")
                page = context.new_page()
                page.set_default_timeout(15000)
                page.on('pageerror', lambda error: errors.append(str(error)))
                page.goto(f'http://127.0.0.1:{port}/')
                page.fill('#loginForm [name=username]', name)
                page.fill('#loginForm [name=password]', f.PASSWORD)
                page.press('#loginForm [name=password]', 'Enter')
                page.wait_for_selector('#app:not(.hidden)')
                return page

            def shot(page, name):
                if a.shots:
                    for width in (1200, 390):
                        page.set_viewport_size({'width': width, 'height': 900})
                        page.wait_for_timeout(400)
                        page.screenshot(path=str(a.shots / f'links-{name}-{width}.png'))
                    page.set_viewport_size({'width': 1200, 'height': 900})
            ann = signed_in('ann', ANN)

            def dialog(where, name):
                ann.evaluate("where=>{document.querySelector('#modal').close();setPage('files');selectScope(where,true)}", where)
                ann.wait_for_function('([where,name])=>scope===where&&items.some(x=>x.name===name)', arg=[where, name])
                with ann.expect_response(lambda r: '/api/v2/shares?' in r.url):
                    ann.evaluate("name=>shareForm(items.find(x=>x.name===name))", name)
                ann.wait_for_selector('#shareForm', state='attached')
                ann.wait_for_timeout(200)

            def rows(page, host):
                return page.eval_on_selector_all(f'{host} .lifecycle-row', 'n=>n.map(x=>x.innerText)')
            for where, name in (('home', 'diary.txt'), ('shared', 'party.txt'), ('shared', 'other.txt')):
                dialog(where, name)
                ann.click('#shareForm button.lime')
                ann.wait_for_selector('#shareItems .lifecycle-row')
                check(f'{name} shows its own link only', len(rows(ann, '#shareItems')) == 1, rows(ann, '#shareItems'))
            shot(ann, 'file')
            dialog('shared', 'party.txt')
            ann.click('#shareItems button:has-text("해제")')
            ann.wait_for_function("document.querySelector('#shareItems').innerText.includes('해지된 링크')")
            with sqlite3.connect(root / '.shnas.db') as db:
                check('a link in Shared can be ended', db.execute("SELECT revoked FROM shares WHERE path='party.txt'").fetchall() == [(1,)])

            boss = signed_in('boss', BOSS)
            boss.evaluate("setPage('admin')")
            boss.click('.ui-section-nav [data-category=people]')
            boss.wait_for_selector('#linkList .lifecycle-row')
            listed = rows(boss, '#linkList')
            check('the administrator sees every open link, but not the names of private files', len(listed) == 2 and 'other.txt' in ''.join(listed) and 'diary' not in ''.join(listed) and '개인 파일' in ''.join(listed), listed)
            boss.locator('#linksHeading').scroll_into_view_if_needed()
            shot(boss, 'admin')
            check('nothing is wider than the page', boss.evaluate('document.documentElement.scrollWidth<=innerWidth'))
            boss.locator('#linkList .lifecycle-row', has_text='other.txt').locator('button').click()
            boss.click('.ui-confirm-dialog button.danger, .ui-confirm-dialog button.lime')
            boss.wait_for_function("document.querySelectorAll('#linkList .lifecycle-row').length===1")
            check('and ends one', True)

            def rule(who, days, password):
                boss.select_option('#linkRules [name=who]', who)
                boss.fill('#linkRules [name=days]', str(days))
                boss.set_checked('#linkRules [name=password]', password)
                with boss.expect_response(lambda r: r.url.endswith('/admin/links') and r.request.method == 'GET'):
                    boss.click('#linkRules button.lime')
                boss.wait_for_function('who=>document.querySelector("#linkRules [name=who]").value===who', arg=who)
            rule('writers', 7, True)
            dialog('home', 'diary.txt')
            ann.wait_for_function("document.querySelector('#shareForm [name=password]').required&&document.querySelector('#shareForm [name=expires]').value")
            ann.fill('#shareForm [name=password]', 'open sesame')
            ann.click('#shareForm button.lime')
            ann.wait_for_function("document.querySelectorAll('#shareItems .lifecycle-row').length===2")
            check('the form asks for what the rules need', '비밀번호' in ''.join(rows(ann, '#shareItems')), rows(ann, '#shareItems'))
            rule('nobody', 0, False)
            check('links that no longer open say so', all('지금은 열리지 않음' in row for row in rows(boss, '#linkList')), rows(boss, '#linkList'))
            dialog('home', 'diary.txt')
            ann.wait_for_function("document.querySelector('#shareStatus').textContent.includes('만들 수 없습니다')")
            check('without permission there is no form, but links can be ended', ann.is_hidden('#shareForm') and ann.locator('#shareItems button:has-text("해제")').count() == 2)
            check('the page has no script errors', not errors, errors)
        browser.close()
    print('all good' if not failed else f'failed: {failed}')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
