#!/usr/bin/env python3
"""Third-party client interoperability check for shNAS CalDAV/CardDAV.

The other schema61 gate drives the protocol with hand-written XML, which proves
the server does what *we* expect. This one drives it with two independent client
stacks that were not written against shNAS:

- `caldav` for CalDAV discovery, principal lookup, calendar enumeration,
  time-range search and event round-tripping;
- `vdirsyncer`'s CardDAV storage, a real sync client, for addressbook
  discovery, upload, conditional update and deletion.

`vobject` parses what comes back, so a malformed iCalendar or vCard body fails
the check instead of passing as an opaque blob.

shNAS requires a trusted-proxy HTTPS assertion on the PIM DAV surface, so the
candidate runs behind an nginx front end that terminates the client connection
and forwards the assertion, which is also how it is deployed for real.
"""
from __future__ import annotations

import argparse
import asyncio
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

NGINX_CONF = """
server {
    listen 8080;
    server_name _;
    client_max_body_size 32m;
    location / {
        proxy_pass http://candidate:8080;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Proto https;
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_pass_request_headers on;
    }
}
"""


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


def wait_http(url: str, container: str, seconds: int) -> None:
    deadline = time.monotonic() + seconds
    last = "not-ready"
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(url, timeout=2) as response:
                if response.status == 200:
                    return
        except urllib.error.HTTPError as error:
            if error.code < 500:
                return
            last = str(error)
        except Exception as error:
            last = str(error)
        time.sleep(0.25)
    logs = run(["docker", "logs", "--tail", "80", container], check=False)
    raise RuntimeError(f"health-timeout:{last}:{(logs.stderr or logs.stdout)[-1200:]}")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--server-image", required=True)
    parser.add_argument("--nginx-image", default="nginx:alpine")
    parser.add_argument("--output", required=True)
    parser.add_argument("--port", type=int, default=18150)
    parser.add_argument("--health-seconds", type=int, default=45)
    args = parser.parse_args()
    if os.geteuid() != 0:
        raise SystemExit("schema61-pim-client-interop-requires-root")

    import caldav
    import vobject
    import vdirsyncer
    import aiohttp
    from vdirsyncer.storage.dav import CardDAVStorage
    from vdirsyncer.vobject import Item

    output = pathlib.Path(args.output).resolve()
    nonce = f"{os.getpid()}-{secrets.token_hex(4)}"
    network = f"shnas-interop-net-{nonce}"
    candidate = f"shnas-interop-candidate-{nonce}"
    proxy = f"shnas-interop-proxy-{nonce}"
    temp = pathlib.Path(tempfile.mkdtemp(prefix="shnas-interop-", dir="/tmp"))
    data = temp / "data"
    data.mkdir(mode=0o700)
    conf = temp / "interop.conf"
    conf.write_text(NGINX_CONF, encoding="utf-8")
    os.chmod(conf, 0o644)
    admin_password = "Admin9!" + secrets.token_urlsafe(24)
    server_secret = secrets.token_urlsafe(48)
    result: dict[str, Any] = {
        "v": 1,
        "kind": "shnas-schema61-pim-client-interop",
        "server_image": args.server_image,
        "server_image_id": image_id(args.server_image),
        "clients": {"caldav": caldav.__version__,
                    "vdirsyncer": getattr(vdirsyncer, "__version__", "unknown")},
        "checks": [],
    }
    checks: list[dict[str, Any]] = result["checks"]
    try:
        uid, gid = uid_gid(args.server_image)
        os.chown(data, uid, gid)
        run(["docker", "network", "create", network])
        run([
            "docker", "run", "-d", "--name", candidate, "--network", network,
            "--network-alias", "candidate", "--read-only", "--cap-drop", "ALL",
            "--security-opt", "no-new-privileges:true", "--tmpfs", "/tmp:rw,noexec,nosuid,size=64m",
            "-e", "NAS_ROOT=/data", "-e", "NAS_DB=/data/.shnas.db",
            "-e", f"NAS_SECRET={server_secret}", "-e", "NAS_USER=e2e_admin", "-e", f"NAS_PASSWORD={admin_password}",
            "-e", "NAS_TRUSTED_PROXIES=172.16.0.0/12,10.0.0.0/8,192.168.0.0/16",
            "-v", f"{data}:/data", args.server_image,
        ])
        run([
            "docker", "run", "-d", "--name", proxy, "--network", network,
            "-p", f"127.0.0.1:{args.port}:8080",
            "-v", f"{conf}:/etc/nginx/conf.d/default.conf:ro", args.nginx_image,
        ])
        base = f"http://127.0.0.1:{args.port}"
        wait_http(base + "/api/health", candidate, args.health_seconds)

        # Enable the PIM feature before the client connects. shNAS marks its
        # session cookies Secure and this harness reaches nginx over plain HTTP on
        # loopback, so a cookie-session admin call cannot complete here. The admin
        # API path for this flag is already covered by the schema61 E2E gate, so
        # the flag is set directly and the server restarted to pick it up. What
        # this script exists to prove is third-party client interoperability.
        run(["docker", "stop", candidate])
        connection = sqlite3.connect(data / ".shnas.db", timeout=10)
        try:
            connection.execute(
                "INSERT INTO feature_flags(name,enabled) VALUES('pim',1) "
                "ON CONFLICT(name) DO UPDATE SET enabled=1")
            connection.commit()
        finally:
            connection.close()
        run(["docker", "start", candidate])
        wait_http(base + "/api/health", candidate, args.health_seconds)

        client = caldav.DAVClient(url=base + "/caldav/", username="e2e_admin", password=admin_password)

        principal = client.principal()
        add(checks, "third-party-client-resolves-principal",
            principal is not None and bool(str(principal.url)),
            {"principal_url": str(principal.url)})

        calendars = principal.calendars()
        names = sorted(str(calendar.url).rstrip("/").rsplit("/", 1)[-1] for calendar in calendars)
        add(checks, "third-party-client-enumerates-calendars",
            len(calendars) >= 1 and "personal" in names, {"calendars": names})

        calendar = next(c for c in calendars if str(c.url).rstrip("/").endswith("personal"))
        event_ical = (
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//interop//test//EN\r\n"
            "BEGIN:VEVENT\r\nUID:interop-client-event@shnas\r\nDTSTAMP:20260828T000000Z\r\n"
            "DTSTART:20260915T090000Z\r\nDTEND:20260915T100000Z\r\n"
            "SUMMARY:Interop client event\r\nLOCATION:Client room\r\n"
            "END:VEVENT\r\nEND:VCALENDAR\r\n"
        )
        created = calendar.save_event(event_ical)
        add(checks, "third-party-client-creates-an-event",
            bool(str(created.url)) and str(created.url).endswith(".ics"),
            {"object_url": str(created.url).rsplit("/", 1)[-1]})

        fetched = calendar.events()
        parsed = [vobject.readOne(event.data) for event in fetched]
        summaries = sorted(
            str(component.vevent.summary.value)
            for component in parsed if hasattr(component, "vevent"))
        add(checks, "third-party-client-reads-back-parseable-icalendar",
            len(fetched) >= 1 and "Interop client event" in summaries,
            {"events": len(fetched), "summaries": summaries})

        found = calendar.date_search(
            start=__import__("datetime").datetime(2026, 9, 1),
            end=__import__("datetime").datetime(2026, 10, 1), expand=False)
        empty = calendar.date_search(
            start=__import__("datetime").datetime(2027, 1, 1),
            end=__import__("datetime").datetime(2027, 2, 1), expand=False)
        add(checks, "third-party-client-time-range-search-selects-and-excludes",
            len(found) >= 1 and len(empty) == 0,
            {"in_range": len(found), "out_of_range": len(empty)})

        by_url = calendar.event_by_url(created.url)
        by_uid = calendar.event_by_uid("interop-client-event@shnas")
        add(checks, "third-party-client-fetches-by-url-and-uid",
            "Interop client event" in by_url.data and "Interop client event" in by_uid.data,
            {"by_url_ok": "Interop client event" in by_url.data,
             "by_uid_ok": "Interop client event" in by_uid.data})

        component = vobject.readOne(by_url.data)
        component.vevent.summary.value = "Interop client event (updated)"
        by_url.data = component.serialize()
        by_url.save()
        reread = vobject.readOne(calendar.event_by_uid("interop-client-event@shnas").data)
        add(checks, "third-party-client-updates-an-existing-event",
            str(reread.vevent.summary.value) == "Interop client event (updated)",
            {"summary": str(reread.vevent.summary.value)})

        created.delete()
        remaining = calendar.events()
        add(checks, "third-party-client-deletes-an-event",
            len(remaining) == 0, {"remaining": len(remaining)})

        # --- CardDAV through vdirsyncer, a second independent client ----------
        # vdirsyncer 0.20's storage API is asyncio-based, so the CardDAV half runs
        # inside an event loop and reports its findings back as ordinary checks.
        vcard = (
            "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:interop-client-contact@shnas\r\n"
            "FN:Interop Contact\r\nEMAIL:interop@example.test\r\nEND:VCARD\r\n"
        )

        async def carddav_probe() -> list[tuple[str, bool, Any]]:
            found: list[tuple[str, bool, Any]] = []
            connector = aiohttp.TCPConnector()
            credentials = {"url": base + "/carddav/", "username": "e2e_admin",
                           "password": admin_password, "connector": connector}
            discovered = [entry async for entry in CardDAVStorage.discover(**credentials)]
            book_names = sorted(str(entry["collection"]) for entry in discovered)
            found.append(("second-client-discovers-addressbooks",
                          len(discovered) >= 1 and "contacts" in book_names,
                          {"addressbooks": book_names}))

            # Bind the storage to the addressbook URL the client itself
            # discovered, rather than assuming a layout. This is what proves
            # discovery actually returned something usable.
            contacts_book = next(entry for entry in discovered
                                 if str(entry["collection"]) == "contacts")
            storage = CardDAVStorage(**{**credentials, **contacts_book})
            href, card_etag = await storage.upload(Item(vcard))
            listed = [entry async for entry in storage.list()]
            fetched_item, _ = await storage.get(href)
            parsed = vobject.readOne(fetched_item.raw)
            found.append(("second-client-uploads-and-reads-a-parseable-vcard",
                          bool(href) and bool(card_etag) and len(listed) == 1
                          and str(parsed.fn.value) == "Interop Contact"
                          and str(parsed.email.value) == "interop@example.test",
                          {"hrefs": len(listed), "full_name": str(parsed.fn.value)}))

            new_etag = await storage.update(
                href, Item(vcard.replace("Interop Contact", "Interop Renamed")), card_etag)
            reread, _ = await storage.get(href)
            renamed = vobject.readOne(reread.raw)
            found.append(("second-client-updates-a-contact-and-rotates-the-etag",
                          new_etag != card_etag and str(renamed.fn.value) == "Interop Renamed",
                          {"etag_rotated": new_etag != card_etag,
                           "full_name": str(renamed.fn.value)}))

            stale_detail = "accepted"
            stale_rejected = False
            try:
                await storage.update(href, Item(vcard), card_etag)
            except Exception as error:
                stale_detail = type(error).__name__
                stale_rejected = True
            found.append(("second-client-stale-etag-update-is-refused",
                          stale_rejected, {"outcome": stale_detail}))

            await storage.delete(href, new_etag)
            remaining = [entry async for entry in storage.list()]
            found.append(("second-client-deletes-a-contact",
                          len(remaining) == 0, {"remaining": len(remaining)}))
            await connector.close()
            return found

        for name, passed, detail in asyncio.run(carddav_probe()):
            add(checks, name, passed, detail)
    except Exception as error:
        result["error"] = f"{type(error).__name__}:{error}"[:600]
    finally:
        run(["docker", "rm", "-f", proxy], check=False)
        run(["docker", "rm", "-f", candidate], check=False)
        run(["docker", "network", "rm", network], check=False)
        shutil.rmtree(temp, ignore_errors=True)

    result["passed"] = "error" not in result and all(check["passed"] for check in checks)
    result["summary"] = {"passed": sum(1 for check in checks if check["passed"]), "total": len(checks)}
    write_result(output, result)
    if not result["passed"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
