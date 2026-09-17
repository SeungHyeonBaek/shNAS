#!/usr/bin/env python3
"""Isolated HTTP E2E for r197 guest folder actions.

Run this only against a disposable loopback candidate, for example::

    NAS_USER=r146_admin NAS_PASSWORD='candidate-password' \
      python3 scripts/r197_guest_file_actions_http_e2e.py \
      --base-url http://127.0.0.1:56536 --prefix r197-candidate

The script never starts a server and refuses shnas.cloud (including all of its
subdomains).  It temporarily enables guest access when necessary, restores the
previous setting, and uses a random suffix so concurrent runs cannot collide.
"""
from __future__ import annotations

import argparse
import http.cookiejar
import io
import json
import os
import re
import secrets
import sys
import urllib.error
import urllib.parse
import urllib.request
import zipfile
from typing import Any, Iterable


MAX_RESPONSE_BYTES = 64 * 1024 * 1024
GUEST_PASSWORD = "7314"
WRONG_PASSWORD = "0000"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """Keep an isolated test from following a candidate redirect elsewhere."""

    def redirect_request(self, request, fp, code, msg, headers, newurl):
        return None


def error_code(document: Any) -> str:
    if not isinstance(document, dict):
        return ""
    error = document.get("error")
    if isinstance(error, dict):
        return str(error.get("code") or "")
    if isinstance(error, str):
        return error
    return str(document.get("code") or "")


class Session:
    def __init__(self, base_url: str, timeout: float):
        self.base_url = base_url.rstrip("/")
        self.timeout = timeout
        self.csrf = ""
        self.cookies = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(
            urllib.request.HTTPCookieProcessor(self.cookies), NoRedirect()
        )

    def request(
        self,
        method: str,
        path: str,
        *,
        value: Any = None,
        body: bytes | None = None,
        content_type: str = "",
        csrf: bool = False,
        headers: dict[str, str] | None = None,
        expected: Iterable[int] = (200,),
    ) -> tuple[int, Any, dict[str, str], bytes]:
        if not path.startswith("/"):
            raise RuntimeError("unsafe-nonrelative-api-path")
        if value is not None and body is not None:
            raise RuntimeError("request-has-json-and-raw-body")
        payload = body
        if value is not None:
            payload = json.dumps(value, separators=(",", ":")).encode("utf-8")

        send = {
            "Accept": "application/json",
            "User-Agent": "shNAS-r197-guest-actions-e2e/1",
        }
        if payload is not None:
            send["Content-Type"] = content_type or (
                "application/json" if value is not None else "application/octet-stream"
            )
        elif content_type:
            send["Content-Type"] = content_type
        if csrf:
            if not self.csrf:
                raise RuntimeError("csrf-token-missing")
            send["X-CSRF-Token"] = self.csrf
        if headers:
            send.update(headers)

        request = urllib.request.Request(
            self.base_url + path, data=payload, headers=send, method=method
        )
        try:
            response = self.opener.open(request, timeout=self.timeout)
            status = response.status
            raw = response.read(MAX_RESPONSE_BYTES + 1)
            response_headers = {key.lower(): value for key, value in response.headers.items()}
        except urllib.error.HTTPError as exc:
            status = exc.code
            raw = exc.read(MAX_RESPONSE_BYTES + 1)
            response_headers = {key.lower(): value for key, value in exc.headers.items()}
        except urllib.error.URLError as exc:
            raise RuntimeError("http-unreachable:%s" % exc.reason) from exc

        if len(raw) > MAX_RESPONSE_BYTES:
            raise RuntimeError("http-response-too-large:%s:%s" % (method, path))
        document: Any = None
        content = response_headers.get("content-type", "").lower()
        if raw and ("json" in content or raw.lstrip().startswith((b"{", b"["))):
            try:
                document = json.loads(raw)
            except (UnicodeDecodeError, json.JSONDecodeError) as exc:
                raise RuntimeError("invalid-json-response:%s:%s" % (method, path)) from exc
        elif not raw:
            document = {}

        allowed = tuple(expected)
        if status not in allowed:
            raise RuntimeError(
                "http-failed:%s:%s:%d:%s"
                % (method, path, status, error_code(document) or "unexpected")
            )
        return status, document, response_headers, raw

    def login(self, username: str, password: str, bootstrap_token: str = "") -> None:
        body = {"username": username, "password": password, "remember": False}
        headers: dict[str, str] = {}
        if bootstrap_token:
            body["bootstrap_token"] = bootstrap_token
            headers["X-NAS-Bootstrap-Token"] = bootstrap_token
        _, document, _, _ = self.request(
            "POST", "/api/v2/login", value=body, headers=headers
        )
        if not isinstance(document, dict) or not isinstance(document.get("csrf"), str):
            raise RuntimeError("admin-login-missing-csrf")
        self.csrf = document["csrf"]

    def guest_login(self) -> None:
        _, document, _, _ = self.request("POST", "/api/v2/guest", value={})
        if not isinstance(document, dict) or not isinstance(document.get("csrf"), str):
            raise RuntimeError("guest-login-missing-csrf")
        self.csrf = document["csrf"]


