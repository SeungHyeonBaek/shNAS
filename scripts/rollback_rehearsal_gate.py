#!/usr/bin/env python3
"""shNAS schema54 rollback bundle capture and restore rehearsal.

Promotion of a schema-advancing candidate is only safe if the operator can get
back to the previous release. Once a production database has migrated past
schema 54, re-deploying the r144 image is NOT a valid rollback: r144 refuses to
open a schema61 database. The database must be restored first.

This gate proves that path end to end without touching production:

  1. Capture a consistent schema54 bundle from production using the SQLite
     Backup API (production is opened read-only and never mounted anywhere).
  2. Clone the bundle into a disposable data root and migrate it forward with
     the candidate image, so the clone is genuinely at the post-promotion schema.
  3. Confirm the stable image REFUSES the migrated clone. If it silently
     accepted a future schema that would be a correctness bug, and the whole
     premise of the rollback procedure would be wrong.
  4. Restore the captured bundle over the migrated clone and boot the stable
     image against it, asserting the HTTP health endpoint returns healthy and
     the user rows survived.

Everything runs on a loopback-only published port against a private temp root.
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
        msg = p.stderr.strip() or p.stdout.strip() or f"exit {p.returncode}"
        raise RuntimeError(f"command failed ({p.returncode}): {argv[0]}: {msg[:1000]}")
    return p


def db_state(path: pathlib.Path) -> dict[str, Any]:
    con = sqlite3.connect(f"file:{path}?mode=ro", uri=True, timeout=5)
    try:
        con.execute("PRAGMA query_only=ON")
        return {
            "quick_check": con.execute("PRAGMA quick_check").fetchone()[0],
            "foreign_key_issues": sum(1 for _ in con.execute("PRAGMA foreign_key_check")),
            "schema": int(con.execute("SELECT MAX(version) FROM schema_migrations").fetchone()[0] or 0),
            "users": int(con.execute("SELECT COUNT(*) FROM users").fetchone()[0]),
        }
    finally:
        con.close()


def online_backup(src: pathlib.Path, dst: pathlib.Path) -> None:
    """Consistent copy of a live WAL database without pausing writers."""
    s = sqlite3.connect(f"file:{src}?mode=ro", uri=True, timeout=10)
    d = sqlite3.connect(dst)
    try:
        s.execute("PRAGMA query_only=ON")
        s.backup(d)
        d.commit()
    finally:
        d.close()
        s.close()
    os.chmod(dst, 0o600)


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def image_id(image: str) -> str:
    return run(["docker", "image", "inspect", image, "-f", "{{.Id}}"]).stdout.strip()


def image_uid_gid(image: str) -> tuple[int, int]:
    text = run([
        "docker", "run", "--rm", "--entrypoint", "sh", image,
        "-c", "printf '%s:%s' \"$(id -u)\" \"$(id -g)\"",
    ]).stdout.strip()
    a, b = text.split(":", 1)
    return int(a), int(b)


def own_tree(root: pathlib.Path, uid: int, gid: int) -> None:
    os.chown(root, uid, gid)
    for dirpath, dirnames, filenames in os.walk(root):
        for name in dirnames + filenames:
            target = pathlib.Path(dirpath) / name
            if not target.is_symlink():
                os.chown(target, uid, gid)


def health(port: int, timeout: float = 1.0) -> tuple[bool, dict[str, Any] | None, str]:
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/api/health", timeout=timeout) as r:
            doc = json.loads(r.read(1024 * 1024))
            return (r.status == 200 and doc.get("status") in {"ok", "read_only"}), doc, ""
    except Exception as exc:  # noqa: BLE001 - report any failure verbatim
        return False, None, f"{type(exc).__name__}:{str(exc)[:200]}"


def wait_health(port: int, seconds: int, container: str) -> dict[str, Any]:
    deadline = time.monotonic() + seconds
    last_error = "not-started"
    while time.monotonic() < deadline:
        state = run(["docker", "inspect", container, "-f", "{{.State.Running}}"], check=False).stdout.strip()
        ok, doc, err = health(port)
        if ok:
            return {"healthy": True, "health": doc, "error": ""}
        last_error = err
        if state != "true":
            break
        time.sleep(1)
    logs = run(["docker", "logs", "--tail", "60", container], check=False)
    return {
        "healthy": False,
        "health": None,
        "error": last_error,
        "logs_tail": (logs.stdout + logs.stderr)[-3000:],
    }


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--production-db", required=True)
    ap.add_argument("--stable-image", required=True)
    ap.add_argument("--candidate-image", required=True)
    ap.add_argument("--env-file", required=True)
    ap.add_argument("--bundle-dir", required=True, help="where the schema54 rollback bundle is written")
    ap.add_argument("--output", required=True)
    ap.add_argument("--port", type=int, default=18191)
    ap.add_argument("--expected-stable-schema", type=int, default=54)
    args = ap.parse_args()

    if os.geteuid() != 0:
        raise SystemExit("must run as root: production db and container data roots are root-owned")

    prod = pathlib.Path(args.production_db).resolve()
    env_file = pathlib.Path(args.env_file).resolve()
    bundle_dir = pathlib.Path(args.bundle_dir).resolve()
    container = f"shnas-rollback-rehearsal-{os.getpid()}"
    issues: list[str] = []
    steps: dict[str, Any] = {}

    temp = pathlib.Path(tempfile.mkdtemp(prefix="shnas-rollback-"))
    try:
        # --- step 1: capture the bundle from live production, read-only.
        prod_before = db_state(prod)
        steps["production_before"] = prod_before
        if prod_before["schema"] != args.expected_stable_schema:
            issues.append(f"production-schema:{prod_before['schema']}!={args.expected_stable_schema}")
        if prod_before["quick_check"] != "ok":
            issues.append(f"production-quick-check:{prod_before['quick_check']}")

        bundle_dir.mkdir(parents=True, exist_ok=True)
        bundle_db = bundle_dir / "shnas.schema54.db"
        online_backup(prod, bundle_db)
        bundle_state = db_state(bundle_db)
        # Reading a WAL database creates -wal/-shm sidecars. A stale sidecar sitting
        # next to a restore bundle can silently shadow the bundle contents during a
        # real rollback, so the bundle must be exactly one self-contained file.
        for sidecar in sorted(bundle_dir.glob(bundle_db.name + "-*")):
            sidecar.unlink()
        bundle_sha = sha256_file(bundle_db)
        steps["bundle"] = {
            "path": str(bundle_db),
            "sha256": bundle_sha,
            "size_bytes": bundle_db.stat().st_size,
            "state": bundle_state,
        }
        if bundle_state["schema"] != prod_before["schema"]:
            issues.append(f"bundle-schema:{bundle_state['schema']}!={prod_before['schema']}")
        if bundle_state["users"] != prod_before["users"]:
            issues.append(f"bundle-users:{bundle_state['users']}!={prod_before['users']}")
        if bundle_state["quick_check"] != "ok":
            issues.append(f"bundle-quick-check:{bundle_state['quick_check']}")

        stable_id = image_id(args.stable_image)
        candidate_id = image_id(args.candidate_image)
        uid, gid = image_uid_gid(args.stable_image)

        # --- step 2: migrate a disposable clone forward with the candidate.
        clone = temp / ".shnas.db"
        shutil.copy2(bundle_db, clone)
        own_tree(temp, uid, gid)
        os.chmod(clone, 0o600)
        migrate = run([
            "docker", "run", "--rm", "--env-file", str(env_file),
            "-e", "NAS_ROOT=/data", "-e", "NAS_DB=/data/.shnas.db",
            "-v", f"{temp}:/data", args.candidate_image, "shnas", "storage-health",
        ], check=False)
        migrated = db_state(clone)
        steps["forward_migration"] = {"exit_code": migrate.returncode, "state": migrated}
        if migrate.returncode != 0:
            issues.append(f"forward-migration-exit:{migrate.returncode}")
        if migrated["schema"] <= prod_before["schema"]:
            issues.append(f"forward-migration-did-not-advance:{migrated['schema']}")

        # --- step 3: the stable image must refuse the migrated (future) schema.
        refuse = run([
            "docker", "run", "--rm", "--env-file", str(env_file),
            "-e", "NAS_ROOT=/data", "-e", "NAS_DB=/data/.shnas.db",
            "-v", f"{temp}:/data", args.stable_image, "shnas", "storage-health",
        ], check=False)
        combined = (refuse.stdout + refuse.stderr)
        refused = refuse.returncode != 0 and "unsupported-schema-version" in combined
        steps["stable_rejects_migrated_db"] = {
            "exit_code": refuse.returncode,
            "refused": refused,
            "message": combined.strip()[-400:],
        }
        if not refused:
            issues.append("stable-image-did-not-refuse-future-schema")
        after_refusal = db_state(clone)
        if after_refusal["schema"] != migrated["schema"]:
            issues.append("stable-image-mutated-future-schema-db")

        # --- step 4: restore the bundle and boot the stable image on it.
        for stray in temp.glob(".shnas.db-*"):
            stray.unlink()
        shutil.copy2(bundle_db, clone)
        own_tree(temp, uid, gid)
        os.chmod(clone, 0o600)
        restored = db_state(clone)
        steps["restored_state"] = restored
        if restored["schema"] != args.expected_stable_schema:
            issues.append(f"restored-schema:{restored['schema']}!={args.expected_stable_schema}")
        if sha256_file(clone) != bundle_sha:
            issues.append("restored-db-sha-mismatch")

        run(["docker", "rm", "-f", container], check=False)
        run([
            "docker", "run", "-d", "--name", container,
            "--read-only", "--tmpfs", "/tmp:rw,noexec,nosuid,size=64m",
            "--env-file", str(env_file),
            "-e", "NAS_ROOT=/data", "-e", "NAS_DB=/data/.shnas.db",
            "-e", "NAS_HOST=0.0.0.0", "-e", "NAS_PORT=8080",
            "-v", f"{temp}:/data", "-p", f"127.0.0.1:{args.port}:8080",
            args.stable_image,
        ])
        boot = wait_health(args.port, 60, container)
        steps["stable_boot_on_restored_db"] = boot
        if not boot["healthy"]:
            issues.append("stable-image-unhealthy-on-restored-db")
        post_boot = db_state(clone)
        steps["post_boot_state"] = post_boot
        if post_boot["schema"] != args.expected_stable_schema:
            issues.append(f"post-boot-schema:{post_boot['schema']}")
        if post_boot["users"] != prod_before["users"]:
            issues.append(f"post-boot-users:{post_boot['users']}!={prod_before['users']}")
        if post_boot["quick_check"] != "ok":
            issues.append(f"post-boot-quick-check:{post_boot['quick_check']}")

        # production must be untouched by the whole rehearsal
        prod_after = db_state(prod)
        steps["production_after"] = prod_after
        if prod_after["schema"] != prod_before["schema"]:
            issues.append("production-schema-changed")
        if prod_after["users"] != prod_before["users"]:
            issues.append("production-users-changed")

        manifest = {
            "kind": "shnas-rollback-bundle",
            "captured_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            "schema": bundle_state["schema"],
            "users": bundle_state["users"],
            "database_file": bundle_db.name,
            "database_sha256": bundle_sha,
            "database_size_bytes": bundle_db.stat().st_size,
            "stable_image": args.stable_image,
            "stable_image_id": stable_id,
            "candidate_image": args.candidate_image,
            "candidate_image_id": candidate_id,
            "rollback_procedure": [
                "stop all shNAS containers (web, webdav, workers, controller)",
                f"restore {bundle_db.name} to NAS_DB (verify sha256 {bundle_sha})",
                "remove any .shnas.db-wal / .shnas.db-shm left by the newer release",
                f"chown the data root to {uid}:{gid}",
                f"redeploy {args.stable_image} ({stable_id})",
                "confirm /api/health reports ok before reopening access",
            ],
            "warning": (
                "Image-only rollback is invalid once production migrates past "
                f"schema {args.expected_stable_schema}: the stable image refuses a newer schema."
            ),
        }
        (bundle_dir / "MANIFEST.json").write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
        (bundle_dir / "SHA256SUMS.txt").write_text(f"{bundle_sha}  {bundle_db.name}\n")

        result = {
            "gate": "rollback-rehearsal",
            "status": "pass" if not issues else "fail",
            "issues": issues,
            "stable_image": args.stable_image,
            "stable_image_id": stable_id,
            "candidate_image": args.candidate_image,
            "candidate_image_id": candidate_id,
            "bundle_dir": str(bundle_dir),
            "steps": steps,
            "manifest": manifest,
        }
        out = pathlib.Path(args.output)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(json.dumps(result, indent=2, sort_keys=True) + "\n")
        os.chmod(out, 0o644)
        print(json.dumps({"status": result["status"], "issues": issues}, indent=2))
        return 0 if not issues else 1
    finally:
        run(["docker", "rm", "-f", container], check=False)
        shutil.rmtree(temp, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
