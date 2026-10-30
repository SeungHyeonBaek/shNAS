#!/usr/bin/env python3
"""Measure a real candidate on a newly created, disposable Linux filesystem tree.

No existing server, NAS root, database, credentials, or inherited NAS environment
can be selected. The million-file default includes a 100,000-file flat folder.
Only the candidate's production catalog worker populates catalog/sync records.
See docs/CATALOG_BENCHMARK.md for the measurement and cache contract.
"""
from __future__ import annotations

import argparse
import base64
from collections import Counter
import concurrent.futures
import contextlib
import hashlib
import hmac
import http.client
import json
import math
import os
from pathlib import Path
import platform
import re
import secrets
import shutil
import signal
import sqlite3
import stat
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

from r204_benchmark import percentile
from r205_foundation_http import PASSWORD, verifier
from r210_sync_http import digest, free_port, safe_error


SEED = 20261017
USER = 'catalog-benchmark'
NAMESPACE = 'home:' + USER
MAX_RESPONSE = 8 * 1024 * 1024
GIB = 1024 ** 3
SQLITE_TEMP_FD_LIMIT = 512
SQLITE_TEMP_SCAN_BUDGET = .01


def require(value, message):
    if not value:
        raise RuntimeError(message)


def emit(event, **fields):
    print(json.dumps({'event': event, **fields}, ensure_ascii=False), flush=True)


def latency_summary(values):
    if not values:
        return None
    return {'samples': len(values), 'min': min(values), 'max': max(values),
            'mean': sum(values) / len(values),
            **{name: percentile(values, fraction)
               for name, fraction in [('p50', .5), ('p95', .95), ('p99', .99)]},
            'estimator': 'linear interpolation of ordered completion latencies',
            'tail_sample_warning': len(values) < 100}


class Evidence:
    def __init__(self, output, args):
        self.output = output
        # Refuse to replace an earlier result, including a dangling symlink.
        with output.open('x'):
            pass
        output.chmod(0o600)
        self.value = {
            'v': 1, 'kind': 'shnas-r210-catalog-benchmark', 'passed': False,
            'phase': 'starting', 'label': args.label,
            'parameters': {'files': args.files, 'flat_files': args.flat_files,
                           'repetitions': args.repetitions, 'requests_per_case': args.requests,
                           'concurrency': args.concurrency, 'page_size': args.page_size,
                           'seed': SEED, 'sample_interval_seconds': args.sample_interval,
                           'sqlite_temp_max_fd_entries_per_sample': SQLITE_TEMP_FD_LIMIT,
                           'sqlite_temp_scan_budget_seconds': SQLITE_TEMP_SCAN_BUDGET},
            'phases': [], 'workloads': [], 'first_after_restart': [],
            'conditions': {
                'dataset': 'real, distinct, zero-byte synthetic regular files',
                'transport': 'loopback HTTP/1.1 keepalive; complete response body latency',
                'load': 'closed loop; bounded clients; no automatic request retries',
                'cache': 'OS caches are uncontrolled and heated by creation/indexing; no disk-cold claim',
                'warm': 'one warm-up per workload; normal directory TTL remains enabled',
                'durability': 'candidate SQLite and filesystem durability settings unchanged',
                'worker': 'continuous production catalog-worker; remains running during requests',
                'environment': 'constructed allowlist; no inherited NAS, SHNAS, proxy, or credential variables',
                'affinity': 'observed only; unchanged',
                'data_creation_fsync': False,
                'excluded': ['file contents and transfer throughput', 'WAN/TLS/SMB',
                             'media/OCR/AV/mixed writes', 'encrypted pool comparison',
                             'competitor comparison', 'isolated hardware or production SLA'],
                'rss': 'sampled process RSS, not PSS; sums may count shared pages twice',
                'cpu': 'Linux /proc tick accounting; short cases are quantized; multiple threads may exceed one core',
                'sqlite_temporary_files': 'owned server/worker open regular-file FDs with SQLite etilqs prefix; device/inode deduplication includes unlinked open files; apparent and allocated bytes stay separate; no filenames are recorded',
                'sqlite_temp_sampling_limits': 'per-process best-effort, non-atomic FD observations; entry/time bounds and descriptor races are reported; peaks can miss short-lived files and are not guaranteed filesystem high-water marks',
                'statistics': 'repeated rounds on one corpus; no confidence interval or independent-host claim',
            },
        }
        self.save()

    def save(self):
        with tempfile.NamedTemporaryFile('w', encoding='utf-8', prefix=self.output.name + '.',
                                         dir=self.output.parent, delete=False) as handle:
            temporary = Path(handle.name)
            json.dump(self.value, handle, ensure_ascii=False, indent=2)
            handle.write('\n')
        os.replace(temporary, self.output)

    def phase(self, name):
        self.value['phase'] = name
        self.save()
        emit('phase', name=name)


def process_usage(pid):
    try:
        raw = Path(f'/proc/{pid}/stat').read_text()
        fields = raw[raw.rfind(')') + 2:].split()
        status = {}
        for line in Path(f'/proc/{pid}/status').read_text().splitlines():
            key, _, value = line.partition(':')
            if key in ('VmRSS', 'VmHWM'):
                status[key] = int(value.split()[0]) * 1024
        counters = {}
        try:
            for line in Path(f'/proc/{pid}/io').read_text().splitlines():
                key, _, value = line.partition(':')
                counters[key] = int(value)
        except OSError:
            pass
        return {'cpu_seconds': (int(fields[11]) + int(fields[12])) / os.sysconf('SC_CLK_TCK'),
                'minor_faults': int(fields[7]), 'major_faults': int(fields[9]),
                'rss_bytes': status.get('VmRSS'), 'lifetime_peak_rss_bytes': status.get('VmHWM'),
                'threads': int(fields[17]), 'start_time_ticks': int(fields[19]), 'io': counters}
    except (OSError, ValueError, IndexError):
        return None


