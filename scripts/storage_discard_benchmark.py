#!/usr/bin/env python3
"""Benchmark ext4 synchronous discard versus nodiscard + explicit fstrim.

The script never formats or mounts a device. It operates only on two already-mounted,
otherwise-empty ext4 test filesystems and refuses the live shNAS data/root paths.
It alternates sample order to reduce time/host-load bias and reports interactive
unlink latency separately from scheduled trim cost.
"""
from __future__ import annotations

import argparse
import ctypes
import json
import os
import random
import statistics
import subprocess
import time
from pathlib import Path
from typing import Any

PROTECTED = (Path("/"), Path("/home/ubuntu/my/shNAS/data"))


def run(argv: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, check=False)


def percentile(values: list[float], fraction: float) -> float:
    ordered = sorted(values)
    if not ordered:
        return 0.0
    index = min(len(ordered) - 1, max(0, int((len(ordered) - 1) * fraction)))
    return ordered[index]


def median(samples: list[dict[str, Any]], key: str) -> float:
    return statistics.median(float(item[key]) for item in samples)


def syncfs(fd: int) -> None:
    libc = ctypes.CDLL(None, use_errno=True)
    fn = getattr(libc, "syncfs", None)
    if fn is None:
        os.sync()
        return
    if fn(fd) != 0:
        err = ctypes.get_errno()
        raise OSError(err, os.strerror(err))


def allocated_bytes(path: Path) -> int:
    return path.stat().st_blocks * 512


def path_related(a: Path, b: Path) -> bool:
    a = a.resolve()
    b = b.resolve()
    return a == b or a in b.parents or b in a.parents


def mount_info(mount: Path) -> dict[str, str]:
    proc = run(["findmnt", "-T", str(mount), "-J", "-o", "SOURCE,TARGET,FSTYPE,OPTIONS"])
    if proc.returncode != 0:
        raise RuntimeError(f"findmnt-failed:{proc.stderr.strip()}")
    payload = json.loads(proc.stdout)
    rows = payload.get("filesystems") or []
    if len(rows) != 1:
        raise RuntimeError("unexpected-findmnt-result")
    return {k: str(v) for k, v in rows[0].items()}


def validate_mount(mount: Path, want_discard: bool) -> dict[str, str]:
    mount = mount.resolve()
    for protected in PROTECTED:
        if path_related(mount, protected):
            raise RuntimeError(f"protected-mount-path:{mount}")
    info = mount_info(mount)
    if Path(info["target"]).resolve() != mount:
        raise RuntimeError("path-is-not-the-mount-root")
    if info.get("fstype") != "ext4":
        raise RuntimeError(f"ext4-required:{info.get('fstype')}")
    source = info.get("source", "")
    if not source.startswith("/dev/"):
        raise RuntimeError(f"block-device-source-required:{source}")
    options = set(info.get("options", "").split(","))
    has_discard = "discard" in options
    if want_discard != has_discard:
        raise RuntimeError(f"discard-option-mismatch:wanted={want_discard}:actual={has_discard}")
    entries = sorted(p.name for p in mount.iterdir() if p.name != "lost+found")
    if entries:
        raise RuntimeError(f"test-filesystem-not-empty:{entries[:8]}")
    return info


def trim(mount: Path) -> tuple[float, str]:
    started = time.perf_counter()
    proc = run(["fstrim", "-v", str(mount)])
    elapsed = time.perf_counter() - started
    if proc.returncode != 0:
        raise RuntimeError(f"fstrim-failed:{proc.stderr.strip()}")
    return elapsed, proc.stdout.strip()


def write_payload(path: Path, size: int, block: bytes) -> float:
    started = time.perf_counter()
    fd = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_CLOEXEC, 0o640)
    try:
        remaining = size
        while remaining:
            chunk = block if remaining >= len(block) else block[:remaining]
            offset = 0
            while offset < len(chunk):
                offset += os.write(fd, chunk[offset:])
            remaining -= len(chunk)
        os.fsync(fd)
    finally:
        os.close(fd)
    return time.perf_counter() - started


