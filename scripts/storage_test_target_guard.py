#!/usr/bin/env python3
"""Read-only fail-closed guard for shNAS storage-test targets."""
from __future__ import annotations

import argparse
import json
import os
import stat
import subprocess
from pathlib import Path
from typing import Any

DEFAULT_PROTECTED_PATHS = (Path("/"), Path("/home/ubuntu/my/shNAS/data"))


def run(argv: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, check=False)


def findmnt_source(path: Path) -> str | None:
    proc = run(["findmnt", "-T", str(path), "-n", "-o", "SOURCE"])
    value = proc.stdout.strip()
    return value if proc.returncode == 0 and value else None


def parent_disk(device: str) -> str | None:
    current = device
    seen: set[str] = set()
    while current.startswith("/dev/") and current not in seen:
        seen.add(current)
        proc = run(["lsblk", "-n", "-o", "PKNAME", current])
        parent = proc.stdout.strip().splitlines()[0] if proc.returncode == 0 and proc.stdout.strip() else ""
        if not parent:
            return current
        current = f"/dev/{parent}"
    return current if current.startswith("/dev/") else None


def device_size(device: Path) -> int | None:
    proc = run(["blockdev", "--getsize64", str(device)])
    try:
        return int(proc.stdout.strip()) if proc.returncode == 0 else None
    except ValueError:
        return None


def blkid_export(device: Path) -> dict[str, str]:
    proc = run(["blkid", "-p", "-o", "export", str(device)])
    if proc.returncode not in (0, 2):
        return {"BLKID_ERROR": proc.stderr.strip() or f"exit-{proc.returncode}"}
    result: dict[str, str] = {}
    for line in proc.stdout.splitlines():
        if "=" in line:
            key, value = line.split("=", 1)
            result[key] = value
    return result


def mounted_targets(device: Path) -> list[str]:
    proc = run(["findmnt", "-r", "-n", "-S", str(device), "-o", "TARGET"])
    return [line.strip() for line in proc.stdout.splitlines() if line.strip()] if proc.returncode == 0 else []


def loop_backing(device: Path) -> str | None:
    proc = run(["losetup", "-l", "-n", "-O", "BACK-FILE", str(device)])
    value = proc.stdout.strip()
    return value if proc.returncode == 0 and value else None


def protected_devices(paths: list[Path]) -> tuple[list[dict[str, str]], set[str]]:
    rows: list[dict[str, str]] = []
    blocked: set[str] = set()
    for path in paths:
        source = findmnt_source(path)
        if not source:
            rows.append({"path": str(path), "source": "", "parent": ""})
            continue
        parent = parent_disk(source) if source.startswith("/dev/") else None
        rows.append({"path": str(path), "source": source, "parent": parent or ""})
        if source.startswith("/dev/"):
            blocked.add(source)
        if parent and parent.startswith("/dev/"):
            blocked.add(parent)
    return rows, blocked


def main() -> int:
    parser = argparse.ArgumentParser(description="Read-only fail-closed guard for disposable shNAS storage-test targets")
    parser.add_argument("--device", required=True)
    parser.add_argument("--expected-loop-backing")
    parser.add_argument("--require-loop", action="store_true")
    parser.add_argument("--require-blank", action="store_true")
    parser.add_argument("--protected-path", action="append", default=[])
    parser.add_argument("--output")
    args = parser.parse_args()

    device = Path(args.device)
    reasons: list[str] = []
    try:
        mode = os.stat(device).st_mode
    except OSError as exc:
        mode = 0
        reasons.append(f"device-stat-failed:{exc.__class__.__name__}")
    if mode and not stat.S_ISBLK(mode):
        reasons.append("target-is-not-a-block-device")

    protected_paths = list(DEFAULT_PROTECTED_PATHS) + [Path(item) for item in args.protected_path]
    protected_rows, blocked = protected_devices(protected_paths)
    target = str(device)
    target_parent = parent_disk(target) if target.startswith("/dev/") else None
    if target in blocked:
        reasons.append("target-is-a-protected-live-device")
    if target_parent and target_parent in blocked:
        reasons.append("target-belongs-to-a-protected-live-disk")

    is_loop = device.name.startswith("loop")
    if args.require_loop and not is_loop:
        reasons.append("loop-device-required")
    backing = loop_backing(device) if is_loop else None
    if args.expected_loop_backing:
        expected = str(Path(args.expected_loop_backing).resolve())
        actual = str(Path(backing).resolve()) if backing else ""
        if actual != expected:
            reasons.append("loop-backing-file-mismatch")

    mounts = mounted_targets(device)
    if mounts:
        reasons.append("target-is-mounted")

    signature = blkid_export(device) if mode and stat.S_ISBLK(mode) else {}
    if args.require_blank and any(key in signature for key in ("TYPE", "PTTYPE", "UUID", "LABEL")):
        reasons.append("target-is-not-blank")
    if "BLKID_ERROR" in signature:
        reasons.append("blkid-probe-failed")

    payload: dict[str, Any] = {
        "v": 1,
        "kind": "shnas-storage-test-target-guard",
        "passed": not reasons,
        "device": target,
        "parent_disk": target_parent,
        "size_bytes": device_size(device) if mode and stat.S_ISBLK(mode) else None,
        "is_loop": is_loop,
        "loop_backing_file": backing,
        "mounted_targets": mounts,
        "signature": signature,
        "protected": protected_rows,
        "blocked_devices": sorted(blocked),
        "reasons": reasons,
    }
    text = json.dumps(payload, ensure_ascii=False, indent=2, sort_keys=True)
    print(text)
    if args.output:
        Path(args.output).write_text(text + "\n", encoding="utf-8")
    return 0 if payload["passed"] else 2


if __name__ == "__main__":
    raise SystemExit(main())
