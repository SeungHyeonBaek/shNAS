"""A file is the one with exactly that name, also when the name looks like an address (`100%25.txt`).

    python3 scripts/file_names_http.py --binary rust/target/debug/shnas --web web
"""
import argparse, sqlite3, sys, tempfile, urllib.error
from pathlib import Path
from urllib.parse import urlencode
sys.path.insert(0, str(Path(__file__).resolve().parent))
import r203_http_regression as f
from r205_recovery_http import freeport

parser = argparse.ArgumentParser()
parser.add_argument('--binary', type=Path, required=True)
parser.add_argument('--web', type=Path, required=True)
options = parser.parse_args()
ONE = 'a1b2c3d4-0000-4000-8000-000000000061'
# Each name, and what it would be if it were decoded once more.
PAIRS = [('100%25.txt', '100%.txt'), ('a%20b.txt', 'a b.txt'), ('%41.txt', 'A.txt'), ('x%2Fy.txt', 'x/y.txt'), ('%2e%2e', None), ('50%.txt', None), ('%ff.txt', None), ('z\\y.txt', 'z/y.txt')]
wrong = []


def check(what, actual, wanted):
    if actual != wanted:
        wrong.append(f'{what}: expected {wanted!r}, got {actual!r}')


def main():
    with tempfile.TemporaryDirectory(prefix='shnas-names-') as temp:
        data = Path(temp) / 'data'
        home = data / 'homes' / ONE
        (home / 'x').mkdir(parents=True)
        (home / 'z').mkdir()
        for name, other in PAIRS:
            (home / name).write_text('the file ' + name)
            if other:
                (home / other).write_text('another file')
        others = lambda: [(home / other).read_text() if (home / other).is_file() else None for _, other in PAIRS if other]
        with f.server(options.binary.resolve(), data, options.web.resolve(), freeport()) as client:
            with sqlite3.connect(data / '.shnas.db', timeout=20) as db:
                db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'one','user',?,1073741824,'active',1,0,0)", (ONE, f.verifier()))
            client.login('one')
            post = lambda action, **body: client.request('POST', '/api/v2/files/' + action, {'scope': 'home', **body})[0]
            for name, _ in PAIRS:
                kind = urlencode({'scope': 'home', 'path': name})
                try:
                    with client.opener.open(f'{client.base}/api/v2/files/download?{kind}', timeout=20) as answer:
                        check(f'{name} download', answer.read().decode(), 'the file ' + name)
                except urllib.error.HTTPError as error:
                    check(f'{name} download', error.code, 200)
                check(f'{name} rename', post('rename', path=name, name='renamed.txt'), 200)
                check(f'{name} renamed', (home / 'renamed.txt').is_file() and (home / 'renamed.txt').read_text(), 'the file ' + name)
                if '\\' in name:  # may come from another system, but nobody gives such a name here
                    check(f'{name} rename back', post('rename', path='renamed.txt', name=name), 400)
                    (home / 'renamed.txt').rename(home / name)
                else:
                    check(f'{name} rename back', post('rename', path='renamed.txt', name=name), 200)
                check(f'{name} back', (home / name).is_file(), True)
                check(f'{name} delete', post('delete', path=name), 200)
                check(f'{name} deleted', (home / name).exists(), False)
                check(f'{name}: the other files', others(), ['another file'] * len(others()))
            status, trash = client.request('GET', '/api/v2/trash?scope=home')
            check('trash', sorted(row['path'] for row in (trash or {}).get('trash', [])), sorted(name for name, _ in PAIRS))
            for row in (trash or {}).get('trash', []):
                check(f"{row['path']} restore", client.request('POST', '/api/v2/trash/restore', {'id': row['id'], 'scope': 'home'})[0], 200)
            check('all there again', [name for name, _ in PAIRS if not (home / name).is_file()], [])
            # A folder with such a name, and what is outside stays outside.
            check('folder', post('mkdir', path='', name='50%25 off'), 201)
            check('folder in it', post('mkdir', path='50%25 off', name='in'), 201)
            check('folders', (home / '50%25 off/in').is_dir(), True)
            for path in ('../' + ONE, '..', 'x/../../y', '.trash', '.uploads/x', '/etc/passwd', '..\\x'):
                assert post('delete', path=path) >= 400, path
            for path in ('%2e%2e/x', '%2etrash', '%2fetc'):
                check(f'{path} is only a name', post('delete', path=path), 404)
    print('\n'.join(wrong) or 'every name is itself')
    sys.exit(bool(wrong))


main()
