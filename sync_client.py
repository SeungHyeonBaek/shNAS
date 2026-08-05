#!/usr/bin/env python3
"""Small, dependency-free shNAS folder sync client.

The client deliberately keeps the server as the source of truth for file bytes.
It uses the v2 API for authenticated listings/downloads and WebDAV PUT for pushes,
because the WebDAV publisher can replace an existing file atomically.  No local
filesystem path is ever sent to the server and no destructive operation is done
unless --delete is explicitly supplied.

Requires Python 3.10 or newer.  The same script runs on Windows, macOS and Linux.
"""
import argparse
import base64
import getpass
import hashlib
import http.client
import json
import os
from pathlib import Path, PurePosixPath
import shutil
import ssl
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid


MANIFEST_NAME = ".shnas-sync.json"
MANIFEST_VERSION = 1
CHUNK_SIZE = 1024 * 1024


class SyncError(RuntimeError):
    pass


class ApiError(SyncError):
    def __init__(self, status, code, message):
        super().__init__(f"HTTP {status}: {message}")
        self.status = status
        self.code = code
        self.message = message


def remote_path(value):
    """Normalize a relative POSIX path accepted by the shNAS API."""
    if value is None:
        return ""
    text = str(value).replace("\\", "/").strip("/")
    if not text:
        return ""
    parts = tuple(text.split("/"))
    if any(part in ("", ".", "..") for part in parts):
        raise ValueError("remote path escapes its scope")
    if any("\x00" in part for part in parts):
        raise ValueError("remote path contains NUL")
    return "/".join(parts)


def local_relative(root, path):
    """Return a path below root without following a symlink."""
    relative = path.relative_to(root)
    if any(part in ("", ".", "..") for part in relative.parts):
        raise ValueError("invalid local path")
    return "/".join(relative.parts)


def conflict_path(path, stamp=None):
    stamp = stamp or time.strftime("%Y%m%d-%H%M%S")
    candidate = path.with_name(f"{path.stem}.conflict-{stamp}{path.suffix}")
    index = 2
    while candidate.exists() or candidate.is_symlink():
        candidate = path.with_name(
            f"{path.stem}.conflict-{stamp}-{index}{path.suffix}")
        index += 1
    return candidate


def load_manifest(path):
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        return {"version": MANIFEST_VERSION, "files": {}}
    except (OSError, ValueError) as error:
        raise SyncError(f"cannot read {path}: {error}") from error
    if not isinstance(value, dict) or value.get("version") != MANIFEST_VERSION:
        raise SyncError(f"unsupported sync manifest: {path}")
    files = value.get("files", {})
    if not isinstance(files, dict):
        raise SyncError(f"invalid sync manifest: {path}")
    return {"version": MANIFEST_VERSION, "files": files}


def save_manifest(path, manifest):
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, temporary = tempfile.mkstemp(prefix=f".{MANIFEST_NAME}.",
                                     dir=path.parent, text=True)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as stream:
            json.dump(manifest, stream, ensure_ascii=True, sort_keys=True,
                      indent=2)
            stream.write("\n")
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, path)
    finally:
        try:
            os.unlink(temporary)
        except FileNotFoundError:
            pass


def local_files(root):
    result = {}
    root = root.resolve()
    if not root.is_dir():
        raise SyncError(f"local folder does not exist: {root}")
    for path in root.rglob("*"):
        if path.is_symlink() or not path.is_file():
            continue
        if path.name == MANIFEST_NAME:
            continue
        result[local_relative(root, path)] = path
    return result


def local_state(path):
    stat = path.stat()
    return {"local_size": stat.st_size, "local_mtime_ns": stat.st_mtime_ns}


def url_path(base, path):
    parsed = urllib.parse.urlsplit(base)
    encoded = "/".join(urllib.parse.quote(part, safe="")
                         for part in path.split("/") if part)
    root = parsed.path.rstrip("/")
    return urllib.parse.urlunsplit((parsed.scheme, parsed.netloc,
                                    root + "/" + encoded if encoded else root,
                                    "", ""))


