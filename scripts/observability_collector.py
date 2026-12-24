#!/usr/bin/env python3
"""Schema-neutral host observability collector for shNAS Phase 7.

Reads production state only (SQLite mode=ro, Docker inspect, /proc, TLS, and the
existing storage-health cache). Writes bounded JSON evidence under
<data>/.observability and emits active/resolved alerts to stdout so systemd-journald
is always a local alert channel. It never mutates the shNAS SQLite database.
"""
from __future__ import annotations

import argparse
import datetime as dt
import json
import math
import os
import socket
import sqlite3
import ssl
import subprocess
import tempfile
import time
from pathlib import Path
from typing import Any, Iterable

VERSION = 1
DEFAULT_DATA_ROOT = Path(os.environ.get("SHNAS_DATA_ROOT", "/srv/shnas-data"))
DEFAULT_TLS_HOST = os.environ.get("SHNAS_TLS_HOST", "")  # empty: no certificate to watch
MAX_HISTORY = 2016  # 7 days at a 5 minute cadence.
ALERT_REPEAT_SECONDS = 6 * 3600
EXPECTED_CONTAINERS = (
    "shnas-web",
    "shnas-webdav",
    "shnas-samba",
    "shnas-nfs",
    "shnas-sftp",
    "shnas-dlna",
    "shnas-worker",
    "shnas-media-worker",
    "shnas-archive-dedup-worker",
    "shnas-catalog-worker",
    "shnas-maintenance-controller",
    "shnas-docker-helper",
    "shnas-docrender",
    "shnas-pdf-engine",
    "shnas-office",
)
# Features a NAS can leave out (rust/src/components.json) and their containers.
OPTIONAL_CONTAINERS = {
    "smb": "shnas-samba", "nfs": "shnas-nfs", "sftp": "shnas-sftp", "tv": "shnas-dlna", "antivirus": "shnas-clamav",
    "documents": "shnas-docrender", "office": "shnas-office", "pdf": "shnas-pdf-engine",
}
# Not part of a NAS from before there was a choice.
LATER = {"shnas-sftp"}


def epoch() -> int:
    return int(time.time())


