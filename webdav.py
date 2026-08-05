#!/usr/bin/env python3
"""Private WebDAV endpoint; it must only be reached through a trusted HTTPS proxy."""
import base64, ctypes, errno, fcntl, hashlib, hmac, html, ipaddress, os, re, secrets, shutil, stat, struct, tempfile, threading, time, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from xml.etree import ElementTree as ET

import server

MAX_BODY = int(os.environ.get("NAS_DAV_MAX_BODY", str(1024 * 1024 * 1024)))
MAX_XML = int(os.environ.get("NAS_DAV_MAX_XML", "65536"))
MAX_DEPTH = 1
LOCK_TTL = min(3600, max(60, int(os.environ.get("NAS_DAV_LOCK_TTL", "600"))))
# Basic auth re-sends the password on every request, and one PBKDF2 verification
# costs ~84 ms. Caching the verified outcome for a short window turns a folder
# walk from seconds into tens of milliseconds without weakening the stored hash.
AUTH_CACHE_TTL = min(600, max(5, int(os.environ.get("NAS_DAV_AUTH_TTL", "120"))))
AUTH_CACHE_MAX = 512
_AUTH_CACHE = {}
_AUTH_LOCK = threading.Lock()
# A DAV lock is a row in SQLite, which Samba cannot see. Holding a real POSIX write
# lock alongside it makes the same lock visible to smbd, so the two protocols stop
# overwriting each other. The descriptor must stay open for the lock to persist.
_POSIX_LOCKS = {}
_POSIX_LOCK_GUARD = threading.Lock()
_POSIX_LOCK_MAX = max(16, int(os.environ.get("NAS_DAV_POSIX_LOCK_MAX", "512")))


def _posix_lock_layout(kind):
    return struct.pack("hhqqi", kind, os.SEEK_SET, 0, 0, 0)


def claim_posix_lock(token, path):
    """Take a POSIX write lock for a DAV token. Returns False if someone else holds one."""
    with _POSIX_LOCK_GUARD:
        if token in _POSIX_LOCKS:
            return True
        if len(_POSIX_LOCKS) >= _POSIX_LOCK_MAX:
            return True
        try:
            fd = os.open(path, os.O_RDWR | os.O_NOFOLLOW)
        except OSError:
            return True
        try:
            fcntl.fcntl(fd, getattr(fcntl, "F_OFD_SETLK", 37), _posix_lock_layout(fcntl.F_WRLCK))
        except OSError as error:
            os.close(fd)
            # EAGAIN/EACCES mean another process, most likely smbd, owns the file.
            return error.errno not in (errno.EAGAIN, errno.EACCES)
        except (ValueError, struct.error):
            os.close(fd)
            return True
        _POSIX_LOCKS[token] = fd
        return True


def release_posix_lock(token):
    with _POSIX_LOCK_GUARD:
        fd = _POSIX_LOCKS.pop(token, None)
    if fd is None:
        return False
    try:
        fcntl.fcntl(fd, getattr(fcntl, "F_OFD_SETLK", 37), _posix_lock_layout(fcntl.F_UNLCK))
    except (OSError, ValueError, struct.error):
        pass
    os.close(fd)
    return True


def _own_posix_lock(target_stat):
    """True when this process already holds the POSIX lock for a DAV token on this file.

    Identity is compared by device and inode rather than by path, so a rename or a
    second name for the same file cannot fool the check.
    """
    wanted = (target_stat.st_dev, target_stat.st_ino)
    with _POSIX_LOCK_GUARD:
        held = list(_POSIX_LOCKS.values())
    for fd in held:
        try:
            known = os.fstat(fd)
        except OSError:
            continue
        if (known.st_dev, known.st_ino) == wanted:
            return True
    return False


def release_all_posix_locks():
    with _POSIX_LOCK_GUARD:
        tokens = list(_POSIX_LOCKS)
    for token in tokens:
        release_posix_lock(token)


def _credential_key(username, password):
    """A keyed digest, so the cache never holds the password itself."""
    return hmac.new(server.SECRET, (username + "\0" + password).encode(), hashlib.sha256).digest()


def cached_authentication(username, password, now=None):
    now = time.time() if now is None else now
    key = _credential_key(username, password)
    with _AUTH_LOCK:
        entry = _AUTH_CACHE.get(key)
        if entry and entry[0] > now:
            return entry[1]
        if entry:
            del _AUTH_CACHE[key]
    return None


