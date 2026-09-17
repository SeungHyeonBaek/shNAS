#!/usr/bin/env python3
"""Read-only shNAS release preflight and versioned manifest generator.

The manifest deliberately excludes environment values and secret-file contents.
It records exact build-input hashes, image identities, runtime health, DB integrity,
and rollback availability so a dirty working tree can still be identified exactly.
"""
from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import os
import pathlib
import shutil
import sqlite3
import stat
import subprocess
import sys
from typing import Any

CORE_CONTAINERS = [
    "shnas-web",
    "shnas-webdav",
    "shnas-worker",
    "shnas-archive-dedup-worker",
    "shnas-maintenance-controller",
    "shnas-media-worker",
    "shnas-catalog-worker",
    "shnas-docrender",
    "shnas-pdf-engine",
    "shnas-office",
    "shnas-samba",
]


def run(argv: list[str], *, cwd: pathlib.Path | None = None, check: bool = True) -> str:
    p = subprocess.run(
        argv,
        cwd=str(cwd) if cwd else None,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=False,
    )
    if check and p.returncode != 0:
        msg = p.stderr.strip() or p.stdout.strip() or f"exit {p.returncode}"
        raise RuntimeError(f"command failed: {argv[0]}: {msg[:500]}")
    return p.stdout.strip()


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def build_inputs(repo: pathlib.Path) -> tuple[list[dict[str, Any]], str]:
    candidates: set[pathlib.Path] = set()
    for p in repo.glob("Dockerfile*"):
        if p.is_file():
            candidates.add(p)
    for rel in ("compose.yaml", "office-entrypoint.sh", "rust/Cargo.toml", "rust/Cargo.lock"):
        p = repo / rel
        if p.is_file():
            candidates.add(p)
    for root_rel in ("rust/src", "web"):
        root = repo / root_rel
        if root.is_dir():
            for p in root.rglob("*"):
                if p.is_file() and not p.is_symlink():
                    candidates.add(p)

    records: list[dict[str, Any]] = []
    aggregate = hashlib.sha256()
    for p in sorted(candidates, key=lambda x: x.relative_to(repo).as_posix()):
        rel = p.relative_to(repo).as_posix()
        digest = sha256_file(p)
        st = p.stat()
        rec = {
            "path": rel,
            "sha256": digest,
            "bytes": st.st_size,
            "mode": oct(stat.S_IMODE(st.st_mode)),
        }
        records.append(rec)
        aggregate.update(rel.encode())
        aggregate.update(b"\0")
        aggregate.update(digest.encode())
        aggregate.update(b"\n")
    return records, aggregate.hexdigest()


def git_state(repo: pathlib.Path) -> dict[str, Any]:
    prefix = ["git", "-c", f"safe.directory={repo}", "-C", str(repo)]
    head = run(prefix + ["rev-parse", "HEAD"])
    status = run(prefix + ["status", "--porcelain=v1"], check=False).splitlines()
    return {"head": head, "dirty": bool(status), "status_paths": status}


def db_state(db_path: pathlib.Path) -> dict[str, Any]:
    uri = f"file:{db_path}?mode=ro"
    con = sqlite3.connect(uri, uri=True, timeout=5)
    try:
        con.execute("PRAGMA query_only=ON")
        quick = con.execute("PRAGMA quick_check").fetchone()[0]
        schema = con.execute("SELECT MAX(version) FROM schema_migrations").fetchone()[0]
        users = con.execute("SELECT COUNT(*) FROM users").fetchone()[0]
        return {"path": str(db_path), "quick_check": quick, "schema": schema, "users": users}
    finally:
        con.close()


