#!/usr/bin/env python3
"""Small local SQLite model; never opens a shNAS database or runs its binary."""
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import resource
import sqlite3
import tempfile
import time

BASE = Path('/workspace/scratch/9aeddb690089')
ROWS = 12000
BATCH = 1024
DDL = '''
CREATE TEMP TABLE catalog_stage(path TEXT PRIMARY KEY,parent TEXT NOT NULL,name TEXT NOT NULL,name_fold TEXT NOT NULL,directory INTEGER NOT NULL,size INTEGER NOT NULL,modified_ns INTEGER NOT NULL,ctime_ns INTEGER NOT NULL,device INTEGER NOT NULL,inode INTEGER NOT NULL,mime TEXT NOT NULL,search_text TEXT NOT NULL,text_state TEXT NOT NULL);
CREATE INDEX temp.catalog_stage_parent_idx ON catalog_stage(parent);
CREATE TEMP TABLE catalog_term_stage(token TEXT NOT NULL,path TEXT NOT NULL,PRIMARY KEY(path,token));
'''

def io():
    return {key: int(value) for key, value in
            (line.split(':', 1) for line in Path('/proc/self/io').read_text().splitlines())}

def delta(before, after):
    return {key: after[key] - before[key] for key in before}

def temp_usage():
    # Metadata only. SQLite paths and descriptor numbers never enter the report.
    seen = set()
    apparent = allocated = count = 0
    for item in Path('/proc/self/fd').iterdir():
        try:
            name = os.readlink(item).removesuffix(' (deleted)').rsplit('/', 1)[-1]
            if not name.startswith('etilqs_'):
                continue
            stat = item.stat()
            key = (stat.st_dev, stat.st_ino)
            if key in seen:
                continue
            seen.add(key)
            apparent += stat.st_size
            allocated += stat.st_blocks * 512
            count += 1
        except FileNotFoundError:
            pass
    return {'open_files': count, 'apparent_bytes': apparent, 'allocated_bytes': allocated}

def connect(path, temp_cache=None):
    conn = sqlite3.connect(path, isolation_level=None, timeout=0.1, cached_statements=256)
    conn.execute('PRAGMA journal_mode=WAL')
    conn.execute('PRAGMA foreign_keys=ON')
    conn.execute('PRAGMA secure_delete=ON')
    conn.execute('PRAGMA temp_store=FILE')
    conn.executescript(DDL)
    if temp_cache is not None:
        conn.execute(f'PRAGMA temp.cache_size=-{int(temp_cache)}')
    return conn

def settings(conn):
    return {name: conn.execute('PRAGMA ' + name).fetchone()[0] for name in
            ('main.cache_size', 'temp.cache_size', 'main.cache_spill', 'temp.cache_spill',
             'main.synchronous', 'temp.synchronous', 'page_size', 'temp_store',
             'journal_mode', 'secure_delete', 'foreign_keys')}

def corpus():
    entries = []
    for index in range(ROWS):
        mixed = ((index + 210) * 0x9E3779B97F4A7C15) & ((1 << 64) - 1)
        name = f'file-{index:08d}-{mixed:016x}.bin'
        path = 'flat/' + name
        row = (path, 'flat', name, name, 0, 0, index + 1, index + 1, 1,
               index + 100, 'application/octet-stream', '', 'unread')
        terms = sorted({'flat', 'file', f'{index:08d}', f'{mixed:016x}', 'bin'})
        entries.append((row, terms))
    random.Random(210).shuffle(entries)
    return entries

def insert_one(conn, entry):
    row, terms = entry
    conn.execute('INSERT INTO temp.catalog_stage VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)', row)
    for term in terms:
        conn.execute('INSERT OR IGNORE INTO temp.catalog_term_stage VALUES(?,?)', (term, row[0]))

def run_case(entries, batching, temp_cache):
    with tempfile.TemporaryDirectory(prefix='catalog-batch-', dir=BASE) as directory:
        conn = connect(Path(directory) / 'model.sqlite3', temp_cache)
        observed = settings(conn)
        before_io = io()
        before_cpu = resource.getrusage(resource.RUSAGE_SELF)
        start = time.perf_counter()
        for index, entry in enumerate(entries):
            if batching and index % BATCH == 0:
                conn.execute('BEGIN DEFERRED')
            insert_one(conn, entry)
            if batching and ((index + 1) % BATCH == 0 or index + 1 == len(entries)):
                conn.execute('COMMIT')
        elapsed = time.perf_counter() - start
        after_cpu = resource.getrusage(resource.RUSAGE_SELF)
        after_io = io()
        result = {
            'mode': 'deferred-batch-1024' if batching else 'autocommit',
            'temp_cache_requested_kib': temp_cache,
            'settings': observed,
            'rows': ROWS,
            'terms': ROWS * 5,
            'write_statements': ROWS * 6,
            'explicit_transactions': (ROWS + BATCH - 1) // BATCH if batching else 0,
            'elapsed_seconds': elapsed,
            'cpu_user_seconds': after_cpu.ru_utime - before_cpu.ru_utime,
            'cpu_system_seconds': after_cpu.ru_stime - before_cpu.ru_stime,
            'io_delta': delta(before_io, after_io),
            'temp_current_before_close': temp_usage(),
            'verified_rows': conn.execute('SELECT COUNT(*) FROM temp.catalog_stage').fetchone()[0],
            'verified_terms': conn.execute('SELECT COUNT(*) FROM temp.catalog_term_stage').fetchone()[0],
        }
        assert result['verified_rows'] == ROWS and result['verified_terms'] == ROWS * 5
        assert not conn.in_transaction
        conn.close()
        result['temp_current_after_close'] = temp_usage()
        return result

