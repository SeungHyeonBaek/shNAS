#!/usr/bin/env python3
"""A thumbnail is made even when the same user already runs hundreds of threads, as on a desktop or on a
server with many cores. Run it as an ordinary user: the kernel does not count root."""
import argparse
import sqlite3
import struct
import sys
import tempfile
import threading
import time
import zlib
from pathlib import Path

import r203_http_regression as f
from r205_recovery_http import freeport

ANN = 'a1b2c3d4-0000-4000-8000-000000000091'


def png(width, height):
    def part(name, data):
        return struct.pack('>I', len(data)) + name + data + struct.pack('>I', zlib.crc32(name + data))
    rows = (b'\0' + b'\xc0\x40\x20' * width) * height
    return b'\x89PNG\r\n\x1a\n' + part(b'IHDR', struct.pack('>IIBBBBB', width, height, 8, 2, 0, 0, 0)) + part(b'IDAT', zlib.compress(rows)) + part(b'IEND', b'')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    a = p.parse_args()
    done = threading.Event()
    others = [threading.Thread(target=done.wait, daemon=True) for _ in range(300)]
    with tempfile.TemporaryDirectory(prefix='shnas-limit-') as temp:
        root, port = Path(temp) / 'data', freeport()
        root.mkdir()
        with f.server(a.binary.resolve(), root, a.web.resolve(), port):
            pass
        home = root / 'homes' / ANN
        home.mkdir(parents=True)
        (home / 'photo.png').write_bytes(png(1600, 1200))
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'ann','user',?,1073741824,'active',?,0,0)", (ANN, f.verifier(), int(time.time())))
        db.close()
        with f.server(a.binary.resolve(), root, a.web.resolve(), port) as client:
            client.login('ann')
            for other in others:
                other.start()
            status, body = client.request('GET', '/api/v2/files/thumbnail?scope=home&path=photo.png')
    done.set()
    print('ok   a thumbnail beside 300 other threads' if status == 200 else f'FAIL {status} {body}')
    return 0 if status == 200 else 1


if __name__ == '__main__':
    sys.exit(main())
