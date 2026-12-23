"""Tools shared by the parts of the storage pool agent (storage_pool_agent.py)."""
from __future__ import annotations

import json
import os
import re
import subprocess
from pathlib import Path
from typing import Any

DEFAULT_DATA_ROOT = Path(os.environ.get("SHNAS_DATA_ROOT", "/srv/shnas-data"))
DEFAULT_MOUNT_BASE = Path("/srv/shnas-pools")
# The key of an encrypted pool. The copy in the data folder is for the recovery kit, which the web
# page makes, and is where scripts/setup.py --recover puts the keys on a new server.
POOL_KEYS = Path("/etc/shnas/pool-keys")
SHARED_KEYS = DEFAULT_DATA_ROOT / ".shnas-pool-keys"
DEVICE_PATTERN = re.compile(r"^/dev/(sd[a-z]{1,2}[0-9]{0,3}|nvme[0-9]+n[0-9]+(p[0-9]+)?|vd[a-z]{1,2}[0-9]{0,3}|loop[0-9]{1,3})$")
ATTACH_PREFIX = "teams/"
ATTACH_ROOT = DEFAULT_DATA_ROOT


class Refused(Exception):
    """Raised when an intent must not be executed. Message becomes the detail."""


def run(argv: list[str], timeout: int = 600) -> tuple[int, str]:
    try:
        proc = subprocess.run(
            argv,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            timeout=timeout,
            env={**os.environ, "LC_ALL": "C"},
            check=False,
        )
    except FileNotFoundError:
        return 127, "tool-missing:" + argv[0]
    except subprocess.TimeoutExpired:
        return 124, "timeout:" + argv[0]
    except OSError as exc:
        return 1, "exec-failed:" + str(exc)
    return proc.returncode, (proc.stdout or "").strip()


def lsblk_tree() -> list[dict[str, Any]]:
    code, out = run(["lsblk", "-J", "-b", "-o", "NAME,PATH,SIZE,TYPE,MOUNTPOINT,FSTYPE,UUID,PKNAME,ROTA"], timeout=30)
    if code != 0:
        return []
    try:
        payload = json.loads(out)
    except json.JSONDecodeError:
        return []
    devices = payload.get("blockdevices")
    return devices if isinstance(devices, list) else []


def flatten(nodes: list[dict[str, Any]], parent: str | None = None) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    for node in nodes:
        if not isinstance(node, dict):
            continue
        node = dict(node)
        node["_parent"] = parent
        rows.append(node)
        children = node.get("children")
        if isinstance(children, list):
            rows.extend(flatten(children, node.get("path")))
    return rows


def managed_mount_prefixes() -> tuple[str, ...]:
    """Directories where this agent mounts arrays it created.

    Attach (r172) adds a second location: a pool is also mounted under the data
    root at teams/<name> so team folders can live on it. Listing only the pool
    base made fail-device report system-device for a healthy member, because
    lsblk shows the array members as parents of the mounted attach path. That is
    the same class of bug fixed in r171 for the pool base, reappearing at the
    attach path.
    """
    prefixes = [str(DEFAULT_MOUNT_BASE) + "/"]
    attach_base = Path(DEFAULT_DATA_ROOT) / "teams"
    prefixes.append(str(attach_base) + "/")
    return tuple(prefixes)


