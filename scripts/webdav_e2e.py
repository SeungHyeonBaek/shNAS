"""WebDAV with the programs people use: litmus (the test of the standard), rclone, and what Windows and Finder send.

    python3 scripts/webdav_e2e.py --binary rust/target/debug/shnas --web web [--litmus litmus] [--speed]

Needs nginx, because litmus cannot say that it came over HTTPS, and rclone.
"""
import argparse, base64, fcntl, http.client, os, re, shlex, shutil, sqlite3, subprocess, sys, tempfile, time
from email.utils import formatdate
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent))
import r203_http_regression as f
from r205_recovery_http import freeport

parser = argparse.ArgumentParser()
parser.add_argument('--binary', type=Path, required=True)
parser.add_argument('--web', type=Path, required=True)
parser.add_argument('--litmus', default='litmus', help='the command that starts litmus')
parser.add_argument('--speed', action='store_true', help='also measure listings and small files')
options = parser.parse_args()
ONE, TWO = 'a1b2c3d4-0000-4000-8000-000000000051', 'a1b2c3d4-0000-4000-8000-000000000052'
MOST = 3_000_000
NGINX = '''pid {temp}/pid; error_log {temp}/err; daemon off; events {{}}
http {{ access_log off; client_max_body_size 0;
  client_body_temp_path {temp}/b; proxy_temp_path {temp}/p; fastcgi_temp_path {temp}/f; uwsgi_temp_path {temp}/u; scgi_temp_path {temp}/s;
  map $http_destination $dest {{ ~^http://(.*)$ https://$1; default $http_destination; }}
  server {{ listen 127.0.0.1:{front}; location / {{
    proxy_pass http://127.0.0.1:{dav}; proxy_http_version 1.1; proxy_set_header Connection ""; proxy_set_header Host $http_host;
    proxy_set_header Destination $dest; proxy_set_header X-Forwarded-Proto https; proxy_buffering off; proxy_request_buffering off; }} }} }}'''


class Dav:
    def __init__(self, port, name):
        self.port = port
        self.login = 'Basic ' + base64.b64encode(f'{name}:{f.PASSWORD}'.encode()).decode()

    def __call__(self, method, path, body=None, chunked=False, **headers):
        link = http.client.HTTPConnection('127.0.0.1', self.port, timeout=30)
        sent = {'Authorization': self.login, 'X-Forwarded-Proto': 'https', 'Host': 'nas.test'}
        sent |= {name.replace('_', '-'): value for name, value in headers.items()}
        if chunked:
            sent['Transfer-Encoding'] = 'chunked'
            whole, size = body, 65536
            body = (whole[at:at + size] for at in range(0, len(whole), size))
        link.request(method, '/dav/' + path, body, sent, encode_chunked=chunked)
        answer = link.getresponse()
        self.headers, self.body = answer.headers, answer.read()
        link.close()
        return answer.status

    def to(self, path, method, where, **more):
        return self(method, path, Destination='https://nas.test/dav/' + where, **more)


def is_(actual, wanted, about=''):
    assert actual == wanted, (about, 'expected', wanted, 'got', actual)


def litmus(front):
    command = shlex.split(options.litmus) + ['-k', f'http://127.0.0.1:{front}/dav/home/', 'one', f.PASSWORD]
    env = os.environ | {'TESTS': 'basic copymove props locks http'}
    with tempfile.TemporaryDirectory() as here:
        out = subprocess.run(command, env=env, cwd=here, capture_output=True, text=True, timeout=120)
    lines = [line for line in (out.stdout + out.stderr).replace('\r', '\n').splitlines()]
    summaries = [line for line in lines if line.startswith('<- summary')]
    wrong = [line for line in lines if 'FAIL' in line or 'SKIPPED' in line]
    assert len(summaries) == 5 and not wrong and all(' 0 failed' in line for line in summaries), (wrong, lines[-20:])
    return ', '.join(line.split('`')[1].split("'")[0] + ' ' + line.split('of ')[1].split(' ')[0] for line in summaries)


