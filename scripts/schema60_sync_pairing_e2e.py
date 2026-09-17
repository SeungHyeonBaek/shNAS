#!/usr/bin/env python3
"""Isolated HTTP E2E for schema60 secure desktop-sync pairing.

The candidate gets a fresh temporary data root and a loopback-only port. The
script never mounts production data and never writes credentials or pairing
secrets to its evidence output.
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import http.cookiejar
import json
import os
import pathlib
import secrets
import shutil
import sqlite3
import subprocess
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from typing import Any


def run(argv: list[str], *, check: bool = True) -> subprocess.CompletedProcess[str]:
    result = subprocess.run(argv, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    if check and result.returncode != 0:
        detail = result.stderr.strip() or result.stdout.strip() or f"exit {result.returncode}"
        raise RuntimeError(f"command-failed:{argv[0]}:{detail[:700]}")
    return result


def image_id(image: str) -> str:
    return run(["docker", "image", "inspect", image, "-f", "{{.Id}}"]).stdout.strip()


def uid_gid(image: str) -> tuple[int, int]:
    value = run(["docker", "run", "--rm", "--entrypoint", "sh", image, "-c", "printf '%s:%s' \"$(id -u)\" \"$(id -g)\""]).stdout.strip()
    uid, gid = value.split(":", 1)
    return int(uid), int(gid)


def add(checks: list[dict[str, Any]], name: str, passed: bool, detail: Any) -> None:
    checks.append({"name": name, "passed": bool(passed), "detail": detail})


def write_result(path: pathlib.Path, result: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    staged = path.with_name(path.name + ".tmp")
    staged.write_text(json.dumps(result, ensure_ascii=False, sort_keys=True, indent=2) + "\n", encoding="utf-8")
    os.chmod(staged, 0o644)
    os.replace(staged, path)


class Session:
    def __init__(self, base: str):
        self.base = base.rstrip("/")
        self.cookies = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.cookies))
        self.csrf = ""

    def request(self, method: str, path: str, *, value: Any | None = None, bearer: str = "",
                csrf: bool = False, expected: tuple[int, ...] = (200,)) -> tuple[int, dict[str, Any], dict[str, str]]:
        data = json.dumps(value, separators=(",", ":")).encode() if value is not None else None
        headers = {"Accept": "application/json"}
        if data is not None:
            headers["Content-Type"] = "application/json"
        if bearer:
            headers["Authorization"] = f"Bearer {bearer}"
        if csrf:
            headers["X-CSRF-Token"] = self.csrf
        request = urllib.request.Request(self.base + path, data=data, headers=headers, method=method)
        try:
            response = self.opener.open(request, timeout=30)
            status, payload, response_headers = response.status, response.read(1024 * 1024), dict(response.headers.items())
        except urllib.error.HTTPError as error:
            status, payload, response_headers = error.code, error.read(1024 * 1024), dict(error.headers.items())
        document = json.loads(payload or b"{}")
        if status not in expected:
            code = document.get("error", {}).get("code", "unexpected-status")
            raise RuntimeError(f"http-failed:{method}:{path}:{status}:{code}")
        return status, document, {key.lower(): value for key, value in response_headers.items()}

    def login(self, username: str, password: str) -> None:
        _, document, _ = self.request("POST", "/api/v2/login", value={"username": username, "password": password, "remember": False})
        self.csrf = document.get("csrf", "")
        if not self.csrf:
            raise RuntimeError("login-missing-csrf")


def wait_http(base: str, container: str, seconds: int) -> dict[str, Any]:
    deadline = time.monotonic() + seconds
    last = "not-ready"
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(base + "/api/health", timeout=2) as response:
                if response.status == 200:
                    return json.loads(response.read())
        except Exception as error:
            last = str(error)
        time.sleep(0.25)
    logs = run(["docker", "logs", "--tail", "120", container], check=False)
    raise RuntimeError(f"health-timeout:{last}:{(logs.stderr or logs.stdout)[-1600:]}")


def db_snapshot(path: pathlib.Path) -> dict[str, Any]:
    connection = sqlite3.connect(f"file:{path}?mode=ro", uri=True, timeout=5)
    try:
        connection.execute("PRAGMA query_only=ON")
        return {
            "schema": int(connection.execute("SELECT max(version) FROM schema_migrations").fetchone()[0]),
            "quick_check": connection.execute("PRAGMA quick_check").fetchone()[0],
            "foreign_key_issues": len(connection.execute("PRAGMA foreign_key_check").fetchall()),
            "enrollments": int(connection.execute("SELECT count(*) FROM sync_device_enrollments").fetchone()[0]),
            "active_tokens": int(connection.execute("SELECT count(*) FROM sync_tokens WHERE revoked=0").fetchone()[0]),
            "revoked_tokens": int(connection.execute("SELECT count(*) FROM sync_tokens WHERE revoked=1").fetchone()[0]),
            "acknowledged_enrollments": int(connection.execute("SELECT count(*) FROM sync_device_enrollments WHERE state='acknowledged' AND token_ciphertext IS NULL AND token_nonce IS NULL").fetchone()[0]),
        }
    finally:
        connection.close()


def token_state(path: pathlib.Path, token_id: str) -> tuple[int, int, int, int]:
    connection = sqlite3.connect(f"file:{path}?mode=ro", uri=True, timeout=5)
    try:
        return connection.execute(
            "SELECT t.revoked,length(e.token_ciphertext),length(e.token_nonce),length(e.user_code_hash) FROM sync_tokens t JOIN sync_device_enrollments e ON e.issued_token_id=t.id WHERE t.id=?",
            (token_id,),
        ).fetchone()
    finally:
        connection.close()


def expire_enrollment(path: pathlib.Path, enrollment_id: str) -> None:
    connection = sqlite3.connect(path, timeout=5)
    try:
        changed = connection.execute("UPDATE sync_device_enrollments SET created=1,expires=2 WHERE id=?", (enrollment_id,)).rowcount
        connection.commit()
        if changed != 1:
            raise RuntimeError("enrollment-expiry-update-failed")
    finally:
        connection.close()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--server-image", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--port", type=int, default=18110)
    parser.add_argument("--health-seconds", type=int, default=45)
    parser.add_argument("--expected-schema", type=int, default=60,
                        help="schema the candidate image should converge on; later "
                             "consolidated images legitimately report a higher value")
    args = parser.parse_args()
    if os.geteuid() != 0:
        raise SystemExit("schema60-sync-pairing-e2e-requires-root")

    output = pathlib.Path(args.output).resolve()
    nonce = f"{os.getpid()}-{secrets.token_hex(4)}"
    container = f"shnas-schema60-pairing-{nonce}"
    temp = pathlib.Path(tempfile.mkdtemp(prefix="shnas-schema60-pairing-", dir="/tmp"))
    data = temp / "data"
    data.mkdir(mode=0o700)
    admin_password = "Admin9!" + secrets.token_urlsafe(24)
    server_secret = secrets.token_urlsafe(48)
    result: dict[str, Any] = {
        "v": 1,
        "kind": "shnas-schema60-sync-pairing-e2e",
        "server_image": args.server_image,
        "server_image_id": image_id(args.server_image),
        "checks": [],
    }
    checks: list[dict[str, Any]] = result["checks"]
    try:
        uid, gid = uid_gid(args.server_image)
        os.chown(data, uid, gid)
        run([
            "docker", "run", "-d", "--name", container, "--read-only", "--cap-drop", "ALL",
            "--security-opt", "no-new-privileges:true", "--tmpfs", "/tmp:rw,noexec,nosuid,size=64m",
            "-p", f"127.0.0.1:{args.port}:8080", "-e", "NAS_ROOT=/data", "-e", "NAS_DB=/data/.shnas.db",
            "-e", f"NAS_SECRET={server_secret}", "-e", "NAS_USER=e2e_admin", "-e", f"NAS_PASSWORD={admin_password}",
            "-v", f"{data}:/data", args.server_image,
        ])
        base = f"http://127.0.0.1:{args.port}"
        health = wait_http(base, container, args.health_seconds)
        add(checks, "candidate-health", health.get("status") == "ok", {"status": health.get("status")})

        browser = Session(base)
        browser.login("e2e_admin", admin_password)
        client = Session(base)
        secret = secrets.token_urlsafe(54)
        challenge = base64.urlsafe_b64encode(hashlib.sha256(secret.encode()).digest()).rstrip(b"=").decode()
        _, started, start_headers = client.request("POST", "/api/v2/sync/enroll/start", value={
            "v": 1, "name": "E2E workstation", "ttl_days": 30, "secret_challenge": challenge,
        }, expected=(201,))
        enrollment_id, user_code = started["id"], started["user_code"]
        contract_ok = (
            started.get("v") == 1 and len(user_code) == 9 and started.get("interval") == 5
            and started.get("expires_in") == 600 and start_headers.get("cache-control") == "private, no-store"
        )
        add(checks, "public-start-minimal-no-store", contract_ok, {"v": started.get("v"), "interval": started.get("interval"), "expires_in": started.get("expires_in"), "cache_control": start_headers.get("cache-control")})

        poll_body = {"v": 1, "id": enrollment_id, "client_secret": secret}
        wrong_body = {"v": 1, "id": enrollment_id, "client_secret": secrets.token_urlsafe(54)}
        wrong_status, _, _ = client.request("POST", "/api/v2/sync/enroll/poll", value=wrong_body, expected=(401,))
        pending_status, pending, _ = client.request("POST", "/api/v2/sync/enroll/poll", value=poll_body, expected=(202,))
        add(checks, "secret-bound-pending-poll", wrong_status == 401 and pending_status == 202 and pending.get("status") == "pending", {"wrong_secret": wrong_status, "pending": pending_status})

        encoded_code = urllib.parse.quote(user_code, safe="")
        _, status_doc, _ = browser.request("GET", f"/api/v2/sync/enroll/status?code={encoded_code}")
        status_keys = {"v", "user_code", "name", "ttl_days", "state", "created", "expires", "request_id"}
        status_minimal = set(status_doc) == status_keys and isinstance(status_doc.get("request_id"), str)
        add(checks, "authenticated-code-review", status_minimal and status_doc.get("state") == "pending", {"state": status_doc.get("state"), "minimal": status_minimal})
        browser.request("POST", "/api/v2/sync/enroll/approve", value={"v": 1, "user_code": user_code}, csrf=True)

        time.sleep(5.1)
        _, delivered, delivery_headers = client.request("POST", "/api/v2/sync/enroll/poll", value=poll_body)
        token, token_id = delivered["token"], delivered["token_id"]
        before = token_state(data / ".shnas.db", token_id)
        pre_ack_status, _, _ = client.request("GET", "/api/v2/sync/changes?scope=home&cursor=0&limit=1&prefix=", bearer=token, expected=(401,))
        add(checks, "delivery-encrypted-and-inactive-before-ack", before == (1, len(token.encode()) + 16, 12, 32) and pre_ack_status == 401 and delivery_headers.get("cache-control") == "private, no-store", {"revoked": before[0], "ciphertext_bytes": before[1], "nonce_bytes": before[2], "code_hash_bytes": before[3], "pre_ack_http": pre_ack_status, "cache_control": delivery_headers.get("cache-control")})

        time.sleep(5.1)
        _, repeated, _ = client.request("POST", "/api/v2/sync/enroll/poll", value=poll_body)
        add(checks, "delivery-retry-stable-until-ack", repeated.get("token") == token and repeated.get("token_id") == token_id, {"same_token": repeated.get("token") == token, "same_id": repeated.get("token_id") == token_id})
        client.request("POST", "/api/v2/sync/enroll/ack", value=poll_body)
        sync_status, sync_doc, _ = client.request("GET", "/api/v2/sync/changes?scope=home&cursor=0&limit=1&prefix=", bearer=token)
        replay_status, _, _ = client.request("POST", "/api/v2/sync/enroll/ack", value=poll_body)
        after_ack = db_snapshot(data / ".shnas.db")
        add(checks, "ack-atomically-activates-token-and-is-idempotent", sync_status == 200 and sync_doc.get("v") == 1 and replay_status == 200 and after_ack["acknowledged_enrollments"] == 1 and after_ack["active_tokens"] == 1, {"sync_http": sync_status, "replay_ack_http": replay_status, "acknowledged_enrollments": after_ack["acknowledged_enrollments"], "active_tokens": after_ack["active_tokens"]})

        expire_enrollment(data / ".shnas.db", enrollment_id)
        receipt_probe_secret = secrets.token_urlsafe(54)
        receipt_probe_challenge = base64.urlsafe_b64encode(hashlib.sha256(receipt_probe_secret.encode()).digest()).rstrip(b"=").decode()
        _, receipt_probe, _ = client.request("POST", "/api/v2/sync/enroll/start", value={"v": 1, "name": "Receipt cleanup probe", "ttl_days": 30, "secret_challenge": receipt_probe_challenge}, expected=(201,))
        still_active_http, _, _ = client.request("GET", "/api/v2/sync/changes?scope=home&cursor=0&limit=1&prefix=", bearer=token)
        receipt_db = db_snapshot(data / ".shnas.db")
        add(checks, "acknowledged-receipt-expiry-keeps-token-active", still_active_http == 200 and receipt_db["acknowledged_enrollments"] == 0 and receipt_db["active_tokens"] == 1, {"sync_http": still_active_http, "acknowledged_enrollments": receipt_db["acknowledged_enrollments"], "active_tokens": receipt_db["active_tokens"]})
        browser.request("POST", "/api/v2/sync/enroll/deny", value={"v": 1, "user_code": receipt_probe["user_code"]}, csrf=True)
        client.request("POST", "/api/v2/sync/enroll/poll", value={"v": 1, "id": receipt_probe["id"], "client_secret": receipt_probe_secret}, expected=(403,))

        revoke_status, revoke_doc, _ = client.request("DELETE", "/api/v2/sync/token/self", bearer=token)
        revoked_status, _, _ = client.request("GET", "/api/v2/sync/changes?scope=home&cursor=0&limit=1&prefix=", bearer=token, expected=(401,))
        add(checks, "client-self-unpair-revokes-server-token", revoke_status == 200 and revoke_doc.get("revoked") is True and revoked_status == 401, {"revoke_http": revoke_status, "after_revoke_http": revoked_status})

        denied_secret = secrets.token_urlsafe(54)
        denied_challenge = base64.urlsafe_b64encode(hashlib.sha256(denied_secret.encode()).digest()).rstrip(b"=").decode()
        _, denied_start, _ = client.request("POST", "/api/v2/sync/enroll/start", value={"v": 1, "name": "Denied device", "ttl_days": 30, "secret_challenge": denied_challenge}, expected=(201,))
        browser.request("POST", "/api/v2/sync/enroll/deny", value={"v": 1, "user_code": denied_start["user_code"]}, csrf=True)
        denied_http, denied_doc, _ = client.request("POST", "/api/v2/sync/enroll/poll", value={"v": 1, "id": denied_start["id"], "client_secret": denied_secret}, expected=(403,))
        add(checks, "browser-denial-is-final", denied_http == 403 and denied_doc.get("status") == "denied", {"http": denied_http, "status": denied_doc.get("status")})

        unacked_secret = secrets.token_urlsafe(54)
        unacked_challenge = base64.urlsafe_b64encode(hashlib.sha256(unacked_secret.encode()).digest()).rstrip(b"=").decode()
        _, unacked_start, _ = client.request("POST", "/api/v2/sync/enroll/start", value={"v": 1, "name": "Abandoned device", "ttl_days": 30, "secret_challenge": unacked_challenge}, expected=(201,))
        browser.request("POST", "/api/v2/sync/enroll/approve", value={"v": 1, "user_code": unacked_start["user_code"]}, csrf=True)
        _, unacked_delivery, _ = client.request("POST", "/api/v2/sync/enroll/poll", value={"v": 1, "id": unacked_start["id"], "client_secret": unacked_secret})
        expire_enrollment(data / ".shnas.db", unacked_start["id"])
        cleanup_secret = secrets.token_urlsafe(54)
        cleanup_challenge = base64.urlsafe_b64encode(hashlib.sha256(cleanup_secret.encode()).digest()).rstrip(b"=").decode()
        _, cleanup_start, _ = client.request("POST", "/api/v2/sync/enroll/start", value={"v": 1, "name": "Cleanup trigger", "ttl_days": 30, "secret_challenge": cleanup_challenge}, expected=(201,))
        abandoned_http, _, _ = client.request("GET", "/api/v2/sync/changes?scope=home&cursor=0&limit=1&prefix=", bearer=unacked_delivery["token"], expected=(401,))
        connection = sqlite3.connect(f"file:{data / '.shnas.db'}?mode=ro", uri=True, timeout=5)
        try:
            abandoned_state = connection.execute("SELECT revoked FROM sync_tokens WHERE id=?", (unacked_delivery["token_id"],)).fetchone()[0]
            abandoned_enrollments = connection.execute("SELECT count(*) FROM sync_device_enrollments WHERE id=?", (unacked_start["id"],)).fetchone()[0]
        finally:
            connection.close()
        add(checks, "expired-unacknowledged-delivery-is-revoked", abandoned_http == 401 and abandoned_state == 1 and abandoned_enrollments == 0, {"http": abandoned_http, "revoked": abandoned_state, "enrollments": abandoned_enrollments})
        browser.request("POST", "/api/v2/sync/enroll/deny", value={"v": 1, "user_code": cleanup_start["user_code"]}, csrf=True)
        client.request("POST", "/api/v2/sync/enroll/poll", value={"v": 1, "id": cleanup_start["id"], "client_secret": cleanup_secret}, expected=(403,))

        db = db_snapshot(data / ".shnas.db")
        raw = b"".join(path.read_bytes() for path in (data / ".shnas.db", data / ".shnas.db-wal") if path.exists())
        plaintext_values = (secret, user_code, token, receipt_probe_secret, receipt_probe["user_code"], denied_secret, denied_start["user_code"], unacked_secret, unacked_start["user_code"], unacked_delivery["token"], cleanup_secret, cleanup_start["user_code"])
        plaintext_absent = all(value.encode() not in raw for value in plaintext_values)
        add(checks, "database-integrity-and-no-plaintext-pairing-secrets", db["schema"] == args.expected_schema and db["quick_check"] == "ok" and db["foreign_key_issues"] == 0 and db["enrollments"] == 0 and db["acknowledged_enrollments"] == 0 and db["active_tokens"] == 0 and plaintext_absent, {**db, "expected_schema": args.expected_schema, "plaintext_secret_hits": 0 if plaintext_absent else 1})
    except Exception as error:
        result["error"] = str(error)
    finally:
        run(["docker", "rm", "-f", container], check=False)
        shutil.rmtree(temp, ignore_errors=True)

    result["passed"] = "error" not in result and all(check["passed"] for check in checks)
    result["summary"] = {"passed": sum(1 for check in checks if check["passed"]), "total": len(checks)}
    write_result(output, result)
    if not result["passed"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
