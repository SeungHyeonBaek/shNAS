import os
import sqlite3
import tempfile
import unittest
from pathlib import Path
from unittest import mock
import nasctl
import json
import zipfile
import base64
import shutil

def maintenance_for(test, root):
    fence = nasctl.maintenance_fence(Path(root).resolve().parent / ".maintenance.lock", "test", lambda _: False)
    fence.acquire()
    test.addCleanup(fence.release)
    return fence
def create_worker_jobs(connection):
    connection.execute(
        "CREATE TABLE worker_jobs(id TEXT PRIMARY KEY,worker TEXT,state TEXT,payload TEXT,"
        "owner TEXT,lease_expires INTEGER,attempts INTEGER,created INTEGER,updated INTEGER,"
        "lease_fence INTEGER NOT NULL DEFAULT 0,retry_at INTEGER NOT NULL DEFAULT 0,"
        "max_attempts INTEGER NOT NULL DEFAULT 3,last_error TEXT,delivery_key TEXT,"
        "submitter_id TEXT,result TEXT)"
    )


def create_notification_schema(connection):
    connection.execute(
        "CREATE TABLE notification_config(user_id TEXT PRIMARY KEY,enabled INTEGER NOT NULL,"
        "destination TEXT NOT NULL DEFAULT '',updated INTEGER NOT NULL,channel TEXT NOT NULL DEFAULT 'webhook',"
        "public_key TEXT NOT NULL DEFAULT '',destination_env TEXT NOT NULL DEFAULT '')"
    )
    connection.execute(
        "CREATE TABLE notification_events(id TEXT PRIMARY KEY,owner_id TEXT,kind TEXT NOT NULL,payload TEXT NOT NULL,"
        "delivery_key TEXT NOT NULL UNIQUE,state TEXT NOT NULL CHECK(state IN ('queued','running','sent','failed')),"
        "created INTEGER NOT NULL,updated INTEGER NOT NULL,owner TEXT,lease_expires INTEGER NOT NULL DEFAULT 0,"
        "lease_fence INTEGER NOT NULL DEFAULT 0,attempts INTEGER NOT NULL DEFAULT 0,"
        "max_attempts INTEGER NOT NULL DEFAULT 3,retry_at INTEGER NOT NULL DEFAULT 0,last_error TEXT)"
    )


class RestoreCutoverTests(unittest.TestCase):
    def make_roots(self):
        temporary = tempfile.TemporaryDirectory()
        parent = Path(temporary.name)
        root, staged = parent / "data", parent / "incoming"
        root.mkdir(); staged.mkdir()
        (root / "value").write_text("old")
        (staged / "value").write_text("new")
        return temporary, root, staged

    def test_requires_stopped_services(self):
        temporary, root, staged = self.make_roots()
        try:
            with self.assertRaisesRegex(PermissionError, "maintenance-proof-required"):
                nasctl.restore_cutover(root, staged, False)
        finally:
            temporary.cleanup()
    def test_restore_candidate_rejects_escaping_and_symlink_paths(self):
        temporary, root, _ = self.make_roots()
        try:
            for name in ("/tmp/candidate", "../candidate", ".mynas-restore-candidate/child", "other"):
                with self.subTest(name=name), self.assertRaisesRegex(ValueError, "invalid-restore-candidate"):
                    nasctl._restore_candidate(root, name)
            candidate = root.parent / ".mynas-restore-candidate"
            target = root.parent / "unrelated"
            target.mkdir()
            candidate.symlink_to(target, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "invalid-restore-candidate"):
                nasctl._remove_restore_candidate(candidate)
            self.assertTrue(target.exists())
        finally:
            temporary.cleanup()

    def test_pre_ponr_crash_recovers_old_root(self):
        temporary, root, staged = self.make_roots()
        try:
            maintenance = maintenance_for(self, root)
            with self.assertRaisesRegex(RuntimeError, "injected-crash"):
                nasctl.restore_cutover(root, staged, maintenance, "old_moved")
            self.assertEqual(nasctl.recover_restore(root, maintenance), "rolled-back")
            self.assertEqual((root / "value").read_text(), "old")
        finally:
            temporary.cleanup()

    def test_post_ponr_crash_never_restores_old_root(self):
        temporary, root, staged = self.make_roots()
        try:
            maintenance = maintenance_for(self, root)
            with self.assertRaisesRegex(RuntimeError, "injected-crash"):
                nasctl.restore_cutover(root, staged, maintenance, "committed")
            self.assertEqual(nasctl.recover_restore(root, maintenance), "completed")
            self.assertEqual((root / "value").read_text(), "new")
        finally:
            temporary.cleanup()

    def test_root_moved_crash_finishes_without_resurrecting_old_root(self):
        temporary, root, staged = self.make_roots()
        try:
            maintenance = maintenance_for(self, root)
            with self.assertRaisesRegex(RuntimeError, "injected-crash"):
                nasctl.restore_cutover(root, staged, maintenance, "root_moved")
            self.assertEqual(nasctl.recover_restore(root, maintenance), "completed")
            self.assertEqual((root / "value").read_text(), "new")
        finally:
            temporary.cleanup()
    def test_recovery_rejects_tampered_journal_before_rename(self):
        temporary, root, staged = self.make_roots()
        try:
            maintenance = maintenance_for(self, root)
            journal = nasctl._journal_path(root)
            journal.write_text('{"version":1,"state":"prepared","root":"%s","staged":"%s","old":"%s","extra":true}' % (root, staged, root.parent / (".data.restore-old-" + "0" * 32)))
            with self.assertRaisesRegex(ValueError, "invalid-restore-journal"):
                nasctl.recover_restore(root, maintenance)
            self.assertTrue(root.exists())
        finally:
            temporary.cleanup()

    def test_journal_write_failure_does_not_wedge_next_write(self):
        temporary, root, _ = self.make_roots()
        try:
            journal = nasctl._journal_path(root)
            with mock.patch("nasctl.os.replace", side_effect=OSError("injected")):
                with self.assertRaises(OSError):
                    nasctl._write_journal(journal, {"version": 1})
            self.assertFalse(list(root.parent.glob(journal.name + ".*.new")))
            nasctl._write_journal(journal, {"version": 1})
        finally:
            temporary.cleanup()


