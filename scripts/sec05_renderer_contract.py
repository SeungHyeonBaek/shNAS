#!/usr/bin/env python3
"""SEC05 real-converter contract, using only disposable loopback processes.

Run in a disposable renderer image with the exact candidate shnas binary.
No production address, credentials, data mount or existing process is accepted.
The network trap is a local fixture; a zero-hit result is not OS sandbox proof.
"""
import argparse
import base64
import hashlib
import http.client
import http.server
import io
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import threading
import time
import zipfile


PNG = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGMQVDIGAACuAGcVHqFfAAAAAElFTkSuQmCC")


def odt_with_link(url):
    content = f'''<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"
xmlns:xlink="http://www.w3.org/1999/xlink" office:version="1.2">
<office:body><office:text><text:p>SEC05 embedded text stays available</text:p>
<text:p><draw:frame draw:name="external" text:anchor-type="as-char" svg:width="1cm" svg:height="1cm">
<draw:image xlink:href="{url}" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/>
</draw:frame></text:p></office:text></office:body></office:document-content>'''
    manifest = '''<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2">
<manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/>
<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>'''
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as archive:
        archive.writestr("mimetype", "application/vnd.oasis.opendocument.text", compress_type=zipfile.ZIP_STORED)
        archive.writestr("content.xml", content)
        archive.writestr("META-INF/manifest.xml", manifest)
    return data.getvalue()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=shutil.which("shnas") or "/usr/local/bin/shnas")
    args = parser.parse_args()
    binary = Path(args.binary).resolve(strict=True)
    checks = []
    hits = []

    def check(name, passed, detail=None):
        checks.append({"name": name, "passed": bool(passed), "detail": detail})

    class Trap(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            hits.append(self.path)
            self.send_response(200)
            self.send_header("Content-Type", "image/png")
            self.send_header("Content-Length", str(len(PNG)))
            self.end_headers()
            self.wfile.write(PNG)

        def log_message(self, *_args):
            pass

    trap = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Trap)
    thread = threading.Thread(target=trap.serve_forever, daemon=True)
    thread.start()
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]

    secret = "sec05-disposable-fixture-only"

    def request(endpoint, body, suffix):
        connection = http.client.HTTPConnection("127.0.0.1", port, timeout=50)
        try:
            connection.request("POST", endpoint, body, {
                "Content-Type": "application/octet-stream", "x-docrender-auth": secret,
                "x-docrender-suffix": suffix,
            })
            response = connection.getresponse()
            return response.status, response.read(4 * 1024 * 1024)
        finally:
            connection.close()

    try:
        with tempfile.TemporaryDirectory(prefix="shnas-sec05-") as workspace:
            env = {"PATH": os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"), "LANG": "C.UTF-8", "TMPDIR": workspace,
                   "DOCRENDER_SECRET": secret, "DOCRENDER_HOST": "127.0.0.1", "DOCRENDER_PORT": str(port),
                   "DOCRENDER_TIMEOUT": "40", "DOCRENDER_CONCURRENCY": "1", "NAS_RENDER_MEMORY_MB": "2048"}
            process = subprocess.Popen([str(binary), "docrender"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            try:
                for _ in range(150):
                    if process.poll() is not None:
                        raise RuntimeError("disposable renderer exited")
                    try:
                        status, body = request("/render/text", b"SEC05 ready", ".txt")
                        if status == 200:
                            break
                    except (OSError, http.client.HTTPException):
                        pass
                    time.sleep(0.05)
                else:
                    raise RuntimeError("disposable renderer did not start")
                check("text-startup", status == 200 and json.loads(body).get("text") == "SEC05 ready")

                connection = http.client.HTTPConnection("127.0.0.1", port, timeout=15)
                connection.request("GET", "/health")
                response = connection.getresponse()
                health = json.loads(response.read(65_536))
                connection.close()
                check("office-startup-preflight-validates-installed-engine",
                      response.status == 200 and health.get("office", {}).get("available") is True
                      and health["office"].get("engine") == "libreofficekit"
                      and health["office"].get("preflight") == "synthetic-document-at-startup",
                      {"status": response.status, "office": health.get("office")})

                connection = http.client.HTTPConnection("127.0.0.1", trap.server_port, timeout=2)
                connection.request("GET", "/control")
                connection.getresponse().read()
                connection.close()
                check("loopback-trap-positive-control", hits == ["/control"])
                hits.clear()

                status, body = request("/render/pdf", b"{\\rtf1\\ansi SEC05 office converter smoke}", ".rtf")
                check("office-normal-document", status == 200 and body.startswith(b"%PDF-"), {"status": status, "bytes": len(body)})

                linked = f"http://127.0.0.1:{trap.server_port}/office-linked.png"
                status, body = request("/render/pdf", odt_with_link(linked), ".odt")
                time.sleep(0.05)
                check("office-linked-content-does-not-fetch", status == 200 and body.startswith(b"%PDF-") and not hits,
                      {"status": status, "requests": len(hits)})
                hits.clear()

                svg = f'<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="64" height="64"><rect width="64" height="64" fill="white"/><image xlink:href="http://127.0.0.1:{trap.server_port}/svg-linked.png" width="64" height="64"/></svg>'.encode()
                status, body = request("/render/image", svg, ".svg")
                time.sleep(0.05)
                check("svg-linked-network-image-does-not-fetch", status in (200, 422) and not hits,
                      {"status": status, "requests": len(hits)})

                status, body = request("/render/thumbnail", "문서 <span>원문 & 문자</span>\nSEC05".encode(), ".txt")
                check("text-thumbnail-with-markup-characters", status == 200 and body.startswith(b"\xff\xd8\xff"),
                      {"status": status, "bytes": len(body)})

                archive = io.BytesIO()
                with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as output:
                    output.writestr("fixture.txt", "SEC05 archive content")
                status, body = request("/render/archive", archive.getvalue(), ".zip")
                entries = json.loads(body).get("entries", []) if status == 200 else []
                check("archive-remains-available", status == 200 and any(entry.get("name") == "fixture.txt" for entry in entries), {"status": status})
                status, body = request("/render/text", b"SEC05 recovered", ".txt")
                check("renderer-remains-available", status == 200 and json.loads(body).get("text") == "SEC05 recovered")
            finally:
                process.terminate()
                try:
                    process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=3)
    except Exception as error:
        check("fixture-completed", False, type(error).__name__)
    finally:
        trap.shutdown()
        trap.server_close()
        thread.join(timeout=2)
    result = {"passed": bool(checks) and all(item["passed"] for item in checks), "checks": checks,
              "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
              "scope": "disposable loopback renderer and synthetic documents; converter policy checks, not full OS sandbox proof"}
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
