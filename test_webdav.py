import base64
import http.client
import os
import tempfile
import threading
import unittest
from pathlib import Path

import server
import webdav


class WebDavTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        server.ROOT = Path(cls.tmp.name); server.DB = server.ROOT / '.mynas.db'
        server.LEGACY_USER = 'alice'; server.LEGACY_PASSWORD = 'account-password'
        server.initialize()
        c = server.db(); user = c.execute("SELECT * FROM users WHERE username='alice'").fetchone()
        c.execute("UPDATE users SET state='active',must_change_password=0 WHERE id=?", (user['id'],))
        c.execute("UPDATE feature_flags SET enabled=1 WHERE name='webdav'")
        c.execute("INSERT INTO dav_passwords VALUES(?,?,?,?,?)", ('test', user['id'], server.pbkdf2('app-password'), 0, 0))
        c.commit(); c.close()
        cls.user = user
        cls.httpd = webdav.ThreadingHTTPServer(('127.0.0.1', 0), webdav.DAVHandler)
        threading.Thread(target=cls.httpd.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.httpd.shutdown(); cls.tmp.cleanup()

    def request(self, method, path, body=None, extra=None, password='app-password'):
        c = http.client.HTTPConnection('127.0.0.1', self.httpd.server_port)
        headers = {'X-Forwarded-Proto': 'https', **(extra or {})}
        if password is not None:
            headers['Authorization'] = 'Basic ' + base64.b64encode(('alice:' + password).encode()).decode()
        c.request(method, path, body, headers); response = c.getresponse(); data = response.read(); c.close()
        return response.status, dict(response.getheaders()), data

    def test_challenge_and_account_password_rejected(self):
        self.assertEqual(self.request('OPTIONS', '/dav/home/', password=None)[0], 401)
        self.assertEqual(self.request('OPTIONS', '/dav/home/', password='account-password')[0], 401)

    def test_untrusted_tls_header_rejected(self):
        old = webdav.TRUSTED_PROXIES; webdav.TRUSTED_PROXIES = ()
        try: self.assertEqual(self.request('OPTIONS', '/dav/home/')[0], 403)
        finally: webdav.TRUSTED_PROXIES = old

    def test_windows_macos_collection_put_propfind_and_stale_etag(self):
        self.request('DELETE', '/dav/home/Documents')
        self.assertEqual(self.request('MKCOL', '/dav/home/Documents')[0], 201)
        self.assertEqual(self.request('PUT', '/dav/home/Documents/a.txt', b'one', {'Content-Length': '3'})[0], 201)
        status, headers, _ = self.request('HEAD', '/dav/home/Documents/a.txt')
        self.assertEqual((status, headers['Content-Length']), (200, '3'))
        self.assertEqual(self.request('PROPFIND', '/dav/home/Documents', b'<D:propfind xmlns:D="DAV:"/>', {'Depth': '1'})[0], 207)
        self.assertEqual(self.request('PUT', '/dav/home/Documents/a.txt', b'two', {'If-Match': '"stale"', 'Content-Length': '3'})[0], 412)

    def test_traversal_cross_authority_depth_xml_and_lock(self):
        self.assertEqual(self.request('GET', '/dav/home/%2e%2e/.mynas.db')[0], 404)
        self.assertEqual(self.request('PROPFIND', '/dav/home/', b'<bad', {'Depth': 'infinity', 'Content-Length': '4'})[0], 400)
        self.assertEqual(self.request('MOVE', '/dav/home/Documents/a.txt', extra={'Destination': 'https://evil.invalid/dav/home/x'})[0], 403)
        self.assertIn(self.request('MKCOL', '/dav/home/Documents')[0], (201, 405))
        self.assertIn(self.request('PUT', '/dav/home/Documents/a.txt', b'one', {'Content-Length': '3'})[0], (201, 204))
        status, headers, _ = self.request('LOCK', '/dav/home/Documents/a.txt', b'', {'Content-Length': '0'})
        self.assertEqual(status, 200)
        self.assertEqual(self.request('DELETE', '/dav/home/Documents/a.txt')[0], 423)
        self.assertEqual(self.request('UNLOCK', '/dav/home/Documents/a.txt', extra={'Lock-Token': headers['Lock-Token']})[0], 204)

    def test_chunked_is_rejected(self):
        self.assertEqual(self.request('PUT', '/dav/home/x', b'x', {'Transfer-Encoding': 'chunked'})[0], 400)
    def test_copy_exact_quota_boundary_reserves_before_publication(self):
        home = server.home_root(self.user['id'])
        source = home / 'dav-boundary-source'
        destination = home / 'dav-boundary-copy'
        source.write_bytes(b'abc')
        c = server.db()
        try:
            original_quota = c.execute("SELECT quota_bytes FROM users WHERE id=?", (self.user['id'],)).fetchone()[0]
            c.execute("UPDATE users SET quota_bytes=? WHERE id=?", (server.usage(home) + 3, self.user['id']))
            c.commit()
        finally:
            c.close()
        observed = []
        original_check = server.check_quota

        def check(owner, root, increase):
            observed.append((increase, destination.exists()))
            return original_check(owner, root, increase)

        server.check_quota = check
        try:
            self.assertEqual(self.request('COPY', '/dav/home/dav-boundary-source', extra={'Destination': '/dav/home/dav-boundary-copy'})[0], 201)
        finally:
            server.check_quota = original_check
            c = server.db()
            c.execute("UPDATE users SET quota_bytes=? WHERE id=?", (original_quota, self.user['id']))
            c.commit()
            c.close()
        self.assertEqual(observed, [(3, False)])
        self.assertEqual(destination.read_bytes(), b'abc')

    def test_copy_rejects_source_swap_and_releases_reservation(self):
        home = server.home_root(self.user['id'])
        source = home / 'dav-race-source'
        destination = home / 'dav-race-copy'
        source.write_bytes(b'abc')
        original_stage = webdav.DAVHandler._copy_snapshot_to_stage

        def mutate_after_copy(handler, staging, snapshots, files):
            payload = original_stage(handler, staging, snapshots, files)
            source.unlink()
            source.symlink_to(home / 'Documents')
            return payload

        webdav.DAVHandler._copy_snapshot_to_stage = mutate_after_copy
        try:
            self.assertEqual(self.request('COPY', '/dav/home/dav-race-source', extra={'Destination': '/dav/home/dav-race-copy'})[0], 409)
        finally:
            webdav.DAVHandler._copy_snapshot_to_stage = original_stage
            if source.is_symlink():
                source.unlink()
        self.assertFalse(destination.exists())
        c = server.db()
        try:
            self.assertEqual(c.execute("SELECT COUNT(*) FROM quota_reservations").fetchone()[0], 0)
        finally:
            c.close()

    def test_copy_collision_does_not_reserve_or_publish(self):
        home = server.home_root(self.user['id'])
        (home / 'dav-collision-source').write_bytes(b'new')
        destination = home / 'dav-collision-destination'
        destination.write_bytes(b'old')
        calls = []
        original_check = server.check_quota

        def check(*args):
            calls.append(args)
            return original_check(*args)

        server.check_quota = check
        try:
            self.assertEqual(self.request('COPY', '/dav/home/dav-collision-source', extra={'Destination': '/dav/home/dav-collision-destination'})[0], 409)
        finally:
            server.check_quota = original_check
        self.assertEqual(calls, [])
        self.assertEqual(destination.read_bytes(), b'old')

    def test_copy_cleanup_after_copy_failure(self):
        home = server.home_root(self.user['id'])
        (home / 'dav-cleanup-source').write_bytes(b'abc')
        original_copy = server.copy_noreplace

        def fail_copy(source, destination):
            raise OSError("copy-failed")

        server.copy_noreplace = fail_copy
        try:
            self.assertEqual(self.request('COPY', '/dav/home/dav-cleanup-source', extra={'Destination': '/dav/home/dav-cleanup-destination'})[0], 409)
        finally:
            server.copy_noreplace = original_copy
        self.assertFalse((home / 'dav-cleanup-destination').exists())
        self.assertFalse(list(home.glob('.dav-copy-*')))
        c = server.db()
        try:
            self.assertEqual(c.execute("SELECT COUNT(*) FROM quota_reservations").fetchone()[0], 0)
        finally:
            c.close()

    def test_put_existing_target_barrier_preserves_raced_target_and_cleans_up(self):
        home = server.home_root(self.user['id'])
        target = home / 'dav-put-race'
        target.write_bytes(b'old')
        replacement = home / 'dav-put-replacement'
        replacement.write_bytes(b'other')
        observed = []
        reached_publication = threading.Event()
        replacement_published = threading.Event()
        original_check = server.check_quota
        original_exchange = webdav.rename_exchange

        def check(owner, root, increase):
            observed.append(increase)
            return original_check(owner, root, increase)

        def exchange(left, right, directory_fd):
            if not reached_publication.is_set():
                reached_publication.set()
                self.assertTrue(replacement_published.wait(2))
            return original_exchange(left, right, directory_fd)

        def race():
            self.assertTrue(reached_publication.wait(2))
            replacement.replace(target)
            replacement_published.set()

        server.check_quota = check
        webdav.rename_exchange = exchange
        racer = threading.Thread(target=race)
        racer.start()
        try:
            self.assertEqual(self.request('PUT', '/dav/home/dav-put-race', b'new', {'Content-Length': '3'})[0], 412)
        finally:
            racer.join(2)
            server.check_quota = original_check
            webdav.rename_exchange = original_exchange
        self.assertFalse(racer.is_alive())
        self.assertEqual(observed, [3])
        self.assertEqual(target.read_bytes(), b'other')
        self.assertFalse(list(home.glob('.dav-*')))
        c = server.db()
        try:
            self.assertEqual(c.execute("SELECT COUNT(*) FROM quota_reservations").fetchone()[0], 0)
        finally:
            c.close()
    def test_move_publication_barrier_never_replaces_raced_destination(self):
        home = server.home_root(self.user['id'])
        source = home / 'dav-move-source'
        destination = home / 'dav-move-destination'
        source.write_bytes(b'source')
        reached_publication = threading.Event()
        destination_published = threading.Event()
        original_rename = webdav.rename_noreplace

        def rename(left, right, left_directory_fd, right_directory_fd):
            reached_publication.set()
            self.assertTrue(destination_published.wait(2))
            return original_rename(left, right, left_directory_fd, right_directory_fd)

        def race():
            self.assertTrue(reached_publication.wait(2))
            destination.write_bytes(b'raced')
            destination_published.set()

        webdav.rename_noreplace = rename
        racer = threading.Thread(target=race)
        racer.start()
        try:
            self.assertEqual(self.request(
                'MOVE', '/dav/home/dav-move-source',
                extra={'Destination': '/dav/home/dav-move-destination'})[0], 409)
        finally:
            racer.join(2)
            webdav.rename_noreplace = original_rename
        self.assertFalse(racer.is_alive())
        self.assertEqual(source.read_bytes(), b'source')
        self.assertEqual(destination.read_bytes(), b'raced')

    def test_put_existing_target_requires_full_retained_identity(self):
        home = server.home_root(self.user['id'])
        target = home / 'dav-put-ctime'
        target.write_bytes(b'old')
        original_mode = target.stat().st_mode
        reached_publication = threading.Event()
        identity_changed = threading.Event()
        original_exchange = webdav.rename_exchange

        def exchange(left, right, directory_fd):
            if not reached_publication.is_set():
                reached_publication.set()
                self.assertTrue(identity_changed.wait(2))
            return original_exchange(left, right, directory_fd)

        def race():
            self.assertTrue(reached_publication.wait(2))
            os.chmod(target, original_mode ^ 0o100)
            identity_changed.set()

        webdav.rename_exchange = exchange
        racer = threading.Thread(target=race)
        racer.start()
        try:
            self.assertEqual(self.request(
                'PUT', '/dav/home/dav-put-ctime', b'new',
                {'Content-Length': '3'})[0], 412)
        finally:
            racer.join(2)
            webdav.rename_exchange = original_exchange
        self.assertFalse(racer.is_alive())
        self.assertEqual(target.read_bytes(), b'old')
        self.assertFalse(list(home.glob('.dav-*')))
if __name__ == '__main__': unittest.main()