def run_sample(mount: Path, backing: Path, sample_no: int, files: int, file_size: int, block: bytes) -> dict[str, Any]:
    bench = mount / f".shnas-discard-bench-{os.getpid()}-{sample_no}"
    if bench.exists():
        raise RuntimeError("benchmark-directory-collision")
    bench.mkdir(mode=0o700)
    dirfd = os.open(bench, os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC)
    mountfd = os.open(mount, os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC)
    try:
        pretrim_s, pretrim_text = trim(mount)
        syncfs(mountfd)
        alloc_before = allocated_bytes(backing)

        create_latencies: list[float] = []
        started = time.perf_counter()
        for index in range(files):
            create_latencies.append(write_payload(bench / f"f-{index:04d}.bin", file_size, block))
        os.fsync(dirfd)
        syncfs(mountfd)
        create_wall = time.perf_counter() - started
        alloc_created = allocated_bytes(backing)

        unlink_latencies: list[float] = []
        started = time.perf_counter()
        for index in range(files):
            path = bench / f"f-{index:04d}.bin"
            tick = time.perf_counter()
            path.unlink()
            unlink_latencies.append(time.perf_counter() - tick)
        os.fsync(dirfd)
        syncfs(mountfd)
        delete_wall = time.perf_counter() - started
        alloc_deleted = allocated_bytes(backing)

        posttrim_s, posttrim_text = trim(mount)
        syncfs(mountfd)
        alloc_trimmed = allocated_bytes(backing)

        payload_alloc = max(alloc_created - alloc_before, 0)
        delete_reclaimed = max(alloc_created - alloc_deleted, 0)
        trim_reclaimed = max(alloc_deleted - alloc_trimmed, 0)
        total_reclaimed = max(alloc_created - alloc_trimmed, 0)
        denom = payload_alloc if payload_alloc > 0 else 1
        return {
            "sample": sample_no,
            "files": files,
            "file_size": file_size,
            "logical_bytes": files * file_size,
            "pretrim_s": pretrim_s,
            "pretrim_text": pretrim_text,
            "create_wall_s": create_wall,
            "create_mib_s": (files * file_size) / create_wall / 1048576,
            "create_p95_ms": percentile(create_latencies, 0.95) * 1000,
            "delete_wall_s": delete_wall,
            "unlink_p50_ms": percentile(unlink_latencies, 0.50) * 1000,
            "unlink_p95_ms": percentile(unlink_latencies, 0.95) * 1000,
            "unlink_p99_ms": percentile(unlink_latencies, 0.99) * 1000,
            "posttrim_s": posttrim_s,
            "posttrim_text": posttrim_text,
            "backing_alloc_before": alloc_before,
            "backing_alloc_created": alloc_created,
            "backing_alloc_deleted": alloc_deleted,
            "backing_alloc_trimmed": alloc_trimmed,
            "payload_allocated": payload_alloc,
            "delete_reclaimed": delete_reclaimed,
            "trim_reclaimed": trim_reclaimed,
            "total_reclaimed": total_reclaimed,
            "delete_reclaim_fraction": delete_reclaimed / denom,
            "trim_reclaim_fraction": trim_reclaimed / denom,
            "total_reclaim_fraction": total_reclaimed / denom,
        }
    finally:
        os.close(dirfd)
        os.close(mountfd)
        if bench.exists():
            for child in bench.iterdir():
                if child.is_file() or child.is_symlink():
                    child.unlink()
            bench.rmdir()


def summarize(rows: dict[str, list[dict[str, Any]]]) -> dict[str, Any]:
    summary: dict[str, Any] = {}
    keys = ("create_mib_s", "delete_wall_s", "unlink_p50_ms", "unlink_p95_ms", "unlink_p99_ms", "posttrim_s", "delete_reclaim_fraction", "trim_reclaim_fraction", "total_reclaim_fraction")
    for name, samples in rows.items():
        summary[name] = {key: median(samples, key) for key in keys}
    d = summary["discard"]
    n = summary["nodiscard"]
    summary["comparison"] = {
        "discard_over_nodiscard_delete_wall_ratio": d["delete_wall_s"] / n["delete_wall_s"] if n["delete_wall_s"] else None,
        "discard_over_nodiscard_unlink_p95_ratio": d["unlink_p95_ms"] / n["unlink_p95_ms"] if n["unlink_p95_ms"] else None,
        "discard_minus_nodiscard_delete_reclaim_fraction": d["delete_reclaim_fraction"] - n["delete_reclaim_fraction"],
        "nodiscard_trim_gain_fraction": n["total_reclaim_fraction"] - n["delete_reclaim_fraction"],
    }
    semantic_pass = (
        d["delete_reclaim_fraction"] >= n["delete_reclaim_fraction"] + 0.25
        and n["total_reclaim_fraction"] >= n["delete_reclaim_fraction"] + 0.25
    )
    summary["semantic_passed"] = semantic_pass
    ratio = summary["comparison"]["discard_over_nodiscard_delete_wall_ratio"]
    if semantic_pass and ratio is not None and ratio > 1.10:
        summary["policy_signal"] = "prefer-periodic-trim-for-interactive-latency"
    elif semantic_pass:
        summary["policy_signal"] = "discard-latency-cost-not-material-in-this-loopback-run"
    else:
        summary["policy_signal"] = "inconclusive-loopback-discard-semantics"
    return summary


