#!/usr/bin/env python3
"""What a NAS without any optional feature must still do with photos and archives.

    python3 scripts/light_core_http.py --binary rust/target/debug/shnas --web web

Needs ffmpeg and heif-convert (libheif-examples; on Ubuntu also libheif-plugin-libde265).
"""
import argparse, base64, io, os, shutil, sqlite3, subprocess, tempfile, time, zipfile
from pathlib import Path
import r203_http_regression as f
from r205_recovery_http import freeport

ANN = 'a1b2c3d4-0000-4000-8000-000000000095'
# 64 x 48 orange pixels, as an iPhone stores its photos.
HEIC = base64.b64decode(
    'AAAAHGZ0eXBoZWljAAAAAG1pZjFoZWljbWlhZgAAAX1tZXRhAAAAAAAAACFoZGxyAAAAAAAAAABwaWN0AAAAAAAAAAAAAAAAAAAA'
    'ACJpbG9jAAAAAERAAAEAAQAAAAABoQABAAAAAAAAABoAAAAjaWluZgAAAAAAAQAAABVpbmZlAgAAAAABAABodmMxAAAAAA5waXRt'
    'AAAAAAABAAAA/WlwcnAAAADdaXBjbwAAAHZodmNDAQNwAAAAkAAAAAAAHvAA/P34+AAADwNgAAEAGEABDAH//wNwAAADAJAAAAMA'
    'AAMAHroCQGEAAQAqQgEBA3AAAAMAkAAAAwAAAwAeoCCBBZbq5Ka5uAhoMCAAAAMDIAAAAwAhYgABAAZEAcFzwIkAAAATY29scm5j'
    'bHgAAQANAAaAAAAAFGlzcGUAAAAAAAAAQAAAAEAAAAAoY2xhcAAAAEAAAAABAAAAMAAAAAEAAAAAAAAAAv////AAAAACAAAAEHBp'
    'eGkAAAAAAwgICAAAABhpcG1hAAAAAAAAAAEAAQWBAgMFhAAAACJtZGF0AAAAFigBrwtg9eWDr7xyQ/f5zQg3S1P9Q4A='
)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    p.add_argument('--photo', type=Path, help='also convert this photo and say how long it takes')
    a = p.parse_args()
    failed = []

    def check(name, ok, detail=''):
        print('ok  ' if ok else 'FAIL', name, '' if ok else detail, flush=True)
        failed.extend([] if ok else [name])

    with tempfile.TemporaryDirectory(prefix='shnas-light-') as temp:
        root, port = Path(temp) / 'data', freeport()
        root.mkdir()
        with f.server(a.binary.resolve(), root, a.web.resolve(), port):
            pass
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,1073741824,'active',?,0,0)", (ANN, f.verifier(), int(time.time())))
        db.close()
        home = root / 'homes' / ANN
        home.mkdir(parents=True)
        for name in ('IMG_1.HEIC', 'IMG_2.heif'):
            (home / name).write_bytes(HEIC)
        (home / 'broken.heic').write_bytes(HEIC[:200])
        (home / 'letter.docx').write_bytes(b'PK')
        with zipfile.ZipFile(home / 'trip.zip', 'w') as archive:
            archive.writestr('sea.txt', 'sea')
        # The addresses of all services are set, as compose.yaml does; none of them is there.
        settings = {'NAS_COMPONENTS': '', 'NAS_DOCRENDER_URL': 'http://docrender:8090', 'NAS_DOCRENDER_SECRET': 'x' * 40}
        with f.server(a.binary.resolve(), root, a.web.resolve(), port, settings) as client:
            client.login('ann')

            def get(kind, name):
                try:
                    with client.opener.open(f'{client.base}/api/v2/files/{kind}?scope=home&path={name}', timeout=60) as answer:
                        return answer.status, answer.read()
                except f.urllib.error.HTTPError as error:
                    return error.code, error.read()
            for name in ('IMG_1.HEIC', 'IMG_2.heif'):
                for kind in ('thumbnail', 'document'):
                    status, body = get(kind, name)
                    check(f'{kind} of {name}', status == 200 and body[:3] == b'\xff\xd8\xff', (status, body[:200]))
            # What ffmpeg can make here to be read back; the server uses the same program.
            for name in ('film.mkv', 'film.m4v', 'film.avi', 'film.mp4', 'moving.gif', 'plain.bmp', 'scan.tiff', 'new.avif'):
                if not shutil.which('ffmpeg') or subprocess.run(['ffmpeg', '-loglevel', 'error', '-nostdin', '-f', 'lavfi', '-i', 'testsrc=s=640x480:d=2:r=5', *(['-frames:v', '1'] if name[-4:] in ('.bmp', 'tiff', 'avif') else []), str(home / name)], capture_output=True).returncode:
                    print('skip', name, 'cannot be made here')
                    continue
                status, body = get('thumbnail', name)
                check(f'thumbnail of {name}', status == 200 and body[:3] == b'\xff\xd8\xff' and len(body) < 40000, (status, body[:200]))
            if (home / 'film.mp4').is_file():
                # Eight gigabytes less a little, of which only the beginning is there. Copying it would take minutes.
                (home / 'long.mp4').write_bytes((home / 'film.mp4').read_bytes())
                os.truncate(home / 'long.mp4', (8 << 30) - 4096)
                before = time.monotonic()
                status, body = get('thumbnail', 'long.mp4')
                took = time.monotonic() - before
                check('a very large film has its picture in a moment', status == 200 and took < 15, (status, body[:200], took))
                print(f'     {took:.2f} s')
            (home / 'torn.mkv').write_bytes(b'\x1a\x45\xdf\xa3' + b'x' * 5000)
            get('thumbnail', 'torn.mkv')
            before = time.monotonic()
            status, body = get('thumbnail', 'torn.mkv')
            check('a damaged film is not tried again and again', status == 400 and time.monotonic() - before < 0.1, (status, body[:200], time.monotonic() - before))
            (home / 'playlist.avi').write_bytes(b'#EXTM3U\nfile:///etc/passwd\n')
            status, body = get('thumbnail', 'playlist.avi')
            check('a file that is not what its name says has no picture', status >= 400, status)
            status, body = get('document', 'broken.heic')
            check('a broken photo is an error, not a hang', status >= 400, status)
            status, body = get('document', 'letter.docx')
            check('a document says that the feature is missing', b'preview-disabled' in body, (status, body[:200]))
            status, body = get('archive-list', 'trip.zip')
            check('a ZIP file can be looked into', status == 200 and b'sea.txt' in body, (status, body[:200]))
            if a.photo:
                (home / 'big.heic').write_bytes(a.photo.read_bytes())
                for kind in ('thumbnail', 'document', 'document'):
                    before = time.monotonic()
                    status, body = get(kind, 'big.heic')
                    print(f'     {kind}: {status}, {len(body)} bytes, {time.monotonic() - before:.2f} s')
    raise SystemExit(f'failed: {failed}' if failed else 0)


if __name__ == '__main__':
    main()
