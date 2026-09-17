#!/usr/bin/env python3
"""Isolated TLS LDAP E2E for the shNAS schema59 candidate.

The script creates a private Docker network, a temporary CA and OpenLDAP tree,
and a fresh candidate data root. It never joins or mounts production. Evidence
contains no passwords, cookies, CSRF values, raw stable IDs, or LDAP bind data.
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
import urllib.request
from typing import Any


def run(argv: list[str], *, check: bool = True, stdin: str | None = None) -> subprocess.CompletedProcess[str]:
    result = subprocess.run(argv, input=stdin, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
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


def remove_container(name: str) -> None:
    run(["docker", "rm", "-f", name], check=False)


def write_result(path: pathlib.Path, result: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    staged = path.with_name(path.name + ".tmp")
    staged.write_text(json.dumps(result, ensure_ascii=False, sort_keys=True, indent=2) + "\n", encoding="utf-8")
    os.chmod(staged, 0o644)
    os.replace(staged, path)


def add_check(checks: list[dict[str, Any]], name: str, passed: bool, detail: Any) -> None:
    checks.append({"name": name, "passed": bool(passed), "detail": detail})


class Session:
    def __init__(self, base: str):
        self.base = base.rstrip("/")
        self.cookies = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.cookies))
        self.csrf = ""

    def request(self, method: str, path: str, *, value: Any | None = None, csrf: bool = False,
                expected: tuple[int, ...] = (200,)) -> tuple[int, dict[str, Any]]:
        data = json.dumps(value, separators=(",", ":")).encode() if value is not None else None
        headers = {"Accept": "application/json"}
        if data is not None:
            headers["Content-Type"] = "application/json"
        if csrf:
            headers["X-CSRF-Token"] = self.csrf
        request = urllib.request.Request(self.base + path, data=data, headers=headers, method=method)
        try:
            response = self.opener.open(request, timeout=30)
            status, payload = response.status, response.read(2 * 1024 * 1024)
        except urllib.error.HTTPError as error:
            status, payload = error.code, error.read(2 * 1024 * 1024)
        document = json.loads(payload or b"{}")
        if status not in expected:
            code = document.get("error", {}).get("code", "unexpected-status")
            raise RuntimeError(f"http-failed:{method}:{path}:{status}:{code}")
        return status, document

    def local_login(self, username: str, password: str) -> None:
        _, document = self.request("POST", "/api/v2/login", value={"username": username, "password": password, "remember": False})
        self.csrf = document.get("csrf", "")
        if not self.csrf:
            raise RuntimeError("local-login-missing-csrf")

    def ldap_login(self, username: str, password: str, *, expected: tuple[int, ...] = (200,)) -> tuple[int, dict[str, Any]]:
        status, document = self.request("POST", "/api/v2/ldap/login", value={
            "username": username, "password": password, "remember": False,
            "totp_code": "", "recovery_code": "",
        }, expected=expected)
        if status == 200:
            self.csrf = document.get("csrf", "")
            if not self.csrf:
                raise RuntimeError("ldap-login-missing-csrf")
        return status, document


def wait_http(base: str, container: str, seconds: int) -> dict[str, Any]:
    deadline = time.monotonic() + seconds
    last = "not-ready"
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(base + "/api/health", timeout=2) as response:
                if response.status == 200:
                    return json.loads(response.read())
        except Exception as error:  # bounded retry; final error is reported
            last = str(error)
        time.sleep(0.25)
    logs = run(["docker", "logs", "--tail", "100", container], check=False)
    raise RuntimeError(f"health-timeout:{last}:{(logs.stderr or logs.stdout)[-1200:]}")


def wait_ldap(container: str, password: str, seconds: int) -> None:
    deadline = time.monotonic() + seconds
    last = "not-ready"
    while time.monotonic() < deadline:
        result = run([
            "docker", "exec", "-e", "LDAPTLS_CACERT=/certs/ca.crt", container,
            "ldapsearch", "-x", "-ZZ", "-H", "ldap://ldap:1389",
            "-D", "cn=admin,dc=example,dc=org", "-w", password,
            "-b", "dc=example,dc=org", "-s", "base", "dn",
        ], check=False)
        if result.returncode == 0:
            return
        last = (result.stderr.strip() or result.stdout.strip() or f"exit {result.returncode}")[-700:]
        time.sleep(0.5)
    logs = run(["docker", "logs", "--tail", "120", container], check=False)
    state = run(["docker", "inspect", container, "-f", "{{json .State}}"], check=False).stdout.strip()
    raise RuntimeError(f"ldap-health-timeout:{last}:state={state}:{(logs.stderr or logs.stdout)[-1600:]}")


def database_state(path: pathlib.Path) -> dict[str, Any]:
    connection = sqlite3.connect(f"file:{path}?mode=ro", uri=True, timeout=5)
    try:
        connection.execute("PRAGMA query_only=ON")
        roles = [row[0] for row in connection.execute(
            "SELECT u.role FROM ldap_identities i JOIN users u ON u.id=i.user_id ORDER BY u.username"
        )]
        return {
            "schema": int(connection.execute("SELECT max(version) FROM schema_migrations").fetchone()[0]),
            "users": int(connection.execute("SELECT count(*) FROM users").fetchone()[0]),
            "identities": int(connection.execute("SELECT count(*) FROM ldap_identities").fetchone()[0]),
            "identity_roles": roles,
            "quick_check": connection.execute("PRAGMA quick_check").fetchone()[0],
            "foreign_key_issues": len(connection.execute("PRAGMA foreign_key_check").fetchall()),
        }
    finally:
        connection.close()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--server-image", required=True)
    parser.add_argument("--ldap-image", default="bitnamilegacy/openldap:2.6.10-debian-12-r4")
    parser.add_argument("--output", required=True)
    parser.add_argument("--port", type=int, default=18109)
    parser.add_argument("--health-seconds", type=int, default=45)
    parser.add_argument("--expected-schema", type=int, default=59,
                        help="schema the candidate image should converge on; later "
                             "consolidated images legitimately report a higher value")
    args = parser.parse_args()
    if os.geteuid() != 0:
        raise SystemExit("schema59-ldap-e2e-requires-root")

    output = pathlib.Path(args.output).resolve()
    nonce = f"{os.getpid()}-{secrets.token_hex(4)}"
    network = f"shnas-schema59-ldap-{nonce}"
    ldap_name = f"shnas-schema59-openldap-{nonce}"
    server_name = f"shnas-schema59-server-{nonce}"
    temp = pathlib.Path(tempfile.mkdtemp(prefix="shnas-schema59-ldap-", dir="/tmp"))
    data, certs, ldifs = temp / "data", temp / "certs", temp / "ldifs"
    data.mkdir(mode=0o700);certs.mkdir(mode=0o755);ldifs.mkdir(mode=0o755)
    ldap_admin_password = "Ldap9!" + secrets.token_urlsafe(24)
    alice_password = "Alice9!" + secrets.token_urlsafe(24)
    bob_password = "Bob8!" + secrets.token_urlsafe(24)
    charlie_password = "Charlie7!" + secrets.token_urlsafe(24)
    local_admin_password = "Admin6!" + secrets.token_urlsafe(24)
    reviewer_password = "Review5!" + secrets.token_urlsafe(24)
    local_link_password = "Local4!" + secrets.token_urlsafe(24)
    result: dict[str, Any] = {
        "v": 1, "kind": "shnas-schema59-ldap-e2e",
        "server_image": args.server_image, "server_image_id": image_id(args.server_image),
        "ldap_image": args.ldap_image, "ldap_image_id": image_id(args.ldap_image),
        "checks": [],
    }
    checks: list[dict[str, Any]] = result["checks"]
    try:
        uid, gid = uid_gid(args.server_image);os.chown(data, uid, gid)
        run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
             "-subj", "/CN=shNAS schema59 test CA", "-keyout", str(certs / "ca.key"), "-out", str(certs / "ca.crt")])
        run(["openssl", "req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=ldap",
             "-keyout", str(certs / "server.key"), "-out", str(certs / "server.csr")])
        (certs / "server.ext").write_text("subjectAltName=DNS:ldap\nextendedKeyUsage=serverAuth\n", encoding="utf-8")
        run(["openssl", "x509", "-req", "-days", "2", "-in", str(certs / "server.csr"),
             "-CA", str(certs / "ca.crt"), "-CAkey", str(certs / "ca.key"), "-CAcreateserial",
             "-extfile", str(certs / "server.ext"), "-out", str(certs / "server.crt")])
        for item in certs.iterdir():
            os.chmod(item, 0o644)
        run(["docker", "network", "create", network])
        run([
            "docker", "run", "-d", "--name", ldap_name, "--network", network, "--network-alias", "ldap",
            "-e", "LDAP_ROOT=dc=example,dc=org", "-e", "LDAP_ADMIN_USERNAME=admin",
            "-e", f"LDAP_ADMIN_PASSWORD={ldap_admin_password}", "-e", "LDAP_ALLOW_ANON_BINDING=no",
            "-e", "LDAP_USERS=alice,bob,charlie", "-e", f"LDAP_PASSWORDS={alice_password},{bob_password},{charlie_password}",
            "-e", "LDAP_USER_OU=people", "-e", "LDAP_GROUP=shnas-users",
            "-e", "LDAP_ENABLE_TLS=yes", "-e", "LDAP_TLS_CERT_FILE=/certs/server.crt",
            "-e", "LDAP_TLS_KEY_FILE=/certs/server.key", "-e", "LDAP_TLS_CA_FILE=/certs/ca.crt",
            "-v", f"{certs}:/certs:ro", args.ldap_image,
        ])
        wait_ldap(ldap_name, ldap_admin_password, args.health_seconds)
        add_check(checks, "starttls-directory-ready", True, {"starttls": True, "certificate_verified": True})

        server_secret = secrets.token_urlsafe(48)
        run([
            "docker", "run", "-d", "--name", server_name, "--network", network,
            "--read-only", "--cap-drop", "ALL", "--security-opt", "no-new-privileges:true",
            "--tmpfs", "/tmp:rw,noexec,nosuid,size=64m", "-p", f"127.0.0.1:{args.port}:8080",
            "-e", "NAS_ROOT=/data", "-e", "NAS_DB=/data/.shnas.db", "-e", f"NAS_SECRET={server_secret}",
            "-e", "NAS_USER=e2e_admin", "-e", f"NAS_PASSWORD={local_admin_password}",
            "-e", "SSL_CERT_FILE=/run/ldap-ca/ca.crt", "-e", "NAS_LDAP_DIRECTORY_ID=e2e-corp",
            "-e", "NAS_LDAP_URL=ldap://ldap:1389", "-e", "NAS_LDAP_STARTTLS=true",
            "-e", "NAS_LDAP_BASE_DN=ou=people,dc=example,dc=org",
            "-e", "NAS_LDAP_USER_FILTER=(&(objectClass=inetOrgPerson)(uid={username}))",
            "-e", "NAS_LDAP_ID_ATTRIBUTE=entryUUID", "-e", "NAS_LDAP_USERNAME_ATTRIBUTE=uid",
            "-e", "NAS_LDAP_DISPLAY_NAME_ATTRIBUTE=displayName", "-e", "NAS_LDAP_EMAIL_ATTRIBUTE=mail",
            "-e", "NAS_LDAP_GROUP_ATTRIBUTE=memberOf", "-e", "NAS_LDAP_AUTO_PROVISION=true",
            "-e", "NAS_LDAP_LABEL=E2E directory", "-e", "NAS_LDAP_BIND_DN=cn=admin,dc=example,dc=org",
            "-e", f"NAS_LDAP_BIND_PASSWORD={ldap_admin_password}",
            "-v", f"{data}:/data", "-v", f"{certs / 'ca.crt'}:/run/ldap-ca/ca.crt:ro", args.server_image,
        ])
        base = f"http://127.0.0.1:{args.port}";health = wait_http(base, server_name, args.health_seconds)
        add_check(checks, "candidate-health", health.get("status") == "ok", {"status": health.get("status")})

        public = Session(base);_, config = public.request("GET", "/api/v2/ldap/config")
        public_keys = {"v", "enabled", "label", "login_url", "request_id"}
        minimal_config = set(config) == public_keys and config.get("v") == 1 and config.get("enabled") is True and config.get("label") == "E2E directory" and config.get("login_url") == "/api/v2/ldap/login" and isinstance(config.get("request_id"), str)
        add_check(checks, "public-config-minimal", minimal_config, {"keys": sorted(config)})
        wrong_status, wrong = public.ldap_login("alice", "not-the-password", expected=(401,))
        inject_status, injected = public.ldap_login("alice*)(|(uid=*))", alice_password, expected=(401,))
        add_check(checks, "wrong-password-rejected", wrong_status == 401 and wrong.get("error", {}).get("code") == "invalid-credentials", {"status": wrong_status, "code": wrong.get("error", {}).get("code")})
        add_check(checks, "filter-injection-rejected", inject_status == 401 and injected.get("error", {}).get("code") == "invalid-credentials", {"status": inject_status, "code": injected.get("error", {}).get("code")})

        alice = Session(base);alice.ldap_login("alice", alice_password);_, alice_me = alice.request("GET", "/api/v2/me")
        alice_user = alice_me["user"]
        add_check(checks, "auto-provision-user-only", alice_user.get("role") == "user" and alice_user.get("guest") is False, {"role": alice_user.get("role"), "guest": alice_user.get("guest")})
        _, alice_status = alice.request("GET", "/api/v2/ldap/status")
        add_check(checks, "stable-identity-linked", alice_status.get("linked") is True and alice_status.get("directory_username") == "alice" and len(alice_status.get("subject_hint", "")) == 12, {"linked": alice_status.get("linked"), "directory_username": alice_status.get("directory_username"), "subject_hint_length": len(alice_status.get("subject_hint", ""))})

        rename = """dn: cn=alice,ou=people,dc=example,dc=org
