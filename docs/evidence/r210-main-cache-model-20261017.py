#!/usr/bin/env python3
"""Disposable local SQLite model of the exact shNAS bulk catalog INSERTs.

Only source text is read from the repository. No product database or binary is
opened. Each case has a new process and private database/TEMP directory.
"""
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import re
import resource
import sqlite3
import subprocess
import sys
import tempfile
import time

BASE = Path('/workspace/scratch/9aeddb690089')
REPO = BASE / 'shNAS'
ROWS = 12_000
SEED = 210
NAMESPACE = 'home:synthetic-cache-probe'


def exact_match(pattern, source):
    found = re.findall(pattern, source, flags=re.DOTALL)
    if len(found) != 1:
        raise RuntimeError('source extraction must resolve exactly one SQL fragment')
    return found[0]


def fragments():
    paths = ['rust/src/db.rs', 'rust/src/schema46.sql',
             'rust/src/schema78_catalog.sql', 'rust/src/schema81_sync.sql',
             'rust/src/catalog.rs']
    sources = {path: (REPO / path).read_text() for path in paths}
    db = sources['rust/src/db.rs']
    catalog = sources['rust/src/catalog.rs']
    incremental = sources['rust/src/schema78_catalog.sql']
    sync = sources['rust/src/schema81_sync.sql']
    ddl = []
    for table, source in [('users', sources['rust/src/schema46.sql']),
                          ('file_catalog', db), ('catalog_terms', db),
                          ('sync_objects', db), ('sync_projection_dirty', sync)]:
        ddl.append(exact_match(r'(CREATE TABLE ' + table + r'\s*\(.*?\);)', source))
    ddl.extend(re.findall(r'(ALTER TABLE file_catalog ADD COLUMN [^;]+;)', incremental))
    for source in [db, incremental]:
        ddl.extend(re.findall(
            r'(CREATE (?:UNIQUE )?INDEX [A-Za-z0-9_]+ ON '
            r'(?:file_catalog|catalog_terms|sync_objects)\([^;]+;)', source))
    for trigger in ['sync_catalog_insert', 'sync_catalog_update', 'sync_catalog_delete']:
        ddl.append(exact_match(r'(CREATE TRIGGER ' + trigger + r'\b.*?END;)', sync))
    stage_ddl = exact_match(r'const CATALOG_STAGE_CREATE:&str="([^"]+)";', catalog)
    inserts = re.findall(r'"(INSERT INTO file_catalog\([^\"]+)"', catalog)
    bulk = [sql for sql in inserts if 'FROM temp.catalog_stage s JOIN temp.catalog_changed' in sql]
    if len(bulk) != 1:
        raise RuntimeError('bulk catalog statement must resolve exactly once')
    terms = exact_match(
        r'"(INSERT OR IGNORE INTO catalog_terms\(namespace,token,path\) SELECT '
        r'\?,t.token,t.path FROM temp.catalog_term_stage t JOIN temp.catalog_changed c '
        r'ON c.path=t.path)"', catalog)
    return {
        'ddl': '\n'.join(ddl), 'stage_ddl': stage_ddl,
        'catalog_insert': bulk[0], 'terms_insert': terms,
        'source_sha256': {path: hashlib.sha256(source.encode()).hexdigest()
                          for path, source in sources.items()},
    }


def corpus():
    rows = []
    for index in range(ROWS):
        mixed = ((index + SEED) * 0x9E3779B97F4A7C15) & ((1 << 64) - 1)
        name = f'file-{index:08d}-{mixed:016x}.bin'
        path = 'flat/' + name
        row = (path, 'flat', name, name, 0, 0, index + 1, index + 1,
               1, index + 100, 'application/octet-stream', '', 'unread')
        terms = sorted({'flat', 'file', f'{index:08d}', f'{mixed:016x}', 'bin'})
        rows.append((row, terms))
    random.Random(SEED).shuffle(rows)
    return rows


def process_io():
    return {key: int(value) for key, value in
            (line.split(':', 1) for line in Path('/proc/self/io').read_text().splitlines())}


def delta(before, after):
    return {key: after[key] - before[key] for key in before}


def rss():
    values = dict(line.split(':', 1) for line in Path('/proc/self/status').read_text().splitlines())
    return {key + '_bytes': int(values[key].strip().split()[0]) * 1024
            for key in ['VmRSS', 'VmHWM']}


