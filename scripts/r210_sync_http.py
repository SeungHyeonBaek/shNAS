#!/usr/bin/env python3
"""Run the real candidate server and official CLI on disposable loopback data.

This script cannot target an existing server. It seeds its own users, performs
catalog observations with the candidate's production worker, and uses real HTTP
for credentials, feeds, transfers and revocation. A loopback forwarding proxy
drops one successful completion response after another writer publishes L2.
Credentials and HTTP bodies are never included in the evidence file.
"""
from __future__ import annotations

import argparse
import base64
import contextlib
import hashlib
import http.client
import http.cookiejar
import http.server
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

from r205_foundation_http import PASSWORD, verifier


class Checks(list):
    def append(self, name):
        super().append(name)
        print('PASS ' + name, file=sys.stderr, flush=True)


def digest(path: Path) -> str:
    result = hashlib.sha256()
    with path.open('rb') as source:
        for block in iter(lambda: source.read(1024 * 1024), b''):
            result.update(block)
    return result.hexdigest()


def require(value: bool, message: str) -> None:
    if not value:
        raise AssertionError(message)


def safe_error(error: object) -> str:
    text = str(error)
    text = re.sub(r'st[12]\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+', '[credential]', text)
    return text.replace(PASSWORD, '[password]')[-1800:]


def free_port() -> int:
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        return listener.getsockname()[1]


class Session:
    def __init__(self, base: str, token: str = ''):
        self.base, self.token, self.csrf = base, token, ''
        self.opener = urllib.request.build_opener(
            urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))

    def request(self, method: str, path: str, value=None, data=None, headers=None):
        headers = dict(headers or {})
        if value is not None:
            data = json.dumps(value, separators=(',', ':')).encode()
            headers['Content-Type'] = 'application/json'
        if self.token:
            headers['Authorization'] = 'Bearer ' + self.token
        elif self.csrf:
            headers['X-CSRF-Token'] = self.csrf
        request = urllib.request.Request(self.base + path, data=data, method=method, headers=headers)
        try:
            response = self.opener.open(request, timeout=120)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            raw = response.read(8 * 1024 * 1024 + 1)
            require(len(raw) <= 8 * 1024 * 1024, 'HTTP response exceeded fixture limit')
            try:
                document = json.loads(raw)
            except ValueError:
                document = None
            return response.status, document, raw, dict(response.headers.items())

    def expect(self, method: str, path: str, *, status=(200,), error=None, **kwargs):
        response = self.request(method, path, **kwargs)
        code = (response[1] or {}).get('error', {}).get('code', '') if isinstance(response[1], dict) else ''
        require(response[0] in status, f'{method} {path.split("?")[0]} returned {response[0]}, expected {status}; code={code}')
        if error is not None:
            require(code == error, f'unexpected API error: {code}; expected {error}')
        return response

    def login(self, user: str):
        _, value, _, _ = self.expect('POST', '/api/v2/login', value={'username': user, 'password': PASSWORD})
        self.csrf = value['csrf']


