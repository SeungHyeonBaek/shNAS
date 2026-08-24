#!/usr/bin/env python3
"""Validate shNAS Phase-2 automatic snapshot soak state without mutating data."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import sqlite3
import stat
import subprocess
import time
from typing import Any


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        while True:
            chunk = handle.read(1024 * 1024)
            if not chunk:
                break
            digest.update(chunk)
    return digest.hexdigest()


def safe_rel(value: str) -> bool:
    if not value or "\\" in value:
        return False
    path = PurePosixPath(value)
    return not path.is_absolute() and all(part not in ("", ".", "..") for part in path.parts)


def scan_tree(root: Path) -> tuple[set[str], set[str], list[str]]:
    files: set[str] = set()
    directories: set[str] = set()
    errors: list[str] = []
    for current, dirnames, filenames in os.walk(root, topdown=True, followlinks=False):
        current_path = Path(current)
        for name in list(dirnames):
            path = current_path / name
            rel = path.relative_to(root).as_posix()
            try:
                meta = path.lstat()
            except OSError as exc:
                errors.append(f"lstat:{rel}:{exc}")
                dirnames.remove(name)
                continue
            if stat.S_ISLNK(meta.st_mode):
                errors.append(f"symlink:{rel}")
                dirnames.remove(name)
                continue
            if not stat.S_ISDIR(meta.st_mode):
                errors.append(f"non-directory:{rel}")
                dirnames.remove(name)
                continue
            directories.add(rel)
        for name in filenames:
            path = current_path / name
            rel = path.relative_to(root).as_posix()
            try:
                meta = path.lstat()
            except OSError as exc:
                errors.append(f"lstat:{rel}:{exc}")
                continue
            if stat.S_ISLNK(meta.st_mode):
                errors.append(f"symlink:{rel}")
            elif stat.S_ISREG(meta.st_mode):
                files.add(rel)
            else:
                errors.append(f"non-file:{rel}")
    return files, directories, errors


def read_manifest(snapshot_root: Path, manifests_root: Path, storage: str) -> tuple[dict[str, Any] | None, str]:
    sidecar = manifests_root / f"{storage}.json"
    if sidecar.is_file() and not sidecar.is_symlink():
        try:
            return json.loads(sidecar.read_text()), "sidecar"
        except Exception:
            return None, "invalid-sidecar"
    legacy = snapshot_root / storage / ".shnas-snapshot.json"
    if legacy.is_file() and not legacy.is_symlink():
        try:
            return json.loads(legacy.read_text()), "legacy"
        except Exception:
            return None, "invalid-legacy"
    return None, "missing"


def verify_v2(snapshot_root: Path, manifests_root: Path, storage: str) -> list[str]:
    errors: list[str] = []
    tree = snapshot_root / storage
    try:
        meta = tree.lstat()
    except OSError as exc:
        return [f"snapshot-missing:{storage}:{exc}"]
    if stat.S_ISLNK(meta.st_mode) or not stat.S_ISDIR(meta.st_mode):
        return [f"snapshot-unsafe-root:{storage}"]

    manifest, kind = read_manifest(snapshot_root, manifests_root, storage)
    if manifest is None:
        return [f"manifest-{kind}:{storage}"]
    if kind == "legacy":
        return []
    if manifest.get("version") != 2 or manifest.get("directories_complete") is not True:
        return [f"manifest-not-v2-complete:{storage}"]

    expected_files = manifest.get("files")
    expected_dirs = manifest.get("directories")
    if not isinstance(expected_files, dict) or not isinstance(expected_dirs, dict):
        return [f"manifest-shape:{storage}"]

    actual_files, actual_dirs, scan_errors = scan_tree(tree)
    errors.extend(f"{storage}:{item}" for item in scan_errors)
    expected_file_names = set(expected_files)
    expected_dir_names = set(expected_dirs)
    for rel in sorted(expected_file_names | expected_dir_names):
        if not safe_rel(rel):
            errors.append(f"unsafe-manifest-path:{storage}:{rel}")
    for rel in sorted(expected_file_names - actual_files):
        errors.append(f"missing-file:{storage}:{rel}")
    for rel in sorted(actual_files - expected_file_names):
        errors.append(f"extra-file:{storage}:{rel}")
    for rel in sorted(expected_dir_names - actual_dirs):
        errors.append(f"missing-directory:{storage}:{rel}")
    for rel in sorted(actual_dirs - expected_dir_names):
        errors.append(f"extra-directory:{storage}:{rel}")

    for rel, signature in sorted(expected_files.items()):
        if rel not in actual_files or not isinstance(signature, dict):
            continue
        path = tree / rel
        meta = path.lstat()
        expected_mode = signature.get("mode")
        expected_size = signature.get("size")
        expected_hash = signature.get("sha256")
        if stat.S_IMODE(meta.st_mode) != expected_mode:
            errors.append(f"file-mode:{storage}:{rel}")
        if meta.st_size != expected_size:
            errors.append(f"file-size:{storage}:{rel}")
        if not isinstance(expected_hash, str) or sha256_file(path) != expected_hash:
            errors.append(f"file-hash:{storage}:{rel}")

    for rel, expected_mode in sorted(expected_dirs.items()):
        if rel not in actual_dirs:
            continue
        meta = (tree / rel).lstat()
        if stat.S_IMODE(meta.st_mode) != expected_mode:
            errors.append(f"directory-mode:{storage}:{rel}")
    return errors


def docker_state(expected_image: str | None, expected_image_id: str | None) -> tuple[dict[str, Any], list[str]]:
    result: dict[str, Any] = {}
    errors: list[str] = []
    try:
        proc = subprocess.run(
            ["docker", "inspect", "shnas-web", "shnas-maintenance-controller"],
            check=True,
            capture_output=True,
            text=True,
        )
        rows = json.loads(proc.stdout)
    except Exception as exc:
        return {}, [f"docker-inspect:{exc}"]
    for row in rows:
        name = row.get("Name", "").lstrip("/")
        state = row.get("State") or {}
        image = (row.get("Config") or {}).get("Image")
        image_id = row.get("Image")
        health = (state.get("Health") or {}).get("Status")
        item = {
            "image": image,
            "image_id": image_id,
            "status": state.get("Status"),
            "restart_count": row.get("RestartCount", 0),
            "health": health,
            "started_at": state.get("StartedAt"),
        }
        result[name] = item
        if item["status"] != "running":
            errors.append(f"container-not-running:{name}")
        if item["restart_count"] != 0:
            errors.append(f"container-restarted:{name}:{item['restart_count']}")
        if name == "shnas-web" and item["health"] != "healthy":
            errors.append(f"web-not-healthy:{item['health']}")
        if expected_image and image != expected_image:
            errors.append(f"unexpected-image:{name}:{image}")
        if expected_image_id and image_id != expected_image_id:
            errors.append(f"unexpected-image-id:{name}:{image_id}")
    return result, errors


def du_bytes(path: Path) -> int | None:
    try:
        proc = subprocess.run(["du", "-s", "-B1", str(path)], check=True, capture_output=True, text=True)
        return int(proc.stdout.split()[0])
    except Exception:
        return None


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", required=True, type=Path, help="shNAS NAS_ROOT on the host")
    parser.add_argument("--marker", type=Path, default=None)
    parser.add_argument("--min-hours", type=float, default=24.0)
    parser.add_argument("--grace-seconds", type=int, default=120)
    args = parser.parse_args()

    root = args.root.resolve()
    marker_path = args.marker or root / ".snapshots" / ".phase2-soak.json"
    errors: list[str] = []
    warnings: list[str] = []
    try:
        marker = json.loads(marker_path.read_text())
    except Exception as exc:
        print(json.dumps({"status": "fail", "errors": [f"marker:{exc}"]}, indent=2))
        return 2

    schedule_id = marker.get("schedule_id")
    owner_id = marker.get("owner_id")
    scope = marker.get("scope")
    start_epoch = int(marker.get("start_epoch", 0))
    expected_image = marker.get("expected_image")
    expected_image_id = marker.get("expected_image_id")
    if not schedule_id or not owner_id or not scope or start_epoch <= 0:
        errors.append("marker-invalid")

    db_path = root / ".shnas.db"
    now = int(time.time())
    conn = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True, timeout=30)
    conn.row_factory = sqlite3.Row
    schedule = conn.execute(
        "SELECT id,owner_id,scope,interval_seconds,keep_count,enabled,last_run,last_state,next_run,created "
        "FROM snapshot_schedules WHERE id=?",
        (schedule_id,),
    ).fetchone()
    if schedule is None:
        errors.append("schedule-missing")
        schedule_dict: dict[str, Any] = {}
        interval = 3600
        keep = 0
    else:
        schedule_dict = dict(schedule)
        interval = int(schedule["interval_seconds"])
        keep = int(schedule["keep_count"])
        if schedule["owner_id"] != owner_id or schedule["scope"] != scope:
            errors.append("schedule-owner-scope-mismatch")
        if int(schedule["enabled"]) != 1:
            errors.append("schedule-disabled")
        if schedule["last_state"] != "succeeded":
            errors.append(f"schedule-last-state:{schedule['last_state']}")
        if int(schedule["last_run"] or 0) < start_epoch:
            errors.append("schedule-never-ran-since-marker")
        if now - int(schedule["last_run"] or 0) > interval + args.grace_seconds:
            errors.append("schedule-last-run-stale")
        if int(schedule["next_run"]) < int(schedule["last_run"]):
            errors.append("schedule-next-run-regressed")

    rows = conn.execute(
        "SELECT id,label,storage,state,created,files,bytes FROM snapshots "
        "WHERE owner_id=? AND scope=? ORDER BY created,id",
        (owner_id, scope),
    ).fetchall()
    snapshots = [dict(row) for row in rows]
    failed_rows = [row["id"] for row in rows if row["state"] == "failed" and int(row["created"]) >= start_epoch]
    if failed_rows:
        errors.append("failed-snapshot-rows:" + ",".join(failed_rows))
    ready_rows = [row for row in rows if row["state"] == "ready"]
    auto_ready = [row for row in ready_rows if str(row["label"]).startswith("auto ")]
    if keep and len(auto_ready) > keep:
        errors.append(f"retention-exceeded:{len(auto_ready)}>{keep}")

    audit_times = [
        int(row[0])
        for row in conn.execute(
            "SELECT created FROM audit_log WHERE actor_id=? AND action='snapshot.created' AND created>=? ORDER BY created,id",
            (owner_id, start_epoch),
        ).fetchall()
    ]
    if not audit_times:
        errors.append("no-snapshot-created-audit")
    else:
        if audit_times[0] - start_epoch > args.grace_seconds:
            errors.append("first-audit-too-late")
        for left, right in zip(audit_times, audit_times[1:]):
            if right - left > interval + args.grace_seconds:
                errors.append(f"snapshot-gap:{left}->{right}:{right-left}s")

    snapshot_root = root / ".snapshots"
    manifests_root = snapshot_root / ".manifests"
    ready_storage = {str(row["storage"]) for row in ready_rows}
    actual_storage = {
        item.name
        for item in snapshot_root.iterdir()
        if not item.name.startswith(".") and item.is_dir() and not item.is_symlink()
    }
    orphan_storage = sorted(actual_storage - ready_storage)
    missing_storage = sorted(ready_storage - actual_storage)
    if orphan_storage:
        errors.append("orphan-storage:" + ",".join(orphan_storage))
    if missing_storage:
        errors.append("missing-storage:" + ",".join(missing_storage))

    manifest_names: set[str] = set()
    if manifests_root.exists():
        if manifests_root.is_symlink() or not manifests_root.is_dir():
            errors.append("manifest-root-unsafe")
        else:
            manifest_names = {item.stem for item in manifests_root.glob("*.json") if item.is_file() and not item.is_symlink()}
    orphan_manifests = sorted(manifest_names - ready_storage)
    if orphan_manifests:
        errors.append("orphan-manifests:" + ",".join(orphan_manifests))

    integrity_errors: list[str] = []
    legacy: list[str] = []
    for row in ready_rows:
        storage = str(row["storage"])
        manifest, kind = read_manifest(snapshot_root, manifests_root, storage)
        if kind == "legacy":
            legacy.append(storage)
            continue
        integrity_errors.extend(verify_v2(snapshot_root, manifests_root, storage))
    if legacy:
        warnings.append("legacy-snapshots:" + ",".join(legacy))
    errors.extend(integrity_errors)

    pending_journals: list[str] = []
    for dirname in (".restore-journals", ".path-restore-journals"):
        directory = snapshot_root / dirname
        if directory.exists():
            pending_journals.extend(f"{dirname}/{item.name}" for item in directory.glob("*.json"))
    if pending_journals:
        errors.append("pending-restore-journals:" + ",".join(sorted(pending_journals)))

    runtime, runtime_errors = docker_state(expected_image, expected_image_id)
    errors.extend(runtime_errors)

    elapsed = max(0, now - start_epoch)
    required = int(args.min_hours * 3600)
    expected_min_audits = max(1, elapsed // max(interval, 1))
    if elapsed >= required and len(audit_times) < expected_min_audits:
        errors.append(f"too-few-audits:{len(audit_times)}<{expected_min_audits}")

    status = "fail" if errors else ("pass" if elapsed >= required else "pending")
    result = {
        "status": status,
        "now": now,
        "start_epoch": start_epoch,
        "elapsed_seconds": elapsed,
        "required_seconds": required,
        "remaining_seconds": max(0, required - elapsed),
        "schedule": schedule_dict,
        "snapshot_rows": len(snapshots),
        "ready_snapshot_rows": len(ready_rows),
        "auto_ready_rows": len(auto_ready),
        "snapshot_created_audits_since_start": len(audit_times),
        "audit_times": audit_times,
        "snapshot_disk_bytes": du_bytes(snapshot_root),
        "orphan_storage": orphan_storage,
        "missing_storage": missing_storage,
        "orphan_manifests": orphan_manifests,
        "pending_journals": pending_journals,
        "integrity_error_count": len(integrity_errors),
        "runtime": runtime,
        "warnings": warnings,
        "errors": errors,
    }
    print(json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True))
    return 0 if status in ("pending", "pass") else 2


if __name__ == "__main__":
    raise SystemExit(main())
