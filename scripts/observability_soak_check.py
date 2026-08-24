#!/usr/bin/env python3
"""Validate shNAS Phase 7 observability history for long-running stability.

This checker never mutates production state. A short history reports PENDING rather
than PASS. The roadmap's 7-day criterion is satisfied only when the required wall
clock duration and sample continuity are present and all leak/restart/integrity gates
remain clean.
"""
from __future__ import annotations

import argparse
import json
import math
import statistics
import tempfile
from pathlib import Path
from typing import Any

DEFAULT_HISTORY = Path("/home/ubuntu/my/shNAS/data/.observability/history.jsonl")


def load_rows(path: Path) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    try:
        lines = path.read_text(encoding="utf-8").splitlines()
    except OSError:
        return rows
    for line in lines:
        try:
            item = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(item, dict) and isinstance(item.get("observed"), int):
            rows.append(item)
    rows.sort(key=lambda r: r["observed"])
    dedup: list[dict[str, Any]] = []
    for row in rows:
        if dedup and dedup[-1]["observed"] == row["observed"]:
            dedup[-1] = row
        else:
            dedup.append(row)
    return dedup


def service_series(rows: list[dict[str, Any]], name: str, key: str) -> list[float]:
    values: list[float] = []
    for row in rows:
        for svc in row.get("services", []):
            if isinstance(svc, dict) and svc.get("name") == name and isinstance(svc.get(key), (int, float)):
                values.append(float(svc[key]))
                break
    return values


def window_median(values: list[float], first: bool) -> float | None:
    if not values:
        return None
    size = max(3, min(24, len(values) // 10 or 1))
    chunk = values[:size] if first else values[-size:]
    return float(statistics.median(chunk))


def analyze(rows: list[dict[str, Any]], required_hours: float) -> dict[str, Any]:
    errors: list[str] = []
    warnings: list[str] = []
    if not rows:
        return {"state": "pending", "reason": "no-history", "errors": [], "warnings": [], "samples": 0, "duration_seconds": 0}
    duration = max(0, rows[-1]["observed"] - rows[0]["observed"])
    required_seconds = int(required_hours * 3600)
    expected_floor = max(2, int(required_hours * 10))  # tolerate timer jitter vs 12 samples/hour.
    if duration < required_seconds or len(rows) < expected_floor:
        state = "pending"
    else:
        state = "pass"

    gaps = [b["observed"] - a["observed"] for a, b in zip(rows, rows[1:])]
    max_gap = max(gaps, default=0)
    if state == "pass" and max_gap > 15 * 60:
        errors.append(f"sample-gap:{max_gap}")

    critical_samples = sum(1 for r in rows if r.get("status") == "critical")
    if critical_samples:
        errors.append(f"critical-alert-samples:{critical_samples}")
    bad_db = sum(1 for r in rows if (r.get("database") or {}).get("quick_check") not in (None, "ok"))
    if bad_db:
        errors.append(f"db-integrity-samples:{bad_db}")

    services = sorted({svc.get("name") for row in rows for svc in row.get("services", []) if isinstance(svc, dict) and svc.get("name")})
    service_report: dict[str, Any] = {}
    for name in services:
        restarts = service_series(rows, name, "restart")
        rss = service_series(rows, name, "rss_kib")
        fds = service_series(rows, name, "fds")
        threads = service_series(rows, name, "threads")
        report: dict[str, Any] = {}
        if restarts:
            report["restart_min"] = min(restarts)
            report["restart_max"] = max(restarts)
            if max(restarts) > min(restarts):
                errors.append(f"restart-increase:{name}:{int(min(restarts))}->{int(max(restarts))}")
        for key, values, absolute_limit, ratio_limit in (
            ("rss_kib", rss, 65536.0, 1.75),
            ("fds", fds, 32.0, 2.0),
            ("threads", threads, 16.0, 2.0),
        ):
            first = window_median(values, True)
            last = window_median(values, False)
            if first is None or last is None:
                continue
            delta = last - first
            ratio = last / max(first, 1.0)
            report[key] = {"first_median": round(first, 3), "last_median": round(last, 3), "delta": round(delta, 3), "ratio": round(ratio, 3)}
            if state == "pass" and delta > absolute_limit and ratio > ratio_limit:
                errors.append(f"resource-growth:{name}:{key}:{delta:.1f}:{ratio:.2f}")
            elif state == "pass" and delta > absolute_limit / 2 and ratio > 1.4:
                warnings.append(f"resource-growth-watch:{name}:{key}:{delta:.1f}:{ratio:.2f}")
        service_report[name] = report

    # 95% is the critical filesystem threshold; a long soak cannot be considered
    # clean if it hit that level even briefly.
    critical_fs = 0
    for row in rows:
        for fs in row.get("filesystem", []):
            if isinstance(fs, dict) and isinstance(fs.get("percent"), (int, float)) and fs["percent"] >= 95:
                critical_fs += 1
    if critical_fs:
        errors.append(f"filesystem-critical-samples:{critical_fs}")

    if errors:
        state = "fail"
    return {
        "state": state,
        "required_hours": required_hours,
        "samples": len(rows),
        "start": rows[0]["observed"],
        "end": rows[-1]["observed"],
        "duration_seconds": duration,
        "remaining_seconds": max(0, required_seconds - duration),
        "max_gap_seconds": max_gap,
        "critical_samples": critical_samples,
        "errors": errors,
        "warnings": warnings,
        "services": service_report,
    }


def selftest() -> None:
    stable: list[dict[str, Any]] = []
    start = 1_000_000
    for i in range(169 * 12 + 1):
        stable.append({
            "observed": start + i * 300,
            "status": "ok",
            "database": {"quick_check": "ok"},
            "filesystem": [{"mount": "/", "percent": 70.0}],
            "services": [{"name": "shnas-web", "status": "running", "restart": 0, "rss_kib": 10000 + (i % 5), "fds": 10, "threads": 5}],
        })
    good = analyze(stable, 168)
    assert good["state"] == "pass", good
    short = analyze(stable[:10], 168)
    assert short["state"] == "pending", short
    leaky = [dict(r) for r in stable]
    for i, row in enumerate(leaky):
        row["services"] = [{"name": "shnas-web", "status": "running", "restart": 0, "rss_kib": 10000 + i * 100, "fds": 10, "threads": 5}]
    bad = analyze(leaky, 168)
    assert bad["state"] == "fail" and any(x.startswith("resource-growth:shnas-web:rss_kib") for x in bad["errors"]), bad
    print(json.dumps({"selftest": "ok"}, sort_keys=True))


def main() -> int:
    p = argparse.ArgumentParser()
    p.add_argument("--history", type=Path, default=DEFAULT_HISTORY)
    p.add_argument("--required-hours", type=float, default=168.0)
    p.add_argument("--selftest", action="store_true")
    args = p.parse_args()
    if args.selftest:
        selftest()
        return 0
    result = analyze(load_rows(args.history), args.required_hours)
    print(json.dumps(result, ensure_ascii=False, sort_keys=True, separators=(",", ":")))
    return 0 if result["state"] == "pass" else (3 if result["state"] == "pending" else 2)


if __name__ == "__main__":
    raise SystemExit(main())
