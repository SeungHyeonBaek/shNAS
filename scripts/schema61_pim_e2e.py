#!/usr/bin/env python3
"""Isolated HTTP E2E for schema61 calendar/contacts + CalDAV/CardDAV.

The candidate gets a fresh temporary data root and a loopback-only port. The
script never mounts production data and never writes credentials to its
evidence output.
"""
from __future__ import annotations

import argparse
import base64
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
import urllib.request
from typing import Any

CALENDAR_MEDIA = "text/calendar"
CONTACT_MEDIA = "text/vcard"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """Surfaces 3xx responses instead of following them."""

    def redirect_request(self, request, fp, code, msg, headers, newurl):  # noqa: D102
        return None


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
    """Cookie-session JSON client for the /api/v2 surface."""

    def __init__(self, base: str):
        self.base = base.rstrip("/")
        self.cookies = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.cookies))
        self.csrf = ""

    def request(self, method: str, path: str, *, value: Any | None = None, csrf: bool = False,
                expected: tuple[int, ...] = (200,)) -> tuple[int, dict[str, Any], dict[str, str]]:
        data = json.dumps(value, separators=(",", ":")).encode() if value is not None else None
        headers = {"Accept": "application/json"}
        if data is not None:
            headers["Content-Type"] = "application/json"
        if csrf:
            headers["X-CSRF-Token"] = self.csrf
        request = urllib.request.Request(self.base + path, data=data, headers=headers, method=method)
        try:
            response = self.opener.open(request, timeout=30)
            status, payload, response_headers = response.status, response.read(4 * 1024 * 1024), dict(response.headers.items())
        except urllib.error.HTTPError as error:
            status, payload, response_headers = error.code, error.read(4 * 1024 * 1024), dict(error.headers.items())
        try:
            document = json.loads(payload or b"{}")
        except json.JSONDecodeError:
            document = {"raw": payload[:200].decode("utf-8", "replace")}
        if status not in expected:
            code = (document.get("error") or {}).get("code", "unexpected-status") if isinstance(document, dict) else "unexpected"
            raise RuntimeError(f"http-failed:{method}:{path}:{status}:{code}")
        return status, document, {key.lower(): value for key, value in response_headers.items()}

    def login(self, username: str, password: str) -> None:
        _, document, _ = self.request("POST", "/api/v2/login", value={"username": username, "password": password, "remember": False})
        self.csrf = document.get("csrf", "")
        if not self.csrf:
            raise RuntimeError("login-missing-csrf")


class Dav:
    """Basic-auth DAV client.

    shNAS refuses PIM DAV unless the peer is a trusted proxy asserting
    X-Forwarded-Proto: https, so the negative case is exercised too.
    """

    def __init__(self, base: str, username: str, password: str):
        self.base = base.rstrip("/")
        token = base64.b64encode(f"{username}:{password}".encode()).decode()
        self.auth = f"Basic {token}"

    def request(self, method: str, path: str, *, body: bytes | None = None, headers: dict[str, str] | None = None,
                https: bool = True, follow: bool = True,
                expected: tuple[int, ...] = (207,)) -> tuple[int, bytes, dict[str, str]]:
        request_headers = {"Authorization": self.auth}
        if https:
            request_headers["X-Forwarded-Proto"] = "https"
        request_headers.update(headers or {})
        request = urllib.request.Request(self.base + path, data=body, headers=request_headers, method=method)
        opener = urllib.request.urlopen if follow else urllib.request.build_opener(NoRedirect).open
        try:
            response = opener(request, timeout=30)
            status, payload, response_headers = response.status, response.read(4 * 1024 * 1024), dict(response.headers.items())
        except urllib.error.HTTPError as error:
            status, payload, response_headers = error.code, error.read(4 * 1024 * 1024), dict(error.headers.items())
        if status not in expected:
            raise RuntimeError(f"dav-failed:{method}:{path}:{status}:{payload[:200]!r}")
        return status, payload, {key.lower(): value for key, value in response_headers.items()}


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
            "collections": int(connection.execute("SELECT count(*) FROM pim_collections").fetchone()[0]),
            "live_objects": int(connection.execute("SELECT count(*) FROM pim_objects WHERE deleted=0").fetchone()[0]),
            "changes": int(connection.execute("SELECT count(*) FROM pim_changes").fetchone()[0]),
            "orphan_objects": int(connection.execute(
                "SELECT count(*) FROM pim_objects o LEFT JOIN pim_collections c ON c.id=o.collection_id WHERE c.id IS NULL").fetchone()[0]),
        }
    finally:
        connection.close()


