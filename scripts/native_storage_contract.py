#!/usr/bin/env python3
"""Native storage/API contract on a fresh, file-backed Btrfs filesystem.

The default is a read-only preflight. --execute requires root and creates a
private mount namespace, a new sparse regular file and a loop mount below a
fresh root-private /var/tmp directory. It never accepts a device, pool, mount
target, existing database, server URL or storage policy as an input.

Usage: sudo python3 scripts/native_storage_contract.py --execute \
    --binary /isolated/candidate/shnas --web /isolated/candidate/web \
    --output /isolated/candidate/native-storage-results.json
"""
from __future__ import annotations

import argparse
import base64
import contextlib
import errno
import hashlib
import http.cookiejar
import json
import mmap
import os
from pathlib import Path
import platform
import secrets
import resource
import shutil
import signal
import socket
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request


TOOLS = ('btrfs', 'mkfs.btrfs', 'mount', 'umount', 'unshare', 'losetup')
NATIVE = '/api/v2/admin/storage/native'


def preflight() -> dict:
    status = Path('/proc/self/status').read_text()
    effective = next(line.split(':', 1)[1].strip() for line in status.splitlines() if line.startswith('CapEff:'))
    filesystems = Path('/proc/filesystems').read_text().split()
    tools = {name: shutil.which(name) for name in TOOLS}
    capable = bool(int(effective, 16) & (1 << 21))
    return {
        'environment': 'current-host', 'kernel': platform.release(),
        'architecture': platform.machine(), 'uid': os.geteuid(),
        'cap_sys_admin': capable, 'btrfs_registered': 'btrfs' in filesystems,
        'tools': tools, 'available': os.geteuid() == 0 and capable and 'btrfs' in filesystems and all(tools.values()),
        'zfs': {'tools_present': bool(shutil.which('zfs') and shutil.which('zpool')),
                'module_loaded': Path('/sys/module/zfs').is_dir(),
                'tested': False, 'reason': 'this-fixture-tests-btrfs-only'},
    }


def command(argv, *, env=None, timeout=30) -> subprocess.CompletedProcess:
    result = subprocess.run([str(value) for value in argv], env=env, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=timeout, check=False)
    if result.returncode:
        diagnostic = (result.stdout + result.stderr)[-8192:].decode(errors='replace')
        raise RuntimeError(f'command-failed:{Path(str(argv[0])).name}:{result.returncode}:{diagnostic}')
    if len(result.stdout) > 2 * 1024**2 or len(result.stderr) > 2 * 1024**2:
        raise RuntimeError('fixture-command-output-too-large')
    return result


def json_command(argv, *, env=None, timeout=60):
    return json.loads(command(argv, env=env, timeout=timeout).stdout)


@contextlib.contextmanager
def database_connection(path):
    """Commit the fixture transaction and close its FD before unmounting."""
    connection = sqlite3.connect(path)
    try:
        with connection:
            yield connection
    finally:
        connection.close()


class Client:
    def __init__(self, base, password):
        self.base, self.password, self.csrf = base, password, ''
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))

    def request(self, method, path, body=None):
        headers = {'X-CSRF-Token': self.csrf} if self.csrf else {}
        data = None
        if body is not None:
            headers['Content-Type'] = 'application/json'
            data = json.dumps(body, ensure_ascii=False).encode()
        request = urllib.request.Request(self.base + path, data=data, headers=headers, method=method)
        try:
            response = self.opener.open(request, timeout=60)
        except urllib.error.HTTPError as error:
            response = error
        raw = response.read(2 * 1024**2 + 1)
        assert len(raw) <= 2 * 1024**2, 'fixture-http-response-too-large'
        try:
            value = json.loads(raw)
        except ValueError:
            value = None
        return response.status, value

    def expect(self, status, method, path, body=None):
        actual, value = self.request(method, path, body)
        assert actual == status, (method, path, actual, status, value)
        return value

    def denied(self, method, path, body=None):
        actual, value = self.request(method, path, body)
        assert 400 <= actual < 500, (method, path, actual, value)
        return value

    def login(self, name):
        body = self.expect(200, 'POST', '/api/v2/login', {'username': name, 'password': self.password})
        self.csrf = body['csrf']


