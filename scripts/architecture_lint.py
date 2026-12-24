#!/usr/bin/env python3
"""Static architecture guardrails for shNAS performance invariants.

This is intentionally narrow: it blocks known regressions that would put tree
scans, per-request HTTP client construction, upload marker journals, or mixed
Rust deployment images back into hot request paths. It does not attempt to be a
Rust parser.
"""
from __future__ import annotations
import argparse
import json
from pathlib import Path
import re
import sys
from rust_source import dense, direct_open_count, without_test_items


def read(path: Path) -> str:
    return path.read_text(encoding="utf-8")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", default=str(Path(__file__).resolve().parent.parent))
    # schema60 desktop pairing adds eleven reviewed, bounded SQLite operations
    # outside the ordinary file-data hot path. Keep this explicit so later
    # growth still fails review instead of silently normalizing direct opens.
    # schema61 adds the owner-scoped PIM collection/object/change reads and the
    # DAV credential lookup, so the reviewed ceiling moves with them.
    # Ratchet gate: raising this is a deliberate review decision, not a default.
    # 423 -> 431 for schema62 OCM federation, whose eight direct opens are all
    # write paths (peer upsert/remove, outgoing share insert/revoke, inbound
    # share insert, accept/decline, invite create/accept). Every federation read
    # path uses db::open_readonly.
    # 434 -> 435 for the admin group quota endpoint.
    # 435 -> 436 for the extend-only snapshot lock write.
    # 436 -> 437 for the activity entry of a requested system update.
    # 437 -> 429 after code nobody used was removed.
    # 431 -> 434 for admin session control: the forced sign-out of one user,
    # the admin two-factor policy toggle, and the first-run policy default are
    # write paths; the policy read uses db::open_readonly.
    parser.add_argument("--max-direct-db-open", type=int, default=429)
    parser.add_argument("--output")
    args = parser.parse_args()
    root = Path(args.root).resolve()
    src = root / "rust" / "src"
    checks = []

    def check(name: str, passed: bool, detail: object) -> None:
        checks.append({"name": name, "passed": bool(passed), "detail": detail})

    offenders = []
    # Server-side internal service clients must be pooled. backup.rs intentionally
    # builds credential-scoped remote-target clients, and sync_client.rs builds one
    # client per long-lived CLI session, so neither is a per-request server hot path.
    for name in ("server.rs", "webdav.rs", "documents.rs", "pdf_tools.rs", "editors.rs", "workers.rs", "media.rs"):
        text = dense(read(src / name))
        if re.search(r"reqwest::Client(?:::builder|::new)|Client::builder\(\)", text):
            offenders.append(name)
    check("shared-internal-http-client-only", not offenders, offenders)

    hot_tree_offenders = []
    for name in ("server.rs", "control.rs"):
        # Fixtures must seed a catalog to test read behavior; inspect production
        # items using the same tested lexer as the direct-open ratchet.
        text = without_test_items(read(src / name))
        if "WalkDir" in text or "walkdir::WalkDir" in text:
            hot_tree_offenders.append(name)
        if "reconcile_namespace(" in text:
            hot_tree_offenders.append(f"{name}:reconcile_namespace")
    check("no-request-time-full-tree-scan", not hot_tree_offenders, hot_tree_offenders)

    uploads = read(src / "uploads.rs")
    marker_write = "fn marker_write" in uploads or re.search(r"\bwrite\([^;{}]*\)\.ok\(", dense(uploads)) is not None
    check("parallel-upload-db-journal", not marker_write and "upload_parts" in uploads, {"marker_write": marker_write, "upload_parts": "upload_parts" in uploads})

    db_text = read(src / "db.rs")
    schema = re.search(r"^pub const SCHEMA_VERSION:\s*i64\s*=\s*(\d+)", db_text, re.MULTILINE)
    schema_version = int(schema.group(1)) if schema else -1
    check("schema54-core", schema_version >= 54 and all(token in db_text for token in ("upload_parts", "core_jobs", "catalog_terms")), schema_version)

    auth_text_full = read(src / "auth.rs")
    capability_payload = re.search(r'Ok\(json!\(\{"v":1,"capabilities":\{(.*?)\}\}\)\)', dense(auth_text_full), re.DOTALL)
    server_capabilities = sorted(set(re.findall(r'"([a-z_]+)":', capability_payload.group(1)))) if capability_payload else []
    app_text = read(root / "web" / "app-ui-r217.js")
    capability_dto = re.search(r"function capabilityDto\(value\).*?features=\[(.*?)\];return", app_text, re.DOTALL)
    web_capabilities = sorted(set(re.findall(r"['\"]([a-z_]+)['\"]", capability_dto.group(1)))) if capability_dto else []
    check("capability-dto-matches-server", bool(server_capabilities) and server_capabilities == web_capabilities, {"server": server_capabilities, "web": web_capabilities})
    sync_tokens = read(src / "sync_tokens.rs") if (src / "sync_tokens.rs").exists() else ""
    sync_manifest = read(root / "clients" / "sync-cli" / "Cargo.toml") if (root / "clients" / "sync-cli" / "Cargo.toml").exists() else ""
    check("desktop-sync-enrollment-boundary", schema_version >= 57 and "shnas/sync-token/v1" in sync_tokens and "scope='home'" in sync_tokens and "../../../rust/src/sync_client.rs" in read(root / "clients" / "sync-cli" / "src" / "main.rs") and "shnas-sync" in sync_manifest and "/assets/shnas-sync.py" not in app_text, schema_version)

    enrollment = read(src / "sync_enrollment.rs") if (src / "sync_enrollment.rs").exists() else ""
    pairing = read(root / "clients" / "sync-cli" / "src" / "pairing.rs") if (root / "clients" / "sync-cli" / "src" / "pairing.rs").exists() else ""
    pairing_boundary = {
        "hashed_user_code": "shnas/sync-enrollment/code/v1" in enrollment and "user_code_hash" in enrollment,
        "client_secret_bound": "secret_challenge" in enrollment and "ct_eq" in enrollment,
        "encrypted_delivery": "aes_gcm_encrypt" in enrollment and "aes_gcm_decrypt" in enrollment,
        "ack_after_vault": "set_password" in pairing and "sync/enroll/ack" in pairing,
        "os_credential_vault": 'keyring = "=4.1.6"' in sync_manifest,
        "self_revoke": "/api/v2/sync/token/self" in read(src / "server.rs") and "self_revoke" in sync_tokens,
    }
    check("desktop-sync-secure-pairing-boundary", schema_version >= 60 and all(pairing_boundary.values()), pairing_boundary)

    desktop_manifest_path = root / "clients" / "sync-desktop" / "Cargo.toml"
    desktop_main_path = root / "clients" / "sync-desktop" / "src" / "main.rs"
    desktop_lib_path = root / "clients" / "sync-desktop" / "src" / "lib.rs"
    desktop_packager_path = root / "clients" / "sync-desktop" / "packager.json"
    desktop_workflow_path = root / ".github" / "workflows" / "sync-client.yml"
    desktop_manifest = read(desktop_manifest_path) if desktop_manifest_path.exists() else ""
    desktop_main = read(desktop_main_path) if desktop_main_path.exists() else ""
    desktop_lib = read(desktop_lib_path) if desktop_lib_path.exists() else ""
    desktop_packager = read(desktop_packager_path) if desktop_packager_path.exists() else ""
    desktop_workflow = read(desktop_workflow_path) if desktop_workflow_path.exists() else ""
    config_match = re.search(r"pub struct DesktopConfig\s*\{(.*?)\n\}", desktop_lib, re.DOTALL)
    config_fields = config_match.group(1).lower() if config_match else ""
    desktop_boundary = {
        "native_gui_and_tray": 'version = "=0.31.1"' in desktop_manifest and 'tray-icon = "=0.19.3"' in desktop_manifest,
        "paired_cli_only": "find_sync_cli" in desktop_lib and "pair_args" in desktop_lib and "unpair_args" in desktop_lib,
        "secret_free_config": bool(config_fields) and "token" not in config_fields and "password" not in config_fields and "secret" not in config_fields,
        "single_instance_and_private_state": "acquire_instance_lock" in desktop_lib and "set_private_file" in desktop_lib and "O_NOFOLLOW" in desktop_lib and "symlink_metadata" in desktop_lib,
        "worker_cancellation": "child.kill()" in desktop_main and "cancelled" in desktop_main and "shutdown" in desktop_main,
        "native_package_pair": '"shnas-sync-desktop"' in desktop_packager and '"shnas-sync"' in desktop_packager,
        "three_os_release_matrix": all(name in desktop_workflow for name in ("ubuntu-latest", "windows-latest", "macos-15-intel")),
    }
    check("desktop-sync-native-manager-boundary", all(desktop_boundary.values()), desktop_boundary)

    ldap = dense(read(src / "ldap.rs")) if (src / "ldap.rs").exists() else ""
    config_text = dense(read(src / "config.rs"))
    ldap_boundary = {
        "encrypted_transport": 'matches!((parsed.scheme(),value.starttls),("ldaps",false)|("ldap",true))' in config_text,
        "escaped_filter": "ldap_escape(username)" in ldap,
        "stable_subject": "binary_values(&entry,&config.id_attribute)" in ldap,
        "auto_user_only": "VALUES(?,?,'user'" in ldap,
        "exact_search": "SEARCH_SIZE_LIMIT:i32=2" in ldap and "entries.len()!=1" in ldap,
    }
    check("ldap-identity-security-boundary", schema_version >= 59 and all(ldap_boundary.values()), ldap_boundary)

    direct_db_open = 0
    by_file = {}
    for path in sorted(src.glob("*.rs")):
        count = direct_open_count(read(path), test_only=path.name == "hardening_tests.rs")
        if count:
            by_file[path.name] = count
            direct_db_open += count
    check("direct-db-open-review-ceiling", direct_db_open <= args.max_direct_db_open, {"count": direct_db_open, "ceiling": args.max_direct_db_open, "top": sorted(by_file.items(), key=lambda item: item[1], reverse=True)[:10]})

    compose = read(root / "compose.yaml")
    images = sorted(set(re.findall(r"image:\s*(shnas-rust:[^\s]+)", compose)))
    check("single-rust-runtime-image", len(images) == 1, images)
    check("catalog-worker-deployed", "shnas-catalog-worker" in compose and 'command: ["shnas", "catalog-worker"]' in compose, "shnas-catalog-worker" in compose)
    check("webdav-loopback-ingress-only", '127.0.0.1:${NAS_WEBDAV_PORT:-56535}:8081' in compose, '127.0.0.1:${NAS_WEBDAV_PORT:-56535}:8081' in compose)

    helper = read(src / "docker_helper.rs")
    writer_match = re.search(r"const WRITERS:\s*\[&str;\s*\d+\]\s*=\s*\[(.*?)\];", helper, re.DOTALL)
    maintenance_writers = sorted(re.findall(r'"([A-Za-z0-9_-]+)"', writer_match.group(1))) if writer_match else []
    compose_writers = []
    for service_match in re.finditer(r"(?ms)^  ([A-Za-z0-9_-]+):\n(.*?)(?=^  [A-Za-z0-9_-]+:\n|\Z)", compose):
        if re.search(r'(?m)^\s{6}com\.shnas\.writer:\s*["\']?true["\']?\s*$', service_match.group(2)):
            compose_writers.append(service_match.group(1))
    compose_writers.sort()
    check("maintenance-writer-set-matches-compose", bool(maintenance_writers) and maintenance_writers == compose_writers, {"maintenance": maintenance_writers, "compose": compose_writers})
    # Whoever has the Docker socket has the machine, so one small service holds it and nothing else.
    users = sorted(path.name for path in src.glob("*.rs") if "docker_api::" in without_test_items(read(path)) or re.search(r"""Command::new\("docker"\)|docker\.sock""", dense(read(path))))
    services = {m.group(1): m.group(2) for m in re.finditer(r"(?ms)^  ([A-Za-z0-9_-]+):\n(.*?)(?=^  [A-Za-z0-9_-]+:\n|^\S|\Z)", compose)}
    holders = [name for name, text in services.items() if "docker.sock" in text]
    block = services.get("docker-helper", "")
    sealed = "network_mode: none" in block and "NAS_DATA_ROOT" not in block and "NAS_BACKUP" not in block and "NAS_SECRET" not in block and 'cap_drop: ["ALL"]' in block
    check("docker-socket-only-in-sealed-helper", users == ["docker_api.rs", "docker_helper.rs"] and holders == ["docker-helper"] and sealed, {"code": users, "services": holders, "sealed": sealed})

    server = read(src / "server.rs")
    webdav = read(src / "webdav.rs")
    check("ordinary-file-offload-opt-in", 'std::env::var("NAS_HTTP_OFFLOAD_FILES").ok().is_some_and(' in dense(server), "NAS_HTTP_OFFLOAD_FILES" in server)
    check("artifact-offload-default", 'NAS_HTTP_OFFLOAD_ARTIFACTS' in server, "NAS_HTTP_OFFLOAD_ARTIFACTS" in server)
    check("webdav-get-offload-default", 'NAS_HTTP_OFFLOAD_WEBDAV' in webdav and "accel_resolved_response" in webdav, "NAS_HTTP_OFFLOAD_WEBDAV" in webdav)
    check("webdav-keepalive-not-forced-closed", 'HeaderValue::from_static("close")' not in dense(webdav), 'HeaderValue::from_static("close")' in dense(webdav))
    legacy_auth_cache = "DashMap<[u8;32],(i64,String)>" in dense(webdav)
    snapshot_auth_cache = "DashMap<[u8;32],AuthCacheEntry>" in dense(webdav)
    check("webdav-auth-cache-sharded", legacy_auth_cache or snapshot_auth_cache, {"legacy_uid_cache": legacy_auth_cache, "snapshot_cache": snapshot_auth_cache})
    def dav_production_function(text: str, name: str) -> tuple[str, str]:
        # The lexer preserves offsets while masking comments, literals and test
        # items. Balance the production function rather than matching through
        # the next helper or accepting security-shaped text in a test fixture.
        code = without_test_items(text)
        match = re.search(r"\bfn\s+" + re.escape(name) + r"\s*\(", code)
        if not match:
            return "", ""
        start = code.find("{", match.end())
        if start < 0:
            return "", ""
        end, depth = start + 1, 1
        while end < len(code) and depth:
            depth += (code[end] == "{") - (code[end] == "}")
            end += 1
        return (text[match.start():end], re.sub(r"\s+", "", code[match.start():end])) if depth == 0 else ("", "")

    auth_text, auth_code = dav_production_function(webdav, "authenticate")
    check("webdav-auth-single-readonly-db-checkout", bool(auth_text) and auth_text.count("db::open") == 1 and "db::open_readonly" in auth_text and "load_dav_user(&conn" in auth_text, {"db_open_count": auth_text.count("db::open"), "read_only": "db::open_readonly" in auth_text, "shared_connection": "load_dav_user(&conn" in auth_text})
    dav_user_text, dav_user_code = dav_production_function(webdav, "load_dav_user")
    projection_match = re.search(r'query_row\("SELECT (.*?) FROM users WHERE username=\? COLLATE NOCASE"', dav_user_text, re.DOTALL)
    projection = re.sub(r"\s+", "", projection_match.group(1)).lower() if projection_match else ""
    expected_projection = "id,username,role,state,must_change_password,guest,coalesce((selectenabledfromfeature_flagswherename='webdav'),0),session_epoch"
    neutral_profile = all(token in dav_user_code for token in ("quota_bytes:0", "created:0", "password_changed:0", "privacy_mode:false", "display_name:String::new()", "email:String::new()", "timezone:String::new()", "locale:String::new()"))
    current_epoch = "session_epoch:r.get(7)?" in dav_user_code
    check("webdav-auth-minimal-profile-projection", bool(dav_user_text) and projection == expected_projection and neutral_profile and current_epoch, {"projection": projection, "neutral_unused_profile": neutral_profile, "current_session_epoch": current_epoch})
    credential_text, credential_code = dav_production_function(webdav, "dav_credentials")
    credential_call_pos = auth_code.find("dav_credentials(&state.config,&conn,&dav.user)")
    cache_hit_pos = auth_code.find("AUTH_CACHE.get", max(0, credential_call_pos))
    verified_pos = auth_code.find("security::verify_password")
    cache_return_pos = auth_code.find("returnOk(dav.user)", max(0, cache_hit_pos))
    current_credentials = all(query in credential_text for query in (
        "SELECT password_verifier FROM users WHERE id=?",
        "SELECT verifier FROM dav_passwords WHERE owner_id=? AND revoked=0 ORDER BY id"))
    stamp_bound = all(token in credential_code for token in (
        "serde_json::to_vec(&(user.session_epoch,&primary,&credentials))?",
        "security::hmac_sha256(&config.secret,&payload)"))
    cache_guard = all(token in auth_code[cache_hit_pos:cache_return_pos] for token in (
        "entry.expires>timestamp", "entry.uid==dav.user.id", "entry.credential_stamp==credential_stamp",
        "entry.user.session_epoch==dav.user.session_epoch")) if 0 <= cache_hit_pos < cache_return_pos else False
    # The optional snapshot fast path may return before a DB checkout only
    # while the same recorded DB/WAL fingerprint still matches.
    _, stable_code = dav_production_function(webdav, "stable_auth_fingerprint")
    fast_return_pos = auth_code.find("returnOk(entry.user.clone())")
    snapshot_bound = fast_return_pos < 0 or (all(token in auth_code[:fast_return_pos] for token in (
        "auth_db_fingerprint(&state.config.db)", "entry.expires>timestamp",
        "entry.db_fingerprint.as_ref()==Some(fingerprint)")) and "ifa==b=>Some(b)" in stable_code)
    check("webdav-auth-cache-hit-skips-password-verification", 0 <= credential_call_pos < cache_hit_pos < cache_return_pos < verified_pos and current_credentials and stamp_bound and cache_guard and snapshot_bound and "password_verifier" not in projection, {"current_credential_queries": current_credentials, "epoch_and_credential_hmac": stamp_bound, "cache_epoch_and_stamp_guard": cache_guard, "snapshot_db_binding": snapshot_bound, "expensive_verification_after_cache_hit": cache_return_pos >= 0 and verified_pos > cache_return_pos})
    _, scope_code = dav_production_function(webdav, "dav_scope_root")
    _, resource_code = dav_production_function(webdav, "resource")
    common_auth = read(src / "auth.rs")
    _, common_scope_code = dav_production_function(common_auth, "scope_root")
    _, checked_scope_code = dav_production_function(common_auth, "scope_root_checked")
    authorized_text, authorized_code = dav_production_function(common_auth, "scope_root_authorized")
    # The one rule for team folder rights, shared with the network drive.
    team_text, team_code = dav_production_function(common_auth, "team_access")
    scope_chain = all(("dav_scope_root(config,user,&scope)" in resource_code,
                       scope_code[scope_code.find("{"):] == "{auth::scope_root(config,user,scope)}",
                       "scope_root_checked(&conn,config,user,scope,false)" in common_scope_code,
                       "scope_root_authorized(conn,config,user,scope,write)?" in checked_scope_code,
                       "namespace_move::resolve_root(conn,config," in checked_scope_code))
    single_readonly = common_scope_code.count("db::open") == 1 and "db::open_readonly(&config.db)?" in common_scope_code and not any("db::open" in code for code in (scope_code, resource_code, checked_scope_code, authorized_code, team_code))
    live_acl = all(token in re.sub(r"\s+", "", authorized_text) for token in (
        "WHEREid=?ANDstate='active'ANDmust_change_password=0ANDsession_epoch=?",
        "params![user.id,user.session_epoch]"))
    live_acl = live_acl and "letaccess=team_access(conn,folder,&user.id)?;" in authorized_code
    live_acl = live_acl and all(token in re.sub(r"\s+", "", team_text) for token in ("FROMfolder_grants", "FROMgroup_members", "params![user_id,folder]"))
    live_acl = live_acl and "current.context(" in authorized_code and "ifguest!=user.guest" in authorized_code
    live_acl = live_acl and 'if!matches!(access.as_deref(),Some("read"|"write"|"manage"))||(write&&!matches!(access.as_deref(),Some("write"|"manage"))){bail!("forbidden")}' in re.sub(r"\s+", "", authorized_text)
    check("webdav-scope-resolution-avoids-redundant-rw-db", scope_chain and single_readonly and live_acl, {"current_authorizer_chain": scope_chain, "single_readonly_checkout": single_readonly, "current_principal_epoch_and_grants": live_acl})
    # Also when the client hangs up: a flight that stays would hand out its old answer forever.
    flight_ends = bool(re.search(r"impl Drop for Flight \{\s*fn drop\(&mut self\) \{\s*PROPFIND_FLIGHTS\.remove_if\(&self\.0,", webdav)) and "leader.then(|| Flight(key" in webdav
    check("webdav-propfind-overlap-singleflight", "PROPFIND_FLIGHTS" in webdav and "OnceCell<Bytes>" in webdav and "propfind_singleflight" in webdav and flight_ends, {"flight_map": "PROPFIND_FLIGHTS" in webdav, "shared_bytes": "OnceCell<Bytes>" in webdav, "remove_after_flight": flight_ends})
    gateway = read(root / "deploy" / "nginx" / "shnas-gateway.conf")
    dav_location = re.search(r"(?ms)^\s*location \^~ /dav/ \{(.*?)^\s*\}", gateway)
    dav_gateway = dav_location.group(1) if dav_location else ""
    dav_upstream = re.search(r"(?ms)^\s*upstream shnas_webdav_keepalive \{(.*?)^\s*\}", gateway)
    dav_upstream_text = dav_upstream.group(1) if dav_upstream else ""
    direct_loopback = "proxy_pass http://127.0.0.1:56535;" in dav_gateway
    keepalive_loopback = "proxy_pass http://shnas_webdav_keepalive;" in dav_gateway and "server 127.0.0.1:56535;" in dav_upstream_text and re.search(r"(?m)^\s*keepalive\s+[1-9][0-9]*;", dav_upstream_text) is not None
    check("webdav-gateway-direct-to-dedicated-service", bool(dav_gateway) and (direct_loopback or keepalive_loopback) and "X-Forwarded-Proto https" in dav_gateway and 'proxy_set_header Connection "";' in dav_gateway, {"direct_loopback": direct_loopback, "keepalive_loopback": keepalive_loopback, "https_forwarded": "X-Forwarded-Proto https" in dav_gateway, "connection_reuse": 'proxy_set_header Connection "";' in dav_gateway})

    dockerfile = read(root / "Dockerfile")
    check("optimized-production-profile", "ARG SHNAS_CARGO_PROFILE=release-optimized" in dockerfile, "release-optimized" in dockerfile)

    # The service worker precaches by exact URL including the ?v= token, so an
    # asset referenced from index.html with a different token can never be served
    # from the shell cache. r146i shipped with app.js referenced as
    # ?v=20260828-pim-schema61 while sw.js precached it as the current asset
    # version, which silently disabled offline/repeat-visit caching for the
    # largest script. Keep every shared reference on one token.
    index_html = read(root / "web" / "index.html")
    sw_js = read(root / "web" / "sw.js")
    sw_tokens = dict(re.findall(r"^const (ASSET_VERSION|POLISH_VERSION)='([^']+)';", sw_js, re.M))
    index_refs = dict()
    for asset, token in re.findall(r"/assets/([A-Za-z0-9._-]+)\?v=([A-Za-z0-9.-]+)", index_html):
        index_refs.setdefault(asset, token)
    shell_refs = dict()
    for asset, token in re.findall(r"/assets/([A-Za-z0-9._-]+)\?v=\$\{([A-Z_]+)\}", sw_js):
        shell_refs[asset] = sw_tokens.get(token, "")
    for asset, token in re.findall(r"'/assets/([A-Za-z0-9._-]+)\?v=([A-Za-z0-9.-]+)'", sw_js):
        shell_refs.setdefault(asset, token)
    mismatched = {
        asset: {"index": index_refs[asset], "service_worker": shell_refs[asset]}
        for asset in sorted(set(index_refs) & set(shell_refs))
        if index_refs[asset] != shell_refs[asset]
    }
    check(
        "web-asset-tokens-match-service-worker-precache",
        bool(index_refs) and bool(shell_refs) and not mismatched,
        {"compared": len(set(index_refs) & set(shell_refs)), "mismatched": mismatched},
    )

    passed = all(item["passed"] for item in checks)
    payload = {"v": 1, "kind": "shnas-architecture-lint", "passed": passed, "checks": checks}
    text = json.dumps(payload, ensure_ascii=False, indent=2)
    print(text)
    if args.output:
        Path(args.output).write_text(text + "\n", encoding="utf-8")
    raise SystemExit(0 if passed else 1)


if __name__ == "__main__":
    main()