def owner_id_for(database: pathlib.Path, username: str) -> str:
    connection = sqlite3.connect(f"file:{database}?mode=ro", uri=True, timeout=5)
    try:
        return connection.execute("SELECT id FROM users WHERE username=? COLLATE NOCASE", (username,)).fetchone()[0]
    finally:
        connection.close()


def extract_tag(xml: bytes, tag: str) -> str:
    marker = f"<D:{tag}>".encode()
    start = xml.find(marker)
    if start < 0:
        return ""
    start += len(marker)
    end = xml.find(f"</D:{tag}>".encode(), start)
    return xml[start:end].decode() if end >= 0 else ""


def ical(uid: str, summary: str, start: str, end: str) -> bytes:
    return (
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//shNAS//schema61-e2e//EN\r\n"
        f"BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20260828T000000Z\r\n"
        f"DTSTART:{start}\r\nDTEND:{end}\r\nSUMMARY:{summary}\r\n"
        "END:VEVENT\r\nEND:VCALENDAR\r\n"
    ).encode()


def vcard(uid: str, full_name: str, email: str) -> bytes:
    return (
        f"BEGIN:VCARD\r\nVERSION:3.0\r\nUID:{uid}\r\n"
        f"FN:{full_name}\r\nEMAIL:{email}\r\nEND:VCARD\r\n"
    ).encode()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--server-image", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--port", type=int, default=18111)
    parser.add_argument("--health-seconds", type=int, default=45)
    parser.add_argument("--expected-schema", type=int, default=61,
                        help="schema a consolidated candidate image legitimately reports")
    args = parser.parse_args()
    if os.geteuid() != 0:
        raise SystemExit("schema61-pim-e2e-requires-root")

    output = pathlib.Path(args.output).resolve()
    nonce = f"{os.getpid()}-{secrets.token_hex(4)}"
    container = f"shnas-schema61-pim-{nonce}"
    temp = pathlib.Path(tempfile.mkdtemp(prefix="shnas-schema61-pim-", dir="/tmp"))
    data = temp / "data"
    data.mkdir(mode=0o700)
    database = data / ".shnas.db"
    admin_password = "Admin9!" + secrets.token_urlsafe(24)
    other_password = "Other9!" + secrets.token_urlsafe(24)
    server_secret = secrets.token_urlsafe(48)
    result: dict[str, Any] = {
        "v": 1,
        "kind": "shnas-schema61-pim-e2e",
        "server_image": args.server_image,
        "server_image_id": image_id(args.server_image),
        "checks": [],
    }
    checks: list[dict[str, Any]] = result["checks"]
    try:
        uid, gid = uid_gid(args.server_image)
        os.chown(data, uid, gid)
        # The published port arrives from the docker bridge gateway, so the
        # container must trust that source for the forwarded-proto assertion.
        run([
            "docker", "run", "-d", "--name", container, "--read-only", "--cap-drop", "ALL",
            "--security-opt", "no-new-privileges:true", "--tmpfs", "/tmp:rw,noexec,nosuid,size=64m",
            "-p", f"127.0.0.1:{args.port}:8080", "-e", "NAS_ROOT=/data", "-e", "NAS_DB=/data/.shnas.db",
            "-e", f"NAS_SECRET={server_secret}", "-e", "NAS_USER=e2e_admin", "-e", f"NAS_PASSWORD={admin_password}",
            "-e", "NAS_TRUSTED_PROXIES=127.0.0.1,::1,172.16.0.0/12,10.0.0.0/8,192.168.0.0/16",
            "-v", f"{data}:/data", args.server_image,
        ])
        base = f"http://127.0.0.1:{args.port}"
        health = wait_http(base, container, args.health_seconds)
        add(checks, "candidate-health", health.get("status") == "ok", {"status": health.get("status")})

        admin = Session(base)
        admin.login("e2e_admin", admin_password)
        dav = Dav(base, "e2e_admin", admin_password)

        # --- flag-disabled refusal, before anything is enabled --------------
        disabled_api, _, _ = admin.request("GET", "/api/v2/pim/collections", expected=(403,))
        disabled_dav, _, _ = dav.request("PROPFIND", "/caldav/", headers={"Depth": "0"}, expected=(401, 403))
        _, caps_off, _ = admin.request("GET", "/api/v2/capabilities")
        features_off = caps_off.get("capabilities", {})
        add(checks, "pim-refused-while-flag-disabled",
            disabled_api == 403 and disabled_dav in (401, 403)
            and features_off.get("calendar") is False and features_off.get("contacts") is False,
            {"api_http": disabled_api, "dav_http": disabled_dav,
             "calendar_capability": features_off.get("calendar"),
             "contacts_capability": features_off.get("contacts")})

        # --- enable the flag -------------------------------------------------
        admin.request("POST", "/api/v2/admin/features", value={"name": "pim", "enabled": True}, csrf=True)
        _, caps_on, _ = admin.request("GET", "/api/v2/capabilities")
        features_on = caps_on.get("capabilities", {})
        add(checks, "pim-capability-follows-flag",
            features_on.get("calendar") is True and features_on.get("contacts") is True,
            {"calendar": features_on.get("calendar"), "contacts": features_on.get("contacts")})

        # --- auto-provisioned default collections ----------------------------
        _, collections, _ = admin.request("GET", "/api/v2/pim/collections")
        by_slug = {item["slug"]: item for item in collections.get("collections", [])}
        calendar_id = by_slug.get("personal", {}).get("id", "")
        contacts_id = by_slug.get("contacts", {}).get("id", "")
        add(checks, "default-collections-auto-provisioned",
            by_slug.get("personal", {}).get("kind") == "calendar"
            and by_slug.get("contacts", {}).get("kind") == "addressbook"
            and bool(calendar_id) and bool(contacts_id),
            {"slugs": sorted(by_slug), "calendar_kind": by_slug.get("personal", {}).get("kind"),
             "contacts_kind": by_slug.get("contacts", {}).get("kind")})

        protected_http, _, _ = admin.request("DELETE", f"/api/v2/pim/collections/{calendar_id}", csrf=True, expected=(409,))
        add(checks, "default-collection-is-delete-protected", protected_http == 409, {"http": protected_http})

        # --- event lifecycle through the JSON API ----------------------------
        start_at = 1788000000
        _, created, _ = admin.request("POST", "/api/v2/pim/events", csrf=True, value={
            "v": 1, "collection_id": calendar_id, "title": "Quarterly review",
            "start": start_at, "end": start_at + 3600, "location": "Room 4", "description": "agenda",
        })
        event = created.get("object", {})
        event_id = event.get("id", "")
        _, listed, _ = admin.request("GET", f"/api/v2/pim/objects?collection_id={calendar_id}&from={start_at - 60}&to={start_at + 7200}")
        rows = listed.get("objects", [])
        first = rows[0] if rows else {}
        add(checks, "event-create-and-range-list",
            bool(event_id) and len(rows) == 1 and first.get("title") == "Quarterly review"
            and first.get("start") == start_at and first.get("end") == start_at + 3600
            and first.get("location") == "Room 4" and bool(first.get("etag")),
            {"count": len(rows), "title": first.get("title"), "start": first.get("start"),
             "has_etag": bool(first.get("etag"))})

        _, outside, _ = admin.request("GET", f"/api/v2/pim/objects?collection_id={calendar_id}&from={start_at + 86400}&to={start_at + 90000}")
        add(checks, "range-filter-excludes-non-overlapping",
            len(outside.get("objects", [])) == 0, {"count": len(outside.get("objects", []))})

        admin.request("POST", "/api/v2/pim/events", csrf=True, value={
            "v": 1, "collection_id": calendar_id, "id": event_id, "title": "Quarterly review (moved)",
            "start": start_at + 1800, "end": start_at + 5400, "location": "Room 9", "description": "agenda v2",
        })
        _, after_edit, _ = admin.request("GET", f"/api/v2/pim/objects?collection_id={calendar_id}&from={start_at}&to={start_at + 7200}")
        edited = (after_edit.get("objects") or [{}])[0]
        add(checks, "event-update-is-in-place",
            len(after_edit.get("objects", [])) == 1 and edited.get("id") == event_id
            and edited.get("title") == "Quarterly review (moved)" and edited.get("start") == start_at + 1800
            and edited.get("etag") != event.get("etag"),
            {"count": len(after_edit.get("objects", [])), "same_id": edited.get("id") == event_id,
             "title": edited.get("title"), "etag_changed": edited.get("etag") != event.get("etag")})

        all_day_start = (start_at // 86400 + 30) * 86400
        _, all_day_created, _ = admin.request("POST", "/api/v2/pim/events", csrf=True, value={
            "v": 1, "collection_id": calendar_id, "title": "All-day marker",
            "start": all_day_start, "end": all_day_start + 86400, "all_day": True,
        })
        _, all_day_list, _ = admin.request(
            "GET", f"/api/v2/pim/objects?collection_id={calendar_id}&from={all_day_start}&to={all_day_start + 86399}")
        all_day_rows = all_day_list.get("objects", [])
        all_day_row = all_day_rows[0] if all_day_rows else {}
        add(checks, "all-day-event-round-trips-to-json-api",
            bool(all_day_created.get("object", {}).get("id")) and len(all_day_rows) == 1
            and all_day_row.get("title") == "All-day marker" and all_day_row.get("all_day") is True
            and all_day_row.get("start") == all_day_start and all_day_row.get("end") == all_day_start + 86400,
            {"count": len(all_day_rows), "all_day": all_day_row.get("all_day"),
             "start": all_day_row.get("start"), "end": all_day_row.get("end")})

        invalid_range, _, _ = admin.request("POST", "/api/v2/pim/events", csrf=True, expected=(400,), value={
            "v": 1, "collection_id": calendar_id, "title": "Backwards", "start": start_at + 100, "end": start_at,
        })
        wrong_kind, _, _ = admin.request("POST", "/api/v2/pim/events", csrf=True, expected=(400,), value={
            "v": 1, "collection_id": contacts_id, "title": "Kind mismatch", "start": start_at, "end": start_at + 60,
        })
        add(checks, "server-rejects-invalid-event-payloads",
            invalid_range == 400 and wrong_kind == 400,
            {"backwards_range_http": invalid_range, "kind_mismatch_http": wrong_kind})

        # --- contact lifecycle ------------------------------------------------
        _, created_contact, _ = admin.request("POST", "/api/v2/pim/contacts", csrf=True, value={
            "v": 1, "collection_id": contacts_id, "full_name": "Ada Lovelace",
            "email": "ada@example.test", "phone": "+82-2-000-0000", "organization": "Analytical", "note": "n",
        })
        contact_id = created_contact.get("object", {}).get("id", "")
        _, contact_hits, _ = admin.request("GET", f"/api/v2/pim/objects?collection_id={contacts_id}&q=lovelace")
        hit = (contact_hits.get("objects") or [{}])[0]
        _, contact_miss, _ = admin.request("GET", f"/api/v2/pim/objects?collection_id={contacts_id}&q=zzz-no-such-name")
        add(checks, "contact-create-and-search",
            bool(contact_id) and len(contact_hits.get("objects", [])) == 1
            and hit.get("full_name") == "Ada Lovelace" and hit.get("email") == "ada@example.test"
            and len(contact_miss.get("objects", [])) == 0,
            {"hits": len(contact_hits.get("objects", [])), "full_name": hit.get("full_name"),
             "misses": len(contact_miss.get("objects", []))})

        # --- DAV transport preconditions --------------------------------------
        plain_http, _, _ = dav.request("PROPFIND", "/caldav/", headers={"Depth": "0"}, https=False, expected=(403,))
        bad_password = Dav(base, "e2e_admin", "wrong-" + secrets.token_urlsafe(8))
        unauth_http, _, unauth_headers = bad_password.request("PROPFIND", "/caldav/", headers={"Depth": "0"}, expected=(401,))
        add(checks, "dav-requires-trusted-https-and-valid-credentials",
            plain_http == 403 and unauth_http == 401 and "Basic" in unauth_headers.get("www-authenticate", ""),
            {"plain_http": plain_http, "bad_password_http": unauth_http,
             "challenge": unauth_headers.get("www-authenticate", "")[:64]})

        _, _, options_headers = dav.request("OPTIONS", "/caldav/", expected=(200, 204))
        dav_classes = [value.strip() for value in options_headers.get("dav", "").split(",")]
        add(checks, "dav-advertises-class1-without-claiming-locking",
            "1" in dav_classes and "calendar-access" in dav_classes and "addressbook" in dav_classes
            and "sync-collection" in dav_classes and "2" not in dav_classes,
            {"dav": options_headers.get("dav", ""), "claims_class2": "2" in dav_classes})

        cal_status, _, wellknown_headers = dav.request("GET", "/.well-known/caldav", follow=False,
                                                       expected=(301, 302, 307, 308))
        card_status, _, wellknown_card = dav.request("GET", "/.well-known/carddav", follow=False,
                                                     expected=(301, 302, 307, 308))
        add(checks, "well-known-endpoints-redirect-to-dav-roots",
            wellknown_headers.get("location") == "/caldav/" and wellknown_card.get("location") == "/carddav/",
            {"caldav": [cal_status, wellknown_headers.get("location")],
             "carddav": [card_status, wellknown_card.get("location")]})

        owner = owner_id_for(database, "e2e_admin")
        calendar_path = f"/caldav/{owner}/personal/"
        contacts_path = f"/carddav/{owner}/contacts/"

        _, home_xml, _ = dav.request("PROPFIND", f"/caldav/{owner}/", headers={"Depth": "1"})
        add(checks, "caldav-home-propfind-lists-collections",
            b"multistatus" in home_xml and calendar_path.encode() in home_xml,
            {"bytes": len(home_xml)})

        _, collection_xml, _ = dav.request("PROPFIND", calendar_path, headers={"Depth": "1"})
        add(checks, "caldav-collection-propfind-exposes-ctag-synctoken-and-members",
            b"getctag" in collection_xml and b"sync-token" in collection_xml and b".ics" in collection_xml,
            {"bytes": len(collection_xml), "has_ctag": b"getctag" in collection_xml})

        depth_http, _, _ = dav.request("PROPFIND", calendar_path, headers={"Depth": "infinity"}, expected=(400,))
        add(checks, "propfind-rejects-depth-infinity", depth_http == 400, {"http": depth_http})

        # --- CalDAV writes with conditional headers ---------------------------
        href = "e2e-dav-event.ics"
        body = ical("e2e-dav-event@shnas", "DAV created event", "20260901T010000Z", "20260901T020000Z")
        create_status, _, create_headers = dav.request("PUT", calendar_path + href, body=body,
                                                      headers={"Content-Type": CALENDAR_MEDIA}, expected=(201,))
        etag = create_headers.get("etag", "")
        replace_status, _, replace_headers = dav.request(
            "PUT", calendar_path + href,
            body=ical("e2e-dav-event@shnas", "DAV created event", "20260901T013000Z", "20260901T023000Z"),
            headers={"Content-Type": CALENDAR_MEDIA, "If-Match": etag}, expected=(204,))
        stale_status, _, _ = dav.request("PUT", calendar_path + href, body=body,
                                         headers={"Content-Type": CALENDAR_MEDIA, "If-Match": '"stale-etag"'},
                                         expected=(412,))
        exists_status, _, _ = dav.request("PUT", calendar_path + href, body=body,
                                          headers={"Content-Type": CALENDAR_MEDIA, "If-None-Match": "*"},
                                          expected=(412,))
        add(checks, "caldav-put-signals-201-then-204-and-honours-preconditions",
            create_status == 201 and bool(etag) and replace_status == 204 and stale_status == 412
            and exists_status == 412 and replace_headers.get("etag", "") not in ("", etag),
            {"create": create_status, "replace": replace_status, "stale_if_match": stale_status,
             "if_none_match_star": exists_status,
             "etag_rotated": replace_headers.get("etag", "") not in ("", etag)})

        media_status, _, _ = dav.request("PUT", calendar_path + "bad-type.ics", body=b"not a calendar",
                                         headers={"Content-Type": "application/octet-stream"}, expected=(415,))
        payload_status, payload_body, _ = dav.request("PUT", calendar_path + "bad-payload.ics", body=b"NOT-ICAL",
                                                     headers={"Content-Type": CALENDAR_MEDIA}, expected=(409,))
        add(checks, "caldav-rejects-bad-media-type-and-payload-without-500",
            media_status == 415 and payload_status == 409 and b"invalid-pim-object" in payload_body,
            {"media_type_http": media_status, "payload_http": payload_status})

        get_status, get_body, get_headers = dav.request("GET", calendar_path + href, expected=(200,))
        conditional_status, conditional_body, _ = dav.request("GET", calendar_path + href,
                                                              headers={"If-None-Match": get_headers.get("etag", "")},
                                                              expected=(304,))
        add(checks, "caldav-get-returns-ical-and-honours-if-none-match",
            get_status == 200 and b"BEGIN:VCALENDAR" in get_body and b"DAV created event" in get_body
            and get_headers.get("content-type", "").startswith(CALENDAR_MEDIA)
            and conditional_status == 304 and conditional_body == b"",
            {"get": get_status, "conditional_get": conditional_status, "bytes": len(get_body),
             "content_type": get_headers.get("content-type", "")})

        # --- CalDAV reports ---------------------------------------------------
        query = (
            '<?xml version="1.0" encoding="utf-8"?>'
            '<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">'
            '<D:prop><D:getetag/><C:calendar-data/></D:prop>'
            '<C:filter><C:comp-filter name="VCALENDAR"><C:comp-filter name="VEVENT">'
            '<C:time-range start="20260801T000000Z" end="20261001T000000Z"/>'
            '</C:comp-filter></C:comp-filter></C:filter></C:calendar-query>'
        ).encode()
        _, query_xml, _ = dav.request("REPORT", calendar_path, body=query,
                                      headers={"Content-Type": "application/xml", "Depth": "0"})
        narrow = (
            '<?xml version="1.0" encoding="utf-8"?>'
            '<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">'
            '<D:prop><D:getetag/></D:prop>'
            '<C:filter><C:comp-filter name="VCALENDAR"><C:comp-filter name="VEVENT">'
            '<C:time-range start="20270101T000000Z" end="20270201T000000Z"/>'
            '</C:comp-filter></C:comp-filter></C:filter></C:calendar-query>'
        ).encode()
        _, narrow_xml, _ = dav.request("REPORT", calendar_path, body=narrow,
                                       headers={"Content-Type": "application/xml", "Depth": "0"})
        add(checks, "calendar-query-time-range-selects-and-excludes",
            b"DAV created event" in query_xml and b"getetag" in query_xml
            and narrow_xml.count(b"<D:response>") == 0,
            {"selected_bytes": len(query_xml), "excluded_responses": narrow_xml.count(b"<D:response>")})

        multiget = (
            '<?xml version="1.0" encoding="utf-8"?>'
            '<C:calendar-multiget xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">'
            '<D:prop><D:getetag/><C:calendar-data/></D:prop>'
            f'<D:href>{calendar_path}{href}</D:href>'
            f'<D:href>{calendar_path}missing-object.ics</D:href>'
            '</C:calendar-multiget>'
        ).encode()
        _, multiget_xml, _ = dav.request("REPORT", calendar_path, body=multiget,
                                         headers={"Content-Type": "application/xml", "Depth": "0"})
        add(checks, "calendar-multiget-returns-found-and-404-members",
            b"DAV created event" in multiget_xml and b"404 Not Found" in multiget_xml
            and b"missing-object.ics" in multiget_xml,
            {"bytes": len(multiget_xml)})

        entity_attack = (
            '<?xml version="1.0"?><!DOCTYPE x [<!ENTITY e SYSTEM "file:///etc/passwd">]>'
            '<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">'
            '<D:prop><D:getetag/></D:prop><C:filter><C:comp-filter name="VCALENDAR"/></C:filter>'
            '</C:calendar-query>'
        ).encode()
        entity_status, entity_body, _ = dav.request("REPORT", calendar_path, body=entity_attack,
                                                    headers={"Content-Type": "application/xml", "Depth": "0"},
                                                    expected=(400,))
        cross_kind, _, _ = dav.request("REPORT", contacts_path, body=query,
                                       headers={"Content-Type": "application/xml", "Depth": "0"}, expected=(400,))
        add(checks, "report-rejects-doctype-entities-and-cross-kind-reports",
            entity_status == 400 and b"root:" not in entity_body and cross_kind == 400,
            {"entity_http": entity_status, "cross_kind_http": cross_kind})

        # --- incremental sync -------------------------------------------------
        initial_sync = (
            '<?xml version="1.0" encoding="utf-8"?>'
            '<D:sync-collection xmlns:D="DAV:"><D:sync-token/><D:sync-level>1</D:sync-level>'
            '<D:prop><D:getetag/></D:prop></D:sync-collection>'
        ).encode()
        _, sync_all_xml, _ = dav.request("REPORT", calendar_path, body=initial_sync,
                                         headers={"Content-Type": "application/xml", "Depth": "0"})
        token = extract_tag(sync_all_xml, "sync-token")
        incremental = (
            '<?xml version="1.0" encoding="utf-8"?>'
            f'<D:sync-collection xmlns:D="DAV:"><D:sync-token>{token}</D:sync-token>'
            '<D:sync-level>1</D:sync-level><D:prop><D:getetag/></D:prop></D:sync-collection>'
        ).encode()
        _, quiet_xml, _ = dav.request("REPORT", calendar_path, body=incremental,
                                      headers={"Content-Type": "application/xml", "Depth": "0"})
        dav.request("PUT", calendar_path + "sync-probe.ics",
                    body=ical("sync-probe@shnas", "Sync probe", "20260902T010000Z", "20260902T020000Z"),
                    headers={"Content-Type": CALENDAR_MEDIA}, expected=(201,))
        _, changed_xml, _ = dav.request("REPORT", calendar_path, body=incremental,
                                        headers={"Content-Type": "application/xml", "Depth": "0"})
        add(checks, "sync-collection-token-reports-only-changes",
            token.startswith("urn:shnas:pim:") and quiet_xml.count(b"<D:response>") == 0
            and b"sync-probe.ics" in changed_xml and b"e2e-dav-event.ics" not in changed_xml,
            {"token_shape_ok": token.startswith("urn:shnas:pim:"),
             "quiet_responses": quiet_xml.count(b"<D:response>"),
             "sees_new_object": b"sync-probe.ics" in changed_xml,
             "omits_unchanged": b"e2e-dav-event.ics" not in changed_xml})

        dav.request("DELETE", calendar_path + "sync-probe.ics", expected=(200, 204))
        _, tombstone_xml, _ = dav.request("REPORT", calendar_path, body=incremental,
                                          headers={"Content-Type": "application/xml", "Depth": "0"})
        gone_status, _, _ = dav.request("GET", calendar_path + "sync-probe.ics", expected=(404,))
        add(checks, "deletes-produce-sync-tombstones",
            b"sync-probe.ics" in tombstone_xml and b"404 Not Found" in tombstone_xml and gone_status == 404,
            {"tombstone_present": b"sync-probe.ics" in tombstone_xml, "get_after_delete": gone_status})

        # --- CardDAV ----------------------------------------------------------
        vcf_status, _, vcf_headers = dav.request("PUT", contacts_path + "e2e-dav-contact.vcf",
                                                 body=vcard("e2e-dav-contact@shnas", "Grace Hopper", "grace@example.test"),
                                                 headers={"Content-Type": CONTACT_MEDIA}, expected=(201,))
        _, vcf_body, vcf_get_headers = dav.request("GET", contacts_path + "e2e-dav-contact.vcf", expected=(200,))
        addressbook_query = (
            '<?xml version="1.0" encoding="utf-8"?>'
            '<A:addressbook-query xmlns:D="DAV:" xmlns:A="urn:ietf:params:xml:ns:carddav">'
            '<D:prop><D:getetag/><A:address-data/></D:prop>'
            '<A:filter><A:prop-filter name="FN"><A:text-match>Hopper</A:text-match></A:prop-filter></A:filter>'
            '</A:addressbook-query>'
        ).encode()
        _, ab_xml, _ = dav.request("REPORT", contacts_path, body=addressbook_query,
                                    headers={"Content-Type": "application/xml", "Depth": "0"})
        miss_query = addressbook_query.replace(b"Hopper", b"NoSuchPerson")
        _, ab_miss_xml, _ = dav.request("REPORT", contacts_path, body=miss_query,
                                         headers={"Content-Type": "application/xml", "Depth": "0"})
        add(checks, "carddav-put-get-and-addressbook-query",
            vcf_status == 201 and bool(vcf_headers.get("etag")) and b"Grace Hopper" in vcf_body
            and vcf_get_headers.get("content-type", "").startswith(CONTACT_MEDIA)
            and b"Hopper" in ab_xml and ab_miss_xml.count(b"<D:response>") == 0,
            {"put": vcf_status, "get_bytes": len(vcf_body), "matched_bytes": len(ab_xml),
             "unmatched_responses": ab_miss_xml.count(b"<D:response>")})

        _, api_after_dav, _ = admin.request("GET", f"/api/v2/pim/objects?collection_id={contacts_id}&q=hopper")
        dav_visible = api_after_dav.get("objects", [])
        add(checks, "dav-writes-are-visible-to-the-json-api",
            len(dav_visible) == 1 and dav_visible[0].get("full_name") == "Grace Hopper",
            {"count": len(dav_visible), "full_name": dav_visible[0].get("full_name") if dav_visible else None})

        # --- cross-user isolation ---------------------------------------------
        admin.request("POST", "/api/v2/admin/users", csrf=True, expected=(200, 201), value={
            "username": "e2e_other", "password": other_password, "role": "user",
            "quota_bytes": 64 * 1024 * 1024,
        })
        other_dav = Dav(base, "e2e_other", other_password)
        foreign_home, _, _ = other_dav.request("PROPFIND", f"/caldav/{owner}/", headers={"Depth": "1"}, expected=(403,))
        foreign_collection, _, _ = other_dav.request("PROPFIND", calendar_path, headers={"Depth": "1"}, expected=(403,))
        foreign_object, _, _ = other_dav.request("GET", calendar_path + href, expected=(403,))
        foreign_write, _, _ = other_dav.request("PUT", calendar_path + "intruder.ics", body=body,
                                                headers={"Content-Type": CALENDAR_MEDIA}, expected=(403,))
        other = Session(base)
        other.login("e2e_other", other_password)
        foreign_api, _, _ = other.request("GET", f"/api/v2/pim/objects?collection_id={calendar_id}", expected=(404,))
        _, other_collections, _ = other.request("GET", "/api/v2/pim/collections")
        other_ids = {item["id"] for item in other_collections.get("collections", [])}
        add(checks, "cross-user-pim-access-is-denied",
            foreign_home == 403 and foreign_collection == 403 and foreign_object == 403
            and foreign_write == 403 and foreign_api == 404
            and calendar_id not in other_ids and contacts_id not in other_ids,
            {"home": foreign_home, "collection": foreign_collection, "object": foreign_object,
             "write": foreign_write, "json_api": foreign_api,
             "own_collections": len(other_ids), "leaks_owner_ids": bool(other_ids & {calendar_id, contacts_id})})

        # --- JSON delete + restart persistence --------------------------------
        admin.request("DELETE", f"/api/v2/pim/objects/{contact_id}", csrf=True)
        _, contacts_after_delete, _ = admin.request("GET", f"/api/v2/pim/objects?collection_id={contacts_id}&q=lovelace")
        add(checks, "json-api-delete-removes-object",
            len(contacts_after_delete.get("objects", [])) == 0,
            {"remaining": len(contacts_after_delete.get("objects", []))})

        before_restart = db_snapshot(database)
        run(["docker", "restart", container])
        wait_http(base, container, args.health_seconds)
        restarted = Session(base)
        restarted.login("e2e_admin", admin_password)
        _, persisted, _ = restarted.request(
            "GET", f"/api/v2/pim/objects?collection_id={calendar_id}&from={start_at}&to={start_at + 86400 * 400}")
        titles = sorted(item.get("title", "") for item in persisted.get("objects", []))
        _, persisted_contacts, _ = restarted.request("GET", f"/api/v2/pim/objects?collection_id={contacts_id}&q=hopper")
        restarted_dav = Dav(base, "e2e_admin", admin_password)
        _, after_restart_get, _ = restarted_dav.request("GET", calendar_path + href, expected=(200,))
        add(checks, "pim-state-survives-restart",
            "Quarterly review (moved)" in titles and "DAV created event" in titles
            and len(persisted_contacts.get("objects", [])) == 1
            and b"BEGIN:VCALENDAR" in after_restart_get,
            {"titles": titles, "contacts": len(persisted_contacts.get("objects", []))})

        after = db_snapshot(database)
        add(checks, "database-integrity-and-change-journal-consistency",
            after["schema"] == args.expected_schema and after["quick_check"] == "ok" and after["foreign_key_issues"] == 0
            and after["orphan_objects"] == 0 and after["collections"] >= 4
            and after["live_objects"] == before_restart["live_objects"]
            and after["changes"] >= after["live_objects"],
            {**after, "live_objects_before_restart": before_restart["live_objects"],
             "expected_schema": args.expected_schema})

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
