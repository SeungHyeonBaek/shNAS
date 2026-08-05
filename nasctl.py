#!/usr/bin/env python3
"""Offline operational contracts for shNAS.

This module deliberately contains no server, crypto, or device control plane.  It
provides durable local filesystem and SQLite state transitions used by later
workers after their feature flags are enabled.
"""
import json
import ctypes
import os
import sqlite3
import time
import uuid
import re
import tempfile
import smtplib
import ssl
import urllib.error
import urllib.request
from pathlib import Path
import base64
import hashlib
import hmac
import shutil
from urllib.parse import quote, urlparse
import errno
import fcntl
import stat
import struct
import tarfile
import zipfile
import subprocess

try:
    from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
except ImportError:  # Backups stay unavailable rather than falling back to unsafe crypto.
    Cipher = algorithms = modes = None

BACKUP_FORMAT_VERSION = 2
BACKUP_CHUNK_BYTES = 1024 * 1024
BACKUP_MAX_CHUNK_BYTES = 8 * 1024 * 1024


class BackupUnavailable(RuntimeError):
    pass


def backup_available():
    """Whether the maintained AES-GCM implementation required for backups exists."""
    return Cipher is not None


def _require_backup_crypto():
    if not backup_available():
        raise BackupUnavailable("encrypted-backup-unavailable")


def _canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode("utf-8")


def _b64(value):
    return base64.b64encode(value).decode("ascii")


def _unb64(value):
    if not isinstance(value, str):
        raise ValueError("invalid-backup-encoding")
    try:
        return base64.b64decode(value.encode("ascii"), validate=True)
    except ValueError as error:
        raise ValueError("invalid-backup-encoding") from error


def _backup_key(keyring, version):
    key = keyring.get(version) if isinstance(keyring, dict) else None
    if not isinstance(key, (bytes, bytearray)) or len(key) != 32:
        raise ValueError("unknown-or-invalid-backup-key")
    return bytes(key)


def _derive_snapshot_key(kek, snapshot_id):
    if not isinstance(kek, (bytes, bytearray)) or len(kek) < 32:
        raise ValueError("invalid-injected-kek")
    return hmac.new(bytes(kek), b"shnas-backup-v1\x00" + snapshot_id.encode("ascii"),
                    hashlib.sha256).digest()


def _encrypt(key, plaintext, aad):
    nonce = os.urandom(AEAD_NONCE_BYTES)
    encryptor = Cipher(algorithms.AES(key), modes.GCM(nonce)).encryptor()
    encryptor.authenticate_additional_data(aad)
    ciphertext = encryptor.update(plaintext) + encryptor.finalize()
    return nonce, ciphertext, encryptor.tag


def _decrypt(key, nonce, ciphertext, tag, aad):
    try:
        decryptor = Cipher(algorithms.AES(key), modes.GCM(nonce, tag)).decryptor()
        decryptor.authenticate_additional_data(aad)
        return decryptor.update(ciphertext) + decryptor.finalize()
    except Exception as error:
        raise ValueError("backup-authentication-failed") from error


class BackupTarget:
    """Local external-disk and HTTPS (S3-compatible/NAS) object target.

    Authentication is injected as ephemeral HTTP headers and is never persisted.
    """

    def __init__(self, location, headers=None, timeout=15, ssl_context=None):
        parsed = urlparse(str(location))
        if parsed.scheme not in ("", "file", "disk", "https"):
            raise ValueError("backup-target-must-be-local-or-https")
        if parsed.scheme == "https" and ssl_context is not None and ssl_context.verify_mode == ssl.CERT_NONE:
            raise ValueError("backup-target-requires-tls-verification")
        if timeout <= 0 or timeout > 120:
            raise ValueError("invalid-backup-timeout")
        self.location, self.headers, self.timeout = str(location), dict(headers or {}), timeout
        self.ssl_context = ssl_context
        self.remote = parsed.scheme == "https"
        self.root = Path(parsed.path if parsed.scheme in ("file", "disk") else location) if not self.remote else None
        if not self.remote:
            self.root.mkdir(parents=True, exist_ok=True)

    def _url(self, name):
        return self.location.rstrip("/") + "/" + quote(name, safe="/")

    def exists(self, name):
        if not self.remote:
            return (self.root / name).is_file()
        request = urllib.request.Request(self._url(name), method="HEAD", headers=self.headers)
        try:
            with urllib.request.urlopen(request, timeout=self.timeout, context=self.ssl_context):
                return True
        except urllib.error.HTTPError as error:
            if error.code == 404:
                return False
            raise RuntimeError("backup-target-unavailable") from error
        except OSError as error:
            raise RuntimeError("backup-target-unavailable") from error

    def put_if_absent(self, name, payload):
        if self.exists(name):
            return False
        if not self.remote:
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            temporary = path.with_name(path.name + "." + uuid.uuid4().hex + ".new")
            try:
                with open(temporary, "xb") as writer:
                    writer.write(payload); writer.flush(); os.fsync(writer.fileno())
                try:
                    os.link(temporary, path)
                except FileExistsError:
                    return False
                _fsync_dir(path.parent)
                return True
            finally:
                temporary.unlink(missing_ok=True)
        request = urllib.request.Request(self._url(name), data=payload, method="PUT",
                                         headers={**self.headers, "If-None-Match": "*"})
        try:
            with urllib.request.urlopen(request, timeout=self.timeout, context=self.ssl_context):
                return True
        except urllib.error.HTTPError as error:
            if error.code in (409, 412):
                return False
            raise RuntimeError("backup-target-unavailable") from error
        except OSError as error:
            raise RuntimeError("backup-target-unavailable") from error

    def get(self, name, limit=BACKUP_MAX_CHUNK_BYTES + 65536):
        if not self.remote:
            with open(self.root / name, "rb") as reader:
                payload = reader.read(limit + 1)
        else:
            request = urllib.request.Request(self._url(name), headers=self.headers)
            try:
                with urllib.request.urlopen(request, timeout=self.timeout, context=self.ssl_context) as response:
                    payload = response.read(limit + 1)
            except (OSError, urllib.error.HTTPError) as error:
                raise RuntimeError("backup-target-unavailable") from error
        if len(payload) > limit:
            raise ValueError("backup-object-too-large")
        return payload
SMB_GROUP = os.environ.get("NAS_SMB_GROUP", "shnas")
SMB_GID = int(os.environ.get("NAS_SMB_GID", "1000"))
SMB_UID_BASE = int(os.environ.get("NAS_SMB_UID_BASE", "3000"))
SMB_UID_SPAN = int(os.environ.get("NAS_SMB_UID_SPAN", "60000"))


IDENTITY_SCHEMA = 2
IDENTITY_FILE = "identities.json"


def smb_uid(user_id, mappings=None):
    """Resolve the POSIX uid for an account id.

    A uid that is already recorded in the identity ledger is authoritative: files on
    disk and the Samba passdb are already built around it, so re-deriving one would
    orphan data.  Only genuinely new accounts fall back to the derived value.
    """
    if not isinstance(user_id, str) or not user_id:
        raise ValueError("invalid-account-id")
    for mapping in (mappings or {}).values():
        if mapping.get("id") == user_id and isinstance(mapping.get("uid"), int):
            return mapping["uid"]
    digest = hashlib.sha256(("shnas-smb-uid\0" + user_id).encode()).digest()
    return SMB_UID_BASE + int.from_bytes(digest[:4], "big") % SMB_UID_SPAN


def project_id(user_id, mappings=None):
    """Resolve the XFS project id for an account id, preferring the recorded value."""
    if not isinstance(user_id, str) or not user_id:
        raise ValueError("invalid-account-id")
    for mapping in (mappings or {}).values():
        if mapping.get("id") == user_id and isinstance(mapping.get("project_id"), int):
            return mapping["project_id"]
    digest = hashlib.sha256(("shnas-project-id\0" + user_id).encode()).digest()
    return 1 + int.from_bytes(digest[:4], "big") % (2 ** 31 - 1)


def _identity_path(state_root):
    return Path(state_root) / IDENTITY_FILE


def read_identities(state_root):
    """Load the identity ledger, tolerating a first run with no file yet."""
    try:
        with open(_identity_path(state_root), encoding="utf-8") as reader:
            record = json.load(reader)
    except FileNotFoundError:
        return {"mappings": {}, "schema": IDENTITY_SCHEMA}
    if not isinstance(record, dict) or not isinstance(record.get("mappings"), dict):
        raise ValueError("invalid-identity-ledger")
    if record.get("schema") != IDENTITY_SCHEMA:
        raise ValueError("unsupported-identity-schema")
    return record


