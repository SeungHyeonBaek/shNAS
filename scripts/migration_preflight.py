#!/usr/bin/env python3
"""Isolated shNAS candidate migration preflight.

Copies production SQLite with the SQLite Backup API, runs the candidate twice against
that private clone, verifies idempotency/integrity/users, and fail-closes automatic
rollback when the candidate changes schema unless explicitly allowed.

The production DB is opened read-only and never mounted into the candidate.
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
from typing import Any


def run(argv: list[str], *, check: bool = True) -> subprocess.CompletedProcess[str]:
    p = subprocess.run(argv, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    if check and p.returncode != 0:
        msg = p.stderr.strip() or p.stdout.strip() or f"exit {p.returncode}"
        raise RuntimeError(f"command failed ({p.returncode}): {argv[0]}: {msg[:1000]}")
    return p


def db_state(path: pathlib.Path) -> dict[str, Any]:
    con = sqlite3.connect(f"file:{path}?mode=ro", uri=True, timeout=5)
    try:
        con.execute("PRAGMA query_only=ON")
        quick = con.execute("PRAGMA quick_check").fetchone()[0]
        schema = con.execute("SELECT MAX(version) FROM schema_migrations").fetchone()[0]
        users = con.execute("SELECT COUNT(*) FROM users").fetchone()[0]
        return {"quick_check": quick, "schema": int(schema or 0), "users": int(users)}
    finally:
        con.close()


def online_backup(src: pathlib.Path, dst: pathlib.Path) -> None:
    src_con = sqlite3.connect(f"file:{src}?mode=ro", uri=True, timeout=5)
    dst_con = sqlite3.connect(dst)
    try:
        src_con.execute("PRAGMA query_only=ON")
        src_con.backup(dst_con)
        dst_con.execute("PRAGMA wal_checkpoint(TRUNCATE)")
        dst_con.commit()
    finally:
        dst_con.close()
        src_con.close()
    os.chmod(dst, 0o600)


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--image", required=True)
    ap.add_argument("--prod-db", required=True)
    ap.add_argument("--output", required=True)
    ap.add_argument("--work-root", default="/tmp")
    ap.add_argument("--env-file")
    ap.add_argument("--allow-schema-change", action="store_true")
    args = ap.parse_args()

    if os.geteuid() != 0:
        raise SystemExit("migration-preflight-requires-root: run with sudo so the production DB can be opened read-only")

    prod = pathlib.Path(args.prod_db).resolve()
    out = pathlib.Path(args.output).resolve()
    work_root = pathlib.Path(args.work_root).resolve()
    env_file = pathlib.Path(args.env_file).resolve() if args.env_file else None
    if not prod.is_file():
        raise SystemExit(f"production-db-not-found:{prod}")
    if env_file is not None and not env_file.is_file():
        raise SystemExit(f"env-file-not-found:{env_file}")
    work_root.mkdir(parents=True, exist_ok=True)

    issues: list[str] = []
    temp = pathlib.Path(tempfile.mkdtemp(prefix="shnas-migration-preflight-", dir=work_root))
    os.chmod(temp, 0o700)
    clone = temp / ".shnas.db"
    result: dict[str, Any] = {
        "format": 1,
        "image": args.image,
        "production_db": str(prod),
        "env_file": str(env_file) if env_file else None,
        "clone_retained": False,
    }
    try:
        before = db_state(prod)
        if before["quick_check"] != "ok":
            issues.append(f"production-quick-check:{before['quick_check']}")
        online_backup(prod, clone)
        clone_before = db_state(clone)
        if clone_before != before:
            issues.append(f"clone-mismatch-before:{clone_before}!={before}")

        inspect = run(["docker", "image", "inspect", args.image, "-f", "{{.Id}}\t{{.Config.User}}"])
        parts = inspect.stdout.strip().split("\t", 1)
        image_id = parts[0]
        image_user = parts[1] if len(parts) > 1 else ""
        bin_sha = run([
            "docker", "run", "--rm", "--entrypoint", "sha256sum", args.image, "/usr/local/bin/shnas"
        ]).stdout.split()[0]
        uidgid_text = run([
            "docker", "run", "--rm", "--entrypoint", "sh", args.image,
            "-c", "printf '%s:%s' \"$(id -u)\" \"$(id -g)\"",
        ]).stdout.strip()
        uid_text, gid_text = uidgid_text.split(":", 1)
        candidate_uid, candidate_gid = int(uid_text), int(gid_text)
        os.chown(temp, candidate_uid, candidate_gid)
        for child in temp.iterdir():
            os.chown(child, candidate_uid, candidate_gid)
        os.chmod(clone, 0o600)

        states = []
        runs = []
        for attempt in (1, 2):
            docker_argv = ["docker", "run", "--rm"]
            if env_file is not None:
                docker_argv += ["--env-file", str(env_file)]
            docker_argv += [
                "-e", "NAS_ROOT=/data",
                "-e", "NAS_DB=/data/.shnas.db",
                "-v", f"{temp}:/data",
                args.image,
                "shnas", "storage-health",
            ]
            p = run(docker_argv, check=False)
            runs.append({
                "attempt": attempt,
                "exit_code": p.returncode,
                "stdout_bytes": len(p.stdout.encode()),
                "stdout_sha256": hashlib.sha256(p.stdout.encode()).hexdigest(),
                "stderr_bytes": len(p.stderr.encode()),
                "stderr_sha256": hashlib.sha256(p.stderr.encode()).hexdigest(),
            })
            if p.returncode != 0:
                issues.append(f"candidate-run-{attempt}-exit:{p.returncode}")
                break
            state = db_state(clone)
            states.append(state)
            if state["quick_check"] != "ok":
                issues.append(f"clone-quick-check-{attempt}:{state['quick_check']}")
            if state["users"] != before["users"]:
                issues.append(f"users-changed-{attempt}:{before['users']}->{state['users']}")

        after = db_state(clone)
        schema_changed = after["schema"] != before["schema"]
        if after["schema"] < before["schema"]:
            issues.append(f"schema-regressed:{before['schema']}->{after['schema']}")
        if schema_changed and not args.allow_schema_change:
            issues.append(
                f"automatic-rollback-blocked-schema-change:{before['schema']}->{after['schema']}"
            )
        if len(states) == 2 and states[0] != states[1]:
            issues.append(f"non-idempotent-second-run:{states[0]}!={states[1]}")

        result.update({
            "image_id": image_id,
            "image_config_user": image_user,
            "candidate_uid": candidate_uid,
            "candidate_gid": candidate_gid,
            "binary_sha256": bin_sha,
            "production_before": before,
            "clone_before": clone_before,
            "runs": runs,
            "clone_after": after,
            "clone_sha256_after": sha256_file(clone),
            "schema_changed": schema_changed,
            "automatic_image_rollback_safe": not schema_changed,
            "issues": issues,
            "state": "pass" if not issues else "fail",
        })
    except Exception as exc:
        issues.append(f"exception:{type(exc).__name__}:{str(exc)[:500]}")
        result.update({"issues": issues, "state": "fail"})
    finally:
        out.parent.mkdir(parents=True, exist_ok=True)
        payload = json.dumps(result, sort_keys=True, indent=2) + "\n"
        tmpout = out.with_name(out.name + ".tmp")
        tmpout.write_text(payload)
        os.chmod(tmpout, 0o644)
        os.replace(tmpout, out)
        shutil.rmtree(temp, ignore_errors=True)

    print(json.dumps(result, sort_keys=True, indent=2))
    return 0 if result.get("state") == "pass" else 2


if __name__ == "__main__":
    raise SystemExit(main())