def root_backing_devices() -> set[str]:
    """Every device path the host itself depends on.

    Only mountpoints outside the shNAS-managed pool base count. A pool we built
    is mounted too, and walking its parent chain would mark its own members as
    system devices, which would make failing or replacing a disk impossible.
    That was a real bug: fail-device on a healthy member returned
    "system-device" because /dev/md0 was mounted and lsblk reports the members
    as its parents.

    The root filesystem, /boot, and anything else the operator mounted are still
    refused along their whole chain, because handing a parent disk to mdadm
    destroys its partitions.
    """
    protected: set[str] = set()
    rows = flatten(lsblk_tree())
    by_path = {row.get("path"): row for row in rows if row.get("path")}
    managed = managed_mount_prefixes()
    # lsblk shows only the first disk of a mounted Btrfs as mounted, and none of ZFS.
    host_btrfs = {row.get("uuid") for row in rows if row.get("fstype") == "btrfs" and row.get("mountpoint")
                  and not row["mountpoint"].startswith(managed)}
    for row in rows:
        mount = row.get("mountpoint")
        if not mount and (row.get("fstype") == "zfs_member" or row.get("fstype") == "btrfs" and row.get("uuid") in host_btrfs):
            mount = "part of a filesystem of this server"
        if not mount:
            continue
        # A pool this agent created is not part of the host's own storage.
        if mount == str(DEFAULT_MOUNT_BASE) or any(mount.startswith(prefix) for prefix in managed):
            continue
        path = row.get("path")
        if not path:
            continue
        protected.add(path)
        cursor = row
        seen: set[str] = set()
        while cursor is not None:
            parent_path = cursor.get("_parent")
            if not parent_path or parent_path in seen:
                break
            seen.add(parent_path)
            protected.add(parent_path)
            cursor = by_path.get(parent_path)
    return protected


def read_key(folder: Path, pool_id: str) -> str:
    try:
        with os.fdopen(os.open(folder / f"{pool_id}.key", os.O_RDONLY | os.O_NOFOLLOW), encoding="ascii") as handle:
            key = handle.read(65)
    except (OSError, UnicodeDecodeError):
        return ""
    return key if re.fullmatch(r"[0-9a-f]{64}", key) else ""