def write_identities(state_root, record):
    """Persist the identity ledger atomically so a crash cannot truncate it."""
    path = _identity_path(state_root)
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, temporary_name = tempfile.mkstemp(prefix=path.name + ".", suffix=".new", dir=path.parent)
    temporary = Path(temporary_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as writer:
            json.dump(record, writer, sort_keys=True, separators=(",", ":"))
            writer.flush()
            os.fsync(writer.fileno())
        os.chmod(temporary, 0o600)
        os.replace(temporary, path)
        _fsync_dir(path.parent)
    finally:
        temporary.unlink(missing_ok=True)
    return record


def smb_accounts(connection, mappings=None):
    """List the accounts that should exist inside the Samba container."""
    rows = connection.execute(
        "SELECT id,username,state FROM users WHERE state IN ('active','password_change_required') "
        "ORDER BY username").fetchall()
    accounts = []
    for row in rows:
        name = row["username"]
        if not re.fullmatch(r"[a-z0-9][a-z0-9_.-]{0,31}", name.lower()):
            continue
        accounts.append({"id": row["id"], "username": name.lower(),
                         "uid": smb_uid(row["id"], mappings)})
    return accounts


def render_smb_environment(accounts, secrets_by_username):
    """Render the declarative ACCOUNT_/UID_/GROUPS_ lines the Samba image consumes."""
    lines = ["GROUP_%s=%d" % (SMB_GROUP, SMB_GID)]
    for account in accounts:
        name = account["username"]
        secret = secrets_by_username.get(name)
        if not secret:
            continue
        if "\n" in secret or "\r" in secret:
            raise ValueError("invalid-smb-secret")
        lines.append("ACCOUNT_%s=%s" % (name, secret))
        lines.append("UID_%s=%d" % (name, account["uid"]))
        lines.append("GROUPS_%s=%s" % (name, SMB_GROUP))
    return "\n".join(lines) + "\n"


def reconcile_smb_ownership(root, accounts, chown=None):
    """Point each home directory at its derived uid and the shared group."""
    chown = chown or os.chown
    root = Path(root)
    applied = []
    for account in accounts:
        home = root / "homes" / account["id"]
        if not home.is_dir() or home.is_symlink():
            continue
        chown(home, account["uid"], SMB_GID)
        for entry in home.rglob("*"):
            if entry.is_symlink():
                continue
            chown(entry, account["uid"], SMB_GID)
        applied.append(account["username"])
    shared = root / "shared"
    if shared.is_dir() and not shared.is_symlink():
        chown(shared, SMB_GID, SMB_GID)
    return applied


def ensure_cooperative_access(root, accounts, chmod=None):
    """Grant the shared group access to each home before ownership moves off uid 1000.

    The web container runs as the group owner rather than as the account, so a home
    left at mode 700 would lock the application out the moment the uid changes.
    """
    chmod = chmod or os.chmod
    root = Path(root)
    adjusted = []
    for account in accounts:
        home = root / "homes" / account["id"]
        if not home.is_dir() or home.is_symlink():
            continue
        for entry in [home] + [path for path in home.rglob("*") if not path.is_symlink()]:
            mode = stat.S_IMODE(entry.stat().st_mode)
            wanted = mode | 0o060 | (0o010 if entry.is_dir() else 0)
            if wanted != mode:
                chmod(entry, wanted)
                adjusted.append(str(entry))
    return adjusted


def _open_state_database(data_root):
    path = Path(data_root) / ".shnas.db"
    connection = sqlite3.connect(str(path))
    connection.row_factory = sqlite3.Row
    return connection


def sync_identities(data_root, state_root):
    """Record a uid and project id for every account that does not have one yet.

    Existing entries are never rewritten.  A uid change would orphan every file the
    account already owns, so new accounts are added and the rest are left intact.
    If the old account id has disappeared and its old home is gone, a same-name
    account recreation is safe to rebind to the existing uid/project identity.
    """
    record = read_identities(state_root)
    mappings = dict(record["mappings"])
    connection = _open_state_database(data_root)
    try:
        rows = connection.execute("SELECT id,username,state FROM users ORDER BY username").fetchall()
    finally:
        connection.close()
    current_ids = {row["id"] for row in rows}
    added = []
    rebound = []
    for row in rows:
        name = row["username"].lower()
        if not re.fullmatch(r"[a-z0-9][a-z0-9_.-]{0,31}", name):
            continue
        existing = mappings.get(name)
        if existing and existing.get("id") == row["id"]:
            continue
        if existing:
            old_id = existing.get("id")
            old_home = Path(data_root) / "homes" / str(old_id)
            if old_id not in current_ids and not old_home.exists():
                mappings[name] = {
                    "id": row["id"],
                    "uid": existing.get("uid", smb_uid(row["id"], mappings)),
                    "project_id": existing.get("project_id", project_id(row["id"], mappings)),
                }
                rebound.append(name)
                continue
            raise ValueError("identity-username-reused")
        mappings[name] = {"id": row["id"], "uid": smb_uid(row["id"], mappings),
                          "project_id": project_id(row["id"], mappings)}
        added.append(name)
    if added or rebound:
        write_identities(state_root, {"mappings": mappings, "schema": IDENTITY_SCHEMA})
    return {"synchronized": True, "added": added, "rebound": rebound}


def reconcile_identities(data_root, state_root, container=None, runner=None):
    """Align home-directory ownership with the recorded uid for each active account."""
    record = read_identities(state_root)
    connection = _open_state_database(data_root)
    try:
        accounts = smb_accounts(connection, record["mappings"])
    finally:
        connection.close()
    # Group access must land before ownership moves, or the application loses its
    # only path into a home the instant the uid changes.
    relaxed = ensure_cooperative_access(data_root, accounts)
    applied = reconcile_smb_ownership(data_root, accounts)
    return {"reconciled": True, "accounts": applied, "relaxed": len(relaxed)}


def reconcile_quotas(data_root, state_root, runner=None):
    """Apply each account's DB quota to its XFS project and report observed usage."""
    runner = runner or subprocess.run
    record = read_identities(state_root)
    # Project quotas need an XFS mount with prjquota enabled. The deployment can sit
    # on plain ext4, where enforcement is simply unavailable; say so once instead of
    # failing the timer every minute or pretending the limits were applied.
    if not _project_quota_supported(data_root, runner):
        return {"mount": str(data_root), "quotas": {}, "reconciled": False,
                "skipped": "project-quota-unsupported"}
    connection = _open_state_database(data_root)
    try:
        rows = connection.execute(
            "SELECT id,username,state,quota_bytes FROM users ORDER BY username").fetchall()
    finally:
        connection.close()
    data_root = Path(data_root)
    quotas = {}
    for row in rows:
        name = row["username"].lower()
        mapping = record["mappings"].get(name)
        if not mapping or mapping.get("id") != row["id"]:
            continue
        home = data_root / "homes" / row["id"]
        if not home.is_dir() or home.is_symlink():
            continue
        identifier = mapping["project_id"]
        limit = int(row["quota_bytes"]) if row["state"] != "retired" else 0
        _run_quota_command(runner, ["project", "-s", "-p", str(home), str(identifier)], data_root)
        _run_quota_command(runner, ["limit", "-p", "bhard=" + str(limit), str(identifier)], data_root)
        quotas[name] = {"hard_bytes": limit, "project_id": identifier}
    return {"mount": str(data_root), "quotas": quotas, "reconciled": True}


def _run_quota_command(runner, arguments, mount):
    """Run one xfs_quota subcommand against a mount, failing loudly on setup errors."""
    command = ["xfs_quota", "-x", "-c", " ".join(arguments), str(mount)]
    try:
        completed = runner(command, check=False, text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    except OSError as error:
        raise RuntimeError("quota-tool-unavailable") from error
    # xfs_quota reports setup failures on stderr while still exiting 0, so a silent
    # no-op would otherwise look like a successfully applied quota.
    output = (completed.stderr or "") + (completed.stdout or "")
    if completed.returncode != 0 or "xfs_quota:" in output:
        raise RuntimeError("quota-command-failed: " + " ".join(output.split())[:200])
    return completed.stdout


def _project_quota_supported(data_root, runner):
    """Whether the mount holding data_root can enforce XFS project quotas."""
    try:
        _run_quota_command(runner, ["print"], data_root)
    except RuntimeError:
        return False
    except OSError:
        return False
    return True


MAINTENANCE_SERVICES = (
    "web", "webdav", "samba", "worker", "media-worker", "archive-dedup-worker",
)
MAINTENANCE_TTL = 300
MAINTENANCE_WRITERS = MAINTENANCE_SERVICES


class MaintenanceFence:
    """Deployment-owned exclusive maintenance proof; never a worker lease."""

    def __init__(self, path, owner, process_probe, now=None, ttl=MAINTENANCE_TTL,
                 on_release=None):
        self.path = Path(path)
        self.owner = owner
        self.process_probe = process_probe
        self.now = now or time.time
        self.ttl = ttl
        self.fd = None
        self.proof = None
        self.on_release = on_release if callable(on_release) else None

    def acquire(self):
        if (not isinstance(self.owner, str) or not self.owner or len(self.owner) > 128 or
                not callable(self.process_probe) or not isinstance(self.ttl, int) or self.ttl <= 0):
            raise ValueError("invalid-maintenance-fence")
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self.fd = os.open(self.path, os.O_CREAT | os.O_RDWR, 0o600)
        try:
            fcntl.flock(self.fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            os.close(self.fd); self.fd = None
            raise RuntimeError("maintenance-in-progress") from error
        now = int(self.now())
        self.proof = {"version": 1, "nonce": uuid.uuid4().hex, "owner": self.owner,
                      "pid": os.getpid(), "acquired": now, "expires": now + self.ttl}
        os.ftruncate(self.fd, 0)
        os.write(self.fd, _canonical(self.proof))
        os.fsync(self.fd)
        _fsync_dir(self.path.parent)
        self.assert_quiescent()
        return self

    def assert_quiescent(self):
        if self.fd is None or self.proof is None:
            raise PermissionError("maintenance-proof-required")
        if int(self.now()) >= self.proof["expires"]:
            raise PermissionError("maintenance-proof-stale")
        try:
            os.lseek(self.fd, 0, os.SEEK_SET)
            stored = json.loads(os.read(self.fd, 4096))
        except (OSError, ValueError, json.JSONDecodeError) as error:
            raise PermissionError("maintenance-proof-invalid") from error
        if stored != self.proof or stored.get("pid") != os.getpid():
            raise PermissionError("maintenance-proof-invalid")
        for service in MAINTENANCE_SERVICES:
            if self.process_probe(service):
                raise PermissionError("maintenance-writer-live:" + service)
        return self.proof
    def renew(self):
        """Renew this deployment-owned proof after confirming every writer is quiescent."""
        if self.fd is None or self.proof is None:
            return self.assert_quiescent()
        now = int(self.now())
        # Backup and restore call renew for each copied file/chunk. Re-running a
        # Docker inventory command for every small chunk makes a large repository
        # spend most of its time in the CLI. The proof is checked at acquisition
        # and again before its expiry window; small test TTLs always re-check.
        if self.ttl > 10 and now < self.proof["expires"] - self.ttl // 3:
            return self.proof
        self.assert_quiescent()
        self.proof["expires"] = now + self.ttl
        os.ftruncate(self.fd, 0)
        os.lseek(self.fd, 0, os.SEEK_SET)
        os.write(self.fd, _canonical(self.proof))
        os.fsync(self.fd)
        _fsync_dir(self.path.parent)
        return self.proof


    def release(self):
        if self.fd is not None:
            fcntl.flock(self.fd, fcntl.LOCK_UN)
            os.close(self.fd)
            self.fd = None
            self.proof = None
        callback = self.on_release
        self.on_release = None
        if callback is not None:
            callback()

    def __enter__(self):
        # orchestrate_maintenance() returns an already acquired fence. Make the
        # context-manager form idempotent so it cannot lock the same proof twice.
        return self if self.fd is not None and self.proof is not None else self.acquire()

    def __exit__(self, *_):
        self.release()


def maintenance_fence(path, owner, process_probe, now=None, ttl=MAINTENANCE_TTL,
                      on_release=None):
    return MaintenanceFence(path, owner, process_probe, now, ttl, on_release)

class ComposeMaintenanceAdapter:
    """Deployment-orchestration adapter for stopping and probing every writer."""

    def __init__(self, compose_file="compose.yaml", project=None, runner=None):
        self.compose_file = str(compose_file)
        self.project = project
        self.runner = runner or subprocess.run
        self.writer_ids = None
        if (not isinstance(self.project, str) or
                not re.fullmatch(r"[a-z0-9][a-z0-9_-]*", self.project)):
            raise ValueError("compose-project-required")

    def _command(self, *args):
        return ["docker", "compose", "-f", self.compose_file, "-p", self.project, *args]

    def _run_command(self, command):
        try:
            return self.runner(command, check=False, text=True,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        except OSError as error:
            raise RuntimeError("maintenance-orchestrator-unavailable") from error

    def _run(self, *args):
        return self._run_command(self._command(*args))

    def _container_ids(self, *filters):
        command = ["docker", "ps", "--all", "--quiet"]
        for label in filters:
            command.extend(["--filter", "label=" + label])
        result = self._run_command(command)
        if result.returncode:
            raise RuntimeError("maintenance-inventory-failed")
        return tuple(line.strip() for line in result.stdout.splitlines() if line.strip())

    def _writer_ids(self):
        project_label = "com.docker.compose.project=" + self.project
        writer_ids = {}
        for service in MAINTENANCE_WRITERS:
            ids = self._container_ids(
                project_label, "com.docker.compose.service=" + service, "com.shnas.writer=true")
            if len(ids) != 1:
                raise PermissionError("maintenance-writer-inventory:" + service)
            writer_ids[service] = ids[0]
        labelled = set(self._container_ids(project_label, "com.shnas.writer=true"))
        if labelled != set(writer_ids.values()):
            raise PermissionError("maintenance-writer-inventory:unexpected")
        return writer_ids

    def _running(self, container_id):
        result = self._run_command(
            ["docker", "inspect", "--format", "{{.State.Running}}", container_id])
        if result.returncode:
            raise RuntimeError("maintenance-probe-failed")
        state = result.stdout.strip()
        if state not in ("true", "false"):
            raise RuntimeError("maintenance-probe-failed")
        return state == "true"

    def stop_writers(self):
        self.writer_ids = self._writer_ids()
        try:
            result = self._run("stop", *MAINTENANCE_WRITERS)
            if result.returncode:
                raise RuntimeError("maintenance-stop-failed")
            current = self._writer_ids()
            if current != self.writer_ids:
                raise PermissionError("maintenance-writer-inventory:changed")
            for service, container_id in current.items():
                if self._running(container_id):
                    raise PermissionError("maintenance-writer-live:" + service)
            return self
        except Exception as error:
            # Compose can stop a prefix of the services before returning an
            # error. Restore the exact inventory before handing the failure back.
            try:
                self.start_writers()
            except Exception as recovery_error:
                raise RuntimeError("maintenance-recovery-failed") from recovery_error
            raise

    def start_writers(self):
        """Start the same writer containers that were stopped for maintenance."""
        if not isinstance(self.writer_ids, dict):
            return self
        current = self._writer_ids()
        if current != self.writer_ids:
            raise PermissionError("maintenance-writer-inventory:changed")
        result = self._run("start", *MAINTENANCE_WRITERS)
        if result.returncode:
            raise RuntimeError("maintenance-start-failed")
        current = self._writer_ids()
        if current != self.writer_ids:
            raise PermissionError("maintenance-writer-inventory:changed")
        for service, container_id in current.items():
            if not self._running(container_id):
                raise RuntimeError("maintenance-writer-not-running:" + service)
        return self

    def process_probe(self, service):
        if service not in MAINTENANCE_WRITERS:
            raise ValueError("unknown-maintenance-writer")
        current = self._writer_ids()
        if self.writer_ids is None or current != self.writer_ids:
            raise PermissionError("maintenance-writer-inventory:changed")
        return self._running(current[service])


def orchestrate_maintenance(root, owner, adapter=None, now=None, ttl=MAINTENANCE_TTL):
    """Stop the authoritative writer inventory before issuing a renewable proof."""
    adapter = adapter or ComposeMaintenanceAdapter()
    if not isinstance(adapter, ComposeMaintenanceAdapter):
        raise ValueError("invalid-maintenance-adapter")
    adapter.stop_writers()
    fence = maintenance_fence(_maintenance_path(root), owner, adapter.process_probe, now, ttl,
                              on_release=adapter.start_writers)
    try:
        return fence.acquire()
    except Exception:
        fence.release()
        raise


def _require_maintenance(fence):
    if not isinstance(fence, MaintenanceFence):
        raise PermissionError("maintenance-proof-required")
    return fence.assert_quiescent()


def _maintenance_path(root):
    authority = os.environ.get("NAS_MAINTENANCE_AUTHORITY")
    return Path(authority) / "proof.lock" if authority else Path(root).resolve().parent / ".shnas-maintenance.lock"


def _source_fence(root):
    """Return a repeatable filesystem generation for callers without an immutable snapshot."""
    records = []
    for base, dirs, files in os.walk(root, followlinks=False):
        dirs[:] = sorted(d for d in dirs if not (Path(base) / d).is_symlink())
        for name in sorted(files):
            source = Path(base) / name
            if source.is_symlink() or not source.is_file():
                raise ValueError("backup-source-contains-unsafe-file")
            info = source.stat()
            records.append((source.relative_to(root).as_posix(), info.st_dev, info.st_ino,
                            info.st_size, info.st_mtime_ns, info.st_ctime_ns))
    return hashlib.sha256(_canonical(records)).hexdigest()


def _snapshot_files(root, staging):
    root = Path(root).resolve()
    if not root.is_dir():
        raise ValueError("backup-source-directory-required")
    for base, dirs, files in os.walk(root, followlinks=False):
        dirs[:] = sorted(d for d in dirs if not (Path(base) / d).is_symlink())
        for name in sorted(files):
            source = Path(base) / name
            if source.is_symlink() or not source.is_file():
                raise ValueError("backup-source-contains-unsafe-file")
            relative = source.relative_to(root).as_posix()
            copied = staging / relative
            copied.parent.mkdir(parents=True, exist_ok=True)
            if source.suffix in (".db", ".sqlite", ".sqlite3"):
                with sqlite3.connect("file:%s?mode=ro" % source.as_uri()[7:], uri=True) as input_db, sqlite3.connect(copied) as output_db:
                    input_db.backup(output_db)
            else:
                shutil.copyfile(source, copied)
            yield relative, copied

def _read_authenticated_manifest(target, snapshot_id, keyring):
    try:
        wrapped = json.loads(target.get("manifests/" + snapshot_id))
    except OSError as error:
        raise ValueError("backup-manifest-missing") from error
    except (UnicodeDecodeError, json.JSONDecodeError, ValueError) as error:
        raise ValueError("backup-manifest-corrupt") from error
    if not isinstance(wrapped, dict):
        raise ValueError("backup-manifest-corrupt")
    version = wrapped.get("key_version")
    key = _backup_key(keyring, version)
    format_version = wrapped.get("format_version", 1)
    if format_version not in (1, BACKUP_FORMAT_VERSION):
        raise ValueError("invalid-backup-manifest")
    aad = _canonical({"v": format_version, "snapshot": snapshot_id, "type": "manifest"})
    manifest = json.loads(_decrypt(key, _unb64(wrapped.get("n")), _unb64(wrapped.get("c")),
                                   _unb64(wrapped.get("t")), aad))
    if manifest.get("snapshot") != snapshot_id or manifest.get("version") != format_version:
        raise ValueError("invalid-backup-manifest")
    return manifest


def create_backup(source, target, keyring, active_key_version, kek, snapshot_id=None,
                  chunk_size=BACKUP_CHUNK_BYTES, maintenance=None, heartbeat=None):
    """Create an encrypted snapshot staged while a maintenance fence is held."""
    _require_backup_crypto()
    if not isinstance(chunk_size, int) or not 0 < chunk_size <= BACKUP_MAX_CHUNK_BYTES:
        raise ValueError("invalid-backup-chunk-size")
    _require_maintenance(maintenance)
    if heartbeat is not None and not callable(heartbeat):
        raise ValueError("invalid-backup-heartbeat")
    key = _backup_key(keyring, active_key_version)
    source = Path(source).resolve()
    if not isinstance(kek, (bytes, bytearray)) or len(kek) < 32:
        raise ValueError("invalid-injected-kek")
    kek_generation = hashlib.sha256(bytes(kek)).hexdigest()

    def fenced():
        maintenance.renew()
        if heartbeat is not None and heartbeat() is not True:
            raise PermissionError("fenced-job-required")
    fenced()

    target = target if isinstance(target, BackupTarget) else BackupTarget(target)

    with tempfile.TemporaryDirectory(prefix="shnas-backup-") as temporary:
        fenced()
        files = list(_snapshot_files(source, Path(temporary)))
        inventory = []
        for relative, copied in files:
            fenced()
            chunks = []
            with open(copied, "rb") as reader:
                while True:
                    plaintext = reader.read(chunk_size)
                    if not plaintext:
                        break
                    chunks.append({"hash": hashlib.sha256(plaintext).hexdigest(), "size": len(plaintext)})
            inventory.append({"path": relative, "chunks": chunks})
        fenced()
        fingerprint = hashlib.sha256(_canonical(inventory)).hexdigest()
        snapshot_id = snapshot_id or fingerprint
        if not isinstance(snapshot_id, str) or not re.fullmatch(r"[a-zA-Z0-9._-]{1,128}", snapshot_id):
            raise ValueError("invalid-snapshot-id")
        for entry, (_, copied) in zip(inventory, files):
            with open(copied, "rb") as reader:
                for chunk in entry["chunks"]:
                    fenced()
                    plaintext = reader.read(chunk_size)
                    name = "chunks/" + kek_generation + "/" + chunk["hash"]
                    if not target.exists(name):
                        aad = _canonical({"v": BACKUP_FORMAT_VERSION, "type": "chunk",
                                          "generation": kek_generation, "hash": chunk["hash"]})
                        chunk_key = _derive_snapshot_key(kek, chunk["hash"])
                        nonce, ciphertext, tag = _encrypt(chunk_key, plaintext, aad)
                        fenced()
                        target.put_if_absent(name, _canonical({"v": 1, "n": _b64(nonce), "t": _b64(tag),
                                                              "c": _b64(ciphertext)}))
        manifest = {"version": BACKUP_FORMAT_VERSION, "algorithm": AEAD_ALGORITHM, "snapshot": snapshot_id,
                    "key_version": active_key_version, "kek_ref": kek_generation,
                    "kek_generation": kek_generation, "inventory_hash": fingerprint, "files": inventory}
        aad = _canonical({"v": BACKUP_FORMAT_VERSION, "snapshot": snapshot_id, "type": "manifest"})
        nonce, ciphertext, tag = _encrypt(key, _canonical(manifest), aad)
        wrapped = _canonical({"v": 1, "format_version": BACKUP_FORMAT_VERSION, "key_version": active_key_version,
                              "n": _b64(nonce), "t": _b64(tag), "c": _b64(ciphertext)})
        manifest_name = "manifests/" + snapshot_id
        fenced()
        if not target.put_if_absent(manifest_name, wrapped):
            if _canonical(_read_authenticated_manifest(target, snapshot_id, keyring)) != _canonical(manifest):
                raise ValueError("snapshot-id-conflict")
    return snapshot_id


def _restore_candidate(destination, candidate_name):
    """Return a validated, sibling-only restore staging path."""
    if (not isinstance(candidate_name, str) or Path(candidate_name).is_absolute() or
            Path(candidate_name).name != candidate_name or
            not re.fullmatch(r"\.shnas-restore-candidate(?:-[0-9a-f]{32})?", candidate_name)):
        raise ValueError("invalid-restore-candidate")
    candidate = destination.parent / candidate_name
    if candidate.parent != destination.parent or candidate == destination:
        raise ValueError("invalid-restore-candidate")
    return candidate


def _remove_restore_candidate(candidate):
    """Remove only a verified, non-symlink staging directory."""
    try:
        mode = candidate.lstat().st_mode
    except FileNotFoundError:
        return
    if not stat.S_ISDIR(mode) or stat.S_ISLNK(mode) or candidate.resolve().parent != candidate.parent:
        raise ValueError("invalid-restore-candidate")
    shutil.rmtree(candidate)


def restore_backup(target, snapshot_id, destination, keyring, kek, maintenance_path=None,
                   owner=None, process_probe=None, candidate_name=None, maintenance=None,
                   verify_only=False):
    """Verify every authenticated chunk into a sibling candidate, then cut over."""
    _require_backup_crypto()
    if not isinstance(snapshot_id, str) or not re.fullmatch(r"[a-zA-Z0-9._-]{1,128}", snapshot_id):
        raise ValueError("invalid-snapshot-id")
    if not isinstance(verify_only, bool):
        raise ValueError("invalid-restore-mode")
    target = target if isinstance(target, BackupTarget) else BackupTarget(target)
    manifest = _read_authenticated_manifest(target, snapshot_id, keyring)
    format_version = manifest["version"]
    if not isinstance(manifest.get("kek_ref"), str) or not hmac.compare_digest(
            manifest["kek_ref"], hashlib.sha256(bytes(kek)).hexdigest()):
        raise ValueError("backup-kek-mismatch")
    kek_generation = manifest.get("kek_generation", manifest["kek_ref"])
    if not isinstance(kek_generation, str) or not re.fullmatch(r"[0-9a-f]{64}", kek_generation):
        raise ValueError("invalid-backup-manifest")
    destination = Path(destination).resolve()
    if candidate_name is not None:
        raise ValueError("invalid-restore-candidate")
    candidate = _restore_candidate(destination, ".shnas-restore-candidate-" + uuid.uuid4().hex)
    owns_maintenance = maintenance is None
    if owns_maintenance:
        maintenance = MaintenanceFence(maintenance_path or _maintenance_path(destination), owner,
                                      process_probe)
        maintenance.acquire()
    else:
        _require_maintenance(maintenance)
    lock = None
    try:
        lock = _acquire_restore_lock(destination)
        _require_maintenance(maintenance)
        _remove_restore_candidate(candidate)
        candidate.mkdir()
        try:
            for entry in manifest.get("files", []):
                relative = entry.get("path")
                if not isinstance(relative, str) or Path(relative).is_absolute() or ".." in Path(relative).parts:
                    raise ValueError("invalid-backup-path")
                output = candidate / relative
                output.parent.mkdir(parents=True, exist_ok=True)
                with open(output, "xb") as writer:
                    for chunk in entry.get("chunks", []):
                        digest, size = chunk.get("hash"), chunk.get("size")
                        if not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest) or not isinstance(size, int) or not 0 <= size <= BACKUP_MAX_CHUNK_BYTES:
                            raise ValueError("invalid-backup-chunk")
                        name = ("chunks/" + kek_generation + "/" + digest if format_version >= 2
                                else "chunks/" + digest)
                        # A damaged object is a corrupt backup, not a decoding accident:
                        # report it as such so the caller can act on it.
                        try:
                            envelope = json.loads(target.get(name))
                        except OSError as error:
                            raise ValueError("backup-chunk-missing") from error
                        except (UnicodeDecodeError, json.JSONDecodeError, ValueError) as error:
                            raise ValueError("backup-chunk-corrupt") from error
                        if not isinstance(envelope, dict):
                            raise ValueError("backup-chunk-corrupt")
                        aad_data = {"v": format_version, "type": "chunk", "hash": digest}
                        if format_version >= 2:
                            aad_data["generation"] = kek_generation
                        plaintext = _decrypt(_derive_snapshot_key(kek, digest), _unb64(envelope.get("n")),
                                             _unb64(envelope.get("c")), _unb64(envelope.get("t")), _canonical(aad_data))
                        if len(plaintext) != size or hashlib.sha256(plaintext).hexdigest() != digest:
                            raise ValueError("backup-content-hash-mismatch")
                        writer.write(plaintext)
                    writer.flush(); os.fsync(writer.fileno())
            if hashlib.sha256(_canonical(manifest["files"])).hexdigest() != manifest.get("inventory_hash"):
                raise ValueError("backup-manifest-hash-mismatch")
            fsync_tree(candidate)
            if verify_only:
                _remove_restore_candidate(candidate)
                return "verified"
            return _restore_cutover_locked(destination, candidate, maintenance)
        except Exception:
            _remove_restore_candidate(candidate)
            raise
    finally:
        if lock is not None:
            _release_restore_lock(destination, lock)
        if owns_maintenance:
            maintenance.release()

AEAD_ALGORITHM = "AES-256-GCM"
AEAD_NONCE_BYTES = 12
AEAD_TAG_BYTES = 16
JOURNAL_PREFIX = ".shnas-restore-"
JOURNAL_SUFFIX = ".json"


def _fsync_file(path):
    fd = os.open(path, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def _fsync_dir(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def fsync_tree(root):
    """Persist payload files before a root-level rename cutover."""
    root = Path(root)
    for base, dirs, files in os.walk(root):
        for name in files:
            _fsync_file(Path(base) / name)
        for name in dirs:
            _fsync_dir(Path(base) / name)
    _fsync_dir(root)


def _journal_path(root):
    root = Path(root)
    return root.parent / (JOURNAL_PREFIX + root.name + JOURNAL_SUFFIX)
def _restore_lock_path(root):
    return Path(root).parent / ("." + Path(root).name + ".restore.lock")
def _acquire_restore_lock(root):
    fd = os.open(_restore_lock_path(root), os.O_CREAT | os.O_RDWR, 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return fd
    except BlockingIOError as error:
        os.close(fd)
        raise RuntimeError("restore-in-progress") from error
def _release_restore_lock(root, fd):
    fcntl.flock(fd, fcntl.LOCK_UN)
    os.close(fd)


def _write_journal(path, record):
    fd, temporary_name = tempfile.mkstemp(prefix=path.name + ".", suffix=".new", dir=path.parent)
    temporary = Path(temporary_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as writer:
            json.dump(record, writer, sort_keys=True, separators=(",", ":"))
            writer.flush()
            os.fsync(writer.fileno())
        os.replace(temporary, path)
        _fsync_dir(path.parent)
    finally:
        temporary.unlink(missing_ok=True)


def _read_journal(path, root):
    with open(path, encoding="utf-8") as reader:
        record = json.load(reader)
    if not isinstance(record, dict) or set(record) != {"version", "state", "root", "staged", "old"} or type(record["version"]) is not int or record["version"] != 1 or record["state"] not in ("prepared", "old_moved", "committed"):
        raise ValueError("invalid-restore-journal")
    root = Path(root).resolve()
    values = [record[name] for name in ("root", "staged", "old")]
    if not all(isinstance(value, str) and value for value in values):
        raise ValueError("invalid-restore-journal")
    journal_root, staged, old = (Path(value) for value in values)
    if journal_root != root or journal_root != journal_root.resolve() or staged != staged.resolve() or old != old.resolve() or len({journal_root, staged, old}) != 3 or staged.parent != root.parent or old.parent != root.parent:
        raise ValueError("invalid-restore-journal")
    match = re.fullmatch(r"\." + re.escape(root.name) + r"\.restore-old-[0-9a-f]{32}", old.name)
    if not match:
        raise ValueError("invalid-restore-journal")
    return record


def _validate_cutover(root, staged, maintenance):
    root, staged = Path(root).resolve(), Path(staged).resolve()
    _require_maintenance(maintenance)
    if not root.exists() or not root.is_dir() or not staged.exists() or not staged.is_dir():
        raise ValueError("restore-root-and-staged-directory-required")
    if root.parent != staged.parent or root == staged:
        raise ValueError("restore-must-use-same-parent")
    return root, staged


def _recover_restore_locked(root, maintenance):
    """Finish recovery while the root restore lock is held."""
    _require_maintenance(maintenance)
    journal = _journal_path(root)
    if not journal.exists():
        return "none"
    record = _read_journal(journal, root)
    old, staged = Path(record["old"]), Path(record["staged"])
    if old.parent != root.parent or staged.parent != root.parent:
        raise ValueError("invalid-restore-journal")
    if record["state"] in ("prepared", "old_moved"):
        if record["state"] == "old_moved" and root.exists() and old.exists() and not staged.exists():
            record["state"] = "committed"
            _write_journal(journal, record)
            return "completed"
        if not root.exists() and old.exists():
            os.replace(old, root)
            _fsync_dir(root.parent)
        elif root.exists() and old.exists():
            raise RuntimeError("restore-recovery-ambiguous")
        journal.unlink()
        _fsync_dir(root.parent)
        return "rolled-back"
    if not root.exists():
        raise RuntimeError("restore-committed-root-missing")
    return "completed"


def recover_restore(root, maintenance):
    """Finish a post-PONR cutover or roll back a pre-PONR interrupted one."""
    root = Path(root).resolve()
    _require_maintenance(maintenance)
    lock = _acquire_restore_lock(root)
    try:
        return _recover_restore_locked(root, maintenance)
    finally:
        _release_restore_lock(root, lock)


def _restore_cutover_locked(root, staged, maintenance, crash_at=None):
    """Perform cutover while the caller holds the root restore lock."""
    root, staged = _validate_cutover(root, staged, maintenance)
    journal = _journal_path(root)
    if journal.exists():
        raise RuntimeError("restore-recovery-required")
    fsync_tree(staged)
    old = root.parent / ("." + root.name + ".restore-old-" + uuid.uuid4().hex)
    record = {"version": 1, "state": "prepared", "root": str(root), "staged": str(staged), "old": str(old)}
    _write_journal(journal, record)
    os.replace(root, old)
    _fsync_dir(root.parent)
    record["state"] = "old_moved"
    _write_journal(journal, record)
    if crash_at == "old_moved":
        raise RuntimeError("injected-crash")
    try:
        os.replace(staged, root)
        _fsync_dir(root.parent)
    except Exception:
        os.replace(old, root)
        _fsync_dir(root.parent)
        journal.unlink(missing_ok=True)
        _fsync_dir(root.parent)
        raise
    if crash_at == "root_moved":
        raise RuntimeError("injected-crash")
    record["state"] = "committed"
    _write_journal(journal, record)
    if crash_at == "committed":
        raise RuntimeError("injected-crash")
    return "committed"


def restore_cutover(root, staged, maintenance, crash_at=None):
    """Atomically replace a complete NAS root with a staged sibling."""
    root, staged = _validate_cutover(root, staged, maintenance)
    lock = _acquire_restore_lock(root)
    try:
        return _restore_cutover_locked(root, staged, maintenance, crash_at)
    finally:
        _release_restore_lock(root, lock)

def _finalize_restore_locked(root, maintenance):
    """Discard a committed rollback root while the root restore lock is held."""
    _require_maintenance(maintenance)
    journal = _journal_path(root)
    if not journal.exists():
        raise RuntimeError("restore-finalize-not-required")
    record = _read_journal(journal, root)
    if record["state"] != "committed" or not root.is_dir():
        raise RuntimeError("restore-not-finalizable")
    old = Path(record["old"])
    if old.exists():
        shutil.rmtree(old)
        _fsync_dir(root.parent)
    journal.unlink()
    _fsync_dir(root.parent)
    return "finalized"


def finalize_restore(root, maintenance):
    """Discard the retained pre-cutover root only after explicit authorization."""
    root = Path(root).resolve()
    _require_maintenance(maintenance)
    lock = _acquire_restore_lock(root)
    try:
        return _finalize_restore_locked(root, maintenance)
    finally:
        _release_restore_lock(root, lock)


def validate_backup_envelope(envelope, keys):
    """Validate metadata for an externally implemented, versioned AEAD envelope."""
    if not isinstance(envelope, dict) or envelope.get("version") != 1:
        raise ValueError("unsupported-envelope-version")
    if envelope.get("algorithm") != AEAD_ALGORITHM:
        raise ValueError("unsupported-aead-algorithm")
    key_version = envelope.get("key_version")
    if not isinstance(key_version, int) or key_version < 1 or key_version not in keys:
        raise ValueError("unknown-key-version")
    nonce, tag = envelope.get("nonce"), envelope.get("tag")
    if not isinstance(nonce, (bytes, bytearray)) or len(nonce) != AEAD_NONCE_BYTES:
        raise ValueError("invalid-aead-nonce")
    if not isinstance(tag, (bytes, bytearray)) or len(tag) != AEAD_TAG_BYTES:
        raise ValueError("invalid-aead-tag")
    return key_version


def validate_kek_rotation(keys, active_version, injected_kek):
    """Validate independently injected KEK material without retaining it."""
    if not isinstance(keys, dict) or not isinstance(active_version, int) or active_version not in keys:
        raise ValueError("invalid-active-key-version")
    if not isinstance(injected_kek, (bytes, bytearray)) or len(injected_kek) < 32:
        raise ValueError("invalid-injected-kek")
    metadata = keys[active_version]
    if not isinstance(metadata, dict) or metadata.get("state") != "active":
        raise ValueError("active-key-not-usable")
    for version, value in keys.items():
        if not isinstance(version, int) or version < 1 or not isinstance(value, dict) or value.get("state") not in ("active", "retired"):
            raise ValueError("invalid-key-metadata")
    return active_version


def _worker_job_columns(connection):
    return {row[1] for row in connection.execute("PRAGMA table_info(worker_jobs)")}


def prepare_worker_jobs(connection):
    """Validate that the controller-applied worker schema is complete; never migrate lazily."""
    required = {
        "id", "worker", "state", "payload", "owner", "lease_expires", "attempts",
        "created", "updated", "lease_fence", "retry_at", "max_attempts", "last_error",
        "delivery_key", "submitter_id", "result",
    }
    if not required.issubset(_worker_job_columns(connection)):
        raise RuntimeError("worker-schema-migration-required")
    tables = {row[0] for row in connection.execute(
        "SELECT name FROM sqlite_master WHERE type='table'")}
    if "schema_migrations" in tables:
        row = connection.execute("SELECT MAX(version) FROM schema_migrations").fetchone()
        if not row or row[0] is None or row[0] < 16:
            raise RuntimeError("worker-schema-migration-required")

def enqueue_worker_job(connection, job_id, worker, payload, now=None, max_attempts=3):
    """Add one idempotent job for an executable worker kind."""
    if worker not in ("backup", "archive_dedup", "media"):
        raise ValueError("invalid-worker-kind")
    if not isinstance(job_id, str) or not re.fullmatch(r"[A-Za-z0-9._:-]{1,128}", job_id):
        raise ValueError("invalid-job-id")
    if not isinstance(payload, dict) or not isinstance(max_attempts, int) or not 1 <= max_attempts <= 10:
        raise ValueError("invalid-worker-job")
    now = int(time.time() if now is None else now)
    prepare_worker_jobs(connection)
    cursor = connection.execute(
        "INSERT OR IGNORE INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,created,updated,max_attempts) "
        "VALUES(?,?, 'queued', ?, NULL, 0, 0, ?, ?, ?)",
        (job_id, worker, json.dumps(payload, sort_keys=True), now, now, max_attempts))
    connection.commit()
    return "queued" if cursor.rowcount else "duplicate"


def enqueue_archive_dedup_job(connection, job_id, payload, now=None, max_attempts=3):
    """Producer contract for feature-gated archive jobs."""
    if not archive_dedup_enabled():
        raise PermissionError("archive-dedup-disabled")
    return enqueue_worker_job(connection, job_id, "archive_dedup", payload, now, max_attempts)


def _valid_owner(owner):
    return isinstance(owner, str) and 0 < len(owner) <= 128


def acquire_worker_lease(connection, worker, job_id, owner, now=None, ttl=60):
    """Acquire a lease and increment its fencing generation; preserve bool API."""
    return claim_worker_job(connection, worker, job_id, owner, now, ttl) is not None


def claim_worker_job(connection, worker, job_id, owner, now=None, ttl=60):
    """Return a new monotonically increasing fence, or ``None`` for unavailable work."""
    if not _valid_owner(owner):
        raise ValueError("invalid-lease-owner")
    if not isinstance(ttl, int) or ttl <= 0 or ttl > 3600:
        raise ValueError("invalid-lease-ttl")
    now = int(time.time() if now is None else now)
    prepare_worker_jobs(connection)
    nested = connection.in_transaction
    if nested:
        connection.execute("SAVEPOINT worker_claim")
    else:
        connection.execute("BEGIN IMMEDIATE")
    try:
        row = connection.execute(
            "SELECT state,owner,lease_expires,attempts,max_attempts,lease_fence,retry_at "
            "FROM worker_jobs WHERE id=? AND worker=?", (job_id, worker)
        ).fetchone()
        if (not row or row["state"] not in ("queued", "running") or
                row["retry_at"] > now or row["attempts"] >= row["max_attempts"] or
                (row["state"] == "running" and row["lease_expires"] > now)):
            raise LookupError
        fence = row["lease_fence"] + 1
        cursor = connection.execute(
            "UPDATE worker_jobs SET state='running',owner=?,lease_expires=?,"
            "lease_fence=?,attempts=attempts+1,updated=? "
            "WHERE id=? AND worker=? AND lease_fence=?",
            (owner, now + ttl, fence, now, job_id, worker, row["lease_fence"]),
        )
        if cursor.rowcount != 1:
            raise LookupError
        if nested:
            connection.execute("RELEASE worker_claim")
        else:
            connection.commit()
        return fence
    except LookupError:
        if nested:
            connection.execute("ROLLBACK TO worker_claim")
            connection.execute("RELEASE worker_claim")
        else:
            connection.rollback()
        return None
    except Exception:
        if nested:
            connection.execute("ROLLBACK TO worker_claim")
            connection.execute("RELEASE worker_claim")
        else:
            connection.rollback()
        raise


def heartbeat_worker_job(connection, job_id, owner, fence, now=None, ttl=60):
    """Extend only the exact live owner/fence lease."""
    if not _valid_owner(owner) or not isinstance(fence, int) or fence < 1:
        raise ValueError("invalid-lease-fence")
    if not isinstance(ttl, int) or ttl <= 0 or ttl > 3600:
        raise ValueError("invalid-lease-ttl")
    now = int(time.time() if now is None else now)
    cursor = connection.execute(
        "UPDATE worker_jobs SET lease_expires=?,updated=? WHERE id=? AND state='running' "
        "AND owner=? AND lease_fence=? AND lease_expires>?",
        (now + ttl, now, job_id, owner, fence, now),
    )
    connection.commit()
    return cursor.rowcount == 1


def complete_worker_job(connection, job_id, owner, fence, now=None):
    """Mark success only when the caller still holds the unexpired fenced lease."""
    now = int(time.time() if now is None else now)
    cursor = connection.execute(
        "UPDATE worker_jobs SET state='succeeded',owner=NULL,lease_expires=0,updated=? "
        "WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",
        (now, job_id, owner, fence, now),
    )
    connection.commit()
    return cursor.rowcount == 1


def fail_worker_job(connection, job_id, owner, fence, error, now=None, base_delay=30,
                    max_delay=3600):
    """Owner-guarded bounded exponential retry; returns ``queued`` or ``failed``."""
    if not isinstance(error, str):
        raise ValueError("invalid-job-error")
    now = int(time.time() if now is None else now)
    error = redact_notification_error(error)
    row = connection.execute(
        "SELECT attempts,max_attempts FROM worker_jobs WHERE id=? AND state='running' "
        "AND owner=? AND lease_fence=? AND lease_expires>?", (job_id, owner, fence, now)
    ).fetchone()
    if not row:
        return None
    exhausted = row["attempts"] >= row["max_attempts"]
    delay = min(max_delay, base_delay * (2 ** max(0, row["attempts"] - 1)))
    state = "failed" if exhausted else "queued"
    cursor = connection.execute(
        "UPDATE worker_jobs SET state=?,owner=NULL,lease_expires=0,retry_at=?,"
        "last_error=?,updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",
        (state, 0 if exhausted else now + delay, error, now, job_id, owner, fence, now),
    )
    connection.commit()
    return state if cursor.rowcount == 1 else None


def recover_worker_jobs(connection, now=None):
    """Recover expired jobs, terminally failing jobs which exhausted their attempts."""
    now = int(time.time() if now is None else now)
    prepare_worker_jobs(connection)
    terminal = json.dumps({"version": 1, "state": "failed",
                           "error": "archive-operation-failed"},
                          sort_keys=True, separators=(",", ":"))
    cursor = connection.execute(
        "UPDATE worker_jobs SET state=CASE WHEN attempts>=max_attempts THEN 'failed' ELSE 'queued' END,"
        "owner=NULL,lease_expires=0,retry_at=CASE WHEN attempts>=max_attempts THEN 0 ELSE retry_at END,"
        "result=CASE WHEN worker='archive_dedup' AND attempts>=max_attempts THEN ? ELSE result END,"
        "updated=? WHERE state='running' AND lease_expires<=?", (terminal, now, now)
    )
    connection.commit()
    return cursor.rowcount


def redact_notification_error(error):
    """Expose a stable diagnostic without URLs, tokens, credentials, or response text."""
    return "notification-delivery-failed"


def _notification_secret(config, name):
    reference = config.get(name + "_env")
    if not isinstance(reference, str) or not re.fullmatch(r"[A-Z_][A-Z0-9_]{0,127}", reference):
        raise ValueError("invalid-provider-config")
    value = os.environ.get(reference)
    if not value:
        raise ValueError("provider-secret-unavailable")
    return value
def _validate_notification_config(config):
    if not isinstance(config, dict) or set(config) != {"v", "enabled", "provider"} or config["v"] != 1:
        raise ValueError("invalid-provider-config")
    if not isinstance(config["enabled"], bool):
        raise ValueError("invalid-provider-config")
    provider = config["provider"]
    if not isinstance(provider, dict) or set(provider) != {"kind", "destination_env"}:
        raise ValueError("invalid-provider-config")
    if provider["kind"] == "web_push":
        raise ValueError("web-push-unavailable")
    if provider["kind"] != "webhook" or not isinstance(provider["destination_env"], str) or not re.fullmatch(
            r"[A-Z_][A-Z0-9_]{0,127}", provider["destination_env"]):
        raise ValueError("invalid-provider-config")
    return config["enabled"]
def notification_capabilities():
    return {"webhook": True, "web_push": False}




def _notification_event_message(kind, payload):
    if (not isinstance(kind, str) or not kind or len(kind) > 128 or not isinstance(payload, dict) or
            payload.get("version") != 1 or set(payload) != {"version", "payload"} or
            not isinstance(payload["payload"], dict)):
        raise ValueError("invalid-notification-event")
    body = payload["payload"]
    text = body.get("text")
    if isinstance(text, str) and len(text) <= 4096:
        return {"text": text}
    text = kind + ": " + json.dumps(body, sort_keys=True, separators=(",", ":"))
    if len(text) > 4096:
        raise ValueError("invalid-notification-event")
    return {"text": text}



def prepare_notification_events(connection):
    """Validate the controller-migrated canonical notification queue without DDL."""
    event_columns = {row[1] for row in connection.execute("PRAGMA table_info(notification_events)")}
    config_columns = {row[1] for row in connection.execute("PRAGMA table_info(notification_config)")}
    required_events = {
        "id", "owner_id", "kind", "payload", "delivery_key", "state", "created", "updated",
        "owner", "lease_expires", "lease_fence", "attempts", "max_attempts", "retry_at",
        "last_error",
    }
    required_config = {"user_id", "enabled", "destination_env", "updated"}
    if not required_events.issubset(event_columns) or not required_config.issubset(config_columns):
        raise RuntimeError("notification-schema-migration-required")
    definition = connection.execute(
        "SELECT sql FROM sqlite_master WHERE type='table' AND name='notification_events'"
    ).fetchone()
    if not definition or "'running'" not in (definition[0] or ""):
        raise RuntimeError("notification-schema-migration-required")


def recover_notification_events(connection, now=None):
    now = int(time.time() if now is None else now)
    prepare_notification_events(connection)
    cursor = connection.execute(
        "UPDATE notification_events SET state=CASE WHEN attempts>=max_attempts THEN 'failed' ELSE 'queued' END,"
        "owner=NULL,lease_expires=0,retry_at=0,last_error=CASE WHEN attempts>=max_attempts "
        "THEN 'notification-delivery-failed' ELSE last_error END,updated=? "
        "WHERE state='running' AND lease_expires<=?", (now, now))
    connection.commit()
    return cursor.rowcount


def run_notification_event_worker_once(connection, owner, transport=None, now=None, ttl=60):
    """Consume exactly one server-produced notification event using a fenced lease."""
    if not _valid_owner(owner) or not isinstance(ttl, int) or not 0 < ttl <= 3600:
        raise ValueError("invalid-worker-lease")
    now = int(time.time() if now is None else now)
    recover_notification_events(connection, now)
    connection.execute("BEGIN IMMEDIATE")
    try:
        row = connection.execute(
            "SELECT e.*,c.destination_env AS destination_ref FROM notification_events e "
            "JOIN notification_config c ON c.user_id=e.owner_id "
            "WHERE e.state='queued' AND e.retry_at<=? AND e.attempts<e.max_attempts AND c.enabled=1 "
            "ORDER BY e.created,e.delivery_key LIMIT 1", (now,)).fetchone()
        if not row:
            connection.commit()
            return None
        fence = row["lease_fence"] + 1
        claimed = connection.execute(
            "UPDATE notification_events SET state='running',owner=?,lease_expires=?,lease_fence=?,"
            "attempts=attempts+1,updated=? WHERE id=? AND state='queued' AND lease_fence=?",
            (owner, now + ttl, fence, now, row["id"], row["lease_fence"])).rowcount
        if claimed != 1:
            connection.rollback()
            return None
        connection.commit()
    except Exception:
        connection.rollback()
        raise
    try:

        config = {"v": 1, "enabled": True, "provider": {
            "kind": "webhook", "destination_env": row["destination_ref"]}}
        _validate_notification_config(config)
        message = _notification_event_message(row["kind"], json.loads(row["payload"]))
        (transport or dispatch_notification)(config, message)
    except Exception as error:
        current_now = int(time.time())
        current = connection.execute(
            "SELECT attempts,max_attempts FROM notification_events WHERE id=? AND state='running' AND owner=? "
            "AND lease_fence=? AND lease_expires>?", (row["id"], owner, fence, current_now)).fetchone()
        if not current:
            return "lost"
        exhausted = current["attempts"] >= current["max_attempts"]
        state = "failed" if exhausted else "queued"
        delay = 0 if exhausted else min(3600, 30 * 2 ** (current["attempts"] - 1))
        cursor = connection.execute(
            "UPDATE notification_events SET state=?,owner=NULL,lease_expires=0,retry_at=?,last_error=?,updated=? "
            "WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",
            (state, 0 if exhausted else current_now + delay, redact_notification_error(str(error)), current_now,
             row["id"], owner, fence, current_now))
        connection.commit()
        return state if cursor.rowcount else "lost"
    current_now = int(time.time())
    cursor = connection.execute(
        "UPDATE notification_events SET state='sent',owner=NULL,lease_expires=0,updated=? "
        "WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",
        (current_now, row["id"], owner, fence, current_now))
    connection.commit()
    return "sent" if cursor.rowcount else "lost"




def _notification_request(url, payload, timeout):
    request = urllib.request.Request(url, json.dumps(payload, separators=(",", ":")).encode(),
                                     {"Content-Type": "application/json"}, method="POST")
    with urllib.request.urlopen(request, timeout=timeout) as response:
        if response.status < 200 or response.status >= 300:
            raise RuntimeError("notification-provider-error")


def dispatch_notification(config, message, timeout=10):
    """Deliver the versioned server notification DTO through its named webhook secret."""
    if not _validate_notification_config(config):
        return "disabled"
    if not isinstance(message, dict) or not isinstance(message.get("text"), str) or len(message["text"]) > 4096:
        raise ValueError("invalid-notification-message")
    if not isinstance(timeout, (int, float)) or not 0 < timeout <= 30:
        raise ValueError("invalid-notification-timeout")
    destination = os.environ.get(config["provider"]["destination_env"])
    if not isinstance(destination, str) or not destination.startswith("https://"):
        raise ValueError("provider-secret-unavailable")
    try:
        _notification_request(destination, {"text": message["text"]}, timeout)
    except (OSError, urllib.error.URLError, RuntimeError):
        raise RuntimeError(redact_notification_error("provider")) from None
    return "sent"


ARCHIVE_CHUNK_BYTES = 1024 * 1024
ARCHIVE_MAX_MEMBERS = 10000
ARCHIVE_MAX_BYTES = 1024 * 1024 * 1024
FIDEDUPERANGE = 0xC0189436
FILE_DEDUPE_RANGE_SAME = 0


def _require_fence(fence):
    if fence is None or fence is False or (callable(fence) and not fence()):
        raise PermissionError("fenced-job-required")


def _safe_archive_name(name):
    if not isinstance(name, str) or not name or "\x00" in name:
        raise ValueError("unsafe-archive-path")
    name = name.replace("\\", "/")
    if (name.startswith("/") or re.match(r"^[A-Za-z]:", name) or
            any(part in ("", ".", "..") for part in name.split("/"))):
        raise ValueError("unsafe-archive-path")
    return name


def _archive_format(path):
    value = str(path).lower()
    if value.endswith(".zip"):
        return "zip"
    if value.endswith((".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz")):
        return "tar"
    raise ValueError("unsupported-archive-format")
def _open_archive_directory(path):
    """Open an existing directory without resolving any symlink component."""
    path = Path(path)
    if not path.is_absolute():
        path = Path.cwd() / path
    flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open("/", flags)
    try:
        for component in path.parts[1:]:
            child = os.open(component, flags, dir_fd=fd)
            os.close(fd)
            fd = child
        return fd
    except Exception:
        os.close(fd)
        raise


def _open_archive_path(path, flags=os.O_RDONLY):
    """Open a file through descriptor-bound, non-symlink parent components."""
    path = Path(path)
    if not path.name or path.name in (".", ".."):
        raise ValueError("unsafe-archive-path")
    parent_fd = _open_archive_directory(path.parent)
    try:
        return os.open(path.name, flags | getattr(os, "O_NOFOLLOW", 0), dir_fd=parent_fd)
    finally:
        os.close(parent_fd)
def _open_archive_relative(root_fd, value, directory=False, flags=None):
    """Open a root-relative descriptor without consulting the retained root pathname."""
    if not isinstance(root_fd, int):
        raise ValueError("invalid-archive-root-descriptor")
    if not isinstance(value, str) or not value or Path(value).is_absolute():
        raise ValueError("invalid-archive-descriptor")
    parts = Path(value).parts
    if any(part in ("", ".", "..") for part in parts):
        raise ValueError("archive-descriptor-outside-root")
    directory_flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0)
    parent_fd = os.dup(root_fd)
    try:
        for component in parts[:-1]:
            child_fd = os.open(component, directory_flags, dir_fd=parent_fd)
            os.close(parent_fd)
            parent_fd = child_fd
        open_flags = directory_flags if directory else (os.O_RDONLY if flags is None else flags) | getattr(os, "O_NOFOLLOW", 0)
        descriptor_fd = os.open(parts[-1], open_flags, dir_fd=parent_fd)
        return descriptor_fd, parent_fd, parts[-1]
    except Exception:
        os.close(parent_fd)
        raise


def _open_archive_relative_parent(root_fd, value):
    """Retain the destination parent and leaf identity for descriptor-bound publication."""
    if not isinstance(value, str) or not value or Path(value).is_absolute():
        raise ValueError("invalid-archive-descriptor")
    parts = Path(value).parts
    if any(part in ("", ".", "..") for part in parts):
        raise ValueError("archive-descriptor-outside-root")
    flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0)
    parent_fd = os.dup(root_fd)
    try:
        for component in parts[:-1]:
            child_fd = os.open(component, flags, dir_fd=parent_fd)
            os.close(parent_fd)
            parent_fd = child_fd
        return parent_fd, parts[-1]
    except Exception:
        os.close(parent_fd)
        raise


def _rename_noreplace(source_name, destination_name, directory_fd):
    """Atomically publish a sibling without replacing an existing entry."""
    libc = ctypes.CDLL(None, use_errno=True)
    syscall = 276 if os.uname().machine in ("aarch64", "arm64") else 316
    result = libc.syscall(syscall, directory_fd, os.fsencode(source_name),
                          directory_fd, os.fsencode(destination_name), 1)
    if result:
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error), destination_name)


def _walk_archive_fds(root):
    """Yield regular file descriptors beneath one retained, non-symlink root."""
    directory_flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0)
    root_fd = os.dup(root) if isinstance(root, int) else _open_archive_directory(root)
    try:
        if not stat.S_ISDIR(os.fstat(root_fd).st_mode):
            raise ValueError("archive-source-directory-required")

        def visit(directory_fd, prefix=""):
            for name in sorted(os.listdir(directory_fd)):
                info = os.stat(name, dir_fd=directory_fd, follow_symlinks=False)
                relative = prefix + name
                if stat.S_ISDIR(info.st_mode):
                    child_fd = os.open(name, directory_flags, dir_fd=directory_fd)
                    try:
                        yield from visit(child_fd, relative + "/")
                    finally:
                        os.close(child_fd)
                elif stat.S_ISREG(info.st_mode):
                    file_fd = os.open(name, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0),
                                      dir_fd=directory_fd)
                    try:
                        yield os.dup(file_fd), _fd_fingerprint(file_fd), relative
                    finally:
                        os.close(file_fd)
                else:
                    raise ValueError("archive-source-contains-unsafe-file")

        yield from visit(root_fd)
    finally:
        os.close(root_fd)




def _walk_archive_files(root):
    root = Path(root).resolve()
    if not root.is_dir():
        raise ValueError("archive-source-directory-required")
    for base, directories, files in os.walk(root, followlinks=False):
        directories[:] = sorted(d for d in directories if not (Path(base) / d).is_symlink())
        for name in sorted(files):
            path = Path(base) / name
            if path.is_symlink() or not path.is_file():
                raise ValueError("archive-source-contains-unsafe-file")
            yield path, path.relative_to(root).as_posix()


def create_archive(source, archive, fence, max_bytes=ARCHIVE_MAX_BYTES, _source_fd=None,
                   _parent_fd=None, _archive_name=None):
    _require_fence(fence)
    if not isinstance(max_bytes, int) or not 0 < max_bytes <= ARCHIVE_MAX_BYTES:
        raise ValueError("invalid-archive-limit")
    archive = Path(archive)
    kind = _archive_format(_archive_name or archive)
    parent_fd = os.dup(_parent_fd) if _parent_fd is not None else _open_archive_directory(archive.parent)
    archive_name = _archive_name or archive.name
    try:
        os.stat(archive_name, dir_fd=parent_fd, follow_symlinks=False)
    except FileNotFoundError:
        pass
    else:
        os.close(parent_fd)
        raise FileExistsError("archive-already-exists")
    temporary_name = "." + archive_name + "." + uuid.uuid4().hex + ".new"
    temporary = Path("/proc/self/fd") / str(parent_fd) / temporary_name
    total = 0
    try:
        if kind == "zip":
            with zipfile.ZipFile(temporary, "x", compression=zipfile.ZIP_DEFLATED, allowZip64=False) as output:
                for fd, fingerprint, name in _walk_archive_fds(_source_fd if _source_fd is not None else source):
                    _require_fence(fence)
                    try:
                        total += fingerprint[2]
                        if total > max_bytes:
                            raise ValueError("archive-size-limit")
                        with os.fdopen(os.dup(fd), "rb") as reader, output.open(name, "w") as writer:
                            shutil.copyfileobj(reader, writer, ARCHIVE_CHUNK_BYTES)
                        if _fd_fingerprint(fd) != fingerprint:
                            raise RuntimeError("archive-source-mutated")
                    finally:
                        os.close(fd)
        else:
            with tarfile.open(temporary, "x") as output:
                for fd, fingerprint, name in _walk_archive_fds(_source_fd if _source_fd is not None else source):
                    _require_fence(fence)
                    try:
                        total += fingerprint[2]
                        if total > max_bytes:
                            raise ValueError("archive-size-limit")
                        info = tarfile.TarInfo(name)
                        info.size, info.mode, info.mtime = fingerprint[2], 0o600, 0
                        with os.fdopen(os.dup(fd), "rb") as reader:
                            output.addfile(info, reader)
                        if _fd_fingerprint(fd) != fingerprint:
                            raise RuntimeError("archive-source-mutated")
                    finally:
                        os.close(fd)
        with open(temporary, "rb") as output:
            os.fsync(output.fileno())
        _require_fence(fence)
        os.link(temporary_name, archive_name, src_dir_fd=parent_fd, dst_dir_fd=parent_fd,
                follow_symlinks=False)
        os.fsync(parent_fd)
        try:
            _require_fence(fence)
        except Exception:
            temporary_info = os.stat(temporary)
            try:
                if os.stat(archive_name, dir_fd=parent_fd, follow_symlinks=False)[:2] == temporary_info[:2]:
                    os.unlink(archive_name, dir_fd=parent_fd)
                    os.fsync(parent_fd)
            except FileNotFoundError:
                pass
            raise
    finally:
        temporary.unlink(missing_ok=True)
        os.close(parent_fd)
    return {"path": str(archive), "bytes": total}


def _open_regular(path, flags=os.O_RDONLY):
    """Open one immutable, non-symlink regular-file descriptor."""
    flags |= getattr(os, "O_NOFOLLOW", 0)
    fd = _open_archive_path(path, flags)
    try:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode):
            raise ValueError("regular-file-required")
        return fd, (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns)
    except Exception:
        os.close(fd)
        raise