def sqlite_temp_usage(pid, expected_start, *, max_entries=SQLITE_TEMP_FD_LIMIT,
                      scan_budget=SQLITE_TEMP_SCAN_BUDGET):
    """Inspect only a caller-owned process; never open/read a database's contents.

    Pin its proc directory and verify start time so a reused PID cannot point
    this sampler at another process. Values from an incomplete scan are lower
    bounds, not proof that no other SQLite temporary files are open.
    """
    started = time.perf_counter()
    result = {'available': False, 'complete': False, 'apparent_bytes': None,
              'allocated_bytes': None, 'unique_files': None, 'deleted_open_files': None,
              'fd_entries_examined': 0, 'duplicate_descriptors': 0,
              'descriptor_races': 0, 'unreadable_descriptors': 0,
              'fd_limit_reached': False, 'scan_budget_exhausted': False,
              'reason': None}
    handles = []

    def start_time(proc):
        handle = os.open('stat', os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW, dir_fd=proc)
        try:
            raw = os.read(handle, 4096)
            if len(raw) == 4096:
                raise ValueError('bounded proc stat exceeded')
            return int(raw[raw.rfind(b')') + 2:].split()[19])
        finally:
            os.close(handle)

    try:
        if expected_start is None:
            result['reason'] = 'process-identity-unavailable'
            return result
        proc = os.open(f'/proc/{pid}', os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC)
        handles.append(proc)
        if start_time(proc) != expected_start:
            result['reason'] = 'process-identity-changed'
            return result
        descriptors = os.open('fd', os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC, dir_fd=proc)
        handles.append(descriptors)
        result.update(available=True, apparent_bytes=0, allocated_bytes=0,
                      unique_files=0, deleted_open_files=0)
        seen = set()
        with os.scandir(descriptors) as entries:
            for entry in entries:
                if result['fd_entries_examined'] >= max_entries:
                    result['fd_limit_reached'] = True
                    break
                if time.perf_counter() - started >= scan_budget:
                    result['scan_budget_exhausted'] = True
                    break
                result['fd_entries_examined'] += 1
                if not entry.name.isdecimal():
                    continue
                try:
                    target = os.readlink(entry.name, dir_fd=descriptors)
                    display_target = target.removesuffix(' (deleted)')
                    if not display_target.rsplit('/', 1)[-1].startswith('etilqs_'):
                        continue
                    metadata = os.stat(entry.name, dir_fd=descriptors)
                    if os.readlink(entry.name, dir_fd=descriptors) != target:
                        result['descriptor_races'] += 1
                        continue
                    if not stat.S_ISREG(metadata.st_mode):
                        continue
                    identity = (metadata.st_dev, metadata.st_ino)
                    if identity in seen:
                        result['duplicate_descriptors'] += 1
                        continue
                    seen.add(identity)
                    result['unique_files'] += 1
                    result['apparent_bytes'] += metadata.st_size
                    result['allocated_bytes'] += metadata.st_blocks * 512
                    result['deleted_open_files'] += int(metadata.st_nlink == 0)
                except (FileNotFoundError, ProcessLookupError):
                    result['descriptor_races'] += 1
                except OSError:
                    result['unreadable_descriptors'] += 1
        if start_time(proc) != expected_start:
            result.update(available=False, apparent_bytes=None, allocated_bytes=None,
                          unique_files=None, deleted_open_files=None,
                          reason='process-identity-changed')
            return result
        result['complete'] = not (result['fd_limit_reached'] or result['scan_budget_exhausted']
                                  or result['descriptor_races'] or result['unreadable_descriptors'])
        if not result['complete']:
            result['reason'] = 'bounded-or-raced-observation'
    except (OSError, ValueError, IndexError):
        # Error strings can include paths. Report only the fixed classification.
        result.update(available=False, complete=False, apparent_bytes=None, allocated_bytes=None,
                      unique_files=None, deleted_open_files=None, reason='proc-unavailable')
    finally:
        for handle in reversed(handles):
            os.close(handle)
        result['scan_seconds'] = time.perf_counter() - started
        result['totals_are_lower_bounds'] = result['available'] and not result['complete']
    return result


class Resources:
    """Bounded-memory sampler. Metrics stay separate for server, worker, harness."""
    def __init__(self, processes, interval):
        self.processes, self.interval = processes, interval
        self.before = {name: process_usage(pid) for name, pid in processes.items()}
        self.latest = dict(self.before)
        self.peaks, self.samples = {}, 0
        self.started = time.perf_counter()
        self.temp_before, self.temp_stats = {}, {}
        for name, pid in processes.items():
            if name in ('server', 'catalog_worker'):
                value = sqlite_temp_usage(pid, (self.before[name] or {}).get('start_time_ticks'))
                self.temp_before[name] = value
                self._record_temp(name, value)
        self.stop = threading.Event()
        self.thread = threading.Thread(target=self._sample, daemon=True)
        self.thread.start()

    def _record_temp(self, name, value):
        row = self.temp_stats.setdefault(name, {'samples': 0, 'incomplete_samples': 0,
                                               'unavailable_samples': 0,
                                               'sampled_peak_apparent_bytes': None,
                                               'sampled_peak_allocated_bytes': None,
                                               'sampling_seconds': 0.0})
        row['samples'] += 1
        row['incomplete_samples'] += int(not value['complete'])
        row['unavailable_samples'] += int(not value['available'])
        row['sampling_seconds'] += value['scan_seconds']
        if value['available']:
            for kind in ('apparent', 'allocated'):
                key = f'sampled_peak_{kind}_bytes'
                row[key] = max(row[key] or 0, value[f'{kind}_bytes'])

    def _sample(self):
        while True:
            for name, pid in self.processes.items():
                value = process_usage(pid)
                if value:
                    self.latest[name] = value
                    self.peaks[name] = max(self.peaks.get(name, 0), value.get('rss_bytes') or 0)
                if name in self.temp_before:
                    temporary = sqlite_temp_usage(pid, (self.before[name] or {}).get('start_time_ticks'))
                    self._record_temp(name, temporary)
            self.samples += 1
            if self.stop.wait(self.interval):
                return

    def finish(self):
        self.stop.set()
        self.thread.join(timeout=5)
        elapsed = time.perf_counter() - self.started
        result = {'elapsed_seconds': elapsed, 'rss_samples': self.samples,
                  'tick_hz': os.sysconf('SC_CLK_TCK'),
                  'sampler_stopped': not self.thread.is_alive(), 'processes': {}}
        for name, pid in self.processes.items():
            temporary = None
            if name in self.temp_before:
                after_temp = sqlite_temp_usage(pid, (self.before[name] or {}).get('start_time_ticks'))
                self._record_temp(name, after_temp)
                temporary = {**self.temp_stats[name], 'before': self.temp_before[name],
                             'after': after_temp, 'detection': 'SQLite temporary prefix in owned process FDs; no filenames recorded',
                             'allocation_unit_bytes': 512, 'deduplication': 'device/inode per sample',
                             'non_atomic_sample': True}
            before = self.before[name]
            after = process_usage(pid) or self.latest.get(name)
            if not before or not after:
                result['processes'][name] = {'available': False}
                if temporary is not None:
                    result['processes'][name]['sqlite_temporary_files'] = temporary
                continue
            row = {'available': True, 'rss_bytes_before': before['rss_bytes'],
                   'rss_bytes_after': after['rss_bytes'],
                   'sampled_peak_rss_bytes': max(self.peaks.get(name, 0), after['rss_bytes'] or 0),
                   'lifetime_peak_rss_bytes_after': after['lifetime_peak_rss_bytes']}
            for key in ('cpu_seconds', 'minor_faults', 'major_faults'):
                row[key] = after[key] - before[key]
            row['cpu_percent_of_one_core'] = 100 * row['cpu_seconds'] / elapsed if elapsed else 0
            row['io_delta'] = {key: after['io'][key] - value
                               for key, value in before['io'].items() if key in after['io']}
            if temporary is not None:
                row['sqlite_temporary_files'] = temporary
            result['processes'][name] = row
        return result


