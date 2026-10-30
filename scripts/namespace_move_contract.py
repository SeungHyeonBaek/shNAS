#!/usr/bin/env python3
"""STOR03 HTTP/native contract in a fresh, private, file-backed Btrfs mount.

Default: read-only host preflight. --execute creates its own root-private
regular file, mount namespace, filesystem, application DB, policies and users.
No existing device, pool, database, policy, server or migration target can be
selected. This does not simulate a power cut or validate a physical RAID.

sudo python3 scripts/namespace_move_contract.py --execute \
  --binary /isolated/candidate/shnas --web /isolated/candidate/web \
  --output /isolated/candidate/namespace-move-results.json
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time

from native_storage_contract import (
    Client, command, database_connection, denied_readonly_write,
    existing_writer_readonly_probe, inspect_command_diagnostics, json_command, preflight, save_report,
    server, verifier,
)

API = '/api/v2/admin/storage/moves'


def write_policy(path, value):
    with path.open('x') as file:
        os.fchmod(file.fileno(), 0o600)
        json.dump(value, file)


def endpoint(identity):
    return {key: identity[key] for key in ('path', 'backend', 'dataset', 'native_id', 'filesystem_id')}


def run_contract(args, host):
    if os.readlink('/proc/self/ns/mnt') == args.parent_namespace:
        raise RuntimeError('fixture-private-mount-namespace-required')
    if any(any(field.startswith('shared:') for field in line.split(' - ', 1)[0].split()[6:])
           for line in Path('/proc/self/mountinfo').read_text().splitlines()):
        raise RuntimeError('fixture-mount-propagation-not-private')

    def stop_fixture(_signal, _frame):
        raise KeyboardInterrupt('fixture-interrupted')

    signal.signal(signal.SIGTERM, stop_fixture)
    fixture = Path(tempfile.mkdtemp(prefix='shnas-move-btrfs-', dir='/var/tmp'))
    fixture.chmod(0o700)
    image, mountpoint = fixture / 'volume.img', fixture / 'filesystem'
    mountpoint.mkdir(mode=0o700)
    mounted, outcome = False, 1
    checks, operations = [], []
    report = {'v': 1, 'passed': False, 'move_verified': False, 'host': host,
              'scope': 'disposable-same-filesystem-btrfs-namespace-only',
              'private_mount_namespace': True, 'checks': checks, 'operations': operations,
              'cross_pool_verified': False, 'power_cut_tested': False,
              'smb_remap_tested': False, 'zfs_tested': False}
    try:
        with image.open('x+b') as file:
            os.fchmod(file.fileno(), 0o600)
            file.truncate(1024**3)
            metadata = os.fstat(file.fileno())
            assert stat.S_ISREG(metadata.st_mode) and metadata.st_nlink == 1 and metadata.st_uid == 0
        btrfs = host['tools']['btrfs']
        command([host['tools']['mkfs.btrfs'], '-q', image], timeout=60)
        mount = [host['tools']['mount'], '-t', 'btrfs', '-o', 'loop,nodev,nosuid,noexec', image, mountpoint]
        command(mount)
        mounted = True
        mountpoint.chmod(0o700)
        data, private = mountpoint / 'data', mountpoint / 'native-private'
        data.mkdir(mode=0o700)
        private.mkdir(mode=0o700)
        binary, web = args.binary.resolve(strict=True), args.web.resolve(strict=True)
        with binary.open('rb') as file:
            report['binary_sha256'] = hashlib.file_digest(file, 'sha256').hexdigest()
        with socket.socket() as listener:
            listener.bind(('127.0.0.1', 0))
            port = listener.getsockname()[1]
        native_policy, move_policy = fixture / 'native-storage.json', fixture / 'namespace-moves.json'
        env = {'PATH': '/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin',
               'LANG': 'C.UTF-8', 'HOME': str(fixture), 'TMPDIR': str(fixture),
               'NAS_ROOT': str(data), 'NAS_DB': str(data / '.shnas.db'),
               'NAS_HOST': '127.0.0.1', 'NAS_PORT': str(port), 'NAS_STATIC': str(web),
               'NAS_SECRET': secrets.token_urlsafe(48), 'NAS_BOOTSTRAP_TOKEN': secrets.token_urlsafe(32),
               'NAS_TOTAL_QUOTA_BYTES': '0', 'NAS_DEFAULT_QUOTA_ADMIN': '0', 'NAS_DEFAULT_QUOTA_USER': '0',
               'NAS_NATIVE_STORAGE_POLICY': str(native_policy), 'NAS_NAMESPACE_MOVE_POLICY': str(move_policy)}
        # Establish the fresh schema and known synthetic principals before any
        # populated home/relocation directory exists. The production bootstrap
        # guard correctly refuses to invent an account over an unknown tree.
        report['runtime'] = json_command([binary, 'migrate'], env=env)
        database, password = data / '.shnas.db', secrets.token_urlsafe(32)
        with database_connection(database) as connection:
            for user, role in (('move-admin', 'admin'), ('move-user', 'user')):
                connection.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");connection.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,must_change_password) VALUES(?,?,?,?,0,'active',?,0)",
                                   (user, user, role, verifier(password), int(time.time())))
        (data / 'homes').mkdir(mode=0o700)
        (data / 'homes' / 'move-user').mkdir(mode=0o700)
        container = data / 'move-private'
        container.mkdir(mode=0o700)
        source, target = data / 'homes' / 'move-admin', container / 'data'
        command([btrfs, 'quota', 'enable', mountpoint])
        command([btrfs, 'quota', 'rescan', '-w', mountpoint])
        for path in (source, target):
            command([btrfs, 'subvolume', 'create', path])
            path.chmod(0o700)
            command([btrfs, 'qgroup', 'limit', str(64 * 1024**2), path])
        marker = source / 'marker.txt'
        marker.write_bytes(b'original source content')
        marker.chmod(0o640)
        os.setxattr(marker, b'user.fixture', b'preserve-xattr')
        (source / '하위 폴더').mkdir(mode=0o750)
        payload = source / '하위 폴더' / 'sparse.bin'
        with payload.open('xb') as file:
            file.truncate(2 * 1024**2 + 17)
            file.seek(1024**2 + 3)
            file.write(b'payload bytes')
            file.flush()
            os.fsync(file.fileno())
        os.link(payload, source / 'another-name.bin')
        os.symlink('/not-dereferenced-by-fixture', source / 'literal-link')
        with open(os.fsencode(source) + b'/\xff-raw-name', 'xb') as file:
            file.write(b'raw filename bytes')
        report['kernel_write_barrier'] = existing_writer_readonly_probe(btrfs, source, marker)
        checks.append('fresh-file-backed-filesystem-private-namespace-and-unnamed-kernel-probe')

        report['inspect_command_diagnostics'] = inspect_command_diagnostics(source, fixture, mountpoint)
        source_id = json_command([binary, 'storage-native', 'inspect', source], env=env)
        target_id = json_command([binary, 'storage-native', 'inspect', target], env=env)
        assert source_id['backend'] == target_id['backend'] == 'btrfs'
        assert source_id['filesystem_id'] == target_id['filesystem_id']
        assert source_id['mount']['mountpoint'] == target_id['mount']['mountpoint'] == str(mountpoint)
        assert source_id['path'] == str(source) and source_id['path'] != source_id['mount']['mountpoint']
        write_policy(native_policy, {'version': 1, 'bindings': [{
            'namespace': 'home:move-admin', 'backend': 'btrfs', 'path': str(source), 'generation': 1,
            'dataset': None, 'native_id': source_id['native_id'], 'private_root': str(private),
            'recovery_dataset': None, 'recovery_native_id': None, 'operations': ['quota'],
            'quota_ceiling_bytes': 64 * 1024**2, 'timeout_seconds': 60, 'stream_max_bytes': 16 * 1024**2}]})
        write_policy(move_policy, {'v': 1, 'bindings': [{
            'namespace': 'home:move-admin', 'target_id': 'fixture-target', 'generation': 1,
            'source': endpoint(source_id), 'target': endpoint(target_id), 'external_exports': 'none',
            'max_bytes': 16 * 1024**2, 'max_entries': 1000, 'retention_seconds': 86400,
            'deadline_seconds': 120}]})
        assert json_command([binary, 'namespace-move', 'validate-policy'], env=env)['filesystem_verified'] is False
        observed = json_command([binary, 'namespace-move', 'observe'], env=env)
        report['host_observation'] = observed
        assert observed['targets'][0]['state'] == 'ready', observed
        assert observed['targets'][0]['preflight']['hash_verified'] is False
        checks.append('actual-native-identities-quota-contract-and-metadata-preflight')

        def queue(admin, operation, move_id=None):
            request = {'v': 1, 'scope': 'home', 'operation': operation}
            request.update({'move_id': move_id} if move_id else {'target_id': 'fixture-target'})
            plan = admin.expect(200, 'POST', API + '/prepare', request)
            token = admin.expect(200, 'POST', '/api/v2/security/reauth',
                                 {'v': 1, 'purpose': plan['purpose'], 'target': plan['target'],
                                  'current_password': password})['step_up_token']
            body = {'v': 1, 'prepared': plan['prepared'], 'step_up_token': token}
            if not operations:
                tampered = json.loads(json.dumps(body))
                tampered['prepared']['binding']['max_bytes'] = 1
                admin.denied('POST', API + '/jobs', tampered)
            receipt = admin.expect(202, 'POST', API + '/jobs', body)
            admin.denied('POST', API + '/jobs', body)
            assert admin.expect(200, 'GET', API + '/jobs/' + plan['target'])['job_id'] == receipt['job_id']
            return receipt

        def work(admin, receipt, expected='succeeded'):
            assert json_command([binary, 'namespace-move', 'work-once'], env=env, timeout=180)['worked'] is True
            job = admin.expect(200, 'GET', API + '/jobs/' + receipt['job_id'])
            operations.append({'operation': job['operation'], 'state': job['state'],
                               'phase': job['move']['phase'], 'error': job['error']})
            assert job['state'] == expected, job
            return job

        with server(binary, env, fixture / 'copy-server.log') as base:
            anonymous = Client(base, password)
            anonymous.expect(401, 'GET', API + '?scope=home')
            ordinary = Client(base, password)
            ordinary.login('move-user')
            ordinary.expect(403, 'GET', API + '?scope=home')
            admin = Client(base, password)
            admin.login('move-admin')
            csrf, admin.csrf = admin.csrf, ''
            admin.expect(403, 'POST', API + '/prepare', {'v': 1, 'scope': 'home', 'operation': 'copy', 'target_id': 'fixture-target'})
            admin.csrf = csrf
            admin.denied('POST', API + '/prepare', {'v': 1, 'scope': 'home', 'operation': 'copy', 'target_id': 'fixture-target', 'path': '/etc'})
            checks.append('http-current-admin-csrf-and-closed-dto-boundaries')
            receipt = queue(admin, 'copy')
            move_id = receipt['move_id']
            copied = work(admin, receipt)
            assert copied['result']['hash_verified'] is False
            assert marker.read_bytes() == (target / marker.name).read_bytes()
            assert stat.S_IMODE(container.stat().st_mode) == 0o700
            marker.write_bytes(b'late write before quiescence')
            (source / 'late-file.txt').write_bytes(b'must be included in final proof')
            checks.append('live-copy-remains-private-and-late-source-writes-are-preserved')
            frozen = work(admin, queue(admin, 'quiesce', move_id),
                          'succeeded' if report['kernel_write_barrier']['verified'] else 'failed')
            admin.denied('POST', '/api/v2/files/mkdir', {'scope': 'home', 'path': '', 'name': 'blocked-by-barrier'})
            assert not (source / 'blocked-by-barrier').exists()
            if not report['kernel_write_barrier']['verified']:
                # A generic worker failure does not prove the admission guard.
                # Require the actual pre-existing-writer check to reject, the
                # durable barrier to remain, and both publication paths to be
                # refused before a separately authorized cancel thaws it.
                expected_denial = ('namespace-move-existing-fd-write-not-denied'
                                   if not report['kernel_write_barrier']['existing_fd_denied']
                                   else 'namespace-move-existing-mmap-write-not-denied')
                assert frozen['error'] == expected_denial, frozen
                assert frozen['move']['phase'] == 'frozen' and frozen['move']['source_frozen'] is True, frozen
                assert command([btrfs, 'property', 'get', '-t', 's', source, 'ro']).stdout.strip() == b'ro=true'
                for operation in ('commit', 'activate'):
                    admin.denied('POST', API + '/prepare',
                                 {'v': 1, 'scope': 'home', 'operation': operation, 'move_id': move_id})
                assert admin.expect(200, 'GET', API + '?scope=home')['location'] is None
                cancelled = work(admin, queue(admin, 'cancel', move_id))
                assert cancelled['move']['phase'] == 'cancelled'
                assert cancelled['move']['source_frozen'] is False
                assert command([btrfs, 'property', 'get', '-t', 's', source, 'ro']).stdout.strip() == b'ro=false'
                assert marker.read_bytes() == b'late write before quiescence'
                assert (target / marker.name).read_bytes() == b'original source content'
                assert (source / 'late-file.txt').read_bytes() == b'must be included in final proof'
                assert stat.S_IMODE(container.stat().st_mode) == 0o700
                admin.expect(201, 'POST', '/api/v2/files/mkdir', {'scope': 'home', 'path': '', 'name': 'writable-after-cancel'})
                assert (source / 'writable-after-cancel').is_dir()
                checks.append('unsupported-kernel-barrier-refuses-cutover-and-explicit-cancel-preserves-both-trees')
                report['admission_guard_verified'] = True
                report['blocked'] = 'existing-fd-or-dirty-shared-mmap-write-denial-unavailable'
                outcome = 2
            else:
                assert frozen['move']['phase'] == 'verified' and frozen['result']['hash_verified'] is True
                denied_readonly_write(source)
                assert (target / 'late-file.txt').read_bytes() == (source / 'late-file.txt').read_bytes()
                assert (target / marker.name).read_bytes() == marker.read_bytes()
                assert os.getxattr(target / marker.name, b'user.fixture') == b'preserve-xattr'
                assert (target / 'another-name.bin').stat().st_ino == (target / '하위 폴더' / 'sparse.bin').stat().st_ino
                assert os.readlink(target / 'literal-link') == '/not-dereferenced-by-fixture'
                checks.append('kernel-freeze-complete-hash-verification-metadata-and-link-topology')
                with (target / marker.name).open('r+b') as file:
                    byte = file.read(1)
                    file.seek(0)
                    file.write(bytes([byte[0] ^ 0x40]))
                    file.flush()
                    os.fsync(file.fileno())
                rejected = work(admin, queue(admin, 'commit', move_id), 'failed')
                assert rejected['error'] == 'namespace-move-verified-tree-changed', rejected
                assert admin.expect(200, 'GET', API + '?scope=home')['location'] is None
                assert marker.read_bytes() == b'late write before quiescence'
                repaired = work(admin, queue(admin, 'quiesce', move_id))
                assert repaired['move']['phase'] == 'verified'
                assert (target / marker.name).read_bytes() == marker.read_bytes()
                checks.append('same-size-target-corruption-stops-publication-and-fresh-reverification-repairs-private-copy')

        if report['kernel_write_barrier']['verified']:
            # New application and one-shot host-worker processes reuse only
            # durable state and obtain a new action-specific approval.
            with server(binary, env, fixture / 'commit-server.log') as base:
                admin = Client(base, password)
                admin.login('move-admin')
                persisted = admin.expect(200, 'GET', API + '?scope=home')
                assert persisted['moves'][0]['phase'] == 'verified'
                committed = work(admin, queue(admin, 'commit', move_id))
                assert committed['move']['phase'] == 'committed'
                current = admin.expect(200, 'GET', API + '?scope=home')['location']
                assert current['generation'] == 1 and current['relative_root'] == 'move-private/data'
                admin.expect(201, 'POST', '/api/v2/files/mkdir', {'scope': 'home', 'path': '', 'name': 'via-api-after-cutover'})
                assert (target / 'via-api-after-cutover').is_dir()
                assert not (source / 'via-api-after-cutover').exists()
                denied_readonly_write(source)
                assert committed['result']['source_deleted'] is False
                checks.append('fresh-processes-use-durable-proof-and-api-writes-switch-only-to-new-root')
            before = json_command([binary, 'storage-native', 'inspect', target], env=env)
            command([host['tools']['umount'], mountpoint])
            mounted = False
            command(mount)
            mounted = True
            after = json_command([binary, 'storage-native', 'inspect', target], env=env)
            assert before['native_id'] == after['native_id'] and before['filesystem_id'] == after['filesystem_id']
            report['clean_remount_identity_changed'] = before != after
            refreshed = json_command([binary, 'namespace-move', 'refresh-locations'], env=env)
            report['location_refresh'] = refreshed
            assert len(refreshed['locations']) == 1 and refreshed['locations'][0]['state'] in ('refreshed', 'verified'), refreshed
            with server(binary, env, fixture / 'remounted-server.log') as base:
                admin = Client(base, password)
                admin.login('move-admin')
                admin.expect(200, 'GET', '/api/v2/files/list?scope=home&path=')
                admin.expect(201, 'POST', '/api/v2/files/mkdir', {'scope': 'home', 'path': '', 'name': 'via-api-after-remount'})
                assert (target / 'via-api-after-remount').is_dir()
                assert not (source / 'via-api-after-remount').exists()
            denied_readonly_write(source)
            checks.append('completed-location-clean-remount-explicit-native-id-refresh-and-api-root-preservation')
            report['move_verified'] = True
            report['passed'] = True
            outcome = 0
    except BaseException as error:
        report['error'] = f'{type(error).__name__}:{error}'
        outcome = 1
    finally:
        if mounted:
            try:
                command([host['tools']['umount'], mountpoint], timeout=30)
                mounted = False
            except BaseException as error:
                report['passed'] = False
                report['cleanup_error'] = str(error)
                outcome = 1
        if not mounted:
            shutil.rmtree(fixture)
            report['cleanup'] = 'private-filesystem-unmounted-and-owned-fixture-removed'
        else:
            report['residual_fixture'] = str(fixture)
        report['count'] = len(checks)
    save_report(args.output, report)
    return outcome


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
        parser.error('--execute requires an isolated --binary and --web')
    if args.inner:
        if not args.parent_namespace:
            parser.error('private mount namespace proof required')
        return run_contract(args, host)
    argv = [host['tools']['unshare'], '--mount', '--propagation', 'private', '--', sys.executable,
            str(Path(__file__).resolve()), '--execute', '--inner', '--parent-namespace',
            os.readlink('/proc/self/ns/mnt'), '--binary', str(args.binary.resolve()), '--web', str(args.web.resolve())]
    if args.output:
        argv += ['--output', str(args.output.resolve())]
    process = subprocess.Popen(argv, start_new_session=True)
    try:
        return process.wait(timeout=900)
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