def container_state(name: str) -> dict[str, Any]:
    fmt = (
        "{{.Config.Image}}\t{{.Image}}\t{{.State.Status}}\t{{.RestartCount}}\t"
        "{{if .State.Health}}{{.State.Health.Status}}{{else}}n/a{{end}}\t{{.Config.User}}\t"
        "{{.HostConfig.Privileged}}\t{{.HostConfig.ReadonlyRootfs}}"
    )
    out = run(["docker", "inspect", "-f", fmt, name], check=False)
    if not out:
        return {"name": name, "present": False}
    parts = out.split("\t")
    if len(parts) != 8:
        return {"name": name, "present": True, "parse_error": out[:300]}
    return {
        "name": name,
        "present": True,
        "config_image": parts[0],
        "image_id": parts[1],
        "status": parts[2],
        "restart_count": int(parts[3]),
        "health": parts[4],
        "user": parts[5],
        "privileged": parts[6] == "true",
        "read_only_rootfs": parts[7] == "true",
    }


def compose_images(repo: pathlib.Path, compose: pathlib.Path) -> list[str]:
    out = run(["docker", "compose", "-f", str(compose), "config", "--images"], cwd=repo)
    return sorted({x.strip() for x in out.splitlines() if x.strip()})


def dockerfile_froms(repo: pathlib.Path) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    for p in sorted(repo.glob("Dockerfile*")):
        if not p.is_file():
            continue
        args: dict[str, str] = {}
        for lineno, line in enumerate(p.read_text(errors="replace").splitlines(), 1):
            s = line.strip()
            if not s or s.startswith("#"):
                continue
            if s.upper().startswith("ARG "):
                spec = s[4:].strip()
                if "=" in spec:
                    name, value = spec.split("=", 1)
                    args[name.strip()] = value.strip()
                else:
                    args.setdefault(spec.strip(), "")
                continue
            if s.upper().startswith("FROM "):
                ref = s.split()[1]
                resolved = ref
                if ref.startswith("${") and ref.endswith("}"):
                    resolved = args.get(ref[2:-1], "")
                elif ref.startswith("$") and ref[1:].replace("_", "").isalnum():
                    resolved = args.get(ref[1:], "")
                digest_pinned = "@sha256:" in resolved or resolved.startswith("sha256:")
                local_version_pinned = resolved.startswith("shnas-") and ":" in resolved and not resolved.endswith(":latest")
                rows.append({
                    "file": p.name,
                    "line": lineno,
                    "ref": ref,
                    "resolved_ref": resolved or None,
                    "digest_pinned": digest_pinned,
                    "local_version_pinned": local_version_pinned,
                })
    return rows


def image_identity(ref: str) -> dict[str, Any]:
    fmt = "{{.Id}}\t{{json .RepoDigests}}\t{{.Created}}"
    out = run(["docker", "image", "inspect", ref, "-f", fmt], check=False)
    if not out:
        return {"ref": ref, "present": False}
    parts = out.split("\t", 2)
    digests: Any = []
    if len(parts) > 1:
        try:
            digests = json.loads(parts[1])
        except json.JSONDecodeError:
            digests = parts[1]
    return {
        "ref": ref,
        "present": True,
        "image_id": parts[0],
        "repo_digests": digests,
        "created": parts[2] if len(parts) > 2 else None,
    }