class Client:
    """Direct loopback only: urllib proxy settings cannot change the destination."""
    def __init__(self, port, timeout, headers=None):
        self.port, self.timeout = port, timeout
        self.headers = dict(headers or {})
        self.connection = http.client.HTTPConnection('127.0.0.1', port, timeout=timeout)

    def close(self):
        self.connection.close()

    def request(self, method, path, value=None):
        headers = dict(self.headers)
        body = None
        if value is not None:
            body = json.dumps(value, separators=(',', ':')).encode()
            headers['Content-Type'] = 'application/json'
        started = time.perf_counter()
        self.connection.request(method, path, body, headers)
        response = self.connection.getresponse()
        raw = response.read(MAX_RESPONSE + 1)
        duration = (time.perf_counter() - started) * 1000
        require(len(raw) <= MAX_RESPONSE, 'HTTP response exceeded benchmark limit')
        try:
            document = json.loads(raw)
        except ValueError:
            document = None
        return response.status, document, duration, len(raw), response.getheaders()

    def expect(self, method, path, value=None, status=200):
        response = self.request(method, path, value)
        code = ((response[1] or {}).get('error') or {}).get('code', '') if isinstance(response[1], dict) else ''
        require(response[0] == status,
                f'{method} {path.split("?")[0]} returned {response[0]}, expected {status}; code={code}')
        require(isinstance(response[1], dict), 'HTTP JSON object expected')
        return response

    def login(self):
        _, value, _, _, headers = self.expect('POST', '/api/v2/login',
                                             {'username': USER, 'password': PASSWORD})
        cookies = '; '.join(value.split(';', 1)[0] for name, value in headers
                            if name.lower() == 'set-cookie')
        require(cookies and value.get('csrf'), 'login did not issue browser credentials')
        self.headers.update(Cookie=cookies, **{'X-CSRF-Token': value['csrf']})


def file_name(index):
    # Stable, index-addressable names permit streaming duplicate/missing checks
    # without a million-entry Python dictionary or probabilistic sampling.
    mixed = ((index + SEED) * 0x9E3779B97F4A7C15) & ((1 << 64) - 1)
    suffix = '-자료' if index % 31 == 0 else ''
    if index % 257 == 0:
        suffix += '-' + 'longname' * 12
    return f'file-{index:08d}-{mixed:016x}{suffix}.bin'


def relative_file(index, flat):
    if index < flat:
        return 'flat/' + file_name(index)
    leaf = (index - flat) // 500
    branch = leaf // 32
    name = f'branch-{branch:05d}' + ('-분류' if branch % 17 == 0 else '')
    return f'tree/{name}/leaf-{leaf:06d}/' + file_name(index)


def filesystem_state(path):
    state = os.statvfs(path)
    result = {'free_bytes': state.f_bavail * state.f_frsize,
              'free_inodes': state.f_favail if state.f_files else None,
              'device': os.stat(path).st_dev}
    try:
        choices = []
        for line in Path('/proc/self/mountinfo').read_text().splitlines():
            fields = line.split()
            marker = fields.index('-')
            mount = re.sub(r'\\([0-7]{3})', lambda m: chr(int(m[1], 8)), fields[4])
            if path.is_relative_to(Path(mount)):
                choices.append((len(mount), fields[marker + 1], fields[5]))
        if choices:
            _, result['filesystem_type'], result['mount_options'] = max(choices)
    except (OSError, ValueError):
        pass
    return result