def _fd_fingerprint(fd):
    info = os.fstat(fd)
    if not stat.S_ISREG(info.st_mode):
        raise ValueError("regular-file-required")
    return (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns)


def _fd_hash(fd, offset=0, length=None):
    digest = hashlib.sha256()
    os.lseek(fd, offset, os.SEEK_SET)
    while length is None or length:
        chunk = os.read(fd, ARCHIVE_CHUNK_BYTES if length is None else min(ARCHIVE_CHUNK_BYTES, length))
        if not chunk:
            break
        digest.update(chunk)
        if length is not None:
            length -= len(chunk)
    return digest.hexdigest()


HEIF_WORKER_SUFFIXES = (".heic", ".heif")


def _decode_heif_source(source_fd, source_path):
    """Turn a HEIF still into a JPEG file descriptor ffmpeg can read.

    ffmpeg 6.1 ships no HEIF container demuxer, so an iPhone photo has to pass
    through libheif first. Returns (fd, workspace) where both are None when the
    source is not HEIF and the original descriptor should be used as is.
    """
    if not source_path.lower().endswith(HEIF_WORKER_SUFFIXES):
        return None, None
    workspace = tempfile.mkdtemp(prefix="heif-")
    try:
        produced = os.path.join(workspace, "frame.jpg")
        for tool in ("heif-dec", "heif-convert"):
            try:
                result = subprocess.run(
                    [tool, "-q", "88", "/proc/self/fd/" + str(source_fd), produced],
                    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                    stderr=subprocess.PIPE, timeout=60, pass_fds=(source_fd,))
            except FileNotFoundError:
                continue
            except subprocess.TimeoutExpired:
                break
            finally:
                os.lseek(source_fd, 0, os.SEEK_SET)
            if result.returncode != 0:
                continue
            # A multi-image file makes heif-dec append an index, so the real output
            # name is discovered rather than assumed.
            candidate = produced if os.path.isfile(produced) else None
            if candidate is None:
                siblings = sorted(os.path.join(workspace, name)
                                  for name in os.listdir(workspace))
                candidate = next((name for name in siblings
                                  if os.path.isfile(name) and os.path.getsize(name)), None)
            if candidate and os.path.getsize(candidate):
                return os.open(candidate, os.O_RDONLY), workspace
        shutil.rmtree(workspace, ignore_errors=True)
        raise ValueError("heif-decode-failed")
    except Exception:
        shutil.rmtree(workspace, ignore_errors=True)
        raise