class ForwardProxy:
    """Forward actual HTTP; only the armed response-loss fault is synthetic."""
    def __init__(self, backend: str):
        self.backend = urllib.parse.urlsplit(backend)
        self.hook = None
        self.fault = None
        self.requests = []
        fixture = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = 'HTTP/1.1'

            def log_message(self, *_args):
                pass

            def handle_request(self):
                connection = None
                try:
                    length = int(self.headers.get('Content-Length', '0'))
                    require(0 <= length <= 8 * 1024 * 1024, 'proxy request exceeded fixture limit')
                    payload = self.rfile.read(length) if length else None
                    headers = {key: value for key, value in self.headers.items()
                               if key.lower() not in ('host', 'connection', 'proxy-connection', 'transfer-encoding')}
                    headers['Connection'] = 'close'
                    connection = http.client.HTTPConnection(fixture.backend.hostname, fixture.backend.port, timeout=120)
                    connection.request(self.command, self.path, payload, headers)
                    upstream = connection.getresponse()
                    body = upstream.read(8 * 1024 * 1024 + 1)
                    require(len(body) <= 8 * 1024 * 1024, 'proxy response exceeded fixture limit')
                    fixture.requests.append((self.command, urllib.parse.urlsplit(self.path).path, upstream.status))
                    if self.command == 'POST' and self.path == '/api/v2/sync/upload/complete' and fixture.hook:
                        hook, fixture.hook = fixture.hook, None
                        require(upstream.status in (200, 201), 'armed completion did not publish L1')
                        hook(json.loads(payload), json.loads(body))
                        self.close_connection = True
                        self.connection.shutdown(socket.SHUT_RDWR)
                        self.connection.close()
                        return
                    self.send_response(upstream.status)
                    for key, value in upstream.getheaders():
                        if key.lower() not in ('connection', 'transfer-encoding', 'server', 'date', 'content-length'):
                            self.send_header(key, value)
                    # HEAD describes the representation, despite an empty body.
                    length_header = upstream.getheader('Content-Length') if self.command == 'HEAD' else str(len(body))
                    if length_header is not None:
                        self.send_header('Content-Length', length_header)
                    self.send_header('Connection', 'close')
                    self.end_headers()
                    if self.command != 'HEAD':
                        self.wfile.write(body)
                    self.close_connection = True
                except Exception as error:
                    fixture.fault = safe_error(error)
                    self.close_connection = True
                finally:
                    if connection:
                        connection.close()

            do_GET = do_HEAD = do_POST = do_PUT = do_DELETE = handle_request

        self.server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.server.daemon_threads = True
        self.base = f'http://127.0.0.1:{self.server.server_address[1]}'
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_args):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=5)