class Fixture:
    def __init__(self, args, directory, evidence):
        self.args, self.directory, self.evidence = args, directory, evidence
        self.binary = directory / 'candidate-server'
        shutil.copyfile(args.binary, self.binary)
        self.binary.chmod(0o500)
        self.root = directory / 'data'
        self.root.mkdir(mode=0o700)
        self.database = self.root / '.shnas.db'
        self.home = self.root / 'homes' / USER
        temporary = directory / 'tmp'
        temporary.mkdir(mode=0o700)
        self.port = free_port()
        self.environment = {
            'PATH': '/usr/bin:/bin', 'LANG': 'C.UTF-8', 'LC_ALL': 'C.UTF-8', 'TZ': 'UTC',
            'TMPDIR': str(temporary), 'NAS_ROOT': str(self.root), 'NAS_DB': str(self.database),
            'NAS_STATIC': str(args.web), 'NAS_HOST': '127.0.0.1', 'NAS_PORT': str(self.port),
            'NAS_SECRET': secrets.token_urlsafe(48), 'NAS_BOOTSTRAP_TOKEN': secrets.token_urlsafe(32),
            'NAS_TOTAL_QUOTA_BYTES': '0', 'NAS_CONTROL_CACHE_TTL': '1',
        }
        self.processes, self.logs, self.clients = {}, {}, []
        self.serial, self.last_monitor = 0, 0.0
        self.deadline = time.monotonic() + args.timeout
        self.token = ''
        evidence.value['binary_sha256'] = digest(self.binary)
        evidence.value['environment_keys'] = sorted(self.environment)
        evidence.value['explicit_overrides'] = {
            'NAS_TOTAL_QUOTA_BYTES': '0 (private read-only workload; no quota-admission claim)',
            'NAS_CONTROL_CACHE_TTL': '1 (telemetry cache only; probes wait beyond its TTL)',
        }

    def check(self):
        require(time.monotonic() < self.deadline, 'overall benchmark deadline exceeded')
        state = filesystem_state(self.directory)
        require(state['free_bytes'] >= self.args.reserve_gib * GIB, 'private benchmark stopped at free-space reserve')
        if state['free_inodes'] is not None:
            require(state['free_inodes'] >= 1024, 'private benchmark stopped at inode reserve')
        for name, process in self.processes.items():
            require(process.poll() is None, f'owned {name} process exited unexpectedly ({process.returncode})')

    def pids(self):
        return {**{name: process.pid for name, process in self.processes.items()}, 'harness': os.getpid()}

    @contextlib.contextmanager
    def measure(self, name, destination=None):
        row = {'name': name}
        recorder = Resources(self.pids(), self.args.sample_interval)
        try:
            yield row
        finally:
            row['resources'] = recorder.finish()
            (destination if destination is not None else self.evidence.value['phases']).append(row)
            self.evidence.save()

    def connect(self, token=False):
        headers = {'Authorization': 'Bearer ' + self.token} if token else None
        client = Client(self.port, self.args.request_timeout, headers)
        self.clients.append(client)
        return client

    def start(self, name, command):
        require(name not in self.processes, 'duplicate owned process')
        self.serial += 1
        log_name = f'{self.serial:02d}-{name}.log'
        log = (self.directory / log_name).open('xb')
        process = subprocess.Popen([str(self.binary), command], cwd=self.directory,
                                   env=self.environment, stdin=subprocess.DEVNULL,
                                   stdout=log, stderr=log, start_new_session=True)
        self.processes[name], self.logs[name] = process, (log, log_name)
        if name == 'server':
            probe = self.connect()
            try:
                ready_by = min(self.deadline, time.monotonic() + 90)
                while time.monotonic() < ready_by:
                    self.check()
                    try:
                        if probe.request('GET', '/api/health')[0] == 200:
                            require(process.poll() is None, 'owned server exited during startup')
                            return
                    except (OSError, http.client.HTTPException):
                        probe.close()
                    time.sleep(.1)
                raise RuntimeError('private server startup deadline exceeded')
            finally:
                probe.close()

    def stop(self, name):
        process = self.processes.pop(name, None)
        if process is None:
            return
        if process.poll() is None:
            with contextlib.suppress(ProcessLookupError):
                os.killpg(process.pid, signal.SIGTERM)
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(process.pid, signal.SIGKILL)
                process.wait(timeout=5)
        log, _ = self.logs.pop(name)
        log.close()

    def stop_all(self):
        for client in self.clients:
            client.close()
        for name in list(self.processes):
            self.stop(name)

    def initialize(self):
        # Migration is the candidate's production entrypoint; only the synthetic
        # account is seeded directly, never catalog, sync, cursor, or lease rows.
        result = subprocess.run([str(self.binary), 'migrate'], env=self.environment, cwd=self.directory,
                                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                timeout=90, text=True)
        require(result.returncode == 0, 'candidate migration failed: ' + safe_error(result.stderr))
        self.evidence.value['runtime'] = json.loads(result.stdout)
        with sqlite3.connect(self.database, timeout=30) as connection:
            connection.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'");connection.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,must_change_password) VALUES(?,?,'admin',?,0,'active',?,0)",
                               (USER, USER, verifier(), int(time.time())))
        self.home.mkdir(parents=True, mode=0o700)
        (self.root / 'shared').mkdir(mode=0o700)

    def seed(self):
        state = filesystem_state(self.directory)
        estimated = self.args.files * 4096
        require(state['free_bytes'] >= estimated + self.args.reserve_gib * GIB,
                'insufficient estimated metadata/SQLite headroom for requested real files')
        if state['free_inodes'] is not None:
            require(state['free_inodes'] >= self.args.files + math.ceil(self.args.files / 400) + 4096,
                    'insufficient free inodes for requested real files')
        self.evidence.value['filesystem_before'] = state
        self.evidence.value['dataset_headroom_estimate_bytes'] = estimated
        started, last_report = time.perf_counter(), time.monotonic()
        shape = hashlib.sha256()
        parent = None
        directories = 0
        for index in range(self.args.files):
            relative = relative_file(index, self.args.flat_files)
            path = self.home / relative
            if path.parent != parent:
                path.parent.mkdir(parents=True, exist_ok=True)
                parent = path.parent
                directories += 1
            descriptor = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_CLOEXEC, 0o600)
            os.close(descriptor)
            shape.update(relative.encode() + b'\0')
            if index % 4096 == 0:
                self.check()
                if time.monotonic() - last_report >= 10:
                    emit('seeding', created=index + 1, expected=self.args.files)
                    last_report = time.monotonic()
        self.evidence.value['dataset'] = {
            'files_created': self.args.files, 'flat_files': self.args.flat_files,
            'distributed_files': self.args.files - self.args.flat_files,
            'leaf_directories': directories, 'bytes_per_file': 0, 'logical_content_bytes': 0,
            'name_and_path_sha256': shape.hexdigest(), 'name_seed': SEED,
            'creation_order': 'ascending stable index', 'files_per_distributed_leaf': 500,
            'unicode_names': True, 'long_names': True,
            'creation_seconds': time.perf_counter() - started,
        }

    def readonly(self):
        return sqlite3.connect('file:' + urllib.parse.quote(str(self.database), safe='/') + '?mode=ro',
                               uri=True, timeout=2)

    def state(self):
        with contextlib.closing(self.readonly()) as connection:
            catalog = connection.execute('SELECT generation,change_seq,dirty,full_required,last_scan FROM catalog_state WHERE namespace=?', (NAMESPACE,)).fetchone()
            sync = connection.execute('SELECT initialized,max_seq FROM sync_namespace_state WHERE namespace=?', (NAMESPACE,)).fetchone()
            dirty = connection.execute('SELECT EXISTS(SELECT 1 FROM sync_projection_dirty WHERE namespace=?)', (NAMESPACE,)).fetchone()[0]
            usage = connection.execute("SELECT EXISTS(SELECT 1 FROM core_jobs WHERE kind='quota.observe' AND state IN ('queued','running','retry'))").fetchone()[0]
            directory = connection.execute("SELECT generation,last_scan,observed_seq,item_count FROM catalog_directories WHERE namespace=? AND path='flat'", (NAMESPACE,)).fetchone()
            watcher = connection.execute('SELECT watch_state,watch_error FROM catalog_state WHERE namespace=?', (NAMESPACE,)).fetchone()
        return {'catalog': catalog, 'sync': sync, 'projection_pending': bool(dirty), 'usage_pending': bool(usage),
                'flat_directory': directory, 'watcher': watcher}

    def settled(self):
        deadline = min(self.deadline, time.monotonic() + self.args.prepare_timeout)
        last_report = 0.0
        while time.monotonic() < deadline:
            self.check()
            try:
                state = self.state()
            except sqlite3.OperationalError as error:
                if 'locked' not in str(error).lower():
                    raise
                state = {'waiting_for_sqlite_writer': True}
            catalog, sync = state.get('catalog'), state.get('sync')
            if (catalog and catalog[2:4] == (0, 0) and catalog[4] > 0 and sync and sync[0] == 1
                    and not state.get('projection_pending') and not state.get('usage_pending')):
                return state
            if time.monotonic() - last_report >= 10:
                emit('indexing', state=state)
                last_report = time.monotonic()
            time.sleep(1)
        raise RuntimeError('continuous worker did not settle within preparation deadline')

    def verify_counts(self):
        with self.readonly() as connection:
            catalog = connection.execute('SELECT count(*) FROM file_catalog WHERE namespace=? AND directory=0 AND deleted=0 AND content_pending=0', (NAMESPACE,)).fetchone()[0]
            objects = connection.execute('SELECT count(*) FROM sync_namespace_objects WHERE namespace=? AND deleted=0', (NAMESPACE,)).fetchone()[0]
            db_pages = connection.execute('PRAGMA page_count').fetchone()[0]
            page_size = connection.execute('PRAGMA page_size').fetchone()[0]
        require(catalog == self.args.files and objects == self.args.files,
                f'candidate catalog/projection cardinality mismatch: catalog={catalog}, sync={objects}')
        return {'catalog_files': catalog, 'sync_objects': objects, 'database_page_bytes': db_pages * page_size,
                'wal_file_bytes': self.database.with_name(self.database.name + '-wal').stat().st_size
                if self.database.with_name(self.database.name + '-wal').exists() else 0}

    def monitor(self, browser):
        wait = 1.05 - (time.monotonic() - self.last_monitor)
        if wait > 0:
            time.sleep(wait)
        value = browser.expect('GET', '/api/v2/admin/monitor')[1]
        self.last_monitor = time.monotonic()
        require(isinstance(value.get('performance'), dict), 'performance counters unavailable')
        return value['performance']