def remember_authentication(username, password, user_id, now=None):
    now = time.time() if now is None else now
    key = _credential_key(username, password)
    with _AUTH_LOCK:
        if len(_AUTH_CACHE) >= AUTH_CACHE_MAX:
            for stale in [k for k, v in _AUTH_CACHE.items() if v[0] <= now][:AUTH_CACHE_MAX // 2]:
                del _AUTH_CACHE[stale]
            if len(_AUTH_CACHE) >= AUTH_CACHE_MAX:
                _AUTH_CACHE.clear()
        _AUTH_CACHE[key] = (now + AUTH_CACHE_TTL, user_id)


def forget_authentications():
    with _AUTH_LOCK:
        _AUTH_CACHE.clear()
TRUSTED_PROXIES = tuple(ipaddress.ip_network(x.strip()) for x in os.environ.get("NAS_DAV_TRUSTED_PROXIES", "127.0.0.1/32,::1/128").split(",") if x.strip())
DAV_PREFIX = "/dav/"
# Dot-prefixed entries are implementation details in shNAS scopes.  The web file
# list and Samba already hide them; WebDAV must apply the same policy because a
# Windows client enumerates collections with PROPFIND rather than the web API.
CHUNK_SIZE = int(os.environ.get("NAS_DAV_CHUNK", str(1024 * 1024)))


def _is_private_component(value):
    value = str(value)
    return value not in ("", ".", "..") and value.startswith(".")


def _contains_private_component(raw):
    return any(_is_private_component(part) for part in str(raw).replace("\\", "/").split("/"))

def etag(path):
    s = path.stat()
    return '"%x-%x"' % (s.st_mtime_ns, s.st_size)

class PreconditionFailed(Exception):
    pass

def rename_exchange(left, right, directory_fd):
    # server owns the syscall fallback for libc builds without a renameat2 wrapper.
    rc, error = server._atomic_call(
        "renameat2", ctypes.c_int(directory_fd), os.fsencode(left),
        ctypes.c_int(directory_fd), os.fsencode(right), ctypes.c_uint(2))
    if rc == 0:
        return
    if rc is None or error in (errno.ENOSYS, errno.EINVAL, errno.EOPNOTSUPP):
        raise OSError(errno.ENOTSUP, "atomic-exchange-unsupported")
    raise OSError(error, os.strerror(error))


def rename_noreplace(left, right, left_directory_fd, right_directory_fd):
    """Atomically move a descriptor-bound entry without replacing its destination."""
    rc, error = server._atomic_call(
        "renameat2", ctypes.c_int(left_directory_fd), os.fsencode(left),
        ctypes.c_int(right_directory_fd), os.fsencode(right), ctypes.c_uint(1))
    if rc == 0:
        return
    if rc is None or error in (errno.ENOSYS, errno.EINVAL, errno.EOPNOTSUPP):
        raise OSError(errno.ENOTSUP, "atomic-noreplace-unsupported")
    if error == errno.EEXIST:
        raise FileExistsError(right)
    raise OSError(error, os.strerror(error))



def xml_escape(value):
    return html.escape(str(value), quote=True)


class DAVHandler(BaseHTTPRequestHandler):
    server_version = "shNAS-WebDAV"
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        return

    def _trusted_https(self):
        try:
            peer = ipaddress.ip_address(self.client_address[0])
        except ValueError:
            return False
        return any(peer in network for network in TRUSTED_PROXIES) and self.headers.get("X-Forwarded-Proto", "").lower() == "https"

    def _send(self, status, body=b"", headers=None):
        headers = headers or {}
        self.send_response(status)
        if "Content-Length" not in headers: self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        for key, value in headers.items(): self.send_header(key, value)
        self.end_headers()
        if self.command != "HEAD" and body: self.wfile.write(body)

    def _stream_file(self, status, path, headers):
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
        try:
            size = os.fstat(fd).st_size
            self.send_response(status)
            self.send_header("Content-Length", str(size))
            self.send_header("Connection", "close")
            for key, value in headers.items(): self.send_header(key, value)
            self.end_headers()
            if self.command == "HEAD":
                return
            with os.fdopen(fd, "rb") as source:
                fd = None
                while chunk := source.read(CHUNK_SIZE):
                    self.wfile.write(chunk)
        finally:
            if fd is not None:
                os.close(fd)

    def _private_temp(self, parent):
        directory_fd = os.dup(parent) if isinstance(parent, int) else os.open(
            parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            for _ in range(32):
                name = ".dav-" + secrets.token_hex(16)
                try:
                    fd = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=directory_fd)
                    return directory_fd, fd, name
                except FileExistsError:
                    continue
            raise OSError("temp-name-exhausted")
        except:
            os.close(directory_fd)
            raise
    @staticmethod
    def _smb_locked(fd):
        """Report whether another process holds a POSIX write lock on this file.

        Samba is configured with `posix locking = yes`, so an SMB client editing a
        file takes a real fcntl lock the kernel can report. Asking about it here is
        the only way the two protocols can see each other: the DAV lock table lives
        in SQLite, which Samba knows nothing about.
        """
        try:
            # F_OFD_GETLK reports the holder without claiming anything ourselves.
            layout = struct.pack("hhqqi", fcntl.F_WRLCK, os.SEEK_SET, 0, 0, 0)
            probe = fcntl.fcntl(fd, getattr(fcntl, "F_OFD_GETLK", 36), layout)
            kind = struct.unpack("hhqqi", probe)[0]
            return kind != fcntl.F_UNLCK
        except (OSError, ValueError, struct.error):
            # A filesystem or kernel without OFD locks simply reports nothing held,
            # which keeps WebDAV working rather than failing every write.
            return False

    @staticmethod
    def _stat_identity(value):
        return (value.st_dev, value.st_ino, value.st_size, value.st_mtime_ns, value.st_mode)

    @staticmethod
    def _etag_identity(value):
        return '"%x-%x"' % (value.st_mtime_ns, value.st_size)

    @staticmethod
    def _relative_parent(root_fd, relative):
        parts = relative.parts
        if not parts or any(part in ("", ".", "..") for part in parts):
            raise ValueError("invalid-relative-path")
        flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
        parent_fd = os.dup(root_fd)
        try:
            for component in parts[:-1]:
                child_fd = os.open(component, flags, dir_fd=parent_fd)
                os.close(parent_fd)
                parent_fd = child_fd
            return parent_fd, parts[-1]
        except:
            os.close(parent_fd)
            raise

    def _identity(self, path):
        try:
            value = path.lstat()
        except FileNotFoundError:
            return None
        if stat.S_ISLNK(value.st_mode):
            raise ValueError("symlink")
        return self._stat_identity(value)

    def _publish_existing(self, directory_fd, name, target_name, retained_fd, expected):
        if self._stat_identity(os.fstat(retained_fd)) != expected:
            raise PreconditionFailed()
        rename_exchange(name, target_name, directory_fd)
        displaced = self._stat_identity(os.stat(name, dir_fd=directory_fd, follow_symlinks=False))
        if displaced != expected:
            rename_exchange(name, target_name, directory_fd)
            raise PreconditionFailed()


    def _error(self, status): self._send(status)

    def _challenge(self):
        self._send(401, headers={"WWW-Authenticate": 'Basic realm="shNAS WebDAV", charset="UTF-8"',
                                 "MS-Author-Via": "DAV", "DAV": "1,2"})

    def _authenticate(self):
        if not self._trusted_https(): self._error(403); return None
        value = self.headers.get("Authorization", "")
        if not value.startswith("Basic "): self._challenge(); return None
        try:
            decoded = base64.b64decode(value[6:], validate=True).decode("utf-8")
            username, password = decoded.split(":", 1)
        except (ValueError, UnicodeError): self._challenge(); return None
        cached = cached_authentication(username, password)
        c = server.db()
        try:
            enabled = c.execute("SELECT enabled FROM feature_flags WHERE name='webdav'").fetchone()
            user = c.execute("SELECT * FROM users WHERE username=? AND state='active'", (username,)).fetchone()
            credential = [] if cached else (
                c.execute("SELECT verifier FROM dav_passwords WHERE owner_id=? AND revoked=0", (user["id"],)).fetchall()
                if user else [])
        finally: c.close()
        if not enabled or not enabled[0] or not user: self._challenge(); return None
        # State is re-read every request, so disabling an account takes effect at once
        # even while its verified credential is still cached.
        if server.is_guest(user): self._challenge(); return None
        if user["must_change_password"] or user["state"] != "active": self._challenge(); return None
        if cached is not None:
            if cached != user["id"]: self._challenge(); return None
            return user
        # One identity everywhere: the account password works here, and an optional
        # app password covers clients that cannot answer a second factor.
        accepted = server.verify_password(password, user["password_verifier"]) or any(
            server.verify_password(password, row["verifier"]) for row in credential)
        if not accepted: self._challenge(); return None
        remember_authentication(username, password, user["id"])
        return user

    def _resource(self, user, url=None):
        parsed = urllib.parse.urlsplit(url or self.path)
        if parsed.query or parsed.fragment: raise ValueError("invalid-url")
        path = urllib.parse.unquote(parsed.path)
        if not path.startswith(DAV_PREFIX): raise FileNotFoundError()
        rest = path[len(DAV_PREFIX):]
        scope, sep, name = rest.partition("/")
        # A team folder is addressed as /dav/team/<folder-id>/..., and
        # principal_root already refuses a folder this account cannot open.
        if scope == "home": root = server.principal_root(user, "home")
        elif scope == "shared": root = server.principal_root(user, "shared")
        elif scope == "team":
            folder, sep, name = name.partition("/")
            if not re.fullmatch(r"[0-9a-f-]{36}", folder or ""): raise FileNotFoundError()
            try: root = server.principal_root(user, "team:" + folder)
            except PermissionError: raise FileNotFoundError()
            scope = "team:" + folder
        else: raise FileNotFoundError()
        relative = name if sep else ""
        if _contains_private_component(relative):
            # Do not disclose whether an internal directory exists.  Returning
            # 404 also keeps clients from deleting or modifying it by URL.
            raise FileNotFoundError()
        return root, server.scoped_path(root, relative), scope

    def _destination(self, user):
        destination = self.headers.get("Destination", "")
        if not destination or len(destination) > 4096: raise ValueError("destination")
        parsed = urllib.parse.urlsplit(destination)
        host = self.headers.get("Host", "")
        if parsed.netloc and parsed.netloc.lower() != host.lower(): raise PermissionError("cross-authority")
        return self._resource(user, parsed.path)

    def _depth(self):
        depth = self.headers.get("Depth", "infinity").lower()
        if depth not in ("0", "1"): raise ValueError("depth")
        return int(depth)

    def _body(self, limit=MAX_BODY):
        if self.headers.get("Transfer-Encoding"):
            raise ValueError("chunked-not-supported")
        raw = self.headers.get("Content-Length")
        if raw is None: return b""
        if not raw.isdecimal() or int(raw) > limit: raise ValueError("length")
        return self.rfile.read(int(raw))

    def _if_match(self, target, include_descendants=False):
        condition = self.headers.get("If-Match")
        if condition and condition != "*" and (not target.exists() or condition != etag(target)): raise PreconditionFailed()
        if self.headers.get("If-None-Match") == "*" and target.exists(): raise PreconditionFailed()
        token = self.headers.get("Lock-Token", "").strip("<>").removeprefix("opaquelocktoken:")
        if_header = self.headers.get("If", "")
        found = re.search(r"<opaquelocktoken:([A-Za-z0-9_-]{20,128})>", if_header)
        token = token or (found.group(1) if found else "")
        path = str(target)
        c = server.db()
        try:
            now = int(time.time())
            lapsed = [row["token"] for row in
                      c.execute("SELECT token FROM dav_locks WHERE expires<=?", (now,)).fetchall()]
            c.execute("DELETE FROM dav_locks WHERE expires<=?", (now,))
            rows = c.execute("SELECT token,path FROM dav_locks WHERE expires>?", (now,)).fetchall()
            c.commit()
        finally: c.close()
        # A lapsed row must not leave its POSIX lock behind, or SMB would stay blocked.
        for stale in lapsed:
            release_posix_lock(stale)
        for row in rows:
            locked = row["path"]
            affected = path == locked or path.startswith(locked + os.sep)
            if include_descendants:
                affected = affected or locked.startswith(path + os.sep)
            if affected and token != row["token"]:
                raise PermissionError("locked")

    def do_OPTIONS(self):
        user = self._authenticate()
        if not user: return
        if self.path.startswith(DAV_PREFIX):
            try:
                self._resource(user)
            except FileNotFoundError:
                return self._error(404)
            except ValueError:
                return self._error(400)
        self._send(200, headers={"DAV": "1,2", "MS-Author-Via": "DAV",
                                 "Allow": "OPTIONS, PROPFIND, GET, HEAD, PUT, MKCOL, DELETE, MOVE, COPY, LOCK, UNLOCK"})

    def do_PROPFIND(self):
        user = self._authenticate()
        if not user: return
        try: root, target, scope = self._resource(user); depth = self._depth(); body = self._body(MAX_XML)
        except ValueError: return self._error(400)
        except FileNotFoundError: return self._error(404)
        if body:
            try: ET.fromstring(body)
            except ET.ParseError: return self._error(400)
        if not target.exists() or target.is_symlink(): return self._error(404)
        entries = [target] + ([p for p in target.iterdir() if not _is_private_component(p.name)]
                              if depth and target.is_dir() else [])
        responses = []
        for p in entries:
            href = DAV_PREFIX + scope.replace("team:", "team/", 1) + "/" + urllib.parse.quote(p.relative_to(root).as_posix())
            if p.is_dir(): href += "/"
            resource_type = "<D:collection/>" if p.is_dir() else ""
            length = "0" if p.is_dir() else str(p.stat().st_size)
            responses.append(f"<D:response><D:href>{xml_escape(href)}</D:href><D:propstat><D:prop><D:resourcetype>{resource_type}</D:resourcetype><D:getcontentlength>{length}</D:getcontentlength><D:getetag>{xml_escape(etag(p))}</D:getetag></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>")
        data = ('<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:">' + ''.join(responses) + '</D:multistatus>').encode()
        self._send(207, data, {"Content-Type": "application/xml; charset=utf-8"})

    def do_GET(self): self._get(False)
    def do_HEAD(self): self._get(True)
    def _get(self, head):
        user = self._authenticate()
        if not user: return
        try: _, target, _ = self._resource(user)
        except (ValueError, FileNotFoundError): return self._error(404)
        if not target.is_file() or target.is_symlink(): return self._error(404)
        headers = {"Content-Type": "application/octet-stream", "ETag": etag(target)}
        self._stream_file(200, target, headers)

    def do_PUT(self):
        user = self._authenticate()
        if not user: return
        reservation = None
        name = None
        directory_fd = None
        retained_fd = None
        published_fd = None
        root_fd = None
        parent_fd = None
        response_status = None
        try:
            root, target, scope = self._resource(user)
            self._if_match(target)
            raw = self.headers.get("Content-Length")
            if self.headers.get("Transfer-Encoding") or raw is None or not raw.isdecimal() or int(raw) > MAX_BODY:
                raise ValueError("length")
            length = int(raw)
            if target == root:
                raise ValueError()
            root_fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
            parent_fd, target_name = self._relative_parent(root_fd, target.relative_to(root))
            try:
                retained_fd = os.open(
                    target_name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
                    dir_fd=parent_fd)
            except FileNotFoundError:
                old_identity = None
            else:
                retained_stat = os.fstat(retained_fd)
                if not stat.S_ISREG(retained_stat.st_mode):
                    raise ValueError("non-file-target")
                # An SMB client with the file open for writing must not be
                # overwritten underneath itself. A lock this process took for the
                # caller's own DAV token is not a foreign holder, so it is skipped.
                if self._smb_locked(retained_fd) and not _own_posix_lock(retained_stat):
                    raise PermissionError("smb-locked")
                old_identity = self._stat_identity(retained_stat)
            old = old_identity is not None
            reservation = server.check_quota(server.quota_owner(user, scope), root, length) if scope != "shared" else None
            directory_fd, fd, name = self._private_temp(parent_fd)
            os.close(parent_fd)
            parent_fd = None
            written = 0
            with os.fdopen(fd, "wb") as out:
                while written < length:
                    chunk = self.rfile.read(min(CHUNK_SIZE, length - written))
                    if not chunk:
                        raise ValueError("truncated-body")
                    out.write(chunk)
                    written += len(chunk)
                out.flush()
                os.fsync(out.fileno())
            if old:
                self._publish_existing(directory_fd, name, target_name, retained_fd, old_identity)
            else:
                os.link(name, target_name, src_dir_fd=directory_fd, dst_dir_fd=directory_fd,
                        follow_symlinks=False)
            published_fd = os.open(target_name, os.O_RDONLY | os.O_NOFOLLOW,
                                   dir_fd=directory_fd)
            os.unlink(name, dir_fd=directory_fd)
            os.close(directory_fd)
            directory_fd = None
            name = None
        except PreconditionFailed:
            response_status = 412
        except FileExistsError:
            response_status = 412
        except FileNotFoundError:
            response_status = 404
        except OverflowError:
            response_status = 507
        except PermissionError:
            response_status = 423
        except (ValueError, OSError):
            response_status = 400
        finally:
            if name:
                try: os.unlink(name, dir_fd=directory_fd)
                except FileNotFoundError: pass
            if directory_fd is not None:
                os.close(directory_fd)
            if parent_fd is not None:
                os.close(parent_fd)
            if root_fd is not None:
                os.close(root_fd)
            if retained_fd is not None:
                os.close(retained_fd)
            server.release_quota(reservation)
        if response_status is not None:
            if published_fd is not None:
                os.close(published_fd)
            return self._error(response_status)
        try:
            self._send(204 if old else 201,
                       headers={"ETag": self._etag_identity(os.fstat(published_fd))})
        finally:
            os.close(published_fd)

    def do_MKCOL(self):
        user = self._authenticate()
        if not user: return
        try:
            root, target, _ = self._resource(user); self._body(MAX_XML)
            if target == root or target.exists() or not target.parent.is_dir(): raise ValueError()
            target.mkdir()
        except FileNotFoundError: return self._error(404)
        except FileExistsError: return self._error(405)
        except (ValueError, OSError): return self._error(409)
        self._send(201)

    def do_DELETE(self):
        user = self._authenticate()
        if not user: return
        try:
            root, target, _ = self._resource(user); self._if_match(target, include_descendants=True)
            if target == root or target.is_symlink() or not target.exists(): raise ValueError()
            shutil.rmtree(target) if target.is_dir() else target.unlink()
        except PreconditionFailed: return self._error(412)
        except FileNotFoundError: return self._error(404)
        except PermissionError: return self._error(423)
        except (ValueError, OSError): return self._error(404)
        self._send(204)

    def _copy_snapshot(self, source):
        """Open every source file before reserving quota, rejecting links and races."""
        snapshots = []
        files = []
        total = 0

        def record(path, relative):
            nonlocal total
            if any(_is_private_component(part) for part in relative.parts):
                raise ValueError("private-resource")
            before = path.lstat()
            if stat.S_ISLNK(before.st_mode):
                raise ValueError("symlink-copy-forbidden")
            if stat.S_ISDIR(before.st_mode):
                snapshots.append((path, relative, before))
                with os.scandir(path) as entries:
                    for entry in entries:
                        record(Path(entry.path), relative / entry.name)
                return
            if not stat.S_ISREG(before.st_mode):
                raise ValueError("unsupported-copy-source")
            fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
            try:
                opened = os.fstat(fd)
                if (opened.st_dev, opened.st_ino, opened.st_size, opened.st_mtime_ns, opened.st_ctime_ns) != (before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns, before.st_ctime_ns):
                    raise ValueError("source-mutated")
            except:
                os.close(fd)
                raise
            snapshots.append((path, relative, before))
            files.append((relative, fd, opened))
            total += opened.st_size

        try:
            record(source, Path("."))
        except:
            for _, fd, _ in files:
                os.close(fd)
            raise
        return snapshots, files, total

    def _copy_snapshot_to_stage(self, staging, snapshots, files):
        file_map = {relative: (fd, source_stat) for relative, fd, source_stat in files}
        payload = staging / "payload"
        root_stat = snapshots[0][2]
        if stat.S_ISDIR(root_stat.st_mode):
            payload.mkdir(mode=stat.S_IMODE(root_stat.st_mode))
            for _, relative, source_stat in snapshots[1:]:
                target = payload / relative
                if stat.S_ISDIR(source_stat.st_mode):
                    target.mkdir(mode=stat.S_IMODE(source_stat.st_mode))
                else:
                    fd, opened = file_map[relative]
                    with os.fdopen(os.dup(fd), "rb") as reader, target.open("xb") as writer:
                        shutil.copyfileobj(reader, writer, CHUNK_SIZE)
                        writer.flush()
                        os.fsync(writer.fileno())
                    os.chmod(target, stat.S_IMODE(opened.st_mode))
        else:
            _, fd, opened = files[0]
            with os.fdopen(os.dup(fd), "rb") as reader, payload.open("xb") as writer:
                shutil.copyfileobj(reader, writer, CHUNK_SIZE)
                writer.flush()
                os.fsync(writer.fileno())
            os.chmod(payload, stat.S_IMODE(opened.st_mode))
        return payload

    def _verify_copy_snapshot(self, snapshots, files):
        for path, _, expected in snapshots:
            current = path.lstat()
            if (current.st_dev, current.st_ino, current.st_size, current.st_mtime_ns, current.st_ctime_ns) != (expected.st_dev, expected.st_ino, expected.st_size, expected.st_mtime_ns, expected.st_ctime_ns):
                raise ValueError("source-mutated")
        for _, fd, expected in files:
            current = os.fstat(fd)
            if (current.st_dev, current.st_ino, current.st_size, current.st_mtime_ns, current.st_ctime_ns) != (expected.st_dev, expected.st_ino, expected.st_size, expected.st_mtime_ns, expected.st_ctime_ns):
                raise ValueError("source-mutated")

    def _close_copy_snapshot(self, files):
        for _, fd, _ in files:
            os.close(fd)

    def _copy_move(self, move):
        user = self._authenticate()
        if not user: return
        reservation = None
        staged = None
        files = []
        response_status = 201
        try:
            root, source, scope = self._resource(user)
            droot, destination, dscope = self._destination(user)
            if self.headers.get("Depth", "infinity").lower() != "infinity":
                raise ValueError("depth")
            self._if_match(source, include_descendants=True)
            self._if_match(destination, include_descendants=True)
            if root != droot or source == root or source.is_symlink() or not source.exists() or destination.exists() or not destination.parent.is_dir():
                raise ValueError()
            if source.is_dir() and destination.is_relative_to(source):
                raise ValueError()
            if move:
                root_fd = source_parent_fd = destination_parent_fd = source_fd = None
                try:
                    root_fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
                    source_parent_fd, source_name = self._relative_parent(
                        root_fd, source.relative_to(root))
                    source_fd = os.open(
                        source_name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
                        dir_fd=source_parent_fd)
                    source_identity = self._stat_identity(os.fstat(source_fd))
                    destination_parent_fd, destination_name = self._relative_parent(
                        root_fd, destination.relative_to(root))
                    try:
                        os.stat(destination_name, dir_fd=destination_parent_fd,
                                follow_symlinks=False)
                    except FileNotFoundError:
                        pass
                    else:
                        raise FileExistsError()
                    if self._stat_identity(os.stat(
                            source_name, dir_fd=source_parent_fd,
                            follow_symlinks=False)) != source_identity:
                        raise PreconditionFailed()
                    rename_noreplace(source_name, destination_name, source_parent_fd,
                                     destination_parent_fd)
                finally:
                    if source_fd is not None:
                        os.close(source_fd)
                    if destination_parent_fd is not None:
                        os.close(destination_parent_fd)
                    if source_parent_fd is not None:
                        os.close(source_parent_fd)
                    if root_fd is not None:
                        os.close(root_fd)
            else:
                snapshots, files, size = self._copy_snapshot(source)
                if dscope != "shared":
                    reservation = server.check_quota(server.quota_owner(user, dscope), droot, size)
                staged = Path(tempfile.mkdtemp(prefix=".dav-copy-", dir=destination.parent))
                payload = self._copy_snapshot_to_stage(staged, snapshots, files)
                self._verify_copy_snapshot(snapshots, files)
                server.copy_noreplace(payload, destination)
        except PreconditionFailed:
            response_status = 412
        except FileNotFoundError:
            response_status = 404
        except OverflowError:
            response_status = 507
        except PermissionError as error:
            response_status = 403 if str(error) == "cross-authority" else 423
        except (ValueError, OSError):
            response_status = 409
        finally:
            try:
                self._close_copy_snapshot(files)
                if staged:
                    shutil.rmtree(staged)
            finally:
                server.release_quota(reservation)
        self._send(response_status) if response_status == 201 else self._error(response_status)

    def do_MOVE(self):
        self._copy_move(True)

    def do_COPY(self):
        self._copy_move(False)

    def do_LOCK(self):
        user = self._authenticate()
        if not user: return
        try:
            root, target, _ = self._resource(user)
            payload = self._body(MAX_XML)
            if payload:
                ET.fromstring(payload)
            if target.is_symlink():
                raise ValueError()
            # RFC 4918 null lock: Windows locks a file it is about to create, so an
            # absent target becomes an empty placeholder answered with 201.
            created = False
            if not target.exists():
                if target == root or not target.parent.is_dir() or target.parent.is_symlink():
                    raise ValueError()
                fd = os.open(target, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o660)
                os.close(fd)
                created = True
            supplied = self.headers.get("Lock-Token", "").strip("<>").removeprefix("opaquelocktoken:")
            if not supplied:
                found = re.search(r"<opaquelocktoken:([A-Za-z0-9_-]{20,128})>", self.headers.get("If", ""))
                supplied = found.group(1) if found else ""
            if supplied and not re.fullmatch(r"[A-Za-z0-9_-]{20,128}", supplied):
                raise ValueError()
            now = int(time.time())
            c = server.db()
            try:
                c.execute("BEGIN IMMEDIATE")
                c.execute("DELETE FROM dav_locks WHERE expires<=?", (now,))
                row = c.execute("SELECT token,owner_id FROM dav_locks WHERE path=?", (str(target),)).fetchone()
                if row:
                    if row["owner_id"] != user["id"] or supplied != row["token"]:
                        raise PermissionError("locked")
                    token = row["token"]
                    c.execute("UPDATE dav_locks SET expires=?,etag=? WHERE token=?", (now + LOCK_TTL, etag(target), token))
                else:
                    if supplied:
                        raise PermissionError("stale-token")
                    token = secrets.token_urlsafe(32)
                    # Refuse the DAV lock outright if smbd already holds the file.
                    if not claim_posix_lock(token, target):
                        raise PermissionError("smb-locked")
                    c.execute("INSERT INTO dav_locks(token,owner_id,path,etag,expires,created) VALUES(?,?,?,?,?,?)", (token,user['id'],str(target),etag(target),now+LOCK_TTL,now))
                c.commit()
            except:
                c.rollback()
                raise
            finally:
                c.close()
        except FileNotFoundError:
            self._discard_null_lock(locals().get('created'), locals().get('target'))
            return self._error(404)
        except (ValueError, ET.ParseError):
            self._discard_null_lock(locals().get('created'), locals().get('target'))
            return self._error(400)
        except (PermissionError, OSError):
            self._discard_null_lock(locals().get('created'), locals().get('target'))
            return self._error(423)
        data = f'<?xml version="1.0" encoding="utf-8"?><D:prop xmlns:D="DAV:"><D:lockdiscovery><D:activelock><D:locktoken><D:href>opaquelocktoken:{token}</D:href></D:locktoken></D:activelock></D:lockdiscovery></D:prop>'.encode()
        # 201 tells the client the lock brought a new resource into existence.
        self._send(201 if created else 200, data,
                   {"Lock-Token": f"<opaquelocktoken:{token}>", "Content-Type":"application/xml; charset=utf-8"})

    def _discard_null_lock(self, created, target):
        """Remove a placeholder created for a lock that then failed."""
        if not created or target is None: return
        try: os.unlink(target)
        except OSError: pass

    def do_UNLOCK(self):
        user = self._authenticate()
        if not user: return
        token = self.headers.get("Lock-Token", "").strip("<>").removeprefix("opaquelocktoken:")
        if not re.fullmatch(r"[A-Za-z0-9_-]{20,128}", token): return self._error(400)
        c = server.db()
        try:
            row = c.execute("SELECT owner_id FROM dav_locks WHERE token=?", (token,)).fetchone()
            if not row or row['owner_id'] != user['id']: return self._error(409)
            c.execute("DELETE FROM dav_locks WHERE token=?", (token,)); c.commit()
        finally: c.close()
        release_posix_lock(token)
        self._send(204)


def main():
    server.initialize()
    host = os.environ.get("NAS_DAV_HOST", "127.0.0.1")
    ThreadingHTTPServer((host, int(os.environ.get("NAS_DAV_PORT", "8081"))), DAVHandler).serve_forever()

if __name__ == "__main__": main()
