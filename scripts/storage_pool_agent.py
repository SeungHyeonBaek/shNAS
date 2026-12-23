#!/usr/bin/env python3
"""Host-side storage pool agent for shNAS.

The shNAS API containers are unprivileged and have no block devices mapped, so
they cannot run mdadm. This agent is the only component that does. It reads
pending intents from the shNAS database, executes the small fixed set of
operations it understands, and writes the outcome back.

Design constraints that matter:

* The agent never accepts a command string. It accepts an operation name from a
  closed allowlist plus structured arguments, and builds the argv itself.
* Devices are re-validated here even though the API validated them, because the
  API's view is a snapshot. Between recording an intent and executing it a disk
  could have been mounted.
* The root filesystem's backing devices are refused unconditionally. This check
  is duplicated on purpose: a bug in the API must not be able to wipe the host.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import secrets
import shutil
import sqlite3
import subprocess
import sys
import time
from pathlib import Path
from typing import Any

VERSION = 1
DEFAULT_DATA_ROOT = Path(os.environ.get("SHNAS_DATA_ROOT", "/srv/shnas-data"))
DEFAULT_DB = DEFAULT_DATA_ROOT / ".shnas.db"
DEFAULT_INVENTORY = DEFAULT_DATA_ROOT / ".storage-health/device-inventory.json"
DEFAULT_MOUNT_BASE = Path("/srv/shnas-pools")
# The key of an encrypted pool. The copy in the data folder is for the recovery kit, which the web
# page makes, and is where scripts/setup.py --recover puts the keys on a new server.
POOL_KEYS = Path("/etc/shnas/pool-keys")
SHARED_KEYS = DEFAULT_DATA_ROOT / ".shnas-pool-keys"

LEVEL_MIN_DEVICES = {
    "linear": 2,
    "raid0": 2,
    "raid1": 2,
    "raid5": 3,
    "raid6": 4,
    "raid10": 4,
}
ALLOWED_OPERATIONS = {"create", "add-spare", "fail-device", "remove-device", "scrub", "delete", "attach", "detach", "grow"}
ALLOWED_FILESYSTEMS = {"ext4", "xfs", "btrfs"}
DEVICE_PATTERN = re.compile(r"^/dev/(sd[a-z]{1,2}[0-9]{0,3}|nvme[0-9]+n[0-9]+(p[0-9]+)?|vd[a-z]{1,2}[0-9]{0,3}|loop[0-9]{1,3})$")
POOL_NAME_PATTERN = re.compile(r"^[a-z0-9][a-z0-9_-]{0,31}$")
MD_PATTERN = re.compile(r"^/dev/md[0-9]{1,3}$")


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
    code, out = run(["lsblk", "-J", "-b", "-o", "NAME,PATH,SIZE,TYPE,MOUNTPOINT,FSTYPE,PKNAME,ROTA"], timeout=30)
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
    for row in rows:
        mount = row.get("mountpoint")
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


def md_members() -> dict[str, str]:
    """Map member device path -> md array path, from /proc/mdstat."""
    return {member: array for array, roles in member_roles().items() for member in roles}


def inventory(pool_claims: dict[str, str]) -> list[dict[str, Any]]:
    """Candidate devices, with an explicit reason when one is not eligible."""
    protected = root_backing_devices()
    members = md_members()
    rows: list[dict[str, Any]] = []
    for row in flatten(lsblk_tree()):
        kind = row.get("type")
        if kind not in ("disk", "part", "loop"):
            continue
        path = row.get("path")
        if not path or not DEVICE_PATTERN.match(path):
            continue
        size = row.get("size")
        size = int(size) if isinstance(size, int) else 0
        has_children = bool(row.get("children"))
        system = path in protected
        in_use = bool(row.get("mountpoint")) or path in members or has_children
        reasons = []
        if system:
            reasons.append("system-device")
        if row.get("mountpoint"):
            reasons.append("mounted")
        if path in members:
            reasons.append("raid-member")
        if has_children:
            reasons.append("has-partitions")
        if size == 0:
            reasons.append("zero-size")
        rows.append({
            "name": path,
            "size_bytes": size,
            "type": kind,
            "filesystem": row.get("fstype") or "",
            "rotational": bool(row.get("rota")),
            "system": system,
            "in_use": in_use,
            "pool_id": pool_claims.get(path),
            "array": members.get(path),
            "ineligible_reasons": reasons,
            "eligible": not system and not in_use and size > 0 and path not in pool_claims,
        })
    rows.sort(key=lambda r: r["name"])
    return rows


def write_json_atomic(path: Path, payload: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(json.dumps(payload, separators=(",", ":")), encoding="utf-8")
    os.replace(tmp, path)


def open_db(db: Path) -> sqlite3.Connection:
    conn = sqlite3.connect(str(db), timeout=30)
    conn.row_factory = sqlite3.Row
    conn.execute("PRAGMA busy_timeout=30000")
    conn.execute("PRAGMA foreign_keys=ON")
    return conn


def pool_claims(conn: sqlite3.Connection) -> dict[str, str]:
    try:
        rows = conn.execute(
            "SELECT device, pool_id FROM storage_pool_members WHERE role != 'failed'"
        ).fetchall()
    except sqlite3.Error:
        return {}
    return {row["device"]: row["pool_id"] for row in rows}


def volume_of(pool: sqlite3.Row | None, array: str) -> str:
    """Where the filesystem of a pool is: on the array, or in the opened volume of an encrypted one."""
    if pool is not None and "encrypted" in pool.keys() and pool["encrypted"]:
        return "/dev/mapper/shnas-" + pool["name"]
    return array


def pool_row(conn: sqlite3.Connection, intent: sqlite3.Row) -> sqlite3.Row | None:
    return conn.execute("SELECT * FROM storage_pools WHERE id=?", (intent["pool_id"],)).fetchone()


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


def open_volume(pool_id: str, name: str, array: str) -> str:
    volume = "/dev/mapper/shnas-" + name
    key = key_file(pool_id)
    if not Path(volume).exists():
        code, out = run(["cryptsetup", "open", "--type", "luks2", "--key-file", str(key), array, "shnas-" + name], timeout=180)
        if code != 0:
            raise Refused("pool-unlock-failed:" + out[-500:])
    return volume


def close_volume(name: str) -> None:
    if Path("/dev/mapper/shnas-" + name).exists():
        code, out = run(["cryptsetup", "close", "shnas-" + name], timeout=180)
        if code != 0:
            raise Refused("pool-lock-failed:" + out[-500:])


def next_md_device() -> str:
    used = set()
    for name in Path("/dev").glob("md*"):
        match = re.match(r"^md([0-9]+)$", name.name)
        if match:
            used.add(int(match.group(1)))
    for index in range(0, 128):
        if index not in used:
            return "/dev/md" + str(index)
    raise Refused("no-free-md-device")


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


def op_create(conn: sqlite3.Connection, intent: sqlite3.Row, payload: dict[str, Any], dry_run: bool) -> dict[str, Any]:
    name = str(payload.get("name") or "")
    level = str(payload.get("level") or "")
    devices = payload.get("devices")
    filesystem = str(payload.get("filesystem") or "ext4")
    encrypted = payload.get("encrypted") is True
    if not POOL_NAME_PATTERN.match(name):
        raise Refused("pool-name-rejected")
    if level not in LEVEL_MIN_DEVICES:
        raise Refused("level-rejected:" + level)
    if filesystem not in ALLOWED_FILESYSTEMS:
        raise Refused("filesystem-rejected:" + filesystem)
    if not isinstance(devices, list) or not devices:
        raise Refused("devices-required")
    devices = [str(d) for d in devices]
    if len(set(devices)) != len(devices):
        raise Refused("duplicate-device")
    if len(devices) < LEVEL_MIN_DEVICES[level]:
        raise Refused("too-few-devices")
    if level == "raid10" and len(devices) % 2 != 0:
        raise Refused("odd-members")

    protected = root_backing_devices()
    claims = pool_claims(conn)
    for device in devices:
        require_device(device, protected, claims)
        # A device with a filesystem or partitions is refused here even though
        # the API also checks: the window between record and execute is real.
        code, out = run(["lsblk", "-n", "-o", "MOUNTPOINT", device], timeout=20)
        if code == 0 and out.strip():
            raise Refused("device-mounted:" + device)

    md = next_md_device()
    mount_point = str(DEFAULT_MOUNT_BASE / name)
    steps: list[dict[str, Any]] = []

    if dry_run:
        return {
            "dry_run": True,
            "device": md,
            "mount_point": mount_point,
            "argv": ["mdadm", "--create", md, "--level=" + level, "--raid-devices=" + str(len(devices)), *devices],
        }

    argv = [
        "mdadm", "--create", md,
        "--level=" + level,
        "--raid-devices=" + str(len(devices)),
        "--metadata=1.2",
        "--homehost=shnas",
        "--name=" + name,
        "--run",
        *devices,
    ]
    code, out = run(argv, timeout=1800)
    steps.append({"step": "mdadm-create", "code": code, "output": out[-2000:]})
    if code != 0:
        raise Refused("mdadm-create-failed:" + out[-500:])
    try:
        steps += fill_array(str(intent["pool_id"]), name, md, mount_point, filesystem, encrypted)
    except (Refused, OSError):
        # Leave the disks free, so that it can be tried again.
        close_volume(name)
        if run(["mdadm", "--stop", md], timeout=300)[0] == 0:
            run(["mdadm", "--zero-superblock", *devices], timeout=300)
        raise
    return {"device": md, "mount_point": mount_point, "filesystem": filesystem, "steps": steps}


def fill_array(pool_id: str, name: str, md: str, mount_point: str, filesystem: str, encrypted: bool) -> list[dict[str, Any]]:
    """Encryption if wanted, a filesystem and the first mount, on a new array."""
    steps: list[dict[str, Any]] = []
    volume = md
    if encrypted:
        # The key is on the disk of this server before anything depends on it.
        if not read_key(POOL_KEYS, pool_id):
            write_key(POOL_KEYS, pool_id, secrets.token_hex(32), (0, 0))
        # A random key cannot be guessed, so nothing is gained by making each try slow.
        code, out = run(["cryptsetup", "luksFormat", "--batch-mode", "--type", "luks2", "--pbkdf", "pbkdf2",
                         "--pbkdf-force-iterations", "1000", "--key-file", str(key_file(pool_id)), md], timeout=600)
        steps.append({"step": "encrypt", "code": code, "output": out[-2000:]})
        if code != 0:
            raise Refused("encrypt-failed:" + out[-500:])
        volume = open_volume(pool_id, name, md)
    mkfs = {"ext4": ["mkfs.ext4", "-F", "-m", "1", volume],
            "xfs": ["mkfs.xfs", "-f", volume],
            "btrfs": ["mkfs.btrfs", "-f", volume]}[filesystem]
    code, out = run(mkfs, timeout=1800)
    steps.append({"step": "mkfs", "code": code, "output": out[-2000:]})
    if code != 0:
        raise Refused("mkfs-failed:" + out[-500:])

    Path(mount_point).mkdir(parents=True, exist_ok=True)
    code, out = run(["mount", volume, mount_point], timeout=120)
    steps.append({"step": "mount", "code": code, "output": out[-2000:]})
    if code != 0:
        raise Refused("mount-failed:" + out[-500:])
    return steps


def op_member_change(conn: sqlite3.Connection, intent: sqlite3.Row, payload: dict[str, Any], operation: str, dry_run: bool) -> dict[str, Any]:
    array = str(payload.get("array") or "")
    device = str(payload.get("device") or "")
    if not MD_PATTERN.match(array):
        raise Refused("array-name-rejected:" + array)
    if not Path(array).exists():
        raise Refused("array-missing:" + array)
    protected = root_backing_devices()
    claims = pool_claims(conn)
    pool_id = intent["pool_id"] if "pool_id" in intent.keys() else None

    if operation == "add-spare":
        require_device(device, protected, claims)
        argv = ["mdadm", "--manage", array, "--add", device]
    elif operation == "fail-device":
        if not DEVICE_PATTERN.match(device):
            raise Refused("device-name-rejected:" + device)
        if device in protected:
            raise Refused("system-device:" + device)
        argv = ["mdadm", "--manage", array, "--fail", device]
    elif operation == "remove-device":
        if not DEVICE_PATTERN.match(device):
            raise Refused("device-name-rejected:" + device)
        if device in protected:
            raise Refused("system-device:" + device)
        argv = ["mdadm", "--manage", array, "--remove", device]
    else:
        raise Refused("operation-rejected:" + operation)

    if dry_run:
        return {"dry_run": True, "argv": argv}
    code, out = run(argv, timeout=600)
    if code != 0:
        raise Refused(operation + "-failed:" + out[-500:])
    return {"array": array, "device": device, "output": out[-2000:]}


def op_scrub(payload: dict[str, Any], dry_run: bool) -> dict[str, Any]:
    array = str(payload.get("array") or "")
    if not MD_PATTERN.match(array):
        raise Refused("array-name-rejected:" + array)
    sync_action = Path("/sys/block") / array.rsplit("/", 1)[-1] / "md" / "sync_action"
    if not sync_action.exists():
        raise Refused("array-missing:" + array)
    if dry_run:
        return {"dry_run": True, "write": str(sync_action), "value": "check"}
    try:
        sync_action.write_text("check\n", encoding="utf-8")
    except OSError as exc:
        raise Refused("scrub-failed:" + str(exc)) from exc
    return {"array": array, "action": "check"}


def op_delete(conn: sqlite3.Connection, intent: sqlite3.Row, payload: dict[str, Any], dry_run: bool) -> dict[str, Any]:
    """Tear down an array. Destructive, so the API requires name confirmation
    before recording this intent and we re-check that the array is not the root."""
    array = str(payload.get("array") or "")
    mount_point = str(payload.get("mount_point") or "")
    wipe = bool(payload.get("wipe"))
    if not MD_PATTERN.match(array):
        raise Refused("array-name-rejected:" + array)
    protected = root_backing_devices()
    if array in protected:
        raise Refused("system-device:" + array)
    if mount_point:
        if not mount_point.startswith(str(DEFAULT_MOUNT_BASE) + "/"):
            raise Refused("mount-point-rejected:" + mount_point)
    members = [d for d, a in md_members().items() if a == array]
    if dry_run:
        return {"dry_run": True, "array": array, "members": members, "wipe": wipe}
    steps = []
    if mount_point and os.path.ismount(mount_point):
        code, out = run(["umount", mount_point], timeout=300)
        steps.append({"step": "umount", "code": code, "output": out[-1000:]})
        if code != 0:
            raise Refused("umount-failed:" + out[-500:])
    pool = pool_row(conn, intent)
    encrypted = volume_of(pool, array) != array
    if encrypted:
        close_volume(pool["name"])
        if wipe:
            # Without its key slots the data cannot be read again, not even with the recovery kit.
            code, out = run(["cryptsetup", "erase", "--batch-mode", array], timeout=300)
            steps.append({"step": "erase-keys", "code": code, "output": out[-500:]})
    code, out = run(["mdadm", "--stop", array], timeout=300)
    steps.append({"step": "mdadm-stop", "code": code, "output": out[-1000:]})
    if code != 0:
        raise Refused("mdadm-stop-failed:" + out[-500:])
    if wipe:
        for member in members:
            if member in protected:
                continue
            code, out = run(["wipefs", "-a", member], timeout=300)
            steps.append({"step": "wipefs", "device": member, "code": code, "output": out[-500:]})
        if encrypted:
            for folder in (POOL_KEYS, SHARED_KEYS):
                (folder / f"{pool['id']}.key").unlink(missing_ok=True)
    return {"array": array, "members": members, "steps": steps}


ATTACH_PREFIX = "teams/"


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


def container_visible(target: Path) -> bool:
    """Whether the running API containers can see a mount at this path.

    The data root is bind-mounted into the containers with rprivate propagation,
    so a mount created on the host after a container started does not appear
    inside it. Writing a marker on the host and reading it back through a running
    container is the only reliable check; comparing mount tables would not catch
    the propagation boundary.
    """
    marker = target / ".shnas-attach-probe"
    token = secrets.token_hex(16)
    try:
        marker.write_text(token, encoding="utf-8")
    except OSError:
        return False
    try:
        code, out = run([
            "docker", "exec", "shnas-web", "sh", "-c",
            "cat /data/" + ATTACH_PREFIX + target.name + "/.shnas-attach-probe 2>/dev/null",
        ], timeout=30)
        return code == 0 and out.strip() == token
    finally:
        try:
            marker.unlink()
        except OSError:
            pass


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


def op_attach(conn: sqlite3.Connection, intent: sqlite3.Row, payload: dict[str, Any], dry_run: bool) -> dict[str, Any]:
    """Mount a pool under the data root so it can hold served data."""
    array = str(payload.get("array") or "")
    relative = str(payload.get("attach_path") or "")
    filesystem = str(payload.get("filesystem") or "ext4")
    # The API runs in a container where the data root is /data, which does not
    # exist on the host. Its value is therefore advisory only: the agent resolves
    # the host path itself and ignores a container-local one. Trusting the
    # payload here made every attach fail with data-root-missing:/data.
    data_root = host_data_root(payload.get("data_root"))
    if not MD_PATTERN.match(array):
        raise Refused("array-name-rejected:" + array)
    if not Path(array).exists():
        raise Refused("array-missing:" + array)
    if filesystem not in ALLOWED_FILESYSTEMS:
        raise Refused("filesystem-rejected:" + filesystem)
    if not data_root.is_dir():
        raise Refused("data-root-missing:" + str(data_root))
    target = attach_target(data_root, relative)

    # Refuse to mount over a directory that already holds files: doing so hides
    # them, and the operator would see an empty folder with no explanation.
    if target.exists() and not os.path.ismount(target):
        try:
            existing = [entry for entry in target.iterdir() if entry.name != "lost+found"]
        except OSError as exc:
            raise Refused("attach-target-unreadable:" + str(exc)) from exc
        if existing:
            raise Refused("attach-target-not-empty:" + str(target))

    volume = volume_of(pool_row(conn, intent), array)
    if dry_run:
        return {"dry_run": True, "target": str(target), "argv": ["mount", volume, str(target)]}

    if os.path.ismount(target):
        steps = [{"step": "mount", "code": 0, "output": "already-mounted"}]
    else:
        target.mkdir(parents=True, exist_ok=True)
        guard(target, True)
        code, out = run(["mount", volume, str(target)], timeout=180)
        steps = [{"step": "mount", "code": code, "output": out[-1000:]}]
        if code != 0:
            guard(target, False)
            raise Refused("attach-mount-failed:" + out[-500:])

    # The API runs as a non-root user inside the container, so a freshly formatted
    # array would be unwritable. Match the ownership the data root already uses
    # rather than guessing a uid.
    try:
        reference = os.stat(data_root / "teams") if (data_root / "teams").exists() else os.stat(data_root)
        os.chown(target, reference.st_uid, reference.st_gid)
        os.chmod(target, 0o2770)
        steps.append({"step": "chown", "code": 0, "output": f"{reference.st_uid}:{reference.st_gid}"})
    except OSError as exc:
        raise Refused("attach-chown-failed:" + str(exc)) from exc

    persisted = persist_fstab(volume, target, filesystem)
    steps.append({"step": "fstab", "code": 0 if persisted else 1, "output": "persisted" if persisted else "not-persisted"})

    visible = container_visible(target)
    steps.append({"step": "visibility", "code": 0, "output": "visible" if visible else "awaiting-restart"})

    state = "visible" if visible else "awaiting-restart"
    return {
        "target": str(target),
        "attach_path": relative,
        "attach_state": state,
        "persisted": persisted,
        "steps": steps,
    }


def op_detach(conn: sqlite3.Connection, intent: sqlite3.Row, payload: dict[str, Any], dry_run: bool) -> dict[str, Any]:
    """Unmount a pool from the data root. The API refuses this while team folders
    still reference the pool, so reaching here means nothing depends on it."""
    relative = str(payload.get("attach_path") or "")
    # The API runs in a container where the data root is /data, which does not
    # exist on the host. Its value is therefore advisory only: the agent resolves
    # the host path itself and ignores a container-local one. Trusting the
    # payload here made every attach fail with data-root-missing:/data.
    data_root = host_data_root(payload.get("data_root"))
    target = attach_target(data_root, relative)
    if dry_run:
        return {"dry_run": True, "target": str(target)}
    steps = []
    if os.path.ismount(target):
        code, out = run(["umount", str(target)], timeout=180)
        steps.append({"step": "umount", "code": code, "output": out[-1000:]})
        if code != 0:
            raise Refused("detach-umount-failed:" + out[-500:])
    guard(target, False)
    dropped = drop_fstab(target)
    steps.append({"step": "fstab", "code": 0 if dropped else 1, "output": "removed" if dropped else "not-removed"})
    try:
        if target.exists() and not os.path.ismount(target) and not any(target.iterdir()):
            target.rmdir()
            steps.append({"step": "rmdir", "code": 0, "output": str(target)})
    except OSError:
        pass
    return {"target": str(target), "attach_state": "detached", "steps": steps}


def refresh_attach_visibility(conn: sqlite3.Connection) -> int:
    """Re-probe attached pools and update whether the containers can see them.

    A pool stuck in awaiting-restart becomes visible the moment the containers are
    recreated, and the operator should not have to click anything for the UI to
    notice. Equally, a pool that stops being visible must not keep claiming it is.
    """
    try:
        rows = conn.execute(
            "SELECT id, attach_path, attach_state, filesystem, device FROM storage_pools "
            "WHERE attach_state IN ('visible','awaiting-restart') AND attach_path != ''"
        ).fetchall()
    except sqlite3.Error:
        return 0
    changed = 0
    now = int(time.time())
    for row in rows:
        try:
            target = attach_target(Path(DEFAULT_DATA_ROOT), row["attach_path"])
        except Refused:
            continue
        if not os.path.ismount(target):
            # The mount vanished: a reboot without persistence, or a manual umount.
            if row["attach_state"] != "failed":
                conn.execute("UPDATE storage_pools SET attach_state='failed', attach_checked=? WHERE id=?", (now, row["id"]))
                changed += 1
            continue
        wanted = "visible" if container_visible(target) else "awaiting-restart"
        if wanted != row["attach_state"]:
            conn.execute("UPDATE storage_pools SET attach_state=?, attach_checked=? WHERE id=?", (wanted, now, row["id"]))
            changed += 1
        else:
            conn.execute("UPDATE storage_pools SET attach_checked=? WHERE id=?", (now, row["id"]))
    if changed:
        conn.commit()
    return changed


def claim_intent(conn: sqlite3.Connection, intent_id: str) -> bool:
    """Move an intent from pending to running. Returns False if someone beat us.

    The UPDATE is the lock: only one agent run can flip a given row.
    """
    cur = conn.execute(
        "UPDATE storage_pool_intents SET state='running', started=? WHERE id=? AND state='pending'",
        (int(time.time()), intent_id),
    )
    conn.commit()
    return cur.rowcount == 1


def finish_intent(conn: sqlite3.Connection, intent_id: str, state: str, detail: str) -> None:
    conn.execute(
        "UPDATE storage_pool_intents SET state=?, finished=?, detail=? WHERE id=?",
        (state, int(time.time()), detail[:4000], intent_id),
    )
    conn.commit()


def revert_failed_operation(conn: sqlite3.Connection, intent: sqlite3.Row) -> None:
    """Undo the optimistic state the API set before the operation ran.

    The API marks a pool attaching before queueing the intent so the UI shows
    progress. When the operation is refused, leaving attaching in place makes
    the pool look busy forever, and the occupied check then rejects the retry
    because the pool appears to already claim the path. Observed in production:
    a failed attach turned every retry into storage-pool-attach-occupied.
    """
    pool_id = intent["pool_id"]
    if not pool_id:
        return
    if intent["operation"] == "create":
        # Nothing was made. It would stay "creating" for ever and keep its name.
        conn.execute("UPDATE storage_pools SET state='removed' WHERE id=? AND state='creating'", (pool_id,))
    elif intent["operation"] == "attach":
        conn.execute(
            "UPDATE storage_pools SET attach_state='failed', attach_checked=? WHERE id=? AND attach_state='attaching'",
            (int(time.time()), pool_id),
        )


def apply_pool_result(conn: sqlite3.Connection, intent: sqlite3.Row, payload: dict[str, Any], result: dict[str, Any]) -> None:
    """Reflect a successful operation into the pool tables."""
    now = int(time.time())
    operation = intent["operation"]
    pool_id = intent["pool_id"]
    if operation == "create" and pool_id:
        conn.execute(
            "UPDATE storage_pools SET state='active', device=?, mount_point=?, filesystem=? WHERE id=?",
            (result.get("device", ""), result.get("mount_point", ""), result.get("filesystem", "ext4"), pool_id),
        )
        for device in payload.get("devices", []):
            conn.execute(
                "INSERT OR REPLACE INTO storage_pool_members(pool_id,device,role,size_bytes,added) VALUES(?,?,?,?,?)",
                (pool_id, str(device), "active", 0, now),
            )
    elif operation == "add-spare" and pool_id:
        # Record the requested role, not "active". mdadm decides what the disk
        # actually becomes: on a healthy array it parks as a spare, on a degraded
        # one it is pulled straight into a rebuild. sync_member_roles() reconciles
        # the row against /proc/mdstat on the next cycle, so a spare that gets
        # promoted stops being reported as idle capacity.
        conn.execute(
            "INSERT OR REPLACE INTO storage_pool_members(pool_id,device,role,size_bytes,added) VALUES(?,?,?,?,?)",
            (pool_id, str(payload.get("device") or ""), "spare", 0, now),
        )
    elif operation == "fail-device" and pool_id:
        conn.execute(
            "UPDATE storage_pool_members SET role='failed' WHERE pool_id=? AND device=?",
            (pool_id, str(payload.get("device") or "")),
        )
    elif operation == "remove-device" and pool_id:
        conn.execute(
            "DELETE FROM storage_pool_members WHERE pool_id=? AND device=?",
            (pool_id, str(payload.get("device") or "")),
        )
    elif operation == "delete" and pool_id:
        conn.execute("UPDATE storage_pools SET state='removed', attach_state='detached', attach_path='' WHERE id=?", (pool_id,))
        conn.execute("DELETE FROM storage_pool_members WHERE pool_id=?", (pool_id,))
    elif operation == "grow" and pool_id:
        # Record the new members and re-measure capacity from the array itself.
        # Computing it from the requested sizes would report space the reshape
        # has not actually produced yet.
        for device in result.get("devices", []):
            conn.execute(
                "INSERT OR REPLACE INTO storage_pool_members(pool_id,device,role,size_bytes,added) VALUES(?,?,?,?,?)",
                (pool_id, str(device), "active", 0, now),
            )
        array = str(result.get("array") or "")
        if array:
            code, out = run(["blockdev", "--getsize64", array], timeout=30)
            if code == 0 and out.strip().isdigit():
                conn.execute("UPDATE storage_pools SET usable_bytes=? WHERE id=?", (int(out.strip()), pool_id))
    elif operation == "attach" and pool_id:
        conn.execute(
            "UPDATE storage_pools SET attach_path=?, attach_state=?, attach_checked=? WHERE id=?",
            (result.get("attach_path", ""), result.get("attach_state", "failed"), now, pool_id),
        )
    elif operation == "detach" and pool_id:
        conn.execute(
            "UPDATE storage_pools SET attach_path='', attach_state='detached', attach_checked=? WHERE id=?",
            (now, pool_id),
        )
    conn.commit()


def array_progress() -> dict[str, dict[str, Any]]:
    """Per-array resync/recovery progress from /proc/mdstat.

    A freshly created parity array is not redundant until its initial resync
    completes, and mdadm will refuse to fail a member during that window. The UI
    has to show this, otherwise a pool looks healthy while a single disk loss
    would still destroy it.
    """
    try:
        text = Path("/proc/mdstat").read_text(encoding="utf-8", errors="replace")
    except OSError:
        return {}
    out: dict[str, dict[str, Any]] = {}
    current = None
    header = re.compile(r"^(md[0-9]+)\s*:")
    counts = re.compile(r"\[([0-9]+)/([0-9]+)\]")
    progress = re.compile(r"(resync|recovery|reshape|check)\s*=\s*([0-9.]+)%")
    for line in text.splitlines():
        match = header.match(line)
        if match:
            current = "/dev/" + match.group(1)
            out[current] = {"degraded": False, "action": None, "percent": None}
            continue
        if not current:
            continue
        found = counts.search(line)
        if found:
            total = int(found.group(1))
            active = int(found.group(2))
            out[current]["degraded"] = active < total
            out[current]["total"] = total
            out[current]["active"] = active
        moving = progress.search(line)
        if moving:
            out[current]["action"] = moving.group(1)
            out[current]["percent"] = float(moving.group(2))
    return out


def filesystem_of(device: str) -> str:
    """Filesystem type currently on a device, as the kernel reports it."""
    code, out = run(["blkid", "-o", "value", "-s", "TYPE", device], timeout=30)
    return out.strip().splitlines()[0].strip() if code == 0 and out.strip() else ""


def current_mountpoint(device: str) -> str | None:
    code, out = run(["findmnt", "-no", "TARGET", "--first-only", device], timeout=30)
    if code != 0 or not out.strip():
        return None
    return out.strip().splitlines()[0].strip() or None


def grow_filesystem(device: str) -> list[dict[str, Any]]:
    """Extend the filesystem to fill a reshaped array.

    An mdadm reshape only enlarges the block device. Without this step the extra
    capacity is invisible to every caller, which is indistinguishable from the
    grow silently failing. ext4 grows through resize2fs either way; xfs and
    btrfs can only grow while mounted.
    """
    kind = filesystem_of(device)
    mountpoint = current_mountpoint(device)
    if kind in ("ext2", "ext3", "ext4"):
        code, out = run(["resize2fs", device], timeout=3600)
        return [{"step": "resize2fs", "code": code, "output": out[-600:]}]
    if kind == "xfs":
        if not mountpoint:
            return [{"step": "xfs_growfs", "code": 1, "output": "xfs-requires-mounted-filesystem"}]
        code, out = run(["xfs_growfs", mountpoint], timeout=3600)
        return [{"step": "xfs_growfs", "code": code, "output": out[-600:]}]
    if kind == "btrfs":
        if not mountpoint:
            return [{"step": "btrfs-resize", "code": 1, "output": "btrfs-requires-mounted-filesystem"}]
        code, out = run(["btrfs", "filesystem", "resize", "max", mountpoint], timeout=3600)
        return [{"step": "btrfs-resize", "code": code, "output": out[-600:]}]
    return [{"step": "resize", "code": 1, "output": "filesystem-not-growable:" + (kind or "unknown")}]


def op_grow(conn: sqlite3.Connection, intent: sqlite3.Row, payload: dict[str, Any], dry_run: bool) -> dict[str, Any]:
    """Add members to an array, reshape it, then extend the filesystem.

    Refuses a degraded array. A reshape rewrites every stripe and is the longest
    period the array spends with no margin, so starting one that is already
    missing a member turns a single further failure into total loss.
    """
    array = str(payload.get("array") or "")
    devices = payload.get("devices")
    if not MD_PATTERN.match(array):
        raise Refused("array-name-rejected:" + array)
    if not Path(array).exists():
        raise Refused("array-missing:" + array)
    if not isinstance(devices, list) or not devices:
        raise Refused("devices-required")
    protected = root_backing_devices()
    claims = pool_claims(conn)
    paths: list[str] = []
    for entry in devices:
        path = str(entry)
        if path in paths:
            raise Refused("duplicate-device")
        require_device(path, protected, claims)
        code, out = run(["lsblk", "-n", "-o", "MOUNTPOINT", path], timeout=20)
        if code == 0 and out.strip():
            raise Refused("device-mounted:" + path)
        paths.append(path)

    # Re-read array state rather than trusting the API: a member may have failed
    # between the request being recorded and this run of the agent.
    status = array_progress().get(array) or {}
    if status.get("degraded"):
        raise Refused("array-degraded:" + array)
    if status.get("action"):
        raise Refused("array-busy:" + str(status.get("action")))
    existing = int(status.get("total") or 0)
    if existing <= 0:
        raise Refused("array-member-count-unknown:" + array)
    target_count = existing + len(paths)

    argv_add = ["mdadm", "--manage", array, "--add"] + paths
    argv_grow = ["mdadm", "--grow", array, "--raid-devices=%d" % target_count]
    if dry_run:
        return {"dry_run": True, "argv": [argv_add, argv_grow], "target_count": target_count}

    steps: list[dict[str, Any]] = []
    code, out = run(argv_add, timeout=600)
    steps.append({"step": "add", "code": code, "output": out[-600:]})
    if code != 0:
        raise Refused("grow-add-failed:" + out[-500:])
    code, out = run(argv_grow, timeout=600)
    steps.append({"step": "reshape", "code": code, "output": out[-600:]})
    if code != 0:
        raise Refused("grow-reshape-failed:" + out[-500:])

    # A reshape runs in the background. The filesystem can only be extended once
    # it finishes, so that is deferred to a later pass and reported as pending
    # here rather than claimed as done.
    # The filesystem is deliberately not touched here. mdadm --grow returns as
    # soon as the reshape is queued, so the block device has not finished growing
    # yet. Running resize2fs now exits 0 with "Nothing to do" and the capacity
    # never appears, while the intent records success so nothing retries. That
    # happened in production: array 1069547520 -> 1604321280 bytes, filesystem
    # stuck at 985.5M. pending_filesystem_growth() closes the gap once the
    # reshape is genuinely done.
    after = array_progress().get(array) or {}
    return {
        "array": array,
        "devices": paths,
        "target_count": target_count,
        "steps": steps,
        "filesystem": "pending-reshape",
        "reshape_percent": after.get("percent"),
    }

def block_size(device: str) -> int:
    code, out = run(["blockdev", "--getsize64", device], timeout=30)
    text = out.strip()
    return int(text) if code == 0 and text.isdigit() else 0


def filesystem_size(device: str) -> int:
    """Size the filesystem currently believes it has, in bytes."""
    code, out = run(["findmnt", "-nbo", "SIZE", "--first-only", device], timeout=30)
    text = out.strip().splitlines()[0].strip() if code == 0 and out.strip() else ""
    return int(text) if text.isdigit() else 0


def pending_filesystem_growth(conn: sqlite3.Connection) -> int:
    """Extend filesystems that are smaller than the array beneath them.

    A reshape enlarges the block device in the background, so resize2fs run
    immediately after mdadm --grow returns exits 0 with "Nothing to do" and the
    extra capacity never appears. Observed in production: the array went from
    1069547520 to 1604321280 bytes while the filesystem stayed at 985.5M, and the
    intent was already recorded as succeeded so nothing retried it.

    Checking the two sizes each cycle is what makes this self-correcting: no
    matter when the reshape finishes, the next pass notices the gap and closes it.
    """
    try:
        rows = conn.execute(
            "SELECT * FROM storage_pools WHERE state IN ('active','degraded') AND device!=''"
        ).fetchall()
    except sqlite3.Error:
        return 0
    grown = 0
    progress = array_progress()
    for row in rows:
        device = row["device"]
        status = progress.get(device) or {}
        # Never touch a filesystem while the array is still moving data.
        if status.get("action"):
            continue
        array, device = device, volume_of(row, device)
        if device != array and block_size(array) - block_size(device) > 64 * 1024 * 1024 and Path(device).exists():
            run(["cryptsetup", "resize", "--key-file", str(POOL_KEYS / f"{row['id']}.key"), Path(device).name], timeout=180)
        array_bytes = block_size(device)
        if array_bytes <= 0:
            continue
        fs_bytes = filesystem_size(device)
        if fs_bytes <= 0:
            continue
        # Filesystems always sit slightly below the raw device because of
        # metadata, so only a gap larger than that is a real shortfall. 64 MiB is
        # far above ext4/xfs overhead and far below any useful expansion.
        if array_bytes - fs_bytes <= 64 * 1024 * 1024:
            continue
        steps = grow_filesystem(device)
        if any(step.get("code") == 0 for step in steps):
            after = block_size(device)
            if after > 0:
                conn.execute("UPDATE storage_pools SET usable_bytes=? WHERE id=?", (after, row["id"]))
            grown += 1
    if grown:
        conn.commit()
    return grown

def member_roles() -> dict[str, dict[str, str]]:
    """Per-array member roles as the kernel reports them.

    /proc/mdstat annotates each member: (S) is a spare, (F) is a failed disk,
    and a bare index is an active member. Reading this is the only way to know
    whether a spare is still parked or has already been pulled into a rebuild,
    because mdadm makes that decision itself.
    """
    try:
        text = Path("/proc/mdstat").read_text(encoding="utf-8", errors="replace")
    except OSError:
        return {}
    out: dict[str, dict[str, str]] = {}
    for line in text.splitlines():
        match = re.match(r"^(md[0-9]+)\s*:\s*(.*)$", line)
        if not match:
            continue
        # Members are the words with a slot number. Others, such as "active", "(auto-read-only)" and
        # "raid1", come in a different number for an array that has not been started or written to.
        members = re.findall(r"(\S+?)\[[0-9]+\]((?:\([A-Z]\))*)", match.group(2))
        out["/dev/" + match.group(1)] = {
            "/dev/" + name: "failed" if "(F)" in flags else "spare" if "(S)" in flags or "(W)" in flags else "active"
            for name, flags in members
        }
    return out


def own_arrays() -> dict[str, str]:
    """Pool name -> array, for every array op_create made, wherever Linux has put it.

    The number of an array does not last: after a restart they are counted down from md127. The name
    written on the disks does. Two arrays of one name, such as old disks put back in, are left alone.
    """
    found: dict[str, list[str]] = {}
    for entry in sorted(Path("/sys/block").glob("md[0-9]*")):
        device = "/dev/" + entry.name
        code, out = run(["mdadm", "--detail", "--export", device], timeout=30)
        name = dict(line.split("=", 1) for line in out.splitlines() if "=" in line).get("MD_NAME", "")
        if code == 0 and name:
            found.setdefault(name.split(":", 1)[-1], []).append(device)
    return {name: devices[0] for name, devices in found.items() if len(devices) == 1}


def follow_arrays(conn: sqlite3.Connection, marker: Path = Path("/run/shnas-storage-pools")) -> int:
    """Put the pools back after a restart of the machine: right array, right disks, mounted."""
    try:
        pools = conn.execute(
            "SELECT * FROM storage_pools "
            "WHERE state IN ('active','degraded','failed') AND device!=''"
        ).fetchall()
    except sqlite3.Error:
        return 0
    if not pools:
        return 0
    arrays = own_arrays()
    restarted = not marker.exists()
    changed = 0
    for pool in pools:
        device = arrays.get(pool["name"])
        if not device:
            continue
        # Linux does not start an array by itself that lacks a disk and carries another host's name.
        # Running on fewer disks is what the pool is for.
        try:
            stopped = (Path("/sys/block") / Path(device).name / "md/array_state").read_text().strip() == "inactive"
        except OSError:
            continue
        if stopped:
            run(["mdadm", "--run", device], timeout=120)
        moved = device != pool["device"]
        if moved:
            conn.execute("UPDATE storage_pools SET device=? WHERE id=?", (device, pool["id"]))
            changed += 1
        roles = member_roles().get(device) or {}
        if roles and (moved or restarted):
            # /dev/sdb may be another disk now, so the names from before mean nothing.
            conn.execute("DELETE FROM storage_pool_members WHERE pool_id=?", (pool["id"],))
            conn.executemany(
                "INSERT INTO storage_pool_members(pool_id,device,role,size_bytes,added) VALUES(?,?,?,0,?)",
                [(pool["id"], member, role, int(time.time())) for member, role in roles.items()],
            )
        volume = volume_of(pool, device)
        if volume != device:
            try:
                open_volume(pool["id"], pool["name"], device)
            except (Refused, OSError) as exc:
                print(f"pool-not-mounted: {pool['name']}: {exc}", file=sys.stderr)
                continue
        base = Path(pool["mount_point"] or "/")
        if base.parent == DEFAULT_MOUNT_BASE and not os.path.ismount(base):
            base.mkdir(parents=True, exist_ok=True)
            run(["mount", volume, str(base)], timeout=180)
        changed += follow_attachment(conn, pool, volume)
    conn.commit()
    try:
        marker.touch()
    except OSError:
        pass
    return changed


def follow_attachment(conn: sqlite3.Connection, pool: sqlite3.Row, device: str) -> int:
    """Mount a pool again where it was attached. Only what is in fstab was ever attached."""
    if not pool["attach_path"] or pool["attach_state"] not in ("visible", "awaiting-restart", "failed"):
        return 0
    try:
        target = attach_target(Path(DEFAULT_DATA_ROOT), pool["attach_path"])
        if not in_fstab(target):
            return 0
        persist_fstab(device, target, pool["filesystem"])
        if not os.path.ismount(target):
            # Files that were saved here while the pool was missing must not disappear under it.
            if target.exists() and any(entry.name != "lost+found" for entry in target.iterdir()):
                print("pool-not-mounted: files are in the way at " + str(target), file=sys.stderr)
                return 0
            guard(target, False)
            target.mkdir(parents=True, exist_ok=True)
            guard(target, True)
            if run(["mount", device, str(target)], timeout=180)[0] != 0:
                return 0
    except (Refused, OSError):
        return 0
    if pool["attach_state"] != "failed":
        return 0
    conn.execute("UPDATE storage_pools SET attach_state='awaiting-restart' WHERE id=?", (pool["id"],))
    return 1


def sync_member_roles(conn: sqlite3.Connection) -> int:
    """Reconcile recorded member roles with /proc/mdstat.

    Without this a spare that mdadm promoted during a rebuild would still be
    listed as a spare, so the UI would claim the pool still has a standby disk
    it no longer has. It also corrects the reverse case, where a replacement
    disk finishes rebuilding and becomes a real active member.
    """
    observed = member_roles()
    if not observed:
        return 0
    try:
        rows = conn.execute(
            "SELECT p.id AS pool_id, p.device AS array, m.device AS device, m.role AS role "
            "FROM storage_pools p JOIN storage_pool_members m ON m.pool_id=p.id "
            "WHERE p.state IN ('active','degraded','failed')"
        ).fetchall()
    except sqlite3.Error:
        return 0
    changed = 0
    for row in rows:
        roles = observed.get(row["array"] or "")
        if roles is None:
            continue
        wanted = roles.get(row["device"])
        if wanted is None:
            # The array no longer lists this device at all. Leave the row alone:
            # remove-device is the operation that deletes members, and silently
            # dropping it here would hide a disk that fell out of the array.
            continue
        if wanted != row["role"]:
            conn.execute("UPDATE storage_pool_members SET role=? WHERE pool_id=? AND device=?",
                         (wanted, row["pool_id"], row["device"]))
            changed += 1
    if changed:
        conn.commit()
    return changed


def sync_pool_states(conn: sqlite3.Connection) -> int:
    """Mark pools degraded when mdstat says a member is missing.

    Without this the UI would show a healthy pool while an array runs on one
    disk, which is exactly the failure mode that loses data.
    """
    try:
        text = Path("/proc/mdstat").read_text(encoding="utf-8", errors="replace")
    except OSError:
        return 0
    degraded: dict[str, bool] = {}
    rebuilding: dict[str, bool] = {}
    current = None
    header = re.compile(r"^(md[0-9]+)\s*:")
    counts = re.compile(r"\[([0-9]+)/([0-9]+)\]")
    action = re.compile(r"(resync|recovery|reshape|check)\s*=")
    for line in text.splitlines():
        match = header.match(line)
        if match:
            current = "/dev/" + match.group(1)
            degraded.setdefault(current, False)
            rebuilding.setdefault(current, False)
            continue
        if current:
            found = counts.search(line)
            if found:
                total = int(found.group(1))
                active = int(found.group(2))
                degraded[current] = active < total
            if action.search(line):
                rebuilding[current] = True
    changed = 0
    try:
        rows = conn.execute("SELECT id, device, state FROM storage_pools WHERE state IN ('active','degraded','failed')").fetchall()
    except sqlite3.Error:
        return 0
    for row in rows:
        device = row["device"]
        if not device:
            continue
        if device not in degraded:
            # Array vanished entirely: that is worse than degraded.
            if row["state"] != "failed":
                conn.execute("UPDATE storage_pools SET state='failed' WHERE id=?", (row["id"],))
                changed += 1
            continue
        # A parity array that is mid-resync reports [n/n-1] until it finishes,
        # so a brand new pool would flip to degraded seconds after being created.
        # Measured on this host: create wrote state=active, the same cycle read
        # [3/2] recovery=20% and wrote it back to degraded, and it only returned
        # to active on the next cycle. That was long enough to queue a false
        # needs-disk alert on a pool whose three disks were all healthy.
        #
        # A rebuild in progress is not the same as a missing disk: the array is
        # rebuilding onto a member it already has. Redundancy really is reduced
        # while it runs, which is why this does not claim the pool is healthy
        # either - it leaves the recorded state alone and lets the rebuild
        # progress in the snapshot carry that information.
        # A pool that was missing and is back is not failed any more, whatever it is doing.
        if degraded[device] and rebuilding.get(device) and row["state"] != "failed":
            continue
        wanted = "degraded" if degraded[device] else "active"
        if row["state"] != wanted:
            conn.execute("UPDATE storage_pools SET state=? WHERE id=?", (wanted, row["id"]))
            changed += 1
    if changed:
        conn.commit()
    return changed


def process(conn: sqlite3.Connection, dry_run: bool, limit: int) -> list[dict[str, Any]]:
    try:
        rows = conn.execute(
            "SELECT * FROM storage_pool_intents WHERE state='pending' ORDER BY requested LIMIT ?",
            (limit,),
        ).fetchall()
    except sqlite3.Error as exc:
        return [{"error": "intent-table-unavailable", "detail": str(exc)}]
    results = []
    for intent in rows:
        operation = intent["operation"]
        record = {"id": intent["id"], "operation": operation}
        if operation not in ALLOWED_OPERATIONS:
            finish_intent(conn, intent["id"], "rejected", "operation-not-allowed:" + str(operation))
            record["state"] = "rejected"
            results.append(record)
            continue
        if not dry_run and not claim_intent(conn, intent["id"]):
            record["state"] = "skipped-raced"
            results.append(record)
            continue
        try:
            payload = json.loads(intent["payload"] or "{}")
            if not isinstance(payload, dict):
                raise Refused("payload-invalid")
            if operation == "create":
                result = op_create(conn, intent, payload, dry_run)
            elif operation in ("add-spare", "fail-device", "remove-device"):
                result = op_member_change(conn, intent, payload, operation, dry_run)
            elif operation == "scrub":
                result = op_scrub(payload, dry_run)
            elif operation == "delete":
                result = op_delete(conn, intent, payload, dry_run)
            elif operation == "grow":
                result = op_grow(conn, intent, payload, dry_run)
            elif operation == "attach":
                result = op_attach(conn, intent, payload, dry_run)
            elif operation == "detach":
                result = op_detach(conn, intent, payload, dry_run)
            else:
                raise Refused("operation-not-allowed:" + operation)
        except Refused as exc:
            if not dry_run:
                revert_failed_operation(conn, intent)
                finish_intent(conn, intent["id"], "failed", str(exc))
            record["state"] = "failed"
            record["detail"] = str(exc)
            results.append(record)
            continue
        except (json.JSONDecodeError, sqlite3.Error, OSError) as exc:
            if not dry_run:
                revert_failed_operation(conn, intent)
                finish_intent(conn, intent["id"], "failed", "agent-error:" + str(exc))
            record["state"] = "failed"
            record["detail"] = "agent-error:" + str(exc)
            results.append(record)
            continue
        if not dry_run:
            apply_pool_result(conn, intent, payload, result)
            finish_intent(conn, intent["id"], "succeeded", json.dumps(result, separators=(",", ":")))
        record["state"] = "dry-run" if dry_run else "succeeded"
        record["result"] = result
        results.append(record)
    return results


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="shNAS host storage pool agent")
    parser.add_argument("--db", type=Path, default=DEFAULT_DB)
    parser.add_argument("--inventory-output", type=Path, default=DEFAULT_INVENTORY)
    parser.add_argument("--dry-run", action="store_true", help="validate without touching devices")
    parser.add_argument("--inventory-only", action="store_true")
    parser.add_argument("--start", action="store_true", help="only put the pools back, before Docker starts")
    parser.add_argument("--limit", type=int, default=4)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args(argv)

    if not args.db.exists():
        payload = {"v": VERSION, "error": "database-missing", "db": str(args.db)}
        print(json.dumps(payload))
        return 2

    conn = open_db(args.db)
    try:
        # First of all: everything below takes the names of arrays and disks from the database.
        drifted = follow_arrays(conn) if not (args.dry_run or args.inventory_only) else 0
        if args.start:
            sync_pool_states(conn)
            return 0
        claims = pool_claims(conn)
        devices = inventory(claims)
        observation = {
            "v": VERSION,
            "observed": int(time.time()),
            "devices": devices,
            "arrays": array_progress(),
            "tools": {
                "mdadm": bool(shutil.which("mdadm")),
                "lsblk": bool(shutil.which("lsblk")),
                "wipefs": bool(shutil.which("wipefs")),
                "mkfs_ext4": bool(shutil.which("mkfs.ext4")),
                "encryption": bool(shutil.which("cryptsetup")),
            },
        }
        write_json_atomic(args.inventory_output, observation)
        if args.inventory_only:
            print(json.dumps({"v": VERSION, "devices": len(devices), "eligible": sum(1 for d in devices if d["eligible"])}))
            return 0
        # Sync before executing so a disk that died between runs is reflected even
        # if no intent is pending.
        drifted += sync_pool_states(conn)
        drifted += sync_member_roles(conn)
        results = process(conn, args.dry_run, max(1, args.limit))
        # Sync again afterwards. An intent that just failed or replaced a member
        # changed the array, and waiting for the next timer tick would leave the
        # UI claiming a pool is healthy while it is actually degraded. That was a
        # real gap: after fail-device the pool stayed "active" for up to 30s.
        if not args.dry_run and results:
            drifted += sync_pool_states(conn)
            drifted += sync_member_roles(conn)
        # Re-probe attachments every cycle. A pool sitting in awaiting-restart
        # becomes visible as soon as the containers are recreated, and the
        # operator should not have to trigger anything for the UI to notice.
        if not args.dry_run:
            drifted += refresh_attach_visibility(conn)
            # A reshape finishes in the background long after the intent was
            # recorded as succeeded, so the filesystem extension cannot be done
            # inline. Comparing array and filesystem size each cycle makes it
            # self-correcting whenever the reshape actually completes.
            drifted += pending_filesystem_growth(conn)
            # A rebuild onto a hot spare runs in the background, so the promotion
            # from spare to active only becomes visible after it finishes.
            drifted += sync_member_roles(conn)
            # A rebuild onto a hot spare runs in the background, so the promotion
            # from spare to active only becomes visible after it finishes.
    finally:
        conn.close()

    summary = {
        "v": VERSION,
        "devices": len(devices),
        "eligible": sum(1 for d in devices if d["eligible"]),
        "state_changes": drifted,
        "intents": results,
    }
    print(json.dumps(summary, indent=2 if args.json else None))
    failed = [r for r in results if r.get("state") in ("failed", "rejected")]
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