def file_sizes(path):
    result = {}
    for label, suffix in [('database', ''), ('wal', '-wal'), ('shm', '-shm')]:
        try:
            st = Path(str(path) + suffix).stat()
            result[label] = {'apparent_bytes': st.st_size, 'allocated_bytes': st.st_blocks * 512}
        except FileNotFoundError:
            result[label] = None
    return result


def case(cache_kib, directory):
    sql = fragments()
    entries = corpus()
    path = directory / 'synthetic.sqlite3'
    conn = sqlite3.connect(path, isolation_level=None, timeout=0.1, cached_statements=256)
    conn.execute('PRAGMA journal_mode=WAL')
    conn.execute('PRAGMA foreign_keys=ON')
    conn.execute('PRAGMA secure_delete=ON')
    conn.execute('PRAGMA temp_store=FILE')
    conn.execute(f'PRAGMA main.cache_size=-{cache_kib}')
    conn.executescript(sql['ddl'])
    conn.executescript(sql['stage_ddl'])
    # Input preparation is outside the measured main transaction. Identical
    # TEMP statements and 1024-statement commits are used in every cache case.
    statements = 0
    conn.execute('BEGIN DEFERRED')
    for row, terms in entries:
        for query, args in [('INSERT INTO temp.catalog_stage VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)', row),
                            ('INSERT INTO temp.catalog_changed VALUES(?)', (row[0],))] + [
                ('INSERT OR IGNORE INTO temp.catalog_term_stage VALUES(?,?)', (token, row[0]))
                for token in terms]:
            conn.execute(query, args)
            statements += 1
            if statements % 1024 == 0:
                conn.execute('COMMIT')
                conn.execute('BEGIN DEFERRED')
    conn.execute('COMMIT')
    conn.execute('PRAGMA wal_checkpoint(TRUNCATE)')
    settings = {name: conn.execute('PRAGMA ' + name).fetchone()[0] for name in
                ['main.cache_size', 'temp.cache_size', 'main.cache_spill', 'temp.cache_spill',
                 'main.synchronous', 'temp.synchronous', 'page_size', 'temp_store',
                 'journal_mode', 'secure_delete', 'foreign_keys', 'wal_autocheckpoint']}
    indexes = {table: [list(row) for row in conn.execute(f'PRAGMA index_list({table})')]
               for table in ['file_catalog', 'catalog_terms', 'sync_objects', 'sync_projection_dirty']}
    assert len(indexes['file_catalog']) == 10 and len(indexes['catalog_terms']) == 3
    source_digest = hashlib.sha256(json.dumps(entries, separators=(',', ':')).encode()).hexdigest()
    before_rss, before_sizes = rss(), file_sizes(path)
    before_io, before_cpu = process_io(), resource.getrusage(resource.RUSAGE_SELF)
    start = time.perf_counter()
    conn.execute('BEGIN IMMEDIATE')
    conn.execute(sql['catalog_insert'],
                 (NAMESPACE, 'synthetic-cache-probe', 'synthetic-cache-probe',
                  NAMESPACE, NAMESPACE, 0, 1, NAMESPACE))
    conn.execute(sql['terms_insert'], (NAMESPACE,))
    conn.execute('COMMIT')
    elapsed = time.perf_counter() - start
    after_cpu, after_io = resource.getrusage(resource.RUSAGE_SELF), process_io()
    after_rss, after_sizes = rss(), file_sizes(path)
    counts = {table: conn.execute(f'SELECT count(*) FROM {table}').fetchone()[0]
              for table in ['file_catalog', 'catalog_terms', 'sync_projection_dirty']}
    assert counts == {'file_catalog': ROWS, 'catalog_terms': ROWS * 5, 'sync_projection_dirty': ROWS}
    assert conn.execute('PRAGMA foreign_key_check').fetchall() == []
    before_close_io = process_io()
    conn.close()
    close_io = delta(before_close_io, process_io())
    return {
        'main_cache_requested_kib': cache_kib, 'settings': settings,
        'rows': ROWS, 'terms': ROWS * 5, 'corpus_sha256': source_digest,
        'source_sha256': sql['source_sha256'],
        'extracted_ddl_sha256': hashlib.sha256(sql['ddl'].encode()).hexdigest(),
        'exact_catalog_insert_sha256': hashlib.sha256(sql['catalog_insert'].encode()).hexdigest(),
        'exact_terms_insert_sha256': hashlib.sha256(sql['terms_insert'].encode()).hexdigest(),
        'index_list': indexes, 'verified_counts': counts,
        'elapsed_seconds_not_comparative': elapsed,
        'cpu_user_seconds': after_cpu.ru_utime - before_cpu.ru_utime,
        'cpu_system_seconds': after_cpu.ru_stime - before_cpu.ru_stime,
        'main_transaction_io_delta': delta(before_io, after_io),
        'close_after_verification_io_delta': close_io,
        'rss_before_main_transaction': before_rss, 'rss_after_main_transaction': after_rss,
        'sizes_before_main_transaction': before_sizes, 'sizes_after_main_transaction': after_sizes,
        'sizes_after_close': file_sizes(path),
        'process_peak_rss_bytes_including_setup': resource.getrusage(resource.RUSAGE_SELF).ru_maxrss * 1024,
    }


