"""A file is the one with exactly that name, also when the name looks like an address (`100%25.txt`).

    python3 scripts/file_names_http.py --binary rust/target/debug/shnas --web web
"""
import argparse, sqlite3, struct, sys, tempfile, unicodedata, urllib.error, zipfile, zlib
from pathlib import Path
from urllib.parse import unquote, urlencode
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
            from_elsewhere(client, home)
            for path in ('%2e%2e/x', '%2etrash', '%2fetc'):
                check(f'{path} is only a name', post('delete', path=path), 404)
def from_elsewhere(client, home):
    """Names as a Mac and an old Windows program write them."""
    apart = lambda name: unicodedata.normalize('NFD', name)
    post = lambda route, **body: client.request('POST', '/api/v2/' + route, {'scope': 'home', **body})
    listed = lambda folder: sorted(path.name for path in (home / folder).iterdir() if not path.name.startswith('.'))
    check('new folder', post('files/mkdir', path='', name=apart('사진'))[0], 201)
    check('the same folder', post('files/mkdir', path='', name='사진')[0], 409)

    def upload(path, name, content):
        query = urlencode({'scope': 'home', 'path': path, 'name': name})
        return client.request('PUT', '/api/v2/files/upload?' + query, data=content, headers={'Content-Type': 'application/octet-stream'})
    check('upload', upload('사진', apart('여름.txt'), b'one')[0], 201)
    check('stored', listed('사진'), ['여름.txt'])
    asked = {'path': apart('사진'), 'name': apart('여름.txt')}
    status, found = post('uploads/conflicts', v=1, entries=[asked])
    check('conflict', (status, found and [(row['path'], row['name']) for row in found['conflicts']]), (200, [tuple(asked.values())]))
    # What is there with such a name can be opened and arrives with the usual one.
    (home / apart('옛날')).mkdir()
    (home / apart('옛날') / apart('편지.txt')).write_text('old')
    query = urlencode({'scope': 'home', 'path': apart('옛날/편지.txt')})
    with client.opener.open(f'{client.base}/api/v2/files/download?{query}', timeout=20) as answer:
        check('old name', (answer.read(), unquote(answer.headers['Content-Disposition'].split("''")[1])), (b'old', '편지.txt'))
    check('upload into it', upload(apart('옛날'), '답장.txt', b'new')[0], 201)
    check('no second folder', [name for name in listed('.') if unicodedata.normalize('NFC', name) == '옛날'], [apart('옛날')])
    check('put right', post('files/rename', path=apart('옛날'), name='옛날')[0], 200)
    check('put right on disk', (home / '옛날').is_dir(), True)
    # A ZIP file from an old Windows program (the names are bytes of code page 949, without a mark) and one from a Mac.
    with zipfile.ZipFile(home / 'mac.zip', 'w') as pack:
        for name in ('여행/바다.txt', '여행/.DS_Store', '__MACOSX/여행/._바다.txt'):
            pack.writestr(apart(name), name)
    (home / 'windows.zip').write_bytes(korean_zip({'보고서/가격표.txt': b'price', '보고서/.gitignore': b'x'}))
    status, level = client.request('GET', '/api/v2/files/archive-list?' + urlencode({'scope': 'home', 'path': 'windows.zip', 'inner': '보고서'}))
    check('names in it', (status, sorted(row['name'] for row in (level or {}).get('entries', []))), (200, ['.gitignore', '가격표.txt']))
    query = urlencode({'scope': 'home', 'path': 'windows.zip', 'member': '보고서/가격표.txt'})
    with client.opener.open(f'{client.base}/api/v2/files/archive-member?{query}', timeout=20) as answer:
        check('one of it', answer.read(), b'price')
    for name, inside in (('windows', {'보고서/.gitignore', '보고서/가격표.txt'}), ('mac', {'여행/바다.txt'})):
        status, body = post('files/extract', v=1, path=name + '.zip')
        check(f'{name}.zip', status in (200, 201), True)
        there = {str(path.relative_to(home / name)) for path in (home / name).rglob('*') if path.is_file()} if (home / name).is_dir() else None
        check(f'{name}.zip content', there, inside)


def korean_zip(files):
    """Python always marks such names as UTF-8, so this one is put together by hand."""
    out, index = b'', b''
    for name, content in files.items():
        raw, crc = name.encode('cp949'), zlib.crc32(content)
        head = struct.pack('<HHHHHIIIHH', 20, 0, 0, 0, 0x5a21, crc, len(content), len(content), len(raw), 0)
        index += b'PK\1\2' + struct.pack('<H', 20) + head + struct.pack('<HHHII', 0, 0, 0, 0, len(out)) + raw
        out += b'PK\3\4' + head + raw + content
    return out + index + b'PK\5\6' + struct.pack('<HHHHIIH', 0, 0, len(files), len(files), len(index), len(out), 0)


main()
print('\n'.join(wrong) or 'every name is itself')
sys.exit(bool(wrong))
