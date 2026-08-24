#!/usr/bin/env python3
"""shNAS UPS event bridge.

Safe by default: without --execute this only validates/normalizes the UPS state
and prints the action that would be taken. A real low-battery event must first
quiesce shNAS writers and checkpoint SQLite; host poweroff is an explicit
second opt-in via --poweroff.
"""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
from dataclasses import dataclass


@dataclass(frozen=True)
class Decision:
    state: str
    action: str
    severity: str


def normalize(raw: str) -> Decision:
    tokens = {part.strip().upper() for part in raw.replace(",", " ").split() if part.strip()}
    if not tokens:
        raise ValueError("empty-ups-state")
    known = {"OL", "OB", "LB", "ONLINE", "ON-BATTERY", "LOW-BATTERY"}
    if not tokens <= known:
        raise ValueError("unknown-ups-state")
    if "LB" in tokens or "LOW-BATTERY" in tokens:
        return Decision("low-battery", "quiesce-and-poweroff", "critical")
    if "OB" in tokens or "ON-BATTERY" in tokens:
        return Decision("on-battery", "observe", "warning")
    if "OL" in tokens or "ONLINE" in tokens:
        return Decision("online", "none", "ok")
    raise ValueError("ambiguous-ups-state")


def run_checked(command: list[str]) -> str:
    completed = subprocess.run(command, text=True, capture_output=True, timeout=120)
    if completed.returncode != 0:
        detail = (completed.stderr or completed.stdout).strip()[-512:]
        raise RuntimeError(f"command-failed:{command[0]}:{completed.returncode}:{detail}")
    return completed.stdout.strip()


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--state", required=True, help="NUT-like state, e.g. OL, OB, or OB LB")
    parser.add_argument("--execute", action="store_true", help="actually quiesce shNAS on low battery")
    parser.add_argument("--poweroff", action="store_true", help="after successful quiesce, request host poweroff")
    parser.add_argument("--controller", default="shnas-maintenance-controller")
    args = parser.parse_args()
    if args.poweroff and not args.execute:
        parser.error("--poweroff requires --execute")
    try:
        decision = normalize(args.state)
    except ValueError as exc:
        print(json.dumps({"v": 1, "ok": False, "error": str(exc)}, sort_keys=True))
        return 2

    result: dict[str, object] = {
        "v": 1,
        "ok": True,
        "state": decision.state,
        "severity": decision.severity,
        "action": decision.action,
        "executed": False,
        "poweroff_requested": False,
    }
    if decision.state != "low-battery" or not args.execute:
        print(json.dumps(result, sort_keys=True))
        return 0

    try:
        raw = run_checked([
            "docker", "exec", args.controller,
            "shnas", "lifecycle-shutdown", "ups-low-battery",
        ])
        parsed = json.loads(raw)
        if parsed.get("state") != "quiesced":
            raise RuntimeError("shutdown-coordinator-not-quiesced")
        result["executed"] = True
        result["quiesce"] = {
            "state": parsed.get("state"),
            "reason": parsed.get("reason"),
            "checkpoint": parsed.get("checkpoint"),
        }
        if args.poweroff:
            run_checked(["systemctl", "poweroff", "--no-block"])
            result["poweroff_requested"] = True
        print(json.dumps(result, sort_keys=True))
        return 0
    except (RuntimeError, json.JSONDecodeError, subprocess.TimeoutExpired) as exc:
        print(json.dumps({"v": 1, "ok": False, "state": decision.state, "error": str(exc)}, sort_keys=True))
        return 3


if __name__ == "__main__":
    raise SystemExit(main())