def main():
    if len(sys.argv) == 4 and sys.argv[1] == '--child':
        print(json.dumps(case(int(sys.argv[2]), Path(sys.argv[3])), separators=(',', ':')))
        return
    report = {
        'model': 'local exact bulk main catalog/terms INSERT subset, not shNAS or Oracle benchmark',
        'sqlite_version': sqlite3.sqlite_version, 'python_version': platform.python_version(),
        'architecture': platform.machine(), 'kernel': platform.release(),
        'case_order_main_cache_kib': [2048, 16384, 16384, 2048],
        'corpus': '12000 deterministic shuffled flat metadata rows, zero-byte sizes, five ASCII tokens per row; no real source files',
        'source_row_order': 'identical deterministic shuffled TEMP table insertion order; the production SQL chooses its own main SELECT plan/order',
        'measured_sql': 'BEGIN IMMEDIATE; exact production bulk file_catalog INSERT SELECT; exact production catalog_terms INSERT SELECT; COMMIT',
        'limitations': [
            'Four separate fresh processes, fixed ABBA order; compilation may run concurrently, so elapsed times are descriptive and not comparative performance evidence.',
            'Python SQLite 3.53.1 x86_64 differs from candidate bundled SQLite 3.53.2 ARM and the Rust debug application.',
            'Only directly needed tables, all their current indexes, file_catalog column migrations and all three catalog-to-dirty triggers are extracted. Unrelated tables and schema migration/bootstrap work are omitted.',
            'All target rows are initially new; sync_objects is empty. No prior 100K rows, rename/tombstone workload, filesystem walk, root/sequence/lease checks, fulltext scheduling, directory aggregation, quota or sync projection is modeled.',
            'The actual SQL still calls SQLite randomblob for new file IDs. Metadata and order are identical, but ID values and B-tree page layout vary across cases.',
            'TEMP input preparation and the empty-main WAL checkpoint occur before measurement; only main.cache_size differs. TEMP cache, cache_spill, secure_delete, foreign keys and WAL durability are unchanged.',
            'The page-cache size is an advisory target and does not bound total RSS. Process high-water RSS includes identical input preparation; before/after RSS are snapshots.',
            'Linux rchar/wchar are process logical I/O and include both main and TEMP SQL work; write_bytes and cancelled_write_bytes are reported separately, without claims about actual media or net writes.',
            'Final file sizes are snapshots, not write volumes. Close I/O is measured separately after read-only count and foreign-key verification.',
            'No cache flush, VFS trace, per-page cache-hit/spill counters or million-row extrapolation; any result only supports testing a bounded cache setting in the real application.',
        ],
        'cases': [],
    }
    for cache in report['case_order_main_cache_kib']:
        with tempfile.TemporaryDirectory(prefix='catalog-main-cache-', dir=BASE) as directory:
            env = os.environ.copy()
            env['SQLITE_TMPDIR'] = directory
            child = subprocess.run([sys.executable, str(Path(__file__)), '--child', str(cache), directory],
                                   env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                   timeout=120, check=True)
            result = json.loads(child.stdout)
            report['cases'].append(result)
            print(json.dumps({'case': len(report['cases']), 'main_cache_kib': cache,
                              'io': result['main_transaction_io_delta'],
                              'rss': result['rss_after_main_transaction'],
                              'database_after_close': result['sizes_after_close']['database']},
                             separators=(',', ':')), flush=True)
    assert len({case['corpus_sha256'] for case in report['cases']}) == 1
    assert len({case['extracted_ddl_sha256'] for case in report['cases']}) == 1
    assert len({case['exact_catalog_insert_sha256'] for case in report['cases']}) == 1
    report['probe_script_sha256'] = hashlib.sha256(Path(__file__).read_bytes()).hexdigest()
    (BASE / 'shnas-catalog-main-cache-probe.json').write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps({'report_written': True}), flush=True)


if __name__ == '__main__':
    main()
