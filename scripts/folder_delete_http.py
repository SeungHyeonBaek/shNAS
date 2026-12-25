#!/usr/bin/env python3
"""A team folder with traces everywhere (uploads, trash, versions, links) is deleted: the server must start again.
Usage: python3 scripts/folder_delete_http.py --binary /path/to/shnas --web web
"""
import argparse, sqlite3, sys, tempfile, time
from pathlib import Path

import r203_http_regression as f
from r205_recovery_http import freeport

BOSS = 'a1b2c3d4-0000-4000-8000-000000000001'
PART = 4 * 1024 * 1024
failed = []


def check(name, good, detail=''):
    print('ok  ' if good else 'FAIL', name, '' if good else detail)
    if not good:
        failed.append(name)


def main():
    p = argparse.ArgumentParser()
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    a = p.parse_args()
    with tempfile.TemporaryDirectory(prefix='shnas-folder-delete-') as t:
        root, port = Path(t) / 'data', freeport()
        root.mkdir()

        def sql(text, *values):
            with sqlite3.connect(root / '.shnas.db') as db:
                return db.execute(text, values).fetchall()
        serve = lambda: f.server(a.binary.resolve(), root, a.web.resolve(), port)
        with serve():
            pass
        sql("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,'boss','admin',?,1073741824,'active',?,0,0)", BOSS, f.verifier(), int(time.time()))
        (root / 'homes' / BOSS).mkdir(parents=True, exist_ok=True)
        with serve() as boss:
            boss.login('boss')

            def ask(method, path, wanted=(200, 201), **more):
                status, body = boss.request(method, path, **more)
                assert status in wanted, (method, path, status, body)
                return body
            team = ask('POST', '/api/v2/folders', payload={'v': 1, 'name': 'Family'})['id']
            scope = f'team:{team}'

            def begin(name, size):
                return ask('POST', '/api/v2/uploads/resumable', payload={'v': 1, 'scope': scope, 'path': '', 'name': name, 'total_bytes': size, 'part_size': PART})

            def part(made, index, size, total):
                start = index * PART
                ask('PUT', f"/api/v2/uploads/resumable/{made['id']}?part={index}", data=b'x' * size, headers={'Content-Range': f'bytes {start}-{start + size - 1}/{total}', 'Content-Type': 'application/octet-stream'})

            for name in ('kept.bin', 'gone.bin'):
                done = begin(name, 5)
                part(done, 0, 5, 5)
                ask('POST', '/api/v2/uploads/resumable/complete', payload={'v': 1, 'id': done['id']})
            for _ in range(100):
                if sql("SELECT count(*) FROM upload_sessions WHERE state='complete'")[0][0] == 2:
                    break
                time.sleep(.1)
            cancelled = begin('cancelled.bin', PART + 9)
            part(cancelled, 0, PART, PART + 9)
            ask('DELETE', f"/api/v2/uploads/resumable/{cancelled['id']}")
            half = begin('half.bin', PART + 9)
            part(half, 0, PART, PART + 9)
            ask('POST', '/api/v2/files/delete', payload={'v': 1, 'scope': scope, 'path': 'gone.bin'})
            states = sorted(row[0] for row in sql('SELECT state FROM upload_sessions'))
            check('uploads of every kind are there', states == ['complete', 'complete', 'revoked', 'uploading'], states)
            ask('DELETE', f'/api/v2/folders/{team}?force=1')
            check('the folder is gone', sql('SELECT count(*) FROM team_folders')[0][0] == 0)
            check('with it the record of its uploads and the space they held', not sql('SELECT id FROM upload_sessions') and not sql('SELECT id FROM quota_reservations'), [sql('SELECT state FROM upload_sessions'), sql('SELECT * FROM quota_reservations')])
            left = [str(x.relative_to(root)) for x in root.rglob('*') if team in str(x)]
            check('and its files', not left, left)
        # Servers of older versions still hold such records.
        sql("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,created,updated,expires,part_size) VALUES('old-done',?,'team:nowhere','','a',5,5,'complete',1,1,1,0),('old-stopped',?,'team:nowhere','','b',5,0,'revoked',1,1,1,0),('old-half',?,'team:nowhere','','c',5,0,'uploading',1,1,1,4194304)", BOSS, BOSS, BOSS)
        try:
            with serve() as again:
                again.login('boss')
                check('the server starts again', again.request('GET', '/api/v2/me')[0] == 200)
        except RuntimeError as error:
            check('the server starts again', False, error)
        check('and forgets uploads to folders that are no more', not sql('SELECT id FROM upload_sessions'), sql('SELECT id,state FROM upload_sessions'))
    print('FAILED: ' + ', '.join(failed) if failed else 'all passed')
    return bool(failed)


if __name__ == '__main__':
    sys.exit(main())
