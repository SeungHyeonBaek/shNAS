#!/usr/bin/env python3
"""Connect backup locations over HTTP to real local SFTP, WebDAV and S3 servers (rclone serve)."""
import argparse, base64, contextlib, json, os, shutil, socket, sqlite3, subprocess, tempfile, time
from pathlib import Path
import recovery_kit, setup
import r203_http_regression as f
from r205_recovery_http import freeport

USER, PASSWORD, S3_KEY, S3_SECRET = 'nasuser', 'P@ss "wörd" 1', 'AKIATESTKEY0001', 'aB3/xY9+zK2=qwerty'
API = '/api/v2/admin/backup-connections'


@contextlib.contextmanager
def serve(kind, root, *args):
    port = freeport()
    env = {k: v for k, v in os.environ.items() if not k.startswith('RCLONE_')} | {'HOME': str(root.parent), 'RCLONE_CONFIG': '/dev/null'}
    process = subprocess.Popen(['rclone', 'serve', kind, str(root), '--addr', f'127.0.0.1:{port}', *args], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(100):
            assert process.poll() is None, f'{kind} fixture exited'
            with contextlib.suppress(OSError), socket.create_connection(('127.0.0.1', port), .2):
                break
            time.sleep(.1)
        else:
            raise RuntimeError(f'{kind} fixture did not start')
        yield port
    finally:
        process.terminate()
        process.wait(timeout=10)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    a = p.parse_args()
    binary, web = a.binary.resolve(), a.web.resolve()
    done = []

    def check(name, ok, detail=''):
        assert ok, f'{name}: {detail}'
        done.append(name)

    with tempfile.TemporaryDirectory(prefix='shnas-locations-') as temp:
        temp = Path(temp)
        root, store = temp / 'data', temp / 'store'
        root.mkdir()
        (store / 'mybucket').mkdir(parents=True)
        (root / '.shnas-rclone').mkdir(mode=0o700)
        port, conf = freeport(), root / '.shnas-rclone/rclone.conf'
        with f.server(binary, root, web, port):
            pass
        with sqlite3.connect(root / '.shnas.db') as db:
            db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
            seed_users(db, root)
        wrapper = temp / 'server.sh'
        wrapper.write_text(f'#!/bin/sh\nexport NAS_RCLONE_CONFIG={conf} NAS_RCLONE_BIN={shutil.which("rclone")} NAS_RCLONE_MIN_INTERVAL_MS=250\nexec {binary} "$@"\n')
        wrapper.chmod(0o755)
        # One host key: rclone before 1.64 cannot be told which key type to ask for.
        subprocess.run(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(temp / 'hostkey')], check=True)
        with serve('sftp', store, '--user', USER, '--pass', PASSWORD, '--key', str(temp / 'hostkey')) as sftp, serve('webdav', store, '--user', USER, '--pass', PASSWORD) as dav, f.server(wrapper, root, web, port) as anon:
            admin, user = f.Client(anon.base), f.Client(anon.base)
            admin.login('loc-admin')
            user.login('loc-user')
            files = lambda: sorted(x.name for x in (root / '.shnas-rclone/connections').glob('*')) if (root / '.shnas-rclone/connections').exists() else []
            code_of = lambda body: (body or {}).get('error', {}).get('code') or (body or {}).get('code')
            webdav = {'v': 1, 'kind': 'webdav', 'label': '거실 NAS', 'url': f'http://127.0.0.1:{dav}/', 'user': USER, 'password': PASSWORD}
            check('ordinary user is refused', user.request('POST', API, webdav)[0] == 403)
            csrf, admin.csrf = admin.csrf, ''
            check('csrf is required', admin.request('POST', API, webdav)[0] == 403)
            admin.csrf = csrf

            status, body = admin.request('POST', API, {**webdav, 'password': 'wrong'})
            check('wrong password is explained and leaves nothing behind', status == 400 and code_of(body) == 'backup-connection-credentials-rejected' and files() == [], (status, body, files()))
            status, made = admin.request('POST', API, webdav)
            check('webdav connects', status == 201 and made['label'] == '거실 NAS', (status, made))
            check('probe file is removed', not any(x.is_file() for x in store.rglob('*')), list(store.rglob('*')))
            private = [x for x in (root / '.shnas-rclone/connections').glob('*')]
            check('files are private', all(x.stat().st_mode & 0o777 == 0o600 for x in private) and private[0].parent.stat().st_mode & 0o777 == 0o700)

            status, key = admin.request('POST', API + '/scan', {'v': 1, 'host': '127.0.0.1', 'port': sftp})
            check('sftp fingerprint is shown', status == 200 and key['fingerprint'].startswith('SHA256:'), (status, key))
            ssh = {'v': 1, 'kind': 'sftp', 'label': 'server', 'host': '127.0.0.1', 'port': sftp, 'user': USER, 'password': PASSWORD, 'folder': 'deep/folder'}
            status, body = admin.request('POST', API, {**ssh, 'fingerprint': 'SHA256:' + 'A' * 43})
            check('another server is refused', code_of(body) == 'backup-connection-host-key-changed', body)
            status, ssh_made = admin.request('POST', API, {**ssh, 'fingerprint': key['fingerprint']})
            check('sftp connects', status == 201, ssh_made)

            has_s3 = 's3' in subprocess.run(['rclone', 'serve', '--help'], capture_output=True, text=True).stdout.split()
            with serve('s3', store, '--auth-key', f'{S3_KEY},{S3_SECRET}') if has_s3 else contextlib.nullcontext() as s3:
              if has_s3:
                bucket = {'v': 1, 'kind': 's3', 'provider': 'Minio', 'endpoint': f'http://127.0.0.1:{s3}', 'bucket': 'mybucket', 'access_key_id': S3_KEY, 'secret_access_key': S3_SECRET, 'label': 's3'}
                status, body = admin.request('POST', API, {**bucket, 'secret_access_key': 'wrongwrongwrong'})
                check('wrong s3 key is refused', status == 400 and code_of(body) in ('backup-connection-credentials-rejected', 'backup-connection-write-denied'), body)
                status, body = admin.request('POST', API, bucket)
                check('s3 connects', status == 201, body)

            status, shown = admin.request('GET', '/api/v2/admin/backup-targets')
            managed = [t for t in shown['targets'] if t.get('managed')]
            check('all locations are listed', len(managed) == 2 + has_s3, managed)
            text = json.dumps(shown, ensure_ascii=False)
            check('secrets never return', not any(s in text for s in (PASSWORD, json.dumps(PASSWORD)[1:-1], S3_SECRET)), text)

            status, body = admin.request('POST', '/api/v2/admin/backup-targets/probe', {'v': 1, 'target': made['target']})
            check('schedule wizard can probe it', status == 200, body)
            status, plan = admin.request('POST', '/api/v2/admin/backups', {'v': 1, 'scope': 'shared', 'target': made['target'], 'interval_seconds': 86400, 'keep_count': 3})
            check('a schedule can use it', status == 201, plan)
            check('a used location cannot be deleted', code_of(admin.request('DELETE', f"{API}/{made['name']}")[1]) == 'backup-connection-in-use')
            before = files()
            status, body = admin.request('POST', API, {**webdav, 'name': made['name'], 'password': 'wrong'})
            check('a failed reconnect keeps the working sign-in', status == 400 and files() == before and admin.request('POST', '/api/v2/admin/backup-targets/probe', {'v': 1, 'target': made['target']})[0] == 200, body)
            check('reconnect works', admin.request('POST', API, {**webdav, 'name': made['name']})[0] == 201)
            check('reconnect cannot move existing backups', code_of(admin.request('POST', API, {**webdav, 'name': made['name'], 'folder': 'elsewhere'})[1]) == 'backup-connection-location-changed')
            check('a schedule can use sftp before any vault exists', admin.request('POST', '/api/v2/admin/backups', {'v': 1, 'scope': 'vaults', 'target': ssh_made['target'], 'interval_seconds': 86400, 'keep_count': 3})[0] == 201)
            check('the database itself can be protected', admin.request('POST', '/api/v2/admin/backups', {'v': 1, 'scope': 'system', 'target': ssh_made['target'], 'interval_seconds': 86400, 'keep_count': 3})[0] == 201)
            _, spare = admin.request('POST', API, {**webdav, 'label': 'spare'})
            check('an unused location can be deleted', admin.request('DELETE', f"{API}/{spare['name']}")[0] == 200 and not any(x.startswith(spare['name']) for x in files()), files())
            (root / 'shared/photo.txt').write_text('keep this photo ' * 1000)
            for row in admin.request('GET', '/api/v2/admin/backups')[1]['schedules']:
                check(f"backup of {row['scope']} is queued", admin.request('POST', '/api/v2/admin/backups/run', {'v': 1, 'id': row['id']})[0] in (200, 202))
            shared_temp = Path(tempfile.gettempdir()).stat().st_mode
            keys = backup_keys()
            with worker(wrapper, root, web, keys):
                rows = wait(lambda: [r for r in admin.request('GET', '/api/v2/admin/backups')[1]['schedules'] if r.get('last_state') in ('succeeded', 'failed')], 3)
                check('the worker really backs up to both servers', all(r['last_state'] == 'succeeded' for r in rows), rows)
                check('stored data is encrypted', not any(b'keep this photo' in x.read_bytes() for x in store.rglob('*') if x.is_file()) and any(x.is_file() for x in store.rglob('repositories/**/*')))
                shared = next(r for r in rows if r['scope'] == 'shared')
                run = next(r for r in shared['runs'] if r['state'] == 'succeeded')
                status, drill = admin.request('POST', '/api/v2/admin/backups/drill', {'v': 1, 'target': shared['target'], 'snapshot_id': run['snapshot_id']})
                check('a restore drill can start', status == 202, drill)
                drills = wait(lambda: [d for d in admin.request('GET', '/api/v2/admin/backups')[1]['drills'] if d['state'] in ('succeeded', 'failed')], 1)
                check('the backup restores from the other server', drills[0]['state'] == 'succeeded', drills)
            staging = root / '.backup-batches'
            check('staging was on the data disk and is left empty', staging.stat().st_mode & 0o777 == 0o700 and not any(staging.iterdir()), list(staging.iterdir()))
            for name in ('gdrive', 'c-0000000000', '..%2F..%2Frclone'):
                check(f'unknown name {name}', admin.request('DELETE', f'{API}/{name}')[0] in (404, 400))
            status, body = admin.request('POST', '/api/v2/admin/backup-targets/probe', {'v': 1, 'target': 'file:///backup-disks/usb/shNAS-Backups'})
            check('an unplugged disk is refused', code_of(body) == 'backup-disk-not-connected', body)
            status, start = admin.request('POST', API + '/google/start', {'v': 1, 'client_id': '1-a.apps.googleusercontent.com', 'client_secret': 'GOCSPX-x'})
            check('google sign-in is limited to files shNAS creates', status == 200 and 'drive.file' in start['url'] and 'GOCSPX' not in start['url'], start)
            check('google sign-in needs the matching state', code_of(admin.request('POST', API + '/google/finish', {'v': 1, 'address': 'http://127.0.0.1:53682/?state=other&code=x'})[1]) == 'backup-connection-sign-in-expired')
            settings, secret, kit = temp / 'env', temp / 'kit-password', temp / 'nas.kit'
            settings.write_text(''.join(f'{name}={value}\n' for name, value in {**keys, 'NAS_TOTP_KEYRING': "'{}'", 'NAS_DATA_ROOT': root}.items()))
            secret.write_text('correct horse battery\n')
            recovery_kit.save(kit, settings, secret)
            by_hand = recovery_kit.unlock(kit.read_text(), 'correct horse battery')
            (root / '.shnas-recovery-kit.json').unlink()
            ask = lambda who, **more: who.request('POST', '/api/v2/admin/recovery-kit', {'v': 1, 'password': 'correct horse battery', **more})
            proof = lambda: admin.request('POST', '/api/v2/security/reauth', {'v': 1, 'purpose': 'recovery-kit', 'current_password': f.PASSWORD})[1].get('step_up_token')
            check('a kit from the web page needs an administrator', ask(user)[0] == 403)
            check('and a fresh proof of who is asking', code_of(ask(admin)[1]) == 'step-up-required')
            check('a short password is refused first', code_of(ask(admin, password='short')[1]) == 'recovery-kit-password-short')
            with worker(wrapper, root, web, keys):
                status, made_kit = ask(admin, step_up_token=proof())
            check('the web page makes a kit', status == 200 and made_kit['locations'] == 1, (status, made_kit))
            check('the kit shows no secret', not any(value in made_kit['kit'] for value in (*keys.values(), PASSWORD) if len(value) > 8))
            by_web = recovery_kit.unlock(made_kit['kit'], 'correct horse battery')
            check('it opens like one made on the server and holds the same', all(by_web[part] == by_hand[part] for part in ('rclone', 'connections', 'locations'))
                  and all(recovery_kit.plain(by_web['settings'][name]) == value for name, value in keys.items()), sorted(by_web['settings']))
            check('the question to the backup service left nothing behind', list((root / '.recovery-kit').iterdir()) == [])
            kit.write_text(made_kit['kit'])
            reminders = [x['code'] for x in admin.request('GET', '/api/v2/admin/security-advisor')[1]['findings'] if x['code'].startswith('recovery-kit')]
            check('the admin screen is satisfied with the kit', reminders == [], reminders)
            lost = temp / 'lost'
            root.rename(lost)
            held = recovery_kit.unlock(kit.read_text(), 'correct horse battery')
            setup.prepare(root, held['rclone'], held['connections'])
            back = subprocess.run([str(wrapper), 'recover', 'restore', ssh_made['target']], env=environment(root, web, {k: held['settings'][k] for k in keys}), capture_output=True, text=True)
            check('with nothing but the kit, the accounts come back from the other server', back.returncode == 0, (back.stdout + back.stderr)[-1500:])
            with sqlite3.connect(root / '.shnas.db') as db:
                names = {row[0] for row in db.execute('SELECT username FROM users')}
            check('the old users are there', {'loc-admin', 'loc-user'} <= names, names)
            shutil.rmtree(root)
            lost.rename(root)
            check('the shared temp folder keeps its permissions', Path(tempfile.gettempdir()).stat().st_mode == shared_temp)
        with sqlite3.connect(root / '.shnas.db') as db:
            audit = json.dumps(db.execute("SELECT action,path,detail FROM audit_log WHERE action LIKE 'backup.connection.%'").fetchall(), ensure_ascii=False)
        check('changes are audited without secrets', 'backup.connection.created' in audit and 'backup.connection.deleted' in audit and PASSWORD not in audit and S3_SECRET not in audit, audit)
    print(json.dumps({'passed': True, 'count': len(done), 's3': has_s3}))