def saving(dav, data, db):
    home = data / 'homes' / ONE
    is_(dav('PUT', 'home/report.txt', b'first'), 201)
    db.execute("INSERT INTO file_metadata(owner_id,scope,path,tags,favorite,accessed) VALUES(?,'home','report.txt','[\"work\"]',1,1)", (ONE,))
    versions = lambda name: [(home / row[0]).read_bytes() for row in db.execute('SELECT storage FROM versions WHERE path=? ORDER BY rowid', (name,))]
    # Saving in place, twice in a short time: the first content is what a person would want back.
    is_(dav('PUT', 'home/report.txt', b'second'), 204)
    is_(dav('PUT', 'home/report.txt', b'third'), 204)
    is_(versions('report.txt'), [b'first'])
    # Saving as many programs do: write a new file, move it over the old one.
    db.execute('UPDATE versions SET created=created-3600')
    is_(dav('PUT', 'home/report.tmp', b'fourth'), 201)
    is_(dav.to('home/report.tmp', 'MOVE', 'home/report.txt', Overwrite='F'), 412)
    is_(dav.to('home/report.tmp', 'MOVE', 'home/report.txt'), 204)
    is_((home / 'report.txt').read_bytes(), b'fourth')
    assert not (home / 'report.tmp').exists()
    is_(versions('report.txt'), [b'first', b'third'])
    is_(db.execute("SELECT tags,favorite FROM file_metadata WHERE path='report.txt'").fetchall(), [('["work"]', 1)], 'tags')
    # A copy over a file, and a folder over a folder, which goes to the trash.
    db.execute('UPDATE versions SET created=created-3600')
    is_(dav('PUT', 'home/other.txt', b'fifth'), 201)
    is_(dav.to('home/other.txt', 'COPY', 'home/report.txt'), 204)
    is_(versions('report.txt'), [b'first', b'third', b'fourth'])
    for name in 'ab':
        is_(dav('MKCOL', f'home/{name}'), 201)
        is_(dav('PUT', f'home/{name}/{name}.txt', b'x'), 201)
    is_(dav.to('home/a/', 'MOVE', 'home/b/'), 204)
    is_(sorted(path.name for path in (home / 'b').iterdir()), ['a.txt'])
    trash = db.execute("SELECT storage FROM trash WHERE path='b'").fetchone()
    assert (home / trash[0] / 'b.txt').is_file()
    is_(dav.to('home/b/a.txt', 'MOVE', 'home/b'), 409, 'a folder is not lost to something in it')
    is_(dav.to('home/b', 'COPY', 'home/b/c'), 403)
    is_(dav.to('home/other.txt', 'COPY', 'shared/other.txt'), 502)
    is_(list((home / '.uploads').iterdir()), [], 'nothing is left over')


