"""The Hangul editor in a real browser: it has its fonts and asks no other server for anything.

    python3 scripts/hwp_fonts_browser.py --binary rust/target/debug/shnas --web web
"""
import argparse, sys, tempfile
from pathlib import Path
from playwright.sync_api import sync_playwright
sys.path.insert(0, str(Path(__file__).resolve().parent))
import r203_http_regression as f
from r205_recovery_http import freeport

parser = argparse.ArgumentParser()
parser.add_argument('--binary', type=Path, required=True)
parser.add_argument('--web', type=Path, required=True)
parser.add_argument('--channel', help='an installed browser, such as chrome')
a = parser.parse_args()

with tempfile.TemporaryDirectory(prefix='shnas-hwp-') as temp, sync_playwright() as pw:
    port = freeport()
    here = f'http://127.0.0.1:{port}/'
    with f.server(a.binary.resolve(), Path(temp), a.web.resolve(), port):
        browser = pw.chromium.launch(headless=True, channel=a.channel)
        for page_name in ('rhwp-studio-r186.html', 'vendor/rhwp/index.html'):
            page = browser.new_context(locale='ko-KR', service_workers='block').new_page()
            asked, complaints = [], []
            page.on('request', lambda request: asked.append(request.url))
            page.on('console', lambda message: complaints.append(message.text) if 'Content Security Policy' in message.text else None)
            page.goto(here + 'assets/' + page_name)
            loaded = []
            for _ in range(150):
                loaded = page.evaluate("[...document.fonts].filter(font => font.status === 'loaded').map(font => font.family.replaceAll('\"', ''))")
                if {'함초롬바탕', '함초롬돋움'} <= set(loaded):
                    break
                page.wait_for_timeout(100)
            assert {'함초롬바탕', '함초롬돋움'} <= set(loaded), (page_name, sorted(set(loaded)), [url for url in asked if 'font' in url])
            outside = [url for url in asked if not url.startswith((here, 'data:', 'blob:'))]
            assert not outside and not complaints, (page_name, outside, complaints)
            print(f'{page_name}: {len(set(loaded))} fonts, {len(asked)} requests, all to this server')
        browser.close()
print('all good')
