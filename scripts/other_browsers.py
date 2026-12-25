#!/usr/bin/env python3
"""Runs the browser tests in WebKit, which iPhones and Macs have, and in Firefox. They are written for
Chromium; what the two cannot do is put right here, so that no test has to know which browser it is in.

  python3 other_browsers.py --binary ../rust/target/debug/shnas --web ../web [--engine webkit] [test_browser.py …]
"""
import argparse
import runpy
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
ENGINES = ('webkit', 'firefox')
# These need an installed editor, a second machine or Chromium's own tools (a key reader, a push message).
LEFT_OUT = {'passkey_browser.py', 'office_conflict_browser.py', 'other_nas_browser.py', 'push_browser.py'}
# WebKit on Linux plays films with other parts than Safari, and ends where they are not installed.
NOT_IN = {('webkit', 'video_reasons_browser.py'), ('webkit', 'subtitles_browser.py')}


def inside(engine, script, arguments):
    """One test in this process, with another browser where it asks for Chromium."""
    from playwright.sync_api import Browser, BrowserType, Page, Playwright, TimeoutError as Late
    launch, lasting, new_context, listen = BrowserType.launch, BrowserType.launch_persistent_context, Browser.new_context, Page.on

    def wait_for_function(self, expression, *, arg=None, timeout=15000, polling=None):
        # Playwright waits with eval() in the page, and WebKit refuses that because of the page's own rules.
        plain = '=>' not in expression.split('{')[0].split('?')[0] and not expression.lstrip().startswith(('function', 'async'))
        end = time.monotonic() + timeout / 1000
        while True:
            try:
                if self.evaluate(f'Boolean({expression})' if plain else expression, arg):
                    return
            except Exception as error:
                if 'navigation' not in str(error) and 'destroyed' not in str(error):
                    raise
            if time.monotonic() > end:
                raise Late(f'waited in vain for {expression[:300]}')
            self.wait_for_timeout(40)

    def fitting(options):
        options.pop('permissions', None)
        if engine == 'firefox':
            options.pop('is_mobile', None)
        else:
            # What a service worker asks for cannot be answered by a test here.
            options.setdefault('service_workers', 'block')
        return options

    def on(self, event, handler):
        # WebKit calls a request that ended because the page was left an error of the page.
        if event == 'pageerror':
            return listen(self, event, lambda error: None if 'due to access control checks' in str(error) else handler(error))
        return listen(self, event, handler)

    Playwright.chromium = property(lambda self: getattr(self, engine))
    BrowserType.launch = lambda self, **options: launch(self, headless=options.get('headless', True))
    BrowserType.launch_persistent_context = lambda self, folder, channel=None, **options: lasting(self, folder, **fitting(options))
    Browser.new_context = lambda self, **options: new_context(self, **fitting(options))
    if engine == 'webkit':
        Page.wait_for_function = wait_for_function
        Page.on = on
    sys.argv = [str(script), *arguments]
    sys.path.insert(0, str(HERE))
    runpy.run_path(str(script), run_name='__main__')


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    p.add_argument('--engine', choices=ENGINES, action='append')
    p.add_argument('--together', type=int, default=2, help='how many at the same time')
    p.add_argument('tests', nargs='*')
    a = p.parse_args()
    tests = a.tests or sorted(x.name for x in HERE.glob('*_browser.py') if x.name not in LEFT_OUT)
    failed = []

    def one(work):
        engine, test = work
        command = [sys.executable, __file__, 'inside', engine, test, '--binary', str(a.binary.resolve()), '--web', str(a.web.resolve())]
        began = time.monotonic()
        try:
            done = subprocess.run(command, cwd=HERE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=400)
            code, output = done.returncode, done.stdout
        except subprocess.TimeoutExpired as late:
            code, output = 'too slow', (late.stdout or b'').decode(errors='replace')
        checks = sum(line.startswith('ok') for line in output.splitlines())
        print(f'{"ok  " if code == 0 else "FAIL"} {engine:8}{test} {checks} checks, {time.monotonic() - began:.0f} s', flush=True)
        if code != 0:
            failed.append(f'{engine} {test}')
            print('\n'.join('     ' + line[:400] for line in output.splitlines() if not line.startswith('ok'))[-6000:], flush=True)
    with ThreadPoolExecutor(a.together) as pool:
        list(pool.map(one, [(engine, test) for test in tests for engine in a.engine or ENGINES if (engine, test) not in NOT_IN]))
    print('failed: ' + ', '.join(failed) if failed else 'all passed')
    return 1 if failed else 0


if __name__ == '__main__':
    if sys.argv[1:2] == ['inside']:
        inside(sys.argv[2], HERE / sys.argv[3], sys.argv[4:])
    else:
        sys.exit(main())