def _archive_members_fd(fd, archive_name, max_members, max_bytes):
    result, total, names = [], 0, set()
    kind = _archive_format(archive_name)
    with os.fdopen(os.dup(fd), "rb") as stream:
        if kind == "zip":
            with zipfile.ZipFile(stream) as input_file:
                entries = [(m.filename, m.file_size, m.is_dir(), m.external_attr >> 16, m.filename)
                           for m in input_file.infolist()]
        else:
            with tarfile.open(fileobj=stream, mode="r:*") as input_file:
                entries = [(m.name, m.size, m.isdir(), m.mode, m.name, m) for m in input_file.getmembers()]
    for entry in entries:
        name, size, is_directory, mode, original = entry[:5]
        if is_directory:
            continue
        name = _safe_archive_name(name)
        if (kind == "tar" and not entry[5].isreg()) or (kind == "zip" and stat.S_IFMT(mode) not in (0, stat.S_IFREG)):
            raise ValueError("unsafe-archive-member")
        if name in names:
            raise ValueError("archive-member-collision")
        names.add(name); total += size
        if len(names) > max_members:
            raise ValueError("archive-member-limit")
        if size < 0 or total > max_bytes:
            raise ValueError("archive-size-limit")
        result.append((name, original))
    return kind, result, total


def extract_archive(archive, destination, fence, quota=None, max_members=ARCHIVE_MAX_MEMBERS,
                    max_bytes=ARCHIVE_MAX_BYTES, _archive_fd=None, _parent_fd=None,
                    _destination_name=None):
    _require_fence(fence)
    if not isinstance(max_members, int) or not 0 < max_members <= ARCHIVE_MAX_MEMBERS:
        raise ValueError("invalid-archive-member-limit")
    if not isinstance(max_bytes, int) or not 0 < max_bytes <= ARCHIVE_MAX_BYTES:
        raise ValueError("invalid-archive-limit")
    if quota is not None:
        raise ValueError("caller-quota-forbidden")
    destination = Path(destination)
    destination_name = _destination_name or destination.name
    parent_fd = os.dup(_parent_fd) if _parent_fd is not None else _open_archive_directory(destination.parent)
    try:
        os.stat(destination_name, dir_fd=parent_fd, follow_symlinks=False)
    except FileNotFoundError:
        pass
    else:
        os.close(parent_fd)
        raise FileExistsError("archive-destination-exists")
    fd = os.dup(_archive_fd) if _archive_fd is not None else _open_regular(archive)[0]
    fingerprint = _fd_fingerprint(fd)
    try:
        kind, members, declared_total = _archive_members_fd(fd, archive, max_members, max_bytes)
        stage_name = "." + destination_name + ".extract-" + uuid.uuid4().hex
        os.mkdir(stage_name, dir_fd=parent_fd)
        stage = Path("/proc/self/fd") / str(parent_fd) / stage_name
        copied = 0
        try:
            with os.fdopen(os.dup(fd), "rb") as stream:
                opener = zipfile.ZipFile(stream) if kind == "zip" else tarfile.open(fileobj=stream, mode="r:*")
                with opener as input_file:
                    for name, original in members:
                        _require_fence(fence)
                        target = stage / name
                        target.parent.mkdir(parents=True, exist_ok=True)
                        reader = input_file.open(original) if kind == "zip" else input_file.extractfile(original)
                        if reader is None:
                            raise ValueError("unsafe-archive-member")
                        with reader, open(target, "xb") as writer:
                            while True:
                                chunk = reader.read(ARCHIVE_CHUNK_BYTES)
                                if not chunk:
                                    break
                                copied += len(chunk)
                                if copied > max_bytes:
                                    raise ValueError("archive-size-limit")
                                writer.write(chunk)
            if copied != declared_total or _fd_fingerprint(fd) != fingerprint:
                raise RuntimeError("archive-source-mutated")
            _require_fence(fence)
            published = os.stat(stage, follow_symlinks=False)
            _rename_noreplace(stage_name, destination_name, parent_fd); os.fsync(parent_fd)
            try:
                _require_fence(fence)
            except Exception:
                try:
                    if os.stat(destination_name, dir_fd=parent_fd, follow_symlinks=False)[:2] == published[:2]:
                        shutil.rmtree(Path("/proc/self/fd") / str(parent_fd) / destination_name)
                        os.fsync(parent_fd)
                except FileNotFoundError:
                    pass
                raise
            return {"path": str(destination), "bytes": copied, "members": len(members)}
        finally:
            if stage.exists():
                shutil.rmtree(stage)
    finally:
        os.close(fd)
        os.close(parent_fd)