@contextlib.contextmanager
def server(binary, env, log_path):
    with log_path.open('xb') as log:
        process = subprocess.Popen([str(binary), 'server'], env=env, stdin=subprocess.DEVNULL,
                                   stdout=log, stderr=log, start_new_session=True)
        try:
            client = Client(f"http://127.0.0.1:{env['NAS_PORT']}", '')
            for _ in range(200):
                if process.poll() is not None:
                    raise RuntimeError('fixture-server-exited:' + log_path.read_text(errors='replace')[-8192:])
                try:
                    if client.request('GET', '/api/health')[0] == 200:
                        break
                except (OSError, urllib.error.URLError):
                    pass
                time.sleep(.1)
            else:
                raise RuntimeError('fixture-server-start-timeout')
            yield client.base
        finally:
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGTERM)
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.wait(timeout=5)


def verifier(password):
    # Match security::password_hash and its bounded verifier shape exactly.
    # The HTTP value is the PBKDF2 input; this fixture does not prehash it.
    salt = secrets.token_bytes(16)
    digest = hashlib.pbkdf2_hmac('sha256', password.encode(), salt, 310_000)
    return 'pbkdf2_sha256$310000$' + base64.b64encode(salt).decode() + '$' + base64.b64encode(digest).decode()


def require_fixture_descendant(path, fixture):
    # All recovery results are interpreted only inside the newly created
    # filesystem. A mistaken API target cannot make the test write elsewhere.
    path = Path(path)
    assert path.is_absolute() and path.is_relative_to(fixture) and path.resolve() == path, path
    return path


def inspect_command_diagnostics(path, fixture, mountpoint):
    """Bounded identity/quota observations on only the new Btrfs fixture.

    Record argv, exit, and stderr before the adapter intentionally reduces
    external-command errors to a public code. Only this new fixture is allowed.
    The limited comparison uses the runner's default resource limits; it is
    diagnostic evidence, not a replacement for the production adapter result.
    """
    path = require_fixture_descendant(path, fixture)
    mountpoint = require_fixture_descendant(mountpoint, fixture)
    assert path.is_relative_to(mountpoint)
    executable = next((name for name in ('/usr/bin/btrfs', '/usr/sbin/btrfs', '/sbin/btrfs')
                       if Path(name).is_file() and os.access(name, os.X_OK)), None)
    if executable is None:
        return {'available': False, 'reason': 'storage-tool-missing:btrfs'}
    clean = {'PATH': '/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin',
             'LANG': 'C.UTF-8', 'LC_ALL': 'C.UTF-8', 'TMPDIR': str(fixture),
             'OMP_NUM_THREADS': '2', 'OMP_THREAD_LIMIT': '2', 'OPENBLAS_NUM_THREADS': '2'}
    limits = ((resource.RLIMIT_AS, 2 * 1024**3), (resource.RLIMIT_CPU, 11),
              (resource.RLIMIT_FSIZE, 1024**3), (resource.RLIMIT_NPROC, 256),
              (resource.RLIMIT_NOFILE, 256), (resource.RLIMIT_CORE, 0))

    def bounded():
        for kind, requested in limits:
            soft, hard = resource.getrlimit(kind)
            values = [requested] + [value for value in (soft, hard) if value != resource.RLIM_INFINITY]
            value = min(values)
            resource.setrlimit(kind, (value, value))

    rows = []
    # Preserve the failing legacy subvolume argument next to the actual
    # mountpoint argument so the kernel/CLI difference remains reviewable.
    for args in (['subvolume', 'show', str(path)], ['filesystem', 'show', '--raw', str(path)],
                 ['filesystem', 'show', '--raw', str(mountpoint)],
                 ['qgroup', 'show', '--raw', '-r', '-e', '--sync', str(path)],
                 ['qgroup', 'show', '--raw', '-r', '-e', '-p', '--sync', str(path)]):
        for limited in (False, True):
            argv = [executable, *args]
            try:
                result = subprocess.run(argv, env=clean, cwd=fixture, stdin=subprocess.DEVNULL,
                                        capture_output=True, timeout=12, check=False,
                                        preexec_fn=bounded if limited else None)
                rows.append({'argv': argv, 'default_resource_limits': limited,
                             'returncode': result.returncode,
                             'stdout_tail': result.stdout[-8192:].decode(errors='replace'),
                             'stderr_tail': result.stderr[-8192:].decode(errors='replace'),
                             'output_truncated': len(result.stdout) > 8192 or len(result.stderr) > 8192})
            except subprocess.TimeoutExpired:
                rows.append({'argv': argv, 'default_resource_limits': limited, 'error': 'diagnostic-timeout'})
    return {'available': True, 'read_only': True, 'commands': rows,
            'production_result_is_authoritative': True,
            'no_new_privs_or_private_runner_workspace_reproduction': False}