def others(dav, data, db):
    """What another program or person wrote is kept even when this person saved a moment ago."""
    home = data / 'homes' / ONE
    versions = lambda name: [(home / row[0]).read_bytes() for row in db.execute('SELECT storage FROM versions WHERE path=? ORDER BY rowid', (name,))]
    is_(dav('PUT', 'home/plan.txt', b'mine 1'), 201)
    is_(dav('PUT', 'home/plan.txt', b'mine 2'), 204)
    (home / 'plan.txt').write_bytes(b'from the network drive')
    is_(dav('PUT', 'home/plan.txt', b'mine 3'), 204)
    is_(dav('PUT', 'home/plan.txt', b'mine 4'), 204)
    assert b'from the network drive' in versions('plan.txt') and b'mine 3' not in versions('plan.txt'), versions('plan.txt')
    # Comments belong to the name, whatever way the file is saved.
    old = (home / 'plan.txt').stat()
    db.execute("INSERT INTO file_comments(id,namespace,path,target_device,target_inode,author_id,author_name,body,created,updated) VALUES('c1',?,'plan.txt',?,?,?,'one','good',1,1)", (f'home:{ONE}', old.st_dev, old.st_ino, ONE))
    about = lambda: db.execute("SELECT target_inode FROM file_comments WHERE id='c1'").fetchone()[0]
    is_(dav('PUT', 'home/plan.txt', b'saved in place'), 204)
    is_(about(), (home / 'plan.txt').stat().st_ino)
    is_(dav('PUT', 'home/plan.tmp', b'saved by moving'), 201)
    is_(dav.to('home/plan.tmp', 'MOVE', 'home/plan.txt'), 204)
    is_(about(), (home / 'plan.txt').stat().st_ino)
    # A name that looks like an address stays the name it is.
    (home / '100%.txt').write_bytes(b'another file')
    is_(dav('PUT', 'home/100%2525.txt', b'x'), 201)
    is_((home / '100%25.txt').read_bytes(), b'x')
    is_(dav('PUT', 'home/100%2525.txt', b'y'), 204)
    is_(dav.to('home/100%2525.txt', 'MOVE', 'home/a%252Fb.txt'), 201)
    is_((home / 'a%2Fb.txt').read_bytes(), b'y')
    is_(dav('DELETE', 'home/a%252Fb.txt'), 204)
    is_((home / '100%.txt').read_bytes(), b'another file')


def limits(dav, data):
    """A request that would cost others their listing or the server its memory."""
    home, set_ = data / 'homes' / ONE, '<D:propertyupdate xmlns:D="DAV:"><D:set><D:prop>{}</D:prop></D:set></D:propertyupdate>'
    is_(dav('PUT', 'home/limits.txt', b'x'), 201)
    for prop in ('<x:lang xmlns:x="http://www.w3.org/2000/xmlns/"/>', '<x:\u00aa xmlns:x="urn:x"/>'):
        is_(dav('PROPPATCH', 'home/limits.txt', set_.format(prop).encode()), 400, prop)
    is_(dav('PROPPATCH', 'home/limits.txt', set_.format(f'<a xmlns="{"u" * 2000}">{"<b/>" * 5000}</a>').encode()), 207)
    assert b'507' in dav.body and len(dav.body) < 10_000, dav.body[:500]
    names = ''.join(f'<x:n{at}/>' for at in range(50))
    ask = f'<D:propfind xmlns:D="DAV:" xmlns:x="{"u" * 2000}"><D:prop>{names}</D:prop></D:propfind>'
    is_(dav('PROPFIND', 'home/', ask.encode(), Depth='1'), 400)
    # Without a length the space of this person still ends where it ends.
    limit = MOST // 2
    with sqlite3.connect(data / '.shnas.db', timeout=20) as db:
        used = sum(path.stat().st_size for path in home.rglob('*') if path.is_file())
        db.execute('UPDATE users SET quota_bytes=? WHERE id=?', (used + limit, ONE))
    try:
        # Both programs send everything before they read, and still learn why it was refused.
        is_(dav('PUT', 'home/too-much', bytes(MOST), chunked=True), 507)
        is_(dav('PUT', 'home/too-much', bytes(MOST)), 507)
        assert not (home / 'too-much').exists()
    finally:
        with sqlite3.connect(data / '.shnas.db', timeout=20) as db:
            db.execute('UPDATE users SET quota_bytes=1073741824 WHERE id=?', (ONE,))
    is_(list((home / '.uploads').iterdir()), [], 'nothing is left over')


