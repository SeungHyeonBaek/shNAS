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
        foreign_key_issues = sum(1 for _ in con.execute("PRAGMA foreign_key_check"))
        schema = con.execute("SELECT MAX(version) FROM schema_migrations").fetchone()[0]
        users = con.execute("SELECT COUNT(*) FROM users").fetchone()[0]
        tables = {row[0] for row in con.execute("SELECT name FROM sqlite_master WHERE type='table'")}
        indexes = {row[0] for row in con.execute("SELECT name FROM sqlite_master WHERE type='index'")}
        triggers = {row[0] for row in con.execute("SELECT name FROM sqlite_master WHERE type='trigger'")}
        legacy_media_jobs = con.execute("SELECT COUNT(*) FROM worker_jobs WHERE worker='media'").fetchone()[0] if "worker_jobs" in tables else 0
        core_media_jobs = con.execute("SELECT COUNT(*) FROM core_jobs WHERE kind='media.derivative'").fetchone()[0] if "core_jobs" in tables else 0
        return {
            "quick_check": quick,
            "foreign_key_issues": foreign_key_issues,
            "schema": int(schema or 0),
            "users": int(users),
            "legacy_media_jobs": int(legacy_media_jobs),
            "core_media_jobs": int(core_media_jobs),
            "schema54_tables": {name: name in tables for name in ("upload_parts", "core_jobs", "catalog_terms")},
            "schema55_tables": {name: name in tables for name in ("file_comments", "comment_mentions")},
            "schema55_indexes": {name: name in indexes for name in ("file_comments_target_idx", "file_comments_author_idx", "comment_mentions_inbox_idx")},
            "schema56_tables": {name: name in tables for name in ("oidc_login_states", "oidc_identities")},
            "schema56_indexes": {name: name in indexes for name in ("oidc_login_states_expiry_idx", "oidc_identities_user_idx")},
            "schema57_tables": {name: name in tables for name in ("sync_tokens",)},
            "schema57_indexes": {name: name in indexes for name in ("sync_tokens_owner_active_idx", "sync_tokens_expiry_idx")},
            "schema58_tables": {name: name in tables for name in ("fulltext_documents", "fulltext_fts")},
            "schema58_indexes": {name: name in indexes for name in ("fulltext_documents_state_idx",)},
            "schema58_triggers": {name: name in triggers for name in ("fulltext_documents_ai", "fulltext_documents_ad", "fulltext_documents_au_delete", "fulltext_documents_au_insert", "catalog_user_namespace_cleanup", "catalog_team_namespace_cleanup")},
            "schema59_tables": {name: name in tables for name in ("ldap_identities",)},
            "schema59_indexes": {name: name in indexes for name in ("ldap_identities_user_idx",)},
            "schema60_tables": {name: name in tables for name in ("sync_device_enrollments",)},
            "schema60_indexes": {name: name in indexes for name in ("sync_device_enrollments_expiry_idx", "sync_device_enrollments_owner_idx")},
            "schema61_tables": {name: name in tables for name in ("pim_collections", "pim_objects", "pim_changes")},
            "schema61_indexes": {name: name in indexes for name in ("pim_collections_owner_idx", "pim_objects_range_idx", "pim_objects_updated_idx", "pim_changes_href_idx")},
            "schema62_tables": {name: name in tables for name in ("federation_peers", "federation_outgoing_shares", "federation_incoming_shares", "federation_invites")},
            "schema62_indexes": {name: name in indexes for name in ("federation_outgoing_owner_idx", "federation_outgoing_peer_idx", "federation_incoming_recipient_idx", "federation_invites_creator_idx")},
            # The new protocol surface must never come online just because a
            # migration ran; the operator has to enable it explicitly.
            "pim_flag_enabled": bool(con.execute("SELECT COALESCE((SELECT enabled FROM feature_flags WHERE name='pim'),0)").fetchone()[0]) if "feature_flags" in tables else False,
            "federation_flag_enabled": bool(con.execute("SELECT COALESCE((SELECT enabled FROM feature_flags WHERE name='federation'),0)").fetchone()[0]) if "feature_flags" in tables else False,
        }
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
        if before["foreign_key_issues"]:
            issues.append(f"production-foreign-key-check:{before['foreign_key_issues']}")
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
            if state["foreign_key_issues"]:
                issues.append(f"clone-foreign-key-check-{attempt}:{state['foreign_key_issues']}")
            if state["users"] != before["users"]:
                issues.append(f"users-changed-{attempt}:{before['users']}->{state['users']}")

        after = db_state(clone)
        schema_changed = after["schema"] != before["schema"]
        if after["schema"] < before["schema"]:
            issues.append(f"schema-regressed:{before['schema']}->{after['schema']}")
        if after["schema"] >= 54:
            missing = [name for name, present in after["schema54_tables"].items() if not present]
            if missing:
                issues.append(f"schema54-tables-missing:{','.join(missing)}")
            if before["schema"] < 54 <= after["schema"] and after["core_media_jobs"] < before["legacy_media_jobs"]:
                issues.append(f"media-job-import-incomplete:{before['legacy_media_jobs']}->{after['core_media_jobs']}")
        if after["schema"] >= 55:
            missing = [name for name, present in after["schema55_tables"].items() if not present]
            if missing:
                issues.append(f"schema55-tables-missing:{','.join(missing)}")
            missing_indexes = [name for name, present in after["schema55_indexes"].items() if not present]
            if missing_indexes:
                issues.append(f"schema55-indexes-missing:{','.join(missing_indexes)}")
        if after["schema"] >= 56:
            missing = [name for name, present in after["schema56_tables"].items() if not present]
            if missing:
                issues.append(f"schema56-tables-missing:{','.join(missing)}")
            missing_indexes = [name for name, present in after["schema56_indexes"].items() if not present]
            if missing_indexes:
                issues.append(f"schema56-indexes-missing:{','.join(missing_indexes)}")
        if after["schema"] >= 57:
            missing = [name for name, present in after["schema57_tables"].items() if not present]
            if missing:
                issues.append(f"schema57-tables-missing:{','.join(missing)}")
            missing_indexes = [name for name, present in after["schema57_indexes"].items() if not present]
            if missing_indexes:
                issues.append(f"schema57-indexes-missing:{','.join(missing_indexes)}")
        if after["schema"] >= 58:
            missing = [name for name, present in after["schema58_tables"].items() if not present]
            if missing:
                issues.append(f"schema58-tables-missing:{','.join(missing)}")
            missing_indexes = [name for name, present in after["schema58_indexes"].items() if not present]
            if missing_indexes:
                issues.append(f"schema58-indexes-missing:{','.join(missing_indexes)}")
            missing_triggers = [name for name, present in after["schema58_triggers"].items() if not present]
            if missing_triggers:
                issues.append(f"schema58-triggers-missing:{','.join(missing_triggers)}")
        if after["schema"] >= 59:
            missing = [name for name, present in after["schema59_tables"].items() if not present]
            if missing:
                issues.append(f"schema59-tables-missing:{','.join(missing)}")
            missing_indexes = [name for name, present in after["schema59_indexes"].items() if not present]
            if missing_indexes:
                issues.append(f"schema59-indexes-missing:{','.join(missing_indexes)}")
        if after["schema"] >= 60:
            missing = [name for name, present in after["schema60_tables"].items() if not present]
            if missing:
                issues.append(f"schema60-tables-missing:{','.join(missing)}")
            missing_indexes = [name for name, present in after["schema60_indexes"].items() if not present]
            if missing_indexes:
                issues.append(f"schema60-indexes-missing:{','.join(missing_indexes)}")
        if after["schema"] >= 61:
            missing = [name for name, present in after["schema61_tables"].items() if not present]
            if missing:
                issues.append(f"schema61-tables-missing:{','.join(missing)}")
            missing_indexes = [name for name, present in after["schema61_indexes"].items() if not present]
            if missing_indexes:
                issues.append(f"schema61-indexes-missing:{','.join(missing_indexes)}")
            if after["pim_flag_enabled"] and not before["pim_flag_enabled"]:
                issues.append("pim-feature-auto-enabled-by-migration")

        if after["schema"] >= 62:
            missing = [name for name, present in after["schema62_tables"].items() if not present]
            if missing:
                issues.append(f"schema62-tables-missing:{missing}")
            missing_indexes = [name for name, present in after["schema62_indexes"].items() if not present]
            if missing_indexes:
                issues.append(f"schema62-indexes-missing:{missing_indexes}")
            # Server-to-server sharing must never switch itself on during upgrade.
            if after["federation_flag_enabled"] and not before["federation_flag_enabled"]:
                issues.append("federation-feature-auto-enabled-by-migration")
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