class ShnasClient:
    def __init__(self, base, username, password, totp=None, insecure=False):
        self.base = base.rstrip("/")
        parsed = urllib.parse.urlsplit(self.base)
        if parsed.scheme not in ("http", "https") or not parsed.netloc:
            raise SyncError("--server must be an http(s) URL")
        self.username = username
        self.password = password
        self.totp = totp or ""
        self.csrf = ""
        self.cookies = urllib.request.HTTPCookieProcessor()
        handlers = [self.cookies]
        if insecure and parsed.scheme == "https":
            handlers.append(urllib.request.HTTPSHandler(
                context=ssl._create_unverified_context()))
        self.opener = urllib.request.build_opener(*handlers)
        self.dav_url = self.base
        token = f"{username}:{password}".encode("utf-8")
        self.dav_auth = "Basic " + base64.b64encode(token).decode("ascii")
        self.insecure = insecure

    def _api_url(self, path, query=None):
        url = self.base + path
        if query:
            url += "?" + urllib.parse.urlencode(query)
        return url

    @staticmethod
    def _decode_error(status, payload):
        try:
            body = json.loads(payload.decode("utf-8", "replace") or "{}")
        except ValueError:
            return ApiError(status, "http-error", payload[:200].decode("utf-8", "replace"))
        error = body.get("error", body)
        if isinstance(error, dict):
            return ApiError(status, str(error.get("code", "http-error")),
                            str(error.get("message", error.get("code", "http-error"))))
        return ApiError(status, "http-error", str(error))

    def api(self, method, path, payload=None, headers=None, stream=False, query=None):
        request_headers = {"Accept": "application/json", **(headers or {})}
        if method in ("POST", "PUT", "PATCH", "DELETE") and path.startswith("/api/"):
            request_headers.setdefault("X-CSRF-Token", self.csrf)
        data = None
        if payload is not None:
            data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
            request_headers.setdefault("Content-Type", "application/json")
        request = urllib.request.Request(self._api_url(path, query), data=data,
                                         headers=request_headers, method=method)
        try:
            response = self.opener.open(request, timeout=120)
        except urllib.error.HTTPError as error:
            body = error.read(4096)
            raise self._decode_error(error.code, body) from error
        except (urllib.error.URLError, TimeoutError, OSError) as error:
            raise SyncError(f"network error: {error}") from error
        if stream:
            return response
        body = response.read()
        try:
            return json.loads(body.decode("utf-8") or "{}")
        except ValueError as error:
            raise SyncError(f"server returned invalid JSON for {path}") from error

    def login(self):
        body = {"username": self.username, "password": self.password}
        if self.totp:
            body["totp_code"] = self.totp
        value = self.api("POST", "/api/v2/login", body)
        self.csrf = str(value.get("csrf", ""))
        if not self.csrf:
            raise SyncError("login response did not contain a CSRF token")

    def list_folder(self, scope, path):
        value = self.api("GET", "/api/v2/files/list",
                         query={"scope": scope, "path": path})
        return value.get("items", [])

    def remote_files(self, scope, path=""):
        """Walk direct-list API responses while retaining remote metadata."""
        files = {}
        pending = [remote_path(path)]
        visited = set()
        while pending:
            folder = pending.pop()
            if folder in visited:
                continue
            visited.add(folder)
            for item in self.list_folder(scope, folder):
                name = item.get("name", "")
                child = remote_path(f"{folder}/{name}" if folder else name)
                if item.get("directory"):
                    pending.append(child)
                else:
                    files[child] = {
                        "remote_size": int(item.get("size", 0)),
                        "remote_modified": int(item.get("modified", 0)),
                    }
        return files

    def download(self, scope, path, destination):
        response = self.api("GET", "/api/v2/files/download", stream=True,
                            query={"scope": scope, "path": path})
        temporary = destination.with_name(
            f".{destination.name}.shnas-download-{uuid.uuid4().hex}.part")
        try:
            with temporary.open("wb") as output:
                while True:
                    chunk = response.read(CHUNK_SIZE)
                    if not chunk:
                        break
                    output.write(chunk)
                output.flush()
                os.fsync(output.fileno())
            os.replace(temporary, destination)
        finally:
            response.close()
            try:
                temporary.unlink()
            except FileNotFoundError:
                pass

    def _dav_request(self, method, path, source=None, length=0):
        url = url_path(self.dav_url, path)
        parsed = urllib.parse.urlsplit(url)
        if parsed.scheme == "https":
            context = ssl._create_unverified_context() if self.insecure else None
            connection = http.client.HTTPSConnection(parsed.hostname,
                                                      parsed.port or 443,
                                                      context=context,
                                                      timeout=300)
        else:
            connection = http.client.HTTPConnection(parsed.hostname,
                                                    parsed.port or 80,
                                                    timeout=300)
        request_path = parsed.path or "/"
        if parsed.query:
            request_path += "?" + parsed.query
        headers = {
            "Authorization": self.dav_auth,
            "Content-Length": str(length),
            "Connection": "close",
        }
        try:
            connection.putrequest(method, request_path, skip_accept_encoding=True)
            for key, value in headers.items():
                connection.putheader(key, value)
            connection.endheaders()
            if source is not None:
                while True:
                    chunk = source.read(CHUNK_SIZE)
                    if not chunk:
                        break
                    connection.send(chunk)
            response = connection.getresponse()
            body = response.read(4096)
            status = response.status
            response_headers = dict(response.getheaders())
        except (OSError, http.client.HTTPException) as error:
            raise SyncError(f"WebDAV network error: {error}") from error
        finally:
            connection.close()
        if status >= 400:
            raise ApiError(status, "webdav-error",
                           body.decode("utf-8", "replace")[:200] or "WebDAV request failed")
        return status, response_headers

    def ensure_dav_folder(self, scope, folder, created):
        folder = remote_path(folder)
        key = (scope, folder)
        if not folder or key in created:
            return
        parts = folder.split("/")
        current = []
        for part in parts:
            current.append(part)
            current_path = "/".join(current)
            marker = (scope, current_path)
            if marker in created:
                continue
            try:
                self._dav_request("MKCOL", self.dav_resource(scope, current_path))
            except ApiError as error:
                # 405 means it already exists; 409 means a parent was created by
                # another sync process between our walk and this request.
                if error.status not in (405, 409):
                    raise
            created.add(marker)

    @staticmethod
    def dav_resource(scope, path=""):
        if scope == "home":
            prefix = "dav/home"
        elif scope == "shared":
            prefix = "dav/shared"
        elif scope.startswith("team:"):
            prefix = "dav/team/" + scope[5:]
        else:
            raise SyncError(f"unsupported sync scope: {scope}")
        return prefix + ("/" + remote_path(path) if path else "")

    def upload(self, scope, relative, source, created):
        parent = str(PurePosixPath(relative).parent)
        if parent == ".":
            parent = ""
        self.ensure_dav_folder(scope, parent, created)
        with source.open("rb") as stream:
            self._dav_request("PUT", self.dav_resource(scope, relative),
                              stream, source.stat().st_size)

    def delete_remote(self, scope, relative):
        self._dav_request("DELETE", self.dav_resource(scope, relative))