def finder(dav, web, data):
    """Sends without a length, and may go through the web server when there is no nginx."""
    home, content = data / 'homes' / ONE, os.urandom(400_000)
    for at, door in enumerate((dav, web)):
        is_(door('PUT', f'home/movie{at}.mov', content, chunked=True, X_Expected_Entity_Length=str(len(content))), 201, at)
        is_(door('PUT', f'home/movie{at}.mov', content[1:], chunked=True), 204, at)
        is_((home / f'movie{at}.mov').read_bytes(), content[1:])
        is_(door('PUT', f'home/movie{at}.mov', b'short', chunked=True, X_Expected_Entity_Length='9'), 400)
        is_(door('PUT', f'home/movie{at}.mov', b'part', Content_Range='bytes 0-3/9'), 400)
        is_((home / f'movie{at}.mov').read_bytes(), content[1:], 'a refused body changes nothing')
    is_(dav('PUT', 'home/huge', bytes(MOST + 1), chunked=True), 413)
    is_(dav('PUT', 'home/none/file', b'x'), 409)
    is_(list((home / '.uploads').iterdir()), [], 'nothing is left over')


def windows(dav, data):
    path, home = 'home/letter.docx', data / 'homes' / ONE
    wish = b'<D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype><D:owner><D:href>PC\\me</D:href></D:owner></D:lockinfo>'
    is_(dav('LOCK', path, wish, Timeout='Second-3600'), 201)
    token = dav.headers['Lock-Token']
    assert re.search(rb'Second-(600|59\d)<', dav.body) and b'PC\\me' in dav.body, dav.body
    is_(dav('PUT', path, b'without the token'), 423)
    is_(dav('PUT', path, b'hello', If=f'({token})'), 204)
    # Other programs on the server see the lock on the new content as well.
    with open(home / 'letter.docx', 'r+b') as other:
        try:
            fcntl.lockf(other, fcntl.LOCK_EX | fcntl.LOCK_NB)
            raise AssertionError('another program could take the lock')
        except BlockingIOError:
            pass
    when = 1_500_000_000
    date = formatdate(when, usegmt=True)
    edits = f'<D:propertyupdate xmlns:D="DAV:" xmlns:Z="urn:schemas-microsoft-com:"><D:set><D:prop><Z:Win32CreationTime>{date}</Z:Win32CreationTime><Z:Win32LastModifiedTime>{date}</Z:Win32LastModifiedTime><Z:Win32FileAttributes>00000020</Z:Win32FileAttributes></D:prop></D:set></D:propertyupdate>'
    is_(dav('PROPPATCH', path, edits.encode()), 423)
    is_(dav('PROPPATCH', path, edits.encode(), If=f'({token})'), 207)
    is_(dav.body.count(b'200 OK'), 3)
    is_(int((home / 'letter.docx').stat().st_mtime), when)
    is_(dav('PROPFIND', path, Depth='0'), 207)
    assert date.encode() in dav.body and b'<D:activelock>' in dav.body, dav.body
    is_(dav('UNLOCK', path, Lock_Token=token), 204)
    is_(dav('PUT', path, b'after'), 204)
    ask = b'<propfind xmlns="DAV:"><prop><quota-available-bytes/><quota-used-bytes/></prop></propfind>'
    for _ in range(300):  # The space is counted in the background; until then it is not in the answer.
        is_(dav('PROPFIND', 'home/', ask, Depth='0'), 207)
        if b'<D:quota-available-bytes>' in dav.body:
            break
        time.sleep(.1)
    left = int(dav.body.split(b'<D:quota-available-bytes>')[1].split(b'<')[0])
    assert 0 < left <= 1 << 30, left
    is_(dav('PROPFIND', 'home/', Depth='infinity'), 403)