def checked_base_url(raw: str) -> str:
    parsed = urllib.parse.urlsplit(raw.strip())
    if parsed.scheme not in ("http", "https") or not parsed.hostname:
        raise ValueError("base URL must be an http(s) origin")
    if parsed.username or parsed.password or parsed.query or parsed.fragment:
        raise ValueError("base URL must not contain credentials, a query, or a fragment")
    if parsed.path not in ("", "/"):
        raise ValueError("base URL must not contain a path")
    host = parsed.hostname.rstrip(".").lower()
    if host == "shnas.cloud" or host.endswith(".shnas.cloud"):
        raise ValueError("public shnas.cloud hosts are forbidden for this destructive E2E")
    # Rebuild the origin to remove a trailing slash while retaining IPv6 syntax.
    return urllib.parse.urlunsplit((parsed.scheme, parsed.netloc, "", "", ""))


def checked_prefix(raw: str) -> str:
    value = raw.strip()
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,47}", value):
        raise ValueError("prefix must be 1-48 safe filename characters")
    return "%s-%s" % (value, secrets.token_hex(5))


def item_names(document: Any) -> set[str]:
    if not isinstance(document, dict) or not isinstance(document.get("items"), list):
        raise RuntimeError("invalid-file-list-response")
    return {
        str(item.get("name"))
        for item in document["items"]
        if isinstance(item, dict) and isinstance(item.get("name"), str)
    }


def list_folder(session: Session, path: str) -> Any:
    query = urllib.parse.urlencode({"scope": "shared", "path": path})
    _, document, _, _ = session.request("GET", "/api/v2/files/list?" + query)
    return document


def delete_folder(
    session: Session, path: str, password: str | None, expected: Iterable[int]
) -> tuple[int, Any]:
    query = urllib.parse.urlencode({"scope": "shared", "path": path})
    headers = (
        {"X-SHNAS-Guest-File-Password": password}
        if password is not None
        else None
    )
    status, document, _, _ = session.request(
        "DELETE",
        "/api/v2/files/delete?" + query,
        csrf=True,
        headers=headers,
        expected=expected,
    )
    return status, document


def upload_resumable(
    session: Session,
    parent: str,
    name: str,
    payload: bytes,
    run_id: str,
    bearer_token: str = "",
) -> str:
    auth_headers = {"Authorization": "Bearer " + bearer_token} if bearer_token else None
    session_csrf = not bearer_token
    create = {
        "v": 1,
        "scope": "shared",
        "path": parent,
        "name": name,
        "total_bytes": len(payload),
        "idempotency_key": "%s-%s" % (run_id, secrets.token_hex(8)),
        "guest_file_password": GUEST_PASSWORD,
    }
    _, document, _, _ = session.request(
        "POST",
        "/api/v2/uploads/resumable",
        value=create,
        csrf=session_csrf,
        headers=auth_headers,
        expected=(201,),
    )
    if not isinstance(document, dict):
        raise RuntimeError("invalid-resumable-create-response")
    upload_id = document.get("id")
    upload_url = document.get("upload_url")
    if not isinstance(upload_id, str) or not upload_id:
        raise RuntimeError("resumable-create-missing-id")
    expected_url = "/api/v2/uploads/resumable/" + urllib.parse.quote(upload_id, safe="")
    if upload_url != expected_url:
        raise RuntimeError("resumable-create-unsafe-upload-url")

    session.request(
        "PUT",
        upload_url,
        body=payload,
        content_type="application/octet-stream",
        csrf=session_csrf,
        headers={
            **(auth_headers or {}),
            "Content-Range": "bytes 0-%d/%d" % (len(payload) - 1, len(payload)),
        },
        expected=(200,),
    )
    _, completed, _, _ = session.request(
        "POST",
        "/api/v2/uploads/resumable/complete",
        value={"v": 1, "id": upload_id},
        csrf=session_csrf,
        headers=auth_headers,
        expected=(200, 201),
    )
    expected_path = parent + "/" + name if parent else name
    if (
        not isinstance(completed, dict)
        or completed.get("state") != "complete"
        or completed.get("path") != expected_path
    ):
        raise RuntimeError("invalid-resumable-complete-response")
    return expected_path


