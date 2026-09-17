#!/usr/bin/env python3
"""Broad product regression for the r146 candidate.

Purpose: the schema55-62 gates each prove one new layer. Nothing proved that the
pre-existing product still works end to end on the candidate image, which is
exactly what a UI/theme change can break. This exercises the everyday paths a
user actually touches: auth, files, folders, upload, download, rename, move,
copy, trash, restore, versions, search, tags, favorites, shares, file requests,
quota, WebDAV, admin, and the static web shell.

Runs against a fresh temporary data root on a loopback-only port. Production is
never mounted.
"""
from __future__ import annotations

import argparse
import http.cookiejar
import json
import os
import pathlib
import secrets
import shutil
import sqlite3
import subprocess
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from typing import Any


def run(argv, *, check=True):
    result = subprocess.run(argv, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    if check and result.returncode != 0:
        detail = result.stderr.strip() or result.stdout.strip() or ('exit %d' % result.returncode)
        raise RuntimeError('command-failed:%s:%s' % (argv[0], detail[:700]))
    return result


def image_id(image):
    return run(['docker', 'image', 'inspect', image, '-f', '{{.Id}}']).stdout.strip()


def uid_gid(image):
    value = run(['docker', 'run', '--rm', '--entrypoint', 'sh', image, '-c',
                 'printf \'%s:%s\' "$(id -u)" "$(id -g)"']).stdout.strip()
    uid, gid = value.split(':', 1)
    return int(uid), int(gid)


def worker_uid_gid(image):
    """uid/gid the nginx worker processes run as, which is the identity that
    actually opens X-Accel offloaded files."""
    value = run(['docker', 'run', '--rm', '--entrypoint', 'sh', image, '-c',
                 'set -e; conf=/etc/nginx/nginx.conf; '
                 'name=$(awk \'$1=="user"{gsub(/;/,"",$2);print $2;exit}\' "$conf"); '
                 '[ -n "$name" ] || name=nginx; '
                 'printf \'%s:%s\' "$(id -u "$name")" "$(id -g "$name")"']).stdout.strip()
    uid, gid = value.split(':', 1)
    return int(uid), int(gid)


def add(checks, name, passed, detail):
    checks.append({'name': name, 'passed': bool(passed), 'detail': detail})


def coerce(value):
    if isinstance(value, bytes):
        return value[:120].decode('utf-8', 'replace')
    return str(value)


def write_result(path, result):
    path.parent.mkdir(parents=True, exist_ok=True)
    staged = path.with_name(path.name + '.tmp')
    staged.write_text(json.dumps(result, ensure_ascii=False, sort_keys=True, indent=2, default=coerce) + '\n',
                      encoding='utf-8')
    os.chmod(staged, 0o644)
    os.replace(staged, path)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, msg, headers, newurl):
        return None


class Session:
    def __init__(self, base):
        self.base = base.rstrip('/')
        self.cookies = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.cookies))
        self.blind = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.cookies), NoRedirect)
        self.csrf = ''

    def request(self, method, path, *, value=None, csrf=False, follow=True, raw_body=None,
                content_type='', expected=(200,), headers=None):
        data = raw_body if raw_body is not None else (
            json.dumps(value, separators=(',', ':')).encode() if value is not None else None)
        send = {'Accept': 'application/json'}
        if headers:
            send.update(headers)
        if content_type:
            send['Content-Type'] = content_type
        elif data is not None and raw_body is None:
            send['Content-Type'] = 'application/json'
        if csrf:
            send['X-CSRF-Token'] = self.csrf
        request = urllib.request.Request(self.base + path, data=data, headers=send, method=method)
        opener = self.opener if follow else self.blind
        try:
            response = opener.open(request, timeout=40)
            status, payload = response.status, response.read(8 * 1024 * 1024)
            response_headers = dict(response.headers.items())
        except urllib.error.HTTPError as error:
            status, payload = error.code, error.read(8 * 1024 * 1024)
            response_headers = dict(error.headers.items())
        try:
            document = json.loads(payload or b'{}')
        except json.JSONDecodeError:
            document = {'raw': payload}
        if status not in expected:
            code = 'unexpected'
            if isinstance(document, dict):
                code = (document.get('error') or {}).get('code', 'unexpected')
            raise RuntimeError('http-failed:%s:%s:%d:%s' % (method, path, status, code))
        return status, document, {k.lower(): v for k, v in response_headers.items()}

    def login(self, username, password):
        _, document, _ = self.request('POST', '/api/v2/login',
                                      value={'username': username, 'password': password, 'remember': False})
        self.csrf = document.get('csrf', '')
        if not self.csrf:
            raise RuntimeError('login-missing-csrf')


def wait_http(base, container, seconds):
    deadline = time.monotonic() + seconds
    last = 'not-ready'
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(base + '/api/health', timeout=2) as response:
                if response.status == 200:
                    return json.loads(response.read())
        except Exception as error:
            last = str(error)
        time.sleep(0.25)
    logs = run(['docker', 'logs', '--tail', '120', container], check=False)
    raise RuntimeError('health-timeout:%s:%s' % (last, (logs.stderr or logs.stdout)[-1600:]))