def list_path(args, cursor=''):
    query = {'scope': 'home', 'path': 'flat', 'paged': 1, 'limit': args.page_size, 'sort': 'name'}
    if cursor:
        query['cursor'] = cursor
    return '/api/v2/files/list?' + urllib.parse.urlencode(query)


def validate_listing(document, args, start):
    require(document.get('total') == args.flat_files, 'flat folder total mismatch')
    items = document.get('items')
    require(isinstance(items, list) and len(items) == min(args.page_size, args.flat_files - start),
            'flat folder page length mismatch')
    for index, item in enumerate(items, start):
        require(item.get('path') == relative_file(index, args.flat_files)
                and item.get('directory') is False and item.get('size') == 0,
                'listing is missing, duplicate, out of order, or not the seeded file')


def sync_path(cursor, page=1000):
    return '/api/v2/sync/changes?' + urllib.parse.urlencode(
        {'v': 2, 'scope': 'home', 'cursor': cursor, 'limit': page, 'path': ''})


def bootstrap(fixture, client):
    args = fixture.args
    # The initial feed is retained event history, not a unique live-file list.
    # Startup repair may have observed the same object more than once. Replay
    # complete versions in a separate client DB, then compare its exact final
    # state with the private server projection. No server rows are written.
    replay_path = fixture.directory / 'bootstrap-client.sqlite'
    with replay_path.open('xb') as file:
        os.fchmod(file.fileno(), 0o600)
    cursor, checkpoint, previous, events, pages = '', None, 0, 0, 0
    latencies, kinds = [], Counter()
    started = time.monotonic()
    namespace_tag = hashlib.sha256(NAMESPACE.encode()).hexdigest()[:32]

    def number(value, signed=False):
        pattern = r'0|-?[1-9][0-9]*' if signed else r'0|[1-9][0-9]*'
        require(isinstance(value, str) and re.fullmatch(pattern, value), 'noncanonical bootstrap integer')
        parsed = int(value)
        require(-(1 << 63) <= parsed < (1 << 63), 'bootstrap integer outside signed 64-bit range')
        return parsed

    def raw_id(value):
        require(isinstance(value, str) and len(value) <= 256, 'invalid bootstrap file ID')
        parts = value.split('.')
        require(len(parts) == 3 and parts[:2] == ['sf2', namespace_tag], 'wrong namespace in bootstrap file ID')
        require(re.fullmatch(r'[A-Za-z0-9_-]+', parts[2]), 'noncanonical bootstrap file ID')
        decoded = base64.urlsafe_b64decode(parts[2] + '=' * (-len(parts[2]) % 4))
        require(base64.urlsafe_b64encode(decoded).decode().rstrip('=') == parts[2]
                and re.fullmatch(rb'[A-Za-z0-9_-]{1,64}', decoded), 'invalid bootstrap object identity')
        return decoded.decode('ascii')

    with contextlib.closing(sqlite3.connect(replay_path)) as replay:
        replay.execute('PRAGMA cache_size=-8192')
        replay.execute('CREATE TABLE replay(corpus_index INTEGER PRIMARY KEY, file_id TEXT NOT NULL UNIQUE, revision INTEGER NOT NULL, last_seq INTEGER NOT NULL, mtime_ns INTEGER NOT NULL, ctime_ns INTEGER NOT NULL)')
        while True:
            fixture.check()
            _, page, elapsed, _, _ = client.expect('GET', sync_path(cursor))
            latencies.append(elapsed)
            require(page.get('v') == 2 and page.get('scope') == 'home'
                    and page.get('bootstrap') is True and page.get('pending_observation') is False,
                    'bootstrap began before stable production projection or used wrong protocol')
            maximum = number(page.get('checkpoint'))
            if checkpoint is None:
                checkpoint = page['checkpoint']
            require(page['checkpoint'] == checkpoint, 'bootstrap checkpoint changed between pages')
            items = page.get('items')
            require(isinstance(items, list) and len(items) <= 1000, 'invalid bootstrap page size')
            with replay:
                for item in items:
                    require(item.get('v') == 2 and item.get('scope') == 'home'
                            and item.get('kind') in ('create', 'update') and item.get('size') == '0'
                            and item.get('old_path') is None,
                            'unexpected mutation in the unchanged bootstrap corpus')
                    sequence, revision = number(item.get('seq')), number(item.get('revision'))
                    require(previous < sequence <= maximum and revision >= 1,
                            'duplicate, reordered, or out-of-checkpoint bootstrap version')
                    previous = sequence
                    path = item.get('path')
                    require(isinstance(path, str), 'bootstrap path is not a string')
                    match = re.match(r'file-([0-9]{8})-', path.rsplit('/', 1)[-1])
                    require(match, 'bootstrap returned an unknown fixture name')
                    index = int(match[1])
                    require(0 <= index < args.files and path == relative_file(index, args.flat_files),
                            'bootstrap returned a path outside the deterministic corpus')
                    identity = raw_id(item.get('file_id'))
                    old = replay.execute('SELECT file_id,revision FROM replay WHERE corpus_index=?', (index,)).fetchone()
                    require(old is None or (old[0] == identity and old[1] < revision),
                            'bootstrap changed a stable file identity or replayed a non-increasing revision')
                    replay.execute('INSERT INTO replay VALUES(?,?,?,?,?,?) ON CONFLICT(corpus_index) DO UPDATE SET revision=excluded.revision,last_seq=excluded.last_seq,mtime_ns=excluded.mtime_ns,ctime_ns=excluded.ctime_ns',
                                   (index, identity, revision, sequence,
                                    number(item.get('mtime_ns'), True), number(item.get('ctime_ns'), True)))
                    events += 1
                    kinds[item['kind']] += 1
            pages += 1
            # Every retained event has a strictly positive sequence at most the
            # fixed checkpoint. This bounds replay without equating history
            # length with live object count or opening additional bootstraps.
            require(pages <= math.ceil(maximum / 1000) + 1, 'bootstrap page bound exceeded')
            cursor = page.get('cursor', '')
            require(isinstance(cursor, str) and cursor.startswith('sc2.'), 'v2 opaque cursor missing')
            require(type(page.get('has_more')) is bool, 'missing bootstrap completion state')
            if page['has_more'] is False:
                require(page.get('bootstrap_complete') is True, 'bootstrap did not complete')
                break
            require(len(items) == 1000 and page.get('bootstrap_complete') is False,
                    'bootstrap made no complete-page progress')
            if pages % 50 == 0:
                emit('bootstrap', events=events, pages=pages, expected_live_files=args.files)
        count, first, last = replay.execute('SELECT count(*),min(corpus_index),max(corpus_index) FROM replay').fetchone()
        require(count == args.files and first == 0 and last == args.files - 1,
                f'bootstrap live state incomplete: {count}/{args.files}')
        # The fixture names have the same order by numeric index and binary
        # path. Stream both sorted states without a million-row Python map.
        with contextlib.closing(fixture.readonly()) as observed:
            observed.execute('BEGIN')
            maximum = observed.execute('SELECT max_seq FROM sync_namespace_state WHERE namespace=?', (NAMESPACE,)).fetchone()
            require(maximum == (int(checkpoint),), 'projection changed after the fixed bootstrap checkpoint')
            projection = observed.execute('SELECT path,file_id,revision,size,mtime_ns,ctime_ns,last_seq FROM sync_namespace_objects WHERE namespace=? AND deleted=0 ORDER BY path', (NAMESPACE,))
            for index, identity, revision, sequence, mtime, ctime in replay.execute('SELECT * FROM replay ORDER BY corpus_index'):
                expected = (relative_file(index, args.flat_files), identity, revision, 0, mtime, ctime, sequence)
                require(projection.fetchone() == expected, 'HTTP bootstrap replay differs from the private current projection')
                if index % 4096 == 0:
                    fixture.check()
            require(projection.fetchone() is None, 'server projection has an unexpected extra live file')
        return cursor, checkpoint, {'files': count, 'events': events, 'event_kinds': dict(kinds), 'pages': pages,
                                   'elapsed_seconds': time.monotonic() - started,
                                   'page_latency_ms': latency_summary(latencies),
                                   'final_state_verified_against_private_projection': True,
                                   'client_replay': 'separate bounded-cache SQLite state; preparation only',
                                   'client_replay_database_bytes': replay_path.stat().st_size}