def same_line(dav):
    """An app that is refused goes on over the same connection, also when its question came in two pieces."""
    ask = b'<propfind xmlns="DAV:"><prop><resourcetype/></prop></propfind>'
    line = http.client.HTTPConnection('127.0.0.1', dav.port, timeout=10)
    wrong = 'Basic ' + base64.b64encode(b'one:wrong').decode()
    for method, path, login, wanted in (('PROPFIND', 'home/', wrong, 401), ('PROPFIND', 'home/none', dav.login, 404), ('REPORT', 'home/', dav.login, 405), ('DELETE', 'home/none', dav.login, 404), ('PROPFIND', 'home/', dav.login, 207)):
        line.putrequest(method, '/dav/' + path)
        for name, value in {'Authorization': login, 'X-Forwarded-Proto': 'https', 'Depth': '0', 'Content-Length': str(len(ask))}.items():
            line.putheader(name, value)
        line.endheaders()
        time.sleep(.05)
        line.send(ask)
        answer = line.getresponse()
        answer.read()
        is_(answer.status, wanted, (method, path))
        assert answer.headers.get('Connection') != 'close', method
    line.close()


def two_people(one, two, data):
    is_(one('PUT', 'shared/ours.txt', b'one'), 201)
    is_(two('PUT', 'shared/mine.txt', b'two'), 201)
    is_(two('PUT', 'shared/ours.txt', b'two'), 403)
    for method in ('MOVE', 'COPY'):
        is_(two.to('shared/mine.txt', method, 'shared/ours.txt'), 403)
    is_(two('PROPPATCH', 'shared/ours.txt', b'<D:propertyupdate xmlns:D="DAV:"><D:set><D:prop><x>1</x></D:prop></D:set></D:propertyupdate>'), 403)
    is_((data / 'shared/ours.txt').read_bytes(), b'one')
    wish = b'<D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockinfo>'
    for path in ('shared/ours.txt', 'shared/'):
        is_(two('LOCK', path, wish), 403, 'nobody stops the others from writing')
    is_(two('LOCK', 'shared/mine.txt', wish), 200)
    is_(one('PUT', 'shared/ours.txt', b'one again'), 204)
    is_(two('UNLOCK', 'shared/mine.txt', Lock_Token=two.headers['Lock-Token']), 204)
    is_(two('PROPFIND', f'team/{ONE}/', Depth='1'), 404)


def rclone(dav_port, temp, data):
    source = temp / 'pictures'
    (source / '여름 휴가').mkdir(parents=True)
    for number in range(20):
        path = source / '여름 휴가' / f'{number} & #.jpg'
        path.write_bytes(os.urandom(1000 + number))
        os.utime(path, (1_400_000_000 + number,) * 2)
    secret = subprocess.run(['rclone', 'obscure', f.PASSWORD], capture_output=True, text=True, check=True).stdout.strip()
    base = ['rclone', '--config', '/dev/null', '--webdav-url', f'http://127.0.0.1:{dav_port}/dav/home', '--webdav-vendor', 'owncloud',
            '--webdav-user', 'one', '--webdav-pass', secret, '--webdav-headers', 'X-Forwarded-Proto,https', '--stats-one-line', '-v']
    def run(*more):
        done = subprocess.run(base + [str(part) for part in more], capture_output=True, text=True, timeout=60)
        assert done.returncode == 0, done.stderr[-1500:]
        return done.stderr
    is_(run('sync', source, ':webdav:pictures').count(': Copied'), 20)
    is_(int((data / 'homes' / ONE / 'pictures/여름 휴가/7 & #.jpg').stat().st_mtime), 1_400_000_007)
    is_(run('sync', source, ':webdav:pictures').count(': Copied'), 0, 'the second time nothing is new')
    back = temp / 'back'
    run('copy', ':webdav:pictures', back)
    is_(sorted((path.name, path.read_bytes(), int(path.stat().st_mtime)) for path in back.rglob('*.jpg')),
        sorted((path.name, path.read_bytes(), int(path.stat().st_mtime)) for path in source.rglob('*.jpg')))


