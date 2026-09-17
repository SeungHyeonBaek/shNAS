#!/usr/bin/env python3
"""Fail a shNAS release when one or more software workloads regress.

Backwards compatible usage:
  performance_gate.py baseline.json candidate.json

Multi-workload usage:
  performance_gate.py --pair health=base-health.json:cand-health.json \
                      --pair download=base-download.json:cand-download.json
"""
import argparse
import json
import math
import sys


def load(path):
    with open(path, encoding="utf-8") as handle:
        return json.load(handle)


def dig(obj, path):
    for part in path.split("."):
        if not isinstance(obj, dict) or part not in obj:
            return None
        obj = obj[part]
    return obj


def finite_number(value):
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value)


def evaluate(name, baseline, candidate, latency_limit, throughput_limit, error_limit):
    checks = []
    for key in ("latency_ms.p50", "latency_ms.p95", "latency_ms.p99"):
        before, after = dig(baseline, key), dig(candidate, key)
        if finite_number(before) and finite_number(after) and before > 0:
            delta = (after - before) / before * 100.0
            checks.append({
                "workload": name, "metric": key, "direction": "lower-is-better",
                "baseline": before, "candidate": after, "delta_percent": delta,
                "limit_percent": latency_limit, "passed": delta <= latency_limit,
            })
    key = "throughput_bytes_per_second"
    before, after = dig(baseline, key), dig(candidate, key)
    if finite_number(before) and finite_number(after) and before > 0:
        delta = (after - before) / before * 100.0
        checks.append({
            "workload": name, "metric": key, "direction": "higher-is-better",
            "baseline": before, "candidate": after, "delta_percent": delta,
            "limit_percent": -throughput_limit, "passed": delta >= -throughput_limit,
        })
    requested = candidate.get("requests")
    statuses = candidate.get("statuses") if isinstance(candidate.get("statuses"), dict) else {}
    if isinstance(requested, int) and requested > 0:
        successes = sum(int(count) for code, count in statuses.items() if str(code).startswith(("2", "3")))
        error_percent = max(0.0, (requested - successes) / requested * 100.0)
        checks.append({
            "workload": name, "metric": "error_percent", "direction": "lower-is-better",
            "baseline": None, "candidate": error_percent, "delta_percent": None,
            "limit_percent": error_limit, "passed": error_percent <= error_limit,
        })
    return checks


def parse_pair(raw):
    if "=" not in raw or ":" not in raw:
        raise argparse.ArgumentTypeError("--pair must be NAME=BASELINE:CANDIDATE")
    name, paths = raw.split("=", 1)
    baseline, candidate = paths.split(":", 1)
    if not name or not baseline or not candidate:
        raise argparse.ArgumentTypeError("--pair must be NAME=BASELINE:CANDIDATE")
    return name, baseline, candidate


def main():
    parser = argparse.ArgumentParser(description="Fail a shNAS release when software performance regresses beyond policy")
    parser.add_argument("baseline", nargs="?")
    parser.add_argument("candidate", nargs="?")
    parser.add_argument("--pair", action="append", type=parse_pair, default=[])
    parser.add_argument("--latency-regression-percent", type=float, default=10.0)
    parser.add_argument("--throughput-regression-percent", type=float, default=5.0)
    parser.add_argument("--max-error-percent", type=float, default=0.0)
    parser.add_argument("--output")
    args = parser.parse_args()
    pairs = list(args.pair)
    if args.baseline or args.candidate:
        if not (args.baseline and args.candidate):
            parser.error("baseline and candidate must be provided together")
        pairs.insert(0, ("default", args.baseline, args.candidate))
    if not pairs:
        parser.error("provide baseline/candidate or one or more --pair values")
    checks = []
    workloads = []
    for name, baseline_path, candidate_path in pairs:
        baseline, candidate = load(baseline_path), load(candidate_path)
        local = evaluate(name, baseline, candidate, args.latency_regression_percent, args.throughput_regression_percent, args.max_error_percent)
        checks.extend(local)
        workloads.append({"name": name, "baseline": baseline_path, "candidate": candidate_path, "checks": len(local), "passed": bool(local) and all(item["passed"] for item in local)})
    passed = bool(checks) and all(item["passed"] for item in checks) and all(item["passed"] for item in workloads)
    payload = {"v": 2, "kind": "shnas-performance-release-gate", "passed": passed, "workloads": workloads, "checks": checks}
    text = json.dumps(payload, ensure_ascii=False, indent=2)
    print(text)
    if args.output:
        with open(args.output, "w", encoding="utf-8") as handle:
            handle.write(text + "\n")
    raise SystemExit(0 if passed else 1)


if __name__ == "__main__":
    main()
