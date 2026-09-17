#!/usr/bin/env python3
"""Same-port ordinary WebDAV parity gate for the schema58 candidate.

The gate initializes independent private roots for exact stable and candidate
images, creates byte-identical fixtures, and alternates which image owns one
loopback port. It measures small GET, cached PROPFIND, warm large GET, and durable
zero-growth PUT. Production data, services, ingress, and ports are never used.

Exit 0 means every candidate/stable median paired ratio passed. Exit 3 means a
candidate gate failed while the stable/stable control also exceeded policy, so the
host is too noisy for a release decision. Exit 2 is a reproducible regression or a
correctness/runtime failure.
"""
from __future__ import annotations

import argparse
import base64
import concurrent.futures
import http.client
import json
import math
import os
import pathlib
import secrets
import shutil
import sqlite3
import statistics
import subprocess
import tempfile
import time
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


def remove_stack(name: str) -> None:
    remove_container(name + "-nginx")
    remove_container(name)


def stop_container(name: str) -> None:
    run(["docker", "stop", "--time", "10", name], check=False)
    run(["docker", "rm", name], check=False)


def write_result(path: pathlib.Path, result: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    staged = path.with_name(path.name + ".tmp")
    staged.write_text(json.dumps(result, sort_keys=True, indent=2) + "\n", encoding="utf-8")
    os.chmod(staged, 0o644)
    os.replace(staged, path)


def percentile(values: list[float], value: float) -> float:
    ordered = sorted(values)
    position = (len(ordered) - 1) * value
    low = int(math.floor(position))
    high = min(low + 1, len(ordered) - 1)
    fraction = position - low
    return ordered[low] * (1 - fraction) + ordered[high] * fraction


def wait_initialized(root: pathlib.Path, container: str, seconds: int = 20) -> tuple[str, int]:
    deadline = time.monotonic() + seconds
    database = root / ".shnas.db"
    while time.monotonic() < deadline:
        if database.is_file():
            try:
                connection = sqlite3.connect(f"file:{database}?mode=ro", uri=True, timeout=1)
                row = connection.execute("SELECT id FROM users WHERE username='parity_admin'").fetchone()
                schema = connection.execute("SELECT max(version) FROM schema_migrations").fetchone()[0]
                connection.close()
                if row:
                    return str(row[0]), int(schema)
            except sqlite3.Error:
                pass
        state = run(["docker", "inspect", container, "-f", "{{.State.Running}}"], check=False)
        if state.stdout.strip() == "false":
            break
        time.sleep(0.2)
    logs = run(["docker", "logs", "--tail", "40", container], check=False)
    digest = __import__("hashlib").sha256((logs.stdout + logs.stderr).encode()).hexdigest()
    raise RuntimeError(f"fixture-initialization-failed:logs-sha256={digest}")


def wait_server_health(container: str, seconds: int = 20) -> None:
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        port_result = run(["docker", "port", container, "8080/tcp"], check=False)
        address = port_result.stdout.strip().splitlines()
        if address:
            try:
                port = int(address[0].rsplit(":", 1)[1])
                connection = http.client.HTTPConnection("127.0.0.1", port, timeout=1)
                connection.request("GET", "/api/health")
                response = connection.getresponse()
                document = json.loads(response.read())
                connection.close()
                if response.status == 200 and document.get("status") == "ok":
                    return
            except (OSError, ValueError, json.JSONDecodeError, http.client.HTTPException):
                pass
        time.sleep(0.2)
    raise RuntimeError("fixture-server-health-timeout")


def initialize_root(image: str, root: pathlib.Path, password: str, name: str) -> tuple[str, int]:
    uid, gid = uid_gid(image)
    os.chown(root, uid, gid)
    container = f"shnas-parity-init-{name}-{os.getpid()}"
    remove_container(container)
    try:
        run([
            "docker", "run", "-d", "--name", container, "--read-only", "--cap-drop", "ALL",
            "--security-opt", "no-new-privileges:true", "--tmpfs", "/tmp:rw,noexec,nosuid,size=32m",
            "-p", "127.0.0.1::8080",
            "-e", "NAS_ROOT=/data", "-e", "NAS_DB=/data/.shnas.db",
            "-e", f"NAS_SECRET=parity-{name}-{secrets.token_urlsafe(36)}",
            "-e", "NAS_USER=parity_admin", "-e", f"NAS_PASSWORD={password}",
            "-e", "NAS_FEATURE_WEBDAV=1", "-v", f"{root}:/data", image,
        ])
        wait_server_health(container)
        return wait_initialized(root, container)
    finally:
        stop_container(container)


def create_fixtures(root: pathlib.Path, user_id: str, entries: int) -> None:
    home = root / "homes" / user_id
    small = bytes((index * 17 + 3) % 251 for index in range(4096))
    large_chunk = bytes((index * 29 + 7) % 251 for index in range(1024 * 1024))
    (home / "small4k.bin").write_bytes(small)
    with (home / "large256.bin").open("wb") as output:
        for _ in range(256):
            output.write(large_chunk)
    (home / "put1m.bin").write_bytes(large_chunk)
    listing = home / "listing"
    listing.mkdir(mode=0o700)
    for index in range(entries):
        (listing / f"entry-{index:05d}.txt").write_bytes(f"entry-{index:05d}\n".encode())
    uid, gid = 1000, 1000
    for directory, subdirs, files in os.walk(home):
        os.chown(directory, uid, gid)
        for child in subdirs:
            os.chown(os.path.join(directory, child), uid, gid)
        for child in files:
            os.chown(os.path.join(directory, child), uid, gid)


def wait_webdav(port: int, container: str, seconds: int = 15) -> None:
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        connection = http.client.HTTPConnection("127.0.0.1", port, timeout=1)
        try:
            connection.request("OPTIONS", "/dav/")
            response = connection.getresponse()
            response.read()
            if response.status in (200, 401, 403):
                return
        except OSError:
            pass
        finally:
            connection.close()
        time.sleep(0.2)
    state = run(["docker", "inspect", container, "-f", "{{.State.Status}}:{{.State.ExitCode}}"], check=False)
    logs = run(["docker", "logs", "--tail", "40", container], check=False)
    detail = (logs.stdout + logs.stderr).strip().replace("\n", " | ")[-1000:]
    raise RuntimeError(f"webdav-start-timeout:{state.stdout.strip()}:{detail}")


def worker(
    port: int,
    method: str,
    path: str,
    count: int,
    headers: dict[str, str],
    body: bytes | None,
    expected_status: int,
    expected_response_bytes: int | None,
) -> list[tuple[float, int, int]]:
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
    rows: list[tuple[float, int, int]] = []
    try:
        for _ in range(count):
            started = time.perf_counter()
            connection.request(method, path, body=body, headers=headers)
            response = connection.getresponse()
            payload = response.read()
            elapsed = time.perf_counter() - started
            if response.status != expected_status:
                raise RuntimeError(f"unexpected-http-status:{method}:{response.status}")
            if expected_response_bytes is not None and len(payload) != expected_response_bytes:
                raise RuntimeError(f"unexpected-response-size:{method}:{len(payload)}:{expected_response_bytes}")
            logical = len(body) if method == "PUT" and body is not None else len(payload)
            rows.append((elapsed, logical, response.status))
    finally:
        connection.close()
    return rows


def measure(
    port: int,
    method: str,
    path: str,
    requests: int,
    concurrency: int,
    headers: dict[str, str],
    *,
    body: bytes | None = None,
    expected_status: int = 200,
    expected_response_bytes: int | None = None,
) -> dict[str, Any]:
    counts = [requests // concurrency + (1 if index < requests % concurrency else 0) for index in range(concurrency)]
    started = time.perf_counter()
    rows: list[tuple[float, int, int]] = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=concurrency) as executor:
        futures = [
            executor.submit(worker, port, method, path, count, headers, body, expected_status, expected_response_bytes)
            for count in counts if count
        ]
        for future in futures:
            rows.extend(future.result())
    wall = time.perf_counter() - started
    latencies = [row[0] * 1000 for row in rows]
    logical_bytes = sum(row[1] for row in rows)
    statuses: dict[str, int] = {}
    for _, _, status in rows:
        statuses[str(status)] = statuses.get(str(status), 0) + 1
    return {
        "requests": len(rows), "concurrency": concurrency, "statuses": statuses,
        "elapsed_seconds": wall, "requests_per_second": len(rows) / wall,
        "throughput_bytes_per_second": logical_bytes / wall,
        "latency_ms": {
            "p50": percentile(latencies, 0.50), "p95": percentile(latencies, 0.95),
            "p99": percentile(latencies, 0.99), "max": max(latencies),
        },
    }


def run_workloads(port: int, password: str, put_body: bytes, scale: dict[str, int]) -> dict[str, Any]:
    authorization = "Basic " + base64.b64encode(f"parity_admin:{password}".encode()).decode()
    # Match the production TLS-terminating Nginx contract. The dedicated DAV
    # service deliberately rejects trusted-proxy requests without https.
    base_headers = {"Authorization": authorization, "X-Forwarded-Proto": "https"}
    propfind_headers = {**base_headers, "Depth": "1", "Content-Type": "application/xml"}
    put_headers = {**base_headers, "Content-Type": "application/octet-stream", "Content-Length": str(len(put_body))}
    # Warm password verification, auth snapshot, page cache, and PROPFIND cache.
    measure(port, "GET", "/dav/home/small4k.bin", 32, 4, base_headers, expected_response_bytes=4096)
    measure(port, "GET", "/dav/home/large256.bin", 1, 1, base_headers, expected_response_bytes=256 * 1024 * 1024)
    measure(port, "PROPFIND", "/dav/home/listing/", 4, 1, propfind_headers, expected_status=207)
    # The production cache deliberately arms its directory watch set after a
    # short asynchronous delay. Measure the cache-hit path only after that
    # correctness window has elapsed, matching the established r141/r146 gate.
    time.sleep(0.6)
    measure(port, "PROPFIND", "/dav/home/listing/", 1, 1, propfind_headers, expected_status=207)
    measure(port, "PUT", "/dav/home/put1m.bin", 1, 1, put_headers, body=put_body, expected_status=204)
    return {
        "small_get": measure(port, "GET", "/dav/home/small4k.bin", scale["small_get"], 8, base_headers, expected_response_bytes=4096),
        "propfind": measure(port, "PROPFIND", "/dav/home/listing/", scale["propfind"], 4, propfind_headers, expected_status=207),
        "large_get": measure(port, "GET", "/dav/home/large256.bin", scale["large_get"], 2, base_headers, expected_response_bytes=256 * 1024 * 1024),
        "durable_put": measure(port, "PUT", "/dav/home/put1m.bin", scale["durable_put"], 1, put_headers, body=put_body, expected_status=204),
    }


def start_webdav(
    image: str,
    nginx_image: str,
    root: pathlib.Path,
    secret: str,
    name: str,
    network: str,
    nginx_config: pathlib.Path,
    port: int,
) -> None:
    remove_stack(name)
    run([
        "docker", "run", "-d", "--name", name, "--network", network, "--network-alias", "webdav",
        "--read-only", "--cap-drop", "ALL",
        "--security-opt", "no-new-privileges:true", "--tmpfs", "/tmp:rw,noexec,nosuid,size=32m",
        "-e", "NAS_ROOT=/data", "-e", "NAS_DB=/data/.shnas.db",
        "-e", f"NAS_SECRET={secret}", "-e", "NAS_FEATURE_WEBDAV=1",
        "-e", "NAS_DAV_HOST=0.0.0.0", "-e", "NAS_DAV_PORT=8081",
        # Docker presents loopback-published traffic to the container from its
        # private bridge gateway. Trust only the RFC1918 Docker range plus
        # loopback; the host binding itself remains 127.0.0.1-only.
        "-e", "NAS_DAV_TRUSTED_PROXIES=172.16.0.0/12,127.0.0.1/32,::1/128",
        "-v", f"{root}:/data", image, "shnas", "webdav",
    ])
    run([
        "docker", "run", "-d", "--name", name + "-nginx", "--network", network,
        "--read-only", "--user", "1000:1000", "--cap-drop", "ALL", "--security-opt", "no-new-privileges:true",
        "--tmpfs", "/var/cache/nginx:rw,noexec,nosuid,mode=1777,size=16m",
        "--tmpfs", "/var/run:rw,noexec,nosuid,mode=1777,size=1m", "--tmpfs", "/tmp:rw,noexec,nosuid,mode=1777,size=8m",
        "-p", f"127.0.0.1:{port}:8080", "-v", f"{nginx_config}:/etc/nginx/nginx.conf:ro",
        "-v", f"{root}:/data:ro", nginx_image,
    ])
    wait_webdav(port, name + "-nginx")


def metric(row: dict[str, Any], name: str) -> float:
    if name == "rps":
        return float(row["requests_per_second"])
    if name == "throughput":
        return float(row["throughput_bytes_per_second"])
    return float(row["latency_ms"][name])


def paired_ratios(pairs: list[dict[str, Any]], workload: str, value: str) -> list[float]:
    return [metric(pair["candidate"][workload], value) / metric(pair["stable"][workload], value) for pair in pairs]


def summarize(pairs: list[dict[str, Any]], controls: list[dict[str, Any]]) -> dict[str, Any]:
    summary: dict[str, Any] = {"workloads": {}, "gates": {}}
    for workload in ("small_get", "propfind", "large_get", "durable_put"):
        throughput_metric = "rps" if workload in ("small_get", "propfind") else "throughput"
        throughput = paired_ratios(pairs, workload, throughput_metric)
        p95 = paired_ratios(pairs, workload, "p95")
        control_throughput = [metric(pair["second"][workload], throughput_metric) / metric(pair["first"][workload], throughput_metric) for pair in controls]
        control_p95 = [metric(pair["second"][workload], "p95") / metric(pair["first"][workload], "p95") for pair in controls]
        summary["workloads"][workload] = {
            "throughput_metric": throughput_metric,
            "candidate_stable_throughput_ratios": throughput,
            "candidate_stable_p95_ratios": p95,
            "throughput_ratio_median": statistics.median(throughput),
            "p95_ratio_median": statistics.median(p95),
            "stable_control_throughput_ratios": control_throughput,
            "stable_control_p95_ratios": control_p95,
        }
        summary["gates"][f"{workload}_throughput"] = statistics.median(throughput) >= 0.95
        summary["gates"][f"{workload}_p95"] = statistics.median(p95) <= 1.10
    summary["passed"] = all(summary["gates"].values())
    summary["control_noisy"] = any(
        ratio < 0.95 or ratio > 1.10
        for row in summary["workloads"].values()
        for ratio in row["stable_control_throughput_ratios"] + row["stable_control_p95_ratios"]
    )
    summary["state"] = "pass" if summary["passed"] else ("inconclusive-noisy-host" if summary["control_noisy"] else "fail")
    return summary


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--stable-image", required=True)
    parser.add_argument("--candidate-image", required=True)
    parser.add_argument("--nginx-image", default="nginx:alpine")
    parser.add_argument("--output", required=True)
    parser.add_argument("--port", type=int, default=18098)
    parser.add_argument("--pairs", type=int, default=4)
    parser.add_argument("--control-pairs", type=int, default=2)
    parser.add_argument("--entries", type=int, default=1000)
    # Short samples are dominated by scheduler noise on a shared host: a
    # quarter-second measurement cannot distinguish a real regression from a
    # neighbouring process waking up. Raising the request counts lengthens each
    # sample so the same-image control ratios converge toward 1.0.
    parser.add_argument("--small-get-requests", type=int, default=800)
    parser.add_argument("--propfind-requests", type=int, default=300)
    parser.add_argument("--large-get-requests", type=int, default=2)
    parser.add_argument("--durable-put-requests", type=int, default=16)
    args = parser.parse_args()
    if os.geteuid() != 0:
        raise SystemExit("schema58-parity-requires-root")
    if args.pairs < 2 or args.control_pairs < 1 or args.entries < 100:
        raise SystemExit("invalid-parity-sample")

    output = pathlib.Path(args.output).resolve()
    work = pathlib.Path(tempfile.mkdtemp(prefix="shnas-schema58-parity-", dir="/tmp"))
    stable_root, candidate_root = work / "stable", work / "candidate"
    stable_root.mkdir(); candidate_root.mkdir()
    network = f"shnas-schema58-parity-{os.getpid()}-{secrets.token_hex(3)}"
    nginx_config = work / "nginx.conf"
    nginx_config.write_text(
        """worker_processes auto;
pid /tmp/nginx.pid;
events { worker_connections 1024; }
http {
  access_log off;
  error_log /dev/stderr warn;
  sendfile on;
  tcp_nopush on;
  client_max_body_size 10g;
  upstream shnas_dav { server webdav:8081; keepalive 32; }
  server {
    listen 8080;
    location ^~ /dav/ {
      proxy_pass http://shnas_dav;
      proxy_http_version 1.1;
      proxy_set_header Host $http_host;
      proxy_set_header X-Forwarded-Host $http_host;
      proxy_set_header X-Forwarded-Proto https;
      proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
      proxy_set_header Connection "";
      proxy_buffering off;
      proxy_request_buffering off;
    }
    location ^~ /__shnas_dav_data__/ {
      internal;
      alias /data/;
      disable_symlinks on;
      sendfile on;
      etag off;
      add_header ETag $upstream_http_etag always;
      add_header X-Content-Type-Options $upstream_http_x_content_type_options always;
    }
  }
}
""",
        encoding="utf-8",
    )
    password = "Cc7!" + secrets.token_urlsafe(28)
    stable_secret, candidate_secret = secrets.token_urlsafe(48), secrets.token_urlsafe(48)
    container = f"shnas-schema58-parity-{os.getpid()}"
    result: dict[str, Any] = {
        "v": 1, "kind": "shnas-schema58-same-port-parity",
        "stable_image": args.stable_image, "stable_image_id": image_id(args.stable_image),
        "candidate_image": args.candidate_image, "candidate_image_id": image_id(args.candidate_image),
        "nginx_image": args.nginx_image, "nginx_image_id": image_id(args.nginx_image),
        "method": {
            "same_loopback_port": args.port, "alternating_pairs": args.pairs,
            "stable_control_pairs": args.control_pairs, "directory_entries": args.entries,
            "large_get_bytes": 256 * 1024 * 1024, "large_get_concurrency": 2,
            "small_get_requests": args.small_get_requests, "small_get_concurrency": 8,
            "propfind_requests": args.propfind_requests, "propfind_concurrency": 4,
            "large_get_requests": args.large_get_requests,
            "durable_put_requests": args.durable_put_requests, "durable_put_concurrency": 1,
            "gates": {"minimum_throughput_ratio": 0.95, "maximum_p95_ratio": 1.10},
        },
    }
    try:
        run(["docker", "network", "create", network])
        stable_user, stable_schema = initialize_root(args.stable_image, stable_root, password, "stable")
        candidate_user, candidate_schema = initialize_root(args.candidate_image, candidate_root, password, "candidate")
        create_fixtures(stable_root, stable_user, args.entries)
        create_fixtures(candidate_root, candidate_user, args.entries)
        put_body = bytes((index * 29 + 7) % 251 for index in range(1024 * 1024))
        scale = {
            "small_get": args.small_get_requests,
            "propfind": args.propfind_requests,
            "large_get": args.large_get_requests,
            "durable_put": args.durable_put_requests,
        }
        roots = {"stable": stable_root, "candidate": candidate_root}
        images = {"stable": args.stable_image, "candidate": args.candidate_image}
        secrets_by_image = {"stable": stable_secret, "candidate": candidate_secret}

        pairs: list[dict[str, Any]] = []
        for pair_index in range(args.pairs):
            order = ("stable", "candidate") if pair_index % 2 == 0 else ("candidate", "stable")
            pair: dict[str, Any] = {"pair": pair_index, "order": list(order)}
            for label in order:
                start_webdav(images[label], args.nginx_image, roots[label], secrets_by_image[label], container, network, nginx_config, args.port)
                try:
                    pair[label] = run_workloads(args.port, password, put_body, scale)
                finally:
                    remove_stack(container)
            pairs.append(pair)

        controls: list[dict[str, Any]] = []
        for pair_index in range(args.control_pairs):
            control: dict[str, Any] = {"pair": pair_index}
            for label in ("first", "second"):
                start_webdav(args.stable_image, args.nginx_image, stable_root, stable_secret, container, network, nginx_config, args.port)
                try:
                    control[label] = run_workloads(args.port, password, put_body, scale)
                finally:
                    remove_stack(container)
            controls.append(control)
        summary = summarize(pairs, controls)
        result.update({
            "fixture": {"stable_schema": stable_schema, "candidate_schema": candidate_schema},
            "pairs": pairs, "stable_controls": controls, "summary": summary,
            "state": summary["state"], "passed": summary["passed"],
        })
        write_result(output, result)
        if summary["passed"]:
            return 0
        return 3 if summary["state"] == "inconclusive-noisy-host" else 2
    except Exception as error:
        result.update({"state": "error", "passed": False, "error": f"{type(error).__name__}:{str(error)[:800]}"})
        write_result(output, result)
        return 2
    finally:
        remove_stack(container)
        run(["docker", "network", "rm", network], check=False)
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
