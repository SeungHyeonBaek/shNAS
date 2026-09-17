#!/usr/bin/env python3
"""Fail-closed isolated release health/rollback gate for shNAS.

This tool never changes production Compose state. It opens the production SQLite DB
read-only, requires the separate migration preflight to classify image-only rollback
as safe, stages the candidate on a private SQLite online-backup clone, and only
reports candidate_healthy after /api/health succeeds. If candidate health fails it
starts the supplied stable image on the same private clone and proves rollback health.

Exit codes:
  0 candidate staged healthy
  3 candidate rejected; automatic stable rollback verified healthy
  4 candidate rejected; stable rollback health failed
  5 migration preflight blocked candidate before staging
  6 schema-changing candidate rejected; restore the pre-migration DB rollback bundle
  2 other validation/runtime failure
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
import urllib.error
import urllib.request
from typing import Any


def run(argv: list[str], *, check: bool = True) -> subprocess.CompletedProcess[str]:
    p = subprocess.run(argv, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    if check and p.returncode != 0:
        detail = p.stderr.strip() or p.stdout.strip() or f"exit {p.returncode}"
        raise RuntimeError(f"command failed ({p.returncode}): {argv[0]}: {detail[:1000]}")
    return p


def image_id(image: str) -> str:
    return run(["docker", "image", "inspect", image, "-f", "{{.Id}}"] ).stdout.strip()


def default_uid_gid(image: str) -> tuple[int, int]:
    text = run([
        "docker", "run", "--rm", "--entrypoint", "sh", image,
        "-c", "printf '%s:%s' \"$(id -u)\" \"$(id -g)\"",
    ]).stdout.strip()
    a, b = text.split(":", 1)
    return int(a), int(b)


def db_state(path: pathlib.Path) -> dict[str, Any]:
    con = sqlite3.connect(f"file:{path}?mode=ro", uri=True, timeout=5)
    try:
        con.execute("PRAGMA query_only=ON")
        return {
            "quick_check": con.execute("PRAGMA quick_check").fetchone()[0],
            "schema": int(con.execute("SELECT MAX(version) FROM schema_migrations").fetchone()[0] or 0),
            "users": int(con.execute("SELECT COUNT(*) FROM users").fetchone()[0]),
        }
    finally:
        con.close()


def online_backup(src: pathlib.Path, dst: pathlib.Path) -> None:
    s = sqlite3.connect(f"file:{src}?mode=ro", uri=True, timeout=5)
    d = sqlite3.connect(dst)
    try:
        s.execute("PRAGMA query_only=ON")
        s.backup(d)
        d.commit()
    finally:
        d.close()
        s.close()
    os.chmod(dst, 0o600)


def health(port: int, timeout: float = 1.0) -> tuple[bool, dict[str, Any] | None, str]:
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/api/health", timeout=timeout) as r:
            payload = r.read(1024 * 1024)
            doc = json.loads(payload)
            ok = r.status == 200 and doc.get("status") in {"ok", "read_only"}
            return ok, doc, ""
    except Exception as exc:
        return False, None, f"{type(exc).__name__}:{str(exc)[:200]}"


def wait_health(port: int, seconds: int, container: str) -> dict[str, Any]:
    deadline = time.monotonic() + seconds
    last_error = "not-started"
    last_doc = None
    while time.monotonic() < deadline:
        p = run(["docker", "inspect", container, "-f", "{{.State.Running}}\t{{.State.ExitCode}}"], check=False)
        state = p.stdout.strip() if p.returncode == 0 else "missing"
        ok, doc, err = health(port)
        if ok:
            return {"healthy": True, "health": doc, "container_state": state, "error": ""}
        last_doc, last_error = doc, err
        if state.startswith("false") or state == "missing":
            break
        time.sleep(1)
    logs = run(["docker", "logs", "--tail", "80", container], check=False)
    return {
        "healthy": False,
        "health": last_doc,
        "container_state": run(["docker", "inspect", container, "-f", "{{.State.Status}}\t{{.State.ExitCode}}"], check=False).stdout.strip(),
        "error": last_error,
        "logs_tail": (logs.stdout + logs.stderr)[-4000:],
    }


def start_container(image: str, name: str, root: pathlib.Path, env_file: pathlib.Path, port: int) -> None:
    run([
        "docker", "run", "-d", "--name", name,
        "--read-only", "--tmpfs", "/tmp:rw,noexec,nosuid,size=64m",
        "--env-file", str(env_file),
        "-e", "NAS_ROOT=/data", "-e", "NAS_DB=/data/.shnas.db",
        "-e", "NAS_HOST=0.0.0.0", "-e", "NAS_PORT=8080",
        "-v", f"{root}:/data", "-p", f"127.0.0.1:{port}:8080",
        image,
    ])


def remove_container(name: str) -> None:
    run(["docker", "rm", "-f", name], check=False)


def sha256_file(path: pathlib.Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def write_result(path: pathlib.Path, result: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    payload = json.dumps(result, sort_keys=True, indent=2) + "\n"
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(payload)
    os.chmod(tmp, 0o644)
    os.replace(tmp, path)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--candidate-image", required=True)
    ap.add_argument("--stable-image", required=True)
    ap.add_argument("--prod-db", required=True)
    ap.add_argument("--env-file", required=True)
    ap.add_argument("--migration-preflight", required=True)
    ap.add_argument("--output", required=True)
    ap.add_argument("--port", type=int, default=18096)
    ap.add_argument("--health-seconds", type=int, default=15)
    ap.add_argument("--allow-schema-change", action="store_true", help="stage a schema-changing candidate on a private clone; rollback then requires the pre-migration DB bundle")
    args = ap.parse_args()

    if os.geteuid() != 0:
        raise SystemExit("staged-release-gate-requires-root")

    prod = pathlib.Path(args.prod_db).resolve()
    env_file = pathlib.Path(args.env_file).resolve()
    migration = pathlib.Path(args.migration_preflight).resolve()
    output = pathlib.Path(args.output).resolve()
    for p, label in [(prod, "prod-db"), (env_file, "env-file"), (migration, "migration-preflight")]:
        if not p.is_file():
            raise SystemExit(f"{label}-not-found:{p}")

    result: dict[str, Any] = {
        "format": 1,
        "candidate_image": args.candidate_image,
        "stable_image": args.stable_image,
        "candidate_image_id": image_id(args.candidate_image),
        "stable_image_id": image_id(args.stable_image),
        "production_before": db_state(prod),
    }
    work = pathlib.Path(tempfile.mkdtemp(prefix="shnas-stage-gate-", dir="/tmp"))
    os.chmod(work, 0o700)
    clone = work / ".shnas.db"
    candidate_name = f"shnas-stage-candidate-{os.getpid()}"
    stable_name = f"shnas-stage-stable-{os.getpid()}"
    try:
        migration_out = work / "migration.json"
        migration_argv = [
            "python3", str(migration),
            "--image", args.candidate_image,
            "--prod-db", str(prod),
            "--env-file", str(env_file),
            "--output", str(migration_out),
        ]
        if args.allow_schema_change:
            migration_argv.append("--allow-schema-change")
        mp = run(migration_argv, check=False)
        result["migration_exit_code"] = mp.returncode
        if migration_out.exists():
            result["migration"] = json.loads(migration_out.read_text())
        migration_result = result.get("migration", {})
        schema_changed = bool(migration_result.get("schema_changed"))
        result["schema_change_allowed"] = bool(args.allow_schema_change)
        result["rollback_mode"] = "database_restore" if schema_changed else "image"
        if mp.returncode != 0 or (schema_changed and not args.allow_schema_change):
            result.update({"state": "blocked_by_migration_preflight", "promotion_allowed": False})
            write_result(output, result)
            return 5

        online_backup(prod, clone)
        if db_state(clone) != result["production_before"]:
            raise RuntimeError("stage-clone-does-not-match-production")
        uid, gid = default_uid_gid(args.stable_image)
        os.chown(work, uid, gid)
        for child in work.iterdir():
            os.chown(child, uid, gid)
        os.chmod(clone, 0o600)

        start_container(args.candidate_image, candidate_name, work, env_file, args.port)
        candidate_health = wait_health(args.port, args.health_seconds, candidate_name)
        result["candidate_health"] = candidate_health
        remove_container(candidate_name)
        if candidate_health["healthy"]:
            result.update({
                "state": "candidate_healthy",
                "promotion_allowed": True,
                "stage_db_after": db_state(clone),
                "rollback_requires_db_bundle": schema_changed,
            })
            write_result(output, result)
            return 0

        result["stage_db_after"] = db_state(clone)
        if schema_changed:
            result.update({"state": "candidate_rejected_db_restore_required", "promotion_allowed": False, "rollback_requires_db_bundle": True})
            write_result(output, result)
            return 6

        # Failed unchanged-schema candidate: prove the supplied stable image can
        # recover the exact same private clone before calling rollback verified.
        start_container(args.stable_image, stable_name, work, env_file, args.port)
        stable_health = wait_health(args.port, args.health_seconds, stable_name)
        result["stable_rollback_health"] = stable_health
        result["stage_db_after"] = db_state(clone)
        if stable_health["healthy"]:
            result.update({"state": "candidate_rejected_rollback_ok", "promotion_allowed": False})
            write_result(output, result)
            return 3
        result.update({"state": "candidate_rejected_rollback_failed", "promotion_allowed": False})
        write_result(output, result)
        return 4
    except Exception as exc:
        result.update({"state": "error", "promotion_allowed": False, "error": f"{type(exc).__name__}:{str(exc)[:1000]}"})
        write_result(output, result)
        return 2
    finally:
        remove_container(candidate_name)
        remove_container(stable_name)
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