class Fixture:
    def __init__(self, args, directory: Path):
        # Keep every worker and CLI invocation on the same artifact even if a
        # concurrent integration build replaces the caller's target path.
        self.binary, self.cli = directory / 'candidate-server', directory / 'official-cli'
        for source, target in ((args.binary, self.binary), (args.cli, self.cli)):
            shutil.copyfile(source.resolve(), target)
            target.chmod(0o500)
        self.web = args.web.resolve()
        self.directory = directory
        self.root = directory / 'data'
        self.root.mkdir(mode=0o700)
        self.database = self.root / '.shnas.db'
        self.port = free_port()
        self.base = f'http://127.0.0.1:{self.port}'
        self.environment = {key: value for key, value in os.environ.items()
                            if not key.startswith(('NAS_', 'COMPOSE_', 'SHNAS_'))}
        self.environment.update(
            NAS_ROOT=str(self.root), NAS_DB=str(self.database), NAS_STATIC=str(self.web),
            NAS_HOST='127.0.0.1', NAS_PORT=str(self.port), NAS_SECRET=secrets.token_urlsafe(48),
            NAS_BOOTSTRAP_TOKEN=secrets.token_urlsafe(32), NAS_TOTAL_QUOTA_BYTES='0',
        )
        self.cursors, self.objects = {}, {}
        self.cli_runs = 0

    @contextlib.contextmanager
    def server(self):
        with tempfile.TemporaryFile() as log:
            process = subprocess.Popen([str(self.binary), 'server'], env=self.environment,
                                       stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)
            try:
                probe = Session(self.base)
                for _ in range(300):
                    if process.poll() is not None:
                        log.seek(0)
                        raise RuntimeError('isolated server exited: ' + safe_error(log.read().decode(errors='replace')))
                    try:
                        if probe.request('GET', '/api/health')[0] == 200:
                            break
                    except (OSError, urllib.error.URLError):
                        pass
                    time.sleep(0.1)
                else:
                    raise RuntimeError('isolated server startup timeout')
                yield
            finally:
                if process.poll() is None:
                    os.killpg(process.pid, signal.SIGTERM)
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        os.killpg(process.pid, signal.SIGKILL)
                        process.wait(timeout=5)

    def seed(self):
        with self.server():
            pass
        password = verifier()
        with sqlite3.connect(self.database, timeout=30) as connection:
            for user, role in [('sync-alice', 'user'), ('sync-bob', 'user'), ('sync-owner', 'admin')]:
                connection.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");connection.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,must_change_password) VALUES(?,?,?,?,268435456,'active',?,0)",
                                   (user, user, role, password, int(time.time())))
                (self.root / 'homes' / user).mkdir(parents=True, exist_ok=True)
            connection.execute("INSERT INTO team_folders(id,name,storage,created,created_by,quota_bytes) VALUES('sync-team','Sync fixture','sync-team',?,'sync-owner',268435456)", (int(time.time()),))
            connection.execute("INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES('sync-team','user','sync-alice','write',?)", (int(time.time()),))
            connection.execute("UPDATE feature_flags SET enabled=1 WHERE name='resumable_upload'")
        for scope in ('home', 'shared', 'team:sync-team'):
            root = self.scope_root(scope)
            root.mkdir(parents=True, exist_ok=True)
            (root / 'seed.txt').write_bytes(b'SEED')
            (root / 'second.txt').write_bytes(b'NEXT')
        (self.scope_root('home') / 'loss.txt').write_bytes(b'L000')
        self.observe()

    def scope_root(self, scope: str) -> Path:
        return self.root / {'home': 'homes/sync-alice', 'shared': 'shared', 'team:sync-team': 'teams/sync-team'}[scope]

    def observe(self):
        result = subprocess.run([str(self.binary), 'catalog-worker-once'], env=self.environment,
                                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                timeout=150, text=True)
        require(result.returncode == 0, 'candidate catalog worker failed: ' + safe_error(result.stderr))

    def cli_once(self, proxy: ForwardProxy, scope: str, token: str, *, success=True, delete=True):
        local = self.directory / ('client-' + scope.replace(':', '-'))
        local.mkdir(mode=0o700, exist_ok=True)
        environment = {key: value for key, value in self.environment.items() if not key.startswith(('NAS_', 'SHNAS_'))}
        environment['SHNAS_E2E_TOKEN'] = token
        command = [str(self.cli), '--server', proxy.base, '--local', str(local), '--scope', scope,
                   '--token-env', 'SHNAS_E2E_TOKEN', '--once', '--insecure']
        if delete:
            command.append('--delete')
        result = subprocess.run(command, env=environment, stdin=subprocess.DEVNULL,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=150, text=True)
        self.cli_runs += 1
        (self.directory / f'cli-{self.cli_runs:03d}.json').write_text(json.dumps({
            'scope': scope, 'returncode': result.returncode,
            'stdout': safe_error(result.stdout), 'stderr': safe_error(result.stderr),
        }, ensure_ascii=False, indent=2) + '\n')
        if success:
            require(result.returncode == 0, 'official CLI failed: ' + safe_error(result.stderr))
        else:
            require(result.returncode != 0, 'official CLI unexpectedly succeeded through a denied/faulted request')
        return local, result

    def feed(self, session: Session, scope: str):
        cursor = self.cursors.get(scope, '')
        objects = dict(self.objects.get(scope, {}))
        for _ in range(40):
            query = urllib.parse.urlencode({'v': '2', 'scope': scope, 'cursor': cursor, 'limit': '200', 'path': ''})
            _, page, _, _ = session.expect('GET', '/api/v2/sync/changes?' + query)
            require(page['v'] == 2 and page['scope'] == scope, 'feed namespace/version mismatch')
            require(isinstance(page['checkpoint'], str) and re.fullmatch(r'0|[1-9][0-9]*', page['checkpoint']), 'noncanonical checkpoint')
            require(page['cursor'].startswith('sc2.'), 'cursor is not opaque v2')
            require(not page['pending_observation'], 'production observation worker did not settle')
            namespace = 'home:sync-alice' if scope == 'home' else scope
            tag = hashlib.sha256(namespace.encode()).hexdigest()[:32]
            for item in page['items']:
                require(item['file_id'].startswith('sf2.' + tag + '.'), 'file ID has wrong namespace')
                for key in ('seq', 'revision', 'size', 'mtime_ns', 'ctime_ns'):
                    require(isinstance(item[key], str) and re.fullmatch(r'-?(0|[1-9][0-9]*)', item[key]), 'non-string sync integer')
                for name, old in list(objects.items()):
                    if old['file_id'] == item['file_id']:
                        del objects[name]
                if item['kind'] != 'delete':
                    objects[item['path']] = item
            cursor = page['cursor']
            if not page['has_more']:
                self.cursors[scope], self.objects[scope] = cursor, objects
                return objects
        raise RuntimeError('bounded fixture feed did not finish')


def create_token(browser: Session, scope: str, version=2):
    body = {'v': version, 'name': 'Disposable HTTP fixture', 'ttl_days': 1}
    if version == 2:
        body['scope'] = scope
    _, result, _, _ = browser.expect('POST', '/api/v2/sync/tokens', status=(201,), value=body)
    require(result['token'].startswith(f'st{version}.'), 'issued token version mismatch')
    return result


