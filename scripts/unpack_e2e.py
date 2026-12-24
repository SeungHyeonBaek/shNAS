"""Unpacks archives of every kind, and those that somebody made to do harm.

    python3 scripts/unpack_e2e.py --binary rust/target/debug/shnas --web web

Needs bsdtar (libarchive-tools) and 7z.
"""
import argparse, io, os, shutil, sqlite3, struct, subprocess, sys, tarfile, tempfile, time, zipfile, zlib
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent))
import r203_http_regression as f
from locked_zip import locked_zip
from r205_recovery_http import freeport

parser = argparse.ArgumentParser()
parser.add_argument('--binary', type=Path, required=True)
parser.add_argument('--web', type=Path, required=True)
options = parser.parse_args()
ONE = 'a1b2c3d4-0000-4000-8000-000000000071'
FILES = {'여행/바다 1.txt': b'sea' * 1000, '여행/깊은 곳/.gitignore': b'x', 'README': b'read me', '빈 파일': b''}


def is_(actual, wanted, about=''):
    assert actual == wanted, (about, 'expected', wanted, 'got', actual)


def rar(files):
    """A RAR file (version 4) that stores its files. There is no free program that makes one."""
    def block(kind, flags, body, more=b''):
        head = struct.pack('<BHH', kind, flags, 7 + len(body)) + body
        return struct.pack('<H', zlib.crc32(head) & 0xffff) + head + more
    out = b'Rar!\x1a\x07\x00' + block(0x73, 0, bytes(6))
    for name, content in files.items():
        # The name twice, the second time as UTF-16 in the way of RAR: every character with its own high byte.
        plain, wide = name.encode('ascii', 'replace'), b''
        for at in range(0, len(name), 4):
            part = name[at:at + 4]
            wide += bytes([int(''.join('10' for _ in part).ljust(8, '0'), 2)]) + part.encode('utf-16-le')
        raw = plain + b'\0' + b'\0' + wide
        body = struct.pack('<IIBIIBBHI', len(content), len(content), 3, zlib.crc32(content), 0x5a210000, 29, 0x30, len(raw), 0o100644) + raw
        out += block(0x74, 0x8000 | 0x200, body, content)
    return out + block(0x7b, 0x4000, b'')