def speed(dav):
    def measure(action, times):
        began = time.perf_counter()
        for at in range(times):
            action(at)
        return (time.perf_counter() - began) / times * 1000
    dav('MKCOL', 'home/many')
    content = bytes(4096)
    print(f"  new small file {measure(lambda at: dav('PUT', f'home/many/{at:04}.bin', content), 2000):.2f} ms")
    print(f"  saving again {measure(lambda at: dav('PUT', f'home/many/{at:04}.bin', content), 300):.2f} ms")
    usual = b'<propfind xmlns="DAV:"><prop><resourcetype/><getcontentlength/><getetag/><getlastmodified/></prop></propfind>'
    for name, ask in (('allprop', None), ('usual properties', usual)):
        first = measure(lambda _: dav('PROPFIND', 'home/many', ask, Depth='1'), 1)
        time.sleep(1.5)
        again = measure(lambda _: dav('PROPFIND', 'home/many', ask, Depth='1'), 20)
        print(f'  folder with 2000 files, {name}: {first:.1f} ms, then {again:.1f} ms, {len(dav.body) // 1024} KiB')


def main():
    binary = options.binary.resolve()
    with tempfile.TemporaryDirectory(prefix='shnas-webdav-') as temp:
        temp = Path(temp)
        data = temp / 'data'
        data.mkdir()
        port, dav, front = freeport(), freeport(), freeport()
        own = {'NAS_DAV_PROXY_URL': f'http://127.0.0.1:{dav}'}
        with f.server(binary, data, options.web.resolve(), port, own), sqlite3.connect(data / '.shnas.db', isolation_level=None, timeout=20) as db:
            for ident, name in ((ONE, 'one'), (TWO, 'two')):
                db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,'user',?,1073741824,'active',1,0,0)", (ident, name, f.verifier()))
                (data / 'homes' / ident).mkdir(parents=True)
            db.execute("INSERT INTO feature_flags(name,enabled) VALUES('webdav',1) ON CONFLICT(name) DO UPDATE SET enabled=1")
            (temp / 'nginx.conf').write_text(NGINX.format(temp=temp, front=front, dav=dav))
            env = {k: v for k, v in os.environ.items() if not k.startswith(('NAS_', 'COMPOSE_'))}
            env |= {'NAS_ROOT': str(data), 'NAS_DB': str(data / '.shnas.db'), 'NAS_STATIC': str(options.web.resolve()), 'NAS_SECRET': f.SECRET,
                    'NAS_TOTAL_QUOTA_BYTES': '0', 'NAS_DAV_PORT': str(dav), 'NAS_DAV_MAX_BODY': str(MOST)}
            nginx = shutil.which('nginx') or '/usr/sbin/nginx'
            with open(temp / 'log', 'wb') as log:
                programs = [subprocess.Popen([str(binary), role], env=env, stdout=log, stderr=log) for role in ('webdav', 'catalog-worker')]
                programs += [subprocess.Popen([nginx, '-c', str(temp / 'nginx.conf'), '-p', str(temp)], stdout=log, stderr=log)]
                try:
                    one, two, web = Dav(dav, 'one'), Dav(dav, 'two'), Dav(port, 'one')
                    for _ in range(100):
                        try:
                            if one('OPTIONS', 'home/') == 200:
                                break
                        except OSError:
                            pass
                        time.sleep(.1)
                    saving(one, data, db)
                    print('saving over a file keeps its versions, tags and folders')
                    others(one, data, db)
                    print('what others wrote is kept, comments stay, names are taken as they are')
                    limits(one, data)
                    print('small requests stay small')
                    finder(one, web, data)
                    print('bodies without a length arrive whole or not at all')
                    windows(one, data)
                    print('locks, dates and free space as Windows asks for them')
                    same_line(one)
                    print('a refusal leaves the connection as it was')
                    two_people(one, two, data)
                    print('nobody replaces the file of another person')
                    rclone(dav, temp, data)
                    print('rclone keeps the dates and has nothing to do the second time')
                    print('litmus: ' + litmus(front))
                    if options.speed:
                        speed(one)
                except BaseException:
                    print((temp / 'log').read_text()[-2000:])
                    raise
                finally:
                    for program in programs:
                        program.terminate()
                        program.wait()
    print('all good')


main()