def _descriptor_tree_artifact(root_fd, relative):
    if relative:
        target_fd, parent_fd, _ = _open_archive_relative(root_fd, relative, directory=True)
        os.close(parent_fd)
    else:
        target_fd = os.dup(root_fd)
    digest = hashlib.sha256()
    total = 0
    try:
        for fd, fingerprint, name in _walk_archive_fds(target_fd):
            try:
                digest.update(name.encode("utf-8") + b"\0" + bytes.fromhex(_fd_hash(fd)))
                total += fingerprint[2]
            finally:
                os.close(fd)
    finally:
        os.close(target_fd)
    return {"path": relative, "bytes": total, "sha256": digest.hexdigest()}


def _descriptor_file_artifact_at(parent_fd, name, relative):
    fd = os.open(name, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0), dir_fd=parent_fd)
    try:
        fingerprint = _fd_fingerprint(fd)
        return {"path": relative, "bytes": fingerprint[2], "sha256": _fd_hash(fd)}
    finally:
        os.close(fd)


def _descriptor_tree_artifact_at(parent_fd, name, relative):
    flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(name, flags, dir_fd=parent_fd)
    try:
        artifact = _descriptor_tree_artifact(fd, "")
        artifact["path"] = relative
        return artifact
    finally:
        os.close(fd)

