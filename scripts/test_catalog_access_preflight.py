#!/usr/bin/env python3
from pathlib import Path
import contextlib,hashlib,json,os,sqlite3,subprocess,sys,tempfile,unittest
from unittest.mock import patch
from catalog_access_preflight import inspect_access

class AccessTests(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory(prefix='catalog-access-test-')
        self.base=Path(self.tmp.name);self.db=self.base/'catalog.db';self.db.write_bytes(b'synthetic content, not necessarily SQLite')
    def tearDown(self):self.tmp.cleanup()
    def test_readable_regular_path_is_access_only(self):
        result=inspect_access(self.db);self.assertEqual(result['status'],'access-ready');self.assertFalse(result['sqlite_query_executed']);self.assertFalse(result['database_opened'])
    def test_missing_path_not_created(self):
        p=self.base/'absent.db';self.assertEqual(inspect_access(p)['code'],'catalog-path-not-found');self.assertFalse(p.exists())
    def test_directory_not_database(self):self.assertEqual(inspect_access(self.base)['code'],'catalog-not-regular-file')
    def test_parent_traversal_not_silently_normalized(self):
        self.assertEqual(inspect_access(self.base/'child'/'..'/'catalog.db')['code'],'catalog-parent-traversal-not-accepted')
    def test_symlink_file_rejected(self):
        link=self.base/'link.db';link.symlink_to(self.db);self.assertEqual(inspect_access(link)['code'],'catalog-not-regular-file')
    def test_symlink_parent_rejected(self):
        link=self.base/'link-dir';link.symlink_to(self.base,target_is_directory=True);self.assertEqual(inspect_access(link/'catalog.db')['code'],'catalog-parent-is-symlink')
    def test_fifo_returns_without_opening(self):
        p=self.base/'pipe';os.mkfifo(p);self.assertEqual(inspect_access(p)['code'],'catalog-not-regular-file')
    def test_parent_search_denial_is_clear(self):
        actual=os.access
        with patch('catalog_access_preflight.os.access',side_effect=lambda p,mode,**kw:False if Path(p)==self.base and mode==os.X_OK else actual(p,mode,**kw)):
            result=inspect_access(self.db)
        self.assertEqual(result['code'],'catalog-directory-not-searchable');self.assertIn('do-not-relax',result['next_action'])
    def test_unreadable_file_is_clear(self):
        actual=os.access
        with patch('catalog_access_preflight.os.access',side_effect=lambda p,mode,**kw:False if Path(p)==self.db and mode==os.R_OK else actual(p,mode,**kw)):
            self.assertEqual(inspect_access(self.db)['code'],'catalog-file-not-readable')
    def test_unreadable_wal_is_not_ready(self):
        wal=Path(str(self.db)+'-wal');wal.write_bytes(b'synthetic wal');actual=os.access
        with patch('catalog_access_preflight.os.access',side_effect=lambda p,mode,**kw:False if Path(p)==wal else actual(p,mode,**kw)):
            self.assertEqual(inspect_access(self.db)['code'],'catalog-sidecar-access-unavailable')
    def test_sidecar_symlink_rejected(self):
        Path(str(self.db)+'-shm').symlink_to(self.db);self.assertEqual(inspect_access(self.db)['code'],'catalog-sidecar-access-unavailable')
    def test_does_not_open_content_sqlite_or_spawn(self):
        with contextlib.ExitStack() as stack:
            for target in ['builtins.open','os.open','sqlite3.connect','subprocess.run']:
                stack.enter_context(patch(target,side_effect=AssertionError('unexpected content or process access')))
            result=inspect_access(self.db)
        self.assertEqual(result['status'],'access-ready')
    def test_file_hash_and_mode_unchanged(self):
        before=(self.db.read_bytes(),self.db.stat().st_mode,self.db.stat().st_mtime_ns);inspect_access(self.db)
        self.assertEqual(before,(self.db.read_bytes(),self.db.stat().st_mode,self.db.stat().st_mtime_ns))
    def test_no_path_or_secret_in_result(self):
        with patch.dict(os.environ,{'NAS_SECRET':'must-not-be-read-or-printed'}):result=json.dumps(inspect_access(self.db))
        self.assertNotIn(str(self.base),result);self.assertNotIn('must-not-be-read',result)
    def test_cli_exit_and_json_for_missing_path(self):
        p=self.base/'missing.db';r=subprocess.run([sys.executable,str(Path(__file__).with_name('catalog_access_preflight.py')),'--db',str(p)],capture_output=True,text=True,timeout=5)
        self.assertEqual(r.returncode,2);self.assertEqual(json.loads(r.stdout)['status'],'unavailable');self.assertEqual(r.stderr,'');self.assertFalse(p.exists())

if __name__=='__main__':unittest.main(verbosity=2)