def upload(session: Session, scope: str, name: str, content: bytes, expected=None, *, version=2):
    parent, _, leaf = name.rpartition('/')
    _, created, _, _ = session.expect('POST', '/api/v2/uploads/resumable', status=(201,), value={
        'v': 1, 'scope': scope, 'path': parent, 'name': leaf, 'total_bytes': len(content),
        'idempotency_key': 'e2e-' + secrets.token_hex(24),
    })
    if content:
        session.expect('PUT', '/api/v2/uploads/resumable/' + created['id'], data=content,
                       headers={'Content-Range': f'bytes 0-{len(content)-1}/{len(content)}'})
    body = {'v': version, 'id': created['id'], 'expected_file_id': expected['file_id'] if expected else None,
            'expected_revision': (expected['revision'] if expected else '0') if version == 2 else (expected['revision'] if expected else 0)}
    if version == 2:
        body['scope'] = scope
    _, completed, _, _ = session.expect('POST', '/api/v2/sync/upload/complete', status=(200, 201), value=body)
    return body, completed


def run_checks(fixture: Fixture, checks: list[str]):
    fixture.seed()
    with fixture.server(), ForwardProxy(fixture.base) as proxy:
        alice, bob, owner = Session(fixture.base), Session(fixture.base), Session(fixture.base)
        alice.login('sync-alice')
        bob.login('sync-bob')
        owner.login('sync-owner')
        records = {scope: create_token(alice, scope, 1 if scope == 'home' else 2)
                   for scope in ('home', 'shared', 'team:sync-team')}
        tokens = {scope: Session(fixture.base, record['token']) for scope, record in records.items()}
        newer_home = create_token(alice, 'home')

        capabilities = [session.expect('GET', '/api/v2/sync/capabilities')[1]
                        for session in [tokens['home'], Session(fixture.base, newer_home['token']), alice, bob]]
        # The public envelope has a fresh request_id for each HTTP response.
        # Every capability and binding value must still match across credentials.
        require(all(isinstance(value.get('request_id'), str) and value['request_id'] for value in capabilities), 'capabilities response is missing its request identity')
        contracts = [{key: value for key, value in item.items() if key != 'request_id'} for item in capabilities]
        require(contracts[0] == contracts[1] == contracts[2], 'same account binding changed across credential versions')
        require(capabilities[0]['principal_id'] != capabilities[3]['principal_id'], 'different accounts share a binding')
        require(re.fullmatch(r'[0-9a-f]{64}', capabilities[0]['principal_id']) is not None, 'principal binding format')
        require(capabilities[0]['home_namespace_tag'] == hashlib.sha256(b'home:sync-alice').hexdigest()[:32], 'home binding is incorrect')
        checks.append('real-capabilities-bind-account-across-st1-st2-session-and-separate-other-users')

        for scope, session in tokens.items():
            require('seed.txt' in fixture.feed(session, scope), 'seed missing from projected feed')
        checks.append('production-catalog-worker-projects-home-shared-team-with-scoped-ids-and-string-integers')

        for session, scope in [(tokens['home'], 'shared'), (tokens['shared'], 'home'), (tokens['team:sync-team'], 'shared')]:
            session.expect('GET', '/api/v2/sync/changes?' + urllib.parse.urlencode({'v': 2, 'scope': scope}), status=(403,))
        tokens['shared'].expect('GET', '/api/v2/me', status=(401,), error='authentication-required')
        checks.append('tokens-enforce-one-namespace-and-endpoint-allowlist')

        shared_cursor = fixture.cursors['shared']
        for session, scope, prefix in [(alice, 'home', ''), (bob, 'shared', ''), (alice, 'shared', 'nested')]:
            session.expect('GET', '/api/v2/sync/changes?' + urllib.parse.urlencode({'v': 2, 'scope': scope, 'cursor': shared_cursor, 'path': prefix}), status=(409,), error='sync-resync-required')
        forged = shared_cursor[:-1] + ('A' if shared_cursor[-1] != 'A' else 'B')
        alice.expect('GET', '/api/v2/sync/changes?' + urllib.parse.urlencode({'v': 2, 'scope': 'shared', 'cursor': forged}), status=(400,), error='invalid-sync-request')
        checks.append('real-cursors-reject-other-principal-namespace-prefix-and-modified-signature')

        seed = fixture.objects['home']['seed.txt']
        for revision in ['00', '01', '+1', '-0', '1.0', '9223372036854775808', 1]:
            tokens['home'].expect('POST', '/api/v2/sync/delete', status=(400,), error='invalid-sync-request', value={
                'v': 2, 'scope': 'home', 'file_id': seed['file_id'], 'expected_revision': revision})
        for revision in ['01', '+1', '-0']:
            tokens['home'].expect('GET', '/api/v2/sync/download/' + seed['file_id'] + '?' + urllib.parse.urlencode({'v': 2, 'scope': 'home', 'expected_revision': revision}), status=(400,), error='invalid-sync-request')
        require((fixture.scope_root('home') / 'seed.txt').read_bytes() == b'SEED', 'rejected parser request changed data')
        checks.append('v2-json-and-download-query-reject-noncanonical-revisions-before-mutation')

        # Each process below is the actual official CLI executable, using its
        # documented explicit environment credential rather than an OS-vault mock.
        for scope, record in records.items():
            local, _ = fixture.cli_once(proxy, scope, record['token'])
            require((local / 'seed.txt').read_bytes() == b'SEED', 'official CLI failed to download seed')
            require(json.loads((local / '.shnas-sync-state/principal-v2.json').read_text())['principal_id'] == capabilities[0]['principal_id'], 'CLI did not persist authenticated principal')
            (local / 'client.txt').write_bytes(b'CLNT')
            fixture.cli_once(proxy, scope, record['token'])
            require((fixture.scope_root(scope) / 'client.txt').read_bytes() == b'CLNT', 'official CLI upload bytes differ')
            fixture.observe()
            before = fixture.feed(tokens[scope], scope)['client.txt']
            acknowledged = json.loads((local / '.shnas-sync-state/checkpoint-v2.json').read_text())['files']['client.txt']['remote']
            require(before['file_id'] == acknowledged['file_id'] and before['revision'] == str(acknowledged['revision']) and before['etag'] == acknowledged['etag'],
                    'unchanged post-upload catalog observation changed the acknowledged object')
            (local / 'nested').mkdir()
            (local / 'client.txt').rename(local / 'nested/renamed.txt')
            fixture.cli_once(proxy, scope, record['token'])
            require(not (fixture.scope_root(scope) / 'client.txt').exists(), 'remote rename left source')
            require((fixture.scope_root(scope) / 'nested/renamed.txt').read_bytes() == b'CLNT', 'scoped rename did not create safe parents')
            fixture.observe()
            after = fixture.feed(tokens[scope], scope)['nested/renamed.txt']
            require(after['file_id'] == before['file_id'], 'rename lost stable file identity')
            checks.append('official-cli-' + scope + '-download-upload-and-stable-id-nested-rename')

            (fixture.scope_root(scope) / 'nested/renamed.txt').write_bytes(b'RMTE')
            fixture.observe()
            fixture.cli_once(proxy, scope, record['token'])
            require((local / 'nested/renamed.txt').read_bytes() == b'RMTE', 'external replacement was not downloaded')
            (local / 'nested/renamed.txt').unlink()
            fixture.cli_once(proxy, scope, record['token'])
            require(not (fixture.scope_root(scope) / 'nested/renamed.txt').exists(), 'paired local deletion did not delete remote')
            fixture.observe()
            fixture.feed(tokens[scope], scope)
            checks.append('official-cli-' + scope + '-same-size-external-edit-and-paired-delete')

        # Same-account rotation is accepted; another account must fail before
        # recovery/feed changes the previously paired local folder.
        local_home, _ = fixture.cli_once(proxy, 'home', newer_home['token'])
        checkpoint = (local_home / '.shnas-sync-state/checkpoint-v2.json').read_bytes()
        bob_home = create_token(bob, 'home')
        _, denied = fixture.cli_once(proxy, 'home', bob_home['token'], success=False)
        require('binding' in denied.stderr or 'account' in denied.stderr, 'wrong-account CLI failure was not the binding guard')
        require((local_home / '.shnas-sync-state/checkpoint-v2.json').read_bytes() == checkpoint, 'wrong account modified checkpoint')
        require((local_home / 'seed.txt').read_bytes() == b'SEED', 'wrong account changed local data')
        fixture.cli_once(proxy, 'home', newer_home['token'])
        checks.append('official-cli-allows-token-rotation-and-rejects-account-rebind-without-checkpoint-change')

        # Cursor snapshots retain the original checkpoint while later catalog
        # observations become a subsequent delta, never a consumed side effect.
        query = urllib.parse.urlencode({'v': 2, 'scope': 'shared', 'limit': 1})
        _, page, _, _ = alice.expect('GET', '/api/v2/sync/changes?' + query)
        require(page['has_more'] and page['bootstrap'], 'fixture requires a multi-page bootstrap')
        checkpoint_value, cursor = page['checkpoint'], page['cursor']
        seen = list(page['items'])
        (fixture.scope_root('shared') / 'bootstrap-late.txt').write_bytes(b'LATE')
        fixture.observe()
        for _ in range(50):
            _, page, _, _ = alice.expect('GET', '/api/v2/sync/changes?' + urllib.parse.urlencode({'v': 2, 'scope': 'shared', 'cursor': cursor, 'limit': 1}))
            require(page['checkpoint'] == checkpoint_value, 'bootstrap checkpoint advanced mid-page')
            seen.extend(page['items'])
            cursor = page['cursor']
            if not page['has_more']:
                break
        else:
            raise RuntimeError('bootstrap page limit exceeded')
        require(not any(item['path'] == 'bootstrap-late.txt' for item in seen), 'late event leaked into fixed bootstrap')
        _, delta, _, _ = alice.expect('GET', '/api/v2/sync/changes?' + urllib.parse.urlencode({'v': 2, 'scope': 'shared', 'cursor': cursor}))
        require(any(item['path'] == 'bootstrap-late.txt' for item in delta['items']), 'late event was silently consumed')
        checks.append('real-fixed-bootstrap-keeps-concurrent-writes-for-next-delta')

        _, expiring, _, _ = alice.expect('GET', '/api/v2/sync/changes?' + query)
        require(expiring['has_more'], 'expiry fixture requires an unfinished bootstrap')
        # Expire only this disposable server lease. Production clients continue
        # to treat the signed cursor as opaque and cannot extend its lifetime.
        encoded = expiring['cursor'].split('.')[1]
        lease = json.loads(base64.urlsafe_b64decode(encoded + '=' * (-len(encoded) % 4)))['lease']
        with sqlite3.connect(fixture.database, timeout=30) as connection:
            changed = connection.execute("UPDATE sync_bootstrap_leases SET expires=1 WHERE id=? AND namespace='shared' AND owner_id='sync-alice'", (lease,)).rowcount
            require(changed == 1, 'failed to expire the exact disposable bootstrap lease')
        alice.expect('GET', '/api/v2/sync/changes?' + urllib.parse.urlencode({'v': 2, 'scope': 'shared', 'cursor': expiring['cursor']}), status=(409,), error='sync-resync-required')
        checks.append('real-expired-bootstrap-lease-requires-resync-without-reusing-its-checkpoint')

        # A namespace epoch reset is an actual server-side resync condition.
        # The CLI must bootstrap safely while retaining its paired local state.
        with sqlite3.connect(fixture.database, timeout=30) as connection:
            connection.execute("UPDATE sync_namespace_state SET epoch=? WHERE namespace='home:sync-alice'", (secrets.token_hex(16),))
        fixture.cli_once(proxy, 'home', newer_home['token'])
        next_checkpoint = (local_home / '.shnas-sync-state/checkpoint-v2.json').read_bytes()
        require(next_checkpoint != checkpoint, 'CLI failed to commit replacement bootstrap')
        require((local_home / 'seed.txt').read_bytes() == b'SEED', 'resync changed unchanged local bytes')
        checks.append('official-cli-restarts-invalidated-cursor-with-a-durable-replacement-checkpoint')

        legacy = tokens['home']
        _, v1, _, _ = legacy.expect('GET', '/api/v2/sync/changes?scope=home&cursor=0&limit=1000')
        require(v1['v'] == 1 and isinstance(v1['cursor'], int), 'legacy feed integer contract changed')
        require(all(isinstance(item['revision'], int) and not item['file_id'].startswith('sf2.') for item in v1['items']), 'legacy file IDs/revisions changed')
        legacy_body, created = upload(legacy, 'home', 'legacy.txt', b'VONE', version=1)
        obj = created['object']
        require(isinstance(obj['revision'], int), 'legacy completion revision is not an integer')
        _, _, raw, _ = legacy.expect('GET', '/api/v2/sync/download/' + obj['file_id'] + '?' + urllib.parse.urlencode({'scope': 'home', 'expected_revision': obj['revision']}))
        require(raw == b'VONE', 'legacy download bytes changed')
        _, renamed, _, _ = legacy.expect('POST', '/api/v2/sync/rename', value={
            'v': 1, 'file_id': obj['file_id'], 'expected_revision': obj['revision'], 'new_path': 'legacy-renamed.txt'})
        legacy.expect('POST', '/api/v2/sync/delete', value={
            'v': 1, 'file_id': renamed['file_id'], 'expected_revision': renamed['revision']})
        require(not (fixture.scope_root('home') / 'legacy-renamed.txt').exists(), 'legacy delete did not apply')
        checks.append('legacy-v1-feed-complete-download-rename-delete-remain-compatible')

        fixture.observe()
        fixture.cli_once(proxy, 'home', newer_home['token'])
        (local_home / 'loss.txt').write_bytes(b'L111')
        receipts = {}

        def lose_l1_completion(body, completed):
            require(completed['object']['path'] == 'loss.txt', 'wrong upload reached the armed response-loss proxy')
            require((fixture.scope_root('home') / 'loss.txt').read_bytes() == b'L111', 'L1 was not published before ACK loss')
            receipts['request'], receipts['l1'] = body, completed
            _, l2 = upload(Session(fixture.base, newer_home['token']), 'home', 'loss.txt', b'L222', completed['object'])
            receipts['l2'] = l2
            require(l2['object']['revision'] != completed['object']['revision'], 'L2 did not receive a new revision')

        proxy.hook = lose_l1_completion
        fixture.cli_once(proxy, 'home', newer_home['token'], success=False)
        require(proxy.fault is None, 'response-loss proxy failed: ' + str(proxy.fault))
        require('l2' in receipts and proxy.hook is None, 'response-loss fault was not exercised')
        require((local_home / '.shnas-sync-state/upload-v2.json').exists(), 'lost ACK discarded the upload recovery journal')
        _, repeated, _, _ = Session(fixture.base, newer_home['token']).expect(
            'POST', '/api/v2/sync/upload/complete', value=receipts['request'])
        initial_receipt = {key: value for key, value in receipts['l1'].items() if key != 'request_id'}
        repeated_receipt = {key: value for key, value in repeated.items() if key != 'request_id'}
        require(repeated_receipt == initial_receipt, 'L1 retry changed the fixed completion receipt')
        require(repeated['object'] == receipts['l1']['object'], 'L1 retry returned current L2 instead of the fixed L1 receipt')
        require(repeated['object'] != receipts['l2']['object'], 'completion receipts collapsed distinct revisions')
        require((fixture.scope_root('home') / 'loss.txt').read_bytes() == b'L222', 'L1 retry overwrote L2')
        checks.append('real-lost-complete-ack-then-same-size-L2-retry-returns-fixed-L1-receipt')
        fixture.observe()
        queue = json.loads((local_home / '.shnas-sync-state/queue.json').read_text())
        delay = max(0, queue['next_retry'] - time.time() + 0.2)
        require(delay <= 15, 'unexpected first retry backoff')
        if delay:
            time.sleep(delay)
        fixture.cli_once(proxy, 'home', newer_home['token'])
        require((local_home / 'loss.txt').read_bytes() == b'L222', 'CLI did not consume L2 after lost L1 ACK')
        preserved = [path for path in local_home.rglob('*') if path.is_file()
                     and '.shnas-sync-state' not in path.parts and path != local_home / 'loss.txt'
                     and path.read_bytes() == b'L111']
        require(bool(preserved), 'CLI lost the local L1 conflict while downloading L2')
        checks.append('official-cli-after-ack-loss-downloads-L2-and-preserves-local-L1-conflict')

        # ACL and token changes are made through the production HTTP paths.
        team = tokens['team:sync-team']
        owner.expect('POST', '/api/v2/folders/grant', value={'folder_id': 'sync-team', 'subject_kind': 'user', 'subject_id': 'sync-alice', 'access': 'read'})
        team.expect('GET', '/api/v2/sync/capabilities')
        team.expect('POST', '/api/v2/uploads/resumable', status=(403,), value={
            'v': 1, 'scope': 'team:sync-team', 'path': '', 'name': 'denied.txt', 'total_bytes': 4})
        owner.expect('POST', '/api/v2/folders/grant', value={'folder_id': 'sync-team', 'subject_kind': 'user', 'subject_id': 'sync-alice', 'access': 'none'})
        team.expect('GET', '/api/v2/sync/capabilities', status=(403,))
        team.expect('GET', '/api/v2/sync/changes?v=2&scope=team%3Async-team', status=(403,))
        fixture.cli_once(proxy, 'team:sync-team', records['team:sync-team']['token'], success=False)
        require(not (fixture.scope_root('team:sync-team') / 'denied.txt').exists(), 'revoked writer created a file')
        checks.append('current-team-read-downgrade-and-grant-revocation-block-write-feed-and-cli')

        alice.expect('DELETE', '/api/v2/sync/tokens/' + records['shared']['id'])
        tokens['shared'].expect('GET', '/api/v2/sync/capabilities', status=(401,))
        tokens['shared'].expect('GET', '/api/v2/sync/changes?v=2&scope=shared', status=(401,))
        fixture.cli_once(proxy, 'shared', records['shared']['token'], success=False)
        checks.append('real-token-revocation-invalidates-capabilities-feed-and-official-cli')

        require(proxy.fault is None, 'proxy transport fault: ' + str(proxy.fault))
        require(any(path.startswith('/api/v2/sync/download/') for _, path, _ in proxy.requests), 'CLI did not use v2 download HTTP')
        require(not any(path.startswith('/dav/') or path == '/api/v2/files/list' for _, path, _ in proxy.requests), 'CLI silently fell back to a full listing or DAV')
        checks.append('official-cli-uses-v2-feed-and-transfer-routes-without-silent-legacy-fallback')
        with sqlite3.connect(fixture.database, timeout=30) as connection:
            require(connection.execute('PRAGMA quick_check').fetchone()[0] == 'ok', 'fixture DB quick_check failed')
            require(not connection.execute('PRAGMA foreign_key_check').fetchall(), 'fixture DB foreign key failure')
        checks.append('post-transfer-database-integrity')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--cli', required=True, type=Path)
    parser.add_argument('--web', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--work-root', type=Path)
    parser.add_argument('--keep-on-failure', action='store_true', help='retain only the disposable failed fixture for local diagnostics')
    args = parser.parse_args()
    checks = Checks()
    result = {'v': 1, 'kind': 'shnas-real-server-official-cli-scoped-sync-e2e', 'scope': 'disposable-loopback-fixture-only',
              'server_sha256': digest(args.binary), 'official_cli_sha256': digest(args.cli), 'checks': checks}
    started = time.monotonic()
    try:
        with tempfile.TemporaryDirectory(prefix='shnas-r210-sync-http-', dir=args.work_root) as directory:
            fixture = Fixture(args, Path(directory))
            try:
                require(digest(fixture.binary) == result['server_sha256'], 'server artifact changed while the fixture was starting')
                require(digest(fixture.cli) == result['official_cli_sha256'], 'official CLI artifact changed while the fixture was starting')
                run_checks(fixture, checks)
            except Exception:
                if args.keep_on_failure:
                    args.output.parent.mkdir(parents=True, exist_ok=True)
                    retained = args.output.parent / ('shnas-failed-sync-fixture-' + secrets.token_hex(6))
                    Path(directory).rename(retained)
                    result['retained_disposable_fixture'] = str(retained)
                raise
            result['official_cli_invocations'] = fixture.cli_runs
        result['passed'] = True
    except Exception as error:
        result['passed'] = False
        result['error'] = safe_error(error)
    result['count'] = len(checks)
    result['elapsed_seconds'] = round(time.monotonic() - started, 3)
    text = json.dumps(result, ensure_ascii=False, indent=2) + '\n'
    args.output.parent.mkdir(parents=True, exist_ok=True)
    temporary = args.output.with_suffix(args.output.suffix + '.tmp')
    temporary.write_text(text)
    temporary.replace(args.output)
    print(text)
    if not result['passed']:
        raise SystemExit(1)


if __name__ == '__main__':
    main()
