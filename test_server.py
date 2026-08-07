import hashlib
import base64
import errno
import http.cookies
import http.client
import io
import json
import os
import stat
import socket
import tempfile
import threading
import time
import unittest
import urllib.parse
from unittest import mock
from http.server import ThreadingHTTPServer
from pathlib import Path
import shutil
import nasctl

os.environ.setdefault("NAS_SECRET", "test-secret")
os.environ.setdefault("NAS_USER", "tester")
import server
WEB_ROOT = Path(__file__).with_name("web")


class ServerTestCase(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.old_root, self.old_db = server.ROOT, server.DB
        server.ROOT = Path(self.tmp.name).resolve()
        server.DB = server.ROOT / ".shnas.db"

    def tearDown(self):
        server.ROOT, server.DB = self.old_root, self.old_db
        self.tmp.cleanup()


class PathSecurityTests(ServerTestCase):
    def test_safe_nested_path(self):
        self.assertEqual(server.safe_path("a/한글 파일.txt"), server.ROOT / "a" / "한글 파일.txt")

    def test_rejects_parent_traversal(self):
        for value in ("../etc/passwd", "a/../../secret", "%2e%2e/secret", "/etc/passwd"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                server.safe_path(value)

    def test_rejects_invalid_names(self):
        for value in ("", ".", "..", "a/b", "a\\b", "bad\x00name"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                server.valid_name(value)
    def test_username_contract(self):
        self.assertEqual(server.valid_username("user.name-1_2"), "user.name-1_2")
        for value in ("", "-user", " user", "user ", "user name", "한글", "a" * 65):
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "invalid-username"):
                server.valid_username(value)

    def test_sibling_home_cannot_escape_principal_root(self):
        root = server.home_root("alice")
        root.mkdir(parents=True)
        server.home_root("bob").mkdir(parents=True)
        with self.assertRaises(ValueError):
            server.scoped_path(root, "../bob/secret")


class IdentityTests(ServerTestCase):
    def test_trusted_device_cookie_is_scoped_per_account(self):
        cookies = http.cookies.SimpleCookie()
        cookies.load(f"{server.DEVICE_COOKIE}=legacy; {server.device_cookie_name('alice')}=alice-device; {server.device_cookie_name('bob')}=bob-device")
        self.assertEqual(server.device_cookie_value(cookies, "alice"), "alice-device")
        self.assertEqual(server.device_cookie_value(cookies, "bob"), "bob-device")
        self.assertEqual(server.device_cookie_name("alice"), server.device_cookie_name("alice"))
        self.assertNotEqual(server.device_cookie_name("alice"), server.device_cookie_name("bob"))

    def test_password_is_salted_verifier_not_plaintext(self):
        verifier = server.pbkdf2("correct horse battery staple")
        self.assertNotIn("correct horse", verifier)
        self.assertTrue(server.verify_password("correct horse battery staple", verifier))
        self.assertFalse(server.verify_password("wrong", verifier))

    def test_legacy_root_requires_operator_migration(self):
        (server.ROOT / "legacy.txt").parent.mkdir(parents=True, exist_ok=True)
        (server.ROOT / "legacy.txt").write_text("keep")
        with self.assertRaisesRegex(RuntimeError, "migration-required"):
            server.initialize()
        self.assertTrue((server.ROOT / "legacy.txt").exists())
    def test_invalid_bootstrap_username_is_rejected_before_user_creation(self):
        old_username = server.LEGACY_USER
        server.LEGACY_USER = "invalid user"
        try:
            with self.assertRaisesRegex(ValueError, "invalid-username"):
                server.initialize()
            c = server.db()
            self.assertIsNone(c.execute("SELECT 1 FROM users").fetchone())
            c.close()
        finally:
            server.LEGACY_USER = old_username
    def test_existing_invalid_username_remains_usable(self):
        server.initialize()
        c = server.db()
        user = c.execute("SELECT * FROM users").fetchone()
        c.execute("UPDATE users SET username=? WHERE id=?", ("legacy user", user["id"]))
        c.commit()
        c.close()
        server.initialize()
        c = server.db()
        self.assertEqual(c.execute("SELECT username FROM users WHERE id=?", (user["id"],)).fetchone()["username"], "legacy user")
        c.close()

    def test_session_epoch_revokes_existing_session(self):
        server.initialize()
        c = server.db(); user = c.execute("SELECT * FROM users").fetchone(); c.close()
        sid, _ = server.make_session(user)
        c = server.db(); c.execute("UPDATE users SET session_epoch=session_epoch+1 WHERE id=?", (user["id"],)); c.commit()
        session = c.execute("SELECT epoch FROM sessions WHERE id=?", (sid,)).fetchone(); current = c.execute("SELECT session_epoch FROM users WHERE id=?", (user["id"],)).fetchone(); c.close()
        self.assertNotEqual(session[0], current[0])

    def test_quota_boundary_rejects_growth_before_write(self):
        server.initialize()
        c = server.db(); user = c.execute("SELECT * FROM users").fetchone(); c.execute("UPDATE users SET quota_bytes=3,state='active' WHERE id=?", (user["id"],)); c.commit(); user = c.execute("SELECT * FROM users WHERE id=?", (user["id"],)).fetchone(); c.close()
        root = server.home_root(user["id"]); (root / "used").write_bytes(b"abc")
        with self.assertRaises(OverflowError):
            server.check_quota(user, root, 1)

    def test_growth_size_counts_regular_file_bytes(self):
        server.initialize()
        c = server.db()
        user = c.execute("SELECT * FROM users").fetchone()
        c.execute("UPDATE users SET quota_bytes=3,state='active' WHERE id=?", (user["id"],))
        c.commit()
        user = c.execute("SELECT * FROM users WHERE id=?", (user["id"],)).fetchone()
        c.close()
        root = server.home_root(user["id"])
        source = root / "source.bin"
        source.write_bytes(b"four")
        self.assertEqual(server.growth_size(source), 4)
        with self.assertRaises(OverflowError):
            server.check_quota(user, root, server.growth_size(source))

    def test_rename_noreplace_has_one_concurrent_winner(self):
        root = server.ROOT
        root.mkdir(parents=True, exist_ok=True)
        sources = [root / "a", root / "b"]
        for index, source in enumerate(sources):
            source.write_text(str(index))
        destination = root / "winner"
        outcomes = []
        barrier = threading.Barrier(2)

        def race(source):
            barrier.wait()
            try:
                server.rename_noreplace(source, destination)
                outcomes.append("won")
            except FileExistsError:
                outcomes.append("collision")

        workers = [threading.Thread(target=race, args=(source,)) for source in sources]
        for worker in workers:
            worker.start()
        for worker in workers:
            worker.join()
        self.assertCountEqual(outcomes, ["won", "collision"])
        self.assertIn(destination.read_text(), {"0", "1"})
    def test_rename_noreplace_fails_closed_without_renameat2(self):
        source = server.ROOT / "source"
        destination = server.ROOT / "destination"
        server.ROOT.mkdir(parents=True, exist_ok=True)
        source.write_text("source")
        with mock.patch.object(server.ctypes, "CDLL", return_value=object()):
            with self.assertRaisesRegex(OSError, "atomic-no-replace-unsupported") as error:
                server.rename_noreplace(source, destination)
        self.assertEqual(error.exception.errno, errno.ENOTSUP)
        self.assertTrue(source.exists())
        self.assertFalse(destination.exists())
    def test_upload_publication_preserves_external_writer(self):
        root = server.ROOT
        root.mkdir(parents=True, exist_ok=True)
        temporary = root / ".report.txt.private.part"
        requested = root / "report.txt"
        temporary.write_text("uploaded")
        original = server.rename_noreplace
        calls = 0

        def racing_rename(source, destination):
            nonlocal calls
            calls += 1
            if calls == 1:
                requested.write_text("external")
                raise FileExistsError(destination)
            return original(source, destination)

        with mock.patch.object(server, "rename_noreplace", side_effect=racing_rename):
            published = server.publish_upload(temporary, requested)
        self.assertEqual(published, root / "report (1).txt")
        self.assertEqual(requested.read_text(), "external")
        self.assertEqual(published.read_text(), "uploaded")
    def test_bound_upload_publishes_retained_inode_after_path_swap_barrier(self):
        root = server.ROOT
        root.mkdir(parents=True, exist_ok=True)
        source, replacement, destination = root / "part", root / "replacement", root / "published"
        source.write_bytes(b"retained")
        replacement.write_bytes(b"replacement")
        retained = server.retain_upload_source(source)
        barrier = threading.Barrier(2)

        def swap_path():
            barrier.wait()
            os.replace(replacement, source)

        racer = threading.Thread(target=swap_path)
        racer.start()
        barrier.wait()
        racer.join()
        try:
            server.publish_bound_upload(source, destination, retained[2], retained[3],
                                        retained[4].st_dev, retained[4].st_ino, retained)
        finally:
            server.close_retained_upload(retained)
        self.assertEqual(destination.read_bytes(), b"retained")
        self.assertEqual(source.read_bytes(), b"replacement")
    def test_copy_noreplace_rejects_nested_symlink(self):
        source = server.ROOT / "source"
        source.mkdir(parents=True)
        (source / "outside").symlink_to(server.ROOT / "not-copied")
        with self.assertRaisesRegex(ValueError, "symlink-copy-forbidden"):
            server.copy_noreplace(source, server.ROOT / "copy")
        self.assertFalse((server.ROOT / "copy").exists())
    def test_copy_publication_preserves_external_nested_writer_and_cleans_staging(self):
        root = server.ROOT
        root.mkdir(parents=True, exist_ok=True)
        source = root / "source"
        (source / "nested").mkdir(parents=True)
        (source / "nested" / "copy.txt").write_text("copied")
        destination = root / "source-copy"

        def racing_rename(payload, target):
            self.assertEqual(target, destination)
            destination.mkdir()
            (destination / "nested").mkdir()
            (destination / "nested" / "external.txt").write_text("external")
            raise FileExistsError(target)

        with mock.patch.object(server, "rename_noreplace", side_effect=racing_rename):
            with self.assertRaises(FileExistsError):
                server.copy_noreplace(source, destination)
        self.assertEqual((destination / "nested" / "external.txt").read_text(), "external")
        self.assertFalse((destination / "nested" / "copy.txt").exists())
        self.assertEqual(list(root.glob(".shnas-copy-*")), [])
    def test_login_failures_are_globally_pruned_and_bounded(self):
        old_cap = server.FAILED_MAX_KEYS
        server.FAILED.clear()
        server.FAILED_MAX_KEYS = 2
        try:
            self.assertTrue(server.record_failed_login(("ip", "one"), 100))
            self.assertTrue(server.record_failed_login(("ip", "two"), 100))
            self.assertFalse(server.record_failed_login(("ip", "three"), 100))
            self.assertEqual(len(server.FAILED), 2)
            self.assertFalse(server.login_rate_limited(("ip", "one"), 100 + server.RATE_WINDOW + 1))
            self.assertEqual(server.FAILED, {})
        finally:
            server.FAILED.clear()
            server.FAILED_MAX_KEYS = old_cap

    def test_cooperative_permissions_keep_web_and_samba_group_writable(self):
        root = server.ROOT
        root.mkdir(parents=True, exist_ok=True)
        directory = root / "folder"
        directory.mkdir(mode=0o700)
        file_path = directory / "file"
        file_path.write_text("data")
        file_path.chmod(0o600)
        server.cooperative_permissions(directory)
        self.assertEqual(stat.S_IMODE(directory.stat().st_mode), 0o770)
        self.assertEqual(stat.S_IMODE(file_path.stat().st_mode), 0o660)
    def test_admin_home_scope_requires_canonical_database_id(self):
        server.initialize()
        c = server.db()
        admin = c.execute("SELECT * FROM users").fetchone()
        c.close()
        self.assertEqual(server.principal_root(admin, "home:" + admin["id"]), server.home_root(admin["id"]))
        with self.assertRaises(FileNotFoundError):
            server.principal_root(admin, "home:not-a-user")
    
    def test_quota_reservation_is_released(self):
        server.initialize()
        c = server.db()
        user = c.execute("SELECT * FROM users").fetchone()
        c.execute("UPDATE users SET quota_bytes=1,state='active' WHERE id=?", (user["id"],))
        c.commit(); c.close()
        reservation = server.check_quota(user, server.home_root(user["id"]), 1)
        with self.assertRaises(OverflowError):
            server.check_quota(user, server.home_root(user["id"]), 1)
        server.release_quota(reservation)
        second = server.check_quota(user, server.home_root(user["id"]), 1)
        server.release_quota(second)

class LifecycleStorageTests(ServerTestCase):
    def test_version_restore_is_owner_scoped_and_collision_safe(self):
        server.initialize()
        c = server.db()
        owner = c.execute("SELECT * FROM users").fetchone()
        c.execute("UPDATE users SET state='active',must_change_password=0 WHERE id=?", (owner["id"],))
        owner = c.execute("SELECT * FROM users WHERE id=?", (owner["id"],)).fetchone()
        other_id = "other-user"
        c.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,?,?,?,?)", (other_id, "other-user", "user", server.pbkdf2("other-user-password"), 1024 * 1024, "active", 0, 0, int(time.time())))
        c.commit()
        other = c.execute("SELECT * FROM users WHERE id=?", (other_id,)).fetchone()
        c.close()
        root = server.home_root(owner["id"])
        source = root / "report.txt"
        source.write_text("original")
        version_id = server.capture_version(owner, "home", root, source)
        self.assertRaises(FileNotFoundError, server.owned_row, "versions", version_id, other, "home")
        source.write_text("new")
        version = server.owned_row("versions", version_id, owner, "home")
        with self.assertRaises(FileExistsError):
            server.restore_noreplace(root, server.scoped_path(root, version["storage"]), source)
        source.unlink()
        server.restore_noreplace(root, server.scoped_path(root, version["storage"]), source)
        self.assertEqual(source.read_text(), "original")

    def test_trash_preserves_owner_and_restore_collision(self):
        server.initialize()
        c = server.db()
        owner = c.execute("SELECT * FROM users").fetchone()
        c.close()
        root = server.home_root(owner["id"])
        source = root / "discard.txt"
        source.write_text("discard")
        trash_id = server.move_to_trash(owner, "home", root, source)
        row = server.owned_row("trash", trash_id, owner, "home")
        source.write_text("collision")
        with self.assertRaises(FileExistsError):
            server.restore_noreplace(root, server.scoped_path(root, row["storage"]), source)

    def test_trash_restore_preserves_file_and_media_metadata(self):
        server.initialize()
        c = server.db()
        owner = c.execute("SELECT * FROM users").fetchone()
        root = server.home_root(owner["id"])
        source = root / "album"
        source.mkdir()
        photo = source / "photo.png"
        photo.write_bytes(b"\x89PNG\r\n\x1a\nIEND" + b"\0" * 8)
        now = int(time.time())
        c.execute("INSERT INTO file_metadata(owner_id,scope,path,tags,favorite,accessed) VALUES(?,?,?,?,?,?)",
                  (owner["id"], "home", "album/photo.png", '["family"]', 1, now))
        c.execute("INSERT INTO media_assets VALUES(?,?,?,?,?,?,?,?)",
                  ("asset", owner["id"], "home", "album/photo.png", "photo", photo.stat().st_size, now, now))
        c.commit()
        c.close()
        trash_id = server.move_to_trash(owner, "home", root, source)
        row = server.owned_row("trash", trash_id, owner, "home")
        server.restore_from_trash(owner, "home", root, row)
        c = server.db()
        metadata = c.execute("SELECT path,tags,favorite FROM file_metadata WHERE owner_id=?", (owner["id"],)).fetchone()
        media = c.execute("SELECT id,path FROM media_assets WHERE owner_id=?", (owner["id"],)).fetchone()
        c.close()
        self.assertEqual(tuple(metadata), ("album/photo.png", '["family"]', 1))
        self.assertEqual(tuple(media), ("asset", "album/photo.png"))
        self.assertEqual(photo.read_bytes(), b"\x89PNG\r\n\x1a\nIEND" + b"\0" * 8)
    def test_finalizing_reconciliation_requires_exact_artifact_and_preserves_live_claim(self):
        server.initialize()
        c = server.db()
        owner = c.execute("SELECT * FROM users").fetchone()
        root = server.home_root(owner["id"])
        now = int(time.time())
        published = root / "published.bin"
        published.write_bytes(b"expected")
        size, digest = server.artifact_identity(published)
        c.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,quota_owner_id,generation,finalizing,final_path,lease_token,lease_expires,lease_fence,artifact_bytes,artifact_sha256) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                  ("stale", owner["id"], "home", "", "published.bin", size, size, "uploading", now - 1, now, now, owner["id"], 7, 1, "published.bin", "old", now - 1, 4, size, digest))
        c.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,quota_owner_id,generation,finalizing,final_path,lease_token,lease_expires,lease_fence,artifact_bytes,artifact_sha256) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                  ("live", owner["id"], "home", "", "live.bin", 0, 0, "uploading", now - 1, now, now, owner["id"], 3, 1, "live.bin", "live-token", now + 60, 2, 0, hashlib.sha256(b"").hexdigest()))
        c.commit()
        server.reconcile_upload_sessions(c, now)
        stale = c.execute("SELECT state,finalizing FROM upload_sessions WHERE id='stale'").fetchone()
        live = c.execute("SELECT state,finalizing,lease_token FROM upload_sessions WHERE id='live'").fetchone()
        c.close()
        self.assertEqual((stale["state"], stale["finalizing"]), ("complete", 0))
        self.assertEqual((live["state"], live["finalizing"], live["lease_token"]), ("uploading", 1, "live-token"))

    def test_finalizing_reconciliation_rejects_same_size_different_artifact(self):
        server.initialize()
        c = server.db()
        owner = c.execute("SELECT * FROM users").fetchone()
        root = server.home_root(owner["id"])
        now = int(time.time())
        published = root / "different.bin"
        published.write_bytes(b"wrong!!!")
        c.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,quota_owner_id,generation,finalizing,final_path,lease_token,lease_expires,lease_fence,artifact_bytes,artifact_sha256) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                  ("mismatch", owner["id"], "home", "", "different.bin", 8, 8, "uploading", now - 1, now, now, owner["id"], 1, 1, "different.bin", "old", now - 1, 1, 8, hashlib.sha256(b"expected").hexdigest()))
        c.commit()
        server.reconcile_upload_sessions(c, now)
        row = c.execute("SELECT state,finalizing,generation FROM upload_sessions WHERE id='mismatch'").fetchone()
        c.close()
        self.assertEqual((row["state"], row["finalizing"], row["generation"]), ("expired", 0, 3))
    def test_crash_recovery_commits_publication_and_retries_index_outbox(self):
        server.initialize()
        c = server.db()
        owner = c.execute("SELECT * FROM users").fetchone()
        c.execute("UPDATE feature_flags SET enabled=1 WHERE name='media'")
        root = server.home_root(owner["id"])
        target = root / "recovered.png"
        target.write_bytes(b"\x89PNG\r\n\x1a\nIEND" + b"\0" * 8)
        size, digest = server.artifact_identity(target)
        identity = target.stat()
        now = int(time.time())
        c.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,quota_owner_id,generation,finalizing,final_path,lease_token,lease_expires,lease_fence,artifact_bytes,artifact_sha256) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                  ("crashed", owner["id"], "home", "", target.name, size, size, "uploading", now + 60, now, now, owner["id"], 1, 1, target.name, "dead", now - 1, 1, size, digest))
        c.execute("INSERT INTO upload_publications VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                  ("crashed", owner["id"], "home", target.name, identity.st_dev, identity.st_ino, size, digest, "prepared", now, now))
        c.commit()
        server.reconcile_upload_sessions(c, now)
        self.assertEqual(c.execute("SELECT state FROM upload_sessions WHERE id='crashed'").fetchone()["state"], "complete")
        self.assertEqual(c.execute("SELECT state FROM upload_publications WHERE upload_id='crashed'").fetchone()["state"], "committed")
        c.close()
        with mock.patch.object(server, "index_media", side_effect=OSError("temporary")):
            self.assertEqual(server.process_media_index_outbox(now), 1)
        c = server.db()
        retry = c.execute("SELECT state,attempts,retry_at FROM media_index_outbox WHERE upload_id='crashed'").fetchone()
        c.close()
        self.assertEqual((retry["state"], retry["attempts"]), ("queued", 1))
        self.assertEqual(server.process_media_index_outbox(retry["retry_at"]), 1)
        c = server.db()
        self.assertIsNone(c.execute("SELECT 1 FROM media_index_outbox WHERE upload_id='crashed'").fetchone())
        self.assertIsNotNone(c.execute("SELECT 1 FROM media_assets WHERE path=?", (target.name,)).fetchone())
        c.close()
    def test_share_schema_records_capability_owner_expiry_and_revocation(self):
        server.initialize()
        c = server.db()
        owner = c.execute("SELECT * FROM users").fetchone()
        capability = "A" * 43
        c.execute("INSERT INTO shares(id,path,expires,created,owner_id,scope,revoked) VALUES(?,?,?,?,?,?,?)", (capability, "file.txt", int(time.time()) - 1, int(time.time()), owner["id"], "shared", 0))
        c.commit()
        row = c.execute("SELECT * FROM shares WHERE id=?", (capability,)).fetchone()
        c.close()
        self.assertEqual(row["owner_id"], owner["id"])
        self.assertLess(row["expires"], time.time())
        self.assertFalse(row["revoked"])
        self.assertEqual(server.owned_row("shares", capability, owner, "shared")["id"], capability)

    def test_v1_lifecycle_contract_is_shared_scope_only(self):
        server.initialize()
        c = server.db()
        owner = c.execute("SELECT * FROM users").fetchone()
        c.close()
        shared = server.shared_root()
        shared_file = shared / "legacy.txt"
        shared_file.write_text("legacy")
        trash_id = server.move_to_trash(owner, "shared", shared, shared_file)
        self.assertEqual(server.owned_row("trash", trash_id, owner, "shared")["path"], "legacy.txt")
class MutationBoundaryTests(ServerTestCase):
    def test_scope_root_is_not_a_mutation_target(self):
        server.initialize()
        c = server.db()
        user = c.execute("SELECT * FROM users").fetchone()
        c.close()
        with self.assertRaises(ValueError):
            server.mutation_boundary(user, "home", "")

    def test_startup_reconciliation_removes_stale_reservations(self):
        server.initialize()
        c = server.db()
        user = c.execute("SELECT * FROM users").fetchone()
        c.execute("INSERT INTO quota_reservations(id,user_id,bytes,created,expires) VALUES(?,?,?,?,?)",
                  ("stale", user["id"], 1, 0, 0))
        c.commit()
        c.close()
        server.initialize()
        c = server.db()
        self.assertIsNone(c.execute("SELECT 1 FROM quota_reservations WHERE id='stale'").fetchone())
        c.close()
    def test_mutation_journal_recovers_filesystem_and_audit_atomically(self):
        server.initialize()
        c = server.db()
        owner = c.execute("SELECT * FROM users").fetchone()
        c.close()
        root = server.home_root(owner["id"])
        source, target = root / "before.txt", root / "after.txt"
        source.write_text("durable")
        journal = server.prepare_mutation(owner, "home", "rename", "before.txt", "after.txt")
        os.rename(source, target)
        c = server.db()
        server.reconcile_mutation_journal(c)
        server.reconcile_mutation_journal(c)
        state = c.execute("SELECT state FROM mutation_journal WHERE id=?", (journal,)).fetchone()["state"]
        audits = c.execute("SELECT count(*) FROM audit_log WHERE action='file.rename' AND path='after.txt'").fetchone()[0]
        c.close()
        self.assertEqual(state, "committed")
        self.assertEqual(audits, 1)
        self.assertFalse(source.exists())
        self.assertEqual(target.read_text(), "durable")
    def test_mutation_journal_rejects_replacement_with_different_identity(self):
        server.initialize()
        c = server.db()
        owner = c.execute("SELECT * FROM users").fetchone()
        c.close()
        root = server.home_root(owner["id"])
        source, target = root / "source.txt", root / "target.txt"
        source.write_text("original")
        journal = server.prepare_mutation(owner, "home", "rename", "source.txt", "target.txt")
        os.rename(source, target)
        target.unlink()
        target.write_text("replacement")
        c = server.db()
        server.reconcile_mutation_journal(c)
        state = c.execute("SELECT state FROM mutation_journal WHERE id=?", (journal,)).fetchone()["state"]
        c.close()
        self.assertEqual(state, "failed")
        self.assertEqual(target.read_text(), "replacement")


class BoundShareTransferTests(ServerTestCase):
    def test_share_stream_opens_nofollow_before_headers_and_heartbeats_chunks(self):
        server.initialize()
        c = server.db()
        owner = c.execute("SELECT * FROM users").fetchone()
        target = server.shared_root() / "large.bin"
        target.write_bytes(b"x" * (600 * 1024))
        capability = "B" * 43
        now = int(time.time())
        c.execute("INSERT INTO shares(id,path,expires,created,owner_id,scope,revoked,password_verifier,max_downloads,download_count,upload_only) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                  (capability, "large.bin", now + 300, now, owner["id"], "shared", 0, None, 1, 0, 0))
        c.commit()
        c.close()
        transfer, error = server.authorize_share(capability, "", True, "127.0.0.1")
        self.assertIsNone(error)
        handler = server.Handler.__new__(server.Handler)
        handler.command = "GET"
        handler.headers = {}
        handler.wfile = io.BytesIO()
        events = []
        real_open = os.open

        def tracked_open(path, flags, *args):
            if Path(path) == target:
                events.append(("open", flags))
            return real_open(path, flags, *args)

        handler.send_response = mock.Mock(side_effect=lambda *_: events.append(("response", None)))
        handler.send_header = mock.Mock()
        handler.end_headers = mock.Mock()
        handler.send_error = mock.Mock()
        with mock.patch.object(server.os, "open", side_effect=tracked_open), \
             mock.patch.object(server, "heartbeat_share_transfer", wraps=server.heartbeat_share_transfer) as heartbeat:
            handler.serve_file(target, True, transfer)
        self.assertEqual(events[0][0], "open")
        self.assertTrue(events[0][1] & os.O_NOFOLLOW)
        self.assertEqual(events[1][0], "response")
        self.assertGreaterEqual(heartbeat.call_count, 4)
        self.assertEqual(handler.wfile.getvalue(), target.read_bytes())

    def test_share_open_failure_emits_no_success_headers(self):
        handler = server.Handler.__new__(server.Handler)
        handler.command = "GET"
        handler.headers = {}
        handler.wfile = io.BytesIO()
        handler.send_response = mock.Mock()
        handler.send_header = mock.Mock()
        handler.end_headers = mock.Mock()
        handler.send_error = mock.Mock()
        with mock.patch.object(server.os, "open", side_effect=OSError(errno.ELOOP, "symlink")):
            handler.serve_file(server.ROOT / "link", True)
        handler.send_response.assert_not_called()
        handler.send_header.assert_not_called()
        handler.end_headers.assert_not_called()
        handler.send_error.assert_called_once_with(404)

    def test_socket_backpressure_watchdog_keeps_transfer_lease_live(self):
        server.initialize()
        c = server.db()
        owner = c.execute("SELECT * FROM users").fetchone()
        capability = "S" * 43
        now = int(time.time())
        c.execute("INSERT INTO shares(id,path,expires,created,owner_id,scope,revoked,password_verifier,max_downloads,download_count,upload_only) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                  (capability, "socket.bin", now + 30, now, owner["id"], "shared", 0, None, 1, 0, 0))
        c.commit()
        c.close()
        transfer, error = server.authorize_share(capability, "", True, "127.0.0.1")
        self.assertIsNone(error)
        sender, receiver = socket.socketpair()
        sender.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 1024)
        stopped, lost, thread = server.start_share_transfer_watchdog(
            transfer["transfer_id"], transfer["transfer_token"], transfer["transfer_fence"], ttl=2)
        write_errors = []
        def fill_socket():
            try:
                sender.sendall(b"x" * (1024 * 1024))
            except OSError as error:
                write_errors.append(error)
        writer = threading.Thread(target=fill_socket)
        writer.start()
        time.sleep(3)
        c = server.db()
        lease_expires = c.execute("SELECT lease_expires FROM share_transfers WHERE id=?",
                                  (transfer["transfer_id"],)).fetchone()["lease_expires"]
        c.close()
        self.assertGreater(lease_expires, int(time.time()))
        self.assertFalse(lost.is_set())
        receiver.close()
        writer.join()
        sender.close()
        stopped.set()
        thread.join()

class HttpSurfaceTests(ServerTestCase):
    def setUp(self):
        super().setUp()
        server.initialize()
        c = server.db()
        c.execute("UPDATE users SET state='active',must_change_password=0 WHERE username=?", (server.LEGACY_USER,))
        c.commit()
        c.close()
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), server.Handler)
        self.thread = threading.Thread(target=self.httpd.serve_forever)
        self.thread.start()
        self.port = self.httpd.server_address[1]

    def tearDown(self):
        self.httpd.shutdown()
        self.thread.join()
        self.httpd.server_close()
        super().tearDown()

    def request(self, method, path, body=None, headers=None):
        conn = http.client.HTTPConnection("127.0.0.1", self.port)
        headers = headers or {}
        if body is not None:
            body = json.dumps(body).encode()
            headers = {**headers, "Content-Type": "application/json"}
        conn.request(method, path, body, headers)
        response = conn.getresponse()
        data = json.loads(response.read() or b"{}")
        result = response.status, data, response.getheaders()
        conn.close()
        return result
    def request_bytes(self, method, path, headers=None):
        conn = http.client.HTTPConnection("127.0.0.1", self.port)
        conn.request(method, path, headers=headers or {})
        response = conn.getresponse()
        body = response.read()
        result = response.status, body, response.getheaders()
        conn.close()
        return result

    def login(self, username=None, password=None):
        status, data, headers = self.request("POST", "/api/v2/login",
                                             {"username": username or server.LEGACY_USER, "password": password or server.LEGACY_PASSWORD})
        self.assertEqual(status, 200)
        cookies = "; ".join(value.split(";", 1)[0] for key, value in headers if key.lower() == "set-cookie")
        return cookies, data["csrf"]
    def test_notification_config_uses_versioned_provider_without_raw_secret(self):
        cookie, csrf = self.login()
        status, configured, _ = self.request(
            "POST", "/api/v2/notifications/config",
            {"v": 1, "enabled": True, "provider": {"kind": "webhook", "destination_env": "NAS_NOTIFY_WEBHOOK_URL"}},
            {"Cookie": cookie, "X-CSRF-Token": csrf},
        )
        self.assertEqual(status, 200)
        expected = {"v": 1, "enabled": True, "provider": {"kind": "webhook", "destination_env": "NAS_NOTIFY_WEBHOOK_URL"}}
        self.assertEqual({key: configured[key] for key in expected}, expected)
        status, saved, _ = self.request("GET", "/api/v2/notifications/config", None, {"Cookie": cookie})
        self.assertEqual(status, 200)
        self.assertEqual({key: saved[key] for key in expected}, expected)
        c = server.db()
        self.assertEqual(c.execute("SELECT action FROM audit_log WHERE action='notification.config'").fetchone()["action"], "notification.config")
        self.assertEqual(tuple(c.execute("SELECT destination,public_key FROM notification_config").fetchone()), ("", ""))
        c.close()
    def test_http_notification_event_executes_nasctl_worker_exactly_once(self):
        cookie, csrf = self.login()
        status, _, _ = self.request(
            "POST", "/api/v2/notifications/config",
            {"v": 1, "enabled": True, "provider": {"kind": "webhook", "destination_env": "NAS_NOTIFY_WEBHOOK_URL"}},
            {"Cookie": cookie, "X-CSRF-Token": csrf},
        )
        self.assertEqual(status, 200)
        (server.shared_root() / "notify.txt").write_text("notify")
        status, share, _ = self.request(
            "POST", "/api/v2/shares", {"scope": "shared", "path": "notify.txt"},
            {"Cookie": cookie, "X-CSRF-Token": csrf},
        )
        self.assertEqual(status, 201)
        c = server.db()
        event = c.execute("SELECT id,delivery_key FROM notification_events").fetchone()
        delivered = []
        with mock.patch.dict(os.environ, {"NAS_NOTIFY_WEBHOOK_URL": "https://notify.example/hook"}):
            def transport(config, message):
                delivered.append((config, message))
            self.assertEqual(nasctl.run_notification_event_worker_once(c, "notification-worker", transport), "sent")
            self.assertIsNone(nasctl.run_notification_event_worker_once(c, "notification-worker", transport))
        migrated = c.execute("SELECT id,delivery_key,state,attempts FROM notification_events").fetchone()
        c.close()
        self.assertEqual((migrated["id"], migrated["delivery_key"]), (event["id"], "share.created:" + share["id"]))
        self.assertEqual((migrated["state"], migrated["attempts"]), ("sent", 1))
        self.assertEqual(len(delivered), 1)
    def test_notification_config_rejects_unsupported_web_push_and_raw_destination(self):
        cookie, csrf = self.login()
        status, data, _ = self.request(
            "POST", "/api/v2/notifications/config",
            {"v": 1, "enabled": True, "channel": "web_push", "subscription": {"endpoint": "https://push.example"}},
            {"Cookie": cookie, "X-CSRF-Token": csrf},
        )
        self.assertEqual(status, 400)
        self.assertEqual(data["error"]["code"], "invalid-notification-dto")
    def test_media_gallery_feature_gate(self):
        cookie, _ = self.login()
        status, _, _ = self.request("GET", "/api/v2/media/gallery", None, {"Cookie": cookie})
        self.assertEqual(status, 403)
        c = server.db()
        c.execute("UPDATE feature_flags SET enabled=1 WHERE name='media'")
        c.commit()
        c.close()
        status, data, _ = self.request("GET", "/api/v2/media/gallery", None, {"Cookie": cookie})
        self.assertEqual(status, 200)
        self.assertEqual(data["items"], [])
        status, me, _ = self.request("GET", "/api/v2/me", None, {"Cookie": cookie})
        self.assertEqual(status, 200)
        self.assertEqual(me["capabilities"], {"v": 1, "capabilities": {
            "media": True, "resumable_upload": False, "notifications": True, "totp": True}})
    def test_vault_parts_resume_out_of_order_and_complete_from_staging(self):
        cookie, csrf = self.login()
        auth = {"Cookie": cookie, "X-CSRF-Token": csrf}
        b64 = lambda value: base64.b64encode(value).decode()
        status, vault, _ = self.request(
            "POST", "/api/v2/vault",
            {"v": 1, "name": "Resume test", "salt": b64(b"s" * 16),
             "iterations": server.VAULT_MIN_ITERATIONS, "crypto_version": 2,
             "check_nonce": b64(b"n" * 12), "check_ciphertext": b64(b"c" * 16),
             "key_nonce": b64(b"k" * 12), "key_ciphertext": b64(b"w" * 48)}, auth)
        self.assertEqual(status, 201)
        chunk_size = 1024 * 1024
        plaintext_size = chunk_size + 37
        item_id = "vaultresumeitem1234567890"
        name_nonce = b64(b"m" * 12)
        name_ciphertext = b64(b"d" * 32)
        status, created, _ = self.request(
            "POST", "/api/v2/vault/items",
            {"v": 1, "id": item_id, "vault_id": vault["id"], "name_nonce": name_nonce,
             "name_ciphertext": name_ciphertext, "plaintext_size": plaintext_size,
             "chunk_size": chunk_size, "chunk_count": 2}, auth)
        self.assertEqual(status, 201)
        parts = [b"A" * (chunk_size + server.VAULT_CHUNK_OVERHEAD),
                 b"B" * (37 + server.VAULT_CHUNK_OVERHEAD)]

        def put_part(index):
            conn = http.client.HTTPConnection("127.0.0.1", self.port)
            payload = parts[index]
            conn.request("PUT", f"/api/v2/vault/items/{item_id}?part={index}", payload, {
                **auth, "Content-Type": "application/octet-stream",
                "Content-Length": str(len(payload)),
                "X-SHNAS-Vault-Part-SHA256": hashlib.sha256(payload).hexdigest(),
            })
            response = conn.getresponse(); body = json.loads(response.read()); conn.close()
            return response.status, body

        status, _ = put_part(1)
        self.assertEqual(status, 200)
        status, current, _ = self.request("GET", f"/api/v2/vault/items/{item_id}/upload-status", None, {"Cookie": cookie})
        self.assertEqual(status, 200)
        self.assertEqual(current["received_parts"], [1])
        self.assertEqual(current["name_nonce"], name_nonce)
        self.assertEqual(current["name_ciphertext"], name_ciphertext)
        status, _ = put_part(0)
        self.assertEqual(status, 200)
        status, current, _ = self.request("GET", f"/api/v2/vault/items/{item_id}/upload-status", None, {"Cookie": cookie})
        self.assertEqual(status, 200)
        self.assertEqual(current["received_parts"], [0, 1])
        status, completed, _ = self.request("POST", f"/api/v2/vault/items/{item_id}/complete", {"v": 1}, auth)
        self.assertEqual(status, 200)
        self.assertEqual(completed["state"], "complete")
        status, payload, _ = self.request_bytes("GET", f"/api/v2/vault/items/{item_id}", {"Cookie": cookie})
        self.assertEqual(status, 200)
        self.assertEqual(payload, parts[0] + parts[1])
        offset = len(parts[0])
        status, ranged, headers = self.request_bytes(
            "GET", f"/api/v2/vault/items/{item_id}",
            {"Cookie": cookie, "Range": f"bytes={offset}-{offset + len(parts[1]) - 1}"})
        self.assertEqual(status, 206)
        self.assertEqual(ranged, parts[1])
        headers = {key.lower(): value for key, value in headers}
        self.assertEqual(headers["accept-ranges"], "bytes")

    def test_migrated_resumable_status_is_owner_scoped_and_cache_private(self):
        cookie, csrf = self.login()
        c = server.db()
        c.execute("UPDATE feature_flags SET enabled=1 WHERE name='resumable_upload'")
        c.commit()
        c.close()
        status, created, _ = self.request(
            "POST", "/api/v2/uploads/resumable",
            {"v": 1, "scope": "home", "path": "", "name": "status.bin", "total_bytes": 1},
            {"Cookie": cookie, "X-CSRF-Token": csrf},
        )
        self.assertEqual(status, 201)
        status, _, _ = self.request("GET", "/api/v2/uploads/resumable/" + created["id"])
        self.assertEqual(status, 401)
        status, status_dto, headers = self.request(
            "GET", "/api/v2/uploads/resumable/" + created["id"], None, {"Cookie": cookie}
        )
        self.assertEqual(status, 200)
        self.assertEqual(set(status_dto), {"request_id", "v", "id", "received_bytes", "total_bytes", "state", "expires"})
        self.assertEqual(status_dto["id"], created["id"])
        self.assertEqual(status_dto["received_bytes"], 0)
        self.assertEqual(status_dto["state"], "created")
        self.assertEqual(status_dto["total_bytes"], 1)
        headers = {key.lower(): value for key, value in headers}
        self.assertEqual(headers["cache-control"], "private, no-store")
        self.assertEqual(headers["vary"], "Cookie, Authorization")
    def test_browser_chunk_response_matches_status_dto(self):
        cookie, csrf = self.login()
        c = server.db()
        c.execute("UPDATE feature_flags SET enabled=1 WHERE name='resumable_upload'")
        c.commit()
        c.close()
        auth = {"Cookie": cookie, "X-CSRF-Token": csrf}
        status, created, _ = self.request(
            "POST", "/api/v2/uploads/resumable",
            {"v": 1, "scope": "home", "path": "", "name": "browser.bin", "total_bytes": 3}, auth)
        self.assertEqual(status, 201)
        conn = http.client.HTTPConnection("127.0.0.1", self.port)
        conn.request("PUT", created["upload_url"], b"abc", {
            **auth, "Content-Type": "application/octet-stream", "Content-Length": "3",
            "Content-Range": "bytes 0-2/3",
        })
        response = conn.getresponse()
        chunk = json.loads(response.read())
        conn.close()
        self.assertEqual(response.status, 200)
        self.assertEqual(set(chunk), {"request_id", "v", "id", "received_bytes",
                                     "total_bytes", "state", "expires"})
        status, current, _ = self.request("GET", created["upload_url"], None, {"Cookie": cookie})
        self.assertEqual(status, 200)
        self.assertEqual({key: chunk[key] for key in ("v", "id", "received_bytes", "total_bytes", "state", "expires")},
                         {key: current[key] for key in ("v", "id", "received_bytes", "total_bytes", "state", "expires")})
    def test_parallel_resumable_accepts_out_of_order_parts_and_completes(self):
        cookie, csrf = self.login()
        c = server.db()
        c.execute("UPDATE feature_flags SET enabled=1 WHERE name='resumable_upload'")
        c.commit(); c.close()
        auth = {"Cookie": cookie, "X-CSRF-Token": csrf}
        part_size = server.UPLOAD_PART_MIN
        total = part_size * 2 + 17
        status, created, _ = self.request(
            "POST", "/api/v2/uploads/resumable",
            {"v": 1, "scope": "home", "path": "", "name": "parallel.bin",
             "total_bytes": total, "part_size": part_size}, auth)
        self.assertEqual(status, 201)
        self.assertEqual(set(created), {"request_id", "v", "id", "expires", "upload_url"})
        payloads = [b"A" * part_size, b"B" * part_size, b"C" * 17]

        def put_part(index):
            start = index * part_size
            payload = payloads[index]
            conn = http.client.HTTPConnection("127.0.0.1", self.port)
            conn.request("PUT", f"{created['upload_url']}?part={index}", payload, {
                **auth, "Content-Type": "application/octet-stream",
                "Content-Length": str(len(payload)),
                "Content-Range": f"bytes {start}-{start + len(payload) - 1}/{total}",
            })
            response = conn.getresponse(); body = json.loads(response.read()); conn.close()
            return response.status, body

        self.assertEqual(put_part(2)[0], 200)
        self.assertEqual(put_part(0)[0], 200)
        status, current, _ = self.request(
            "GET", created["upload_url"] + "?parts=1", None, {"Cookie": cookie})
        self.assertEqual(status, 200)
        self.assertEqual(current["part_size"], part_size)
        self.assertEqual(current["received_parts"], [0, 2])
        self.assertEqual(current["received_bytes"], part_size + 17)
        self.assertEqual(put_part(2)[0], 200)
        status, duplicate, _ = self.request(
            "GET", created["upload_url"] + "?parts=1", None, {"Cookie": cookie})
        self.assertEqual(duplicate["received_bytes"], part_size + 17)
        self.assertEqual(put_part(1)[0], 200)
        status, completed, _ = self.request(
            "POST", "/api/v2/uploads/resumable/complete", {"v": 1, "id": created["id"]}, auth)
        self.assertEqual(status, 201)
        self.assertEqual(completed["state"], "complete")
        target = server.home_root(self._owner_id()) / completed["path"]
        self.assertEqual(target.read_bytes(), b"".join(payloads))

    def test_authenticated_file_download_uses_internal_accel_redirect(self):
        cookie, _ = self.login()
        root = server.home_root(self._owner_id())
        target = root / "accelerated 한글.txt"
        target.write_bytes(b"accelerated")
        status, body, headers = self.request_bytes(
            "GET", "/api/v2/files/download?scope=home&path=" +
            urllib.parse.quote("accelerated 한글.txt"), {"Cookie": cookie})
        self.assertEqual(status, 200)
        self.assertEqual(body, b"")
        headers = {key.lower(): value for key, value in headers}
        self.assertTrue(headers["x-accel-redirect"].startswith("/__shnas_data__/homes/"))
        self.assertIn("accelerated%20%ED%95%9C%EA%B8%80.txt", headers["x-accel-redirect"])
        self.assertEqual(headers["accept-ranges"], "bytes")
        self.assertIn("attachment", headers["content-disposition"])

    def test_paged_file_listing_uses_cursor_without_duplicates(self):
        cookie, _ = self.login()
        root = server.home_root(self._owner_id())
        for index in range(650):
            (root / f"file-{index:04d}.txt").write_text(str(index))
        cursor = ""; paths = []
        for expected_page in (300, 300, 50):
            suffix = f"&cursor={cursor}" if cursor else ""
            status, page, _ = self.request(
                "GET", f"/api/v2/files/list?scope=home&path=&paged=1&limit=300{suffix}",
                None, {"Cookie": cookie})
            self.assertEqual(status, 200)
            self.assertEqual(len(page["items"]), expected_page)
            self.assertEqual(page["total"], 650)
            paths.extend(item["path"] for item in page["items"])
            cursor = page["next_cursor"]
        self.assertEqual(cursor, "")
        self.assertEqual(len(paths), 650)
        self.assertEqual(len(set(paths)), 650)
        self.assertEqual(paths[0], "file-0000.txt")
        self.assertEqual(paths[-1], "file-0649.txt")

    def test_zero_byte_resumable_uses_exact_versioned_dtos(self):
        cookie, csrf = self.login()
        c = server.db()
        c.execute("UPDATE feature_flags SET enabled=1 WHERE name='resumable_upload'")
        c.commit()
        c.close()
        auth = {"Cookie": cookie, "X-CSRF-Token": csrf}
        status, rejected, _ = self.request(
            "POST", "/api/v2/uploads/resumable",
            {"scope": "home", "path": "", "name": "empty.bin", "total_bytes": 0}, auth)
        self.assertEqual(status, 400)
        self.assertEqual(rejected["error"]["code"], "invalid-resumable-dto")
        status, created, _ = self.request(
            "POST", "/api/v2/uploads/resumable",
            {"v": 1, "scope": "home", "path": "", "name": "empty.bin", "total_bytes": 0}, auth)
        self.assertEqual(status, 201)
        self.assertEqual(set(created), {"request_id", "v", "id", "expires", "upload_url"})
        status, completed, _ = self.request(
            "POST", "/api/v2/uploads/resumable/complete", {"v": 1, "id": created["id"]}, auth)
        self.assertEqual(status, 201)
        self.assertEqual(set(completed), {"request_id", "v", "id", "state", "path"})
        self.assertEqual((server.home_root(self._owner_id()) / "empty.bin").read_bytes(), b"")

    def _owner_id(self):
        c = server.db()
        try:
            return c.execute("SELECT id FROM users WHERE username=?", (server.LEGACY_USER,)).fetchone()["id"]
        finally:
            c.close()

    def test_revoke_is_blocked_while_upload_finalizer_is_live(self):
        cookie, csrf = self.login()
        c = server.db()
        c.execute("UPDATE feature_flags SET enabled=1 WHERE name='resumable_upload'")
        owner = c.execute("SELECT * FROM users").fetchone()
        now = int(time.time())
        part = server.internal_dir(server.home_root(owner["id"]), ".uploads") / "live-finalizer-upload-id.part"
        part.write_bytes(b"x")
        c.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,approved,quota_owner_id,generation,finalizing,lease_token,lease_expires,lease_fence) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                  ("live-finalizer-upload-id", owner["id"], "home", "", "visible.bin", 1, 1, "uploading",
                   now + 60, now, now, 1, owner["id"], 2, 1, "lease", now + 60, 3))
        c.commit()
        c.close()
        status, body, _ = self.request(
            "POST", "/api/v2/uploads/resumable/live-finalizer-upload-id/revoke", {"v": 1},
            {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 409)
        self.assertEqual(body["error"]["code"], "upload-state-conflict")
        self.assertTrue(part.exists())
        c = server.db()
        row = c.execute("SELECT state,finalizing,lease_token FROM upload_sessions WHERE id='live-finalizer-upload-id'").fetchone()
        c.close()
        self.assertEqual(tuple(row), ("uploading", 1, "lease"))
    def test_media_index_accepts_only_exact_v1_dto(self):
        cookie, csrf = self.login()
        owner_id = self._owner_id()
        media = server.home_root(owner_id) / "photo.png"
        media.write_bytes(b"\x89PNG\r\n\x1a\n" + b"IEND" + b"\x00" * 8)
        c = server.db()
        c.execute("UPDATE feature_flags SET enabled=1 WHERE name='media'")
        c.commit()
        c.close()
        auth = {"Cookie": cookie, "X-CSRF-Token": csrf}
        status, rejected, _ = self.request(
            "POST", "/api/v2/media/index",
            {"v": 1, "scope": "home", "path": "photo.png", "extra": True}, auth)
        self.assertEqual(status, 400)
        self.assertEqual(rejected["error"]["code"], "invalid-media-dto")
        status, indexed, _ = self.request(
            "POST", "/api/v2/media/index",
            {"v": 1, "scope": "home", "path": "photo.png"}, auth)
        self.assertEqual(status, 201)
        self.assertEqual(set(indexed), {"request_id", "v", "id", "kind", "indexed"})
    @unittest.skipUnless(shutil.which("ffmpeg"), "ffmpeg required")
    def test_http_media_job_executes_nasctl_worker_exactly_once(self):
        cookie, csrf = self.login()
        owner_id = self._owner_id()
        media = server.home_root(owner_id) / "worker.png"
        media.write_bytes(base64.b64decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="))
        c = server.db()
        c.execute("UPDATE feature_flags SET enabled=1 WHERE name='media'")
        c.commit()
        c.close()
        status, queued, _ = self.request(
            "POST", "/api/v2/media/derivatives",
            {"v": 1, "scope": "home", "path": "worker.png", "preset": "thumbnail"},
            {"Cookie": cookie, "X-CSRF-Token": csrf},
        )
        self.assertEqual(status, 202)
        with mock.patch.dict(os.environ, {"NAS_ROOT": str(server.ROOT),
                                           "NAS_MEDIA_ARTIFACT_ROOT": str(server.media_artifact_root()),
                                           "NAS_MEDIA_TOOL": shutil.which("ffmpeg")}):
            c = server.db()
            self.assertEqual(nasctl.run_media_worker_once(c, "media-worker"), "succeeded")
            self.assertIsNone(nasctl.run_media_worker_once(c, "media-worker"))
        row = c.execute("SELECT id,state,attempts,result FROM worker_jobs WHERE id=?", (queued["derivative_id"],)).fetchone()
        c.close()
        self.assertEqual((row["id"], row["state"], row["attempts"]), (queued["derivative_id"], "succeeded", 1))
        self.assertEqual(json.loads(row["result"]), {"state": "succeeded", "derivative_id": queued["derivative_id"]})
        status, body, headers = self.request_bytes(
            "GET", "/api/v2/media/derivatives/" + queued["derivative_id"] + "/artifact",
            {"Cookie": cookie})
        self.assertEqual(status, 200)
        self.assertTrue(body.startswith(b"\xff\xd8\xff"))
        self.assertTrue(body.endswith(b"\xff\xd9"))
        self.assertEqual(dict((key.lower(), value) for key, value in headers)["content-type"], "image/jpeg")
        self.assertEqual(dict((key.lower(), value) for key, value in headers)["cache-control"], "private, no-store")
        c = server.db()
        c.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,?,?,?,?)",
                  ("media-other", "media-other", "user", server.pbkdf2("other-password"), 1024,
                   "active", 0, 0, int(time.time())))
        c.commit()
        c.close()
        other_cookie, _ = self.login("media-other", "other-password")
        status, hidden, _ = self.request(
            "GET", "/api/v2/media/derivatives/" + queued["derivative_id"] + "/artifact",
            None, {"Cookie": other_cookie})
        self.assertEqual(status, 404)
        self.assertEqual(hidden["error"]["code"], "not-found")
        status, _, _ = self.request("GET", "/api/v2/media/derivatives/" + queued["derivative_id"] + "/artifact")
        self.assertEqual(status, 401)

    def test_worker_runtime_uses_exhaustion_aware_recovery(self):
        c = server.db()
        c.execute("INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,max_attempts,created,updated) VALUES(?,?,?,?,?,?,?,?,?,?)",
                  ("exhausted", "media", "running", "{}", "worker", 1, 3, 3, 0, 0))
        c.execute("INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,max_attempts,created,updated) VALUES(?,?,?,?,?,?,?,?,?,?)",
                  ("retryable", "media", "running", "{}", "worker", 1, 2, 3, 0, 0))
        c.commit()
        c.close()
        self.assertEqual(server.recover_worker_leases(2), 2)
        c = server.db()
        states = dict(c.execute("SELECT id,state FROM worker_jobs WHERE id IN ('exhausted','retryable')"))
        c.close()
        self.assertEqual(states, {"exhausted": "failed", "retryable": "queued"})

    def test_share_lifecycle_expiry_revocation_and_v1_shared_golden(self):
        cookie, csrf = self.login()
        shared = server.shared_root()
        (shared / "public.txt").write_text("public")
        status, _, _ = self.request("POST", "/api/v2/shares", {"scope": "shared", "path": "public.txt", "expires": int(time.time()) - 1}, {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 400)
        status, share, _ = self.request("POST", "/api/v2/shares", {"scope": "shared", "path": "public.txt"}, {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 201)
        conn = http.client.HTTPConnection("127.0.0.1", self.port)
        conn.request("GET", "/s/" + share["id"])
        response = conn.getresponse()
        self.assertEqual(response.status, 200)
        self.assertEqual(response.read(), b"public")
        conn.close()
        status, revoked, _ = self.request("DELETE", "/api/v2/shares/" + share["id"] + "?scope=shared", None, {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 200)
        self.assertTrue(revoked["revoked"])
        status, error, _ = self.request("GET", "/s/" + share["id"])
        self.assertEqual(status, 404)
        self.assertEqual(error["error"], "공유 링크가 만료되었거나 없습니다")
        status, legacy, _ = self.request("POST", "/api/shares", {"scope": "home", "path": "public.txt"}, {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 201)
        self.assertIn("id", legacy)
        status, _, _ = self.request("POST", "/api/v2/shares", {"scope": "shared", "path": "public.txt"})
        self.assertEqual(status, 401)
    def test_real_handler_enforces_csrf_rbac_root_and_unknown_retire(self):
        cookie, csrf = self.login()
        status, _, _ = self.request("POST", "/api/v2/files/delete", {"scope": "home", "path": ""},
                                    {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 400)
        status, data, _ = self.request("POST", "/api/v2/files/delete", {"scope": "home", "path": ""},
                                       {"Cookie": cookie})
        self.assertEqual(status, 403)
        self.assertEqual(data["error"]["code"], "csrf-invalid")
        status, _, _ = self.request("POST", "/api/rename", {"path": "", "name": "escaped"},
                                    {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 400)
        status, data, _ = self.request("DELETE", "/api/v2/admin/users/not-a-user", None,
                                       {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 404)
        self.assertEqual(data["error"]["code"], "user-not-found")
        status, created, _ = self.request("POST", "/api/v2/admin/users",
                                          {"username": "member", "password": "member-pass-123", "role": "user", "quota_bytes": 1024},
                                          {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 201)
        member_cookie, member_csrf = self.login("member", "member-pass-123")
        status, data, _ = self.request("DELETE", "/api/v2/admin/users/" + created["user"]["id"], None,
                                       {"Cookie": member_cookie, "X-CSRF-Token": member_csrf})
        self.assertEqual(status, 403)
        self.assertEqual(data["error"]["code"], "forbidden")
    def test_admin_rejects_invalid_new_username(self):
        cookie, csrf = self.login()
        status, data, _ = self.request(
            "POST", "/api/v2/admin/users",
            {"username": "invalid user", "password": "member-pass-123", "role": "user"},
            {"Cookie": cookie, "X-CSRF-Token": csrf},
        )
        self.assertEqual(status, 400)
        self.assertEqual(data["error"]["code"], "invalid-username")

    def test_shared_storage_route_reports_unmetered_policy(self):
        cookie, _ = self.login()
        status, data, _ = self.request(
            "GET",
            "/api/v2/storage?scope=shared",
            None,
            {"Cookie": cookie},
        )
        self.assertEqual(status, 200)
        self.assertEqual(data["policy"], "global-unmetered")
        self.assertIn("used", data)

    def test_scoped_storage_reports_home_and_team_usage_separately(self):
        cookie, csrf = self.login()
        owner_id = self._owner_id()
        (server.home_root(owner_id) / "home.bin").write_bytes(b"home")
        status, home, _ = self.request(
            "GET", "/api/v2/storage?scope=home", None, {"Cookie": cookie})
        self.assertEqual(status, 200)
        self.assertEqual(home["policy"], "per-user-quota")
        self.assertEqual(home["used"], 4)
        self.assertEqual(home["quota_bytes"], server.default_quota("admin"))

        status, created, _ = self.request(
            "POST", "/api/v2/folders", {"v": 1, "name": "Capacity folder"},
            {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 201)
        folder_id = created["id"]
        folder_root = server.team_folder_root(folder_id)
        (folder_root / "team.bin").write_bytes(b"team-data")
        status, quota, _ = self.request(
            "POST", "/api/v2/folders/quota",
            {"v": 1, "folder_id": folder_id, "quota_bytes": 20},
            {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 200)
        self.assertEqual(quota["usage_bytes"], 9)

        status, team, _ = self.request(
            "GET", "/api/v2/storage?scope=team:" + folder_id,
            None, {"Cookie": cookie})
        self.assertEqual(status, 200)
        self.assertEqual(team["policy"], "team-quota")
        self.assertEqual(team["used"], 9)
        self.assertEqual(team["quota_bytes"], 20)
        self.assertEqual(team["total"], 20)
        self.assertEqual(team["free"], 11)

        status, home_again, _ = self.request(
            "GET", "/api/v2/storage?scope=home", None, {"Cookie": cookie})
        self.assertEqual(status, 200)
        self.assertEqual(home_again["used"], 4)

    def test_negative_content_length_is_rejected(self):
        conn = http.client.HTTPConnection("127.0.0.1", self.port)
        conn.request("POST", "/api/v2/login", b"", {
            "Content-Length": "-1",
            "Content-Type": "application/json",
        })
        response = conn.getresponse()
        self.assertEqual(response.status, 400)
        response.read()
        conn.close()

    def test_file_mutations_reject_destination_collisions(self):
        cookie, csrf = self.login()
        c = server.db()
        admin = c.execute("SELECT * FROM users WHERE username=?", (server.LEGACY_USER,)).fetchone()
        c.close()
        root = server.home_root(admin["id"])
        (root / "source.txt").write_text("source")
        (root / "target").mkdir()
        (root / "target" / "source.txt").write_text("existing")
        for action in ("copy", "move"):
            status, data, _ = self.request(
                "POST",
                "/api/v2/files/" + action,
                {"scope": "home", "path": "source.txt", "destination": "target"},
                {"Cookie": cookie, "X-CSRF-Token": csrf},
            )
            self.assertEqual(status, 409)
            self.assertEqual(data["error"]["code"], "destination-exists")
        (root / "renamed.txt").write_text("existing")
        status, data, _ = self.request(
            "POST",
            "/api/v2/files/rename",
            {"scope": "home", "path": "source.txt", "name": "renamed.txt"},
            {"Cookie": cookie, "X-CSRF-Token": csrf},
        )
        self.assertEqual(status, 409)
        self.assertEqual(data["error"]["code"], "destination-exists")
        shared = server.shared_root()
        (shared / "v1-source").write_text("source")
        (shared / "v1-target").write_text("existing")
        status, data, _ = self.request(
            "POST", "/api/rename", {"path": "v1-source", "name": "v1-target"},
            {"Cookie": cookie, "X-CSRF-Token": csrf},
        )
        self.assertEqual(status, 409)
        self.assertEqual(data["error"], "destination-exists")

    def test_upload_control_remains_keyboard_focusable(self):
        html = (WEB_ROOT / "index.html").read_text()
        css = (WEB_ROOT / "app.css").read_text()
        self.assertIn('id="fileInput" type="file"', html)
        self.assertIn('.upload input[type="file"]{display:block!important;', css)
        self.assertIn(".upload:focus-within{outline:", css)

    def test_v2_bootstrap_destination_and_admin_invariants(self):
        c = server.db()
        admin = c.execute("SELECT * FROM users WHERE username=?", (server.LEGACY_USER,)).fetchone()
        c.execute("UPDATE users SET username='admin',state='password_change_required',must_change_password=1 WHERE id=?", (admin["id"],))
        c.commit()
        c.close()
        old_token = server.BOOTSTRAP_TOKEN
        server.BOOTSTRAP_TOKEN = "bootstrap-test"
        try:
            status, data, _ = self.request("POST", "/api/v2/login", {"username": "admin", "password": server.LEGACY_PASSWORD})
            self.assertEqual(status, 401)
            self.assertEqual(data["error"]["code"], "bootstrap-token-required")
            status, data, headers = self.request("POST", "/api/v2/login", {"username": "admin", "password": server.LEGACY_PASSWORD, "bootstrap_token": "bootstrap-test"})
            self.assertEqual(status, 200)
            cookie = "; ".join(value.split(";", 1)[0] for key, value in headers if key.lower() == "set-cookie")
            csrf = data["csrf"]
        finally:
            server.BOOTSTRAP_TOKEN = old_token
        c = server.db()
        c.execute("UPDATE users SET state='active',must_change_password=0 WHERE id=?", (admin["id"],))
        c.execute("UPDATE sessions SET restricted=0 WHERE user_id=?", (admin["id"],))
        c.commit()
        c.close()
        root = server.home_root(admin["id"])
        (root / "parent" / "child").mkdir(parents=True)
        for action in ("copy", "move"):
            status, data, _ = self.request("POST", "/api/v2/files/" + action,
                                           {"scope": "home", "path": "parent", "destination": "parent/child"},
                                           {"Cookie": cookie, "X-CSRF-Token": csrf})
            self.assertEqual(status, 409)
            self.assertEqual(data["error"]["code"], "invalid-destination")
        status, data, _ = self.request("POST", "/api/v2/admin/users/" + admin["id"] + "/state", {"state": "disabled"},
                                       {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 409)
        self.assertEqual(data["error"]["code"], "self-disable-unsupported")
        status, data, _ = self.request("DELETE", "/api/v2/admin/users/" + admin["id"], None,
                                       {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 409)
        self.assertEqual(data["error"]["code"], "self-retire-unsupported")
        c = server.db()
        c.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,?,?,?,?)", ("other-admin", "other-admin", "admin", server.pbkdf2("other-admin-pass"), 1024, "active", 0, 0, int(time.time())))
        c.commit()
        c.close()
        status, _, _ = self.request("POST", "/api/v2/admin/users/other-admin/state", {"state": "disabled"},
                                    {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 200)
        status, data, _ = self.request("POST", "/api/v2/admin/users/" + admin["id"] + "/state", {"state": "disabled"},
                                       {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 409)
        self.assertEqual(data["error"]["code"], "self-disable-unsupported")
        status, data, _ = self.request("DELETE", "/api/v2/admin/users/other-admin", None,
                                       {"Cookie": cookie, "X-CSRF-Token": csrf})
        self.assertEqual(status, 200)


class PreparationMigrationTests(ServerTestCase):
    def test_preparation_migration_keeps_legacy_tables_and_flags_disabled(self):
        server.initialize()
        c = server.db()
        try:
            self.assertEqual(c.execute("PRAGMA table_info(shares)").fetchall()[0]["name"], "id")
            self.assertEqual(c.execute("PRAGMA table_info(versions)").fetchall()[0]["name"], "id")
            self.assertEqual([tuple(row) for row in c.execute("SELECT enabled FROM feature_flags").fetchall()], [(0,)] * 7)
            self.assertIsNotNone(c.execute("SELECT name FROM sqlite_master WHERE name='worker_jobs'").fetchone())
        finally:
            c.close()
    def test_concurrent_database_open_has_one_serialized_migration_owner(self):
        barrier = threading.Barrier(3)
        errors = []
        versions = []
        def open_database():
            barrier.wait()
            try:
                c = server._db()
                versions.append(c.execute("SELECT MAX(version) FROM schema_migrations").fetchone()[0])
                c.close()
            except Exception as error:
                errors.append(error)
        threads = [threading.Thread(target=open_database) for _ in range(2)]
        for thread in threads:
            thread.start()
        barrier.wait()
        for thread in threads:
            thread.join()
        self.assertEqual(errors, [])
        self.assertEqual(versions, [46, 46])
    def test_notification_migration_preserves_legacy_id_and_live_lease(self):
        server.initialize()
        c = server.db()
        owner_id = c.execute("SELECT id FROM users").fetchone()["id"]
        now = int(time.time())
        c.execute("DROP TABLE notification_events")
        c.execute("CREATE TABLE notification_events(id TEXT PRIMARY KEY,owner_id TEXT REFERENCES users(id),kind TEXT NOT NULL,payload TEXT NOT NULL,delivery_key TEXT NOT NULL UNIQUE,state TEXT NOT NULL CHECK(state IN ('queued','running','sent','failed')),created INTEGER NOT NULL,updated INTEGER NOT NULL,owner TEXT,lease_expires INTEGER NOT NULL DEFAULT 0,lease_fence INTEGER NOT NULL DEFAULT 0,attempts INTEGER NOT NULL DEFAULT 0,max_attempts INTEGER NOT NULL DEFAULT 3,retry_at INTEGER NOT NULL DEFAULT 0,last_error TEXT)")
        c.execute("INSERT INTO notification_events(id,owner_id,kind,payload,delivery_key,state,created,updated) VALUES(?,?,?,?,?,?,?,?)",
                  ("legacy-event-id", owner_id, "legacy", '{"version":1,"payload":{}}', "legacy-delivery-key", "queued", 1, 1))
        c.execute("INSERT INTO notification_events VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                  ("live-event-id", owner_id, "legacy", '{"version":1,"payload":{}}', "live-delivery-key", "running", 1, 1, "worker-live", now + 60, 4, 1, 3, 0, None))
        c.execute("INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,created,updated,lease_fence,retry_at,max_attempts,last_error,delivery_key,submitter_id,result) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                  ("live-job-id", "media", "running", '{"v":1}', "media-worker", now + 60, 2, 1, 1, 7, now + 30, 3, None, "live-job-key", owner_id, '{"state":"succeeded","derivative_id":"opaque"}'))
        c.execute("DELETE FROM schema_migrations WHERE version=20")
        c.commit()
        c.close()
        c = server.db()
        legacy = c.execute("SELECT id,delivery_key,state,owner,lease_expires,attempts,lease_fence,retry_at,max_attempts,last_error FROM notification_events WHERE id='legacy-event-id'").fetchone()
        live = c.execute("SELECT id,state,owner,lease_expires,attempts,lease_fence FROM notification_events WHERE id='live-event-id'").fetchone()
        migration = c.execute("SELECT version FROM schema_migrations WHERE version=20").fetchone()
        job = c.execute("SELECT id,owner,lease_expires,attempts,lease_fence,retry_at,result FROM worker_jobs WHERE id='live-job-id'").fetchone()
        c.close()
        self.assertEqual(tuple(legacy), ("legacy-event-id", "legacy-delivery-key", "queued", None, 0, 0, 0, 0, 3, None))
        self.assertEqual(tuple(live), ("live-event-id", "running", "worker-live", now + 60, 1, 4))
        self.assertEqual(tuple(job), ("live-job-id", "media-worker", now + 60, 2, 7, now + 30, '{"state":"succeeded","derivative_id":"opaque"}'))
        self.assertEqual(migration["version"], 20)
    def test_notification_migration_rejects_each_incompatible_adopted_schema(self):
        cases = (
            ("type", "TEXT NOT NULL CHECK(state IN ('queued','running','sent','failed'))", "INTEGER", "INTEGER NOT NULL DEFAULT 0", None),
            ("nullability", "TEXT NOT NULL CHECK(state IN ('queued','running','sent','failed'))", "TEXT", "INTEGER DEFAULT 0", None),
            ("default", "TEXT NOT NULL CHECK(state IN ('queued','running','sent','failed'))", "TEXT", "INTEGER NOT NULL DEFAULT 1", None),
            ("check", "TEXT NOT NULL", "TEXT", "INTEGER NOT NULL DEFAULT 0", None),
            ("index", "TEXT NOT NULL CHECK(state IN ('queued','running','sent','failed'))", "TEXT", "INTEGER NOT NULL DEFAULT 0", "CREATE INDEX notification_events_worker_idx ON notification_events(created,state,retry_at)"),
        )
        original_root, original_db = server.ROOT, server.DB
        try:
            for name, state_decl, owner_decl, lease_decl, index_sql in cases:
                with self.subTest(name=name), tempfile.TemporaryDirectory() as directory:
                    server.ROOT = Path(directory).resolve()
                    server.DB = server.ROOT / ".shnas.db"
                    server.initialize()
                    c = server.db()
                    c.execute("DROP TABLE notification_events")
                    c.execute("CREATE TABLE notification_events(id TEXT PRIMARY KEY,owner_id TEXT REFERENCES users(id),kind TEXT NOT NULL,payload TEXT NOT NULL,delivery_key TEXT NOT NULL UNIQUE,state %s,created INTEGER NOT NULL,updated INTEGER NOT NULL,owner %s,lease_expires %s,lease_fence INTEGER NOT NULL DEFAULT 0,attempts INTEGER NOT NULL DEFAULT 0,max_attempts INTEGER NOT NULL DEFAULT 3,retry_at INTEGER NOT NULL DEFAULT 0,last_error TEXT)" % (state_decl, owner_decl, lease_decl))
                    if index_sql:
                        c.execute(index_sql)
                    c.execute("DELETE FROM schema_migrations WHERE version=20")
                    c.commit()
                    c.close()
                    with self.assertRaisesRegex(RuntimeError, "notification-schema-incompatible"):
                        server.db()
        finally:
            server.ROOT, server.DB = original_root, original_db
    def test_pre_v4_populated_rows_backfill_the_single_bootstrap_principal(self):
        c = __import__("sqlite3").connect(server.DB)
        try:
            c.executescript("""CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL); CREATE TABLE favorites(path TEXT PRIMARY KEY, created INTEGER); CREATE TABLE shares(id TEXT PRIMARY KEY,path TEXT,expires INTEGER,created INTEGER); CREATE TABLE activity(id INTEGER PRIMARY KEY AUTOINCREMENT, action TEXT,path TEXT,detail TEXT,created INTEGER); CREATE TABLE versions(id TEXT PRIMARY KEY,path TEXT,storage TEXT,size INTEGER,created INTEGER); CREATE TABLE users(id TEXT PRIMARY KEY, username TEXT, role TEXT, password_verifier TEXT, quota_bytes INTEGER, state TEXT, must_change_password INTEGER, session_epoch INTEGER, created INTEGER); CREATE TABLE sessions(id TEXT PRIMARY KEY,user_id TEXT,csrf TEXT,expires INTEGER,epoch INTEGER,revoked INTEGER,restricted INTEGER,created INTEGER); CREATE TABLE user_usage(user_id TEXT PRIMARY KEY,bytes INTEGER,calculated INTEGER); CREATE TABLE quota_reservations(id TEXT PRIMARY KEY,user_id TEXT,bytes INTEGER,created INTEGER,expires INTEGER); CREATE TABLE legacy_migration_entries(path TEXT PRIMARY KEY,status TEXT,target TEXT,updated INTEGER);""")
            c.executemany("INSERT INTO schema_migrations VALUES(?,0)", [(1,), (2,), (3,)])
            c.execute("INSERT INTO users VALUES('legacy','tester','admin','x',1,'active',0,0,1)")
            c.execute("INSERT INTO shares VALUES('share','file',1,1)")
            c.execute("INSERT INTO versions VALUES('version','file','stored',1,1)")
            c.commit()
        finally:
            c.close()
        c = server.db()
        try:
            self.assertEqual(c.execute("SELECT owner_id FROM shares").fetchone()[0], "legacy")
            self.assertEqual(c.execute("SELECT owner_id FROM versions").fetchone()[0], "legacy")
        finally:
            c.close()
    def test_pre_v9_populated_worker_and_upload_rows_migrate_without_rewriting_ids(self):
        c = __import__("sqlite3").connect(server.DB)
        try:
            c.executescript("""CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL);
CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL UNIQUE,role TEXT NOT NULL,password_verifier TEXT NOT NULL,quota_bytes INTEGER NOT NULL,state TEXT NOT NULL,must_change_password INTEGER NOT NULL,session_epoch INTEGER NOT NULL,created INTEGER NOT NULL);
CREATE TABLE shares(id TEXT PRIMARY KEY,path TEXT,expires INTEGER,created INTEGER,owner_id TEXT,scope TEXT NOT NULL DEFAULT 'shared',revoked INTEGER NOT NULL DEFAULT 0,password_verifier TEXT,max_downloads INTEGER NOT NULL DEFAULT 0,download_count INTEGER NOT NULL DEFAULT 0,upload_only INTEGER NOT NULL DEFAULT 0);
CREATE TABLE versions(id TEXT PRIMARY KEY,path TEXT,storage TEXT,size INTEGER,created INTEGER,owner_id TEXT,scope TEXT NOT NULL DEFAULT 'shared',original_name TEXT);
CREATE TABLE worker_jobs(id TEXT PRIMARY KEY,worker TEXT NOT NULL,state TEXT NOT NULL,payload TEXT NOT NULL,owner TEXT,lease_expires INTEGER NOT NULL DEFAULT 0,attempts INTEGER NOT NULL DEFAULT 0,created INTEGER NOT NULL,updated INTEGER NOT NULL);
CREATE TABLE upload_sessions(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL,scope TEXT NOT NULL,path TEXT NOT NULL,name TEXT NOT NULL,total_bytes INTEGER NOT NULL,received_bytes INTEGER NOT NULL DEFAULT 0,state TEXT NOT NULL,expires INTEGER NOT NULL,created INTEGER NOT NULL,updated INTEGER NOT NULL,reservation_id TEXT,idempotency_key TEXT,approved INTEGER NOT NULL DEFAULT 1);
CREATE UNIQUE INDEX upload_sessions_idempotency_idx ON upload_sessions(owner_id,idempotency_key) WHERE idempotency_key IS NOT NULL;
CREATE TABLE security_credentials(user_id TEXT PRIMARY KEY,totp_secret BLOB,totp_last_counter INTEGER NOT NULL DEFAULT -1,created INTEGER NOT NULL);
CREATE TABLE share_transfers(id INTEGER PRIMARY KEY AUTOINCREMENT,share_id TEXT NOT NULL,started INTEGER NOT NULL,completed INTEGER,bytes INTEGER NOT NULL DEFAULT 0,state TEXT NOT NULL);""")
            c.executemany("INSERT INTO schema_migrations VALUES(?,0)", [(version,) for version in range(1, 9)])
            c.execute("INSERT INTO users VALUES('owner-opaque','owner','admin','x',1000,'active',0,0,1)")
            c.execute("INSERT INTO worker_jobs VALUES('job-opaque','media','queued','{}',NULL,0,1,3,4)")
            c.execute("INSERT INTO upload_sessions VALUES('done-opaque','owner-opaque','home','folder','file.bin',10,10,'complete',20,1,2,'reservation','key-done',1)")
            c.execute("INSERT INTO upload_sessions VALUES('active-opaque','owner-opaque','home','folder','file.bin',10,4,'uploading',20,1,2,'reservation-active','key-active',1)")
            c.commit()
        finally:
            c.close()
        c = server.db()
        try:
            self.assertEqual(tuple(c.execute("SELECT id,attempts,max_attempts,delivery_key,lease_fence,retry_at FROM worker_jobs").fetchone()), ("job-opaque", 1, 3, None, 0, 0))
            c.execute("INSERT INTO worker_jobs(id,worker,state,payload,created,updated) VALUES(?,?,?,?,?,?)", ("archive-opaque", "archive_dedup", "queued", '{"v":1}', 5, 5))
            self.assertEqual(c.execute("SELECT worker FROM worker_jobs WHERE id='archive-opaque'").fetchone()["worker"], "archive_dedup")
            c.execute("INSERT INTO notification_events(id,owner_id,kind,payload,delivery_key,state,created,updated) VALUES(?,?,?,?,?,?,?,?)", ("event-opaque", "owner-opaque", "test", '{"v":1}', "event-key", "running", 1, 1))
            self.assertEqual(c.execute("SELECT state FROM notification_events WHERE id='event-opaque'").fetchone()["state"], "running")
            fence = nasctl.claim_worker_job(c, "media", "job-opaque", "worker-a", now=100, ttl=10)
            self.assertEqual(fence, 1)
            self.assertTrue(nasctl.heartbeat_worker_job(c, "job-opaque", "worker-a", fence, now=101, ttl=10))
            self.assertEqual(nasctl.fail_worker_job(c, "job-opaque", "worker-a", fence, "retry", now=102), "queued")
            self.assertEqual(tuple(c.execute("SELECT state,retry_at,attempts FROM worker_jobs WHERE id='job-opaque'").fetchone()), ("queued", 162, 2))
            fence = nasctl.claim_worker_job(c, "media", "job-opaque", "worker-a", now=162, ttl=10)
            self.assertEqual(fence, 2)
            self.assertTrue(nasctl.heartbeat_worker_job(c, "job-opaque", "worker-a", fence, now=163, ttl=10))
            self.assertTrue(nasctl.complete_worker_job(c, "job-opaque", "worker-a", fence, now=164))
            self.assertEqual(tuple(c.execute("SELECT id,quota_owner_id,generation,finalizing FROM upload_sessions WHERE id='active-opaque'").fetchone()), ("active-opaque", "owner-opaque", 0, 0))
            self.assertEqual(tuple(c.execute("SELECT id,quota_owner_id FROM upload_sessions WHERE id='done-opaque'").fetchone()), ("done-opaque", "owner-opaque"))
            with self.assertRaises(__import__("sqlite3").IntegrityError):
                c.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,approved,quota_owner_id,generation,finalizing) VALUES('duplicate-active','owner-opaque','home','folder','file.bin',1,0,'created',30,1,1,1,'owner-opaque',0,0)")
            c.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,approved,quota_owner_id,generation,finalizing) VALUES('new-complete','owner-opaque','home','folder','file.bin',1,1,'complete',30,1,1,1,'owner-opaque',0,0)")
        finally:
            c.close()
    def test_pre_v4_rows_without_users_adopt_bootstrap_before_backfill(self):
        c = __import__("sqlite3").connect(server.DB)
        try:
            c.executescript("""CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL); CREATE TABLE favorites(path TEXT PRIMARY KEY, created INTEGER); CREATE TABLE shares(id TEXT PRIMARY KEY,path TEXT,expires INTEGER,created INTEGER); CREATE TABLE activity(id INTEGER PRIMARY KEY AUTOINCREMENT, action TEXT,path TEXT,detail TEXT,created INTEGER); CREATE TABLE versions(id TEXT PRIMARY KEY,path TEXT,storage TEXT,size INTEGER,created INTEGER); CREATE TABLE users(id TEXT PRIMARY KEY, username TEXT, role TEXT, password_verifier TEXT, quota_bytes INTEGER, state TEXT, must_change_password INTEGER, session_epoch INTEGER, created INTEGER); CREATE TABLE sessions(id TEXT PRIMARY KEY,user_id TEXT,csrf TEXT,expires INTEGER,epoch INTEGER,revoked INTEGER,restricted INTEGER,created INTEGER); CREATE TABLE user_usage(user_id TEXT PRIMARY KEY,bytes INTEGER,calculated INTEGER); CREATE TABLE quota_reservations(id TEXT PRIMARY KEY,user_id TEXT,bytes INTEGER,created INTEGER,expires INTEGER); CREATE TABLE legacy_migration_entries(path TEXT PRIMARY KEY,status TEXT,target TEXT,updated INTEGER);""")
            c.executemany("INSERT INTO schema_migrations VALUES(?,0)", [(1,), (2,), (3,)])
            c.execute("INSERT INTO shares VALUES('opaque-share','file',1,1)")
            c.execute("INSERT INTO versions VALUES('opaque-version','file','stored',1,1)")
            c.commit()
        finally:
            c.close()
        c = server.db()
        try:
            owner = c.execute("SELECT id FROM users").fetchone()["id"]
            self.assertEqual(tuple(c.execute("SELECT id,owner_id FROM shares").fetchone()), ("opaque-share", owner))
            self.assertEqual(tuple(c.execute("SELECT id,owner_id FROM versions").fetchone()), ("opaque-version", owner))
        finally:
            c.close()
    def test_smart_observations_require_allowlisted_local_source(self):
        server.initialize()
        old = os.environ.get("NAS_SMART_ALLOWLIST")
        os.environ["NAS_SMART_ALLOWLIST"] = "disk0"
        c = server.db(); c.execute("UPDATE feature_flags SET enabled=1 WHERE name='smart_ingest'"); c.commit(); c.close()
        try:
            server.ingest_smart_observation("disk0", {"healthy": True})
            with self.assertRaises(PermissionError):
                server.ingest_smart_observation("disk1", {})
            with self.assertRaises(PermissionError):
                server.ingest_smart_observation("/dev/sda", {})
        finally:
            if old is None:
                del os.environ["NAS_SMART_ALLOWLIST"]
            else:
                os.environ["NAS_SMART_ALLOWLIST"] = old

class DurableLeaseTests(ServerTestCase):
    def test_migration_persists_upload_and_transfer_fences(self):
        server.initialize()
        c = server.db()
        try:
            upload_columns = {row["name"] for row in c.execute("PRAGMA table_info(upload_sessions)")}
            transfer_columns = {row["name"] for row in c.execute("PRAGMA table_info(share_transfers)")}
            self.assertTrue({"quota_owner_id", "generation", "finalizing", "lease_fence"} <= upload_columns)
            self.assertTrue({"owner_id", "lease_token", "lease_expires", "lease_fence"} <= transfer_columns)
        finally:
            c.close()

    def test_stale_share_completion_cannot_consume_or_release_count(self):
        server.initialize()
        c = server.db()
        try:
            owner = c.execute("SELECT id FROM users").fetchone()["id"]
            now = int(time.time())
            c.execute("INSERT INTO shares(id,path,expires,created,owner_id,scope,revoked,password_verifier,max_downloads,download_count,upload_only) VALUES(?,?,?,?,?,?,?,?,?,?,?)", ("share", "", 0, now, owner, "home", 0, None, 1, 0, 0))
            c.commit()
        finally:
            c.close()
        transfer, error = server.authorize_share("share", "", True)
        self.assertIsNone(error)
        self.assertFalse(server.finish_share_transfer(transfer["transfer_id"], True, 1, "stale", transfer["transfer_fence"]))
        self.assertTrue(server.finish_share_transfer(transfer["transfer_id"], True, 1, transfer["transfer_token"], transfer["transfer_fence"]))
        c = server.db()
        try:
            self.assertEqual(c.execute("SELECT download_count FROM shares WHERE id='share'").fetchone()["download_count"], 1)
            self.assertEqual(c.execute("SELECT state FROM share_transfers WHERE id=?", (transfer["transfer_id"],)).fetchone()["state"], "completed")
        finally:
            c.close()

    def test_restart_reconciliation_releases_expired_quota_owner_reservation(self):
        server.initialize()
        c = server.db()
        try:
            user = c.execute("SELECT id FROM users").fetchone()["id"]
            now = int(time.time())
            c.execute("INSERT INTO quota_reservations(id,user_id,bytes,created,expires) VALUES(?,?,?,?,?)", ("expired-reservation", user, 1, now - 2, now - 1))
            c.commit()
            server.reconcile_upload_sessions(c, now)
            self.assertIsNone(c.execute("SELECT 1 FROM quota_reservations WHERE id='expired-reservation'").fetchone())
        finally:
            c.close()

    def test_upload_heartbeat_rejects_stale_fence(self):
        server.initialize()
        c = server.db()
        try:
            user = c.execute("SELECT id FROM users").fetchone()["id"]
            now = int(time.time())
            c.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,quota_owner_id,lease_token,lease_expires,lease_fence) VALUES(?,?,?,?,?,?,0,'created',?,?,?,?,?,?,?)", ("upload", user, "home", "", "x", 0, now + 60, now, now, user, "live", now + 10, 2))
            c.commit()
        finally:
            c.close()
        self.assertFalse(server.heartbeat_upload_lease("upload", "live", 1, now))
        self.assertTrue(server.heartbeat_upload_lease("upload", "live", 2, now))
class SecuritySearchTests(ServerTestCase):
    def test_totp_replay_and_recovery_hash(self):
        secret = b"01234567890123456789"
        counter = int(time.time()) // 30
        self.assertEqual(server.verify_totp(secret, server.totp(secret, counter), counter), None)
        self.assertNotIn("plain", server.pbkdf2("plain"))

    def test_search_is_bounded_and_scoped(self):
        root = server.ROOT / "home"; root.mkdir(parents=True)
        (root / "match.txt").write_text("needle")
        (root / "large.txt").write_bytes(b"needle" + b"x" * 262144)
        self.assertEqual([x["path"] for x in server.search_files(root, "needle")], ["match.txt"])
        with self.assertRaises(ValueError): server.scoped_path(root, "../outside")

    def test_audit_redaction_and_csv_injection(self):
        self.assertIn("[redacted]", server.audit_detail("token=secret"))
        self.assertEqual(server.csv_cell("=SUM(1,1)")[1], "'")
    def test_totp_aead_is_versioned_and_tamper_fails_closed(self):
        keyring = json.dumps({"7": base64.b64encode(b"k" * 32).decode()})
        with mock.patch.dict(os.environ, {"NAS_TOTP_KEYRING": keyring, "NAS_TOTP_ACTIVE_KEY_VERSION": "7"}):
            encrypted = server.protect_secret(b"01234567890123456789")
            self.assertEqual((encrypted[0], int.from_bytes(encrypted[1:5], "big")), (2, 7))
            self.assertEqual(server.unprotect_secret(encrypted, 7), b"01234567890123456789")
            with self.assertRaises(server.SecretTamperedError):
                server.unprotect_secret(encrypted[:-1] + bytes([encrypted[-1] ^ 1]), 7)

    def test_totp_is_rewrapped_and_rotated_without_changing_secret(self):
        server.initialize()
        secret = b"shnas-totp-secret!!"
        key_one = base64.b64encode(b"1" * 32).decode()
        key_two = base64.b64encode(b"2" * 32).decode()
        with mock.patch.dict(os.environ, {"NAS_TOTP_KEYRING": json.dumps({"1": key_one}),
                                          "NAS_TOTP_ACTIVE_KEY_VERSION": "1"}):
            encrypted = server.protect_secret(secret, 1)
            c = server.db()
            owner = c.execute("SELECT id FROM users").fetchone()["id"]
            c.execute("INSERT INTO security_credentials(user_id,totp_secret,totp_key_version,totp_last_counter,created) VALUES(?,?,?,?,?) ON CONFLICT(user_id) DO UPDATE SET totp_secret=excluded.totp_secret,totp_key_version=excluded.totp_key_version,totp_last_counter=excluded.totp_last_counter",
                      (owner, encrypted, 1, -1, int(time.time())))
            c.commit()
            c.close()
            server.initialize()
            c = server.db()
            migrated = c.execute("SELECT totp_secret,totp_key_version FROM security_credentials").fetchone()
            self.assertEqual(server.unprotect_secret(migrated["totp_secret"], 1), secret)
            c.close()
        with mock.patch.dict(os.environ, {"NAS_TOTP_KEYRING": json.dumps({"1": key_one, "2": key_two}),
                                          "NAS_TOTP_ACTIVE_KEY_VERSION": "2"}):
            server.initialize()
            c = server.db()
            rotated = c.execute("SELECT totp_secret,totp_key_version FROM security_credentials").fetchone()
            self.assertEqual(rotated["totp_key_version"], 2)
            self.assertEqual(server.unprotect_secret(rotated["totp_secret"], 2), secret)
            c.close()

    def test_recursive_audit_redaction_and_control_prefixed_csv(self):
        detail = server.audit_detail({"token": "secret", "nested": [{"password": "p"}]})
        self.assertNotIn("secret", detail)
        self.assertNotIn('"p"', detail)
        self.assertTrue(server.csv_cell("\t=1+1").startswith("\"'"))

if __name__ == "__main__":
    unittest.main()
