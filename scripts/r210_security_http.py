#!/usr/bin/env python3
"""Exercise step-up, passkey admission and reserved paths on a local fixture.

Never connect this test to an existing appliance. The server, credentials and
database are created below and removed when the process exits.
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import hmac
import io
import json
import re
from pathlib import Path
import shutil
import socket
import sqlite3
import struct
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile
import zlib

from r205_foundation_http import Client as FoundationClient, PASSWORD, server, verifier


class Checks(list):
    def append(self, name):
        super().append(name)
        print('PASS ' + name, file=sys.stderr, flush=True)


class Client(FoundationClient):
    """Allow debug-build recovery-code hashing without changing HTTP assertions."""
    def request_bytes(self, method, path, payload=None, data=None, headers=None):
        request_headers = dict(headers or {})
        if payload is not None:
            data = json.dumps(payload).encode()
            request_headers['Content-Type'] = 'application/json'
        if self.csrf:
            request_headers['X-CSRF-Token'] = self.csrf
        request = urllib.request.Request(self.base + path, data=data, method=method, headers=request_headers)
        try:
            response = self.opener.open(request, timeout=120)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            raw = response.read(2 * 1024**2 + 1)
            assert len(raw) <= 2 * 1024**2, 'fixture-response-too-large'
            return response.status, raw

    def request(self, method, path, payload=None, data=None, headers=None):
        status, raw = self.request_bytes(method, path, payload, data, headers)
        try:
            body = json.loads(raw)
        except ValueError:
            body = None
        return status, body


RESERVED_DIRECTORIES = ('.trash', '.versions', '.uploads', '.thumbs',
                        '.previews', '.shnas-sync-state', '.zfs')
PUBLIC_TEXT = b'ordinary user dot files remain accessible\n'


def png_pixel() -> bytes:
    """A valid 1x1 RGB PNG, including CRCs; no renderer result is simulated."""
    def chunk(kind, payload):
        return struct.pack('!I', len(payload)) + kind + payload + struct.pack('!I', zlib.crc32(kind + payload))
    return (b'\x89PNG\r\n\x1a\n'
            + chunk(b'IHDR', struct.pack('!IIBBBBB', 1, 1, 8, 2, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(b'\x00\x11\x22\x33'))
            + chunk(b'IEND', b''))


def prepare_reserved_paths(home: Path) -> None:
    """Only synthetic private state; never seed an actual appliance directory."""
    for name in RESERVED_DIRECTORIES:
        directory = home / name
        directory.mkdir(exist_ok=True)
        payload = ('reserved-fixture-' + name).encode()
        (directory / 'private.txt').write_bytes(payload)
        (directory / 'private.png').write_bytes(png_pixel())
        with zipfile.ZipFile(directory / 'private.zip', 'w') as archive:
            archive.writestr('private-member.txt', payload)
    (home / '.notes.txt').write_bytes(PUBLIC_TEXT)
    project = home / 'project' / '.uploads'
    project.mkdir(parents=True)
    (project / 'note.txt').write_bytes(PUBLIC_TEXT)
    (home / '.photo.png').write_bytes(png_pixel())
    (project / 'photo.png').write_bytes(png_pixel())
    for path in (home / '.notes.zip', project / 'notes.zip'):
        with zipfile.ZipFile(path, 'w') as archive:
            archive.writestr('ordinary-member.txt', PUBLIC_TEXT)
    (home / 'alias-to-internal').symlink_to('.uploads', target_is_directory=True)


def reserved_paths(client: Client, home: Path, checks: Checks) -> None:
    def query(path, **more):
        return '?' + urllib.parse.urlencode({'scope': 'home', 'path': path, **more})

    # A directly named management directory and an innocent-looking alias must
    # both reach the same user-path authorizer.
    prefixes = (*RESERVED_DIRECTORIES, 'alias-to-internal')
    for prefix in prefixes:
        archive_path = prefix + '/private.zip'
        expect(client.request('GET', '/api/v2/files/download' + query(archive_path)), 404, 'not-found')
        expect(client.request('GET', '/api/v2/files/archive-list' + query(archive_path)), 400, 'reserved-path')
        expect(client.request('GET', '/api/v2/files/archive-member' + query(archive_path, member='private-member.txt')), 400, 'reserved-path')
        expect(client.request('POST', '/api/v2/files/archive', {'v': 1, 'scope': 'home', 'paths': [archive_path]}), 400, 'reserved-path')
    # An address is decoded once. What still looks encoded is a name, and nothing has that name.
    path = '%2Euploads/private.zip'
    for response in (client.request('GET', '/api/v2/files/download' + query(path)),
                     client.request('GET', '/api/v2/files/archive-list' + query(path)),
                     client.request('GET', '/api/v2/files/archive-member' + query(path, member='private-member.txt'))):
        expect(response, 404, 'not-found')
    expect(client.request('POST', '/api/v2/files/archive', {'v': 1, 'scope': 'home', 'paths': [path]}), 400, 'archive-entry-missing')
    checks.append('reserved-root-paths-encoded-paths-and-aliases-cannot-leak-through-download-or-archives')

    for prefix in RESERVED_DIRECTORIES:
        expect(client.request('POST', '/api/v2/files/extract', {'v': 1, 'scope': 'home', 'path': prefix + '/private.zip'}), 400, 'reserved-path')
        expect(client.request('POST', '/api/v2/files/text-session', {'v': 1, 'scope': 'home', 'path': prefix + '/private.txt'}), 400, 'reserved-path')
        assert not (home / prefix / 'private').exists(), 'reserved extraction wrote files'
        assert (home / prefix / 'private.txt').read_bytes() == ('reserved-fixture-' + prefix).encode()
    checks.append('reserved-archive-extraction-and-editor-grants-are-denied-without-mutating-private-state')

    for prefix in prefixes:
        request = {'v': 1, 'scope': 'home', 'path': prefix + '/private.png'}
        expect(client.request('POST', '/api/v2/media/index', request), 400, 'reserved-path')
        expect(client.request('POST', '/api/v2/media/derivatives', {**request, 'preset': 'thumbnail'}), 400, 'reserved-path')
    checks.append('reserved-media-paths-cannot-be-indexed-or-queued-for-derivatives')

    for path in ('.photo.png', 'project/.uploads/photo.png'):
        request = {'v': 1, 'scope': 'home', 'path': path}
        indexed = expect(client.request('POST', '/api/v2/media/index', request), 201)
        assert indexed['indexed'] is True and indexed['kind'] == 'photo', indexed
        status, raw = client.request_bytes('GET', '/api/v2/media/assets/' + indexed['id'], headers={'Range': 'bytes=0-'})
        assert status == 206 and raw == png_pixel(), (status, raw)
        queued = expect(client.request('POST', '/api/v2/media/derivatives', {**request, 'preset': 'thumbnail'}), 202)
        assert queued['state'] == 'queued' and queued['derivative_id'], queued
    checks.append('ordinary-dot-and-nested-uploads-images-support-real-index-read-and-queue-admission')

    for path in ('.notes.zip', 'project/.uploads/notes.zip'):
        body = expect(client.request('GET', '/api/v2/files/archive-list' + query(path)), 200)
        assert any(row['name'] == 'ordinary-member.txt' for row in body['entries']), body
        status, raw = client.request_bytes('POST', '/api/v2/files/archive', {'v': 1, 'scope': 'home', 'paths': [path]})
        assert status == 200, status
        with zipfile.ZipFile(io.BytesIO(raw)) as archive:
            assert archive.read(Path(path).name) == (home / path).read_bytes()
    for path in ('.notes.txt', 'project/.uploads/note.txt'):
        session = expect(client.request('POST', '/api/v2/files/text-session', {'v': 1, 'scope': 'home', 'path': path}), 200)
        status, raw = client.request_bytes('GET', session['content_url'], headers={'Range': 'bytes=0-'})
        assert status == 206 and raw == PUBLIC_TEXT, (status, raw)
    checks.append('ordinary-user-dot-files-and-nested-uploads-directories-remain-readable-and-editable')

    status, raw = client.request_bytes('POST', '/api/v2/files/archive', {'v': 1, 'scope': 'home', 'paths': ['']})
    assert status == 200, status
    with zipfile.ZipFile(io.BytesIO(raw)) as archive:
        names = archive.namelist()
        assert any(name.endswith('/.notes.txt') for name in names), names
        assert any(name.endswith('/project/.uploads/note.txt') for name in names), names
        for name in names:
            parts = Path(name).parts
            assert len(parts) < 2 or parts[1] not in RESERVED_DIRECTORIES, name
            if not name.endswith('/'):
                assert b'reserved-fixture-' not in archive.read(name), name
    checks.append('recursive-archive-selection-filters-management-state-and-preserves-user-dot-files')


def code(secret: str, counter: int | None = None) -> str:
    raw = base64.b32decode(secret + '=' * (-len(secret) % 8))
    counter = int(time.time()) // 30 if counter is None else counter
    digest = hmac.new(raw, counter.to_bytes(8, 'big'), hashlib.sha1).digest()
    offset = digest[-1] & 15
    number = int.from_bytes(digest[offset:offset + 4], 'big') & 0x7fff_ffff
    return f'{number % 1_000_000:06d}'


def expect(response, status: int, error: str | None = None):
    actual, body = response
    assert actual == status, (actual, status, body)
    if error:
        assert body['error']['code'] == error, body
    return body


def proof(client: Client, purpose: str, **kwargs) -> str:
    request = {'v': 1, 'purpose': purpose, 'current_password': PASSWORD, **kwargs}
    body = expect(client.request('POST', '/api/v2/security/reauth', request), 200)
    assert body['purpose'] == purpose
    assert body['expires'] > int(time.time())
    return body['step_up_token']


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--web', required=True, type=Path)
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    checks = Checks()
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        port = listener.getsockname()[1]
    env = {'NAS_TOTP_KEYRING': json.dumps({'1': base64.b64encode(bytes([19]) * 32).decode()}), 'NAS_TOTP_ACTIVE_KEY_VERSION': '1',
           'NAS_PUBLIC_ORIGIN': 'https://nas.example.com'}
    with tempfile.TemporaryDirectory(prefix='shnas-r210-security-') as temporary:
        binary = Path(temporary) / 'candidate-server'
        shutil.copyfile(args.binary.resolve(), binary)
        binary.chmod(0o500)
        artifact_hash = hashlib.sha256()
        with binary.open('rb') as source:
            for block in iter(lambda: source.read(1024 * 1024), b''):
                artifact_hash.update(block)
        artifact_sha256 = artifact_hash.hexdigest()
        root = Path(temporary) / 'data'
        root.mkdir()
        with server(binary, root, args.web.resolve(), port, extra_env=env):
            pass
        database = root / '.shnas.db'
        with sqlite3.connect(database) as conn:
            for name, role in [('step-user', 'user'), ('step-admin', 'admin'), ('proof-target', 'user')]:
                conn.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,must_change_password) VALUES(?,?,?,?,1048576,'active',?,0)",
                             (name, name, role, verifier(), int(time.time())))
                (root / 'homes' / name).mkdir(parents=True, exist_ok=True)
            prepare_reserved_paths(root / 'homes' / 'step-user')
            conn.execute("UPDATE feature_flags SET enabled=1 WHERE name IN ('webdav','media')")
            conn.execute("INSERT INTO sync_tokens(id,owner_id,secret_hash,name,session_epoch,created,expires) VALUES(?,'step-user',?,'fixture sync',0,?,?)",
                         ('fixture-sync-token-000001', bytes([42]) * 32, int(time.time()), int(time.time()) + 3600))
        with server(binary, root, args.web.resolve(), port, extra_env=env) as anonymous:
            first, second = Client(anonymous.base), Client(anonymous.base)
            first.login('step-user')
            second.login('step-user')
            admin = Client(anonymous.base)
            admin.login('step-admin')
            reserved_paths(first, root / 'homes' / 'step-user', checks)
            expect(first.request('POST', '/api/v2/security/totp/enroll', {}), 403, 'step-up-required')
            expect(first.request('POST', '/api/v2/me/dav-password', {}), 403, 'step-up-required')
            expect(admin.request('POST', '/api/v2/admin/users/proof-target/totp/reset', {}), 403, 'step-up-required')
            checks.append('recent-successful-login-does-not-authorize-sensitive-changes')

            def switches(webdav, pim):
                with sqlite3.connect(root / '.shnas.db') as conn:
                    conn.execute("UPDATE feature_flags SET enabled=CASE name WHEN 'webdav' THEN ? ELSE ? END WHERE name IN ('webdav','pim')", (webdav, pim))
            switches(0, 1)
            token = proof(first, 'dav-password')
            expect(first.request('POST', '/api/v2/me/dav-password', {'step_up_token': token}), 200)
            switches(0, 0)
            expect(first.request('POST', '/api/v2/me/dav-password', {}), 403, 'feature-disabled')
            expect(first.request('POST', '/api/v2/me/dav-password', {'revoke': True}), 200)
            assert not expect(first.request('GET', '/api/v2/me/dav-password'), 200)['issued'], 'revoked while off'
            switches(1, 1)
            checks.append('calendar-password-needs-no-webdav-and-can-always-be-removed')
            drive = '/api/v2/me/network-drive'
            token = proof(first, 'network-drive-password')
            expect(first.request('POST', drive, {'step_up_token': token}), 403, 'feature-disabled')
            expect(first.request('POST', '/api/v2/admin/features', {'name': 'network_drive', 'enabled': True}), 403)
            with sqlite3.connect(root / '.shnas.db') as conn:
                conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='network_drive'")
            expect(first.request('POST', drive, {}), 403, 'step-up-required')
            made = expect(first.request('POST', drive, {'step_up_token': token}), 200)
            assert re.fullmatch(r'[a-z2-9]{5}(-[a-z2-9]{5}){3}', made['password']), 'network drive password'
            expect(first.request('POST', drive, {'step_up_token': token}), 403, 'step-up-required')
            shown = expect(first.request('GET', drive), 200)
            assert shown['issued'] and made['password'] not in json.dumps(shown) and {'name': 'step-user', 'write': True} in shown['folders'], shown
            checks.append('network-drive-password-needs-the-switch-and-a-fresh-check-and-is-shown-once')
            sftp = '/api/v2/me/sftp'
            token = proof(first, 'sftp-login')
            expect(first.request('POST', sftp, {'step_up_token': token, 'keep_deleted': True}), 403, 'feature-disabled')
            with sqlite3.connect(root / '.shnas.db') as conn:
                conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='sftp'")
            expect(first.request('POST', sftp, {'keep_deleted': True}), 403, 'step-up-required')
            expect(first.request('POST', sftp, {'step_up_token': proof(first, 'dav-password'), 'keep_deleted': True}), 403, 'step-up-required')
            made = expect(first.request('POST', sftp, {'step_up_token': token, 'keep_deleted': False}), 200)
            assert re.fullmatch(r'[a-z2-9]{5}(-[a-z2-9]{5}){3}', made['password']), 'sftp password'
            expect(first.request('POST', sftp, {'step_up_token': token, 'keep_deleted': False}), 403, 'step-up-required')
            shown = expect(first.request('GET', sftp), 200)
            assert shown['issued'] and shown['keep_deleted'] is False and made['password'] not in json.dumps(shown), shown
            expect(first.request('POST', sftp, {'revoke': True}), 200)
            assert not expect(first.request('GET', sftp), 200)['issued'], 'revoked'
            checks.append('sftp-password-needs-the-switch-and-a-fresh-check-and-is-shown-once')
            key = 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGzxE8DlhXKnwKhXucpOLL9Rd8Cib3Svtar5PlpCedap'
            expect(first.request('POST', sftp, {'key': key}), 403, 'step-up-required')
            token = proof(first, 'sftp-login')
            expect(first.request('POST', sftp, {'step_up_token': token, 'key': f'command="sh" {key}'}), 400, 'ssh-key-invalid')
            expect(first.request('POST', sftp, {'step_up_token': token, 'key': '-----BEGIN OPENSSH PRIVATE KEY-----'}), 400, 'ssh-key-private')
            made = expect(first.request('POST', sftp, {'step_up_token': token, 'key': key, 'name': 'desk'}), 200)
            assert 'password' not in made, made
            expect(first.request('POST', sftp, {'step_up_token': token, 'key': key}), 403, 'step-up-required')
            shown = expect(first.request('GET', sftp), 200)
            assert shown['issued'] and shown['password'] is False and [(one['name'], one['sha256']) for one in shown['keys']] == [('desk', made['sha256'])], shown
            expect(first.request('POST', sftp, {'remove_key': made['sha256']}), 200)
            shown = expect(first.request('GET', sftp), 200)
            assert not shown['issued'] and not shown['keys'], shown
            checks.append('sftp-keys-need-a-fresh-check-and-nothing-but-a-key-is-taken')
            token = proof(first, 'totp-enroll')
            expect(second.request('POST', '/api/v2/security/totp/enroll', {'step_up_token': token}), 403, 'step-up-required')
            expect(first.request('POST', '/api/v2/me/dav-password', {'step_up_token': token}), 403, 'step-up-required')
            enrollment = expect(first.request('POST', '/api/v2/security/totp/enroll', {'step_up_token': token}), 200)
            expect(first.request('POST', '/api/v2/security/totp/enroll', {'step_up_token': token}), 403, 'step-up-required')
            checks.append('step-up-is-session-purpose-and-single-use-bound')

            expect(second.request('GET', '/api/v2/security/totp/pending'), 409, 'totp-enrollment-missing')
            expect(second.request('POST', '/api/v2/security/totp/cancel', {'enrollment_id': enrollment['enrollment_id']}), 409, 'totp-enrollment-missing')
            expect(second.request('POST', '/api/v2/security/totp/confirm', {'enrollment_id': enrollment['enrollment_id'], 'code': code(enrollment['secret'])}), 409, 'totp-enrollment-missing')
            current = expect(first.request('GET', '/api/v2/security/totp/pending'), 200)
            assert current['secret'] == enrollment['secret'] and current['enrollment_id'] == enrollment['enrollment_id']
            checks.append('pending-secret-confirm-and-cancel-are-bound-to-starting-session')

            newer = expect(first.request('POST', '/api/v2/security/totp/enroll', {'step_up_token': proof(first, 'totp-enroll')}), 200)
            expect(first.request('POST', '/api/v2/security/totp/confirm', {'enrollment_id': enrollment['enrollment_id'], 'code': code(enrollment['secret'])}), 409, 'totp-enrollment-conflict')
            enabled = expect(first.request('POST', '/api/v2/security/totp/confirm', {'enrollment_id': newer['enrollment_id'], 'code': code(newer['secret'])}), 200)
            assert enabled['enabled'] is True and len(enabled['recovery_codes']) == 10
            checks.append('superseded-enrollment-cannot-overwrite-current-generation')
            expect(first.request('GET', '/api/v2/sessions'), 200)
            expect(first.request('GET', '/api/v2/me'), 200)
            expect(second.request('GET', '/api/v2/me'), 401, 'authentication-required')
            with sqlite3.connect(database) as conn:
                assert conn.execute("SELECT count(*) FROM dav_passwords WHERE owner_id='step-user' AND revoked=0").fetchone()[0] == 0
                assert conn.execute("SELECT count(*) FROM smb_passwords WHERE owner_id='step-user'").fetchone()[0] == 0
                assert conn.execute("SELECT count(*) FROM sync_tokens WHERE owner_id='step-user' AND revoked=0").fetchone()[0] == 0
                assert conn.execute("SELECT count(*) FROM devices d JOIN users u ON u.id=d.user_id WHERE u.id='step-user' AND d.trusted_epoch=u.session_epoch").fetchone()[0] == 0
                old_blob = conn.execute("SELECT totp_secret FROM security_credentials WHERE user_id='step-user'").fetchone()[0]
                old_recovery = conn.execute("SELECT code_hash FROM recovery_codes WHERE user_id='step-user'").fetchall()
            checks.append('factor-change-revokes-other-sessions-app-keys-and-device-trust-but-preserves-current-session')

            expect(first.request('POST', '/api/v2/security/reauth', {'v': 1, 'purpose': 'totp-enroll', 'current_password': PASSWORD}), 403, 'step-up-existing-factor-required')
            expect(first.request('POST', '/api/v2/security/reauth', {'v': 1, 'purpose': 'totp-enroll', 'current_password': PASSWORD, 'recovery_code': enabled['recovery_codes'][0]}), 403, 'step-up-existing-factor-required')
            checks.append('password-or-recovery-code-alone-cannot-replace-an-existing-factor')

            # A fresh next-window code is accepted by the production verifier's
            # +/- one window policy; never reset a verifier counter in the DB.
            fresh_counter = int(time.time()) // 30 + 1
            token = proof(first, 'totp-enroll', method='totp', code=code(newer['secret'], fresh_counter))
            replacement = expect(first.request('POST', '/api/v2/security/totp/enroll', {'step_up_token': token}), 200)
            with sqlite3.connect(database) as conn:
                assert conn.execute("SELECT totp_secret FROM security_credentials WHERE user_id='step-user'").fetchone()[0] == old_blob
            expect(first.request('POST', '/api/v2/security/reauth', {'v': 1, 'purpose': 'totp-disable', 'method': 'totp', 'code': code(newer['secret'], fresh_counter)}), 403, 'step-up-existing-factor-required')
            done = expect(first.request('POST', '/api/v2/security/totp/confirm', {'enrollment_id': replacement['enrollment_id'], 'code': code(replacement['secret'])}), 200)
            assert done['enabled'] is True
            with sqlite3.connect(database) as conn:
                assert conn.execute("SELECT totp_secret FROM security_credentials WHERE user_id='step-user'").fetchone()[0] != old_blob
                assert not set(old_recovery) & set(conn.execute("SELECT code_hash FROM recovery_codes WHERE user_id='step-user'").fetchall())
            checks.append('old-totp-remains-active-until-atomic-confirmation-and-old-recovery-codes-are-replaced')

            # The same device cookie cannot skip MFA after factor replacement.
            expect(first.request('POST', '/api/v2/login', {'username': 'step-user', 'password': PASSWORD}), 401, 'two-factor-required')
            checks.append('previously-trusted-device-cookie-cannot-bypass-new-mfa')

            token = proof(admin, 'admin-totp-reset', target='proof-target')
            with sqlite3.connect(database) as conn:
                for owner in ('proof-target', 'step-user'):
                    conn.execute("INSERT INTO passkeys(id,user_id,credential_id,credential_json,label,created,last_used,revoked) VALUES(?,?,?,'{}','lost',1,0,0)", ('key-' + owner, owner, 'credential-' + owner))
            conn.close()
            expect(admin.request('POST', '/api/v2/admin/users/step-user/totp/reset', {'step_up_token': token}), 403, 'step-up-required')
            expect(admin.request('POST', '/api/v2/admin/users/proof-target/totp/reset', {'step_up_token': token}), 200)
            checks.append('administrator-proof-is-bound-to-target-user')
            with sqlite3.connect(database) as conn:
                assert dict(conn.execute('SELECT user_id,revoked FROM passkeys')) == {'proof-target': 1, 'step-user': 0}
                conn.execute("DELETE FROM passkeys WHERE user_id='step-user'")
            conn.close()
            checks.append('administrator-reset-removes-the-passkeys-of-that-user-only')

            for _ in range(20):
                result = expect(anonymous.request('POST', '/api/v2/passkeys/auth/start', {'v': 1, 'username': 'missing-passkey-user'}), 200)
                assert len(result['options']['allowCredentials']) == 32
                assert result['options']['userVerification'] == 'required'
            expect(anonymous.request('POST', '/api/v2/passkeys/auth/start', {'v': 1, 'username': 'missing-passkey-user'}), 429, 'passkey-login-throttled')
            expect(anonymous.request('POST', '/api/v2/passkeys/auth/start', {'v': 1, 'username': 'another-user'}), 200)
            checks.append('successful-passkey-starts-are-bounded-without-locking-out-unrelated-users')

    result = {'passed': True, 'count': len(checks), 'checks': checks, 'scope': 'disposable-fixture-only', 'server_sha256': artifact_sha256}
    text = json.dumps(result, ensure_ascii=False, indent=2)
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(text + '\n')
    print(text)


if __name__ == '__main__':
    main()