def denied_readonly_write(path):
    try:
        descriptor = os.open(path / 'fixture-readonly-probe', os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    except OSError as error:
        assert error.errno == errno.EROFS, error
        return
    os.close(descriptor)
    raise AssertionError('native-recovery-target-was-writable')


def kernel_quota_write_probe(source):
    path = source / ('quota-probe-' + secrets.token_hex(8))
    descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    written, observed = 0, None
    try:
        # Sync each block: the observed result must be the kernel's quota
        # refusal, not an application estimate or delayed writeback success.
        while written < 16 * 1024**2:
            block = secrets.token_bytes(64 * 1024)
            try:
                count = os.write(descriptor, block)
                written += count
                os.fsync(descriptor)
            except OSError as error:
                observed = error.errno
                break
    finally:
        os.close(descriptor)
        path.unlink()
    assert observed == errno.EDQUOT, {'errno': observed, 'written': written}
    return {'refused_errno': 'EDQUOT', 'bytes_written_before_refusal': written, 'write_limit_tested': True}


def existing_writer_readonly_probe(btrfs, source, content):
    """Observe FD and pre-dirtied shared mmap denial on an unnamed inode.

    This is a STOR03 admission prerequisite, separate from the STOR01 native
    snapshot guarantees. Failed/unsupported probes leave it unavailable; they
    do not convert a snapshot-only fixture into evidence of tested cutover.
    """
    original = content.read_bytes()
    descriptor, mapping, child, readonly_attempted = None, None, None, False
    report = {'existing_fd_denied': False, 'existing_dirty_shared_mapping_denied': False,
              'source_root_owned_by_root': source.stat().st_uid == 0,
              'unnamed_inode': True, 'kernel_release': platform.release(),
              'verified': False, 'reason': 'existing-writer-probe-incomplete'}
    try:
        descriptor = os.open(source, os.O_TMPFILE | os.O_RDWR | os.O_CLOEXEC, 0o600)
        os.write(descriptor, bytes([0x21]) * 4096)
        os.fsync(descriptor)
        mapping = mmap.mmap(descriptor, 4096, flags=mmap.MAP_SHARED, prot=mmap.PROT_READ | mmap.PROT_WRITE)
        mapping[0] = 0x21
        # Even a timed-out property command may have changed the fresh test
        # subvolume; the finally block restores and verifies its writable state.
        readonly_attempted = True
        command([btrfs, 'property', 'set', '-t', 's', source, 'ro', 'true'])
        actual = command([btrfs, 'property', 'get', '-t', 's', source, 'ro']).stdout.decode().strip()
        assert actual == 'ro=true', actual
        fd_errno = None
        try:
            os.pwrite(descriptor, b'\x22', 0)
        except OSError as error:
            fd_errno = error.errno
        child = os.fork()
        if child == 0:
            try:
                resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
                signal.signal(signal.SIGBUS, signal.SIG_DFL)
                signal.signal(signal.SIGSEGV, signal.SIG_DFL)
                mapping[0] = 0x23
                os._exit(33)
            except BaseException:
                # A child setup failure is not evidence of write denial, and
                # must never enter the parent's cleanup or fixture execution.
                os._exit(34)
        deadline, status = time.monotonic() + 3, None
        while time.monotonic() < deadline:
            pid, result = os.waitpid(child, os.WNOHANG)
            if pid == child:
                status, child = result, None
                break
            time.sleep(.005)
        if status is None:
            raise RuntimeError('existing-mmap-probe-timeout')
        mapped_denied = os.WIFSIGNALED(status) and os.WTERMSIG(status) == signal.SIGBUS
        supported = (fd_errno == errno.EROFS and mapped_denied
                     and os.pread(descriptor, 1, 0) == b'\x21'
                     and report['source_root_owned_by_root'])
        report.update(property_readback=actual, already_open_writer_errno=fd_errno,
                      existing_fd_denied=fd_errno == errno.EROFS,
                      existing_dirty_shared_mapping_denied=mapped_denied,
                      verified=supported,
                      reason='' if supported else 'existing-writer-barrier-incomplete')
    except (OSError, RuntimeError, subprocess.TimeoutExpired) as error:
        report['reason'] = 'existing-writer-probe-unavailable'
        report['diagnostic'] = str(error)[:512]
    finally:
        if child is not None:
            try:
                os.kill(child, signal.SIGKILL)
            except ProcessLookupError:
                pass
            try:
                os.waitpid(child, 0)
            except ChildProcessError:
                pass
        if mapping is not None:
            mapping.close()
        if descriptor is not None:
            os.close(descriptor)
        if readonly_attempted:
            command([btrfs, 'property', 'set', '-t', 's', source, 'ro', 'false'])
            actual = command([btrfs, 'property', 'get', '-t', 's', source, 'ro']).stdout.decode().strip()
            assert actual == 'ro=false', 'probe-source-readonly-state-not-restored'
        assert content.read_bytes() == original, 'unnamed-probe-modified-original-content'
    return report


def execute_contract(args, host):
    if os.readlink('/proc/self/ns/mnt') == args.parent_namespace:
        raise RuntimeError('fixture-private-mount-namespace-required')
    if any(any(field.startswith('shared:') for field in line.split(' - ', 1)[0].split()[6:])
           for line in Path('/proc/self/mountinfo').read_text().splitlines()):
        raise RuntimeError('fixture-mount-propagation-not-private')
    def stop_fixture(_signal, _frame):
        raise KeyboardInterrupt('fixture-interrupted')
    signal.signal(signal.SIGTERM, stop_fixture)
    fixture = Path(tempfile.mkdtemp(prefix='shnas-native-btrfs-', dir='/var/tmp'))
    os.chmod(fixture, 0o700)
    image, mountpoint = fixture / 'volume.img', fixture / 'filesystem'
    mountpoint.mkdir(mode=0o700)
    mounted = False
    checks, operations = [], []
    report = {'v': 1, 'passed': False, 'host': host, 'scope': 'disposable-file-backed-btrfs-only',
              'checks': checks, 'operations': operations, 'private_mount_namespace': True,
              'application_recovery_point': False, 'independent_backup': False,
              'self_healing_tested': False, 'zfs_tested': False}
    failure = None
    try:
        with image.open('x+b') as file:
            os.fchmod(file.fileno(), 0o600)
            file.truncate(1024**3)
            metadata = os.fstat(file.fileno())
            assert stat.S_ISREG(metadata.st_mode) and metadata.st_nlink == 1 and metadata.st_uid == 0
        command([host['tools']['mkfs.btrfs'], '-q', image], timeout=60)
        command([host['tools']['mount'], '-t', 'btrfs', '-o', 'loop,nodev,nosuid,noexec', image, mountpoint])
        mounted = True
        os.chmod(mountpoint, 0o700)
        data, private = mountpoint / 'data', mountpoint / 'private'
        data.mkdir(mode=0o700)
        private.mkdir(mode=0o700)
        source = data / 'shared'
        command([host['tools']['btrfs'], 'quota', 'enable', mountpoint])
        command([host['tools']['btrfs'], 'quota', 'rescan', '-w', mountpoint])
        command([host['tools']['btrfs'], 'subvolume', 'create', source])
        os.chmod(source, 0o700)
        original = bytes(range(256)) * 256
        content = source / '복원-검증.bin'
        content.write_bytes(original)
        content.chmod(0o640)
        with content.open('rb') as file:
            os.fsync(file.fileno())
        checks.append('fresh-regular-file-formatted-and-mounted-only-in-private-namespace')

        binary = args.binary.resolve(strict=True)
        web = args.web.resolve(strict=True)
        with binary.open('rb') as file:
            report['binary_sha256'] = hashlib.file_digest(file, 'sha256').hexdigest()
        report['runtime'] = json_command([binary, 'version-info'])
        with socket.socket() as listener:
            listener.bind(('127.0.0.1', 0))
            port = listener.getsockname()[1]
        policy_path = fixture / 'native-storage.json'
        env = {'PATH': '/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin', 'LANG': 'C.UTF-8',
               'HOME': str(fixture), 'TMPDIR': str(fixture), 'NAS_ROOT': str(data), 'NAS_DB': str(data / '.shnas.db'),
               'NAS_HOST': '127.0.0.1', 'NAS_PORT': str(port), 'NAS_STATIC': str(web),
               'NAS_SECRET': secrets.token_urlsafe(48), 'NAS_BOOTSTRAP_TOKEN': secrets.token_urlsafe(32),
               'NAS_TOTAL_QUOTA_BYTES': '0', 'NAS_NATIVE_STORAGE_POLICY': str(policy_path),
               'NAS_DEFAULT_QUOTA_ADMIN': '0', 'NAS_DEFAULT_QUOTA_USER': '0'}
        # Initialize and seed only this fresh database. Login and all step-up
        # grants then use the real HTTP verifier, never a forged approval row.
        with server(binary, env, fixture / 'initialize.log'):
            pass
        database = data / '.shnas.db'
        password = secrets.token_urlsafe(32)
        with database_connection(database) as connection:
            for name, role in [('native-admin', 'admin'), ('native-user', 'user')]:
                connection.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");connection.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,must_change_password) VALUES(?,?,?,?,0,'active',?,0)",
                                   (name, name, role, verifier(password), int(time.time())))
                (data / 'homes' / name).mkdir(mode=0o700, parents=True, exist_ok=True)
        report['inspect_command_diagnostics'] = inspect_command_diagnostics(source, fixture, mountpoint)
        identity = json_command([binary, 'storage-native', 'inspect', source], env=env)
        assert identity['backend'] == 'btrfs' and identity['inode'] == '256', identity
        report['filesystem_id'] = identity['filesystem_id']
        report['backend_version'] = command([host['tools']['btrfs'], 'version']).stdout.decode().strip()
        policy = {'version': 1, 'bindings': [{
            'namespace': 'shared', 'backend': 'btrfs', 'path': str(source), 'generation': 1,
            'dataset': None, 'native_id': identity['native_id'], 'private_root': str(private),
            'recovery_dataset': None, 'recovery_native_id': None,
            'operations': ['snapshot', 'clone', 'restore-clone', 'send', 'receive', 'quota', 'scrub'],
            'quota_ceiling_bytes': 64 * 1024**2, 'timeout_seconds': 120, 'stream_max_bytes': 32 * 1024**2,
        }]}
        with policy_path.open('x') as file:
            os.fchmod(file.fileno(), 0o600)
            json.dump(policy, file)
        assert json_command([binary, 'storage-native', 'validate-policy'], env=env)['valid'] is True
        observation = json_command([binary, 'storage-native', 'observe'], env=env)
        report['host_observation'] = observation
        checks.append('actual-subvolume-id-uuid-mount-and-root-policy-observed')

        with server(binary, env, fixture / 'server.log') as base:
            anonymous = Client(base, password)
            anonymous.expect(401, 'GET', NATIVE + '?scope=shared')
            user = Client(base, password)
            user.login('native-user')
            user.expect(403, 'GET', NATIVE + '?scope=shared')
            admin = Client(base, password)
            admin.login('native-admin')
            initial = admin.expect(200, 'GET', NATIVE + '?scope=shared')
            assert initial['state'] == 'configured', initial
            assert not initial['profile']['capabilities']['native_snapshot'], initial
            csrf, admin.csrf = admin.csrf, ''
            admin.expect(403, 'POST', NATIVE + '/prepare', {'v': 1, 'scope': 'shared', 'operation': 'snapshot'})
            admin.csrf = csrf
            admin.denied('POST', NATIVE + '/prepare', {'v': 1, 'scope': 'shared', 'operation': 'snapshot', 'path': '/elsewhere'})
            checks.append('http-admin-csrf-and-closed-operation-boundaries-enforced')
            checks.append('configured-filesystem-is-not-reported-as-verified')

            def queue(operation, *, label='', **options):
                plan = admin.expect(200, 'POST', NATIVE + '/prepare',
                                    {'v': 1, 'scope': 'shared', 'operation': operation, 'label': label, **options})
                assert plan['purpose'] == 'native-storage' and len(plan['target']) == 64
                assert plan['prepared']['identity'] == identity
                token = admin.expect(200, 'POST', '/api/v2/security/reauth',
                                     {'v': 1, 'purpose': plan['purpose'], 'target': plan['target'], 'current_password': password})['step_up_token']
                body = {'v': 1, 'prepared': plan['prepared'], 'step_up_token': token}
                if not operations:
                    changed = json.loads(json.dumps(body))
                    changed['prepared']['request']['label'] = 'altered-after-review'
                    admin.denied('POST', NATIVE + '/jobs', changed)
                queued = admin.expect(202, 'POST', NATIVE + '/jobs', body)
                assert queued['automatic_retry'] is False
                admin.denied('POST', NATIVE + '/jobs', body)
                resolved = admin.expect(200, 'GET', NATIVE + '/jobs/' + plan['target'])
                assert resolved['job_id'] == queued['job_id']
                return queued

            def work(queued, expected='succeeded'):
                outcome = json_command([binary, 'storage-native', 'work-once'], env=env, timeout=180)
                assert outcome['worked'] is True, outcome
                job = admin.expect(200, 'GET', NATIVE + '/jobs/' + queued['job_id'])
                assert job['state'] == expected, job
                operations.append({'operation': job['operation'], 'expected_state': expected, 'state': job['state'],
                                   'result': job.get('result'), 'error': job.get('error')})
                return job.get('result')

            first = queue('snapshot', label='파일시스템 복원 계약')
            snap = work(first)
            snapshot_id = snap['snapshot_id']
            snapshot = require_fixture_descendant(snap['native_ref'], mountpoint)
            assert (snapshot / content.name).read_bytes() == original
            assert stat.S_IMODE((snapshot / content.name).stat().st_mode) == 0o640
            assert snap['db_barrier'] == 'not-captured' and snap['independent_backup'] is False
            denied_readonly_write(snapshot)
            checks.append('single-use-review-bound-approval-and-lost-ack-lookup')
            checks.append('native-snapshot-hash-mode-and-readonly-postconditions')

            revoked = queue('snapshot', label='revoked-before-worker')
            with database_connection(database) as connection:
                connection.execute("UPDATE users SET role='user' WHERE id='native-admin'")
            outcome = json_command([binary, 'storage-native', 'work-once'], env=env, timeout=180)
            assert outcome['worked'] is True
            with database_connection(database) as connection:
                assert connection.execute('SELECT state FROM core_jobs WHERE id=?', (revoked['job_id'],)).fetchone()[0] == 'failed'
                connection.execute("UPDATE users SET role='admin' WHERE id='native-admin'")
            assert not (private / 'snapshots' / ('shnas-' + revoked['resource_id'])).exists()
            checks.append('current-admin-revocation-stops-queued-privileged-execution')

            changed_live = b'live-content-changed-after-native-snapshot'
            content.write_bytes(changed_live)
            for operation in ('clone', 'restore-clone'):
                result = work(queue(operation, snapshot_id=snapshot_id))
                target = require_fixture_descendant(result['target'], mountpoint)
                assert (target / content.name).read_bytes() == original
                assert stat.S_IMODE((target / content.name).stat().st_mode) == 0o640
                assert content.read_bytes() == changed_live and result['live_replaced'] is False
                denied_readonly_write(target)
            checks.append('clone-and-restore-create-new-readonly-copies-and-preserve-live-data')

            work(queue('quota', quota_bytes=4 * 1024**2))
            report['quota_write_probe'] = kernel_quota_write_probe(source)
            command([host['tools']['btrfs'], 'filesystem', 'sync', mountpoint])
            work(queue('quota', quota_bytes=64 * 1024**2))
            quota_state = admin.expect(200, 'GET', NATIVE + '?scope=shared')['profile']['features']['native_quota']
            assert quota_state['active'] is True and quota_state['verified'] is False, quota_state
            checks.append('kernel-edquot-observed-without-promoting-property-only-api-evidence')

            stream = work(queue('send', snapshot_id=snapshot_id))
            stream_path = private / 'streams' / (stream['stream_id'] + '.stream')
            with stream_path.open('rb') as file:
                assert hashlib.file_digest(file, 'sha256').hexdigest() == stream['sha256']
            assert stream_path.stat().st_size == stream['bytes']
            received = work(queue('receive', stream_id=stream['stream_id']))
            recovered = require_fixture_descendant(received['target'], mountpoint)
            assert (recovered / content.name).read_bytes() == original
            assert stat.S_IMODE((recovered / content.name).stat().st_mode) == 0o640
            assert received['received_uuid'] == snap['native_id']
            denied_readonly_write(recovered)
            checks.append('bounded-full-send-receive-preserves-hash-mode-native-origin-and-readonly-state')

            scrubbed = work(queue('scrub'))
            assert scrubbed['completed'] is True and scrubbed['self_healing_verified'] is False
            checks.append('native-scrub-finishes-without-claiming-redundant-repair')

            nested = source / 'nested-fixture-subvolume'
            command([host['tools']['btrfs'], 'subvolume', 'create', nested])
            nested_job = queue('snapshot', label='nested-not-covered')
            work(nested_job, expected='failed')
            assert not (private / 'snapshots' / ('shnas-' + nested_job['resource_id'])).exists()
            command([host['tools']['btrfs'], 'subvolume', 'delete', nested])
            checks.append('nested-subvolume-scope-is-rejected-before-snapshot-creation')

            # Corrupt only this fixture's own previously generated stream.
            # A same-size change must be rejected before a receive target exists.
            stream_path.chmod(0o600)
            with stream_path.open('r+b') as file:
                old = file.read(1)
                file.seek(0)
                file.write(bytes([old[0] ^ 0x80]))
                file.flush()
                os.fsync(file.fileno())
            stream_path.chmod(0o400)
            corrupted = queue('receive', stream_id=stream['stream_id'])
            work(corrupted, expected='failed')
            assert not (private / 'receives' / ('shnas-' + corrupted['resource_id'])).exists()
            checks.append('same-size-private-stream-corruption-is-rejected-before-receive')

            generation = queue('snapshot', label='policy-changed-before-worker')
            with policy_path.open('a') as file:
                file.write('\n')
            work(generation, expected='failed')
            assert not (private / 'snapshots' / ('shnas-' + generation['resource_id'])).exists()
            checks.append('root-policy-change-invalidates-queued-action-before-mutation')

            inventory = admin.expect(200, 'GET', NATIVE + '/snapshots?scope=shared')['items']
            assert sum(item['state'] == 'ready' for item in inventory) == 1
            assert all(item['application_recovery_point'] is False for item in inventory)
            assert content.read_bytes() == changed_live
            report['native_snapshot_count'] = len(inventory)
            checks.append('inventory-does-not-mislabel-filesystem-only-or-failed-recovery-points')
            report['namespace_cutover_readonly_prerequisite'] = existing_writer_readonly_probe(host['tools']['btrfs'], source, content)
            assert content.read_bytes() == changed_live
            if report['namespace_cutover_readonly_prerequisite']['verified']:
                checks.append('readonly-subvolume-blocks-existing-fd-and-pre-dirtied-shared-mmap')
        report['passed'] = True
    except BaseException as error:
        failure = error
        report['error'] = f'{type(error).__name__}:{error}'
    finally:
        if mounted:
            try:
                command([host['tools']['umount'], mountpoint], timeout=30)
                mounted = False
            except BaseException as error:
                report['passed'] = False
                report['cleanup_error'] = str(error)
        if not mounted:
            shutil.rmtree(fixture)
            report['cleanup'] = 'private-filesystem-unmounted-and-owned-fixture-removed'
        else:
            report['residual_fixture'] = str(fixture)
        report['count'] = len(checks)
    save_report(args.output, report)
    return 0 if report['passed'] and failure is None else 1