def dav(base, user, password, method, path, *, body=None, headers=None, expected=(200, 201, 204, 207)):
    manager = urllib.request.HTTPPasswordMgrWithDefaultRealm()
    manager.add_password(None, base, user, password)
    opener = urllib.request.build_opener(urllib.request.HTTPBasicAuthHandler(manager))
    request = urllib.request.Request(base + path, data=body, method=method)
    for key, value in (headers or {}).items():
        request.add_header(key, value)
    try:
        response = opener.open(request, timeout=40)
        status, payload = response.status, response.read(4 * 1024 * 1024)
    except urllib.error.HTTPError as error:
        status, payload = error.code, error.read(4 * 1024 * 1024)
    if status not in expected:
        raise RuntimeError('dav-failed:%s:%s:%d:%s' % (method, path, status, payload[:200]))
    return status, payload


# Mirrors the production gateway: ordinary reads are handed to nginx through the
# internal X-Accel locations, so a download only produces bytes when the front
# end resolves them. Testing the bare application would report empty bodies for
# responses that work in production.
NGINX_CONF = r'''
server {
    listen 80;
    server_name _;
    client_max_body_size 0;
    proxy_read_timeout 300s;
    proxy_send_timeout 300s;

    location ^~ /__shnas_dav_data__/ {
        internal;
        alias /srv/shnas-data/;
        disable_symlinks on;
        sendfile on;
        etag off;
        add_header ETag $upstream_http_etag always;
    }

    location ^~ /__shnas_data__/ {
        internal;
        alias /srv/shnas-data/;
        disable_symlinks on;
        sendfile on;
    }

    location = /dav {
        return 308 /dav/;
    }

    location ^~ /dav/ {
        proxy_pass http://davcandidate:8081;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto https;
        proxy_set_header Connection "";
        proxy_pass_request_headers on;
        proxy_buffering off;
        proxy_request_buffering off;
    }

    location / {
        proxy_pass http://candidate:8080;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_pass_request_headers on;
        proxy_buffering off;
    }
}
'''

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--server-image', required=True)
    parser.add_argument('--output', required=True)
    parser.add_argument('--port', type=int, default=18211)
    parser.add_argument('--nginx-image', default='nginx:alpine')
    parser.add_argument('--health-seconds', type=int, default=60)
    parser.add_argument('--expected-schema', type=int, default=62)
    args = parser.parse_args()

    if os.geteuid() != 0:
        raise SystemExit('r146-product-regression-requires-root')

    nonce = secrets.token_hex(4)
    container = 'shnas-r146-regression-%s' % nonce
    dav_container = 'shnas-r146-regression-dav-%s' % nonce
    worker_container = 'shnas-r146-regression-worker-%s' % nonce
    proxy = 'shnas-r146-regression-nginx-%s' % nonce
    network = 'shnas-r146-regression-net-%s' % nonce
    temp = pathlib.Path(tempfile.mkdtemp(prefix='shnas-r146-regression-', dir='/tmp'))
    data = temp / 'data'
    data.mkdir()
    uid, gid = uid_gid(args.server_image)
    os.chown(data, uid, gid)
    nginx_uid, nginx_gid = worker_uid_gid(args.nginx_image)
    base = 'http://127.0.0.1:%d' % args.port
    admin_password = 'Adm-' + secrets.token_urlsafe(18)
    peer_password = 'Peer-' + secrets.token_urlsafe(18)
    server_secret = secrets.token_urlsafe(48)

    checks = []
    result = {
        'v': 1,
        'kind': 'shnas-r146-product-regression',
        'server_image': args.server_image,
        'server_image_id': image_id(args.server_image),
        'nginx_image': args.nginx_image,
        'topology': 'nginx front end with X-Accel internal locations, matching production',
        'checks': checks,
    }

    try:
        # Production serves authenticated file bodies with X-Accel-Redirect, so the
        # bytes only appear when an nginx front end resolves the internal location.
        # Testing the bare app would report empty downloads that work in production.
        run(['docker', 'network', 'create', network])
        run(['docker', 'run', '-d', '--name', container,
             '--network', network, '--network-alias', 'candidate',
             '-v', '%s:/data' % data,
             '--read-only', '--cap-drop', 'ALL',
             '--security-opt', 'no-new-privileges:true',
             '--tmpfs', '/tmp:rw,noexec,nosuid,size=64m',
             '-e', 'NAS_ROOT=/data', '-e', 'NAS_DB=/data/.shnas.db',
             '-e', 'NAS_SECRET=%s' % server_secret,
             '-e', 'NAS_USER=r146_admin', '-e', 'NAS_PASSWORD=%s' % admin_password,
             '-e', 'NAS_TRUST_FORWARDED=1',
             # The front end opens offloaded files as its own worker user, so the
             # application must know that identity to avoid emitting an
             # X-Accel-Redirect the front end cannot follow.
             '-e', 'NAS_HTTP_OFFLOAD_UID=%d' % nginx_uid,
             '-e', 'NAS_HTTP_OFFLOAD_GIDS=%d' % nginx_gid,
             args.server_image, 'shnas', 'server'])

        # Production terminates /dav/ at a dedicated WebDAV service, so the gate
        # runs one too instead of testing a topology that does not ship.
        run(['docker', 'run', '-d', '--name', dav_container,
             '--network', network, '--network-alias', 'davcandidate',
             '-v', '%s:/data' % data,
             '--read-only', '--cap-drop', 'ALL',
             '--security-opt', 'no-new-privileges:true',
             '--tmpfs', '/tmp:rw,noexec,nosuid,size=64m',
             '-e', 'NAS_ROOT=/data', '-e', 'NAS_DB=/data/.shnas.db',
             '-e', 'NAS_SECRET=%s' % server_secret,
             '-e', 'NAS_DAV_HOST=0.0.0.0', '-e', 'NAS_DAV_PORT=8081',
             '-e', 'NAS_DAV_TRUSTED_PROXIES=0.0.0.0/0',
             '-e', 'NAS_HTTP_OFFLOAD_UID=%d' % nginx_uid,
             '-e', 'NAS_HTTP_OFFLOAD_GIDS=%d' % nginx_gid,
             args.server_image, 'shnas', 'webdav'])

        # Search and the file catalog are reconciled by the catalog worker in
        # production; a request only enqueues the job. Without a worker the gate
        # would assert that search is broken when it simply has not run yet.
        run(['docker', 'run', '-d', '--name', worker_container,
             '--network', network,
             '-v', '%s:/data' % data,
             '--read-only', '--cap-drop', 'ALL',
             '--security-opt', 'no-new-privileges:true',
             '--tmpfs', '/tmp:rw,noexec,nosuid,size=64m',
             '-e', 'NAS_ROOT=/data', '-e', 'NAS_DB=/data/.shnas.db',
             '-e', 'NAS_SECRET=%s' % server_secret,
             '-e', 'NAS_WORKER_MODE=1', '-e', 'NAS_WORKER_ID=r146-catalog',
             '-e', 'NAS_CATALOG_SCOPE_TTL=5',
             '-e', 'NAS_CATALOG_RECONCILE_INTERVAL=5',
             args.server_image, 'shnas', 'catalog-worker'])

        conf = temp / 'gateway.conf'
        conf.write_text(NGINX_CONF, encoding='utf-8')
        os.chmod(conf, 0o644)
        run(['docker', 'run', '-d', '--name', proxy,
             '--network', network,
             '-p', '127.0.0.1:%d:80' % args.port,
             '-v', '%s:/etc/nginx/conf.d/default.conf:ro' % conf,
             '-v', '%s:/srv/shnas-data:ro' % data,
             args.nginx_image])
        health = wait_http(base, proxy, args.health_seconds)
        add(checks, 'server-boots-healthy', health.get('status') == 'ok', health)

        database = data / '.shnas.db'
        connection = sqlite3.connect('file:%s?mode=ro' % database, uri=True, timeout=5)
        schema = int(connection.execute('SELECT max(version) FROM schema_migrations').fetchone()[0])
        connection.close()
        add(checks, 'schema-is-expected', schema == args.expected_schema,
            {'schema': schema, 'expected': args.expected_schema})

        # ---- static web shell -------------------------------------------------
        shell = {}
        for asset in ('/', '/assets/app.js', '/assets/app.css', '/assets/shnas-polish.css',
                      '/assets/shnas-refine.css', '/assets/shnas-polish.js', '/assets/sw.js',
                      '/assets/manifest.json', '/assets/persona4-theme.css'):
            try:
                with urllib.request.urlopen(base + asset, timeout=20) as response:
                    shell[asset] = (response.status, len(response.read(4 * 1024 * 1024)))
            except urllib.error.HTTPError as error:
                shell[asset] = (error.code, 0)
        add(checks, 'web-shell-assets-served',
            all(status == 200 and size > 0 for status, size in shell.values()), shell)

        # The dragonball theme was removed in r146; its assets must be gone and no
        # remaining shell asset may reference it.
        removed = {}
        for asset in ('/assets/dragonball-live.css', '/assets/dragonball/frieza-force/command-deck.png'):
            try:
                with urllib.request.urlopen(base + asset, timeout=20) as response:
                    removed[asset] = response.status
            except urllib.error.HTTPError as error:
                removed[asset] = error.code
        add(checks, 'dragonball-assets-are-gone',
            all(status == 404 for status in removed.values()), removed)

        residue = {}
        for asset in ('/', '/assets/app.js', '/assets/app.css', '/assets/shnas-polish.css',
                      '/assets/shnas-refine.css', '/assets/shnas-polish.js', '/assets/sw.js'):
            with urllib.request.urlopen(base + asset, timeout=20) as response:
                text = response.read(4 * 1024 * 1024).decode('utf-8', 'replace').lower()
            residue[asset] = sum(text.count(token) for token in ('dragonball', 'db-theme', 'frieza'))
        add(checks, 'no-dragonball-references-in-shell',
            all(count == 0 for count in residue.values()), residue)

        # r146 UI refinements must actually be present in the served CSS/markup.
        with urllib.request.urlopen(base + '/assets/shnas-polish.css', timeout=20) as response:
            polish = response.read(4 * 1024 * 1024).decode('utf-8', 'replace')
        with urllib.request.urlopen(base + '/', timeout=20) as response:
            index = response.read(4 * 1024 * 1024).decode('utf-8', 'replace')
        ui = {
            'focus_halo': 'box-shadow:0 0 0 5px' in polish,
            'row_accent': '.file-row::before' in polish,
            'coarse_pointer_targets': '(pointer:coarse)' in polish,
            'meter_levels': "data-level=\"critical\"" in polish,
            'print_stylesheet': '@media print' in polish,
            'forced_colors': '(forced-colors:active)' in polish,
            'skip_link_css': '.skip-link' in polish,
            'skip_link_markup': 'class="skip-link"' in index,
            'meter_progressbar': 'role="progressbar"' in index,
        }
        add(checks, 'r146-ui-refinements-served', all(ui.values()), ui)
        # ---- auth -------------------------------------------------------------
        admin = Session(base)
        admin.login('r146_admin', admin_password)
        add(checks, 'login-issues-csrf', bool(admin.csrf), {'csrf_len': len(admin.csrf)})

        _, me, _ = admin.request('GET', '/api/v2/me')
        profile = me.get('user', me)
        add(checks, 'me-reports-admin',
            profile.get('role') == 'admin' and profile.get('username') == 'r146_admin',
            {'role': profile.get('role'), 'username': profile.get('username')})

        _, caps, _ = admin.request('GET', '/api/v2/capabilities')
        capability_map = caps.get('capabilities', {})
        add(checks, 'capabilities-advertise-known-keys',
            isinstance(capability_map, dict) and len(capability_map) >= 9,
            {'count': len(capability_map), 'keys': sorted(capability_map)[:20]})

        anonymous = Session(base)
        status, _, _ = anonymous.request('GET', '/api/v2/me', expected=(401, 403))
        add(checks, 'unauthenticated-me-refused', status in (401, 403), {'status': status})

        status, _, _ = admin.request('POST', '/api/v2/files/mkdir',
                                     value={'scope': 'home', 'path': '', 'name': 'csrf-probe'},
                                     csrf=False, expected=(403,))
        add(checks, 'mutation-without-csrf-refused', status == 403, {'status': status})

        # ---- folders and files ------------------------------------------------
        admin.request('POST', '/api/v2/files/mkdir',
                      value={'scope': 'home', 'path': '', 'name': 'projects'},
                      csrf=True, expected=(201,))
        admin.request('POST', '/api/v2/files/mkdir',
                      value={'scope': 'home', 'path': 'projects', 'name': 'nested'},
                      csrf=True, expected=(201,))
        _, listing, _ = admin.request('GET', '/api/v2/files/list?scope=home&path=')
        names = sorted(item.get('name', '') for item in listing.get('items', []))
        add(checks, 'mkdir-creates-visible-folder', 'projects' in names, {'names': names})

        status, _, _ = admin.request('POST', '/api/v2/files/mkdir',
                                     value={'scope': 'home', 'path': '', 'name': '../escape'},
                                     csrf=True, expected=(400, 403))
        add(checks, 'path-traversal-in-name-refused', status in (400, 403), {'status': status})

        payload = ('r146 regression body ' + secrets.token_hex(8)).encode()
        payload_bytes = payload
        # The direct upload endpoint takes the parent directory in `path` and the
        # file name separately in `name`.
        admin.request('PUT', '/api/v2/files/upload?scope=home&path=projects&name=report.txt',
                      raw_body=payload, content_type='application/octet-stream', csrf=True,
                      expected=(200, 201))
        _, listing, _ = admin.request('GET', '/api/v2/files/list?scope=home&path=projects')
        uploaded = [item for item in listing.get('items', []) if item.get('name') == 'report.txt']
        add(checks, 'upload-then-list-reports-size',
            len(uploaded) == 1 and uploaded[0].get('size') == len(payload),
            {'found': len(uploaded), 'size': uploaded[0].get('size') if uploaded else None,
             'expected': len(payload)})

        status, document, headers = admin.request(
            'GET', '/api/v2/files/download?scope=home&path=%s' % urllib.parse.quote('projects/report.txt'),
            expected=(200,))
        # A non-JSON body is surfaced as {'raw': bytes} by the helper.
        downloaded = document.get('raw') if isinstance(document, dict) else None
        if isinstance(downloaded, str):
            downloaded = downloaded.encode()
        add(checks, 'download-returns-exact-bytes', downloaded == payload,
            {'etag': headers.get('etag', ''), 'match': downloaded == payload,
             'got_len': len(downloaded) if downloaded else 0, 'want_len': len(payload)})

        etag = headers.get('etag', '')
        if etag:
            status, _, _ = admin.request(
                'GET', '/api/v2/files/download?scope=home&path=%s' % urllib.parse.quote('projects/report.txt'),
                headers={'If-None-Match': etag}, expected=(200, 304))
            add(checks, 'conditional-get-returns-304', status == 304, {'status': status, 'etag': etag})
        else:
            add(checks, 'conditional-get-returns-304', False, {'reason': 'no-etag'})

        admin.request('POST', '/api/v2/files/copy',
                      value={'scope': 'home', 'path': 'projects/report.txt', 'destination': 'projects/nested'},
                      csrf=True, expected=(200, 201))
        _, listing, _ = admin.request('GET', '/api/v2/files/list?scope=home&path=projects/nested')
        add(checks, 'copy-duplicates-file',
            any(item.get('name') == 'report.txt' for item in listing.get('items', [])),
            {'items': [item.get('name') for item in listing.get('items', [])]})

        admin.request('POST', '/api/v2/files/rename',
                      value={'scope': 'home', 'path': 'projects/nested/report.txt', 'name': 'renamed.txt'},
                      csrf=True, expected=(200,))
        _, listing, _ = admin.request('GET', '/api/v2/files/list?scope=home&path=projects/nested')
        add(checks, 'rename-changes-name',
            any(item.get('name') == 'renamed.txt' for item in listing.get('items', [])),
            {'items': [item.get('name') for item in listing.get('items', [])]})

        admin.request('POST', '/api/v2/files/move',
                      value={'scope': 'home', 'path': 'projects/nested/renamed.txt', 'destination': ''},
                      csrf=True, expected=(200,))
        _, root_listing, _ = admin.request('GET', '/api/v2/files/list?scope=home&path=')
        add(checks, 'move-relocates-file',
            any(item.get('name') == 'renamed.txt' for item in root_listing.get('items', [])),
            {'items': [item.get('name') for item in root_listing.get('items', [])]})
        # ---- trash and restore -------------------------------------------------
        # Delete is a DELETE with query parameters, not a POST body.
        admin.request('DELETE', '/api/v2/files/delete?scope=home&path=renamed.txt', csrf=True,
                      expected=(200, 204))
        _, trash, _ = admin.request('GET', '/api/v2/trash?scope=home')
        entries = trash.get('trash', [])
        trashed = [entry for entry in entries if 'renamed.txt' in json.dumps(entry)]
        add(checks, 'delete-moves-to-trash', len(trashed) >= 1,
            {'trash_count': len(entries)})

        if trashed:
            trash_id = trashed[0].get('id')
            admin.request('POST', '/api/v2/trash/restore',
                          value={'scope': 'home', 'id': trash_id}, csrf=True,
                          expected=(200, 201))
            _, root_listing, _ = admin.request('GET', '/api/v2/files/list?scope=home&path=')
            add(checks, 'trash-restore-returns-file',
                any(item.get('name') == 'renamed.txt' for item in root_listing.get('items', [])),
                {'items': [item.get('name') for item in root_listing.get('items', [])]})
        else:
            add(checks, 'trash-restore-returns-file', False, {'reason': 'nothing-trashed'})

        # ---- versions
        # Uploads never clobber: a same-name PUT lands beside the original under a
        # conflict-suffixed name, so report.txt keeps its first-upload bytes.
        second = ('r146 second revision ' + secrets.token_hex(8)).encode()
        _, second_upload, _ = admin.request(
            'PUT', '/api/v2/files/upload?scope=home&path=projects&name=report.txt',
            raw_body=second, content_type='application/octet-stream', csrf=True,
            expected=(200, 201))
        conflict_name = second_upload.get('name', '')
        add(checks, 'same-name-upload-does-not-clobber',
            conflict_name not in ('', 'report.txt') and conflict_name.endswith('.txt'),
            {'stored_as': conflict_name})
        # projects/report.txt still holds the original bytes, which is what the
        # download, ticket, DAV and restart checks read back.
        current_bytes = payload_bytes
        # A raw upload replaces bytes without snapshotting. Versions come from an
        # explicit capture (what the editors call), so exercise that contract.
        admin.request('POST', '/api/v2/versions/capture',
                      value={'scope': 'home', 'path': 'projects/report.txt'},
                      csrf=True, expected=(200, 201))
        _, versions, _ = admin.request('GET', '/api/v2/versions?scope=home')
        version_rows = versions.get('versions', versions.get('items', []))
        add(checks, 'capture-records-version', len(version_rows) >= 1,
            {'versions': len(version_rows)})
        restorable = [row for row in version_rows
                      if 'report.txt' in str(row.get('path', ''))]
        add(checks, 'version-row-points-at-source-file', bool(restorable),
            {'matched': len(restorable)})

        # ---- search, tags, favorites, recent, dashboard
        # A search request only enqueues catalog reconciliation; the catalog
        # worker fills the index. Poll instead of asserting on the first call.
        def search_until(query, predicate, seconds=90):
            deadline = time.monotonic() + seconds
            payload = {}
            while time.monotonic() < deadline:
                _, payload, _ = admin.request('GET', '/api/v2/search?scope=home&' + query)
                if predicate(payload.get('items', [])):
                    return payload, True
                time.sleep(2)
            return payload, False

        search, indexed = search_until(
            'q=report',
            lambda items: any('report' in (item.get('name') or '') for item in items))
        add(checks, 'search-finds-uploaded-file', indexed,
            {'hits': len(search.get('items', []))})

        # Tags and favorites are set by PATCHing the file resource itself.
        admin.request('PATCH', '/api/v2/files/%s' % urllib.parse.quote('projects/report.txt', safe=''),
                      value={'scope': 'home', 'tags': ['audit', 'r146'], 'favorite': False},
                      csrf=True, expected=(200, 201))
        _, tags, _ = admin.request('GET', '/api/v2/tags?scope=home')
        tag_list = tags.get('tags', [])
        add(checks, 'tags-persist-and-list', 'r146' in tag_list, {'tags': tag_list})

        tagged, tag_hit = search_until(
            'tag=r146', lambda items: len(items) >= 1)
        add(checks, 'tag-filter-narrows-search',
            tag_hit and all('report' in (item.get('name') or '') for item in tagged.get('items', [])),
            {'hits': len(tagged.get('items', []))})

        admin.request('PATCH', '/api/v2/files/%s' % urllib.parse.quote('projects/report.txt', safe=''),
                      value={'scope': 'home', 'tags': ['audit', 'r146'], 'favorite': True},
                      csrf=True, expected=(200, 201))
        favorites, _fav_hit = search_until('favorite=1', lambda items: len(items) >= 1)
        add(checks, 'favorite-flag-filters', len(favorites.get('items', [])) >= 1,
            {'hits': len(favorites.get('items', []))})

        _, recent, _ = admin.request('GET', '/api/v2/recent?scope=home')
        add(checks, 'recent-lists-touched-files', isinstance(recent.get('items'), list),
            {'count': len(recent.get('items', []))})

        _, dashboard, _ = admin.request('GET', '/api/v2/dashboard?scope=home')
        add(checks, 'dashboard-reports-storage-and-recent',
            isinstance(dashboard.get('storage'), dict) and 'recent' in dashboard,
            {'storage_keys': sorted((dashboard.get('storage') or {}).keys())})

        # ---- quota and storage
        #
        # Displayed usage is cached for 2 seconds (files.rs
        # DISPLAY_USAGE_CACHE_TTL), so a single read taken right after the
        # uploads can legitimately still report the pre-write total. Poll past
        # the TTL rather than treating the cache as a failure.
        storage = {}
        scope_used = None
        for attempt in range(8):
            _, storage, _ = admin.request('GET', '/api/v2/storage?scope=home')
            quota_total = storage.get('quota_bytes')
            quota_free = storage.get('quota_free_bytes')
            if isinstance(quota_total, int) and isinstance(quota_free, int):
                scope_used = quota_total - quota_free
                if scope_used >= len(current_bytes):
                    break
            time.sleep(0.5)
        # Home scope reports per-user quota accounting; physical_used covers the
        # whole device, so the scope-accurate signal is the quota delta.
        quota_total = storage.get('quota_bytes')
        add(checks, 'storage-reports-usage',
            isinstance(scope_used, int) and scope_used >= len(current_bytes)
            and isinstance(storage.get('physical_used'), int),
            {'scope_used': scope_used, 'quota_bytes': quota_total,
             'physical_used': storage.get('physical_used')})

        # ---- shares
        _, share, _ = admin.request('POST', '/api/v2/shares',
                                    value={'scope': 'home', 'path': 'projects/report.txt', 'ttl': 3600},
                                    csrf=True, expected=(200, 201))
        share_id = share.get('id') or (share.get('share') or {}).get('id')
        add(checks, 'share-create-returns-id', bool(share_id), {'id_present': bool(share_id)})

        if share_id:
            try:
                with urllib.request.build_opener().open(base + '/s/' + share_id, timeout=20) as response:
                    share_status, share_len = response.status, len(response.read(1024 * 1024))
            except urllib.error.HTTPError as error:
                share_status, share_len = error.code, 0
            add(checks, 'public-share-link-serves', share_status == 200 and share_len > 0,
                {'status': share_status, 'bytes': share_len})
            _, share_list, _ = admin.request('GET', '/api/v2/shares')
            rows = share_list.get('shares', share_list.get('items', []))
            add(checks, 'share-appears-in-owner-list',
                any(row.get('id') == share_id for row in rows), {'count': len(rows)})
            admin.request('DELETE', '/api/v2/shares/' + share_id, csrf=True, expected=(200, 204))
            try:
                with urllib.request.build_opener().open(base + '/s/' + share_id, timeout=20) as response:
                    revoked_status = response.status
            except urllib.error.HTTPError as error:
                revoked_status = error.code
            add(checks, 'revoked-share-stops-serving', revoked_status in (403, 404, 410),
                {'status': revoked_status})
        else:
            add(checks, 'public-share-link-serves', False, {'reason': 'no-share-id'})
            add(checks, 'share-appears-in-owner-list', False, {'reason': 'no-share-id'})
            add(checks, 'revoked-share-stops-serving', False, {'reason': 'no-share-id'})
        # ---- WebDAV
        admin.request('POST', '/api/v2/admin/features',
                      value={'name': 'webdav', 'enabled': True}, csrf=True, expected=(200, 201))
        _, dav_pw, _ = admin.request('POST', '/api/v2/me/dav-password', value={}, csrf=True,
                                     expected=(200, 201))
        dav_password = dav_pw.get('password', '')
        add(checks, 'dav-password-issued', bool(dav_password), {'issued': bool(dav_password)})

        if dav_password:
            status, payload = dav(base, 'r146_admin', dav_password, 'PROPFIND', '/dav/home/',
                                  headers={'Depth': '1'}, expected=(207,))
            add(checks, 'dav-propfind-depth-1-lists', status == 207 and b'projects' in payload,
                {'status': status, 'bytes': len(payload)})

            status, payload = dav(base, 'r146_admin', dav_password, 'GET',
                                  '/dav/home/projects/report.txt', expected=(200,))
            add(checks, 'dav-get-returns-exact-bytes', payload == current_bytes,
                {'match': payload == current_bytes, 'bytes': len(payload)})

            dav_body = ('dav upload ' + secrets.token_hex(6)).encode()
            status, _ = dav(base, 'r146_admin', dav_password, 'PUT', '/dav/home/dav-created.txt',
                            body=dav_body, expected=(201, 204))
            status, payload = dav(base, 'r146_admin', dav_password, 'GET', '/dav/home/dav-created.txt',
                                  expected=(200,))
            add(checks, 'dav-put-then-get-round-trips', payload == dav_body,
                {'match': payload == dav_body})

            status, _ = dav(base, 'r146_admin', 'wrong-' + dav_password, 'PROPFIND', '/dav/home/',
                            headers={'Depth': '0'}, expected=(401,))
            add(checks, 'dav-wrong-password-refused', status == 401, {'status': status})

            status, _ = dav(base, 'r146_admin', dav_password, 'PROPFIND', '/dav/home/',
                            headers={'Depth': 'infinity'}, expected=(207, 400, 403))
            add(checks, 'dav-depth-infinity-handled', status in (400, 403),
                {'status': status})
        else:
            for name in ('dav-propfind-depth-1-lists', 'dav-get-returns-exact-bytes',
                         'dav-put-then-get-round-trips', 'dav-wrong-password-refused',
                         'dav-depth-infinity-handled'):
                add(checks, name, False, {'reason': 'no-dav-password'})

        # ---- admin surfaces
        _, users, _ = admin.request('GET', '/api/v2/admin/users')
        add(checks, 'admin-user-list-includes-admin',
            any(row.get('username') == 'r146_admin' for row in users.get('users', [])),
            {'count': len(users.get('users', []))})

        _, features, _ = admin.request('GET', '/api/v2/admin/features')
        feature_names = sorted(row.get('name') for row in features.get('features', []))
        add(checks, 'admin-feature-flags-enumerated',
            len(feature_names) >= 9 and 'federation' in feature_names,
            {'features': feature_names})

        _, monitor, _ = admin.request('GET', '/api/v2/admin/monitor')
        add(checks, 'admin-resource-monitor-responds', isinstance(monitor, dict) and bool(monitor),
            {'keys': sorted(monitor.keys())[:12]})

        _, disks, _ = admin.request('GET', '/api/v2/admin/disks')
        add(checks, 'admin-disk-snapshot-responds', isinstance(disks, dict),
            {'keys': sorted(disks.keys())[:12]})

        _, advisor, _ = admin.request('GET', '/api/v2/admin/security-advisor')
        add(checks, 'admin-security-advisor-responds', isinstance(advisor, dict) and bool(advisor),
            {'keys': sorted(advisor.keys())[:12]})

        _, retention, _ = admin.request('GET', '/api/v2/admin/retention')
        add(checks, 'admin-retention-reports-policy', isinstance(retention.get('policy'), dict),
            {'trash': retention.get('trash'), 'versions': retention.get('versions')})

        _, audit, _ = admin.request('GET', '/api/v2/audit?limit=50')
        actions = [row.get('action') for row in audit.get('events', [])]
        add(checks, 'audit-log-records-mutations',
            any(action and action.startswith('file.') for action in actions),
            {'events': len(actions), 'sample': actions[:8]})

        # Secrets must never reach the audit log.
        audit_text = json.dumps(audit)
        leaked = [name for name, value in (('admin_password', admin_password),
                                          ('dav_password', dav_password)) if value and value in audit_text]
        add(checks, 'audit-log-excludes-secrets', not leaked, {'leaked': leaked})

        # ---- non-admin isolation
        _, created, _ = admin.request('POST', '/api/v2/admin/users',
                                      value={'username': 'r146_peer', 'password': peer_password,
                                             'role': 'user'},
                                      csrf=True, expected=(200, 201))
        peer = Session(base)
        peer.login('r146_peer', peer_password)
        status, _, _ = peer.request('GET', '/api/v2/admin/users', expected=(403,))
        add(checks, 'non-admin-cannot-read-admin-users', status == 403, {'status': status})

        status, _, _ = peer.request('GET', '/api/v2/files/download?scope=home&path=%s'
                                    % urllib.parse.quote('projects/report.txt'),
                                    expected=(200, 403, 404))
        add(checks, 'peer-home-scope-is-isolated', status in (403, 404), {'status': status})

        _, peer_listing, _ = peer.request('GET', '/api/v2/files/list?scope=home&path=')
        add(checks, 'peer-sees-own-empty-home',
            peer_listing.get('items') == [] or len(peer_listing.get('items', [])) == 0,
            {'items': len(peer_listing.get('items', []))})
        # ---- file request (external upload) and download ticket
        _, request_share, _ = admin.request('POST', '/api/v2/shares',
                                            value={'scope': 'home', 'path': 'projects',
                                                   'kind': 'request', 'ttl': 3600},
                                            csrf=True, expected=(200, 201, 400))
        add(checks, 'file-request-endpoint-answers', isinstance(request_share, dict),
            {'keys': sorted(request_share.keys())[:8]})

        # The ticket DTO is strict: exactly v, scope and path. The reply is a signed
        # relative url rather than a bare token.
        _, ticket, _ = admin.request('POST', '/api/v2/files/download-ticket',
                                     value={'v': 1, 'scope': 'home', 'path': 'projects/report.txt'},
                                     csrf=True, expected=(200, 201))
        ticket_url = ticket.get('url') or ''
        add(checks, 'download-ticket-issued', ticket_url.startswith('/d/'),
            {'issued': bool(ticket_url)})
        if ticket_url:
            try:
                with urllib.request.build_opener().open(base + ticket_url, timeout=20) as response:
                    ticket_status, ticket_bytes = response.status, response.read(1024 * 1024)
            except urllib.error.HTTPError as error:
                ticket_status, ticket_bytes = error.code, b''
            add(checks, 'download-ticket-serves-exact-bytes',
                ticket_status == 200 and ticket_bytes == current_bytes,
                {'status': ticket_status, 'match': ticket_bytes == current_bytes})
        else:
            add(checks, 'download-ticket-serves-exact-bytes', False, {'reason': 'no-ticket'})

        # ---- sessions, devices, security posture
        _, sessions, _ = admin.request('GET', '/api/v2/sessions')
        add(checks, 'session-list-marks-current',
            any(row.get('current') for row in sessions.get('sessions', [])),
            {'sessions': len(sessions.get('sessions', []))})

        _, devices, _ = admin.request('GET', '/api/v2/devices')
        add(checks, 'device-list-responds', isinstance(devices.get('devices'), list),
            {'devices': len(devices.get('devices', []))})

        _, security, _ = admin.request('GET', '/api/v2/security/status')
        add(checks, 'security-status-responds', isinstance(security, dict) and bool(security),
            {'keys': sorted(security.keys())[:12]})

        _, policy, _ = anonymous.request('GET', '/api/v2/security/policy')
        add(checks, 'password-policy-is-public', isinstance(policy, dict) and bool(policy),
            {'keys': sorted(policy.keys())[:12]})

        # ---- snapshots and backups (admin operations surface)
        _, snapshots, _ = admin.request('GET', '/api/v2/snapshots', expected=(200, 403, 404, 503))
        add(checks, 'snapshot-surface-answers-cleanly', isinstance(snapshots, dict),
            {'keys': sorted(snapshots.keys())[:8]})

        _, backups, _ = admin.request('GET', '/api/v2/admin/backups', expected=(200, 403, 404, 503))
        add(checks, 'backup-surface-answers-cleanly', isinstance(backups, dict),
            {'keys': sorted(backups.keys())[:8]})

        # ---- flag-gated r145/r146 layers stay closed until their flag is set.
        # Comments/mentions are unconditional capabilities rather than flagged
        # layers, so they answer 200 with an empty collection instead of refusing.
        gated = {}
        for path in ('/api/v2/pim/collections',
                     '/api/v2/federation/shares',
                     '/api/v2/admin/federation/peers'):
            status, _, _ = admin.request('GET', path, expected=(200, 403, 404))
            gated[path] = status
        add(checks, 'unflagged-layers-refuse-cleanly',
            all(status in (403, 404) for status in gated.values()), gated)

        status, comment_rows, _ = admin.request(
            'GET', '/api/v2/comments?scope=home&path=projects/report.txt', expected=(200,))
        add(checks, 'comments-read-is-an-unconditional-capability',
            status == 200 and comment_rows.get('comments') == [],
            {'status': status, 'comments': comment_rows.get('comments')})

        # ---- restart persistence
        before_restart = {}
        _, listing, _ = admin.request('GET', '/api/v2/files/list?scope=home&path=projects')
        before_restart['projects'] = sorted(item.get('name') for item in listing.get('items', []))
        run(['docker', 'restart', container])
        wait_http(base, container, args.health_seconds)
        restarted = Session(base)
        restarted.login('r146_admin', admin_password)
        _, listing, _ = restarted.request('GET', '/api/v2/files/list?scope=home&path=projects')
        after_restart = sorted(item.get('name') for item in listing.get('items', []))
        add(checks, 'state-survives-restart', after_restart == before_restart['projects'],
            {'before': before_restart['projects'], 'after': after_restart})

        status, download, _ = restarted.request(
            'GET', '/api/v2/files/download?scope=home&path=%s' % urllib.parse.quote('projects/report.txt'),
            expected=(200,))
        add(checks, 'bytes-survive-restart',
            isinstance(download, dict) and download.get('raw') == current_bytes,
            {'match': isinstance(download, dict) and download.get('raw') == current_bytes})

        # ---- logout invalidates the session
        restarted.request('POST', '/api/v2/logout', value={}, csrf=True, expected=(200, 204))
        status, _, _ = restarted.request('GET', '/api/v2/me', expected=(200, 401, 403))
        add(checks, 'logout-invalidates-session', status in (401, 403), {'status': status})

        # ---- database integrity
        connection = sqlite3.connect('file:%s?mode=ro' % database, uri=True, timeout=5)
        try:
            integrity = {
                'schema': int(connection.execute('SELECT max(version) FROM schema_migrations').fetchone()[0]),
                'quick_check': connection.execute('PRAGMA quick_check').fetchone()[0],
                'foreign_key_issues': len(connection.execute('PRAGMA foreign_key_check').fetchall()),
                'users': int(connection.execute('SELECT count(*) FROM users WHERE guest=0').fetchone()[0]),
            }
        finally:
            connection.close()
        add(checks, 'database-integrity-clean',
            integrity['quick_check'] == 'ok' and integrity['foreign_key_issues'] == 0
            and integrity['schema'] == args.expected_schema and integrity['users'] >= 2,
            integrity)

        raw = b''
        for suffix in ('', '-wal'):
            candidate = pathlib.Path(str(database) + suffix)
            if candidate.exists():
                raw += candidate.read_bytes()
        secrets_absent = all(value.encode() not in raw
                             for value in (admin_password, peer_password, server_secret) if value)
        add(checks, 'no-plaintext-passwords-in-database', secrets_absent,
            {'plaintext_hits': 0 if secrets_absent else 1})

    except Exception as error:
        result['error'] = '%s: %s' % (type(error).__name__, error)
    finally:
        run(['docker', 'rm', '-f', container], check=False)
        run(['docker', 'rm', '-f', dav_container], check=False)
        run(['docker', 'rm', '-f', worker_container], check=False)
        run(['docker', 'rm', '-f', proxy], check=False)
        run(['docker', 'network', 'rm', network], check=False)
        shutil.rmtree(temp, ignore_errors=True)

    result['passed'] = 'error' not in result and all(check['passed'] for check in checks)
    result['summary'] = {'passed': sum(1 for check in checks if check['passed']),
                         'total': len(checks)}
    write_result(pathlib.Path(args.output), result)
    print(json.dumps({'state': 'pass' if result['passed'] else 'fail',
                      'summary': result['summary'],
                      'error': result.get('error', ''),
                      'failed': [c['name'] for c in checks if not c['passed']]},
                     indent=2, default=coerce))
    if not result['passed']:
        raise SystemExit(1)


if __name__ == '__main__':
    main()