def _fingerprint(path):
    fd, fingerprint = _open_regular(path)
    os.close(fd)
    return fingerprint


def _range_hash(path, offset=0, length=None):
    fd, _ = _open_regular(path)
    try:
        return _fd_hash(fd, offset, length)
    finally:
        os.close(fd)


def find_duplicates(root, owner_for_path=None, scope_for_path=None):
    groups, seen = {}, set()
    for path, relative in _walk_archive_files(root):
        fd, before = _open_regular(path)
        try:
            identity = before[:2]
            if identity in seen:
                continue
            seen.add(identity)
            owner = owner_for_path(path) if owner_for_path else None
            scope = scope_for_path(path) if scope_for_path else None
            digest = _fd_hash(fd)
            if _fd_fingerprint(fd) == before:
                groups.setdefault((owner, scope, before[2], digest), []).append(
                    {"path": str(path), "relative": relative, "fingerprint": before})
        finally:
            os.close(fd)
    return [group for group in groups.values() if len(group) > 1]


def probe_dedup(path):
    directory = Path(path) if Path(path).is_dir() else Path(path).parent
    try:
        with tempfile.TemporaryDirectory(prefix=".shnas-dedup-probe-", dir=directory) as temporary:
            first, second = Path(temporary) / "a", Path(temporary) / "b"
            first.write_bytes(b"x" * 4096); second.write_bytes(b"x" * 4096)
            source_fd, _ = _open_regular(first)
            target_fd, _ = _open_regular(second, os.O_RDWR)
            try:
                payload = bytearray(struct.pack("QQHHI", 0, 4096, 1, 0, source_fd) + struct.pack("qQQiI", 0, 0, 4096, 0, 0))
                fcntl.ioctl(target_fd, FIDEDUPERANGE, payload, True)
                status = struct.unpack_from("i", payload, 48)[0]
                return {"supported": status == FILE_DEDUPE_RANGE_SAME, "reason": "ok" if status == FILE_DEDUPE_RANGE_SAME else "dedup-not-supported"}
            finally:
                os.close(source_fd); os.close(target_fd)
    except OSError as error:
        return {"supported": False, "reason": "unsupported-filesystem", "errno": error.errno}


def deduplicate_range(source, target, offset, length, approved=False, fence=None,
                      _source_fd=None, _target_fd=None):
    if not all(isinstance(value, int) for value in (offset, length)) or offset < 0 or length <= 0:
        raise ValueError("invalid-dedup-range")
    if _source_fd is None:
        source_fd, source_before = _open_regular(source)
    else:
        source_fd = os.dup(_source_fd)
        source_before = _fd_fingerprint(source_fd)
    target_fd = None
    try:
        if _target_fd is None:
            target_fd, target_before = _open_regular(target, os.O_RDWR)
        else:
            target_fd = os.dup(_target_fd)
            target_before = _fd_fingerprint(target_fd)
        if source_before[:2] == target_before[:2]:
            return {"status": "report-only", "reason": "same-inode", "bytes": 0}
        if source_before[0] != target_before[0]:
            return {"status": "report-only", "reason": "cross-filesystem", "bytes": 0}
        if offset + length > min(source_before[2], target_before[2]):
            raise ValueError("invalid-dedup-range")
        if _fd_hash(source_fd, offset, length) != _fd_hash(target_fd, offset, length):
            return {"status": "report-only", "reason": "content-differs", "bytes": 0}
        probe = probe_dedup(source)
        if not approved or not probe["supported"]:
            return {"status": "report-only", "reason": "approval-required" if not approved else probe["reason"], "bytes": 0}
        _require_fence(fence)
        if _fd_fingerprint(source_fd) != source_before or _fd_fingerprint(target_fd) != target_before:
            return {"status": "report-only", "reason": "fingerprint-changed", "bytes": 0}
        payload = bytearray(struct.pack("QQHHI", offset, length, 1, 0, source_fd) + struct.pack("qQQiI", offset, 0, length, 0, 0))
        try:
            fcntl.ioctl(target_fd, FIDEDUPERANGE, payload, True)
        except OSError as error:
            return {"status": "report-only", "reason": "ioctl-error", "errno": error.errno, "bytes": 0}
        status, bytes_deduped = struct.unpack_from("i", payload, 48)[0], struct.unpack_from("Q", payload, 40)[0]
        if status != FILE_DEDUPE_RANGE_SAME or bytes_deduped != length:
            return {"status": "report-only", "reason": "ioctl-partial", "bytes": bytes_deduped}
        if (_fd_hash(source_fd, offset, length) != _fd_hash(target_fd, offset, length) or
                _fd_fingerprint(source_fd) != source_before or _fd_fingerprint(target_fd) != target_before):
            raise RuntimeError("dedup-verification-failed")
        return {"status": "deduplicated", "reason": "ok", "bytes": bytes_deduped}
    finally:
        os.close(source_fd)
        if target_fd is not None:
            os.close(target_fd)
def archive_dedup_enabled():
    return os.environ.get("NAS_ARCHIVE_DEDUP_ENABLED") == "1"


def _archive_payload_root(payload):
    common = {"version", "operation", "submitter_id", "scope", "root"}
    allowed = {
        "create": common | {"source", "destination", "format"},
        "extract": common | {"source", "destination", "max_entries", "max_bytes"},
        "find": common,
        "deduplicate": common | {"source", "destination", "offset", "length", "approved"},
    }
    operation = payload.get("operation") if isinstance(payload, dict) else None
    if (not isinstance(payload, dict) or payload.get("version") != 1 or
            operation not in allowed or set(payload) != allowed[operation]):
        raise ValueError("invalid-archive-dedup-job")
    submitter, scope, relative_root = payload["submitter_id"], payload["scope"], payload["root"]
    if not isinstance(submitter, str) or not re.fullmatch(r"[A-Za-z0-9-]{1,128}", submitter):
        raise ValueError("invalid-archive-dedup-job")
    expected_root = "shared" if scope == "shared" else "homes/" + submitter if scope == "home" else None
    if relative_root != expected_root:
        raise ValueError("archive-root-principal-mismatch")
    nas_root = _open_archive_directory(os.environ.get("NAS_ROOT", "./data"))
    try:
        root_fd, parent_fd, _ = _open_archive_relative(nas_root, relative_root, directory=True)
        os.close(parent_fd)
        return root_fd
    finally:
        os.close(nas_root)


def dispatch_archive_dedup_job(payload, fence, _root_fd=None):
    """Execute an exact v1 archive descriptor while retaining its root and publication parent."""
    if not archive_dedup_enabled():
        raise PermissionError("archive-dedup-disabled")
    root_fd = _archive_payload_root(payload) if _root_fd is None else os.dup(_root_fd)
    operation = payload["operation"]
    try:
        if operation == "create":
            if payload["format"] not in ("zip", "tar"):
                raise ValueError("invalid-archive-format")
            suffix = ".zip" if payload["format"] == "zip" else ".tar"
            if not payload["destination"].lower().endswith(suffix):
                raise ValueError("archive-format-mismatch")
            source_fd, source_parent_fd, _ = _open_archive_relative(root_fd, payload["source"], directory=True)
            os.close(source_parent_fd)
            destination_parent_fd, destination_name = _open_archive_relative_parent(
                root_fd, payload["destination"])
            try:
                create_archive(payload["source"], payload["destination"], fence,
                               _source_fd=source_fd, _parent_fd=destination_parent_fd,
                               _archive_name=destination_name)
                artifact = _descriptor_file_artifact_at(
                    destination_parent_fd, destination_name, payload["destination"])
            finally:
                os.close(source_fd)
                os.close(destination_parent_fd)
        elif operation == "extract":
            archive_fd, archive_parent_fd, _ = _open_archive_relative(root_fd, payload["source"])
            os.close(archive_parent_fd)
            destination_parent_fd, destination_name = _open_archive_relative_parent(
                root_fd, payload["destination"])
            try:
                extract_archive(payload["source"], payload["destination"], fence,
                                max_members=payload["max_entries"], max_bytes=payload["max_bytes"],
                                _archive_fd=archive_fd, _parent_fd=destination_parent_fd,
                                _destination_name=destination_name)
                artifact = _descriptor_tree_artifact_at(
                    destination_parent_fd, destination_name, payload["destination"])
            finally:
                os.close(archive_fd)
                os.close(destination_parent_fd)
        elif operation == "find":
            _require_fence(fence)
            artifact = _descriptor_tree_artifact(root_fd, "")
        else:
            source_fd, source_parent_fd, _ = _open_archive_relative(root_fd, payload["source"])
            target_fd, target_parent_fd, _ = _open_archive_relative(
                root_fd, payload["destination"], flags=os.O_RDWR)
            os.close(source_parent_fd)
            try:
                deduplicate_range(payload["source"], payload["destination"], payload["offset"],
                                  payload["length"], payload["approved"], fence,
                                  _source_fd=source_fd, _target_fd=target_fd)
                artifact = _descriptor_file_artifact_at(
                    target_parent_fd, Path(payload["destination"]).name, payload["destination"])
            finally:
                os.close(source_fd)
                os.close(target_fd)
                os.close(target_parent_fd)
        _require_fence(fence)
        return {"version": 1, "state": "succeeded", "artifact": artifact}
    finally:
        os.close(root_fd)
def _archive_fail_worker_job(connection, job_id, owner, fence, error, now=None,
                             base_delay=30, max_delay=3600):
    """Retry or persist the terminal archive DTO in the same fenced CAS."""
    now = int(time.time() if now is None else now)
    row = connection.execute(
        "SELECT attempts,max_attempts FROM worker_jobs WHERE id=? AND worker='archive_dedup' "
        "AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",
        (job_id, owner, fence, now)).fetchone()
    if not row:
        return None
    exhausted = row["attempts"] >= row["max_attempts"]
    state = "failed" if exhausted else "queued"
    delay = min(max_delay, base_delay * (2 ** max(0, row["attempts"] - 1)))
    terminal = None
    if exhausted:
        terminal = json.dumps(
            {"version": 1, "state": "failed",
             "error": "quota-exceeded" if isinstance(error, OverflowError)
             else "archive-operation-failed"},
            sort_keys=True, separators=(",", ":"))
    cursor = connection.execute(
        "UPDATE worker_jobs SET state=?,result=?,owner=NULL,lease_expires=0,retry_at=?,"
        "last_error=?,updated=? WHERE id=? AND worker='archive_dedup' AND state='running' "
        "AND owner=? AND lease_fence=? AND lease_expires>?",
        (state, terminal, 0 if exhausted else now + delay,
         "archive-operation-failed", now, job_id, owner, fence, now))
    connection.commit()
    return state if cursor.rowcount == 1 else None


def _archive_terminal_result(connection, job_id, owner, fence, result, now=None):
    required = {"version", "state"}
    valid = (isinstance(result, dict) and result.get("version") == 1 and
             result.get("state") in ("succeeded", "failed"))
    if isinstance(result, dict) and result.get("state") == "succeeded":
        artifact = result.get("artifact")
        valid = valid and set(result) == required | {"artifact"} and isinstance(artifact, dict) and \
            set(artifact) == {"path", "bytes", "sha256"} and isinstance(artifact["path"], str) and \
            isinstance(artifact["bytes"], int) and artifact["bytes"] >= 0 and \
            isinstance(artifact["sha256"], str) and bool(re.fullmatch(r"[0-9a-f]{64}", artifact["sha256"]))
    else:
        valid = valid and set(result) == required | {"error"} and result.get("error") in {
            "archive-operation-failed", "quota-exceeded"}
    if not valid:
        raise ValueError("invalid-archive-result")
    now = int(time.time() if now is None else now)
    cursor = connection.execute(
        "UPDATE worker_jobs SET state=?,result=?,owner=NULL,lease_expires=0,updated=? "
        "WHERE id=? AND worker='archive_dedup' AND state='running' AND owner=? "
        "AND lease_fence=? AND lease_expires>?",
        (result["state"], json.dumps(result, sort_keys=True, separators=(",", ":")), now,
         job_id, owner, fence, now))
    connection.commit()
    return cursor.rowcount == 1


def _archive_principal_reserve(connection, payload, root_fd, amount, job_id, now, expires):
    if payload["scope"] == "shared":
        return None
    if not isinstance(amount, int) or amount < 0:
        raise ValueError("invalid-quota-reservation")
    reservation = "archive:" + job_id + ":" + uuid.uuid4().hex
    connection.execute("BEGIN IMMEDIATE")
    try:
        connection.execute("DELETE FROM quota_reservations WHERE expires>0 AND expires<=?", (now,))
        user = connection.execute(
            "SELECT quota_bytes,state FROM users WHERE id=?", (payload["submitter_id"],)).fetchone()
        if not user or user["state"] != "active":
            raise PermissionError("archive-principal-inactive")
        used = _descriptor_tree_artifact(root_fd, "")["bytes"]
        reserved = connection.execute(
            "SELECT COALESCE(SUM(bytes),0) FROM quota_reservations WHERE user_id=?",
            (payload["submitter_id"],)).fetchone()[0]
        if used + reserved + amount > user["quota_bytes"]:
            raise OverflowError("quota-exceeded")
        connection.execute("INSERT OR REPLACE INTO user_usage VALUES(?,?,?)",
                           (payload["submitter_id"], used, now))
        connection.execute(
            "INSERT INTO quota_reservations(id,user_id,bytes,created,expires) VALUES(?,?,?,?,?)",
            (reservation, payload["submitter_id"], amount, now, expires))
        connection.commit()
        return reservation
    except Exception:
        connection.rollback()
        raise