def writer_boundary():
    with tempfile.TemporaryDirectory(prefix='catalog-lock-', dir=BASE) as directory:
        path = Path(directory) / 'model.sqlite3'
        a = connect(path)
        a.executescript('CREATE TABLE main.writer_probe(id INTEGER PRIMARY KEY, value TEXT);'
                        'CREATE TABLE main.change_state(id INTEGER PRIMARY KEY, sequence INTEGER);'
                        'INSERT INTO main.change_state VALUES(1,0);'
                        'CREATE TEMP TABLE disk_probe(id INTEGER PRIMARY KEY, payload BLOB);')
        # Ensure a real disk TEMP file exists before testing an open batch.
        for base in range(0, 2048, BATCH):
            a.execute('BEGIN DEFERRED')
            a.executemany('INSERT INTO temp.disk_probe VALUES(?,?)',
                          ((i, b'x' * 4096) for i in range(base, base + BATCH)))
            a.execute('COMMIT')
        before_sequence = a.execute('SELECT sequence FROM main.change_state WHERE id=1').fetchone()[0]
        b = sqlite3.connect(path, isolation_level=None, timeout=0.1)
        b.execute('PRAGMA foreign_keys=ON')
        b.execute('PRAGMA secure_delete=ON')
        a.execute('BEGIN DEFERRED')
        a.execute('INSERT INTO temp.disk_probe VALUES(?,?)', (999999, b'y' * 4096))
        assert a.in_transaction
        open_temp = temp_usage()
        assert open_temp['allocated_bytes'] > 2 * 1024 * 1024
        start = time.perf_counter()
        b.execute('BEGIN DEFERRED')
        b.execute("INSERT INTO main.writer_probe VALUES(1,'committed while TEMP transaction open')")
        b.execute('UPDATE main.change_state SET sequence=sequence+1 WHERE id=1')
        b.execute('COMMIT')
        commit_elapsed = time.perf_counter() - start
        assert a.in_transaction
        a.execute('COMMIT')
        observed_sequence = a.execute('SELECT sequence FROM main.change_state WHERE id=1').fetchone()[0]
        assert observed_sequence != before_sequence
        assert a.execute('SELECT COUNT(*) FROM main.writer_probe').fetchone()[0] == 1
        a.execute('BEGIN IMMEDIATE')
        start = time.perf_counter()
        blocked = False
        error_code = None
        try:
            b.execute('BEGIN DEFERRED')
            b.execute("INSERT INTO main.writer_probe VALUES(2,'must block')")
            b.execute('COMMIT')
        except sqlite3.OperationalError as error:
            blocked = error.sqlite_errorcode == sqlite3.SQLITE_BUSY
            error_code = error.sqlite_errorcode
            if b.in_transaction:
                b.execute('ROLLBACK')
        blocked_elapsed = time.perf_counter() - start
        a.execute('ROLLBACK')
        assert blocked
        assert a.execute('SELECT COUNT(*) FROM main.writer_probe').fetchone()[0] == 1
        a.close()
        b.close()
        return {
            'temp_only_deferred_allows_main_insert_commit': True,
            'main_commit_seconds': commit_elapsed,
            'disk_temp_while_batch_open': open_temp,
            'concurrent_main_change_visible_after_temp_commit': True,
            'pre_observation_sequence': before_sequence,
            'post_batch_sequence': observed_sequence,
            'main_immediate_positive_control_blocked': blocked,
            'positive_control_sqlite_error_code': error_code,
            'positive_control_wait_seconds': blocked_elapsed,
            'temp_current_after_close': temp_usage(),
        }

def main():
    entries = corpus()
    report = {
        'model': 'local SQLite TEMP stage/terms model, not shNAS HTTP or Oracle',
        'sqlite_version': sqlite3.sqlite_version,
        'python_version': platform.python_version(),
        'architecture': platform.machine(),
        'kernel': platform.release(),
        'corpus_order': '12000 flat synthetic metadata rows, deterministic shuffled order, 5 unique tokens per row',
        'cases': [],
        'limitations': [
            'One run per setting, fixed order; no confidence interval or cache flush.',
            'Python SQLite 3.53.1 differs from bundled ARM SQLite 3.53.2 and Rust debug runtime.',
            'No filesystem enumeration, body extraction, main catalog multi-index merge, watcher, lease callback or sync projection is modeled.',
            'The auxiliary cache comparison changes only this connection TEMP cache; main cache and cache_spill/durability settings stay unchanged.',
            'The small working set can fit in 16MiB; results cannot be extrapolated to one million files.',
            'Linux process rchar/wchar are logical IO, and write_bytes is process-attributed IO; neither identifies a specific SQLite file.',
            'TEMP values are end-of-loop snapshots, not sampled or true peaks.',
            'The main writer proof tests SQLite locking plus sequence visibility, not the actual Rust root/lease rejection implementation.',
        ],
    }
    for batching, cache in ((False, None), (True, None), (True, 2048), (True, 16384)):
        result = run_case(entries, batching, cache)
        report['cases'].append(result)
        print(json.dumps(result, separators=(',', ':')), flush=True)
    report['writer_boundary'] = writer_boundary()
    report['probe_script_sha256'] = hashlib.sha256(Path(__file__).read_bytes()).hexdigest()
    target = BASE / 'shnas-catalog-temp-batch-probe.json'
    target.write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps({'writer_boundary': report['writer_boundary'], 'report_written': True}, separators=(',', ':')), flush=True)

if __name__ == '__main__':
    main()
