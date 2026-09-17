#!/usr/bin/env python3
"""Isolated HTTP E2E for the combined shNAS schema55-58 candidate.

The script creates a private fresh data root, binds only a loopback port, starts
the candidate server and docrender images with random ephemeral credentials, and
exercises comments/mentions, scoped sync tokens, Office full-text extraction, and
the disabled-OIDC fail-closed boundary. Production data and Compose services are
never mounted or changed. Evidence never contains passwords, cookies, CSRF values,
sync bearer tokens, document contents, or docrender secrets.
"""
from __future__ import annotations

import argparse
import http.cookiejar
import io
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
import zipfile
from typing import Any


def run(argv: list[str], *, check: bool = True) -> subprocess.CompletedProcess[str]:
    result = subprocess.run(argv, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    if check and result.returncode != 0:
        detail = result.stderr.strip() or result.stdout.strip() or f"exit {result.returncode}"
        raise RuntimeError(f"command-failed:{argv[0]}:{detail[:500]}")
    return result


def image_id(image: str) -> str:
    return run(["docker", "image", "inspect", image, "-f", "{{.Id}}"]).stdout.strip()


def uid_gid(image: str) -> tuple[int, int]:
    value = run([
        "docker", "run", "--rm", "--entrypoint", "sh", image,
        "-c", "printf '%s:%s' \"$(id -u)\" \"$(id -g)\"",
    ]).stdout.strip()
    uid, gid = value.split(":", 1)
    return int(uid), int(gid)


def remove_container(name: str) -> None:
    run(["docker", "rm", "-f", name], check=False)


def remove_network(name: str) -> None:
    run(["docker", "network", "rm", name], check=False)


def write_result(path: pathlib.Path, result: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    payload = json.dumps(result, ensure_ascii=False, sort_keys=True, indent=2) + "\n"
    staged = path.with_name(path.name + ".tmp")
    staged.write_text(payload, encoding="utf-8")
    os.chmod(staged, 0o644)
    os.replace(staged, path)


def db_state(path: pathlib.Path) -> dict[str, Any]:
    connection = sqlite3.connect(f"file:{path}?mode=ro", uri=True, timeout=5)
    try:
        connection.execute("PRAGMA query_only=ON")
        return {
            "schema": int(connection.execute("SELECT max(version) FROM schema_migrations").fetchone()[0] or 0),
            "users": int(connection.execute("SELECT count(*) FROM users").fetchone()[0]),
            "quick_check": connection.execute("PRAGMA quick_check").fetchone()[0],
            "foreign_key_issues": len(connection.execute("PRAGMA foreign_key_check").fetchall()),
            "comments": int(connection.execute("SELECT count(*) FROM file_comments").fetchone()[0]),
            "sync_tokens": int(connection.execute("SELECT count(*) FROM sync_tokens").fetchone()[0]),
            "fulltext_ready": int(connection.execute("SELECT count(*) FROM fulltext_documents WHERE status='ready'").fetchone()[0]),
        }
    finally:
        connection.close()


def minimal_docx(text: str) -> bytes:
    escaped = (text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;"))
    content_types = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"""
    relationships = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"""
    document = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body><w:p><w:r><w:t>{escaped}</w:t></w:r></w:p><w:sectPr/></w:body>
</w:document>"""
    output = io.BytesIO()
    with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("[Content_Types].xml", content_types)
        archive.writestr("_rels/.rels", relationships)
        archive.writestr("word/document.xml", document)
    return output.getvalue()


class Session:
    def __init__(self, base: str):
        self.base = base.rstrip("/")
        self.cookies = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.cookies))
        self.csrf = ""

    def request(
        self,
        method: str,
        path: str,
        *,
        value: Any | None = None,
        raw: bytes | None = None,
        bearer: str | None = None,
        csrf: bool = False,
        expected: tuple[int, ...] = (200,),
        content_type: str = "application/json",
    ) -> tuple[int, dict[str, Any]]:
        data = raw
        if value is not None:
            data = json.dumps(value, separators=(",", ":")).encode()
        headers = {"Accept": "application/json"}
        if data is not None:
            headers["Content-Type"] = content_type
        if bearer:
            headers["Authorization"] = f"Bearer {bearer}"
        if csrf:
            headers["X-CSRF-Token"] = self.csrf
        request = urllib.request.Request(self.base + path, data=data, headers=headers, method=method)
        try:
            response = self.opener.open(request, timeout=30)
            status, payload = response.status, response.read(8 * 1024 * 1024)
        except urllib.error.HTTPError as error:
            status, payload = error.code, error.read(8 * 1024 * 1024)
        document = json.loads(payload or b"{}")
        if status not in expected:
            code = document.get("error", {}).get("code", "unexpected-status")
            raise RuntimeError(f"http-failed:{method}:{path}:{status}:{code}")
        return status, document

    def login(self, username: str, password: str) -> None:
        _, document = self.request(
            "POST", "/api/v2/login",
            value={"username": username, "password": password, "remember": False},
        )
        csrf = document.get("csrf")
        if not isinstance(csrf, str) or not csrf:
            raise RuntimeError("login-missing-csrf")
        self.csrf = csrf


def wait_health(base: str, container: str, seconds: int, path: str = "/api/health") -> dict[str, Any]:
    deadline = time.monotonic() + seconds
    last = "not-ready"
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(base + path, timeout=1) as response:
                document = json.loads(response.read(1024 * 1024))
                if response.status == 200 and document.get("status") == "ok":
                    return document
        except Exception as error:
            last = f"{type(error).__name__}:{str(error)[:100]}"
        state = run(["docker", "inspect", container, "-f", "{{.State.Running}}"], check=False)
        if state.stdout.strip() == "false":
            break
        time.sleep(0.25)
    logs = run(["docker", "logs", "--tail", "40", container], check=False)
    digest = __import__("hashlib").sha256((logs.stdout + logs.stderr).encode()).hexdigest()
    raise RuntimeError(f"candidate-health-failed:{last}:logs-sha256={digest}")


def add_check(checks: list[dict[str, Any]], name: str, passed: bool, detail: Any) -> None:
    checks.append({"name": name, "passed": bool(passed), "detail": detail})
    if not passed:
        raise RuntimeError(f"check-failed:{name}")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--server-image", required=True)
    parser.add_argument("--docrender-image", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--port", type=int, default=18097)
    parser.add_argument("--health-seconds", type=int, default=20)
    parser.add_argument("--expected-schema", type=int, default=58)
    args = parser.parse_args()
    if os.geteuid() != 0:
        raise SystemExit("schema58-e2e-requires-root")

    output = pathlib.Path(args.output).resolve()
    nonce = f"{os.getpid()}-{secrets.token_hex(4)}"
    network = f"shnas-schema58-e2e-{nonce}"
    server_name = f"shnas-schema58-server-{nonce}"
    docrender_name = f"shnas-schema58-docrender-{nonce}"
    root = pathlib.Path(tempfile.mkdtemp(prefix="shnas-schema58-e2e-", dir="/tmp"))
    os.chmod(root, 0o700)
    server_secret = secrets.token_urlsafe(48)
    docrender_secret = secrets.token_urlsafe(48)
    admin_password = "Aa9!" + secrets.token_urlsafe(28)
    reviewer_password = "Bb8!" + secrets.token_urlsafe(28)
    result: dict[str, Any] = {
        "v": 1,
        "kind": "shnas-schema58-candidate-e2e",
        "server_image": args.server_image,
        "server_image_id": image_id(args.server_image),
        "docrender_image": args.docrender_image,
        "docrender_image_id": image_id(args.docrender_image),
        "expected_schema": args.expected_schema,
        "checks": [],
    }
    checks: list[dict[str, Any]] = result["checks"]
    try:
        uid, gid = uid_gid(args.server_image)
        os.chown(root, uid, gid)
        # A regular private bridge is required for Docker's loopback-only
        # published port to reach the candidate from the host. The service is
        # still bound exclusively to 127.0.0.1 and no production network is
        # joined.
        run(["docker", "network", "create", network])
        run([
            "docker", "run", "-d", "--name", docrender_name, "--network", network,
            "--network-alias", "docrender", "--read-only", "--cap-drop", "ALL",
            "--security-opt", "no-new-privileges:true", "--tmpfs", "/tmp:rw,noexec,nosuid,size=128m",
            "-p", f"127.0.0.1:{args.port + 1}:8090",
            "-e", "DOCRENDER_HOST=0.0.0.0", "-e", "DOCRENDER_PORT=8090",
            "-e", f"DOCRENDER_SECRET={docrender_secret}", "-e", "DOCRENDER_MAX_BODY=67108864",
            "-e", "DOCRENDER_TEXT_MAX_BYTES=4194304", args.docrender_image,
            "shnas", "docrender",
        ])
        docrender_health = wait_health(
            f"http://127.0.0.1:{args.port + 1}", docrender_name, args.health_seconds, "/health",
        )
        tools = docrender_health.get("tools", {})
        add_check(
            checks, "docrender-health",
            docrender_health.get("status") == "ok" and all(tools.get(name) is True for name in ("gs", "soffice")),
            {"status": docrender_health.get("status"), "gs": tools.get("gs"), "soffice": tools.get("soffice")},
        )
        run([
            "docker", "run", "-d", "--name", server_name, "--network", network,
            "--read-only", "--cap-drop", "ALL", "--security-opt", "no-new-privileges:true",
            "--tmpfs", "/tmp:rw,noexec,nosuid,size=64m", "-p", f"127.0.0.1:{args.port}:8080",
            "-e", "NAS_ROOT=/data", "-e", "NAS_DB=/data/.shnas.db",
            "-e", f"NAS_SECRET={server_secret}", "-e", "NAS_USER=e2e_admin",
            "-e", f"NAS_PASSWORD={admin_password}", "-e", "NAS_DOCRENDER_URL=http://docrender:8090",
            "-e", f"NAS_DOCRENDER_SECRET={docrender_secret}", "-e", "NAS_DOCRENDER_TIMEOUT=60",
            "-e", "NAS_FULLTEXT_SOURCE_MAX_BYTES=67108864", "-e", "NAS_FULLTEXT_RESULT_MAX_BYTES=4194304",
            "-v", f"{root}:/data", args.server_image,
        ])
        base = f"http://127.0.0.1:{args.port}"
        health = wait_health(base, server_name, args.health_seconds)
        add_check(checks, "candidate-health", health.get("status") == "ok", {"status": health.get("status")})

        public = Session(base)
        _, capabilities = public.request("GET", "/api/v2/capabilities")
        expected_capabilities = ("comments", "mentions", "sync_tokens", "fulltext_search")
        add_check(
            checks, "combined-capabilities",
            all(capabilities.get("capabilities", {}).get(name) is True for name in expected_capabilities),
            {name: capabilities.get("capabilities", {}).get(name) for name in expected_capabilities},
        )
        _, oidc_config = public.request("GET", "/api/v2/oidc/config")
        add_check(checks, "oidc-disabled-fail-closed", oidc_config.get("enabled") is False, {"enabled": oidc_config.get("enabled")})
        oidc_status, oidc_start = public.request("GET", "/api/v2/oidc/start", expected=(502,))
        add_check(
            checks, "oidc-disabled-start-rejected",
            oidc_status == 502 and oidc_start.get("error", {}).get("code") == "oidc-start-failed",
            {"status": oidc_status, "code": oidc_start.get("error", {}).get("code")},
        )

        admin = Session(base)
        admin.login("e2e_admin", admin_password)
        _, created_user = admin.request(
            "POST", "/api/v2/admin/users", csrf=True,
            value={"v": 1, "username": "reviewer", "password": reviewer_password, "role": "user", "quota_bytes": 1073741824},
            expected=(201,),
        )
        reviewer_id = created_user.get("user", {}).get("id")
        add_check(checks, "reviewer-created", isinstance(reviewer_id, str) and bool(reviewer_id), {"created": bool(reviewer_id)})
        reviewer = Session(base)
        reviewer.login("reviewer", reviewer_password)

        review_path = "/api/v2/files/upload?" + urllib.parse.urlencode({"scope": "shared", "path": "", "name": "review.txt"})
        admin.request(
            "PUT", review_path, raw=b"Shared review fixture", csrf=True, expected=(201,),
            content_type="text/plain",
        )
        _, comment = admin.request(
            "POST", "/api/v2/comments", csrf=True, expected=(201,),
            value={"v": 1, "scope": "shared", "path": "review.txt", "body": "Please review @reviewer."},
        )
        comment_id = comment.get("comment", {}).get("id")
        add_check(
            checks, "comment-created-with-mention",
            isinstance(comment_id, str) and comment.get("comment", {}).get("mentions") == ["reviewer"],
            {"comment_id_present": bool(comment_id), "mentions": comment.get("comment", {}).get("mentions")},
        )
        _, inbox = reviewer.request("GET", "/api/v2/mentions?cursor=0&limit=20&unread=1")
        add_check(
            checks, "mention-inbox-unread",
            inbox.get("unread") == 1 and len(inbox.get("mentions", [])) == 1,
            {"unread": inbox.get("unread"), "items": len(inbox.get("mentions", []))},
        )
        _, marked = reviewer.request(
            "POST", "/api/v2/mentions/read", csrf=True,
            value={"v": 1, "comment_id": comment_id},
        )
        add_check(checks, "mention-mark-read", marked.get("read") == 1, {"read": marked.get("read")})
        _, thread = reviewer.request("GET", "/api/v2/comments?scope=shared&path=review.txt&cursor=0&limit=20")
        add_check(checks, "comment-visible-to-shared-user", len(thread.get("comments", [])) == 1, {"items": len(thread.get("comments", []))})

        _, token_created = reviewer.request(
            "POST", "/api/v2/sync/tokens", csrf=True, expected=(201,),
            value={"v": 1, "name": "schema58-e2e", "ttl_days": 1},
        )
        token = token_created.get("token")
        token_id = token_created.get("id")
        add_check(checks, "sync-token-created-once", isinstance(token, str) and isinstance(token_id, str), {"created": bool(token)})
        _, listed = reviewer.request("GET", "/api/v2/sync/tokens")
        add_check(
            checks, "sync-token-list-redacted",
            len(listed.get("items", [])) == 1 and all("token" not in item and "secret" not in item for item in listed.get("items", [])),
            {"items": len(listed.get("items", [])), "redacted": all("token" not in item and "secret" not in item for item in listed.get("items", []))},
        )
        token_session = Session(base)
        token_status, changes = token_session.request(
            "GET", "/api/v2/sync/changes?scope=home&cursor=0&limit=100&bootstrap=1", bearer=token,
        )
        add_check(checks, "sync-token-home-changes", token_status == 200 and changes.get("scope") == "home", {"status": token_status, "scope": changes.get("scope")})
        denied_status, denied = token_session.request("GET", "/api/v2/me", bearer=token, expected=(401, 403))
        add_check(
            checks, "sync-token-ordinary-api-denied", denied_status in (401, 403),
            {"status": denied_status, "code": denied.get("error", {}).get("code")},
        )
        reviewer.request("DELETE", f"/api/v2/sync/tokens/{urllib.parse.quote(token_id)}", csrf=True)
        revoked_status, revoked = token_session.request(
            "GET", "/api/v2/sync/changes?scope=home&cursor=0&limit=100&bootstrap=1",
            bearer=token, expected=(401,),
        )
        add_check(
            checks, "sync-token-revocation-enforced",
            revoked_status == 401 and revoked.get("error", {}).get("code") == "sync-token-invalid",
            {"status": revoked_status, "code": revoked.get("error", {}).get("code")},
        )

        office_bytes = minimal_docx("Quarterly recovery uniqueneedle58")
        office_path = "/api/v2/files/upload?" + urllib.parse.urlencode({"scope": "home", "path": "", "name": "recovery-plan.docx"})
        admin.request(
            "PUT", office_path, raw=office_bytes, csrf=True, expected=(201,),
            content_type="application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        )
        worker = run([
            "docker", "run", "--rm", "--network", network, "--read-only", "--cap-drop", "ALL",
            "--security-opt", "no-new-privileges:true", "--tmpfs", "/tmp:rw,noexec,nosuid,size=64m",
            "-e", "NAS_ROOT=/data", "-e", "NAS_DB=/data/.shnas.db", "-e", f"NAS_SECRET={server_secret}",
            "-e", "NAS_DOCRENDER_URL=http://docrender:8090", "-e", f"NAS_DOCRENDER_SECRET={docrender_secret}",
            "-e", "NAS_DOCRENDER_TIMEOUT=60", "-e", "NAS_FULLTEXT_RESULT_MAX_BYTES=4194304",
            "-v", f"{root}:/data", args.server_image, "shnas", "catalog-worker-once",
        ])
        worker_summary = json.loads(worker.stdout)
        add_check(
            checks, "catalog-fulltext-worker",
            int(worker_summary.get("fulltext_jobs", 0)) >= 1,
            {"fulltext_jobs": worker_summary.get("fulltext_jobs"), "catalog_jobs": worker_summary.get("catalog_jobs")},
        )
        _, search = admin.request("GET", "/api/v2/search?scope=home&q=uniqueneedle58&limit=20")
        hits = search.get("items", [])
        add_check(
            checks, "office-fulltext-http-search",
            len(hits) == 1 and hits[0].get("path") == "recovery-plan.docx" and hits[0].get("match_kind") == "fulltext" and "uniqueneedle58" in hits[0].get("snippet", "").lower(),
            {"items": len(hits), "path": hits[0].get("path") if hits else None, "match_kind": hits[0].get("match_kind") if hits else None, "index_counts": search.get("fulltext", {}).get("counts", {})},
        )
        _, isolated = reviewer.request("GET", "/api/v2/search?scope=home&q=uniqueneedle58&limit=20")
        add_check(checks, "fulltext-home-namespace-isolation", isolated.get("items") == [], {"items": len(isolated.get("items", []))})

        state = db_state(root / ".shnas.db")
        add_check(
            checks, "schema58-database-integrity",
            state["schema"] == args.expected_schema and state["users"] == 2 and state["quick_check"] == "ok" and state["foreign_key_issues"] == 0 and state["fulltext_ready"] >= 1,
            state,
        )
        result.update({"state": "pass", "passed": True, "db": state})
        write_result(output, result)
        return 0
    except Exception as error:
        result.update({"state": "fail", "passed": False, "error": f"{type(error).__name__}:{str(error)[:800]}"})
        write_result(output, result)
        return 2
    finally:
        remove_container(server_name)
        remove_container(docrender_name)
        remove_network(network)
        shutil.rmtree(root, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