def zip_member(archive: zipfile.ZipFile, suffix: str) -> str:
    normalized_suffix = suffix.replace("\\", "/").lstrip("/")
    matches = []
    for info in archive.infolist():
        name = info.filename.replace("\\", "/")
        pieces = [piece for piece in name.split("/") if piece]
        if name.startswith("/") or ".." in pieces:
            raise RuntimeError("archive-contains-unsafe-path")
        if not info.is_dir() and (name == normalized_suffix or name.endswith("/" + normalized_suffix)):
            matches.append(info.filename)
    if len(matches) != 1:
        raise RuntimeError("archive-member-count:%s:%d" % (suffix, len(matches)))
    return matches[0]


def run(args: argparse.Namespace) -> dict[str, Any]:
    base_url = checked_base_url(args.base_url)
    folder = checked_prefix(args.prefix)
    checks: list[str] = []
    admin = Session(base_url, args.timeout)
    guest: Session | None = None
    guest_was_enabled = False
    guest_setting_changed = False
    resumable_was_enabled = False
    resumable_setting_changed = False
    folder_claimed_by_test = False
    folder_deleted = False
    primary_failure: Exception | None = None

    alpha_name = "alpha-%s.txt" % secrets.token_hex(3)
    beta_name = "beta-%s.bin" % secrets.token_hex(3)
    alpha = ("r197 alpha %s\n" % secrets.token_hex(12)).encode("utf-8")
    beta = b"\x00r197-beta\xff" + secrets.token_bytes(29)
    first_parent = folder + "/nested"
    second_parent = folder + "/nested/deeper"

    try:
        _, health, _, _ = admin.request("GET", "/api/health")
        if not isinstance(health, dict) or health.get("status") != "ok":
            raise RuntimeError("candidate-health-not-ok")
        checks.append("candidate-health")

        admin.login(args.admin_user, args.admin_password, args.bootstrap_token)
        _, me, _, _ = admin.request("GET", "/api/v2/me")
        profile = me.get("user", me) if isinstance(me, dict) else {}
        if not isinstance(profile, dict) or profile.get("role") != "admin":
            raise RuntimeError("authenticated-account-is-not-admin")
        checks.append("admin-authentication")

        _, features, _, _ = admin.request("GET", "/api/v2/admin/features")
        feature_rows = features.get("features", []) if isinstance(features, dict) else []
        resumable = next(
            (
                row
                for row in feature_rows
                if isinstance(row, dict) and row.get("name") == "resumable_upload"
            ),
            None,
        )
        if not isinstance(resumable, dict) or not isinstance(
            resumable.get("enabled"), bool
        ):
            raise RuntimeError("resumable-upload-feature-not-enumerated")
        resumable_was_enabled = resumable["enabled"]
        if not resumable_was_enabled:
            admin.request(
                "POST",
                "/api/v2/admin/features",
                value={"name": "resumable_upload", "enabled": True},
                csrf=True,
                expected=(200, 201),
            )
            resumable_setting_changed = True
        checks.append("resumable-upload-enabled")

        _, policy, _, _ = admin.request("GET", "/api/v2/shared/policy")
        if not isinstance(policy, dict) or not isinstance(policy.get("guest_access"), bool):
            raise RuntimeError("invalid-shared-policy-response")
        guest_was_enabled = policy["guest_access"]
        if not guest_was_enabled:
            admin.request(
                "POST",
                "/api/v2/admin/guest",
                value={"v": 1, "enabled": True},
                csrf=True,
            )
            guest_setting_changed = True
        checks.append("guest-access-enabled")

        guest = Session(base_url, args.timeout)
        guest.guest_login()
        checks.append("guest-session")

        _, upload_capability, _, _ = guest.request(
            "POST",
            "/api/v2/upload-token",
            value={"v": 1, "ttl": 900},
            csrf=True,
        )
        if (
            not isinstance(upload_capability, dict)
            or upload_capability.get("enabled") is not True
            or not isinstance(upload_capability.get("token"), str)
            or not upload_capability["token"]
            or not str(upload_capability.get("upload_base", "")).startswith("https://")
        ):
            raise RuntimeError("guest-direct-upload-capability-missing")
        upload_token = upload_capability["token"]
        checks.append("guest-direct-upload-token")

        if folder in item_names(list_folder(guest, "")):
            raise RuntimeError("generated-test-folder-collision")
        # From here on this random, previously absent namespace belongs to this
        # run, so cleanup may safely remove a partially uploaded tree.
        upload_resumable(guest, first_parent, alpha_name, alpha, folder)
        folder_claimed_by_test = True
        upload_resumable(
            guest, second_parent, beta_name, beta, folder, bearer_token=upload_token
        )
        checks.append("nested-resumable-folder-upload")

        nested_names = item_names(list_folder(guest, first_parent))
        deeper_names = item_names(list_folder(guest, second_parent))
        if alpha_name not in nested_names or "deeper" not in nested_names:
            raise RuntimeError("first-nested-list-missing-upload")
        if beta_name not in deeper_names:
            raise RuntimeError("second-nested-list-missing-upload")
        checks.append("nested-files-listed")

        _, archive_document, archive_headers, archive_raw = guest.request(
            "POST",
            "/api/v2/files/archive",
            value={"v": 1, "scope": "shared", "paths": [folder]},
            csrf=True,
        )
        del archive_document
        if "application/zip" not in archive_headers.get("content-type", "").lower():
            raise RuntimeError("folder-archive-content-type-is-not-zip")
        try:
            with zipfile.ZipFile(io.BytesIO(archive_raw), "r") as archive:
                corrupt = archive.testzip()
                if corrupt is not None:
                    raise RuntimeError("folder-archive-corrupt-member:%s" % corrupt)
                alpha_member = zip_member(archive, "nested/" + alpha_name)
                beta_member = zip_member(archive, "nested/deeper/" + beta_name)
                if archive.read(alpha_member) != alpha:
                    raise RuntimeError("folder-archive-alpha-content-mismatch")
                if archive.read(beta_member) != beta:
                    raise RuntimeError("folder-archive-beta-content-mismatch")
        except zipfile.BadZipFile as exc:
            raise RuntimeError("folder-archive-is-not-valid-zip") from exc
        checks.append("folder-archive-contains-both-files")

        missing_status, missing_document = delete_folder(
            guest, folder, None, expected=(403,)
        )
        if (
            missing_status != 403
            or error_code(missing_document) != "guest-file-password-required"
        ):
            raise RuntimeError(
                "missing-password-delete-not-required:%d:%s"
                % (missing_status, error_code(missing_document) or "missing-code")
            )
        if alpha_name not in item_names(list_folder(guest, first_parent)):
            raise RuntimeError("missing-password-delete-removed-first-file")
        if beta_name not in item_names(list_folder(guest, second_parent)):
            raise RuntimeError("missing-password-delete-removed-second-file")
        checks.append("missing-folder-password-refused-atomically")

        wrong_status, wrong_document = delete_folder(
            guest, folder, WRONG_PASSWORD, expected=(403,)
        )
        if wrong_status != 403 or error_code(wrong_document) != "guest-file-password-invalid":
            raise RuntimeError(
                "wrong-password-delete-not-invalid:%d:%s"
                % (wrong_status, error_code(wrong_document) or "missing-code")
            )
        if folder not in item_names(list_folder(guest, "")):
            raise RuntimeError("wrong-password-delete-was-not-atomic")
        if alpha_name not in item_names(list_folder(guest, first_parent)):
            raise RuntimeError("wrong-password-delete-removed-first-file")
        if beta_name not in item_names(list_folder(guest, second_parent)):
            raise RuntimeError("wrong-password-delete-removed-second-file")
        checks.append("wrong-folder-password-refused-atomically")

        delete_folder(guest, folder, GUEST_PASSWORD, expected=(200, 204))
        folder_deleted = True
        if folder in item_names(list_folder(guest, "")):
            raise RuntimeError("folder-still-listed-after-correct-password-delete")
        checks.append("correct-folder-password-deletes-tree")
    except Exception as exc:  # cleanup below must run for every failed assertion
        primary_failure = exc
    finally:
        cleanup_failures: list[str] = []
        if guest is not None and folder_claimed_by_test and not folder_deleted:
            try:
                status, _ = delete_folder(
                    guest, folder, GUEST_PASSWORD, expected=(200, 204, 404)
                )
                folder_deleted = status in (200, 204, 404)
            except Exception as exc:
                cleanup_failures.append("folder-cleanup:%s" % exc)
        if guest_setting_changed:
            try:
                admin.request(
                    "POST",
                    "/api/v2/admin/guest",
                    value={"v": 1, "enabled": False},
                    csrf=True,
                )
            except Exception as exc:
                cleanup_failures.append("guest-setting-restore:%s" % exc)
        if resumable_setting_changed:
            try:
                admin.request(
                    "POST",
                    "/api/v2/admin/features",
                    value={"name": "resumable_upload", "enabled": False},
                    csrf=True,
                    expected=(200, 201),
                )
            except Exception as exc:
                cleanup_failures.append("resumable-setting-restore:%s" % exc)
        if cleanup_failures:
            cleanup_error = RuntimeError(";".join(cleanup_failures))
            if primary_failure is None:
                primary_failure = cleanup_error
            else:
                primary_failure = RuntimeError("%s; %s" % (primary_failure, cleanup_error))

    if primary_failure is not None:
        raise primary_failure
    return {
        "v": 1,
        "kind": "shnas-r197-guest-file-actions-http-e2e",
        "ok": True,
        "base_url": base_url,
        "folder": folder,
        "guest_access_restored": guest_setting_changed or guest_was_enabled,
        "resumable_upload_restored": resumable_setting_changed or resumable_was_enabled,
        "checks": checks,
    }


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Exercise guest nested upload, ZIP download, and password-protected folder deletion."
    )
    parser.add_argument(
        "--base-url",
        default="http://127.0.0.1:56536",
        help="Disposable candidate origin (default: %(default)s; shnas.cloud is refused)",
    )
    parser.add_argument(
        "--admin-user",
        default=os.environ.get("SHNAS_E2E_ADMIN_USER")
        or os.environ.get("NAS_USER")
        or "r146_admin",
    )
    parser.add_argument(
        "--admin-password",
        default=os.environ.get("SHNAS_E2E_ADMIN_PASSWORD") or os.environ.get("NAS_PASSWORD"),
        help="Prefer SHNAS_E2E_ADMIN_PASSWORD or NAS_PASSWORD instead of this argument",
    )
    parser.add_argument(
        "--bootstrap-token",
        default=os.environ.get("SHNAS_E2E_BOOTSTRAP_TOKEN")
        or os.environ.get("NAS_BOOTSTRAP_TOKEN")
        or "",
        help="Optional first-login bootstrap capability (or its matching environment variable)",
    )
    parser.add_argument(
        "--prefix",
        default="r197-guest-actions",
        help="Safe folder prefix; a random suffix is always appended",
    )
    parser.add_argument("--timeout", type=float, default=40.0)
    args = parser.parse_args()
    if not args.admin_password:
        parser.error(
            "admin password required via --admin-password, SHNAS_E2E_ADMIN_PASSWORD, or NAS_PASSWORD"
        )
    if args.timeout <= 0 or args.timeout > 300:
        parser.error("--timeout must be between 0 and 300 seconds")
    return args


def main() -> int:
    args = parse_args()
    try:
        result = run(args)
    except (RuntimeError, ValueError) as exc:
        print("r197 guest file actions HTTP E2E: FAIL: %s" % exc, file=sys.stderr)
        return 1
    print(json.dumps(result, ensure_ascii=False, sort_keys=True, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