def main():
    with tempfile.TemporaryDirectory(prefix='shnas-unpack-') as temp:
        temp = Path(temp)
        data, source = temp / 'data', temp / 'source'
        home = data / 'homes' / ONE
        home.mkdir(parents=True)
        for name, content in FILES.items():
            (source / name).parent.mkdir(parents=True, exist_ok=True)
            (source / name).write_bytes(content)
            os.utime(source / name, (1_400_000_000,) * 2)
        with f.server(options.binary.resolve(), data, options.web.resolve(), freeport()) as client:
            def account(quota):
                with sqlite3.connect(data / '.shnas.db', timeout=20) as db:
                    db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'one','user',?,?,'active',1,0,0) ON CONFLICT(id) DO UPDATE SET quota_bytes=excluded.quota_bytes", (ONE, f.verifier(), quota))
            account(1 << 30)
            client.login('one')

            def unpack(name, stop=False, **more):
                status, job = client.request('POST', '/api/v2/files/extract', {'v': 1, 'scope': 'home', 'path': name} | more)
                if status not in (201, 202):
                    return job['error']['code']
                if stop:
                    is_(status, 202, 'still running')
                    is_(client.request('DELETE', '/api/v2/files/extract/' + job['id'])[0], 200)
                while job['state'] == 'running':
                    time.sleep(.2)
                    status, job = client.request('GET', '/api/v2/files/extract/' + job['id'])
                    is_(status, 200)
                return job.get('error') or job

            def tree(folder):
                return {str(path.relative_to(folder)): path.read_bytes() for path in folder.rglob('*') if path.is_file()}

            def clean():
                is_([path.name for path in (home / '.uploads').iterdir()], [], 'nothing is left over')
                with sqlite3.connect(data / '.shnas.db', timeout=20) as db:
                    is_(db.execute('SELECT count(*) FROM quota_reservations').fetchone()[0], 0, 'space still taken')

            for kind, mode in (('tar', 'w'), ('tar.gz', 'w:gz'), ('tgz', 'w:gz'), ('tar.bz2', 'w:bz2'), ('tar.xz', 'w:xz')):
                with tarfile.open(home / f'{kind[-3:]}-{len(kind)}.{kind}', mode) as pack:
                    for name in FILES:
                        pack.add(source / name, name)
            subprocess.run(['7z', 'a', '-bso0', '-bsp0', str(home / 'seven.7z'), '.'], cwd=source, check=True)
            subprocess.run(['7z', 'a', '-bso0', '-bsp0', '-psecret', '-mhe=on', str(home / 'locked.7z'), '.'], cwd=source, check=True)
            (home / 'old.rar').write_bytes(rar(FILES))
            with zipfile.ZipFile(home / 'plain.zip', 'w', zipfile.ZIP_DEFLATED) as pack:
                for name, content in FILES.items():
                    pack.writestr(name, content)
                pack.writestr('from\\windows.txt', b'w')
            for path in sorted(home.glob('*.*')):
                if path.name == 'locked.7z':
                    continue
                done = unpack(path.name)
                assert isinstance(done, dict), (path.name, done)
                wanted = FILES | ({'from/windows.txt': b'w'} if path.suffix == '.zip' else {})
                is_(tree(home / done['path']), wanted, path.name)
                is_((done['entries'], done['skipped']), (len(wanted), 0), path.name)
                if path.suffix not in ('.zip', '.rar'):
                    is_(int((home / done['path'] / 'README').stat().st_mtime), 1_400_000_000, path.name)
                clean()
                print(f'{path.name} -> {done["path"]}/')
            is_(unpack('seven.7z')['path'], 'seven (1)')
            is_(unpack('locked.7z'), 'archive-encrypted')

            # ZIP files with a password: the old way, AES, and a Korean word as old Windows programs wrote it.
            for name, method in (('old.zip', 'ZipCrypto'), ('aes.zip', 'AES256')):
                subprocess.run(['7z', 'a', '-bso0', '-bsp0', '-tzip', f'-mem={method}', '-popen sesame', str(home / name), '.'], cwd=source, check=True)
            (home / 'korean.zip').write_bytes(locked_zip(FILES, '열려라'.encode('cp949')))
            for name, right in (('old.zip', 'open sesame'), ('aes.zip', 'open sesame'), ('korean.zip', '열려라')):
                is_(unpack(name), 'archive-password-required', name)
                is_(unpack(name, password='wrong'), 'archive-password-wrong', name)
                clean()
                is_(tree(home / unpack(name, password=right)['path']), FILES, name)
                clean()
            print('ZIP files with a password: the old way, AES, and a Korean word')
            is_(unpack('plain.zip', password='not needed')['entries'], len(FILES) + 1)
            is_(unpack('plain.zip', password=1), 'invalid-extract-dto')
            shutil.copy(home / 'plain.zip', home / '.versions.zip')
            is_(unpack('.versions.zip'), 'reserved-path')

            # One folder with the name of the archive is not put into another one. Links and second names.
            with tarfile.open(home / 'photos.tar.gz', 'w:gz') as pack:
                def add(name, content=b'', **more):
                    entry = tarfile.TarInfo(name)
                    entry.size = len(content)
                    for key, value in more.items():
                        setattr(entry, key, value)
                    pack.addfile(entry, io.BytesIO(content))
                add('photos/a.txt', b'a')
                add('photos/passwd', type=tarfile.SYMTYPE, linkname='/etc/passwd')
                add('photos/b.txt', type=tarfile.LNKTYPE, linkname='photos/a.txt')
            done = unpack('photos.tar.gz')
            is_((done['path'], done['skipped'], tree(home / 'photos')), ('photos', 1, {'a.txt': b'a', 'b.txt': b'a'}))

            # Out of the folder, through a link, into what belongs to the server, and other nonsense.
            def bad(name, *entries):
                with tarfile.open(home / name, 'w') as pack:
                    for entry_name, content, more in entries:
                        entry = tarfile.TarInfo(entry_name)
                        entry.size = len(content)
                        for key, value in more.items():
                            setattr(entry, key, value)
                        pack.addfile(entry, io.BytesIO(content))
                return unpack(name)
            is_(bad('up.tar', ('../../up.txt', b'x', {})), 'invalid-archive-member')
            is_(bad('own.tar', ('.trash/x', b'x', {})), 'invalid-archive-member')
            through = bad('through.tar', ('out', b'', {'type': tarfile.SYMTYPE, 'linkname': str(temp)}), ('out/escaped.txt', b'x', {}))
            is_(tree(home / through['path']), {'out/escaped.txt': b'x'})
            assert not (temp / 'escaped.txt').exists()
            outside = bad('absolute.tar', (str(temp / 'absolute.txt'), b'x', {}))
            assert not (temp / 'absolute.txt').exists() and outside['entries'] == 1
            (home / 'cut.tar.gz').write_bytes((home / 'tar.gz-6.tar.gz' if (home / 'tar.gz-6.tar.gz').exists() else next(home.glob('*.tar.gz'))).read_bytes()[:-40])
            is_(unpack('cut.tar.gz'), 'invalid-archive')
            with zipfile.ZipFile(home / 'damaged.zip', 'w') as pack:
                pack.writestr('a.txt', b'every letter counts')
            (home / 'damaged.zip').write_bytes((home / 'damaged.zip').read_bytes().replace(b'every letter', b'every lether'))
            is_(unpack('damaged.zip'), 'invalid-archive')
            (home / 'words.rar').write_bytes(b'these are only words, no archive at all' * 100)
            assert unpack('words.rar') in ('unsupported-archive', 'invalid-archive')
            (home / 'words.txt').write_bytes(b'x')
            is_(unpack('words.txt'), 'unsupported-archive')
            is_(unpack('missing.7z'), 'not-found')
            clean()
            print('nothing leaves the folder, broken archives leave nothing behind')

            # Far more than it says, and more than this person may have.
            with tarfile.open(home / 'bomb.tar.gz', 'w:gz', compresslevel=1) as pack:
                entry = tarfile.TarInfo('zeros')
                entry.size = 1536 << 20
                pack.addfile(entry, open('/dev/zero', 'rb'))
            is_(unpack('bomb.tar.gz'), 'quota-exceeded')
            clean()
            account(1 << 40)
            # Long enough that no computer is done before the first answer, after eight seconds.
            with tarfile.open(home / 'long.tar.gz', 'w:gz', compresslevel=1) as pack:
                entry, content = tarfile.TarInfo('zeros'), bytes(8192)
                entry.size = len(content)
                for number in range(190_000):
                    entry.name = f'{number}'
                    pack.addfile(entry, io.BytesIO(content))
            is_(unpack('long.tar.gz', stop=True), 'archive-cancelled')
            clean()
            print('too much is refused while unpacking, and it can be stopped')
    print('all good')


main()
