#!/usr/bin/env python3
"""Disposable Linux FD/SQLite TEMP tests for the benchmark's telemetry.

Only this process and its new private files are observed. No running NAS or
external process, database, mount or policy can be selected.
"""
import contextlib
import json
import os
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import patch

from r210_catalog_benchmark import Resources, process_usage, sqlite_temp_usage


class SqliteTemporaryFileSampling(unittest.TestCase):
    def setUp(self):
        self.pid = os.getpid()
        self.started = process_usage(self.pid)['start_time_ticks']

    def observe(self, **options):
        return sqlite_temp_usage(self.pid, self.started,
                                 **{'scan_budget': 1.0, **options})

    def test_deleted_sparse_file_and_duplicate_fds_count_once_without_names(self):
        with tempfile.TemporaryDirectory(prefix='shnas-sampler-', dir='/var/tmp') as directory:
            private = Path(directory)
            name = private / 'etilqs_disposable-secret-marker'
            with contextlib.ExitStack() as cleanup:
                handle = os.open(name, os.O_CREAT | os.O_EXCL | os.O_RDWR | os.O_CLOEXEC, 0o600)
                cleanup.callback(os.close, handle)
                os.ftruncate(handle, 16 * 1024**2)
                os.pwrite(handle, b'x' * 4096, 0)
                duplicate = os.dup(handle)
                cleanup.callback(os.close, duplicate)
                name.unlink()
                # This equally large, unlinked regular file is not SQLite TEMP.
                other_name = private / 'ordinary-file'
                other = os.open(other_name, os.O_CREAT | os.O_EXCL | os.O_RDWR, 0o600)
                cleanup.callback(os.close, other)
                os.ftruncate(other, 32 * 1024**2)
                other_name.unlink()
                observed = self.observe()
                actual = os.fstat(handle)
                self.assertTrue(observed['available'] and observed['complete'], observed)
                self.assertEqual(observed['unique_files'], 1)
                self.assertEqual(observed['deleted_open_files'], 1)
                self.assertGreaterEqual(observed['duplicate_descriptors'], 1)
                self.assertEqual(observed['apparent_bytes'], 16 * 1024**2)
                self.assertEqual(observed['allocated_bytes'], actual.st_blocks * 512)
                self.assertLess(observed['allocated_bytes'], observed['apparent_bytes'])
                serialized = json.dumps(observed)
                self.assertNotIn(str(private), serialized)
                self.assertNotIn(name.name, serialized)
            final = self.observe()
            self.assertTrue(final['complete'], final)
            self.assertEqual(final['unique_files'], 0)
            self.assertEqual(final['apparent_bytes'], 0)

    def test_incomplete_bounds_and_wrong_process_identity_are_explicit(self):
        limited = self.observe(max_entries=1)
        self.assertTrue(limited['available'], limited)
        self.assertFalse(limited['complete'])
        self.assertTrue(limited['fd_limit_reached'])
        self.assertTrue(limited['totals_are_lower_bounds'])
        self.assertLessEqual(limited['fd_entries_examined'], 1)
        timed = self.observe(scan_budget=0)
        self.assertTrue(timed['available'], timed)
        self.assertFalse(timed['complete'])
        self.assertTrue(timed['scan_budget_exhausted'])
        self.assertTrue(timed['totals_are_lower_bounds'])
        wrong = sqlite_temp_usage(self.pid, self.started + 1)
        self.assertFalse(wrong['available'])
        self.assertEqual(wrong['reason'], 'process-identity-changed')
        self.assertIsNone(wrong['apparent_bytes'])
        self.assertIsNone(wrong['allocated_bytes'])

    def test_actual_sqlite_file_temp_spill_and_close_have_distinct_current_and_peak(self):
        with tempfile.TemporaryDirectory(prefix='shnas-sqlite-sampler-', dir='/var/tmp') as directory:
            with patch.dict(os.environ, {'SQLITE_TMPDIR': directory}):
                connection = sqlite3.connect(':memory:')
                recorder = None
                try:
                    connection.execute('PRAGMA temp_store=FILE')
                    connection.execute('PRAGMA temp.cache_size=8')
                    self.assertEqual(connection.execute('PRAGMA temp_store').fetchone()[0], 1)
                    connection.execute('CREATE TEMP TABLE spilled(body BLOB)')
                    connection.executemany('INSERT INTO spilled VALUES(zeroblob(?))', [(32768,)] * 64)
                    connection.commit()
                    observed = self.observe()
                    self.assertTrue(observed['complete'], observed)
                    self.assertGreaterEqual(observed['unique_files'], 1)
                    self.assertGreaterEqual(observed['deleted_open_files'], 1)
                    self.assertGreaterEqual(observed['apparent_bytes'], 2 * 1024**2)
                    self.assertGreater(observed['allocated_bytes'], 0)
                    recorder = Resources({'server': self.pid, 'harness': self.pid}, .05)
                finally:
                    connection.close()
                self.assertIsNotNone(recorder)
                result = recorder.finish()
                self.assertTrue(result['sampler_stopped'])
                usage = result['processes']['server']['sqlite_temporary_files']
                self.assertGreaterEqual(usage['sampled_peak_apparent_bytes'], observed['apparent_bytes'])
                self.assertGreaterEqual(usage['sampled_peak_allocated_bytes'], observed['allocated_bytes'])
                self.assertTrue(usage['after']['complete'], usage)
                self.assertEqual(usage['after']['unique_files'], 0)
                self.assertEqual(usage['after']['apparent_bytes'], 0)
                self.assertNotIn('sqlite_temporary_files', result['processes']['harness'])
                self.assertNotIn(directory, json.dumps(result))


if __name__ == '__main__':
    unittest.main(verbosity=2)
