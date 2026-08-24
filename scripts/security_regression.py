#!/usr/bin/env python3
"""Structural security regression gate for shNAS release inputs.

This is intentionally source-structural rather than a replacement for runtime tests.
It fail-closes if critical authorization/session ownership patterns disappear from the
exact release source or if the UI loses its session/device revocation controls.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import pathlib
import re


def sha(path: pathlib.Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def need(name: str, condition: bool, checks: list[dict], failures: list[str], detail: str) -> None:
    checks.append({"name": name, "pass": bool(condition), "detail": detail})
    if not condition:
        failures.append(name)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("repo")
    ap.add_argument("--output", required=True)
    args = ap.parse_args()
    repo = pathlib.Path(args.repo).resolve()
    control_p = repo / "rust/src/control.rs"
    auth_p = repo / "rust/src/auth.rs"
    server_p = repo / "rust/src/server.rs"
    app_p = repo / "web/app.js"
    compose_p = repo / "compose.yaml"
    files = [control_p, auth_p, server_p, app_p, compose_p]
    for p in files:
        if not p.is_file():
            raise SystemExit(f"missing-input:{p}")

    control = control_p.read_text()
    auth = auth_p.read_text()
    server = server_p.read_text()
    app = app_p.read_text()
    compose = compose_p.read_text()
    checks: list[dict] = []
    failures: list[str] = []

    need(
        "session-revoke-owner-bound",
        'UPDATE sessions SET revoked=1 WHERE id=? AND user_id=?' in control,
        checks, failures,
        "session revoke SQL must bind both session id and authenticated user id",
    )
    need(
        "device-revoke-owner-bound",
        'UPDATE devices SET revoked=1 WHERE id=? AND user_id=?' in control
        and 'UPDATE sessions SET revoked=1 WHERE device_id=? AND user_id=?' in control,
        checks, failures,
        "device revoke must bind device/session rows to authenticated user id",
    )
    need(
        "global-session-revoke-epoch",
        'UPDATE users SET session_epoch=session_epoch+1 WHERE id=?' in control
        and 'UPDATE sessions SET revoked=1 WHERE user_id=?' in control,
        checks, failures,
        "all-device logout must advance epoch and revoke rows",
    )
    need(
        "auth-rejects-revoked-expired-epoch-mismatch",
        'revoked!=0||expires<now()||epoch!=session_epoch' in auth,
        checks, failures,
        "authenticate must reject revoked/expired/old-epoch sessions",
    )
    need(
        "csrf-constant-time-gate",
        'headers.get("x-csrf-token")' in auth and 'ct_eq(csrf.as_bytes())' in auth,
        checks, failures,
        "mutating authenticated calls require constant-time CSRF equality",
    )
    need(
        "admin-user-mutations-role-gated",
        'if let Some(rest)=path.strip_prefix("/api/v2/admin/users/")' in control
        and 'if user.role!="admin"{return err("forbidden",StatusCode::FORBIDDEN)}' in control,
        checks, failures,
        "admin user mutations must fail before mutation for non-admin users",
    )
    need(
        "admin-user-purge-role-gated",
        'path.strip_prefix("/api/v2/admin/users/").and_then(|v|v.strip_suffix("/purge"))' in control
        and 'if user.role!="admin"{return Ok(err("forbidden",StatusCode::FORBIDDEN))}' in control,
        checks, failures,
        "irreversible account purge must require admin",
    )
    direct_admin_patterns = [
        'require_admin(&state.config,&headers,false,"/api/v2/admin/backups")',
        'require_admin(&state.config,&headers,true,"/api/v2/admin/backups")',
        'require_admin(&state.config,&headers,true,"/api/v2/admin/backups/restore")',
        'require_admin(&state.config,&headers,true,"/api/v2/admin/backups/drill")',
    ]
    need(
        "backup-restore-admin-routes-gated",
        all(x in server for x in direct_admin_patterns),
        checks, failures,
        "backup list/create/restore/drill routes must pass through require_admin; mutations require CSRF",
    )
    need(
        "session-device-revocation-ui-present",
        '/api/v2/me/sessions/revoke' in app
        and "json('/api/v2/sessions')" in app
        and "json('/api/v2/devices')" in app
        and "kind==='session'?'sessions':'devices'" in app
        and "method:'DELETE'" in app,
        checks, failures,
        "settings UI must retain all-session, per-session and per-device revoke actions",
    )
    # The phase-8 compose hardening is deliberately limited to web/webdav until the
    # other third-party containers have separate compatibility evidence.
    def service_block(name: str) -> str:
        marker = f"\n  {name}:\n"
        start = compose.find(marker)
        if start < 0:
            return ""
        body_start = start + len(marker)
        m = re.search(r"\n  [A-Za-z0-9_-]+:\n", compose[body_start:])
        return compose[body_start: body_start + m.start()] if m else compose[body_start:]
    web_block = service_block("web")
    webdav_block = service_block("webdav")
    need(
        "web-readonly-rootfs",
        "read_only: true" in web_block and "/tmp:rw,noexec,nosuid,size=64m" in web_block,
        checks, failures,
        "web rootfs must be read-only with bounded noexec tmpfs",
    )
    need(
        "webdav-readonly-rootfs",
        "read_only: true" in webdav_block and "/tmp:rw,noexec,nosuid,size=64m" in webdav_block,
        checks, failures,
        "WebDAV rootfs must be read-only with bounded noexec tmpfs",
    )

    result = {
        "format": 1,
        "state": "pass" if not failures else "fail",
        "checks": checks,
        "failures": failures,
        "inputs": {str(p.relative_to(repo)): sha(p) for p in files},
    }
    out = pathlib.Path(args.output).resolve()
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(result, sort_keys=True, indent=2) + "\n")
    print(json.dumps(result, sort_keys=True, indent=2))
    return 0 if not failures else 2


if __name__ == "__main__":
    raise SystemExit(main())