def wait(read, count, seconds=75):
    end = time.time() + seconds
    while time.time() < end:
        rows = read()
        if len(rows) >= count:
            return rows
        time.sleep(.5)
    raise AssertionError(f'timed out waiting for {count} result(s): {read()}')


def backup_keys():
    key = lambda: base64.b64encode(os.urandom(32)).decode()
    return {'NAS_SECRET': f.SECRET, 'NAS_BACKUP_KEK': key(), 'NAS_BACKUP_KEYRING': base64.b64encode(json.dumps({'1': key()}).encode()).decode(), 'NAS_BACKUP_KEY_VERSION': '1'}


def environment(root, web, keys):
    # The unusable Docker address keeps this test away from any real containers on the machine.
    # As shipped, staging sits inside the data root, beside the state a full backup reads.
    return {k: v for k, v in os.environ.items() if not k.startswith(('NAS_', 'COMPOSE_'))} | keys | {
        'NAS_ROOT': str(root), 'NAS_DB': str(root / '.shnas.db'), 'NAS_STATIC': str(web), 'NAS_WORKER_POLL': '1', 'COMPOSE_PROJECT_NAME': 'shnas-locations-test',
        'DOCKER_HOST': 'unix:///nonexistent/docker.sock', 'NAS_BACKUP_BATCH_DIR': str(root / '.backup-batches')}


@contextlib.contextmanager
def worker(binary, root, web, keys):
    env = environment(root, web, keys)
    with tempfile.TemporaryFile() as log:
        process = subprocess.Popen([str(binary), 'maintenance'], env=env, stdout=log, stderr=log)
        try:
            yield
        except AssertionError:
            log.seek(0)
            print(log.read()[-3000:].decode(errors='replace'))
            raise
        finally:
            process.terminate()
            process.wait(timeout=10)


def seed_users(db, root):
    for user, role in (('loc-admin', 'admin'), ('loc-user', 'user')):
        db.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,?,?,1073741824,'active',?,0,0)", (user, user, role, f.verifier(), int(time.time())))
        (root / 'homes' / user).mkdir(parents=True, exist_ok=True)


if __name__ == '__main__':
    main()