def listing_cursors(fixture, browser):
    args = fixture.args
    cursor, position, next_cursor, deep_cursor, deep_position = '', 0, None, None, None
    pages, generations = 0, set()
    while position < args.flat_files:
        fixture.check()
        incoming = cursor
        page = browser.expect('GET', list_path(args, incoming))[1]
        validate_listing(page, args, position)
        generations.add(page.get('catalog_generation'))
        if position > 0:
            deep_cursor, deep_position = incoming, position
        position += len(page['items'])
        pages += 1
        cursor = page.get('next_cursor')
        if pages == 1:
            next_cursor = cursor
        if not cursor:
            require(position == args.flat_files, 'listing cursor ended before all actual flat files')
            break
        require(cursor.startswith('c2.') and cursor != incoming, 'invalid or repeating listing cursor')
    require(next_cursor and deep_cursor, 'flat corpus needs at least two pages for cursor workloads')
    require(len(generations) == 1, 'flat cursor walk crossed catalog generations')
    return next_cursor, deep_cursor, deep_position, {'files': position, 'pages': pages,
                                                    'deep_page_offset': deep_position,
                                                    'catalog_generation': next(iter(generations))}


def listing_cursor_diagnostic(fixture, cursor):
    # Read our own issued cursor for evidence only. Never change, regenerate,
    # retry, or bypass its MAC or generation when a request is refused.
    result = {'sha256': hashlib.sha256(cursor.encode()).hexdigest()}
    try:
        prefix, payload, signature = cursor.split('.')
        require(prefix == 'c2', 'unexpected cursor protocol')
        decoded = json.loads(base64.urlsafe_b64decode(payload + '=' * (-len(payload) % 4)))
        supplied = base64.urlsafe_b64decode(signature + '=' * (-len(signature) % 4))
        expected = hmac.new(fixture.environment['NAS_SECRET'].encode(),
                            b'shnas/list-cursor/v2\0' + payload.encode(), hashlib.sha256).digest()
        result.update(generation=decoded.get('generation'), offset=decoded.get('offset'),
                      signature_matches_unchanged_fixture_secret=hmac.compare_digest(supplied, expected))
    except Exception:
        result['diagnostic_decode_failed'] = True
    return result


def counters(value):
    return {section: {name: number for name, number in value.get(section, {}).items()
                      if isinstance(number, (int, float)) and not isinstance(number, bool)}
            for section in ('db', 'catalog', 'content_hash', 'quota', 'jobs', 'buffers')}