def save_report(path, report):
    text = json.dumps(report, ensure_ascii=False, indent=2)
    if path:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text + '\n')
    print(text, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path)
    parser.add_argument('--web', type=Path)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--execute', action='store_true')
    parser.add_argument('--inner', action='store_true', help=argparse.SUPPRESS)
    parser.add_argument('--parent-namespace', help=argparse.SUPPRESS)
    args = parser.parse_args()
    host = preflight()
    if not args.execute:
        save_report(args.output, {'v': 1, 'preflight': host, 'executed': False, 'verified': False})
        return 0
    if not host['available']:
        save_report(args.output, {'v': 1, 'preflight': host, 'executed': False, 'verified': False,
                                  'error': 'disposable-btrfs-fixture-unavailable'})
        return 2
    if not args.binary or not args.web:
        parser.error('--execute requires --binary and --web from an isolated candidate build')
    if args.inner:
        if not args.parent_namespace:
            parser.error('missing private namespace proof')
        return execute_contract(args, host)
    argv = [host['tools']['unshare'], '--mount', '--propagation', 'private', '--', sys.executable,
            str(Path(__file__).resolve()), '--execute', '--inner', '--parent-namespace',
            os.readlink('/proc/self/ns/mnt'), '--binary', str(args.binary.resolve()), '--web', str(args.web.resolve())]
    if args.output:
        argv += ['--output', str(args.output.resolve())]
    process = subprocess.Popen(argv, start_new_session=True)
    try:
        return process.wait(timeout=600)
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGTERM)
        try:
            process.wait(timeout=40)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait(timeout=10)
        return 1


if __name__ == '__main__':
    raise SystemExit(main())