def file_changed(previous, current):
    return not previous or any(previous.get(key) != value
                               for key, value in current.items())


def remote_changed(previous, current):
    return not previous or any(previous.get(key) != value
                               for key, value in current.items())


def copy_conflict(path):
    destination = conflict_path(path)
    shutil.copy2(path, destination)
    return destination


def run_sync(client, root, scope, direction, delete=False, dry_run=False,
             remote_root=""):
    root = root.resolve()
    remote_root = remote_path(remote_root)
    manifest_path = root / MANIFEST_NAME
    previous = load_manifest(manifest_path).get("files", {})
    local = local_files(root)
    prefix = remote_root + "/" if remote_root else ""

    def remote_name(relative):
        return prefix + relative if relative else remote_root

    def relative_remote(files):
        mapped = {}
        for name, metadata in files.items():
            if remote_root:
                if name == remote_root:
                    continue
                if not name.startswith(prefix):
                    continue
                name = name[len(prefix):]
            mapped[name] = metadata
        return mapped

    if remote_root and direction in ("push", "two-way") and not dry_run:
        client.ensure_dav_folder(scope, remote_root, set())
    try:
        remote = relative_remote(client.remote_files(scope, remote_root))
    except ApiError as error:
        if error.status != 404 or direction == "pull":
            raise
        remote = {}
    all_paths = sorted(set(local) | set(remote))
    created_folders = set()
    actions = []

    def announce(action, relative):
        actions.append((action, relative))
        print(f"{action:>8} {relative}")

    for relative in all_paths:
        local_path = local.get(relative)
        remote_info = remote.get(relative)
        old = previous.get(relative, {})
        local_info = local_state(local_path) if local_path else None
        local_exists = local_path is not None
        remote_exists = remote_info is not None

        if local_exists and remote_exists:
            local_changed_now = file_changed(old, local_info)
            remote_changed_now = remote_changed(old, remote_info)
            if direction == "pull":
                if local_changed_now and old and remote_changed_now:
                    conflict = copy_conflict(local_path) if not dry_run else local_path
                    announce("CONFLICT", str(conflict.relative_to(root)))
                if not old or local_changed_now or remote_changed_now:
                    announce("DOWNLOAD", relative)
                    if not dry_run:
                        local_path.parent.mkdir(parents=True, exist_ok=True)
                        client.download(scope, remote_name(relative), local_path)
            elif direction == "push":
                if not old or local_changed_now or remote_changed_now:
                    announce("UPLOAD", relative)
                    if not dry_run:
                        client.upload(scope, remote_name(relative), local_path, created_folders)
            else:
                if old and local_changed_now and remote_changed_now:
                    conflict = copy_conflict(local_path) if not dry_run else local_path
                    announce("CONFLICT", str(conflict.relative_to(root)))
                    announce("DOWNLOAD", relative)
                    if not dry_run:
                        client.download(scope, remote_name(relative), local_path)
                elif old and local_changed_now:
                    announce("UPLOAD", relative)
                    if not dry_run:
                        client.upload(scope, remote_name(relative), local_path, created_folders)
                elif old and remote_changed_now:
                    announce("DOWNLOAD", relative)
                    if not dry_run:
                        client.download(scope, remote_name(relative), local_path)
                elif not old and local_info["local_size"] != remote_info["remote_size"]:
                    conflict = copy_conflict(local_path) if not dry_run else local_path
                    announce("CONFLICT", str(conflict.relative_to(root)))
                    announce("DOWNLOAD", relative)
                    if not dry_run:
                        client.download(scope, remote_name(relative), local_path)
        elif local_exists:
            if direction == "push":
                announce("UPLOAD", relative)
                if not dry_run:
                    client.upload(scope, remote_name(relative), local_path, created_folders)
            elif direction == "two-way":
                if delete and old and not file_changed(old, local_info):
                    announce("DELETE", relative)
                    if not dry_run:
                        local_path.unlink()
                else:
                    announce("UPLOAD", relative)
                    if not dry_run:
                        client.upload(scope, remote_name(relative), local_path, created_folders)
            elif delete and old:
                announce("DELETE", relative)
                if not dry_run:
                    local_path.unlink()
        elif remote_exists:
            if direction == "two-way" and delete and old and not remote_changed(old, remote_info):
                announce("DELETE", relative)
                if not dry_run:
                    client.delete_remote(scope, remote_name(relative))
            elif direction in ("pull", "two-way"):
                destination = root / Path(*PurePosixPath(relative).parts)
                announce("DOWNLOAD", relative)
                if not dry_run:
                    destination.parent.mkdir(parents=True, exist_ok=True)
                    client.download(scope, remote_name(relative), destination)
            elif delete and old:
                announce("DELETE", relative)
                if not dry_run:
                    client.delete_remote(scope, remote_name(relative))

    if dry_run:
        return

    # Re-list after writes so the manifest records server-side mtimes and any
    # changes made by another client during the run.
    final_local = local_files(root)
    final_remote = relative_remote(client.remote_files(scope, remote_root))
    files = {}
    for relative in sorted(set(final_local) & set(final_remote)):
        record = {**local_state(final_local[relative]), **final_remote[relative]}
        files[relative] = record
    save_manifest(manifest_path, {"version": MANIFEST_VERSION, "files": files})