def workload(fixture, browser, name, path, headers, validate, count, concurrency, round_number):
    # Warm up before telemetry and timing; normal 3-second directory TTL is not
    # extended. Expiry scans during a sustained run remain in measured samples.
    query = urllib.parse.parse_qs(urllib.parse.urlsplit(path).query)
    issued_cursor = query.get('cursor', [''])[0]
    if issued_cursor.startswith('c2.'):
        fixture.evidence.value.setdefault('cursor_preparations', []).append({
            'workload': name, 'round': round_number,
            'issued': listing_cursor_diagnostic(fixture, issued_cursor),
            'current_state': fixture.state(),
        })
        fixture.evidence.save()
    warm = Client(fixture.port, fixture.args.request_timeout, headers)
    try:
        validate(warm.expect('GET', path)[1])
    finally:
        warm.close()
    before = counters(fixture.monitor(browser))
    before_state = fixture.state()
    fixture.check()
    records = []
    with fixture.measure(name, fixture.evidence.value['workloads']) as row:
        row.update(round=round_number, concurrency=concurrency, requests_requested=count)
        def worker(worker_number):
            connection = Client(fixture.port, fixture.args.request_timeout, headers)
            observations = []
            try:
                for index in range(count // concurrency + (worker_number < count % concurrency)):
                    if index % 16 == 0:
                        fixture.check()
                    sample = {'status': 0, 'bytes': 0, 'error': None}
                    sample['connection_opened'] = connection.connection.sock is None
                    started = time.perf_counter()
                    try:
                        status, document, elapsed, size, _ = connection.request('GET', path)
                        sample.update(status=status, bytes=size, latency_ms=elapsed)
                        require(status == 200, f'HTTP status {status}')
                        require(isinstance(document, dict), 'HTTP response was not a JSON object')
                        validate(document)
                    except Exception as error:
                        sample.setdefault('latency_ms', (time.perf_counter() - started) * 1000)
                        sample['error'] = safe_error(error)
                        connection.close()
                    observations.append(sample)
            finally:
                connection.close()
            return observations
        with concurrent.futures.ThreadPoolExecutor(max_workers=concurrency) as pool:
            for result in pool.map(worker, range(concurrency)):
                records.extend(result)
        values = [record['latency_ms'] for record in records]
        row.update(requests_completed=len(records), statuses=dict(Counter(str(r['status']) for r in records)),
                   errors=sum(record['error'] is not None for record in records),
                   connections_opened=sum(record['connection_opened'] for record in records),
                   response_bytes=sum(record['bytes'] for record in records),
                   latency_ms=latency_summary(values), latency_samples_ms=values,
                   error_samples=[record['error'] for record in records if record['error']][:8])
    after = counters(fixture.monitor(browser))
    row['server_counter_delta'] = {section: {key: after[section][key] - value
                                            for key, value in values.items() if key in after[section]}
                                   for section, values in before.items()}
    row['server_counter_scope'] = 'server process only; includes surrounding monitor probes, never worker counters'
    row['catalog_state_before'], row['catalog_state_after'] = before_state, fixture.state()
    row['requests_per_second'] = len(records) / row['resources']['elapsed_seconds']
    row['passed'] = row['errors'] == 0 and len(records) == count
    fixture.evidence.save()
    emit('workload', name=name, round=round_number, passed=row['passed'],
         p50_ms=row['latency_ms']['p50'], p95_ms=row['latency_ms']['p95'], p99_ms=row['latency_ms']['p99'])
    require(row['passed'], f'{name} had failed or missing measured requests')
    fixture.check()


def run(fixture):
    args, evidence = fixture.args, fixture.evidence
    evidence.phase('initialize-private-schema-and-account')
    fixture.initialize()
    evidence.phase('create-real-synthetic-files')
    with fixture.measure('file-creation'):
        fixture.seed()
    fixture.start('server', 'server')
    browser = fixture.connect()
    browser.login()
    token = browser.expect('POST', '/api/v2/sync/tokens',
                           {'v': 2, 'scope': 'home', 'name': 'Private catalog benchmark', 'ttl_days': 1}, status=201)[1]
    fixture.token = token['token']
    require(fixture.token.startswith('st2.'), 'candidate did not issue a v2 scoped token')
    sync = fixture.connect(token=True)
    fixture.monitor(browser)  # Prime durable usage observation before the worker settles.
    evidence.phase('first-unindexed-folder-request')
    with fixture.measure('first-unindexed-folder-request') as row:
        response = browser.expect('GET', list_path(args))
        validate_listing(response[1], args, 0)
        row['latency_ms'] = response[2]
        row['cache_condition'] = 'no catalog rows for folder; OS cache heated by creation; single sample'
    evidence.phase('production-worker-initial-scan-and-full-projection')
    fixture.start('catalog_worker', 'catalog-worker')
    with fixture.measure('worker-initialization-and-projection') as row:
        row['settled'] = fixture.settled()
        row['verified_counts'] = fixture.verify_counts()
    evidence.phase('complete-real-v2-bootstrap')
    with fixture.measure('v2-bootstrap') as row:
        sync_cursor, checkpoint, result = bootstrap(fixture, sync)
        row.update(result)
    evidence.phase('verify-entire-flat-folder-cursor-walk')
    with fixture.measure('flat-folder-cursor-walk') as row:
        next_cursor, deep_cursor, deep_position, result = listing_cursors(fixture, browser)
        row.update(result)
    def unchanged(document):
        require(document.get('v') == 2 and document.get('scope') == 'home'
                and document.get('checkpoint') == checkpoint and document.get('items') == []
                and document.get('has_more') is False and document.get('bootstrap') is False
                and document.get('pending_observation') is False
                and document.get('cursor', '').startswith('sc2.'), 'unchanged v2 sync response changed or was incomplete')
    for repetition in range(1, args.repetitions + 1):
        evidence.phase(f'repeated-request-round-{repetition}')
        for client in fixture.clients:
            client.close()
        fixture.stop('server')
        fixture.start('server', 'server')
        browser = fixture.connect()
        browser.login()
        fixture.monitor(browser)
        with fixture.measure('first-listing-after-server-restart', evidence.value['first_after_restart']) as row:
            response = browser.expect('GET', list_path(args))
            validate_listing(response[1], args, 0)
            row.update(round=repetition, latency_ms=response[2],
                       cache_condition='persistent catalog; server restarted and authenticated; OS/SQLite cache uncontrolled')
        bearer = {'Authorization': 'Bearer ' + fixture.token}
        cases = [
            ('list-first-c1', list_path(args), browser.headers, lambda d: validate_listing(d, args, 0), 1),
            (f'list-first-c{args.concurrency}', list_path(args), browser.headers, lambda d: validate_listing(d, args, 0), args.concurrency),
            (f'list-next-c{args.concurrency}', list_path(args, next_cursor), browser.headers,
             lambda d: validate_listing(d, args, args.page_size), args.concurrency),
            (f'list-deep-c{args.concurrency}', list_path(args, deep_cursor), browser.headers,
             lambda d: validate_listing(d, args, deep_position), args.concurrency),
            ('sync-unchanged-c1', sync_path(sync_cursor), bearer, unchanged, 1),
            (f'sync-unchanged-c{args.concurrency}', sync_path(sync_cursor), bearer, unchanged, args.concurrency),
        ]
        for name, path, headers, validate, concurrency in cases:
            workload(fixture, browser, name, path, headers, validate, args.requests, concurrency, repetition)
    summary = {}
    for row in evidence.value['workloads']:
        summary.setdefault(row['name'], []).extend(row['latency_samples_ms'])
    evidence.value['summary_latency_ms'] = {name: latency_summary(values) for name, values in summary.items()}
    evidence.value['first_after_restart_latency_ms'] = latency_summary([row['latency_ms'] for row in evidence.value['first_after_restart']])
    evidence.value['final_verified_counts'] = fixture.verify_counts()
    evidence.value['filesystem_after_workload'] = filesystem_state(fixture.directory)
    evidence.value['scale_contract_satisfied'] = args.files >= 1_000_000 and args.flat_files >= 100_000
    evidence.value['plan_listing_conditions_satisfied'] = args.flat_files >= 100_000 and args.page_size == 100 and args.concurrency == 8 and args.repetitions >= 5
    # Functional success and latency targets are separate fields. Small smoke
    # data must never earn the million-file target merely by returning quickly.
    targets = {}
    eligible = evidence.value['plan_listing_conditions_satisfied'] and evidence.value['scale_contract_satisfied']
    for name in ('list-first-c8', 'list-next-c8', 'list-deep-c8', 'sync-unchanged-c1', 'sync-unchanged-c8'):
        rows = [row for row in evidence.value['workloads'] if row['name'] == name]
        worst = max((row['latency_ms']['p95'] for row in rows), default=None)
        targets[name] = {'p95_target_ms': 200, 'worst_round_p95_ms': worst,
                         'eligible_scale_and_rounds': eligible,
                         'met': (worst is not None and worst <= 200) if eligible else None}
    evidence.value['latency_targets'] = targets
    evidence.value['instrumentation_checks'] = {
        'unchanged_sync_server_scope_scans': sum(row['server_counter_delta']['catalog'].get('scope_scans', 0)
                                                for row in evidence.value['workloads'] if row['name'].startswith('sync-unchanged')),
        'worker_scope_scan_counter_available': False,
        'per_request_stat_syscall_counter_available': False,
        'worker_activity_evidence': 'separate worker CPU/RSS/I/O and catalog generation before/after',
    }
    evidence.value['passed'] = True


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--web', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--files', type=int, default=1_000_000, help='total real files, including the flat folder')
    parser.add_argument('--flat-files', type=int, help='default: min(100000, files // 10)')
    parser.add_argument('--repetitions', type=int, default=5, help='request rounds on the same corpus; server restarts between rounds')
    parser.add_argument('--requests', type=int, default=200, help='measured requests per workload per round')
    parser.add_argument('--concurrency', type=int, default=8)
    parser.add_argument('--page-size', type=int, default=100)
    parser.add_argument('--label', default='candidate')
    parser.add_argument('--work-dir', type=Path, help='parent of a new private work directory; default: output parent')
    parser.add_argument('--keep-work', action='store_true', help='retain only this new private synthetic workspace')
    parser.add_argument('--timeout', type=float, default=7200)
    parser.add_argument('--prepare-timeout', type=float, default=3600)
    parser.add_argument('--request-timeout', type=float, default=120)
    parser.add_argument('--sample-interval', type=float, default=.1)
    parser.add_argument('--reserve-gib', type=float, default=1, help='stop at this remaining free-space reserve')
    args = parser.parse_args()
    args.flat_files = min(100_000, args.files // 10) if args.flat_files is None else args.flat_files
    if not (200 <= args.files <= 2_000_000 and args.page_size < args.flat_files < args.files):
        parser.error('need 200..2000000 files, with page-size < flat-files < total files')
    if not (1 <= args.repetitions <= 20 and 2 <= args.concurrency <= 32 and args.concurrency <= args.requests <= 10000):
        parser.error('need repetitions 1..20, concurrency 2..32, and concurrency <= requests <= 10000')
    if not (50 <= args.page_size <= 500 and .05 <= args.sample_interval <= 5 and .25 <= args.reserve_gib <= 100):
        parser.error('invalid page size, sampling interval, or reserve')
    if not (30 <= args.timeout <= 86400 and 5 <= args.prepare_timeout <= args.timeout and 1 <= args.request_timeout <= 300):
        parser.error('invalid deadline')
    args.binary, args.web, args.output = args.binary.resolve(), args.web.resolve(), args.output.absolute()
    require(args.binary.is_file() and os.access(args.binary, os.X_OK) and args.web.is_dir(), 'candidate binary/web unavailable')
    require(args.output.parent.is_dir(), 'output parent directory must already exist')
    args.work_dir = (args.work_dir or args.output.parent).resolve()
    require(args.work_dir.is_dir(), 'work-dir parent must already exist')
    require(platform.system() == 'Linux' and process_usage(os.getpid()), 'Linux /proc process accounting is required')
    return args


def main():
    args = arguments()
    evidence = Evidence(args.output, args)
    evidence.value['host'] = {'system': platform.system(), 'release': platform.release(),
                               'machine': platform.machine(), 'python': platform.python_version(),
                               'logical_cpus': os.cpu_count(), 'affinity': sorted(os.sched_getaffinity(0)),
                               'load_average_before': os.getloadavg()}
    directory = Path(tempfile.mkdtemp(prefix='shnas-r210-catalog-', dir=args.work_dir))
    fixture = None
    status = 1
    try:
        fixture = Fixture(args, directory, evidence)
        run(fixture)
        status = 0
    except (Exception, KeyboardInterrupt) as error:
        evidence.value['error'] = safe_error(error) or type(error).__name__
        evidence.value['failed_phase'] = evidence.value['phase']
        evidence.value['passed'] = False
        emit('failed', phase=evidence.value['phase'], error=evidence.value['error'])
    finally:
        if fixture:
            fixture.stop_all()
        # Evidence logs are bounded tails from only the owned candidate. No
        # response bodies, passwords, bearer tokens, or cursors enter the report.
        evidence.value['candidate_log_tails'] = {}
        for log in sorted(directory.glob('*.log')):
            with log.open('rb') as source:
                source.seek(max(0, log.stat().st_size - 4096))
                tail = source.read().decode(errors='replace')
            tail = safe_error(tail)
            tail = re.sub(r'\b(?:sc2|c2)\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+', '[cursor]', tail)
            if fixture:
                for secret in (fixture.environment['NAS_SECRET'], fixture.environment['NAS_BOOTSTRAP_TOKEN'], fixture.token):
                    if secret:
                        tail = tail.replace(secret, '[credential]')
            evidence.value['candidate_log_tails'][log.name] = tail
        evidence.phase('cleanup')
        if args.keep_work:
            evidence.value['retained_private_workspace'] = str(directory)
        else:
            shutil.rmtree(directory)
        evidence.value['cleanup'] = {'owned_processes_stopped': True, 'workspace_removed': not args.keep_work}
        evidence.value['host']['load_average_after'] = os.getloadavg()
        evidence.value['phase'] = 'complete' if status == 0 else 'failed'
        evidence.save()
    emit('result', passed=evidence.value['passed'], output=str(args.output),
         scale_contract_satisfied=evidence.value.get('scale_contract_satisfied', False))
    return status


if __name__ == '__main__':
    raise SystemExit(main())