def write_key(folder: Path, pool_id: str, key: str, owner: tuple[int, int]) -> None:
    """Containers can write to the data folder, so nothing on the way may be a link they put there."""
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    home = os.open(folder, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        os.fchown(home, *owner)
        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
        with os.fdopen(os.open(f"{pool_id}.key", flags, 0o600, dir_fd=home), "w") as handle:
            os.fchown(handle.fileno(), *owner)
            handle.write(key)
            handle.flush()
            os.fsync(handle.fileno())
        os.fsync(home)
    finally:
        os.close(home)


def key_file(pool_id: str) -> Path:
    """The key of a pool, with both copies in place."""
    if not re.fullmatch(r"[A-Za-z0-9-]{1,64}", pool_id):
        raise Refused("pool-id-rejected")
    key = read_key(POOL_KEYS, pool_id)
    if not key:
        key = read_key(SHARED_KEYS, pool_id)
        if not key:
            raise Refused("pool-key-missing")
        (POOL_KEYS / f"{pool_id}.key").unlink(missing_ok=True)
        write_key(POOL_KEYS, pool_id, key, (0, 0))
    if read_key(SHARED_KEYS, pool_id) != key:
        about = os.stat(DEFAULT_DATA_ROOT)
        (SHARED_KEYS / f"{pool_id}.key").unlink(missing_ok=True)
        write_key(SHARED_KEYS, pool_id, key, (about.st_uid, about.st_gid))
    return POOL_KEYS / f"{pool_id}.key"


def require_device(path: str, protected: set[str], claims: dict[str, str], allow_claimed_by: str | None = None) -> None:
    if not DEVICE_PATTERN.match(path):
        raise Refused("device-name-rejected:" + path)
    if path in protected:
        raise Refused("system-device:" + path)
    if not Path(path).exists():
        raise Refused("device-missing:" + path)
    claimed = claims.get(path)
    if claimed and claimed != allow_claimed_by:
        raise Refused("device-claimed:" + path)


def host_data_root(requested: object) -> Path:
    """Resolve the data root as seen from the host.

    A container-local path such as /data is reported by the API but is not
    reachable here, so it is discarded in favour of the configured host path.
    Only an existing absolute directory is accepted.
    """
    candidate = str(requested or "").strip()
    if candidate:
        path = Path(candidate)
        if path.is_absolute() and path.is_dir() and path != Path("/data"):
            return path
    return Path(DEFAULT_DATA_ROOT)


def attach_target(data_root: Path, relative: str) -> Path:
    """Resolve an attach path under the data root, refusing anything that escapes.

    The API validates the path too, but this is the component that actually calls
    mount, so it re-derives the target instead of trusting the string. A symlink
    planted inside the data root must not be able to redirect a mount.
    """
    if not relative.startswith(ATTACH_PREFIX):
        raise Refused("attach-path-rejected:" + relative)
    name = relative[len(ATTACH_PREFIX):]
    if not name or "/" in name or name in (".", "..") or name.startswith("."):
        raise Refused("attach-path-rejected:" + relative)
    if not re.match(r"^[a-z0-9][a-z0-9_-]*$", name):
        raise Refused("attach-path-rejected:" + relative)
    base = data_root / "teams"
    target = base / name
    # Resolve without requiring existence, then confirm containment. A symlink at
    # teams/<name> pointing elsewhere would otherwise become the mount target.
    resolved_base = base.resolve() if base.exists() else base
    resolved_parent = target.parent.resolve() if target.parent.exists() else target.parent
    if resolved_parent != resolved_base:
        raise Refused("attach-path-escapes-data-root:" + str(target))
    if target.is_symlink():
        raise Refused("attach-path-is-symlink:" + str(target))
    return target


def write_fstab(change: Any) -> bool:
    """Rewrite /etc/fstab in one step, or leave it as it is. `change` gets and returns the lines."""
    path = Path("/etc/fstab")
    try:
        lines = path.read_text(encoding="utf-8").splitlines(keepends=True)
        wanted = change(list(lines))
        if wanted == lines:
            return True
        fresh = path.with_name(".fstab.shnas")
        with open(fresh, "w", encoding="utf-8") as handle:
            os.fchmod(handle.fileno(), path.stat().st_mode & 0o777)
            handle.write("".join(wanted))
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(fresh, path)
    except (OSError, UnicodeDecodeError):
        return False
    run(["systemctl", "daemon-reload"], timeout=60)
    return True


def mounted_at(line: str, target: Path) -> bool:
    fields = line.split()
    return len(fields) >= 2 and not fields[0].startswith("#") and fields[1] == str(target)


def in_fstab(target: Path) -> bool:
    try:
        return any(mounted_at(line, target) for line in Path("/etc/fstab").read_text(encoding="utf-8").splitlines())
    except (OSError, UnicodeDecodeError):
        return False


def persist_fstab(device: str, target: Path, filesystem: str) -> bool:
    """Record the mount in /etc/fstab so a reboot does not silently lose the pool.

    Without this the array reassembles on boot but nothing mounts it, and the API
    would serve an empty directory where a team folder used to be. That is worse
    than an obvious failure, so persistence is part of attaching rather than an
    optional extra.

    The filesystem is named by its UUID: /dev/md0 is /dev/md127 after a reboot. Containers do not see
    what is mounted after they started, so Docker waits for it, but no longer than a minute.
    """
    code, out = run(["blkid", "-o", "value", "-s", "UUID", device], timeout=30)
    source = "UUID=" + out.strip() if code == 0 and re.fullmatch(r"[0-9A-Fa-f-]{8,64}", out.strip()) else device
    options = "defaults,nofail,x-systemd.device-timeout=60s,x-systemd.before=docker.service"

    def change(lines: list[str]) -> list[str]:
        kept = [line for line in lines if not mounted_at(line, target)]
        if kept and not kept[-1].endswith("\n"):
            kept[-1] += "\n"
        return kept + [f"{source} {target} {filesystem} {options} 0 2\n"]

    return write_fstab(lambda lines: lines if [x.split()[0] for x in lines if mounted_at(x, target)] == [source] else change(lines))


def drop_fstab(target: Path) -> bool:
    return write_fstab(lambda lines: [line for line in lines if not mounted_at(line, target)])


def guard(target: Path, on: bool) -> None:
    """The bare folder under a mount takes no files: if the pool is not there, writing has to fail
    instead of filling the system disk. Not every filesystem can do this, and it is only a safeguard."""
    if target.is_dir() and not os.path.ismount(target):
        run(["chattr", "+i" if on else "-i", str(target)], timeout=20)


def block_size(device: str) -> int:
    code, out = run(["blockdev", "--getsize64", device], timeout=30)
    text = out.strip()
    return int(text) if code == 0 and text.isdigit() else 0