def _release_archive_quota(connection, reservation, submitter):
    if reservation:
        connection.execute("DELETE FROM quota_reservations WHERE id=? AND user_id=?",
                           (reservation, submitter))
        connection.commit()


def _archive_extract_declared_size(root_fd, payload):
    archive_fd, parent_fd, _ = _open_archive_relative(root_fd, payload["source"])
    os.close(parent_fd)
    try:
        _, _, total = _archive_members_fd(archive_fd, payload["source"],
                                          payload["max_entries"], payload["max_bytes"])
        return total
    finally:
        os.close(archive_fd)



def _media_result(connection, job_id, owner, fence, result, now=None):
    """Persist one terminal public media DTO only for the live lease holder."""
    if (not isinstance(result, dict) or
            (result != {"state": "succeeded", "derivative_id": job_id} and
             result != {"state": "failed", "error": "media-derivative-failed"})):
        raise ValueError("invalid-media-result")
    now = int(time.time() if now is None else now)
    cursor = connection.execute(
        "UPDATE worker_jobs SET state=?,result=?,owner=NULL,lease_expires=0,updated=? "
        "WHERE id=? AND worker='media' AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",
        (result["state"], json.dumps(result, sort_keys=True, separators=(",", ":")), now,
         job_id, owner, fence, now),
    )
    connection.commit()
    return cursor.rowcount == 1


def _media_descriptor_path(root, value):
    if not isinstance(value, str) or not value or Path(value).is_absolute():
        raise ValueError("invalid-media-descriptor")
    path = (root / value).resolve()
    if not path.is_relative_to(root):
        raise ValueError("media-descriptor-outside-root")
    return path


def dispatch_media_derivative_job(payload, fence):
    """Generate a bounded JPEG through retained source and artifact-root descriptors."""
    required = {"v", "submitter_id", "scope", "source", "derivative_id", "artifact", "preset",
                "source_bytes", "source_sha256"}
    if not isinstance(payload, dict) or set(payload) != required or payload.get("v") != 1:
        raise ValueError("invalid-media-job")
    submitter, scope, derivative_id = payload["submitter_id"], payload["scope"], payload["derivative_id"]
    team = isinstance(scope, str) and re.fullmatch(r"team:[0-9a-f-]{36}", scope)
    if (not isinstance(submitter, str) or not re.fullmatch(r"[A-Za-z0-9-]{1,128}", submitter) or
            (scope not in ("home", "shared") and not team) or not isinstance(derivative_id, str) or
            not re.fullmatch(r"[A-Za-z0-9_-]{20,128}", derivative_id) or
            payload.get("preset") not in ("thumbnail", "preview")):
        raise ValueError("invalid-media-job")
    source_bytes, source_sha256 = payload["source_bytes"], payload["source_sha256"]
    if (not isinstance(source_bytes, int) or isinstance(source_bytes, bool) or source_bytes < 0 or
            not isinstance(source_sha256, str) or not re.fullmatch(r"[0-9a-f]{64}", source_sha256)):
        raise ValueError("invalid-media-job")
    # A team scope stores its files under teams/<folder-id>/ and keeps artifacts alongside.
    if team:
        folder = scope[5:]
        source_prefix = "teams/" + folder + "/"
        artifact_prefix = "teams/" + folder + "/derivatives/"
    elif scope == "home":
        source_prefix = "homes/" + submitter + "/"
        artifact_prefix = "homes/" + submitter + "/derivatives/"
    else:
        source_prefix = "shared/"
        artifact_prefix = "shared/derivatives/"
    expected_artifact = artifact_prefix + derivative_id + ".jpg"
    if not isinstance(payload["source"], str) or not payload["source"].startswith(source_prefix):
        raise ValueError("media-source-owner-mismatch")
    if payload["artifact"] != expected_artifact:
        raise ValueError("media-artifact-mismatch")
    _require_fence(fence)
    root_fd = _open_archive_directory(Path(os.environ.get("NAS_ROOT", "./data")))
    artifact_root_fd = None
    source_fd = source_parent_fd = artifact_parent_fd = None
    temporary_name = "." + derivative_id + "." + uuid.uuid4().hex + ".new"
    try:
        artifact_root_fd = _open_archive_directory(
            Path(os.environ.get("NAS_MEDIA_ARTIFACT_ROOT",
                                str(Path(os.environ.get("NAS_ROOT", "./data")) / ".media-artifacts"))))
        source_fd, source_parent_fd, _ = _open_archive_relative(root_fd, payload["source"])
        source_info = os.fstat(source_fd)
        if not stat.S_ISREG(source_info.st_mode) or source_info.st_size > 2 * 1024 ** 3:
            raise ValueError("invalid-media-source")
        try:
            # _fd_hash walks the shared offset, so restore it before ffmpeg reads the same fd.
            observed_digest = _fd_hash(source_fd)
        finally:
            os.lseek(source_fd, 0, os.SEEK_SET)
        if source_info.st_size != source_bytes or observed_digest != source_sha256:
            raise ValueError("media-source-identity-mismatch")
        source_fingerprint = _fd_fingerprint(source_fd)
        artifact_parent_fd, artifact_name = _open_archive_relative_parent(
            artifact_root_fd, payload["artifact"])
        try:
            existing_fd = os.open(artifact_name, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0),
                                  dir_fd=artifact_parent_fd)
        except FileNotFoundError:
            existing_fd = None
        if existing_fd is not None:
            try:
                existing = os.fstat(existing_fd)
                # A reused artifact must satisfy the same bounds as a freshly generated one.
                if (not stat.S_ISREG(existing.st_mode) or existing.st_size <= 4 or
                        existing.st_size > 25 * 1024 ** 2 or
                        os.pread(existing_fd, 3, 0) != b"\xff\xd8\xff" or
                        os.pread(existing_fd, 2, existing.st_size - 2) != b"\xff\xd9"):
                    raise ValueError("invalid-media-artifact")
            finally:
                os.close(existing_fd)
            _require_fence(fence)
            return {"state": "succeeded", "derivative_id": derivative_id}
        output_fd = os.open(temporary_name, os.O_WRONLY | os.O_CREAT | os.O_EXCL,
                            0o660, dir_fd=artifact_parent_fd)
        try:
            limit = "320" if payload["preset"] == "thumbnail" else "1280"
            tool = os.environ.get("NAS_MEDIA_TOOL", "ffmpeg")
            # ffmpeg has no HEIF container demuxer, so an iPhone photo is decoded by
            # libheif first and only then handed to the scaler.
            decode_fd, decode_workspace = _decode_heif_source(source_fd, payload["source"])
            read_fd = decode_fd if decode_fd is not None else source_fd
            try:
                command = [tool, "-nostdin", "-v", "error", "-y",
                           "-i", "/proc/self/fd/" + str(read_fd), "-map", "0:v:0",
                           "-frames:v", "1", "-vf",
                           "scale=" + limit + ":" + limit + ":force_original_aspect_ratio=decrease",
                           "-c:v", "mjpeg", "-q:v", "3", "-f", "image2",
                           "/proc/self/fd/" + str(output_fd)]
                subprocess.run(command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                               stderr=subprocess.PIPE, timeout=120, check=True,
                               pass_fds=(read_fd, output_fd))
            finally:
                if decode_fd is not None:
                    os.close(decode_fd)
                if decode_workspace is not None:
                    shutil.rmtree(decode_workspace, ignore_errors=True)
            os.fsync(output_fd)
        finally:
            os.close(output_fd)
        generated_fd = os.open(temporary_name, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0),
                               dir_fd=artifact_parent_fd)
        try:
            generated = os.fstat(generated_fd)
            if (not stat.S_ISREG(generated.st_mode) or generated.st_size <= 4 or
                    generated.st_size > 25 * 1024 ** 2 or
                    os.pread(generated_fd, 3, 0) != b"\xff\xd8\xff" or
                    os.pread(generated_fd, 2, generated.st_size - 2) != b"\xff\xd9"):
                raise ValueError("invalid-media-artifact")
        finally:
            os.close(generated_fd)
        if _fd_fingerprint(source_fd) != source_fingerprint:
            raise RuntimeError("media-source-mutated")
        _require_fence(fence)
        _rename_noreplace(temporary_name, artifact_name, artifact_parent_fd)
        os.fsync(artifact_parent_fd)
        return {"state": "succeeded", "derivative_id": derivative_id}
    finally:
        if artifact_parent_fd is not None:
            try:
                os.unlink(temporary_name, dir_fd=artifact_parent_fd)
            except FileNotFoundError:
                pass
            os.close(artifact_parent_fd)
        if source_fd is not None:
            os.close(source_fd)
        if source_parent_fd is not None:
            os.close(source_parent_fd)
        if artifact_root_fd is not None:
            os.close(artifact_root_fd)
        os.close(root_fd)


def run_media_worker_once(connection, owner, dispatch=dispatch_media_derivative_job, now=None, ttl=3600):
    """Claim, generate, publish, and persist one fenced terminal media result."""
    now = int(time.time() if now is None else now)
    prepare_worker_jobs(connection)
    recover_worker_jobs(connection, now)
    row = connection.execute(
        "SELECT id,payload FROM worker_jobs WHERE worker='media' AND state='queued' "
        "AND retry_at<=? AND attempts<max_attempts ORDER BY created,id LIMIT 1", (now,)).fetchone()
    if not row:
        return None
    lease = claim_worker_job(connection, "media", row["id"], owner, now, ttl)
    if lease is None:
        return None
    heartbeat = lambda: heartbeat_worker_job(connection, row["id"], owner, lease, ttl=ttl)
    try:
        result = dispatch(json.loads(row["payload"]), heartbeat)
        if not heartbeat():
            return "lost"
        if not isinstance(result, dict) or set(result) != {"state", "derivative_id"} or result["state"] != "succeeded":
            raise ValueError("invalid-media-result")
    except Exception as error:
        result = {"state": "failed", "error": "media-derivative-failed"}
    return result["state"] if _media_result(connection, row["id"], owner, lease, result,
                                            now=int(time.time())) else "lost"


def media_worker_loop(database, owner, poll_seconds=30, batch=64):
    """Drain the queue before sleeping so a folder of photos does not take an hour.

    `run_media_worker_once` handles a single job, so polling once per interval made
    thumbnail latency scale with the number of pending files.
    """
    if not isinstance(poll_seconds, int) or not 1 <= poll_seconds <= 300:
        raise ValueError("invalid-worker-poll")
    if not isinstance(batch, int) or not 1 <= batch <= 1024:
        raise ValueError("invalid-worker-batch")
    while True:
        connection = sqlite3.connect(database)
        connection.row_factory = sqlite3.Row
        try:
            for _ in range(batch):
                if run_media_worker_once(connection, owner) is None:
                    break
        finally:
            connection.close()
        time.sleep(poll_seconds)

def run_archive_dedup_worker_once(connection, owner, dispatch=dispatch_archive_dedup_job, now=None, ttl=3600):
    """Retain descriptor identity, principal quota, and the fenced terminal result together."""
    if not archive_dedup_enabled():
        return None
    now = int(time.time() if now is None else now)
    prepare_worker_jobs(connection)
    recover_worker_jobs(connection, now)
    row = connection.execute(
        "SELECT id,payload FROM worker_jobs WHERE worker='archive_dedup' AND state='queued' "
        "AND retry_at<=? AND attempts<max_attempts ORDER BY created,id LIMIT 1", (now,)).fetchone()
    if not row:
        return None
    fence = claim_worker_job(connection, "archive_dedup", row["id"], owner, now, ttl)
    if fence is None:
        return None
    reservation = None
    root_fd = None
    try:
        payload = json.loads(row["payload"])
        root_fd = _archive_payload_root(payload)
        if payload["operation"] == "extract":
            reservation_amount = _archive_extract_declared_size(root_fd, payload)
        elif payload["operation"] == "create":
            reservation_amount = _descriptor_tree_artifact(
                root_fd, payload["source"])["bytes"]
        else:
            reservation_amount = None
        if reservation_amount is not None:
            reservation = _archive_principal_reserve(
                connection, payload, root_fd, reservation_amount,
                row["id"], now, now + ttl)
        heartbeat = lambda: heartbeat_worker_job(
            connection, row["id"], owner, fence, ttl=ttl)
        result = dispatch(payload, heartbeat, root_fd) if dispatch is dispatch_archive_dedup_job else \
            dispatch(payload, heartbeat)
        if not heartbeat():
            return "lost"
        if not isinstance(result, dict) or result.get("version") != 1:
            raise ValueError("invalid-archive-result")
        return result["state"] if _archive_terminal_result(
            connection, row["id"], owner, fence, result, now=int(time.time())) else "lost"
    except Exception as error:
        return _archive_fail_worker_job(connection, row["id"], owner, fence, error)
    finally:
        if root_fd is not None:
            os.close(root_fd)
        _release_archive_quota(connection, reservation,
                               payload["submitter_id"] if "payload" in locals() and
                               isinstance(payload, dict) and isinstance(payload.get("submitter_id"), str)
                               else "")


def archive_dedup_worker_loop(database, owner, poll_seconds=30):
    if not isinstance(poll_seconds, int) or not 1 <= poll_seconds <= 300:
        raise ValueError("invalid-worker-poll")
    while True:
        connection = sqlite3.connect(database)
        connection.row_factory = sqlite3.Row
        try:
            run_archive_dedup_worker_once(connection, owner)
        finally:
            connection.close()
        time.sleep(poll_seconds)

def _backup_secret(reference):
    if not isinstance(reference, str) or not re.fullmatch(r"[A-Z_][A-Z0-9_]{0,127}", reference):
        raise ValueError("invalid-backup-secret-ref")
    encoded = os.environ.get(reference)
    if not encoded:
        raise ValueError("backup-secret-unavailable")
    try:
        return base64.b64decode(encoded, validate=True)
    except (ValueError, TypeError) as error:
        raise ValueError("invalid-backup-secret") from error


def dispatch_backup_job(payload, fence=None, maintenance=None):
    """Dispatch a backup using named environment references; secrets never enter queue payloads."""
    if not isinstance(payload, dict) or set(payload) - {
            "source", "target", "active_key_version", "keyring_env", "kek_env", "snapshot_id"}:
        raise ValueError("invalid-backup-job")
    if not isinstance(payload.get("source"), str) or not isinstance(payload.get("target"), str):
        raise ValueError("invalid-backup-job")
    version = payload.get("active_key_version")
    if not isinstance(version, int) or version < 1:
        raise ValueError("invalid-backup-job")
    if payload.get("keyring_env") != os.environ.get("NAS_BACKUP_KEYRING_ENV") or payload.get("kek_env") != os.environ.get("NAS_BACKUP_KEK_ENV"):
        raise ValueError("invalid-backup-secret-ref")
    keyring_raw = _backup_secret(payload.get("keyring_env"))
    try:
        keyring_data = json.loads(keyring_raw)
        keyring = {int(key_version): _unb64(value) for key_version, value in keyring_data.items()}
    except (ValueError, TypeError, json.JSONDecodeError) as error:
        raise ValueError("invalid-backup-keyring") from error
    if fence is None:
        raise PermissionError("fenced-job-required")
    # Queue leases prove only job ownership. They cannot authorize storage writes.
    _require_maintenance(maintenance)
    heartbeat = (lambda: True) if isinstance(fence, MaintenanceFence) else fence
    return create_backup(payload["source"], payload["target"], keyring, version,
                         _backup_secret(payload.get("kek_env")),
                         payload.get("snapshot_id"), maintenance=maintenance, heartbeat=heartbeat)