def self_test() -> int:
    rows = {
        "discard": [{"create_mib_s": 100.0, "delete_wall_s": 2.0, "unlink_p50_ms": 1.0, "unlink_p95_ms": 2.0, "unlink_p99_ms": 3.0, "posttrim_s": 0.1, "delete_reclaim_fraction": 0.9, "trim_reclaim_fraction": 0.05, "total_reclaim_fraction": 0.95}],
        "nodiscard": [{"create_mib_s": 100.0, "delete_wall_s": 1.0, "unlink_p50_ms": 0.5, "unlink_p95_ms": 1.0, "unlink_p99_ms": 1.5, "posttrim_s": 1.0, "delete_reclaim_fraction": 0.05, "trim_reclaim_fraction": 0.9, "total_reclaim_fraction": 0.95}],
    }
    result = summarize(rows)
    assert result["semantic_passed"] is True
    assert result["policy_signal"] == "prefer-periodic-trim-for-interactive-latency"
    print(json.dumps(result, indent=2, sort_keys=True))
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Compare ext4 discard with nodiscard + explicit fstrim on disposable test filesystems")
    parser.add_argument("--discard-mount")
    parser.add_argument("--nodiscard-mount")
    parser.add_argument("--discard-backing")
    parser.add_argument("--nodiscard-backing")
    parser.add_argument("--samples", type=int, default=7)
    parser.add_argument("--files", type=int, default=96)
    parser.add_argument("--file-size-mib", type=int, default=2)
    parser.add_argument("--output")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    required = (args.discard_mount, args.nodiscard_mount, args.discard_backing, args.nodiscard_backing, args.output)
    if not all(required):
        parser.error("all mount/backing paths and --output are required unless --self-test is used")
    if os.geteuid() != 0:
        raise RuntimeError("root-required-for-fstrim")
    if not (3 <= args.samples <= 21 and 1 <= args.files <= 4096 and 1 <= args.file_size_mib <= 64):
        raise RuntimeError("benchmark-parameter-out-of-range")

    mounts = {"discard": Path(args.discard_mount), "nodiscard": Path(args.nodiscard_mount)}
    backing = {"discard": Path(args.discard_backing), "nodiscard": Path(args.nodiscard_backing)}
    infos = {
        "discard": validate_mount(mounts["discard"], True),
        "nodiscard": validate_mount(mounts["nodiscard"], False),
    }
    for path in backing.values():
        if not path.is_file():
            raise RuntimeError(f"backing-file-required:{path}")

    rng = random.Random(0x53484E4153)
    block = rng.randbytes(1024 * 1024)
    file_size = args.file_size_mib * 1024 * 1024
    rows: dict[str, list[dict[str, Any]]] = {"discard": [], "nodiscard": []}
    sequence: list[dict[str, Any]] = []
    for sample_no in range(args.samples):
        order = ("discard", "nodiscard") if sample_no % 2 == 0 else ("nodiscard", "discard")
        sequence.append({"sample": sample_no, "order": list(order)})
        for name in order:
            rows[name].append(run_sample(mounts[name], backing[name], sample_no, args.files, file_size, block))

    summary = summarize(rows)
    payload = {
        "v": 1,
        "kind": "shnas-ext4-discard-policy-benchmark",
        "limitations": [
            "loopback-on-current-host; not an absolute Oracle BlockVolume throughput benchmark",
            "reports interactive delete path separately from explicit scheduled fstrim",
            "unrelated host load can affect timing; sample order alternates",
        ],
        "config": {"samples": args.samples, "files": args.files, "file_size_mib": args.file_size_mib},
        "mounts": infos,
        "sequence": sequence,
        "samples": rows,
        "summary": summary,
    }
    text = json.dumps(payload, ensure_ascii=False, indent=2, sort_keys=True)
    Path(args.output).write_text(text + "\n", encoding="utf-8")
    print(json.dumps(summary, ensure_ascii=False, indent=2, sort_keys=True))
    return 0 if summary["semantic_passed"] else 2


if __name__ == "__main__":
    raise SystemExit(main())
