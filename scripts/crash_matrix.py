#!/usr/bin/env python3
"""Run the shNAS crash/durability regression matrix.

This runner deliberately uses isolated Rust tests only. It never operates on the
production NAS data root. The command can be overridden so release automation
can run it inside the pinned Docker build image.
"""
import argparse
import json
import os
import shlex
import subprocess
import sys
import time

DEFAULT_CASES = [
    "startup_recovery_invalidates_process_lease_and_recovers_partial_offset",
    "partial_parallel_upload_crash_reconciles_without_false_completion_and_can_resume",
    "durable_parallel_part_catalog_survives_without_marker_files",
    "startup_imports_legacy_parallel_markers_into_schema54_catalog",
    "dedupe_lease_retry_and_terminal_state_are_durable",
    "stale_request_serves_catalog_and_defers_tree_scan_to_durable_job",
    "restore_commit_intent_recovers_the_commit_before_db_detail_update",
    "restore_retry_backoff_distinguishes_crash_from_intentional_pending",
    "due_snapshot_schedule_runs_independently_of_maintenance_queue",
]


def run_case(command, name, cwd):
    started = time.monotonic()
    proc = subprocess.run(
        command + [name, "--", "--test-threads=1"],
        cwd=cwd,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        env=os.environ.copy(),
    )
    output = proc.stdout[-12000:]
    return {
        "name": name,
        "passed": proc.returncode == 0,
        "exit_code": proc.returncode,
        "elapsed_seconds": round(time.monotonic() - started, 3),
        "output_tail": output,
    }


def main():
    parser = argparse.ArgumentParser(description="Run isolated shNAS crash/durability regression tests")
    parser.add_argument("--cargo-command", default="cargo test --release", help="command prefix used for each filtered test")
    parser.add_argument("--cwd", default=os.path.join(os.path.dirname(__file__), "..", "rust"))
    parser.add_argument("--case", action="append", dest="cases", help="override/append exact test-name filter")
    parser.add_argument("--output")
    args = parser.parse_args()
    command = shlex.split(args.cargo_command)
    cases = args.cases or DEFAULT_CASES
    results = []
    for name in cases:
        result = run_case(command, name, args.cwd)
        results.append(result)
        print(f"[{ 'PASS' if result['passed'] else 'FAIL' }] {name} ({result['elapsed_seconds']}s)", file=sys.stderr)
        if not result["passed"]:
            break
    payload = {
        "v": 1,
        "kind": "shnas-crash-matrix",
        "passed": len(results) == len(cases) and all(item["passed"] for item in results),
        "cases_requested": len(cases),
        "cases_run": len(results),
        "results": results,
    }
    text = json.dumps(payload, ensure_ascii=False, indent=2)
    print(text)
    if args.output:
        with open(args.output, "w", encoding="utf-8") as handle:
            handle.write(text + "\n")
    raise SystemExit(0 if payload["passed"] else 1)


if __name__ == "__main__":
    main()