class BackupAndLeaseTests(unittest.TestCase):
    def test_envelope_rejects_versions_nonce_and_unknown_keys(self):
        keys = {1: {"state": "active"}}
        valid = {"version": 1, "algorithm": "AES-256-GCM", "key_version": 1, "nonce": b"n" * 12, "tag": b"t" * 16}
        self.assertEqual(nasctl.validate_backup_envelope(valid, keys), 1)
        for field, value in (("version", 2), ("key_version", 2), ("nonce", b"n" * 11)):
            invalid = dict(valid); invalid[field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                nasctl.validate_backup_envelope(invalid, keys)

    def test_rotation_requires_independent_active_kek(self):
        with self.assertRaises(ValueError):
            nasctl.validate_kek_rotation({1: {"state": "active"}}, 1, b"short")
        self.assertEqual(nasctl.validate_kek_rotation({1: {"state": "active"}, 2: {"state": "retired"}}, 1, b"k" * 32), 1)

    def test_live_worker_lease_cannot_be_stolen(self):
        connection = sqlite3.connect(":memory:")
        connection.row_factory = sqlite3.Row
        create_worker_jobs(connection)
        connection.execute("INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,created,updated) VALUES('job','media','queued','{}',NULL,0,0,0,0)")
        self.assertTrue(nasctl.acquire_worker_lease(connection, "media", "job", "one", now=10))
        self.assertFalse(nasctl.acquire_worker_lease(connection, "media", "job", "two", now=11))
        self.assertTrue(nasctl.acquire_worker_lease(connection, "media", "job", "two", now=71))
        self.assertEqual(connection.execute("SELECT owner,lease_expires FROM worker_jobs WHERE id='job'").fetchone()["owner"], "two")

    def test_lease_rejects_invalid_owner_and_allows_expiry_boundary(self):
        connection = sqlite3.connect(":memory:")
        connection.row_factory = sqlite3.Row
        create_worker_jobs(connection)
        connection.execute("INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,created,updated) VALUES('job','media','running','{}','one',10,0,0,0)")
        for owner in ("", None, 1):
            with self.subTest(owner=owner), self.assertRaisesRegex(ValueError, "invalid-lease-owner"):
                nasctl.acquire_worker_lease(connection, "media", "job", owner, now=10)
        self.assertTrue(nasctl.acquire_worker_lease(connection, "media", "job", "two", now=10))

    def test_fenced_takeover_rejects_stale_completion_across_connections(self):
        temporary = tempfile.TemporaryDirectory()
        try:
            database = str(Path(temporary.name) / "jobs.sqlite")
            first = sqlite3.connect(database); first.row_factory = sqlite3.Row
            second = sqlite3.connect(database); second.row_factory = sqlite3.Row
            create_worker_jobs(first)
            first.execute("INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,created,updated) VALUES('job','media','queued','{}',NULL,0,0,0,0)")
            first.commit()
            fence_one = nasctl.claim_worker_job(first, "media", "job", "one", now=10)
            fence_two = nasctl.claim_worker_job(second, "media", "job", "two", now=71)
            self.assertLess(fence_one, fence_two)
            self.assertFalse(nasctl.complete_worker_job(first, "job", "one", fence_one, now=72))
            self.assertTrue(nasctl.complete_worker_job(second, "job", "two", fence_two, now=72))
        finally:
            temporary.cleanup()

    def test_retry_backoff_and_exhaustion(self):
        connection = sqlite3.connect(":memory:"); connection.row_factory = sqlite3.Row
        create_worker_jobs(connection)
        connection.execute("INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,created,updated) VALUES('job','media','queued','{}',NULL,0,0,0,0)")
        first = nasctl.claim_worker_job(connection, "media", "job", "one", now=10)
        self.assertEqual(nasctl.fail_worker_job(connection, "job", "one", first, "token=secret", now=11), "queued")
        self.assertEqual(connection.execute("SELECT retry_at,last_error FROM worker_jobs").fetchone()["retry_at"], 41)
        self.assertEqual(connection.execute("SELECT last_error FROM worker_jobs").fetchone()["last_error"], "notification-delivery-failed")
        second = nasctl.claim_worker_job(connection, "media", "job", "two", now=41)
        self.assertEqual(nasctl.fail_worker_job(connection, "job", "two", second, "failure", now=42), "queued")
        third = nasctl.claim_worker_job(connection, "media", "job", "three", now=102)
        self.assertEqual(nasctl.fail_worker_job(connection, "job", "three", third, "failure", now=103), "failed")
        self.assertIsNone(nasctl.claim_worker_job(connection, "media", "job", "four", now=104))
    def test_shutdown_recovery_releases_only_expired_jobs(self):
        connection = sqlite3.connect(":memory:"); connection.row_factory = sqlite3.Row
        create_worker_jobs(connection)
        connection.execute("INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,created,updated) VALUES('old','media','running','{}','one',10,1,0,0)")
        connection.execute("INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,created,updated) VALUES('live','media','running','{}','two',11,1,0,0)")
        nasctl.prepare_worker_jobs(connection)
        self.assertEqual(nasctl.recover_worker_jobs(connection, now=10), 1)
        self.assertEqual(connection.execute("SELECT state FROM worker_jobs WHERE id='old'").fetchone()["state"], "queued")
        self.assertEqual(connection.execute("SELECT state FROM worker_jobs WHERE id='live'").fetchone()["state"], "running")
    def test_worker_schema_is_validated_without_lazy_ddl(self):
        connection = sqlite3.connect(":memory:")
        connection.execute("CREATE TABLE worker_jobs(id TEXT PRIMARY KEY)")
        before = connection.execute("PRAGMA table_info(worker_jobs)").fetchall()
        with self.assertRaisesRegex(RuntimeError, "worker-schema-migration-required"):
            nasctl.prepare_worker_jobs(connection)
        self.assertEqual(connection.execute("PRAGMA table_info(worker_jobs)").fetchall(), before)

    def test_notification_disabled_malformed_and_redacted_timeout(self):
        config = {"v": 1, "enabled": True, "provider": {"kind": "webhook", "destination_env": "NOTIFY_TOKEN"}}
        with self.assertRaisesRegex(ValueError, "invalid-provider-config"):
            nasctl.dispatch_notification({}, {"text": "x"})
        os.environ["NOTIFY_TOKEN"] = "https://example.invalid/hook"
        self.addCleanup(os.environ.pop, "NOTIFY_TOKEN", None)
        with mock.patch("nasctl.urllib.request.urlopen", side_effect=OSError("https://example.invalid/hook/secret")):
            with self.assertRaisesRegex(RuntimeError, "^notification-delivery-failed$"):
                nasctl.dispatch_notification(config, {"text": "x"}, timeout=1)

    def test_alternate_notification_runtime_is_disabled_without_ddl(self):
        connection = sqlite3.connect(":memory:")
        before = connection.execute("SELECT name,sql FROM sqlite_master ORDER BY name").fetchall()
        calls = (
            lambda: nasctl.prepare_notification_jobs(connection),
            lambda: nasctl.enqueue_notification_job(connection, "alert", {}, {}),
            lambda: nasctl.run_notification_worker_once(connection, "worker"),
            lambda: nasctl.recover_notification_jobs(connection),
        )
        for call in calls:
            with self.subTest(call=call), self.assertRaisesRegex(
                    RuntimeError, "^alternate-notification-runtime-disabled$"):
                call()
        self.assertEqual(connection.execute(
            "SELECT name,sql FROM sqlite_master ORDER BY name").fetchall(), before)

    def test_notification_event_schema_is_strict_and_worker_performs_no_ddl(self):
        connection = sqlite3.connect(":memory:")
        connection.execute(
            "CREATE TABLE notification_events(id TEXT PRIMARY KEY,owner_id TEXT,kind TEXT,payload TEXT,"
            "delivery_key TEXT,state TEXT,created INTEGER,updated INTEGER)")
        connection.execute(
            "CREATE TABLE notification_config(user_id TEXT PRIMARY KEY,enabled INTEGER,"
            "destination_env TEXT,updated INTEGER)")
        before = connection.execute(
            "SELECT name,sql FROM sqlite_master WHERE type IN ('table','index') ORDER BY name").fetchall()
        with self.assertRaisesRegex(RuntimeError, "^notification-schema-migration-required$"):
            nasctl.prepare_notification_events(connection)
        self.assertEqual(connection.execute(
            "SELECT name,sql FROM sqlite_master WHERE type IN ('table','index') ORDER BY name").fetchall(), before)

    def test_server_event_worker_consumes_production_env_reference_row(self):
        connection = sqlite3.connect(":memory:"); connection.row_factory = sqlite3.Row
        create_notification_schema(connection)
        connection.execute(
            "INSERT INTO notification_config(user_id,enabled,destination,updated,channel,public_key,destination_env) "
            "VALUES('owner',1,'',0,'webhook','','NOTIFY_URL')")
        connection.execute(
            "INSERT INTO notification_events(id,owner_id,kind,payload,delivery_key,state,created,updated) "
            "VALUES('event','owner','quota',?,'alert','queued',10,10)",
            (json.dumps({"version": 1, "payload": {"used": 9}}),))
        schema_before = connection.execute(
            "SELECT name,sql FROM sqlite_master WHERE type IN ('table','index') ORDER BY name").fetchall()
        delivered = mock.Mock()

        with mock.patch("nasctl.time.time", return_value=10):
            self.assertEqual(
                nasctl.run_notification_event_worker_once(connection, "one", delivered, now=10), "sent")

        delivered.assert_called_once_with(
            {"v": 1, "enabled": True,
             "provider": {"kind": "webhook", "destination_env": "NOTIFY_URL"}},
            {"text": 'quota: {"used":9}'},
        )
        self.assertEqual(connection.execute(
            "SELECT state FROM notification_events").fetchone()["state"], "sent")
        self.assertEqual(connection.execute(
            "SELECT name,sql FROM sqlite_master WHERE type IN ('table','index') ORDER BY name").fetchall(),
            schema_before)

    def test_server_event_worker_fenced_completion_rejects_expired_owner(self):
        connection = sqlite3.connect(":memory:"); connection.row_factory = sqlite3.Row
        create_notification_schema(connection)
        connection.execute(
            "INSERT INTO notification_config(user_id,enabled,destination,updated,channel,public_key,destination_env) "
            "VALUES('owner',1,'',0,'webhook','','NOTIFY_URL')")
        connection.execute(
            "INSERT INTO notification_events(id,owner_id,kind,payload,delivery_key,state,created,updated) "
            "VALUES('event','owner','alert',?,'alert','queued',10,10)",
            (json.dumps({"version": 1, "payload": {"text": "x"}}),))

        def expire(_, __):
            connection.execute("UPDATE notification_events SET lease_expires=9 WHERE id='event'")
            connection.commit()

        with mock.patch("nasctl.time.time", return_value=10):
            self.assertEqual(
                nasctl.run_notification_event_worker_once(connection, "one", expire, now=10), "lost")
        self.assertEqual(
            connection.execute("SELECT state FROM notification_events").fetchone()["state"], "running")

    def test_browser_contract_fixture_uses_exact_deployed_dtos(self):
        app = Path("web/app.js").read_text()
        page = Path("web/index.html").read_text()
        worker = Path("web/sw.js").read_text()
        self.assertIn(
            "features=['media','resumable_upload','notifications','totp']", app)
        self.assertIn(
            "exactDto(d,['id','received_bytes','total_bytes','state','expires'])", app)
        self.assertIn(
            r"/^\/api\/v2\/media\/derivatives\/[A-Za-z0-9_-]{20,128}\/artifact$/", app)
        self.assertIn("exactEnvelope(d,['secret','otpauth_uri'])", app)
        self.assertIn("$('#totpSecret').value=secret", app)
        self.assertIn("$('#modal').addEventListener('close',clearTotpHandoff)", app)
        self.assertIn(
            "provider:{kind:'webhook',destination_env:enabled?destination_env:''}", app)
        self.assertNotIn("등록 비밀값은 이 화면에 표시하지 않습니다.", app)
        for control in ("galleryToggle", "fileInput", "mediaInput", "mobileUpload",
                        "totpEnroll", "notificationCard"):
            self.assertIn('id="' + control + '"', page)
        self.assertIn("mynas-shell-v10", worker)
    def test_web_push_capability_is_explicitly_unavailable(self):
        self.assertEqual(nasctl.notification_capabilities(), {"webhook": True, "web_push": False})

    def test_encrypted_incremental_roundtrip_tamper_and_retired_key(self):
        temporary = tempfile.TemporaryDirectory()
        try:
            base = Path(temporary.name); source, target, destination = base / "source", base / "disk", base / "restore"
            source.mkdir(); destination.mkdir()
            (source / "data").write_bytes(b"known-answer-" * 300)
            keys, kek = {1: b"a" * 32, 2: b"b" * 32}, b"k" * 32
            maintenance = maintenance_for(self, source)
            snapshot = nasctl.create_backup(source, target, keys, 1, kek, chunk_size=64, maintenance=maintenance)
            self.assertEqual(nasctl.restore_backup(target, snapshot, destination, {1: keys[1]}, kek, owner="test", process_probe=lambda _: False), "committed")
            self.assertEqual((destination / "data").read_bytes(), (source / "data").read_bytes())
            with self.assertRaisesRegex(ValueError, "backup-kek-mismatch"):
                nasctl.restore_backup(target, snapshot, destination, {1: keys[1]}, b"z" * 32, owner="test", process_probe=lambda _: False)
            manifest = json.loads((target / "manifests" / snapshot).read_bytes())
            manifest["t"] = "A" * len(manifest["t"])
            (target / "manifests" / snapshot).write_text(json.dumps(manifest))
            with self.assertRaisesRegex(ValueError, "backup-authentication-failed"):
                nasctl.restore_backup(target, snapshot, destination, keys, kek, owner="test", process_probe=lambda _: False)
        finally:
            temporary.cleanup()

    def test_interrupted_backup_resumes_and_deduplicates_chunks(self):
        temporary = tempfile.TemporaryDirectory()
        try:
            base = Path(temporary.name); source, target = base / "source", base / "disk"
            source.mkdir(); (source / "one").write_bytes(b"x" * 200)
            key, kek = {1: b"a" * 32}, b"k" * 32
            adapter = nasctl.BackupTarget(target)
            maintenance = maintenance_for(self, source)
            with mock.patch.object(adapter, "put_if_absent", side_effect=OSError("interrupted")):
                with self.assertRaises(OSError):
                    nasctl.create_backup(source, adapter, key, 1, kek, chunk_size=64, maintenance=maintenance)
            snapshot = nasctl.create_backup(source, adapter, key, 1, kek, chunk_size=64, maintenance=maintenance)
            chunk_count = len(list((target / "chunks").iterdir()))
            self.assertEqual(nasctl.create_backup(source, adapter, key, 1, kek, chunk_size=64, maintenance=maintenance), snapshot)
            self.assertEqual(len(list((target / "chunks").iterdir())), chunk_count)
        finally:
            temporary.cleanup()

    def test_kek_generation_isolates_same_chunk_and_explicit_id_conflicts(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary); source, target = base / "source", base / "target"
            source.mkdir(); (source / "data").write_bytes(b"same")
            keys = {1: b"a" * 32}
            maintenance = maintenance_for(self, source)
            first = nasctl.create_backup(source, target, keys, 1, b"k" * 32, "first", maintenance=maintenance)
            second = nasctl.create_backup(source, target, keys, 1, b"z" * 32, "second", maintenance=maintenance)
            self.assertEqual(len(list((target / "chunks").iterdir())), 2)
            for snapshot, kek in ((first, b"k" * 32), (second, b"z" * 32)):
                destination = base / ("restore-" + snapshot); destination.mkdir()
                self.assertEqual(nasctl.restore_backup(target, snapshot, destination, keys, kek, owner="test", process_probe=lambda _: False), "committed")
                self.assertEqual((destination / "data").read_bytes(), b"same")
            (source / "data").write_bytes(b"different")
            with self.assertRaisesRegex(ValueError, "snapshot-id-conflict"):
                nasctl.create_backup(source, target, keys, 1, b"k" * 32, "first", maintenance=maintenance)

    def test_backup_writer_fence_and_restore_candidate_are_fail_closed(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary); source, target, destination = base / "source", base / "target", base / "restore"
            source.mkdir(); destination.mkdir(); (source / "data").write_bytes(b"x")
            with self.assertRaisesRegex(PermissionError, "maintenance-proof-required"):
                nasctl.create_backup(source, target, {1: b"a" * 32}, 1, b"k" * 32)
            maintenance = maintenance_for(self, source)
            snapshot = nasctl.create_backup(source, target, {1: b"a" * 32}, 1, b"k" * 32, maintenance=maintenance)
            with self.assertRaisesRegex(ValueError, "invalid-restore-candidate"):
                nasctl.restore_backup(target, snapshot, destination, {1: b"a" * 32}, b"k" * 32,
                                      owner="test", process_probe=lambda _: False,
                                      candidate_name=".mynas-restore-candidate")

    def test_backup_worker_dispatch_is_fenced(self):
        connection = sqlite3.connect(":memory:"); connection.row_factory = sqlite3.Row
        create_worker_jobs(connection)
        connection.execute("INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,created,updated) VALUES('backup','backup','queued','{}',NULL,0,0,0,0)")
        dispatch = mock.Mock()
        with mock.patch("nasctl.time.time", return_value=10):
            self.assertEqual(nasctl.run_backup_worker_once(connection, "worker", dispatch, now=10), "succeeded")
        dispatch.assert_called_once()
        self.assertEqual(connection.execute("SELECT state FROM worker_jobs").fetchone()["state"], "succeeded")
    def test_default_backup_worker_cannot_issue_maintenance_proof(self):
        connection = sqlite3.connect(":memory:"); connection.row_factory = sqlite3.Row
        create_worker_jobs(connection)
        connection.execute("INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,created,updated) VALUES('backup','backup','queued','{}',NULL,0,0,0,0)")
        with mock.patch("nasctl.time.time", return_value=10):
            self.assertEqual(nasctl.run_backup_worker_once(connection, "worker", now=10), "queued")
        self.assertEqual(connection.execute("SELECT state FROM worker_jobs").fetchone()["state"], "queued")
    def test_backup_side_effects_fail_closed_when_heartbeat_is_lost(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary); source, target = root / "source", root / "target"
            source.mkdir(); source.joinpath("data").write_bytes(b"x" * 64)
            maintenance = maintenance_for(self, source)
            with self.assertRaisesRegex(PermissionError, "fenced-job-required"):
                nasctl.create_backup(
                    source, target, {1: b"a" * 32}, 1, b"k" * 32, chunk_size=64,
                    maintenance=maintenance, heartbeat=lambda: False,
                )
            self.assertFalse(target.exists())
    def test_backup_target_rejects_insecure_or_unavailable_targets(self):
        with self.assertRaisesRegex(ValueError, "local-or-https"):
            nasctl.BackupTarget("http://not-safe")
        with mock.patch("nasctl.urllib.request.urlopen", side_effect=OSError("offline")):
            with self.assertRaisesRegex(RuntimeError, "backup-target-unavailable"):
                nasctl.BackupTarget("https://example.invalid", timeout=1).exists("object")
class ArchiveAndDedupTests(unittest.TestCase):
    def test_extraction_rejects_traversal_collision_and_caller_quota(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            archive = root / "unsafe.zip"
            with zipfile.ZipFile(archive, "w") as output:
                output.writestr("../escape", "x")
            with self.assertRaisesRegex(ValueError, "unsafe-archive-path"):
                nasctl.extract_archive(archive, root / "out", True)
            with zipfile.ZipFile(archive, "w") as output:
                output.writestr("one", "xx"); output.writestr("one", "yy")
            with self.assertRaisesRegex(ValueError, "collision"):
                nasctl.extract_archive(archive, root / "out", True)
            with zipfile.ZipFile(archive, "w") as output:
                output.writestr("one", "xxxx")
            quota = {"used": 8, "limit": 10}
            with self.assertRaisesRegex(ValueError, "caller-quota-forbidden"):
                nasctl.extract_archive(archive, root / "out", True, quota)
            self.assertFalse((root / "out").exists())
            self.assertEqual(quota["used"], 8)

    def test_extraction_fence_interruption_keeps_destination_absent(self):
        with tempfile.TemporaryDirectory() as temporary:
            root, archive = Path(temporary), Path(temporary) / "safe.zip"
            with zipfile.ZipFile(archive, "w") as output:
                output.writestr("one", "x")
            with self.assertRaisesRegex(PermissionError, "fenced-job"):
                nasctl.extract_archive(archive, root / "out", lambda: False)
            self.assertFalse((root / "out").exists())
    def test_archive_and_dedup_reject_symlink_descriptors(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            regular, link = root / "regular", root / "link"
            regular.write_bytes(b"x" * 4096)
            link.symlink_to(regular)
            with self.assertRaisesRegex(OSError, "Too many levels"):
                nasctl.deduplicate_range(link, regular, 0, 1)
            archive = root / "safe.zip"
            with zipfile.ZipFile(archive, "w") as output:
                output.writestr("one", "x")
            archive_link = root / "archive-link.zip"
            archive_link.symlink_to(archive)
            with self.assertRaisesRegex(OSError, "Too many levels"):
                nasctl.extract_archive(archive_link, root / "out", True)
    def test_create_binds_source_root_and_removes_stale_publication(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source, outside = root / "source", root / "outside"
            source.mkdir(); outside.mkdir()
            (outside / "secret").write_text("secret")
            (source / "swap").symlink_to(outside, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "unsafe-file"):
                nasctl.create_archive(source, root / "unsafe.zip", True)

            (source / "swap").unlink()
            (source / "file").write_text("safe")
            calls = [True, True, True, False]
            with self.assertRaisesRegex(PermissionError, "fenced-job"):
                nasctl.create_archive(source, root / "stale.zip", lambda: calls.pop(0))
            self.assertFalse((root / "stale.zip").exists())
    def test_dispatch_uses_default_nas_root_and_retains_root_across_swap(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            data = base / "data"
            source = data / "shared" / "source"
            source.mkdir(parents=True)
            (source / "value").write_text("retained")
            payload = {"version": 1, "operation": "create", "submitter_id": "owner",
                       "scope": "shared", "root": "shared", "source": "source",
                       "destination": "result.zip", "format": "zip"}
            original = nasctl.create_archive

            def swap_root(*args, **kwargs):
                data.rename(base / "retained-data")
                (data / "shared").mkdir(parents=True)
                return original(*args, **kwargs)

            with mock.patch.dict(os.environ, {"NAS_ARCHIVE_DEDUP_ENABLED": "1"}, clear=True), \
                 mock.patch("nasctl.create_archive", side_effect=swap_root):
                old = os.getcwd()
                try:
                    os.chdir(base)
                    result = nasctl.dispatch_archive_dedup_job(payload, lambda: True)
                finally:
                    os.chdir(old)
            self.assertEqual(result["version"], 1)
            self.assertEqual(result["artifact"]["path"], "result.zip")
            self.assertTrue((base / "retained-data" / "shared" / "result.zip").is_file())
            self.assertFalse((data / "shared" / "result.zip").exists())
    def test_archive_worker_persists_exact_terminal_result_under_lease_fence(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "shared").mkdir()
            connection = sqlite3.connect(":memory:")
            connection.row_factory = sqlite3.Row
            create_worker_jobs(connection)
            payload = {"version": 1, "operation": "find", "submitter_id": "owner",
                       "scope": "shared", "root": "shared"}
            connection.execute(
                "INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,"
                "created,updated) VALUES('archive','archive_dedup','queued',?,NULL,0,0,10,10)",
                (json.dumps(payload),))
            terminal = {"version": 1, "state": "succeeded",
                        "artifact": {"path": "", "bytes": 0, "sha256": "0" * 64}}
            with mock.patch.dict(os.environ, {"NAS_ROOT": str(root),
                                              "NAS_ARCHIVE_DEDUP_ENABLED": "1"}), \
                 mock.patch("nasctl.time.time", return_value=10):
                self.assertEqual(nasctl.run_archive_dedup_worker_once(
                    connection, "owner", mock.Mock(return_value=terminal), now=10), "succeeded")
            row = connection.execute("SELECT state,result,owner FROM worker_jobs").fetchone()
            self.assertEqual((row["state"], row["owner"]), ("succeeded", None))
            self.assertEqual(json.loads(row["result"]), terminal)

    def test_archive_terminal_failure_is_one_fenced_schema_immutable_cas(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "shared").mkdir()
            connection = sqlite3.connect(":memory:")
            connection.row_factory = sqlite3.Row
            create_worker_jobs(connection)
            payload = {"version": 1, "operation": "find", "submitter_id": "owner",
                       "scope": "shared", "root": "shared"}
            connection.execute(
                "INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,"
                "created,updated,max_attempts) "
                "VALUES('archive-failure','archive_dedup','queued',?,NULL,0,0,10,10,1)",
                (json.dumps(payload),))
            schema_before = connection.execute(
                "SELECT name,sql FROM sqlite_master WHERE type IN ('table','index') "
                "ORDER BY name").fetchall()
            with mock.patch.dict(os.environ, {"NAS_ROOT": str(root),
                                              "NAS_ARCHIVE_DEDUP_ENABLED": "1"}), \
                 mock.patch("nasctl.time.time", return_value=10):
                self.assertEqual(nasctl.run_archive_dedup_worker_once(
                    connection, "owner", mock.Mock(side_effect=RuntimeError("boom")),
                    now=10), "failed")
            row = connection.execute(
                "SELECT state,result,owner,lease_expires FROM worker_jobs").fetchone()
            self.assertEqual((row["state"], row["owner"], row["lease_expires"]),
                             ("failed", None, 0))
            self.assertEqual(
                json.loads(row["result"]),
                {"version": 1, "state": "failed", "error": "archive-operation-failed"})
            self.assertEqual(connection.execute(
                "SELECT name,sql FROM sqlite_master WHERE type IN ('table','index') "
                "ORDER BY name").fetchall(), schema_before)

    def test_extraction_rejects_mutable_caller_quota_before_publication(self):
        with tempfile.TemporaryDirectory() as temporary:
            root, archive = Path(temporary), Path(temporary) / "safe.zip"
            with zipfile.ZipFile(archive, "w") as output:
                output.writestr("one", "data")
            quota = {"used": 1, "limit": 10}
            with self.assertRaisesRegex(ValueError, "caller-quota-forbidden"):
                nasctl.extract_archive(archive, root / "out", True, quota)
            self.assertFalse((root / "out").exists())
            self.assertEqual(quota["used"], 1)

    def test_archive_stream_ceiling_rejects_expansion(self):
        with tempfile.TemporaryDirectory() as temporary:
            root, archive = Path(temporary), Path(temporary) / "bomb.zip"
            with zipfile.ZipFile(archive, "w") as output:
                output.writestr("one", b"x" * 8)
            with self.assertRaisesRegex(ValueError, "archive-size-limit"):
                nasctl.extract_archive(archive, root / "out", True, max_bytes=4)
            self.assertFalse((root / "out").exists())

    def test_duplicates_exclude_hardlinks_and_scope_isolate(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "one").write_bytes(b"same")
            (root / "two").write_bytes(b"same")
            os.link(root / "one", root / "hardlink")
            self.assertEqual(len(nasctl.find_duplicates(root)), 1)
            self.assertEqual(nasctl.find_duplicates(root, scope_for_path=lambda p: p.name), [])

    def test_dedup_refuses_without_approval_and_handles_ioctl_error(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source, target = root / "source", root / "target"
            source.write_bytes(b"x" * 4096); target.write_bytes(b"x" * 4096)
            self.assertEqual(nasctl.deduplicate_range(source, target, 0, 4096)["reason"], "approval-required")
            with mock.patch("nasctl.probe_dedup", return_value={"supported": True, "reason": "ok"}), \
                 mock.patch("nasctl.fcntl.ioctl", side_effect=OSError(95, "unsupported")):
                result = nasctl.deduplicate_range(source, target, 0, 4096, True, True)
            self.assertEqual(result["reason"], "ioctl-error")
    @unittest.skipUnless(shutil.which("ffmpeg"), "ffmpeg required")
    def test_archive_producer_and_media_result_are_fenced_and_contained(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            submitter = "11111111-1111-1111-1111-111111111111"
            source = root / "homes" / submitter / "source.png"
            derivative_id = "derivative_identifier_123"
            artifact_root = root / ".media-artifacts"
            result = artifact_root / "homes" / submitter / "derivatives" / (derivative_id + ".jpg")
            source.parent.mkdir(parents=True)
            source.write_bytes(base64.b64decode(
                "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="))
            result.parent.mkdir(parents=True)
            connection = sqlite3.connect(":memory:"); connection.row_factory = sqlite3.Row
            create_worker_jobs(connection)
            with mock.patch.dict(os.environ, {"NAS_ARCHIVE_DEDUP_ENABLED": "1"}):
                self.assertEqual(nasctl.enqueue_archive_dedup_job(
                    connection, "create", {"version": 1, "operation": "find",
                                           "submitter_id": "owner", "scope": "shared",
                                           "root": "shared"}, now=1), "queued")

            payload = {"v": 1, "submitter_id": submitter, "scope": "home",
                       "source": str(source.relative_to(root)), "derivative_id": derivative_id,
                       "artifact": str(result.relative_to(artifact_root)), "preset": "thumbnail"}
            with mock.patch.dict(os.environ, {"NAS_ROOT": str(root),
                                               "NAS_MEDIA_ARTIFACT_ROOT": str(artifact_root),
                                               "NAS_MEDIA_TOOL": shutil.which("ffmpeg")}):
                self.assertEqual(nasctl.dispatch_media_derivative_job(payload, lambda: True),
                                 {"state": "succeeded", "derivative_id": derivative_id})
                self.assertTrue(result.read_bytes().startswith(b"\xff\xd8\xff"))
                self.assertTrue(result.read_bytes().endswith(b"\xff\xd9"))
                invalid = dict(payload, artifact="../outside.jpg")
                with self.assertRaisesRegex(ValueError, "media-artifact-mismatch"):
                    nasctl.dispatch_media_derivative_job(invalid, lambda: True)
    def test_media_worker_persists_terminal_dto_without_replacing_submitter(self):
        connection = sqlite3.connect(":memory:"); connection.row_factory = sqlite3.Row
        create_worker_jobs(connection)
        payload = {"v": 1, "submitter_id": "11111111-1111-1111-1111-111111111111",
                   "scope": "home", "source": "homes/11111111-1111-1111-1111-111111111111/source.jpg",
                   "derivative_id": "derivative_identifier_123",
                   "artifact": "homes/11111111-1111-1111-1111-111111111111/derivatives/derivative_identifier_123.jpg",
                   "preset": "thumbnail"}
        connection.execute(
            "INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,created,updated,"
            "submitter_id,result) VALUES('derivative_identifier_123','media','queued',?,NULL,0,0,10,10,'submitter',NULL)",
            (json.dumps(payload),),
        )
        dispatch = mock.Mock(return_value={"state": "succeeded", "derivative_id": "derivative_identifier_123"})

        with mock.patch("nasctl.time.time", return_value=10):
            self.assertEqual(nasctl.run_media_worker_once(connection, "lease-owner", dispatch, now=10), "succeeded")
        row = connection.execute("SELECT owner,submitter_id,state,result FROM worker_jobs").fetchone()
        self.assertEqual((row["owner"], row["submitter_id"], row["state"]), (None, "submitter", "succeeded"))
        self.assertEqual(json.loads(row["result"]), {"state": "succeeded", "derivative_id": "derivative_identifier_123"})


    def test_stale_media_worker_cannot_publish_terminal_result(self):
        connection = sqlite3.connect(":memory:"); connection.row_factory = sqlite3.Row
        create_worker_jobs(connection)
        connection.execute(
            "INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,created,updated,"
            "submitter_id,result) VALUES('media','media','queued','{}',NULL,0,0,10,10,'submitter',NULL)"
        )
        def expire(_, __):
            connection.execute("UPDATE worker_jobs SET lease_expires=0 WHERE id='media'")
            connection.commit()
            return {"state": "succeeded", "path": "thumbnail.jpg"}
        with mock.patch("nasctl.time.time", return_value=10):
            self.assertEqual(nasctl.run_media_worker_once(connection, "lease-owner", expire, now=10), "lost")
        row = connection.execute("SELECT state,result,submitter_id FROM worker_jobs").fetchone()
        self.assertEqual((row["state"], row["result"], row["submitter_id"]), ("running", None, "submitter"))

    def test_backup_requires_writer_proof(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / "source"; source.mkdir()
            (source / "data").write_bytes(b"x")
            with self.assertRaisesRegex(PermissionError, "maintenance-proof-required"):
                nasctl.create_backup(source, Path(temporary) / "target", {1: b"a" * 32}, 1, b"k" * 32)
class MaintenanceFenceTests(unittest.TestCase):
    def test_contention_stale_and_live_writers_fail_closed(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / ".maintenance.lock"
            now = [100]
            fence = nasctl.maintenance_fence(path, "restore", lambda _: False,
                                             now=lambda: now[0], ttl=2)
            fence.acquire()
            with self.assertRaisesRegex(RuntimeError, "maintenance-in-progress"):
                nasctl.maintenance_fence(path, "other", lambda _: False).acquire()
            now[0] = 102
            with self.assertRaisesRegex(PermissionError, "maintenance-proof-stale"):
                fence.assert_quiescent()
            fence.release()
            with self.assertRaisesRegex(PermissionError, "maintenance-writer-live:web"):
                nasctl.maintenance_fence(path, "restore", lambda name: name == "web").acquire()
    def _compose_runner(self, live_service=None, missing_service=None, extra_writer=False):
        ids = {service: "id-" + service for service in nasctl.MAINTENANCE_WRITERS}
        calls = []

        def runner(argv, **kwargs):
            calls.append(argv)
            if argv[:3] == ["docker", "ps", "--all"]:
                service_filter = next(
                    (value for value in argv
                     if value.startswith("label=com.docker.compose.service=")), None)
                if service_filter:
                    service = service_filter.rsplit("=", 1)[1]
                    output = "" if service == missing_service else ids[service] + "\n"
                else:
                    output = "\n".join(ids.values())
                    if extra_writer:
                        output += "\nid-unexpected"
                return mock.Mock(returncode=0, stdout=output)
            if argv[:2] == ["docker", "inspect"]:
                container_id = argv[-1]
                running = container_id == ids.get(live_service)
                return mock.Mock(returncode=0, stdout=("true" if running else "false") + "\n")
            return mock.Mock(returncode=0, stdout="")

        return runner, calls

    def test_deployed_writer_proof_is_renewable(self):
        self.assertEqual(set(nasctl.MAINTENANCE_SERVICES),
                         {"web", "webdav", "worker", "archive-dedup-worker",
                          "media-worker", "samba"})
        with tempfile.TemporaryDirectory() as temporary:
            fence = nasctl.maintenance_fence(Path(temporary) / ".maintenance.lock", "backup",
                                              lambda _: False, now=lambda: 100, ttl=2)
            fence.acquire()
            self.addCleanup(fence.release)
            self.assertEqual(fence.renew()["expires"], 102)

    def test_orchestrator_uses_explicit_project_and_exact_writer_ids(self):
        runner, calls = self._compose_runner()
        adapter = nasctl.ComposeMaintenanceAdapter("/outer/compose.yaml", "outer-project", runner)
        with tempfile.TemporaryDirectory() as temporary:
            fence = nasctl.orchestrate_maintenance(Path(temporary) / "data", "deployment",
                                                    adapter, now=lambda: 100, ttl=2)
            self.addCleanup(fence.release)
        stop = next(argv for argv in calls if argv[:2] == ["docker", "compose"])
        self.assertEqual(
            stop,
            ["docker", "compose", "-f", "/outer/compose.yaml", "-p", "outer-project",
             "stop", *nasctl.MAINTENANCE_WRITERS])
        for service in nasctl.MAINTENANCE_WRITERS:
            self.assertTrue(any(
                "label=com.docker.compose.project=outer-project" in argv and
                "label=com.docker.compose.service=" + service in argv
                for argv in calls if argv[:3] == ["docker", "ps", "--all"]))
            self.assertTrue(any(argv[-1] == "id-" + service
                                for argv in calls if argv[:2] == ["docker", "inspect"]))

    def test_orchestrator_requires_project_and_denies_bad_inventory(self):
        with self.assertRaisesRegex(ValueError, "compose-project-required"):
            nasctl.ComposeMaintenanceAdapter("compose.yaml", "")
        for options, message in (({"missing_service": "web"}, "web"),
                                 ({"extra_writer": True}, "unexpected")):
            runner, _ = self._compose_runner(**options)
            adapter = nasctl.ComposeMaintenanceAdapter("compose.yaml", "outer", runner)
            with tempfile.TemporaryDirectory() as temporary:
                with self.assertRaisesRegex(PermissionError, "maintenance-writer-inventory:" + message):
                    nasctl.orchestrate_maintenance(Path(temporary) / "data", "deployment", adapter)

    def test_orchestrator_denies_exact_live_writer_after_stop(self):
        runner, calls = self._compose_runner(live_service="samba")
        adapter = nasctl.ComposeMaintenanceAdapter("compose.yaml", "outer", runner)
        with tempfile.TemporaryDirectory() as temporary:
            with self.assertRaisesRegex(PermissionError, "maintenance-writer-live:samba"):
                nasctl.orchestrate_maintenance(Path(temporary) / "data", "deployment", adapter)
        self.assertTrue(any(argv[-1] == "id-samba"
                            for argv in calls if argv[:2] == ["docker", "inspect"]))

    def test_production_controller_executes_backup_job_with_its_maintenance_proof(self):
        maintenance = mock.MagicMock()
        maintenance.__enter__.return_value = maintenance
        connection = mock.MagicMock()
        adapter = mock.MagicMock()
        with (mock.patch.object(nasctl, "ComposeMaintenanceAdapter", return_value=adapter),
              mock.patch.object(nasctl, "orchestrate_maintenance", return_value=maintenance),
              mock.patch.object(nasctl.sqlite3, "connect", return_value=connection),
              mock.patch.object(nasctl, "run_backup_worker_once",
                                side_effect=RuntimeError("controller-stopped")) as run):
            with self.assertRaisesRegex(RuntimeError, "controller-stopped"):
                nasctl.maintenance_controller_loop(
                    "/data/.mynas.db", "/data", "deployment-controller",
                    "/outer/compose.yaml", "outer", poll_seconds=1)
        run.assert_called_once_with(
            connection, "deployment-controller", maintenance=maintenance,
            process_probe=adapter.process_probe)

    def test_boolean_restore_authorization_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary) / "data"; staged = Path(temporary) / "staged"
            root.mkdir(); staged.mkdir()
            with self.assertRaisesRegex(PermissionError, "maintenance-proof-required"):
                nasctl.restore_cutover(root, staged, True)
    def test_finalize_restore_removes_retained_root(self):
        temporary, root, staged = RestoreCutoverTests().make_roots()
        try:
            maintenance = maintenance_for(self, root)
            self.assertEqual(nasctl.restore_cutover(root, staged, maintenance), "committed")
            self.assertEqual(nasctl.finalize_restore(root, maintenance), "finalized")
            self.assertFalse(nasctl._journal_path(root).exists())
        finally:
            temporary.cleanup()

    def test_restore_same_root_lock_contention_is_rejected(self):
        temporary, root, staged = RestoreCutoverTests().make_roots()
        try:
            maintenance = maintenance_for(self, root)
            lock = nasctl._acquire_restore_lock(root)
            try:
                with self.assertRaisesRegex(RuntimeError, "restore-in-progress"):
                    nasctl.restore_cutover(root, staged, maintenance)
            finally:
                nasctl._release_restore_lock(root, lock)
        finally:
            temporary.cleanup()
if __name__ == "__main__":
    unittest.main()