def atomic_json(path: Path, payload: Any, mode: int = 0o644) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            json.dump(payload, handle, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
            handle.write("\n")
            handle.flush()
            os.fsync(handle.fileno())
        os.chmod(tmp, mode)
        os.replace(tmp, path)
        dfd = os.open(path.parent, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
        try:
            os.fsync(dfd)
        finally:
            os.close(dfd)
    finally:
        try:
            os.unlink(tmp)
        except FileNotFoundError:
            pass


def append_jsonl(path: Path, payload: Any, limit: int = MAX_HISTORY) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    line = json.dumps(payload, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    try:
        rows = path.read_text(encoding="utf-8").splitlines()
    except OSError:
        rows = []
    rows.append(line)
    rows = rows[-limit:]
    fd, tmp = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            handle.write("\n".join(rows) + "\n")
            handle.flush()
            os.fsync(handle.fileno())
        os.chmod(tmp, 0o644)
        os.replace(tmp, path)
    finally:
        try:
            os.unlink(tmp)
        except FileNotFoundError:
            pass


def read_json(path: Path) -> Any:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return None


def run(argv: list[str], timeout: float = 10.0) -> tuple[int, str]:
    try:
        p = subprocess.run(argv, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                           text=True, timeout=timeout, check=False)
        return p.returncode, p.stdout
    except (OSError, subprocess.TimeoutExpired):
        return 127, ""


def rows_by_state(conn: sqlite3.Connection, table: str) -> dict[str, int]:
    try:
        return {str(k): int(v) for k, v in conn.execute(
            f"SELECT state,count(*) FROM {table} GROUP BY state ORDER BY state"
        )}
    except sqlite3.Error:
        return {}


def one(conn: sqlite3.Connection, sql: str, args: Iterable[Any] = ()) -> Any:
    try:
        return conn.execute(sql, tuple(args)).fetchone()
    except sqlite3.Error:
        return None


def collect_database(db_path: Path, now: int) -> dict[str, Any]:
    result: dict[str, Any] = {"path": str(db_path), "open": False, "quick_check": "unavailable"}
    try:
        conn = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True, timeout=2)
    except sqlite3.Error as exc:
        result["error"] = type(exc).__name__
        return result
    try:
        result["open"] = True
        row = one(conn, "SELECT max(version) FROM schema_migrations")
        result["schema"] = int(row[0]) if row and row[0] is not None else None
        row = one(conn, "PRAGMA quick_check")
        result["quick_check"] = str(row[0]) if row else "unavailable"
        row = one(conn, "SELECT count(*) FROM users")
        result["users"] = int(row[0]) if row else None

        result["snapshots"] = {
            "states": rows_by_state(conn, "snapshots"),
            "latest_ready": None,
            "enabled_schedules": [],
        }
        row = one(conn, "SELECT id,scope,files,bytes,created,updated FROM snapshots WHERE state=? ORDER BY created DESC,id DESC LIMIT 1", ("ready",))
        if row:
            result["snapshots"]["latest_ready"] = {
                "id": row[0], "scope": row[1], "files": row[2], "bytes": row[3],
                "created": row[4], "updated": row[5],
            }
        try:
            for row in conn.execute("SELECT id,scope,interval_seconds,last_run,last_state,next_run FROM snapshot_schedules WHERE enabled=1 ORDER BY id"):
                result["snapshots"]["enabled_schedules"].append({
                    "id": row[0], "scope": row[1], "interval_seconds": row[2],
                    "last_run": row[3], "last_state": row[4], "next_run": row[5],
                })
        except sqlite3.Error:
            pass

        backups: dict[str, Any] = {"states": rows_by_state(conn, "backup_runs"), "active_schedules": [], "latest_run": None}
        try:
            for row in conn.execute("SELECT id,scope,interval_seconds,last_run,last_state,next_run FROM backup_schedules WHERE enabled=1 AND deleted=0 ORDER BY id"):
                backups["active_schedules"].append({
                    "id": row[0], "scope": row[1], "interval_seconds": row[2],
                    "last_run": row[3], "last_state": row[4], "next_run": row[5],
                })
        except sqlite3.Error:
            pass
        row = one(conn, "SELECT id,schedule_id,state,detail,started,finished,snapshot_id FROM backup_runs ORDER BY coalesce(finished,started,0) DESC,id DESC LIMIT 1")
        if row:
            backups["latest_run"] = {
                "id": row[0], "schedule_id": row[1], "state": row[2], "detail": row[3],
                "started": row[4], "finished": row[5], "snapshot_id": row[6],
            }
        result["backups"] = backups

        drills: dict[str, Any] = {"states": rows_by_state(conn, "backup_restore_drills"), "latest": None}
        row = one(conn, "SELECT id,state,detail,created,started,finished,rpo_seconds,verify_ms,restore_ms,rto_ms FROM backup_restore_drills ORDER BY created DESC,id DESC LIMIT 1")
        if row:
            drills["latest"] = {
                "id": row[0], "state": row[1], "detail": row[2], "created": row[3],
                "started": row[4], "finished": row[5], "rpo_seconds": row[6],
                "verify_ms": row[7], "restore_ms": row[8], "rto_ms": row[9],
            }
        result["restore_drills"] = drills

        leases: dict[str, Any] = {}
        lease_queries = {
            "worker_jobs_running": ("SELECT count(*) FROM worker_jobs WHERE state=?", ("running",)),
            "worker_jobs_expired": ("SELECT count(*) FROM worker_jobs WHERE state=? AND lease_expires<=?", ("running", now)),
            "notification_running": ("SELECT count(*) FROM notification_events WHERE state=?", ("running",)),
            "notification_expired": ("SELECT count(*) FROM notification_events WHERE state=? AND lease_expires<=?", ("running", now)),
            "backup_running": ("SELECT count(*) FROM backup_runs WHERE state=?", ("running",)),
            "backup_expired": ("SELECT count(*) FROM backup_runs WHERE state=? AND lease_expires<=?", ("running", now)),
            "restore_active": ("SELECT count(*) FROM restore_requests WHERE state IN (?,?)", ("queued", "running")),
            "drill_active": ("SELECT count(*) FROM backup_restore_drills WHERE state IN (?,?)", ("queued", "running")),
            "snapshot_creating": ("SELECT count(*) FROM snapshots WHERE state=?", ("creating",)),
            "upload_active": ("SELECT count(*) FROM upload_sessions WHERE state IN (?,?)", ("created", "uploading")),
            "upload_expired_lease": ("SELECT count(*) FROM upload_sessions WHERE state IN (?,?) AND lease_token IS NOT NULL AND lease_expires<=?", ("created", "uploading", now)),
            "quota_reservations": ("SELECT count(*) FROM quota_reservations", ()),
            "quota_reserved_bytes": ("SELECT coalesce(sum(bytes),0) FROM quota_reservations", ()),
        }
        for key, (sql, args) in lease_queries.items():
            row = one(conn, sql, args)
            leases[key] = int(row[0]) if row and row[0] is not None else None
        result["leases"] = leases

        failed10 = one(conn, "SELECT count(*) FROM audit_log WHERE created>=? AND action LIKE ?", (now - 600, "%failed%"))
        failed60 = one(conn, "SELECT count(*) FROM audit_log WHERE created>=? AND action LIKE ?", (now - 3600, "%failed%"))
        result["security"] = {
            "audit_failed_10m": int(failed10[0]) if failed10 else 0,
            "audit_failed_1h": int(failed60[0]) if failed60 else 0,
            "source": "audit_log; password failures not separately persisted by r90",
        }
        row = one(conn, "SELECT count(*),coalesce(sum(CASE WHEN enabled=1 THEN 1 ELSE 0 END),0),coalesce(sum(CASE WHEN enabled=1 AND length(trim(destination_env))>0 THEN 1 ELSE 0 END),0) FROM notification_config")
        result["notifications"] = {
            "configs": int(row[0]) if row else 0,
            "enabled": int(row[1]) if row else 0,
            "external_destinations": int(row[2]) if row else 0,
            "event_states": rows_by_state(conn, "notification_events"),
        }
    finally:
        conn.close()
    return result


def collect_storage(path: Path, now: int) -> dict[str, Any]:
    payload = read_json(path)
    if not isinstance(payload, dict):
        return {"available": False, "path": str(path)}
    observed = payload.get("observed") if isinstance(payload.get("observed"), int) else None
    filesystems: list[dict[str, Any]] = []
    for row in payload.get("filesystems", []):
        if not isinstance(row, dict):
            continue
        total = int(row.get("total") or 0)
        used = int(row.get("used") or 0)
        inode_total = int(row.get("inode_total") or 0)
        inode_used = int(row.get("inode_used") or 0)
        filesystems.append({
            "device": row.get("device"), "mount": row.get("mount"), "filesystem": row.get("filesystem"),
            "read_only": bool(row.get("read_only")), "filesystem_errors": row.get("filesystem_errors"),
            "total": total, "used": used, "free": int(row.get("free") or 0),
            "percent": round(100.0 * used / total, 1) if total else None,
            "inode_percent": round(100.0 * inode_used / inode_total, 1) if inode_total else None,
        })
    devices: list[dict[str, Any]] = []
    for row in payload.get("devices", []):
        if isinstance(row, dict):
            devices.append({k: row.get(k) for k in (
                "name", "model", "virtual", "read_only", "io_errors", "device_state", "smart_capability",
                "health", "temperature", "reallocated_sectors", "pending_sectors", "offline_uncorrectable", "media_errors",
            )})
    return {
        "available": True, "path": str(path), "observed": observed,
        "age_seconds": max(0, now - observed) if observed is not None else None,
        "tools": payload.get("tools", {}), "filesystems": filesystems, "devices": devices,
    }


def expected_containers() -> list[str]:
    """Without the services this NAS was told to leave out; their absence is no fault."""
    rc, raw = run(["docker", "inspect", "--format", "{{json .Config.Env}}", "shnas-web"], 8)
    try:
        env = dict(item.split("=", 1) for item in json.loads(raw)) if rc == 0 else {}
    except (ValueError, TypeError):
        env = {}
    if "NAS_COMPONENTS" not in env:
        return [name for name in EXPECTED_CONTAINERS if name not in LATER]
    chosen = env["NAS_COMPONENTS"].split(",")
    left_out = {container for name, container in OPTIONAL_CONTAINERS.items() if name not in chosen}
    return [name for name in EXPECTED_CONTAINERS if name not in left_out]


def collect_container(name: str) -> dict[str, Any]:
    rc, raw = run(["docker", "inspect", name], 8)
    if rc != 0 or not raw.strip():
        return {"name": name, "present": False, "status": "missing", "restart": None}
    try:
        item = json.loads(raw)[0]
    except (json.JSONDecodeError, IndexError, TypeError):
        return {"name": name, "present": False, "status": "inspect-error", "restart": None}
    state = item.get("State") or {}
    pid = int(state.get("Pid") or 0)
    health = (state.get("Health") or {}).get("Status")
    out: dict[str, Any] = {
        "name": name, "present": True, "image": (item.get("Config") or {}).get("Image"),
        "status": state.get("Status"), "health": health, "restart": int(item.get("RestartCount") or 0), "pid": pid,
    }
    if pid > 0:
        try:
            out["fds"] = len(list(Path(f"/proc/{pid}/fd").iterdir()))
        except OSError:
            out["fds"] = None
        try:
            out["threads"] = len(list(Path(f"/proc/{pid}/task").iterdir()))
        except OSError:
            out["threads"] = None
        try:
            for line in Path(f"/proc/{pid}/status").read_text(encoding="utf-8").splitlines():
                if line.startswith("VmRSS:"):
                    out["rss_kib"] = int(line.split()[1])
                elif line.startswith("VmSize:"):
                    out["vmsize_kib"] = int(line.split()[1])
        except (OSError, ValueError, IndexError):
            pass
    return out


def collect_tls(host: str, now: int) -> dict[str, Any]:
    try:
        ctx = ssl.create_default_context()
        with socket.create_connection((host, 443), timeout=8) as sock:
            with ctx.wrap_socket(sock, server_hostname=host) as tls:
                cert = tls.getpeercert()
        expires = int(ssl.cert_time_to_seconds(cert["notAfter"]))
        starts = int(ssl.cert_time_to_seconds(cert["notBefore"]))
        return {
            "host": host, "valid": starts <= now < expires, "not_before": starts, "not_after": expires,
            "days_remaining": round((expires - now) / 86400.0, 3),
            "subject": cert.get("subject"), "issuer": cert.get("issuer"),
        }
    except Exception as exc:
        return {"host": host, "valid": False, "error": type(exc).__name__, "days_remaining": None}


def alert(key: str, severity: str, kind: str, message: str, **detail: Any) -> dict[str, Any]:
    return {"key": key, "severity": severity, "kind": kind, "message": message, "detail": detail}


def evaluate_alerts(snapshot: dict[str, Any], previous: dict[str, Any] | None = None) -> list[dict[str, Any]]:
    out: list[dict[str, Any]] = []
    db = snapshot.get("database") or {}
    if not db.get("open"):
        out.append(alert("db.unavailable", "critical", "database", "SQLite database is unavailable"))
    elif db.get("quick_check") != "ok":
        out.append(alert("db.integrity", "critical", "database", f"SQLite quick_check={db.get('quick_check')}"))

    storage = snapshot.get("storage") or {}
    if not storage.get("available"):
        out.append(alert("storage.collector.missing", "critical", "storage", "storage-health observation is unavailable"))
    else:
        age = storage.get("age_seconds")
        if isinstance(age, int) and age > 3600:
            out.append(alert("storage.collector.stale", "critical", "storage", f"storage-health observation is stale ({age}s)", age_seconds=age))
        elif isinstance(age, int) and age > 1800:
            out.append(alert("storage.collector.stale", "warning", "storage", f"storage-health observation is stale ({age}s)", age_seconds=age))
        for fs in storage.get("filesystems", []):
            mount = str(fs.get("mount") or fs.get("device") or "unknown")
            p = fs.get("percent")
            if isinstance(p, (int, float)):
                if p >= 95:
                    out.append(alert(f"fs.usage:{mount}", "critical", "filesystem", f"filesystem {mount} is {p:.1f}% full", percent=p))
                elif p >= 90:
                    out.append(alert(f"fs.usage:{mount}", "critical", "filesystem", f"filesystem {mount} is {p:.1f}% full", percent=p))
                elif p >= 80:
                    out.append(alert(f"fs.usage:{mount}", "warning", "filesystem", f"filesystem {mount} is {p:.1f}% full", percent=p))
            if fs.get("read_only"):
                out.append(alert(f"fs.readonly:{mount}", "critical", "filesystem", f"filesystem {mount} is read-only"))
            errors = fs.get("filesystem_errors")
            if isinstance(errors, int) and errors > 0:
                out.append(alert(f"fs.errors:{mount}", "critical", "filesystem", f"filesystem {mount} reports {errors} errors", errors=errors))
        prev_devices = {str(d.get("name")): d for d in ((previous or {}).get("storage") or {}).get("devices", []) if isinstance(d, dict) and d.get("name")}
        for dev in storage.get("devices", []):
            name = str(dev.get("name") or "unknown")
            if dev.get("health") == "FAILED":
                out.append(alert(f"disk.health:{name}", "critical", "disk", f"disk {name} health failed"))
            if dev.get("read_only"):
                out.append(alert(f"disk.readonly:{name}", "critical", "disk", f"disk {name} is read-only"))
            # Kernel ioerr_cnt is cumulative and may be non-zero from old boot/provider
            # history. Alert only when it increases between observability samples.
            io_errors = dev.get("io_errors")
            prev_io = (prev_devices.get(name) or {}).get("io_errors")
            if isinstance(io_errors, int) and isinstance(prev_io, int) and io_errors > prev_io:
                out.append(alert(f"disk.io_errors:{name}", "critical", "disk", f"disk {name} io_errors increased {prev_io}->{io_errors}", previous=prev_io, current=io_errors))
            # SMART/NVMe media integrity counters are actionable even on the first
            # sample because a positive pending/uncorrectable/media-error value is
            # itself unhealthy, unlike the generic cumulative kernel ioerr_cnt.
            for key in ("pending_sectors", "offline_uncorrectable", "media_errors"):
                value = dev.get(key)
                if isinstance(value, int) and value > 0:
                    out.append(alert(f"disk.{key}:{name}", "critical", "disk", f"disk {name} {key}={value}", value=value))

    protection = db
    for sched in (protection.get("snapshots") or {}).get("enabled_schedules", []):
        nxt, interval = sched.get("next_run"), sched.get("interval_seconds")
        if isinstance(nxt, int) and isinstance(interval, int) and snapshot["observed"] > nxt + max(900, interval // 2):
            out.append(alert(f"snapshot.missed:{sched.get('id')}", "critical", "snapshot", "snapshot schedule missed its run window", next_run=nxt))
        if sched.get("last_state") not in (None, "", "succeeded", "running"):
            out.append(alert(f"snapshot.failed:{sched.get('id')}", "critical", "snapshot", f"snapshot schedule last_state={sched.get('last_state')}", last_state=sched.get("last_state")))
    if ((protection.get("snapshots") or {}).get("states") or {}).get("failed", 0):
        out.append(alert("snapshot.failed.rows", "critical", "snapshot", "failed snapshots exist in the catalog"))
    for sched in (protection.get("backups") or {}).get("active_schedules", []):
        nxt, interval = sched.get("next_run"), sched.get("interval_seconds")
        if isinstance(nxt, int) and isinstance(interval, int) and snapshot["observed"] > nxt + max(900, interval // 2):
            out.append(alert(f"backup.missed:{sched.get('id')}", "critical", "backup", "backup schedule missed its run window", next_run=nxt))
        if sched.get("last_state") not in (None, "", "succeeded", "running"):
            out.append(alert(f"backup.failed:{sched.get('id')}", "critical", "backup", f"backup schedule last_state={sched.get('last_state')}", last_state=sched.get("last_state")))
    latest_backup = (protection.get("backups") or {}).get("latest_run")
    if latest_backup and latest_backup.get("state") == "failed":
        out.append(alert("backup.latest.failed", "critical", "backup", f"latest backup failed: {latest_backup.get('detail') or 'unknown'}"))
    latest_drill = (protection.get("restore_drills") or {}).get("latest")
    if latest_drill and latest_drill.get("state") == "failed":
        out.append(alert("restore_drill.latest.failed", "critical", "restore", f"latest restore drill failed: {latest_drill.get('detail') or 'unknown'}"))
    leases = protection.get("leases") or {}
    for key in ("worker_jobs_expired", "notification_expired", "backup_expired", "upload_expired_lease"):
        value = leases.get(key)
        if isinstance(value, int) and value > 0:
            out.append(alert(f"lease.{key}", "critical", "lease", f"{key}={value}", count=value))

    prev_services = {x.get("name"): x for x in (previous or {}).get("services", []) if isinstance(x, dict)}
    for svc in snapshot.get("services", []):
        name = svc.get("name")
        if not svc.get("present") or svc.get("status") != "running":
            out.append(alert(f"service.down:{name}", "critical", "service", f"service {name} is {svc.get('status')}"))
            continue
        if svc.get("health") not in (None, "healthy"):
            out.append(alert(f"service.health:{name}", "critical", "service", f"service {name} health={svc.get('health')}"))
        restart = svc.get("restart")
        prev_restart = (prev_services.get(name) or {}).get("restart")
        if isinstance(restart, int) and isinstance(prev_restart, int) and restart > prev_restart:
            out.append(alert(f"service.restart:{name}", "warning", "service", f"service {name} restart count increased {prev_restart}->{restart}", previous=prev_restart, current=restart))

    tls = snapshot.get("tls") or {}
    days = tls.get("days_remaining")
    if not tls.get("valid"):
        out.append(alert("tls.invalid", "critical", "tls", f"TLS validation failed for {tls.get('host')}", error=tls.get("error")))
    elif isinstance(days, (int, float)) and days <= 7:
        out.append(alert("tls.expiry", "critical", "tls", f"TLS certificate expires in {days:.1f} days", days=days))
    elif isinstance(days, (int, float)) and days <= 30:
        out.append(alert("tls.expiry", "warning", "tls", f"TLS certificate expires in {days:.1f} days", days=days))

    sec = db.get("security") or {}
    failed10 = int(sec.get("audit_failed_10m") or 0)
    if failed10 >= 10:
        out.append(alert("auth.failed.burst", "critical", "security", f"{failed10} audited authentication/security failures in 10m", count=failed10))
    elif failed10 >= 5:
        out.append(alert("auth.failed.burst", "warning", "security", f"{failed10} audited authentication/security failures in 10m", count=failed10))
    return sorted(out, key=lambda x: (0 if x["severity"] == "critical" else 1, x["key"]))


def alert_status(alerts: list[dict[str, Any]]) -> str:
    if any(x.get("severity") == "critical" for x in alerts):
        return "critical"
    if alerts:
        return "warning"
    return "ok"


def process_alert_state(state_path: Path, alerts: list[dict[str, Any]], now: int) -> dict[str, Any]:
    previous = read_json(state_path)
    previous_active = previous.get("active", {}) if isinstance(previous, dict) and isinstance(previous.get("active"), dict) else {}
    current: dict[str, Any] = {}
    for item in alerts:
        key = item["key"]
        prev = previous_active.get(key) if isinstance(previous_active.get(key), dict) else {}
        first = int(prev.get("first_seen") or now)
        last_emit = int(prev.get("last_emit") or 0)
        severity_changed = prev.get("severity") not in (None, item["severity"])
        should_emit = not prev or severity_changed or now - last_emit >= ALERT_REPEAT_SECONDS
        if should_emit:
            print("SHNAS_ALERT " + json.dumps({"key": key, "severity": item["severity"], "message": item["message"], "first_seen": first, "observed": now}, ensure_ascii=False, sort_keys=True))
            last_emit = now
        current[key] = {"first_seen": first, "last_seen": now, "last_emit": last_emit, "severity": item["severity"], "message": item["message"]}
    for key, prev in previous_active.items():
        if key not in current:
            print("SHNAS_ALERT_RESOLVED " + json.dumps({"key": key, "first_seen": prev.get("first_seen"), "resolved": now}, ensure_ascii=False, sort_keys=True))
    state = {"v": VERSION, "updated": now, "active": current}
    atomic_json(state_path, state, 0o600)
    return state


def compact_history(snapshot: dict[str, Any]) -> dict[str, Any]:
    return {
        "v": VERSION, "observed": snapshot["observed"], "status": snapshot["status"],
        "alerts": [{"key": a["key"], "severity": a["severity"]} for a in snapshot["alerts"]],
        "services": [{k: s.get(k) for k in ("name", "status", "health", "restart", "rss_kib", "fds", "threads")} for s in snapshot.get("services", [])],
        "filesystem": [{k: f.get(k) for k in ("device", "mount", "percent", "inode_percent", "read_only", "filesystem_errors")} for f in (snapshot.get("storage") or {}).get("filesystems", [])],
        "database": {"schema": (snapshot.get("database") or {}).get("schema"), "quick_check": (snapshot.get("database") or {}).get("quick_check")},
        "backup_states": ((snapshot.get("database") or {}).get("backups") or {}).get("states", {}),
        "snapshot_states": ((snapshot.get("database") or {}).get("snapshots") or {}).get("states", {}),
        "drill_states": ((snapshot.get("database") or {}).get("restore_drills") or {}).get("states", {}),
        "leases": (snapshot.get("database") or {}).get("leases", {}),
        "tls_days": (snapshot.get("tls") or {}).get("days_remaining"),
    }


def collect(data: Path, tls_host: str, no_docker: bool = False, no_tls: bool = False) -> dict[str, Any]:
    now = epoch()
    previous = read_json(data / ".observability" / "current.json")
    snapshot: dict[str, Any] = {
        "v": VERSION, "observed": now,
        "database": collect_database(data / ".shnas.db", now),
        "storage": collect_storage(data / ".storage-health" / "host-observation.json", now),
        "services": [] if no_docker else [collect_container(name) for name in expected_containers()],
        "tls": {"host": tls_host, "valid": True, "skipped": True, "days_remaining": None} if no_tls or not tls_host else collect_tls(tls_host, now),
    }
    snapshot["alerts"] = evaluate_alerts(snapshot, previous if isinstance(previous, dict) else None)
    snapshot["status"] = alert_status(snapshot["alerts"])
    notifications = snapshot["database"].get("notifications") if isinstance(snapshot.get("database"), dict) else {}
    snapshot["alert_delivery"] = {
        "local_journal": True,
        "external_webhook_configured": bool(isinstance(notifications, dict) and notifications.get("external_destinations", 0) > 0),
        "external_note": "existing r90 notification worker can deliver webhook events when user notification config is enabled",
    }
    return snapshot


def selftest() -> None:
    fake = {
        "observed": 2_000_000,
        "database": {
            "open": True, "quick_check": "ok",
            "snapshots": {"states": {}, "enabled_schedules": []},
            "backups": {"states": {"failed": 1}, "active_schedules": [], "latest_run": {"state": "failed", "detail": "fixture"}},
            "restore_drills": {"states": {}, "latest": None},
            "leases": {"worker_jobs_expired": 1, "notification_expired": 0, "backup_expired": 0, "upload_expired_lease": 0},
            "security": {"audit_failed_10m": 5},
        },
        "storage": {"available": True, "age_seconds": 10, "filesystems": [{"mount": "/data", "percent": 95.0, "read_only": False, "filesystem_errors": 0}], "devices": []},
        "services": [{"name": "shnas-web", "present": True, "status": "running", "health": "healthy", "restart": 2}],
        "tls": {"host": "fixture", "valid": True, "days_remaining": 6.0},
    }
    prev = {"services": [{"name": "shnas-web", "restart": 1}]}
    alerts = evaluate_alerts(fake, prev)
    keys = {a["key"] for a in alerts}
    expected = {"fs.usage:/data", "backup.latest.failed", "lease.worker_jobs_expired", "auth.failed.burst", "tls.expiry", "service.restart:shnas-web"}
    assert expected.issubset(keys), (expected - keys, keys)
    assert alert_status(alerts) == "critical"
    running = {
        **fake,
        "database": {
            **fake["database"],
            "snapshots": {"states": {}, "enabled_schedules": [{"id": "snap-running", "interval_seconds": 3600, "next_run": 2_003_000, "last_state": "running"}]},
            "backups": {"states": {"running": 1}, "active_schedules": [{"id": "backup-running", "interval_seconds": 3600, "next_run": 2_003_000, "last_state": "running"}], "latest_run": {"state": "running", "detail": ""}},
            "leases": {"worker_jobs_expired": 0, "notification_expired": 0, "backup_expired": 0, "upload_expired_lease": 0},
            "security": {"audit_failed_10m": 0},
        },
        "storage": {"available": True, "age_seconds": 10, "filesystems": [], "devices": []},
        "services": [],
        "tls": {"host": "fixture", "valid": True, "days_remaining": 90.0},
    }
    running_keys = {a["key"] for a in evaluate_alerts(running, None)}
    assert "backup.failed:backup-running" not in running_keys, running_keys
    assert "snapshot.failed:snap-running" not in running_keys, running_keys
    with tempfile.TemporaryDirectory() as td:
        root = Path(td)
        atomic_json(root / "a.json", {"ok": True})
        assert read_json(root / "a.json") == {"ok": True}
        for i in range(5):
            append_jsonl(root / "h.jsonl", {"i": i}, limit=3)
        assert len((root / "h.jsonl").read_text().splitlines()) == 3
        process_alert_state(root / "state.json", [alert("fixture", "warning", "test", "fixture")], 100)
        state = read_json(root / "state.json")
        assert state["active"]["fixture"]["first_seen"] == 100
        process_alert_state(root / "state.json", [], 200)
        assert read_json(root / "state.json")["active"] == {}
    print(json.dumps({"selftest": "ok", "alerts": len(alerts)}, sort_keys=True))


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--data-root", type=Path, default=DEFAULT_DATA_ROOT)
    parser.add_argument("--tls-host", default=DEFAULT_TLS_HOST)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--history", type=Path)
    parser.add_argument("--state", type=Path)
    parser.add_argument("--selftest", action="store_true")
    parser.add_argument("--no-docker", action="store_true")
    parser.add_argument("--no-tls", action="store_true")
    args = parser.parse_args()
    if args.selftest:
        selftest()
        return 0
    out_dir = args.data_root / ".observability"
    output = args.output or out_dir / "current.json"
    history = args.history or out_dir / "history.jsonl"
    state_path = args.state or out_dir / "alert-state.json"
    snapshot = collect(args.data_root, args.tls_host, args.no_docker, args.no_tls)
    process_alert_state(state_path, snapshot["alerts"], snapshot["observed"])
    atomic_json(output, snapshot)
    append_jsonl(history, compact_history(snapshot))
    print(json.dumps({
        "v": VERSION, "observed": snapshot["observed"], "status": snapshot["status"],
        "alerts": len(snapshot["alerts"]), "output": str(output), "history": str(history),
        "external_webhook_configured": snapshot["alert_delivery"]["external_webhook_configured"],
    }, ensure_ascii=False, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
