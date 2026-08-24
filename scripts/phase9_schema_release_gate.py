#!/usr/bin/env python3
"""Isolated schema-changing release/rollback gate for shNAS Phase 9.

Production SQLite is opened read-only and copied with SQLite Backup API. The exact
migration image upgrades only a private clone to the required schema. A separate
health image may then be staged on that migrated clone, allowing a synthetic
post-migration health failure to be tested. Rollback is proven by starting the
previous stable image on a fresh copy of the pre-migration DB backup.

No production Compose service or production DB is mutated.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import pathlib
import shutil
import sqlite3
import subprocess
import tempfile
import time
import urllib.request
from typing import Any


def run(argv: list[str], check: bool = True) -> subprocess.CompletedProcess[str]:
    p = subprocess.run(argv, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    if check and p.returncode != 0:
        msg = p.stderr.strip() or p.stdout.strip() or f"exit {p.returncode}"
        raise RuntimeError(f"command failed ({p.returncode}): {argv[0]}: {msg[:1200]}")
    return p


def db_state(path: pathlib.Path) -> dict[str, Any]:
    c = sqlite3.connect(f"file:{path}?mode=ro", uri=True, timeout=5)
    try:
        c.execute("PRAGMA query_only=ON")
        return {
            "quick_check": c.execute("PRAGMA quick_check").fetchone()[0],
            "schema": int(c.execute("SELECT COALESCE(MAX(version),0) FROM schema_migrations").fetchone()[0]),
            "users": int(c.execute("SELECT COUNT(*) FROM users").fetchone()[0]),
        }
    finally:
        c.close()


def online_backup(src: pathlib.Path, dst: pathlib.Path) -> None:
    s = sqlite3.connect(f"file:{src}?mode=ro", uri=True, timeout=5)
    d = sqlite3.connect(dst)
    try:
        s.execute("PRAGMA query_only=ON")
        s.backup(d)
        d.commit()
    finally:
        d.close(); s.close()
    os.chmod(dst, 0o600)


def copy_db(src: pathlib.Path, dst: pathlib.Path) -> None:
    # Source is a quiescent private online-backup file, not a live production DB.
    shutil.copy2(src, dst)
    os.chmod(dst, 0o600)


def image_id(image: str) -> str:
    return run(["docker", "image", "inspect", image, "-f", "{{.Id}}"]).stdout.strip()


def image_uid_gid(image: str) -> tuple[int, int]:
    out = run(["docker", "run", "--rm", "--entrypoint", "sh", image,
               "-c", "printf '%s:%s' \"$(id -u)\" \"$(id -g)\""]).stdout.strip()
    a, b = out.split(":", 1)
    return int(a), int(b)


def normalize_root(root: pathlib.Path, uid: int, gid: int) -> None:
    os.chown(root, uid, gid)
    os.chmod(root, 0o700)
    for p in root.iterdir():
        os.chown(p, uid, gid)
        if p.name == ".shnas.db":
            os.chmod(p, 0o600)


def start_server(image: str, name: str, root: pathlib.Path, env_file: pathlib.Path, port: int) -> None:
    run([
        "docker", "run", "-d", "--name", name,
        "--read-only", "--tmpfs", "/tmp:rw,noexec,nosuid,size=64m",
        "--env-file", str(env_file),
        "-e", "NAS_ROOT=/data", "-e", "NAS_DB=/data/.shnas.db",
        "-e", "NAS_HOST=0.0.0.0", "-e", "NAS_PORT=8080",
        "-v", f"{root}:/data", "-p", f"127.0.0.1:{port}:8080",
        image,
    ])


def rm_container(name: str) -> None:
    run(["docker", "rm", "-f", name], check=False)


def wait_health(name: str, port: int, seconds: int) -> dict[str, Any]:
    deadline = time.monotonic() + seconds
    last = "not-ready"
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/api/health", timeout=1.0) as r:
                doc = json.loads(r.read(1024 * 1024))
                if r.status == 200 and doc.get("status") in {"ok", "read_only"}:
                    return {"healthy": True, "health": doc, "error": ""}
                last = f"http:{r.status}:{doc.get('status')}"
        except Exception as exc:
            last = f"{type(exc).__name__}:{str(exc)[:180]}"
        state = run(["docker", "inspect", name, "-f", "{{.State.Running}}\t{{.State.ExitCode}}"], check=False)
        if state.returncode != 0 or state.stdout.startswith("false"):
            break
        time.sleep(1)
    logs = run(["docker", "logs", "--tail", "80", name], check=False)
    return {
        "healthy": False,
        "error": last,
        "container_state": run(["docker", "inspect", name, "-f", "{{.State.Status}}\t{{.State.ExitCode}}"], check=False).stdout.strip(),
        "logs_sha256": hashlib.sha256((logs.stdout + logs.stderr).encode()).hexdigest(),
        "logs_bytes": len((logs.stdout + logs.stderr).encode()),
    }


def migrate(image: str, root: pathlib.Path, env_file: pathlib.Path) -> dict[str, Any]:
    p = run([
        "docker", "run", "--rm", "--env-file", str(env_file),
        "-e", "NAS_ROOT=/data", "-e", "NAS_DB=/data/.shnas.db",
        "-v", f"{root}:/data", image, "shnas", "storage-health",
    ], check=False)
    return {
        "exit_code": p.returncode,
        "stdout_sha256": hashlib.sha256(p.stdout.encode()).hexdigest(),
        "stderr_sha256": hashlib.sha256(p.stderr.encode()).hexdigest(),
        "stdout_bytes": len(p.stdout.encode()),
        "stderr_bytes": len(p.stderr.encode()),
    }


def write(path: pathlib.Path, obj: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(obj, sort_keys=True, indent=2) + "\n")
    os.chmod(tmp, 0o644)
    os.replace(tmp, path)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--migration-image", required=True)
    ap.add_argument("--health-image")
    ap.add_argument("--stable-image", required=True)
    ap.add_argument("--prod-db", required=True)
    ap.add_argument("--env-file", required=True)
    ap.add_argument("--target-schema", required=True, type=int)
    ap.add_argument("--output", required=True)
    ap.add_argument("--port", type=int, default=18099)
    ap.add_argument("--health-seconds", type=int, default=15)
    args = ap.parse_args()
    if os.geteuid() != 0:
        raise SystemExit("phase9-schema-release-gate-requires-root")

    prod = pathlib.Path(args.prod_db).resolve()
    envf = pathlib.Path(args.env_file).resolve()
    out = pathlib.Path(args.output).resolve()
    health_image = args.health_image or args.migration_image
    result: dict[str, Any] = {
        "format": 1,
        "migration_image": args.migration_image,
        "migration_image_id": image_id(args.migration_image),
        "health_image": health_image,
        "health_image_id": image_id(health_image),
        "stable_image": args.stable_image,
        "stable_image_id": image_id(args.stable_image),
        "target_schema": args.target_schema,
        "production_before": db_state(prod),
        "promotion_allowed": False,
    }
    work = pathlib.Path(tempfile.mkdtemp(prefix="shnas-phase9-schema-gate-", dir="/tmp"))
    pre = work / "pre"
    migrated = work / "migrated"
    rollback = work / "rollback"
    for d in (pre, migrated, rollback):
        d.mkdir(mode=0o700)
    cand_name = f"shnas-p9-cand-{os.getpid()}"
    stable_name = f"shnas-p9-stable-{os.getpid()}"
    try:
        online_backup(prod, pre / ".shnas.db")
        result["pre_migration"] = db_state(pre / ".shnas.db")
        copy_db(pre / ".shnas.db", migrated / ".shnas.db")
        uid, gid = image_uid_gid(args.migration_image)
        normalize_root(migrated, uid, gid)
        first = migrate(args.migration_image, migrated, envf)
        second = migrate(args.migration_image, migrated, envf) if first["exit_code"] == 0 else None
        result["migration_runs"] = [x for x in (first, second) if x is not None]
        if first["exit_code"] != 0 or second is None or second["exit_code"] != 0:
            result["state"] = "migration_failed"
            write(out, result); return 2
        after = db_state(migrated / ".shnas.db")
        result["migrated"] = after
        if after["quick_check"] != "ok" or after["users"] != result["pre_migration"]["users"] or after["schema"] != args.target_schema:
            result["state"] = "migration_contract_failed"
            write(out, result); return 2

        start_server(health_image, cand_name, migrated, envf, args.port)
        h = wait_health(cand_name, args.port, args.health_seconds)
        result["candidate_health"] = h
        rm_container(cand_name)
        if h["healthy"]:
            result["state"] = "candidate_healthy_schema_migrated"
            result["promotion_allowed"] = True
            # Even a healthy schema-changing candidate must prove the declared DB rollback bundle.
        else:
            result["state"] = "candidate_health_failed_rollback_required"

        # Rollback drill always uses a fresh copy of the frozen pre-migration private DB.
        copy_db(pre / ".shnas.db", rollback / ".shnas.db")
        suid, sgid = image_uid_gid(args.stable_image)
        normalize_root(rollback, suid, sgid)
        start_server(args.stable_image, stable_name, rollback, envf, args.port)
        rh = wait_health(stable_name, args.port, args.health_seconds)
        result["rollback_health"] = rh
        result["rollback_db"] = db_state(rollback / ".shnas.db")
        if not rh["healthy"] or result["rollback_db"] != result["pre_migration"]:
            result["promotion_allowed"] = False
            result["state"] = "rollback_drill_failed"
            write(out, result); return 4
        if not h["healthy"]:
            result["promotion_allowed"] = False
            result["state"] = "candidate_rejected_db_rollback_ok"
            write(out, result); return 3
        result["state"] = "candidate_healthy_db_rollback_proven"
        write(out, result); return 0
    except Exception as exc:
        result.update({"state": "error", "promotion_allowed": False, "error": f"{type(exc).__name__}:{str(exc)[:1200]}"})
        write(out, result); return 2
    finally:
        rm_container(cand_name); rm_container(stable_name)
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
