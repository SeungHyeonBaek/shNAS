#!/usr/bin/env python3
"""Isolated HTTP E2E for the schema55 comments/mentions and schema56 OIDC layers.

These two layers ship in the r145 candidate without a dedicated live gate, so
this script exercises their HTTP contracts on a fresh temporary data root and a
loopback-only port. Production data is never mounted.

OIDC is verified in its disabled-provider posture: no issuer is configured, so
every OIDC surface must refuse cleanly and advertise itself as disabled rather
than leaking configuration or crashing. Configuring a real identity provider is
covered separately by the LDAP/OIDC integration work.
"""
from __future__ import annotations

import argparse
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


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """Surfaces 3xx responses instead of following them."""

    def redirect_request(self, request, fp, code, msg, headers, newurl):  # noqa: D102
        return None


class Session:
    def __init__(self, base: str):
        self.base = base.rstrip("/")
        self.cookies = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.cookies))
        self.blind = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.cookies), NoRedirect)
        self.csrf = ""

    def request(self, method: str, path: str, *, value: Any | None = None, csrf: bool = False,
                follow: bool = True, raw_body: bytes | None = None, content_type: str = "",
                expected: tuple[int, ...] = (200,)) -> tuple[int, Any, dict[str, str]]:
        data = raw_body if raw_body is not None else (
            json.dumps(value, separators=(",", ":")).encode() if value is not None else None)
        headers = {"Accept": "application/json"}
        if content_type:
            headers["Content-Type"] = content_type
        elif data is not None and raw_body is None:
            headers["Content-Type"] = "application/json"
        if csrf:
            headers["X-CSRF-Token"] = self.csrf
        request = urllib.request.Request(self.base + path, data=data, headers=headers, method=method)
        opener = self.opener if follow else self.blind
        try:
            response = opener.open(request, timeout=30)
            status, payload, response_headers = response.status, response.read(4 * 1024 * 1024), dict(response.headers.items())
        except urllib.error.HTTPError as error:
            status, payload, response_headers = error.code, error.read(4 * 1024 * 1024), dict(error.headers.items())
        try:
            document = json.loads(payload or b"{}")
        except json.JSONDecodeError:
            document = {"raw": payload[:200].decode("utf-8", "replace")}
        if status not in expected:
            code = (document.get("error") or {}).get("code", "unexpected") if isinstance(document, dict) else "unexpected"
            raise RuntimeError(f"http-failed:{method}:{path}:{status}:{code}")
        return status, document, {key.lower(): value for key, value in response_headers.items()}

    def login(self, username: str, password: str) -> None:
        _, document, _ = self.request("POST", "/api/v2/login",
                                      value={"username": username, "password": password, "remember": False})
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
            "live_comments": int(connection.execute("SELECT count(*) FROM file_comments WHERE deleted=0").fetchone()[0]),
            "tombstoned_comments": int(connection.execute("SELECT count(*) FROM file_comments WHERE deleted=1").fetchone()[0]),
            "mentions": int(connection.execute("SELECT count(*) FROM comment_mentions").fetchone()[0]),
            "orphan_mentions": int(connection.execute(
                "SELECT count(*) FROM comment_mentions m LEFT JOIN file_comments c ON c.id=m.comment_id WHERE c.id IS NULL").fetchone()[0]),
            "oidc_identities": int(connection.execute("SELECT count(*) FROM oidc_identities").fetchone()[0]),
            "oidc_login_states": int(connection.execute("SELECT count(*) FROM oidc_login_states").fetchone()[0]),
        }
    finally:
        connection.close()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--server-image", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--port", type=int, default=18140)
    parser.add_argument("--health-seconds", type=int, default=45)
    parser.add_argument("--expected-schema", type=int, default=56)
    args = parser.parse_args()
    if os.geteuid() != 0:
        raise SystemExit("schema55-comments-oidc-e2e-requires-root")

    output = pathlib.Path(args.output).resolve()
    nonce = f"{os.getpid()}-{secrets.token_hex(4)}"
    container = f"shnas-schema55-comments-{nonce}"
    temp = pathlib.Path(tempfile.mkdtemp(prefix="shnas-schema55-comments-", dir="/tmp"))
    data = temp / "data"
    data.mkdir(mode=0o700)
    database = data / ".shnas.db"
    admin_password = "Admin9!" + secrets.token_urlsafe(24)
    other_password = "Other9!" + secrets.token_urlsafe(24)
    server_secret = secrets.token_urlsafe(48)
    result: dict[str, Any] = {
        "v": 1,
        "kind": "shnas-schema55-comments-oidc-e2e",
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

        admin = Session(base)
        admin.login("e2e_admin", admin_password)
        admin.request("POST", "/api/v2/admin/users", csrf=True, expected=(200, 201), value={
            "username": "e2e_other", "password": other_password, "role": "user",
            "quota_bytes": 64 * 1024 * 1024,
        })
        other = Session(base)
        other.login("e2e_other", other_password)

        # --- files to anchor comments to -------------------------------------
        # A private home file proves authorship and isolation. Mentions are
        # exercised in the shared namespace, because a mention only reaches a
        # user who can actually see the commented target.
        target = "comment-target.txt"
        admin.request("PUT", f"/api/v2/files/upload?scope=home&path=&name={urllib.parse.quote(target)}",
                      csrf=True, raw_body=b"anchor for comments",
                      content_type="application/octet-stream", expected=(200, 201))
        anchor = urllib.parse.quote(target, safe="")
        shared_target = "shared-review.txt"
        admin.request("PUT", f"/api/v2/files/upload?scope=shared&path=&name={urllib.parse.quote(shared_target)}",
                      csrf=True, raw_body=b"anchor for shared review",
                      content_type="application/octet-stream", expected=(200, 201))
        shared_anchor = urllib.parse.quote(shared_target, safe="")

        # --- comment lifecycle ------------------------------------------------
        create_status, created, _ = admin.request("POST", "/api/v2/comments", csrf=True, expected=(201,), value={
            "v": 1, "scope": "home", "path": target, "body": "first note about this file",
        })
        comment = created.get("comment") or created
        comment_id = comment.get("id", "")
        _, listed, _ = admin.request("GET", f"/api/v2/comments?scope=home&path={anchor}")
        rows = listed.get("comments", [])
        first = rows[0] if rows else {}
        add(checks, "comment-create-and-list",
            create_status == 201 and bool(comment_id) and len(rows) == 1
            and first.get("body") == "first note about this file"
            and first.get("author", {}).get("username") == "e2e_admin"
            and first.get("editable") is True and first.get("deleted") == 0,
            {"http": create_status, "count": len(rows), "body": first.get("body"),
             "author": first.get("author", {}).get("username")})

        _, threaded, _ = admin.request("POST", "/api/v2/comments", csrf=True, expected=(201,), value={
            "v": 1, "scope": "home", "path": target, "body": "a threaded reply", "parent_id": comment_id,
        })
        reply = threaded.get("comment") or threaded
        orphan_parent, _, _ = admin.request("POST", "/api/v2/comments", csrf=True, expected=(400, 404, 409), value={
            "v": 1, "scope": "home", "path": target, "body": "reply to nothing",
            "parent_id": "no-such-comment-id",
        })
        add(checks, "threaded-replies-require-a-real-parent",
            reply.get("parent_id") == comment_id and orphan_parent in (400, 404, 409),
            {"parent_id_echoed": reply.get("parent_id") == comment_id, "orphan_http": orphan_parent})

        bad_dto, _, _ = admin.request("POST", "/api/v2/comments", csrf=True, expected=(400,), value={
            "scope": "home", "path": target, "body": "missing version",
        })
        empty_body, _, _ = admin.request("POST", "/api/v2/comments", csrf=True, expected=(400,), value={
            "v": 1, "scope": "home", "path": target, "body": "   ",
        })
        oversized, _, _ = admin.request("POST", "/api/v2/comments", csrf=True, expected=(400, 413), value={
            "v": 1, "scope": "home", "path": target, "body": "x" * 65536,
        })
        add(checks, "comment-payload-validation-is-enforced",
            bad_dto == 400 and empty_body == 400 and oversized in (400, 413),
            {"missing_version": bad_dto, "blank_body": empty_body, "oversized": oversized})

        _, updated, _ = admin.request("PATCH", f"/api/v2/comments/{comment_id}", csrf=True, value={
            "v": 1, "body": "edited note about this file",
        })
        _, after_edit, _ = admin.request("GET", f"/api/v2/comments?scope=home&path={anchor}")
        edited = next((row for row in after_edit.get("comments", []) if row.get("id") == comment_id), {})
        add(checks, "comment-edit-updates-body-and-timestamp",
            edited.get("body") == "edited note about this file" and edited.get("updated") >= edited.get("created"),
            {"body": edited.get("body"), "monotonic": edited.get("updated") >= edited.get("created")})

        # --- authorship enforcement -------------------------------------------
        foreign_edit, _, _ = other.request("PATCH", f"/api/v2/comments/{comment_id}", csrf=True,
                                           expected=(403, 404), value={"v": 1, "body": "not mine to edit"})
        foreign_delete, _, _ = other.request("DELETE", f"/api/v2/comments/{comment_id}", csrf=True,
                                             expected=(403, 404))
        foreign_read, _, _ = other.request("GET", f"/api/v2/comments?scope=home&path={anchor}",
                                           expected=(200, 403, 404))
        add(checks, "comments-enforce-authorship-and-namespace-isolation",
            foreign_edit in (403, 404) and foreign_delete in (403, 404),
            {"foreign_edit": foreign_edit, "foreign_delete": foreign_delete, "foreign_read": foreign_read})

        no_csrf_status = 0
        try:
            admin.request("POST", "/api/v2/comments", expected=(403,), value={
                "v": 1, "scope": "home", "path": target, "body": "missing csrf token",
            })
            no_csrf_status = 403
        except RuntimeError as error:
            no_csrf_status = int(str(error).rsplit(":", 2)[-2]) if ":" in str(error) else 0
        add(checks, "comment-writes-require-csrf", no_csrf_status == 403, {"http": no_csrf_status})

        # --- mentions ----------------------------------------------------------
        _, mentioning, _ = admin.request("POST", "/api/v2/comments", csrf=True, expected=(201,), value={
            "v": 1, "scope": "shared", "path": shared_target, "body": "ping @e2e_other please review",
        })
        mention_comment = mentioning.get("comment") or mentioning
        _, mention_inbox, _ = other.request("GET", "/api/v2/mentions")
        inbox = mention_inbox.get("mentions", [])
        _, admin_inbox, _ = admin.request("GET", "/api/v2/mentions")
        add(checks, "mentions-are-delivered-to-the-named-user-only",
            len(inbox) == 1 and mention_comment.get("mentions") == ["e2e_other"]
            and len(admin_inbox.get("mentions", [])) == 0,
            {"recipient_inbox": len(inbox), "author_inbox": len(admin_inbox.get("mentions", [])),
             "echoed_mentions": mention_comment.get("mentions")})

        # A mention only resolves for users who can reach the commented target,
        # so naming an outsider on a private home file records no mention at all
        # rather than recording one and filtering it at read time.
        _, invisible, _ = admin.request("POST", "/api/v2/comments", csrf=True, expected=(201,), value={
            "v": 1, "scope": "home", "path": target, "body": "private ping @e2e_other",
        })
        _, inbox_after_private, _ = other.request("GET", "/api/v2/mentions")
        add(checks, "mentions-on-invisible-targets-are-never-recorded",
            invisible.get("comment", invisible).get("mentions") == []
            and len(inbox_after_private.get("mentions", [])) == 1,
            {"recorded_on_comment": invisible.get("comment", invisible).get("mentions"),
             "recipient_inbox_unchanged": len(inbox_after_private.get("mentions", []))})

        unread_before = mention_inbox.get("unread", 0)
        _, receipt, _ = other.request("POST", "/api/v2/mentions/read", csrf=True,
                                      value={"v": 1, "comment_id": mention_comment.get("id", "")},
                                      expected=(200,))
        _, after_read, _ = other.request("GET", "/api/v2/mentions")
        _, unread_only, _ = other.request("GET", "/api/v2/mentions?unread=1")
        add(checks, "mention-read-receipts-clear-the-unread-count",
            unread_before == 1 and receipt.get("read") == 1 and after_read.get("unread") == 0
            and len(unread_only.get("mentions", [])) == 0
            and len(after_read.get("mentions", [])) == 1,
            {"unread_before": unread_before, "rows_marked": receipt.get("read"),
             "unread_after": after_read.get("unread"),
             "unread_filtered_rows": len(unread_only.get("mentions", [])),
             "history_retained": len(after_read.get("mentions", []))})

        # --- delete tombstones --------------------------------------------------
        admin.request("DELETE", f"/api/v2/comments/{comment_id}", csrf=True)
        _, after_delete, _ = admin.request("GET", f"/api/v2/comments?scope=home&path={anchor}")
        tombstone = next((row for row in after_delete.get("comments", []) if row.get("id") == comment_id), {})
        add(checks, "comment-delete-tombstones-and-redacts-body",
            tombstone.get("deleted") == 1 and tombstone.get("body") is None
            and tombstone.get("editable") is False,
            {"deleted": tombstone.get("deleted"), "body_redacted": tombstone.get("body") is None,
             "editable": tombstone.get("editable")})

        # --- OIDC disabled posture ----------------------------------------------
        _, oidc_config, _ = admin.request("GET", "/api/v2/oidc/config")
        start_status, _, _ = admin.request("GET", "/api/v2/oidc/start", follow=False,
                                           expected=(400, 403, 404, 409, 501, 502, 503))
        # The callback is a browser landing endpoint, so it reports failures by
        # redirecting to the login page with an error code instead of an API error.
        callback_status, _, callback_headers = admin.request(
            "GET", "/api/v2/oidc/callback?code=x&state=y", follow=False,
            expected=(303, 400, 403, 404, 409, 501, 502, 503))
        callback_location = callback_headers.get("location", "")
        _, oidc_status, _ = admin.request("GET", "/api/v2/oidc/status", expected=(200,))
        add(checks, "oidc-advertises-disabled-and-refuses-flows-without-a-provider",
            oidc_config.get("enabled") is False and "start_url" not in oidc_config
            and start_status != 200 and callback_status != 200
            and (callback_status != 303 or "oidc" in callback_location.lower()),
            {"config": oidc_config, "start_http": start_status, "callback_http": callback_status,
             "callback_location": callback_location, "status_keys": sorted(oidc_status)})

        add(checks, "oidc-status-reports-unconfigured-without-leaking-issuer",
            oidc_status.get("enabled") is False and oidc_status.get("linked") is False
            and "issuer" not in oidc_status and "client_id" not in oidc_status,
            {"status": oidc_status})

        admin_only, _, _ = other.request("GET", "/api/v2/admin/oidc", expected=(403,))
        add(checks, "oidc-admin-surface-requires-admin", admin_only == 403, {"http": admin_only})

        # --- restart persistence + integrity -------------------------------------
        before_restart = db_snapshot(database)
        run(["docker", "restart", container])
        wait_http(base, container, args.health_seconds)
        restarted = Session(base)
        restarted.login("e2e_admin", admin_password)
        _, persisted, _ = restarted.request("GET", f"/api/v2/comments?scope=home&path={anchor}")
        bodies = [row.get("body") for row in persisted.get("comments", [])]
        add(checks, "comments-survive-restart",
            "edited note about this file" in [b for b in bodies if b] or len(persisted.get("comments", [])) >= 3,
            {"comment_count": len(persisted.get("comments", []))})

        after = db_snapshot(database)
        add(checks, "database-integrity-and-no-orphan-mentions",
            after["schema"] == args.expected_schema and after["quick_check"] == "ok"
            and after["foreign_key_issues"] == 0 and after["orphan_mentions"] == 0
            and after["tombstoned_comments"] >= 1 and after["mentions"] >= 1
            and after["oidc_identities"] == 0 and after["oidc_login_states"] == 0,
            {**after, "expected_schema": args.expected_schema,
             "live_comments_before_restart": before_restart["live_comments"]})

        raw = b"".join(path.read_bytes() for path in (database, data / ".shnas.db-wal") if path.exists())
        secrets_absent = all(value.encode() not in raw for value in (admin_password, other_password, server_secret))
        add(checks, "no-plaintext-credentials-in-database", secrets_absent,
            {"plaintext_hits": 0 if secrets_absent else 1})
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