def rollback_state(root: pathlib.Path) -> dict[str, Any]:
    if not root.is_dir():
        return {"root": str(root), "exists": False, "bundles": []}
    bundles = []
    for p in sorted((x for x in root.iterdir() if x.is_dir()), key=lambda x: x.stat().st_mtime, reverse=True)[:10]:
        bundles.append({"name": p.name, "mtime": int(p.stat().st_mtime)})
    return {"root": str(root), "exists": True, "bundles": bundles}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--repo", default=".")
    ap.add_argument("--compose", default="compose.yaml")
    ap.add_argument("--data-root", required=True)
    ap.add_argument("--rollback-root", required=True)
    ap.add_argument("--release-id", required=True)
    ap.add_argument("--output")
    ap.add_argument("--min-free-bytes", type=int, default=10 * 1024**3)
    args = ap.parse_args()

    repo = pathlib.Path(args.repo).resolve()
    compose = pathlib.Path(args.compose)
    if not compose.is_absolute():
        compose = repo / compose
    data_root = pathlib.Path(args.data_root).resolve()
    rollback_root = pathlib.Path(args.rollback_root).resolve()
    db_path = data_root / ".shnas.db"

    issues: list[str] = []
    notes: list[str] = []

    try:
        run(["docker", "compose", "-f", str(compose), "config", "--quiet"], cwd=repo)
        compose_ok = True
    except Exception as e:
        compose_ok = False
        issues.append(f"compose-config: {e}")

    inputs, source_hash = build_inputs(repo)
    git = git_state(repo)

    try:
        db = db_state(db_path)
        if db["quick_check"] != "ok":
            issues.append(f"database-quick-check:{db['quick_check']}")
    except Exception as e:
        db = {"path": str(db_path), "error": str(e)}
        issues.append(f"database-open:{type(e).__name__}")

    containers = [container_state(x) for x in CORE_CONTAINERS]
    for c in containers:
        if not c.get("present"):
            issues.append(f"container-missing:{c['name']}")
            continue
        if c.get("status") != "running":
            issues.append(f"container-not-running:{c['name']}:{c.get('status')}")
        if int(c.get("restart_count", 0)) != 0:
            issues.append(f"container-restarts:{c['name']}:{c.get('restart_count')}")
        if c.get("health") == "unhealthy":
            issues.append(f"container-unhealthy:{c['name']}")
        if c.get("privileged"):
            issues.append(f"container-privileged:{c['name']}")

    try:
        images = compose_images(repo, compose)
    except Exception as e:
        images = []
        issues.append(f"compose-images:{type(e).__name__}")

    local_prefixes = ("shnas-",)
    for ref in images:
        if ref.startswith(local_prefixes):
            continue
        if "@sha256:" not in ref:
            issues.append(f"external-image-not-digest-pinned:{ref}")

    froms = dockerfile_froms(repo)
    for row in froms:
        if not row["digest_pinned"] and not row.get("local_version_pinned"):
            resolved = row.get("resolved_ref") or row["ref"]
            issues.append(f"base-image-not-digest-pinned:{row['file']}:{resolved}")

    disk = shutil.disk_usage(data_root)
    if disk.free < args.min_free_bytes:
        issues.append(f"low-free-space:{disk.free}")

    rollback = rollback_state(rollback_root)
    if not rollback["exists"] or not rollback["bundles"]:
        issues.append("rollback-bundle-missing")

    identities = [image_identity(x) for x in images]
    if git["dirty"]:
        notes.append("working tree is dirty; source_hash/build_inputs identify the exact candidate without resetting user changes")

    manifest: dict[str, Any] = {
        "format": 1,
        "release_id": args.release_id,
        "created_at": dt.datetime.now(dt.timezone.utc).isoformat(),
        "preflight": {"state": "pass" if not issues else "fail", "issues": issues, "notes": notes},
        "host": {
            "hostname": run(["hostname"]),
            "kernel": run(["uname", "-srmo"]),
        },
        "repo": {
            "path": str(repo),
            "git": git,
            "source_hash": source_hash,
            "build_inputs": inputs,
        },
        "compose": {
            "path": str(compose),
            "config_ok": compose_ok,
            "sha256": sha256_file(compose),
            "images": images,
            "image_identities": identities,
        },
        "dockerfiles": froms,
        "production": {
            "containers": containers,
            "database": db,
            "data_root": str(data_root),
            "disk": {"total": disk.total, "used": disk.used, "free": disk.free},
        },
        "rollback": rollback,
    }

    payload = json.dumps(manifest, sort_keys=True, indent=2) + "\n"
    if args.output:
        out = pathlib.Path(args.output)
        out.parent.mkdir(parents=True, exist_ok=True)
        tmp = out.with_name(out.name + ".tmp")
        tmp.write_text(payload)
        os.chmod(tmp, 0o644)
        os.replace(tmp, out)
        digest = sha256_file(out)
        print(f"manifest={out}")
        print(f"sha256={digest}")
    else:
        sys.stdout.write(payload)
    print(f"preflight={manifest['preflight']['state']}")
    if issues:
        for issue in issues:
            print(f"issue={issue}")
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
