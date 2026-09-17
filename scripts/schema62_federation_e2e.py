#!/usr/bin/env python3
"""Two-instance OCM federation end-to-end gate (schema62).

Stands up two independent shNAS servers on a private docker network, each with
its own data root, database and OCM provider domain, then drives a real
server-to-server share: discovery, peer allowlisting, share delivery, recipient
acceptance, and a data pull authorized only by the OCM sharedSecret.

The point is to prove the protocol works between two separate servers, not to
restate handler unit tests. It also pins the security posture that makes an
unauthenticated inbound endpoint safe:

  * every surface is invisible while the feature flag is off,
  * an unregistered peer cannot deliver a share,
  * a registered peer cannot forge a third-party sender domain,
  * a wrong or revoked sharedSecret cannot read bytes,
  * a peer cannot escape the shared subtree via traversal.

Production is never touched: fresh temp data roots, loopback-only ports.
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
import socket
import sqlite3
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from typing import Any


class NoRedirect(urllib.request.HTTPRedirectHandler):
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
    value = run(["docker", "run", "--rm", "--entrypoint", "sh", image, "-c",
                 "printf '%s:%s' \"$(id -u)\" \"$(id -g)\""]).stdout.strip()
    uid, gid = value.split(":", 1)
    return int(uid), int(gid)


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def add(checks: list[dict[str, Any]], name: str, passed: bool, detail: Any) -> None:
    checks.append({"name": name, "passed": bool(passed), "detail": detail})
    print(f"[{'PASS' if passed else 'FAIL'}] {name}" + ("" if passed else f" :: {detail!r}"))


def write_result(path: pathlib.Path, result: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    staged = path.with_name(path.name + ".tmp")
    # Some details carry response bodies as bytes; render them readably.
    def coerce(value: Any) -> Any:
        if isinstance(value, (bytes, bytearray)):
            return value[:400].decode("utf-8", "replace")
        raise TypeError(f"unserializable:{type(value).__name__}")

    staged.write_text(json.dumps(result, ensure_ascii=False, sort_keys=True, indent=2, default=coerce) + "\n",
                      encoding="utf-8")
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
            response = self.opener.open(request, timeout=60)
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
        _, document, _ = self.request("POST", "/api/v2/login",
                                      value={"username": username, "password": password, "remember": False})
        self.csrf = document.get("csrf", "")
        if not self.csrf:
            raise RuntimeError("login-missing-csrf")


def ocm_dav(base: str, provider_id: str, secret: str, path: str = "", *, method: str = "GET",
            depth: str | None = None, basic: bool = True,
            expected: tuple[int, ...] = (200,)) -> tuple[int, bytes]:
    """Fetch from the OCM data plane exactly as a remote peer would."""
    url = f"{base.rstrip('/')}/ocm/dav/{provider_id}" + (f"/{path}" if path else "")
    if basic:
        token = base64.b64encode(f"{provider_id}:{secret}".encode()).decode()
        headers = {"Authorization": f"Basic {token}"}
    else:
        headers = {"Authorization": f"Bearer {secret}"}
    if depth is not None:
        headers["Depth"] = depth
    request = urllib.request.Request(url, headers=headers, method=method)
    opener = urllib.request.build_opener(NoRedirect)
    try:
        response = opener.open(request, timeout=60)
        status, payload = response.status, response.read(8 * 1024 * 1024)
    except urllib.error.HTTPError as error:
        status, payload = error.code, error.read(1024 * 1024)
    if status not in expected:
        raise RuntimeError(f"ocm-dav-failed:{method}:{url}:{status}:{payload[:200]!r}")
    return status, payload


def wait_http(base: str, container: str, seconds: int) -> dict[str, Any]:
    deadline = time.monotonic() + seconds
    last = "not-ready"
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(base + "/api/health", timeout=2) as response:
                if response.status == 200:
                    return json.loads(response.read())
        except Exception as error:  # noqa: BLE001
            last = str(error)
        time.sleep(0.25)
    logs = run(["docker", "logs", "--tail", "120", container], check=False)
    raise RuntimeError(f"health-timeout:{last}:{(logs.stderr or logs.stdout)[-1600:]}")


def recover_shared_secret(node: "Node", provider_id: str) -> str:
    """Decrypt the stored sharedSecret exactly as the recipient server does.

    The recipient encrypts the peer's credential with AES-256-GCM under
    sha256("shNAS-federation-secret-v1\\0" + NAS_SECRET), with the providerId as
    additional authenticated data. Reproducing that here proves the value really
    is encrypted at rest and lets the data-plane checks act as the real peer.
    """
    from cryptography.hazmat.primitives.ciphers.aead import AESGCM
    import hashlib

    connection = sqlite3.connect(f"file:{node.database}?mode=ro", uri=True, timeout=5)
    try:
        row = connection.execute(
            "SELECT secret_cipher,secret_nonce FROM federation_incoming_shares WHERE provider_id=?",
            (provider_id,)).fetchone()
    finally:
        connection.close()
    if not row:
        raise RuntimeError("incoming-share-row-missing")
    ciphertext, nonce = bytes(row[0]), bytes(row[1])
    if ciphertext == node.secret.encode():
        raise RuntimeError("secret-stored-in-plaintext")
    key = hashlib.sha256(b"shNAS-federation-secret-v1\x00" + node.secret.encode()).digest()
    return AESGCM(key).decrypt(nonce, ciphertext, provider_id.encode()).decode()

class Node:
    """One shNAS server acting as an OCM provider."""

    def __init__(self, tag: str, image: str, network: str, host: str, admin: str, port: str = ""):
        self.image = image
        self.network = network
        self.host = host
        # OCM addresses are user@domain, and domain carries the port when the
        # peer is not on 443/80.
        self.domain = f"{host}:{port}" if port else host
        self.admin = admin
        self.password = "Admin9!" + secrets.token_urlsafe(24)
        self.secret = secrets.token_urlsafe(48)
        self.container = f"shnas-fed-{tag}-{os.getpid()}-{secrets.token_hex(3)}"
        self.port = free_port()
        self.temp = pathlib.Path(tempfile.mkdtemp(prefix=f"shnas-fed-{tag}-", dir="/tmp"))
        self.data = self.temp / "data"
        self.data.mkdir(mode=0o700)
        self.session = Session(self.base)

    @property
    def base(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    @property
    def database(self) -> pathlib.Path:
        return self.data / ".shnas.db"

    def start(self) -> None:
        uid, gid = uid_gid(self.image)
        os.chown(self.data, uid, gid)
        run([
            "docker", "run", "-d", "--name", self.container, "--network", self.network,
            # Alias is the bare hostname; the port lives in the OCM domain.
            "--network-alias", self.host, "--read-only", "--cap-drop", "ALL",
            "--security-opt", "no-new-privileges:true", "--tmpfs", "/tmp:rw,noexec,nosuid,size=64m",
            "-p", f"127.0.0.1:{self.port}:8080",
            "-e", "NAS_ROOT=/data", "-e", "NAS_DB=/data/.shnas.db",
            "-e", f"NAS_SECRET={self.secret}", "-e", f"NAS_USER={self.admin}", "-e", f"NAS_PASSWORD={self.password}",
            # OCM addresses are derived from this domain; peers reach it by network alias.
            "-e", f"NAS_FEDERATION_DOMAIN={self.domain}",
            # Two containers on a docker bridge are a private-range, plaintext
            # link. Both escape hatches default to off in a real deployment; the
            # gate opts in explicitly so the LAN/VPN peer shape is exercised.
            "-e", "NAS_FEDERATION_ALLOW_PRIVATE_PEERS=1",
            "-e", "NAS_FEDERATION_ALLOW_PLAINTEXT_PEERS=1",
            "-e", "NAS_TRUSTED_PROXIES=127.0.0.1,::1,172.16.0.0/12,10.0.0.0/8,192.168.0.0/16",
            "-v", f"{self.data}:/data", self.image,
        ])

    def health(self, seconds: int) -> dict[str, Any]:
        return wait_http(self.base, self.container, seconds)

    def login(self) -> None:
        self.session = Session(self.base)
        self.session.login(self.admin, self.password)

    def schema(self) -> int:
        connection = sqlite3.connect(f"file:{self.database}?mode=ro", uri=True, timeout=5)
        try:
            return int(connection.execute("SELECT MAX(version) FROM schema_migrations").fetchone()[0] or 0)
        finally:
            connection.close()

    def enable_federation(self, seconds: int) -> None:
        """Enable the flag directly.

        shNAS session cookies are Secure, so the admin API cannot be driven over
        plain HTTP here. Writing the flag and restarting matches how the PIM gate
        handles the same constraint.
        """
        connection = sqlite3.connect(self.database, timeout=10)
        try:
            connection.execute(
                "INSERT INTO feature_flags(name,enabled) VALUES('federation',1)"
                " ON CONFLICT(name) DO UPDATE SET enabled=1")
            connection.commit()
        finally:
            connection.close()
        run(["docker", "restart", self.container])
        self.health(seconds)
        self.login()

    def seed_share_fixture(self) -> None:
        """Create the shared folder on the host.

        The container runs read-only, so fixtures are written through the bind
        mount and chowned to the image uid the server runs as.
        """
        homes = sorted((self.data / "homes").iterdir())
        if not homes:
            raise RuntimeError("no-home-directory-provisioned")
        home = homes[0]
        nested = home / "fedshare" / "nested"
        nested.mkdir(parents=True, exist_ok=True)
        (home / "fedshare" / "hello.txt").write_bytes(b"federated-hello")
        (nested / "deep.txt").write_bytes(b"deep")
        # A sibling file outside the share, used for the traversal check.
        (home / "outside.txt").write_bytes(b"secret-outside")
        uid, gid = uid_gid(self.image)
        for path in [home / "fedshare", nested, home / "fedshare" / "hello.txt",
                     nested / "deep.txt", home / "outside.txt"]:
            os.chown(path, uid, gid)

    def audit_actions(self) -> list[str]:
        connection = sqlite3.connect(f"file:{self.database}?mode=ro", uri=True, timeout=5)
        try:
            return [row[0] for row in connection.execute(
                "SELECT action FROM audit_log WHERE action LIKE 'federation.%' ORDER BY created")]
        finally:
            connection.close()

    def audit_details(self) -> str:
        connection = sqlite3.connect(f"file:{self.database}?mode=ro", uri=True, timeout=5)
        try:
            return " ".join(str(row[0]) for row in connection.execute(
                "SELECT detail FROM audit_log WHERE action LIKE 'federation.%'"))
        finally:
            connection.close()

    def cleanup(self) -> None:
        run(["docker", "rm", "-f", self.container], check=False)
        shutil.rmtree(self.temp, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--server-image", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--expected-schema", type=int, default=62)
    parser.add_argument("--health-seconds", type=int, default=90)
    args = parser.parse_args()

    if os.geteuid() != 0:
        raise SystemExit("must run as root: container data roots are image-uid owned")

    network = f"shnas-fed-net-{os.getpid()}-{secrets.token_hex(3)}"
    # The OCM provider domain must include the port peers actually connect to.
    # Containers listen on 8080 and reach each other by network alias, so the
    # advertised domain is host:port rather than a bare hostname.
    alpha = Node("a", args.server_image, network, "alpha.test", "alpha_admin", "8080")
    bravo = Node("b", args.server_image, network, "bravo.test", "bravo_admin", "8080")
    result: dict[str, Any] = {
        "v": 1,
        "kind": "shnas-schema62-federation-e2e",
        "server_image": args.server_image,
        "server_image_id": image_id(args.server_image),
        "checks": [],
    }
    checks: list[dict[str, Any]] = result["checks"]
    run(["docker", "network", "create", network])
    try:
        for node in (alpha, bravo):
            node.start()
            health = node.health(args.health_seconds)
            add(checks, f"health-{node.domain}", health.get("status") == "ok", {"status": health.get("status")})
            add(checks, f"schema-{node.domain}", node.schema() == args.expected_schema, node.schema())
            node.login()

        # ---- disabled posture: nothing federated works before the flag ------
        status, doc, _ = alpha.session.request("GET", "/.well-known/ocm")
        add(checks, "discovery-reports-disabled-before-enable",
            status == 200 and doc.get("enabled") is False, {"status": status, "enabled": doc.get("enabled")})
        refused, _, _ = alpha.session.request("POST", "/ocm/shares", value={"providerId": "x"}, expected=(404,))
        add(checks, "inbound-share-refused-while-disabled", refused == 404, refused)
        refused, _, _ = alpha.session.request("POST", "/ocm/invite-accepted", value={"token": "x"}, expected=(404,))
        add(checks, "invite-accepted-refused-while-disabled", refused == 404, refused)
        _, caps_off, _ = alpha.session.request("GET", "/api/v2/capabilities")
        add(checks, "capability-false-while-disabled",
            caps_off.get("capabilities", {}).get("federation") is False, caps_off.get("capabilities", {}).get("federation"))
        refused, _, _ = alpha.session.request("GET", "/api/v2/admin/federation/peers", expected=(404,))
        add(checks, "peer-list-hidden-while-disabled", refused == 404, refused)

        for node in (alpha, bravo):
            node.enable_federation(args.health_seconds)

        # ---- discovery ------------------------------------------------------
        _, doc, headers = alpha.session.request("GET", "/.well-known/ocm")
        resource_types = doc.get("resourceTypes") or []
        advertises = any(entry.get("name") == "file" and "user" in (entry.get("shareTypes") or [])
                         and "webdav" in (entry.get("protocols") or {}) for entry in resource_types)
        add(checks, "discovery-advertises-user-file-webdav",
            doc.get("enabled") is True and bool(doc.get("apiVersion")) and advertises, doc)
        _, legacy, _ = alpha.session.request("GET", "/ocm-provider")
        # request_id is per-response, so compare the protocol payload only.
        stable = {k: v for k, v in doc.items() if k != "request_id"}
        stable_legacy = {k: v for k, v in legacy.items() if k != "request_id"}
        add(checks, "legacy-ocm-provider-alias-matches", stable_legacy == stable, {"legacy": stable_legacy})
        _, caps_on, _ = alpha.session.request("GET", "/api/v2/capabilities")
        add(checks, "capability-true-after-enable",
            caps_on.get("capabilities", {}).get("federation") is True, caps_on.get("capabilities", {}).get("federation"))

        # ---- peer allowlist -------------------------------------------------
        status, peer, _ = alpha.session.request(
            "POST", "/api/v2/admin/federation/peers", csrf=True,
            value={"domain": bravo.domain, "inbound_enabled": True, "outbound_enabled": True}, expected=(201,))
        add(checks, "peer-registration-probes-discovery",
            status == 201 and peer.get("peer", {}).get("end_point", "").endswith("/ocm"), peer)
        status, _, _ = bravo.session.request(
            "POST", "/api/v2/admin/federation/peers", csrf=True,
            value={"domain": alpha.domain}, expected=(201,))
        add(checks, "reverse-peer-registration", status == 201, status)
        rejected, _, _ = alpha.session.request(
            "POST", "/api/v2/admin/federation/peers", csrf=True,
            value={"domain": "no-such-peer.test"}, expected=(400, 404, 502))
        add(checks, "unreachable-peer-rejected-at-registration", rejected in (400, 404, 502), rejected)
        self_peer, _, _ = alpha.session.request(
            "POST", "/api/v2/admin/federation/peers", csrf=True,
            value={"domain": alpha.domain}, expected=(400,))
        add(checks, "self-peering-refused", self_peer == 400, self_peer)

        # ---- share a folder from alpha to bravo -----------------------------
        alpha.seed_share_fixture()
        status, share, _ = alpha.session.request(
            "POST", "/api/v2/federation/shares", csrf=True,
            value={"share_with": f"{bravo.admin}@{bravo.domain}", "scope": "home",
                   "path": "fedshare", "permissions": "read"}, expected=(201,))
        provider_id = share.get("share", {}).get("id", "")
        add(checks, "outgoing-folder-share-accepted-by-peer",
            status == 201 and bool(provider_id) and share["share"]["resource_type"] == "folder", share)

        _, incoming, _ = bravo.session.request("GET", "/api/v2/federation/incoming")
        landed = [row for row in incoming.get("shares", []) if row.get("provider_id") == provider_id]
        add(checks, "share-landed-on-recipient-as-pending",
            len(landed) == 1 and landed[0]["state"] == "pending"
            and landed[0]["owner"] == f"{alpha.admin}@{alpha.domain}", incoming)

        incoming_id = landed[0]["id"] if landed else ""
        status, accepted, _ = bravo.session.request(
            "POST", f"/api/v2/federation/incoming/{incoming_id}", csrf=True, value={"accept": True})
        add(checks, "recipient-can-accept", status == 200 and accepted.get("state") == "accepted", accepted)

        # The sharedSecret is the peer's credential; it must never be readable
        # back out of the sender, in plaintext or via the audit log.
        sender_db = sqlite3.connect(f"file:{alpha.database}?mode=ro", uri=True, timeout=5)
        try:
            verifier = sender_db.execute(
                "SELECT secret_verifier FROM federation_outgoing_shares WHERE id=?", (provider_id,)).fetchone()[0]
        finally:
            sender_db.close()
        add(checks, "sender-stores-only-hashed-secret",
            isinstance(verifier, str) and verifier.startswith("pbkdf2_sha256$"), verifier[:24])

        # Recover the delivered sharedSecret the way the recipient server would,
        # so the data-plane checks below act as a genuine remote peer rather than
        # reusing a value the test invented.
        secret = recover_shared_secret(bravo, provider_id)
        add(checks, "recipient-stores-secret-encrypted-and-recoverable", bool(secret), bool(secret))

        # ---- data plane: the peer pulls the bytes ---------------------------
        status, payload = ocm_dav(alpha.base, provider_id, secret, "hello.txt")
        add(checks, "peer-can-read-shared-file-with-basic-secret",
            status == 200 and payload == b"federated-hello", {"status": status, "bytes": payload[:40]})
        status, payload = ocm_dav(alpha.base, provider_id, secret, "hello.txt", basic=False)
        add(checks, "peer-can-read-with-bearer-secret",
            status == 200 and payload == b"federated-hello", status)
        status, payload = ocm_dav(alpha.base, provider_id, secret, "nested/deep.txt")
        add(checks, "peer-can-read-nested-path", status == 200 and payload == b"deep", status)
        status, payload = ocm_dav(alpha.base, provider_id, secret, method="PROPFIND", depth="1", expected=(207,))
        listing = payload.decode("utf-8", "replace")
        add(checks, "propfind-depth-1-lists-children",
            status == 207 and "hello.txt" in listing and "nested" in listing, listing[:200])
        status, _ = ocm_dav(alpha.base, provider_id, secret, method="PROPFIND", depth="infinity", expected=(403,))
        add(checks, "propfind-depth-infinity-refused", status == 403, status)

        # ---- data plane refusals -------------------------------------------
        status, _ = ocm_dav(alpha.base, provider_id, "wrong-secret", "hello.txt", expected=(401, 404))
        add(checks, "wrong-secret-cannot-read", status in (401, 404), status)
        status, _ = ocm_dav(alpha.base, provider_id, secret, "../outside.txt", expected=(400, 401, 403, 404))
        add(checks, "traversal-outside-share-refused", status in (400, 401, 403, 404), status)
        status, _ = ocm_dav(alpha.base, "no-such-share", secret, "hello.txt", expected=(401, 404))
        add(checks, "unknown-share-id-refused", status in (401, 404), status)
        status, _ = ocm_dav(alpha.base, provider_id, secret, "hello.txt", method="PUT", expected=(405,))
        add(checks, "write-methods-refused-read-only", status == 405, status)

        # ---- forged and unregistered senders -------------------------------
        forged, _, _ = bravo.session.request("POST", "/ocm/shares", value={
            "shareWith": f"{bravo.admin}@{bravo.domain}", "name": "forged.txt", "providerId": secrets.token_hex(8),
            "owner": "attacker@evil.test", "sender": "attacker@evil.test", "shareType": "user",
            "resourceType": "file",
            "protocol": {"name": "webdav", "webdav": {"sharedSecret": "s", "permissions": ["read"],
                                                      "uri": "https://evil.test/dav/"}},
        }, expected=(400, 403, 404))
        add(checks, "unregistered-sender-domain-refused", forged in (400, 403, 404), forged)
        spoofed, _, _ = bravo.session.request("POST", "/ocm/shares", value={
            "shareWith": f"{bravo.admin}@{bravo.domain}", "name": "spoof.txt", "providerId": secrets.token_hex(8),
            "owner": "victim@third-party.test", "sender": f"{alpha.admin}@{alpha.domain}", "shareType": "user",
            "resourceType": "file",
            "protocol": {"name": "webdav", "webdav": {"sharedSecret": "s", "permissions": ["read"],
                                                      "uri": f"http://{alpha.domain}/dav/"}},
        }, expected=(400, 403, 404))
        add(checks, "owner-sender-domain-mismatch-refused", spoofed in (400, 403, 404), spoofed)

        # ---- revocation stops the data plane -------------------------------
        status, _, _ = alpha.session.request("DELETE", f"/api/v2/federation/shares/{provider_id}", csrf=True)
        add(checks, "sender-can-revoke", status == 200, status)
        status, _ = ocm_dav(alpha.base, provider_id, secret, "hello.txt", expected=(401, 404))
        add(checks, "revoked-share-stops-serving-bytes", status in (401, 404), status)

        # ---- invites --------------------------------------------------------
        status, invite, _ = alpha.session.request(
            "POST", "/api/v2/federation/invites", csrf=True, value={"peer_domain": bravo.domain}, expected=(201,))
        token = invite.get("invite", {}).get("token", "")
        add(checks, "invite-created-for-allowlisted-peer", status == 201 and bool(token), bool(token))
        status, body, _ = alpha.session.request("POST", "/ocm/invite-accepted", value={
            "recipientProvider": bravo.domain, "token": token,
            "userID": f"{bravo.admin}@{bravo.domain}", "email": "", "name": bravo.admin,
        })
        add(checks, "invite-accepted-by-peer", status == 200 and body.get("userID") == alpha.admin, body)
        replay, _, _ = alpha.session.request("POST", "/ocm/invite-accepted", value={
            "recipientProvider": bravo.domain, "token": token,
            "userID": f"{bravo.admin}@{bravo.domain}", "email": "", "name": bravo.admin,
        }, expected=(409,))
        add(checks, "invite-token-single-use", replay == 409, replay)
        bad_token, _, _ = alpha.session.request("POST", "/ocm/invite-accepted", value={
            "recipientProvider": bravo.domain, "token": secrets.token_urlsafe(32),
            "userID": f"{bravo.admin}@{bravo.domain}", "email": "", "name": bravo.admin,
        }, expected=(400, 404))
        add(checks, "unknown-invite-token-refused", bad_token in (400, 404), bad_token)

        add(checks, "audit-log-excludes-shared-secret",
            "sharedSecret" not in alpha.audit_details(), "no secret material in audit detail")
        add(checks, "sender-audit-records-share",
            "federation.share.sent" in alpha.audit_actions(), alpha.audit_actions())
        add(checks, "recipient-audit-records-receipt",
            "federation.share.received" in bravo.audit_actions(), bravo.audit_actions())

        result["checks"] = checks
        passed = sum(1 for entry in checks if entry["passed"])
        result["summary"] = {"passed": passed, "total": len(checks)}
        result["status"] = "pass" if passed == len(checks) else "fail"
        write_result(pathlib.Path(args.output), result)
        print(json.dumps({"status": result["status"], **result["summary"]}, indent=2))
        return 0 if result["status"] == "pass" else 1
    finally:
        alpha.cleanup()
        bravo.cleanup()
        run(["docker", "network", "rm", network], check=False)


if __name__ == "__main__":
    raise SystemExit(main())
