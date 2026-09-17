#!/usr/bin/env python3
import argparse, base64, concurrent.futures, http.client, json, math, os, statistics, threading, time, urllib.parse


def percentile(values, p):
    if not values:
        return 0.0
    values = sorted(values)
    pos = (len(values) - 1) * p
    lo = int(math.floor(pos)); hi = min(lo + 1, len(values) - 1); frac = pos - lo
    return values[lo] * (1.0 - frac) + values[hi] * frac


def parse_headers(raw_headers):
    headers = {}
    for raw in raw_headers:
        if ":" not in raw:
            raise ValueError("header must be Name: Value")
        name, value = raw.split(":", 1)
        headers[name.strip()] = value.strip()
    return headers


def worker(worker_id, count, parsed, method, headers, body, timeout):
    results = []
    connections = 0
    cls = http.client.HTTPSConnection if parsed.scheme == "https" else http.client.HTTPConnection
    port = parsed.port or (443 if parsed.scheme == "https" else 80)
    conn = cls(parsed.hostname, port, timeout=timeout)
    target = parsed.path or "/"
    if parsed.query:
        target += "?" + parsed.query
    try:
        for _ in range(count):
            if conn.sock is None:
                connections += 1
            started = time.perf_counter()
            status = 0; size = 0
            try:
                conn.request(method, target, body=body if body else None, headers=headers)
                response = conn.getresponse(); status = response.status
                while True:
                    chunk = response.read(1024 * 1024)
                    if not chunk:
                        break
                    size += len(chunk)
            except (OSError, http.client.HTTPException):
                try:
                    conn.close()
                except Exception:
                    pass
                conn = cls(parsed.hostname, port, timeout=timeout)
                if conn.sock is None:
                    connections += 1
                conn.request(method, target, body=body if body else None, headers=headers)
                response = conn.getresponse(); status = response.status
                while True:
                    chunk = response.read(1024 * 1024)
                    if not chunk:
                        break
                    size += len(chunk)
            results.append((time.perf_counter() - started, size, status))
    finally:
        conn.close()
    return results, connections


def main():
    p = argparse.ArgumentParser(description="Persistent-connection HTTP/WebDAV benchmark")
    p.add_argument("url")
    p.add_argument("--method", default="GET")
    p.add_argument("--requests", type=int, default=100)
    p.add_argument("--concurrency", type=int, default=8)
    p.add_argument("--timeout", type=float, default=30.0)
    p.add_argument("--header", action="append", default=[])
    p.add_argument("--body", default="")
    p.add_argument("--basic-user")
    p.add_argument("--basic-password-env")
    p.add_argument("--output")
    a = p.parse_args()
    parsed = urllib.parse.urlsplit(a.url)
    if parsed.scheme not in {"http", "https"} or not parsed.hostname:
        p.error("url must be absolute http/https")
    headers = parse_headers(a.header)
    body = a.body.encode()
    if body:
        headers.setdefault("Content-Length", str(len(body)))
    if a.basic_user or a.basic_password_env:
        if not (a.basic_user and a.basic_password_env):
            p.error("--basic-user and --basic-password-env must be provided together")
        password = os.environ.get(a.basic_password_env)
        if password is None:
            p.error(f"missing password env: {a.basic_password_env}")
        token = base64.b64encode(f"{a.basic_user}:{password}".encode()).decode()
        headers["Authorization"] = "Basic " + token
    requests = max(1, a.requests); concurrency = max(1, min(a.concurrency, requests))
    counts = [requests // concurrency + (1 if i < requests % concurrency else 0) for i in range(concurrency)]
    started = time.perf_counter(); results = []; connections = 0
    with concurrent.futures.ThreadPoolExecutor(max_workers=concurrency, thread_name_prefix="http-bench") as ex:
        futures = [ex.submit(worker, i, count, parsed, a.method.upper(), headers, body, a.timeout) for i, count in enumerate(counts) if count]
        for future in concurrent.futures.as_completed(futures):
            rows, opened = future.result(); results.extend(rows); connections += opened
    elapsed = time.perf_counter() - started
    lat = [row[0] * 1000.0 for row in results]; total = sum(row[1] for row in results); statuses = {}
    for _, _, status in results:
        statuses[str(status)] = statuses.get(str(status), 0) + 1
    out = {
        "v": 1, "kind": "http-keepalive", "url": a.url, "method": a.method.upper(),
        "requests": len(results), "concurrency": concurrency, "connections_opened": connections,
        "connection_reuse_ratio": max(0.0, (len(results) - connections) / len(results)) if results else 0.0,
        "latency_ms": {"min": min(lat), "p50": percentile(lat, .5), "p95": percentile(lat, .95), "p99": percentile(lat, .99), "max": max(lat), "mean": statistics.mean(lat)},
        "bytes": total, "elapsed_seconds": elapsed, "throughput_bytes_per_second": total / elapsed if elapsed else 0.0,
        "requests_per_second": len(results) / elapsed if elapsed else 0.0, "statuses": statuses,
    }
    text = json.dumps(out, ensure_ascii=False, indent=2)
    print(text)
    if a.output:
        with open(a.output, "w", encoding="utf-8") as handle:
            handle.write(text + "\n")


if __name__ == "__main__":
    main()