changetype: modrdn
newrdn: cn=alice-renamed
deleteoldrdn: 1

dn: cn=alice-renamed,ou=people,dc=example,dc=org
changetype: modify
replace: uid
uid: alice.renamed
"""
        run(["docker", "exec", "-i", "-e", "LDAPTLS_CACERT=/certs/ca.crt", ldap_name,
             "ldapmodify", "-x", "-ZZ", "-H", "ldap://ldap:1389", "-D", "cn=admin,dc=example,dc=org", "-w", ldap_admin_password], stdin=rename)
        renamed = Session(base);renamed.ldap_login("alice.renamed", alice_password);_, renamed_me = renamed.request("GET", "/api/v2/me")
        add_check(checks, "rename-preserves-local-account", renamed_me["user"].get("id") == alice_user.get("id"), {"same_user_id": renamed_me["user"].get("id") == alice_user.get("id")})

        admin = Session(base);admin.local_login("e2e_admin", local_admin_password)
        _, reviewer = admin.request("POST", "/api/v2/admin/users", csrf=True, expected=(201,), value={"v": 1, "username": "reviewer", "password": reviewer_password, "role": "user", "quota_bytes": 1073741824})
        reviewer_id = reviewer.get("user", {}).get("id") or reviewer.get("id")
        if not reviewer_id:
            _, users = admin.request("GET", "/api/v2/admin/users");reviewer_id = next(user["id"] for user in users["users"] if user["username"] == "reviewer")
        admin.request("POST", "/api/v2/admin/ldap/links", csrf=True, expected=(201,), value={"v": 1, "user_id": reviewer_id, "directory_username": "bob"})
        bob = Session(base);bob.ldap_login("bob", bob_password);_, bob_me = bob.request("GET", "/api/v2/me")
        add_check(checks, "admin-mapping-resolves-local-user", bob_me["user"].get("id") == reviewer_id and bob_me["user"].get("role") == "user", {"same_user_id": bob_me["user"].get("id") == reviewer_id, "role": bob_me["user"].get("role")})
        admin.request("DELETE", f"/api/v2/admin/ldap/links/{reviewer_id}", csrf=True)
        revoked_status, revoked = bob.request("GET", "/api/v2/me", expected=(401,))
        add_check(checks, "unlink-revokes-sessions", revoked_status == 401 and revoked.get("error", {}).get("code") == "authentication-required", {"status": revoked_status, "code": revoked.get("error", {}).get("code")})

        admin.request("POST", "/api/v2/admin/users", csrf=True, expected=(201,), value={"v": 1, "username": "local-link", "password": local_link_password, "role": "user", "quota_bytes": 1073741824})
        local_link = Session(base);local_link.local_login("local-link", local_link_password);_, before = local_link.request("GET", "/api/v2/me")
        local_link.request("POST", "/api/v2/ldap/link", csrf=True, expected=(201,), value={"v": 1, "username": "charlie", "password": charlie_password})
        charlie = Session(base);charlie.ldap_login("charlie", charlie_password);_, after = charlie.request("GET", "/api/v2/me")
        add_check(checks, "self-link-requires-directory-bind", before["user"].get("id") == after["user"].get("id"), {"same_user_id": before["user"].get("id") == after["user"].get("id")})

        state = database_state(data / ".shnas.db")
        secrets_absent = all(secret.encode() not in (data / ".shnas.db").read_bytes() for secret in (ldap_admin_password, alice_password, bob_password, charlie_password))
        add_check(checks, "schema59-database-integrity", state["schema"] == args.expected_schema and state["identities"] == 2 and state["quick_check"] == "ok" and state["foreign_key_issues"] == 0, {**state, "expected_schema": args.expected_schema})
        add_check(checks, "directory-passwords-not-persisted", secrets_absent, {"plaintext_absent": secrets_absent})
    except Exception as error:
        result["error"] = str(error)
    finally:
        remove_container(server_name);remove_container(ldap_name);run(["docker", "network", "rm", network], check=False)
        shutil.rmtree(temp, ignore_errors=True)
    result["passed"] = "error" not in result and bool(checks) and all(check["passed"] for check in checks)
    write_result(output, result)
    if not result["passed"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