def dispatch_restore_request(payload, root, maintenance=None):
    """Restore or verify one controller-owned request using environment key refs."""
    if not isinstance(payload, dict) or set(payload) - {
            "target", "snapshot_id", "keyring_env", "kek_env", "mode"}:
        raise ValueError("invalid-restore-request")
    target = payload.get("target")
    snapshot_id = payload.get("snapshot_id")
    mode = payload.get("mode", "restore")
    if (not isinstance(target, str) or not isinstance(snapshot_id, str) or
            not re.fullmatch(r"[a-zA-Z0-9._-]{1,128}", snapshot_id) or
            mode not in ("restore", "verify")):
        raise ValueError("invalid-restore-request")
    if (payload.get("keyring_env") != os.environ.get("NAS_BACKUP_KEYRING_ENV") or
            payload.get("kek_env") != os.environ.get("NAS_BACKUP_KEK_ENV")):
        raise ValueError("invalid-backup-secret-ref")
    try:
        keyring_data = json.loads(_backup_secret(payload.get("keyring_env")))
        keyring = {int(key_version): _unb64(value)
                   for key_version, value in keyring_data.items()}
    except (ValueError, TypeError, json.JSONDecodeError) as error:
        raise ValueError("invalid-backup-keyring") from error
    kek = _backup_secret(payload.get("kek_env"))
    _require_maintenance(maintenance)
    return restore_backup(target, snapshot_id, root, keyring, kek,
                          maintenance=maintenance, verify_only=(mode == "verify"))


def run_backup_worker_once(connection, owner, dispatch=dispatch_backup_job, now=None, ttl=3600,
                           maintenance=None, process_probe=lambda _: False):
    """Claim, dispatch, and fenced-complete one backup job with a separate maintenance proof."""
    now = int(time.time() if now is None else now)
    prepare_worker_jobs(connection)
    recover_worker_jobs(connection, now)
    row = connection.execute(
        "SELECT id,payload FROM worker_jobs WHERE worker='backup' AND state='queued' "
        "AND retry_at<=? AND attempts<max_attempts ORDER BY created,id LIMIT 1", (now,)).fetchone()
    if not row:
        return None
    fence = claim_worker_job(connection, "backup", row["id"], owner, now, ttl)
    if fence is None:
        return None
    proof = maintenance
    try:
        payload = json.loads(row["payload"])
        if dispatch is dispatch_backup_job and proof is None:
            raise PermissionError("maintenance-proof-required")
        heartbeat = lambda: heartbeat_worker_job(connection, row["id"], owner, fence, ttl=ttl)
        if dispatch is dispatch_backup_job:
            dispatch(payload, heartbeat, proof)
        else:
            dispatch(payload, heartbeat)
        if not heartbeat_worker_job(connection, row["id"], owner, fence, ttl=ttl):
            return "lost"
    except Exception as error:
        return fail_worker_job(connection, row["id"], owner, fence, str(error))
    return "succeeded" if complete_worker_job(connection, row["id"], owner, fence) else "lost"


def recover_restore_requests(connection, now=None):
    """Return interrupted controller requests to the queue after a restart."""
    now = int(time.time() if now is None else now)
    try:
        connection.execute(
            "UPDATE restore_requests SET state='queued',owner=NULL,started=NULL,updated=? "
            "WHERE state='running'", (now,))
        connection.commit()
    except sqlite3.OperationalError:
        return 0
    return connection.total_changes


def run_restore_request_once(connection, root, owner, maintenance=None, now=None,
                             dispatch=dispatch_restore_request):
    """Process one queued restore request under the active maintenance proof."""
    now = int(time.time() if now is None else now)
    try:
        row = connection.execute(
            "SELECT id,target,snapshot_id,mode,keyring_env,kek_env FROM restore_requests "
            "WHERE state='queued' ORDER BY created,id LIMIT 1").fetchone()
    except sqlite3.OperationalError:
        return None
    if not row:
        return None
    updated = connection.execute(
        "UPDATE restore_requests SET state='running',owner=?,started=?,updated=? "
        "WHERE id=? AND state='queued'", (owner, now, now, row["id"]))
    connection.commit()
    if updated.rowcount != 1:
        return None
    payload = {key: row[key] for key in ("target", "snapshot_id", "mode", "keyring_env", "kek_env")}
    try:
        result = dispatch(payload, root, maintenance)
        state, detail = "succeeded", str(result or "completed")
    except Exception as error:
        state, detail = "failed", str(error)
    connection.execute(
        "UPDATE restore_requests SET state=?,detail=?,finished=?,updated=? WHERE id=? AND owner=?",
        (state, detail[:512], int(time.time()), int(time.time()), row["id"], owner))
    connection.commit()
    return state


def notification_worker_loop(database, owner, poll_seconds=30):
    if not isinstance(poll_seconds, int) or not 1 <= poll_seconds <= 300:
        raise ValueError("invalid-worker-poll")
    while True:
        connection = sqlite3.connect(database, timeout=15)
        connection.row_factory = sqlite3.Row
        try:
            run_notification_event_worker_once(connection, owner)
        finally:
            connection.close()
        time.sleep(poll_seconds)

def due_backup_schedules(connection, now=None):
    """Schedules whose next run has arrived; the server owns the schema."""
    now = int(time.time() if now is None else now)
    tables = {row[0] for row in connection.execute(
        "SELECT name FROM sqlite_master WHERE type='table'")}
    if "backup_schedules" not in tables:
        return []
    return [dict(row) for row in connection.execute(
        "SELECT id,scope,target,interval_seconds,keep_count FROM backup_schedules "
        "WHERE enabled=1 AND next_run<=? ORDER BY next_run,id", (now,)).fetchall()]


def restore_work_pending(connection):
    try:
        row = connection.execute(
            "SELECT 1 FROM restore_requests WHERE state IN ('queued','running') LIMIT 1").fetchone()
    except sqlite3.OperationalError:
        return False
    return bool(row)


def backup_work_pending(connection, now=None):
    """Return whether the controller needs to enter a writer-quiescent window."""
    now = int(time.time() if now is None else now)
    if due_backup_schedules(connection, now):
        return True
    if restore_work_pending(connection):
        return True
    try:
        row = connection.execute(
            "SELECT 1 FROM worker_jobs WHERE worker='backup' AND "
            "((state='queued' AND retry_at<=? AND attempts<max_attempts) OR "
            "(state='running' AND lease_expires<=?)) LIMIT 1", (now, now)).fetchone()
    except sqlite3.OperationalError:
        # Older or partially migrated databases have no retry columns yet. The
        # schedule check above remains safe, and migrations will repair the queue.
        return False
    return bool(row)


def _advance_backup_schedule(connection, schedule, state, detail="", now=None):
    now = int(time.time() if now is None else now)
    connection.execute("BEGIN IMMEDIATE")
    try:
        connection.execute(
            "INSERT INTO backup_runs(id,schedule_id,scope,target,state,detail,started,finished) "
            "VALUES(?,?,?,?,?,?,?,?)",
            (str(uuid.uuid4()), schedule["id"], schedule["scope"], schedule["target"],
             state, str(detail)[:512], now, now))
        connection.execute(
            "UPDATE backup_schedules SET last_run=?,last_state=?,next_run=? WHERE id=?",
            (now, state, now + int(schedule["interval_seconds"]), schedule["id"]))
        stale = [row[0] for row in connection.execute(
            "SELECT id FROM backup_runs WHERE schedule_id=? ORDER BY started DESC,id "
            "LIMIT -1 OFFSET ?", (schedule["id"], int(schedule["keep_count"]))).fetchall()]
        for old in stale:
            connection.execute("DELETE FROM backup_runs WHERE id=?", (old,))
        connection.commit()
    except Exception:
        connection.rollback()
        raise


def run_due_backup_schedules(connection, root, maintenance=None, now=None, dispatch=None):
    """Enqueue one backup per due schedule and record the attempt."""
    dispatch = dispatch or dispatch_backup_job
    processed = []
    for schedule in due_backup_schedules(connection, now):
        payload = {
            "source": str(root),
            "target": schedule["target"],
            "active_key_version": int(os.environ.get("NAS_BACKUP_KEY_VERSION", "1")),
            "keyring_env": os.environ.get("NAS_BACKUP_KEYRING_ENV"),
            "kek_env": os.environ.get("NAS_BACKUP_KEK_ENV"),
        }
        try:
            if dispatch is dispatch_backup_job:
                dispatch(payload, fence=maintenance, maintenance=maintenance)
            else:
                dispatch(payload, maintenance=maintenance)
            state, detail = "succeeded", ""
        except Exception as error:
            state, detail = "failed", str(error)
        _advance_backup_schedule(connection, schedule, state, detail, now)
        processed.append({"id": schedule["id"], "state": state})
    return processed


def maintenance_controller_loop(database, root, owner, compose_file=None, project=None,
                                poll_seconds=30):
    """Execute backup work while keeping normal writers available when idle."""
    if not isinstance(poll_seconds, int) or not 1 <= poll_seconds <= 300:
        raise ValueError("invalid-worker-poll")
    adapter = ComposeMaintenanceAdapter(
        compose_file or os.environ.get("NAS_COMPOSE_FILE", "compose.yaml"),
        project or os.environ.get("COMPOSE_PROJECT_NAME"))
    while True:
        connection = sqlite3.connect(database, timeout=15)
        connection.row_factory = sqlite3.Row
        try:
            pending = backup_work_pending(connection)
        finally:
            connection.close()
        if pending:
            with orchestrate_maintenance(root, owner, adapter) as maintenance:
                connection = sqlite3.connect(database, timeout=15)
                connection.row_factory = sqlite3.Row
                try:
                    if restore_work_pending(connection):
                        recover_restore(root, maintenance)
                        recover_restore_requests(connection)
                    run_due_backup_schedules(connection, root, maintenance=maintenance)
                    run_restore_request_once(connection, root, owner, maintenance=maintenance)
                    run_backup_worker_once(connection, owner, maintenance=maintenance,
                                           process_probe=adapter.process_probe)
                finally:
                    connection.close()
                maintenance.renew()
        time.sleep(poll_seconds)


def _cli_maintenance(root, owner, compose_file=None, project=None):
    return orchestrate_maintenance(root, owner,
                                   ComposeMaintenanceAdapter(compose_file or os.environ.get(
                                       "NAS_COMPOSE_FILE", "compose.yaml"), project or os.environ.get(
                                           "COMPOSE_PROJECT_NAME")))

def _cli_keyring():
    raw = _backup_secret(os.environ.get("NAS_BACKUP_KEYRING_ENV", "NAS_BACKUP_KEYRING"))
    return {int(version): _unb64(value) for version, value in json.loads(raw).items()}



if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser()
    subparsers = parser.add_subparsers(dest="command", required=True)
    for worker in ("notification-worker", "archive-dedup-worker", "media-worker"):
        subparsers.add_parser(worker)
    maintenance_parser = subparsers.add_parser("maintenance")
    maintenance_parser.add_argument("root")
    maintenance_parser.add_argument("--owner", default=os.environ.get("NAS_WORKER_ID", "maintenance"))
    maintenance_parser.add_argument("--compose-file", default=os.environ.get("NAS_COMPOSE_FILE", "compose.yaml"))
    maintenance_parser.add_argument("--project", default=os.environ.get("COMPOSE_PROJECT_NAME"))
    restore_parser = subparsers.add_parser("restore")
    restore_parser.add_argument("target"); restore_parser.add_argument("snapshot_id"); restore_parser.add_argument("destination")
    restore_parser.add_argument("--owner", default=os.environ.get("NAS_WORKER_ID", "restore"))
    restore_parser.add_argument("--compose-file", default=os.environ.get("NAS_COMPOSE_FILE", "compose.yaml"))
    restore_parser.add_argument("--project", default=os.environ.get("COMPOSE_PROJECT_NAME"))
    for command in ("recover-restore", "finalize-restore"):
        command_parser = subparsers.add_parser(command)
        command_parser.add_argument("root")
        command_parser.add_argument("--owner", default=os.environ.get("NAS_WORKER_ID", command))
        command_parser.add_argument("--compose-file", default=os.environ.get("NAS_COMPOSE_FILE", "compose.yaml"))
        command_parser.add_argument("--project", default=os.environ.get("COMPOSE_PROJECT_NAME"))
    for command in ("sync-identities", "reconcile-identities", "reconcile-quotas"):
        command_parser = subparsers.add_parser(command)
        command_parser.add_argument("--data-root", default=os.environ.get("NAS_DATA_ROOT", "/srv/shnas-data"))
        command_parser.add_argument("--state-root", default=os.environ.get("NAS_STATE_ROOT", "/var/lib/shnas"))
        if command == "reconcile-identities":
            command_parser.add_argument("--container", default=os.environ.get("NAS_SAMBA_CONTAINER", "shnas-samba"))
    args = parser.parse_args()
    database = os.environ.get("NAS_DB", "/data/.shnas.db")
    owner = os.environ.get("NAS_WORKER_ID", getattr(args, "command", "worker") + "-" + uuid.uuid4().hex)
    loops = {"notification-worker": notification_worker_loop,
             "archive-dedup-worker": archive_dedup_worker_loop, "media-worker": media_worker_loop}
    if args.command in loops:
        # A short media poll keeps thumbnails responsive; other workers stay lazy.
        default_poll = "3" if args.command == "media-worker" else "30"
        poll = int(os.environ.get("NAS_WORKER_POLL_SECONDS", default_poll))
        loops[args.command](database, owner, poll_seconds=poll)
    elif args.command == "maintenance":
        maintenance_controller_loop(database, args.root, args.owner,
                                    args.compose_file, args.project)
    elif args.command == "sync-identities":
        print(json.dumps(sync_identities(args.data_root, args.state_root), sort_keys=True))
    elif args.command == "reconcile-identities":
        print(json.dumps(reconcile_identities(args.data_root, args.state_root,
                                              args.container), sort_keys=True))
    elif args.command == "reconcile-quotas":
        print(json.dumps(reconcile_quotas(args.data_root, args.state_root), sort_keys=True))
    else:
        root = args.destination if args.command == "restore" else args.root
        with _cli_maintenance(root, args.owner, args.compose_file, args.project) as maintenance:
            if args.command == "restore":
                print(restore_backup(args.target, args.snapshot_id, args.destination, _cli_keyring(),
                                     _backup_secret(os.environ.get("NAS_BACKUP_KEK_ENV", "NAS_BACKUP_KEK")),
                                     maintenance=maintenance))
            elif args.command == "recover-restore":
                print(recover_restore(args.root, maintenance))
            else:
                print(finalize_restore(args.root, maintenance))