def build_parser():
    parser = argparse.ArgumentParser(description="Synchronize one local folder with shNAS")
    parser.add_argument("--server", default=os.environ.get("SHNAS_SERVER", ""),
                        help="shNAS URL, for example https://nas.example.com")
    parser.add_argument("--username", default=os.environ.get("SHNAS_USERNAME", ""))
    parser.add_argument("--password", default=None,
                        help=argparse.SUPPRESS)
    parser.add_argument("--totp", default=os.environ.get("SHNAS_TOTP", ""),
                        help="current six-digit authenticator code, if required")
    parser.add_argument("--scope", default="home",
                        help="home, shared, or team:<folder-id>")
    parser.add_argument("--remote-path", default="",
                        help="optional folder inside the selected scope")
    parser.add_argument("--local", type=Path, required=True,
                        help="local folder to synchronize")
    parser.add_argument("--direction", choices=("pull", "push", "two-way"),
                        default="two-way")
    parser.add_argument("--delete", action="store_true",
                        help="mirror deletions; off by default")
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--insecure", action="store_true",
                        help="disable TLS certificate verification")
    parser.add_argument("--once", action="store_true",
                        help="run once; this is the default")
    parser.add_argument("--interval", type=int, default=0,
                        help="repeat every N seconds (0 means one run)")
    return parser


def main(argv=None):
    args = build_parser().parse_args(argv)
    if not args.server:
        raise SystemExit("--server or SHNAS_SERVER is required")
    username = args.username or input("shNAS username: ").strip()
    password = args.password or os.environ.get("SHNAS_PASSWORD") or getpass.getpass("shNAS password: ")
    if args.interval and args.interval < 10:
        raise SystemExit("--interval must be at least 10 seconds")
    while True:
        client = ShnasClient(args.server, username, password, args.totp,
                             args.insecure)
        client.login()
        run_sync(client, args.local,
                 remote_path(args.scope) if not args.scope.startswith("team:") else args.scope,
                 args.direction, args.delete, args.dry_run, args.remote_path)
        if not args.interval or args.once:
            break
        time.sleep(args.interval)


if __name__ == "__main__":
    try:
        main()
    except (SyncError, ValueError) as error:
        print(f"shNAS sync: {error}", file=sys.stderr)
        sys.exit(1)
