"""Self-healing pools, a part of storage_pool_agent.py.

Btrfs keeps two copies of everything on different disks, with a checksum of each block. A block that
went bad is noticed when it is read or during the monthly check, and is written again from the good
copy. Disks of different sizes can be mixed, and any number can be added later.

The `device` of such a pool in the database is /dev/disk/by-uuid/<UUID of the filesystem>: that never
changes, whatever Linux calls the disks. On an encrypted pool every disk is a LUKS2 volume of its own,
opened as /dev/mapper/shnas-<pool>-<start of its UUID>; the label shnas:<pool id> tells whose it is.
"""
from __future__ import annotations

import json
import os
import re
import secrets
import sqlite3
import sys
import time
from datetime import datetime
from pathlib import Path
from typing import Any

from storage_pool_host import (ATTACH_ROOT, DEFAULT_MOUNT_BASE, POOL_KEYS, SHARED_KEYS, Refused,
                               block_size, key_file, read_key, run, write_key)

MIB = 1024 * 1024
# Btrfs only puts a new disk in the place of a dead one if the others have room for new blocks. In a full
# pool they have none, so this much of every disk is kept back until then.
KEPT_BACK = 4096 * MIB

CHECKS = Path("/var/lib/shnas-pool-checks")
CHECK_EVERY = 30 * 24 * 3600
CHECK_HOURS = range(1, 5)


def is_healing(pool: sqlite3.Row | None) -> bool:
    return pool is not None and "engine" in pool.keys() and pool["engine"] == "btrfs"


def must(what: str, argv: list[str], timeout: int = 600) -> str:
    code, out = run(argv, timeout=timeout)
    if code != 0:
        raise Refused(f"{what}-failed:" + out[-500:])
    return out


# ── Disks ───────────────────────────────────────────────────────────────────
def disk_of(path: str) -> str:
    """The disk under an opened volume, or the path itself."""
    if not path.startswith("/dev/mapper/"):
        return path
    below = Path("/sys/class/block") / Path(os.path.realpath(path)).name / "slaves"
    names = sorted(entry.name for entry in below.iterdir()) if below.is_dir() else []
    return "/dev/" + names[0] if names else path


def open_disk(pool: sqlite3.Row, disk: str) -> str:
    name = f"shnas-{pool['name']}-{must('disk-uuid', ['cryptsetup', 'luksUUID', disk])[:8]}"
    if not Path("/dev/mapper/" + name).exists():
        must("pool-unlock", ["cryptsetup", "open", "--type", "luks2", "--key-file", str(key_file(pool["id"])), disk, name], 180)
    return "/dev/mapper/" + name


def prepare(pool: sqlite3.Row, disks: list[str]) -> list[str]:
    """What goes into the filesystem: the disks, or the opened volumes on them."""
    if not pool["encrypted"]:
        return disks
    if not read_key(POOL_KEYS, pool["id"]):
        write_key(POOL_KEYS, pool["id"], secrets.token_hex(32), (0, 0))
    for disk in disks:
        must("encrypt", ["cryptsetup", "luksFormat", "--batch-mode", "--type", "luks2", "--label", "shnas:" + pool["id"], "--pbkdf", "pbkdf2",
                         "--pbkdf-force-iterations", "1000", "--key-file", str(key_file(pool["id"])), disk])
    return [open_disk(pool, disk) for disk in disks]


def opened(pool: sqlite3.Row) -> list[str]:
    return sorted(str(path) for path in Path("/dev/mapper").glob(f"shnas-{pool['name']}-*") if re.fullmatch(r"[0-9a-f]{8}", path.name[-8:]))


def close(pool: sqlite3.Row) -> None:
    for path in opened(pool) if pool["encrypted"] else ():
        must("pool-lock", ["cryptsetup", "close", Path(path).name], 180)


def unlock(pool: sqlite3.Row) -> None:
    if pool["encrypted"]:
        _, out = run(["blkid", "-c", "/dev/null", "-t", "LABEL=shnas:" + pool["id"], "-o", "device"], timeout=60)
        for disk in out.split():
            if disk.startswith("/dev/"):
                open_disk(pool, disk)


def volumes(pool: sqlite3.Row) -> list[str]:
    """Every part of the filesystem that is here now."""
    code, out = run(["blkid", "-c", "/dev/null", "-t", "UUID=" + pool["device"].rsplit("/", 1)[-1], "-o", "device"], timeout=60)
    return sorted(path for path in out.split() if path.startswith("/dev/")) if code == 0 else []


def mount(pool: sqlite3.Row, target: str) -> tuple[int, str]:
    parts = volumes(pool)
    if not parts:
        return 1, "no-disk-of-this-pool"
    run(["btrfs", "device", "scan", *parts], timeout=60)
    code, out = run(["mount", "-t", "btrfs", parts[0], target], timeout=180)
    # With a disk missing it has to be said that this is all right. The second copy is what a pool is for.
    return (code, out) if code == 0 else run(["mount", "-t", "btrfs", "-o", "degraded", parts[0], target], timeout=180)


def place_of(pool: sqlite3.Row) -> str:
    """Where the filesystem is mounted, or nothing."""
    places = [pool["mount_point"]] + ([str(ATTACH_ROOT / pool["attach_path"])] if pool["attach_path"] else [])
    return next((place for place in places if place and os.path.ismount(place)), "")


def members(place: str) -> list[dict[str, Any]]:
    _, out = run(["btrfs", "filesystem", "show", "--raw", place], timeout=60)
    found = re.findall(r"^\s*devid\s+(\d+)\s+size\s+(\d+)\s+used\s+(\d+)\s+path[ \t]*(.*)$", out, re.M)
    return [{"id": int(number), "size": int(size), "used": int(used), "path": path.split()[0] if path.startswith("/dev/") and "MISSING" not in path else ""}
            for number, size, used, path in found]


def set_room(place: str, now: bool = False) -> None:
    """Use all of every disk but what is kept back."""
    for part in members(place):
        if not part["path"] or not part["id"]:
            continue
        size = block_size(part["path"])
        wanted = (size - min(KEPT_BACK, size // 4)) // MIB * MIB
        # What was written meanwhile may be in the way; moving it is work, so not twice a minute.
        if abs(part["size"] - wanted) > 64 * MIB and (now or part["used"] <= wanted or datetime.now().minute == 0):
            run(["btrfs", "filesystem", "resize", f"{part['id']}:{wanted}", place], timeout=600)


# ── Long work: it goes on after the agent has ended ─────────────────────────
def unit(pool: sqlite3.Row, what: str) -> str:
    return f"shnas-pool-{what}-{pool['name']}.service"


def background(pool: sqlite3.Row, what: str, argv: list[str]) -> None:
    # systemd remembers one that failed until it is started again.
    run(["systemctl", "reset-failed", unit(pool, what)], timeout=60)
    must(what, ["systemd-run", "--quiet", "--unit=" + unit(pool, what), "--property=Nice=10", *argv], 60)


def itself(*what: str) -> list[str]:
    return [sys.executable, "-B", str(Path(__file__).resolve()), *what]


def is_unit(pool: sqlite3.Row, state: str, *work: str) -> bool:
    return any(run(["systemctl", "show", "-P", "ActiveState", unit(pool, what)], timeout=60)[1].strip() == state for what in work)


def problem(pool: sqlite3.Row) -> str:
    """The work that did not succeed. A check is not one: what it could not repair is counted."""
    return next((what for what in ("replace", "balance") if is_unit(pool, "failed", what)), "")


def progress(place: str) -> dict[str, Any]:
    """What the filesystem is doing, in the words used for arrays."""
    code, out = run(["btrfs", "replace", "status", "-1", place], timeout=60)
    found = re.search(r"([\d.]+)% done", out)
    if code == 0 and found:
        return {"action": "recovery", "percent": float(found[1])}
    _, out = run(["btrfs", "balance", "status", place], timeout=60)
    found = re.search(r"([\d.]+)% left", out)
    if found:
        return {"action": "reshape", "percent": 100 - float(found[1])}
    _, out = run(["btrfs", "scrub", "status", place], timeout=60)
    if re.search(r"^Status:\s+running", out, re.M):
        found = re.search(r"scrubbed:.*\(([\d.]+)%\)", out)
        last = last_check(place)
        done = last.get("number", 0) + (float(found[1]) / 100 if found else 0)
        return {"action": "check", "percent": min(100.0, 100 * done / last.get("disks", 1))}
    return {}


def damage(place: str) -> dict[str, int]:
    """Blocks found bad since the pool was made, and those the last check could not repair."""
    _, out = run(["btrfs", "device", "stats", place], timeout=60)
    bad = sum(int(count) for count in re.findall(r"\.corruption_errs\s+(\d+)", out))
    return {"found": bad, "lost": int(last_check(place).get("lost", 0))}


def check_file(place: str) -> Path:
    _, uuid = run(["findmnt", "-n", "-o", "UUID", "--mountpoint", place], timeout=60)
    return CHECKS / f"{uuid.split()[0] if uuid.split() else 'none'}.json"


def last_check(place: str) -> dict[str, Any]:
    try:
        return json.loads(check_file(place).read_text())
    except (OSError, ValueError):
        return {}


def check_disks(place: str) -> None:
    """Runs by itself. One disk after the other: Btrfs would begin with all of them at once, and in a full
    pool those can get into each other's way until the kernel lets nobody write any more."""
    file, lost = check_file(place), 0
    disks = [part["path"] for part in members(place) if part["path"]]
    file.parent.mkdir(parents=True, exist_ok=True)

    def note(**what: Any) -> None:
        file.with_suffix(".new").write_text(json.dumps(what))
        os.replace(file.with_suffix(".new"), file)

    for number, disk in enumerate(disks):
        note(number=number, disks=len(disks), lost=lost)
        code, out = run(["btrfs", "scrub", "start", "-B", disk], timeout=20 * 24 * 3600)
        print(out, flush=True)
        found = re.search(r"Uncorrectable:\s+(\d+)", out)
        lost += int(found[1]) if found else 0
        # 3: it is done, and there were errors that could not be repaired.
        if code not in (0, 3):
            sys.exit(f"{disk}: the check ended early")
    note(finished=int(time.time()), lost=lost)


def check_due(place: str, created: int, now: datetime) -> bool:
    last = last_check(place)
    # One that was cut off, by a restart for example, begins again the next night.
    since = last.get("finished", 0) if last else created
    return now.hour in CHECK_HOURS and now.timestamp() - since > CHECK_EVERY


# ── What an administrator orders ────────────────────────────────────────────
def create(pool: sqlite3.Row, disks: list[str]) -> dict[str, Any]:
    target = DEFAULT_MOUNT_BASE / pool["name"]
    try:
        parts = prepare(pool, disks)
        must("mkfs", ["mkfs.btrfs", "-f", "-L", "shnas-" + pool["name"], "-d", "raid1", "-m", "raid1", *parts], 1800)
        uuid = must("disk-uuid", ["blkid", "-c", "/dev/null", "-o", "value", "-s", "UUID", parts[0]]).strip()
        run(["btrfs", "device", "scan", *parts], timeout=60)
        target.mkdir(parents=True, exist_ok=True)
        must("mount", ["mount", "-t", "btrfs", parts[0], str(target)], 180)
        set_room(str(target))
    except (Refused, OSError):
        # Leave the disks free, so that it can be tried again.
        close(pool)
        run(["wipefs", "-a", *disks], timeout=300)
        raise
    return {"device": "/dev/disk/by-uuid/" + uuid, "mount_point": str(target), "filesystem": "btrfs", "steps": []}


def mounted(pool: sqlite3.Row) -> str:
    place = place_of(pool)
    if not place:
        raise Refused("pool-not-mounted")
    if progress(place).get("action") in ("recovery", "reshape"):
        raise Refused("array-busy")
    return place


def add_disk(conn: sqlite3.Connection, pool: sqlite3.Row, disk: str) -> dict[str, Any]:
    """In the place of a disk that failed or is gone; otherwise as more room."""
    place = mounted(pool)
    marked = {row["device"] for row in conn.execute("SELECT device FROM storage_pool_members WHERE pool_id=? AND role='failed'", (pool["id"],))}
    old = next((part for part in members(place) if part["id"] and (not part["path"] or disk_of(part["path"]) in marked)), None)
    if old is None:
        return grow(pool, [disk])
    # The size of a disk that is gone is no longer known here; Btrfs itself refuses a smaller one.
    part = prepare(pool, [disk])[0]
    if old["size"] and block_size(part) < old["size"]:
        if pool["encrypted"]:
            must("pool-lock", ["cryptsetup", "close", Path(part).name], 180)
        raise Refused("replacement-too-small")
    background(pool, "replace", itself("replace", str(old["id"]), part, place))
    return {"device": disk, "replaces": old["id"]}


def replace(old: str, part: str, place: str) -> None:
    """Runs by itself, as long as it takes."""
    for other in members(place):
        if other["path"] and str(other["id"]) != old:
            must("room", ["btrfs", "filesystem", "resize", f"{other['id']}:max", place])
    # -r: read from the old disk only what no other disk has.
    os.execvp("btrfs", ["btrfs", "replace", "start", "-B", "-f", "-r", old, part, place])


def grow(pool: sqlite3.Row, disks: list[str]) -> dict[str, Any]:
    place = mounted(pool)
    must("grow-add", ["btrfs", "device", "add", "-f", *prepare(pool, disks), place])
    set_room(place)
    # Old files move over too; otherwise full old disks would leave the new one without a partner.
    background(pool, "balance", ["btrfs", "balance", "start", "--full-balance", place])
    return {"devices": disks, "target_count": len(members(place))}


def check(pool: sqlite3.Row) -> dict[str, Any]:
    background(pool, "check", itself("check", mounted(pool)))
    return {"action": "check"}


def delete(pool: sqlite3.Row, wipe: bool) -> dict[str, Any]:
    place = place_of(pool)
    disks = [disk_of(part["path"]) for part in members(place) if part["path"]] if place else [disk_of(path) for path in volumes(pool)]
    if place:
        must("umount", ["umount", place], 300)
    close(pool)
    for disk in disks if wipe else ():
        if pool["encrypted"]:
            # Without its key slots the data cannot be read again, not even with the recovery kit.
            run(["cryptsetup", "erase", "--batch-mode", disk], timeout=300)
        run(["wipefs", "-a", disk], timeout=300)
    for folder in (POOL_KEYS, SHARED_KEYS) if wipe and pool["encrypted"] else ():
        (folder / f"{pool['id']}.key").unlink(missing_ok=True)
    return {"members": disks, "steps": []}


# ── What the agent does by itself, twice a minute ───────────────────────────
def look_after(conn: sqlite3.Connection, pool: sqlite3.Row) -> int:
    """Bring the database up to date and finish what is unfinished."""
    place = place_of(pool)
    before = {row["device"]: row["role"] for row in conn.execute("SELECT device,role FROM storage_pool_members WHERE pool_id=?", (pool["id"],))}
    parts = members(place) if place else []
    if not parts:
        done = conn.execute("UPDATE storage_pools SET state='failed' WHERE id=? AND state!='failed'", (pool["id"],))
        conn.commit()
        return done.rowcount
    busy, now = progress(place).get("action"), {}
    for part in parts:
        disk = disk_of(part["path"]) if part["path"] else f"missing-{part['id']}"
        # Number 0 is a new disk that is still being filled.
        now[disk] = "spare" if part["id"] == 0 else "failed" if not part["path"] or before.get(disk) == "failed" else "active"
    if busy:  # not in the list before Btrfs has begun with it
        now.update({disk: role for disk, role in before.items() if role == "spare" and disk not in now})
    state = "degraded" if "failed" in now.values() else "active"
    room = os.statvfs(place)
    changed = now != before or state != pool["state"]
    if now != before:
        conn.execute("DELETE FROM storage_pool_members WHERE pool_id=?", (pool["id"],))
        conn.executemany("INSERT INTO storage_pool_members(pool_id,device,role,size_bytes,added) VALUES(?,?,?,?,?)",
                         [(pool["id"], disk, role, block_size(disk) if disk.startswith("/dev/") else 0, int(time.time())) for disk, role in now.items()])
    conn.execute("UPDATE storage_pools SET state=?,usable_bytes=? WHERE id=?", (state, room.f_blocks * room.f_frsize, pool["id"]))
    conn.commit()
    if not busy and not is_unit(pool, "active", "replace", "balance", "check"):
        finish(pool, place, parts, came_back=any(disk.startswith("missing-") for disk in before) and "failed" not in now.values())
    return int(changed)


def finish(pool: sqlite3.Row, place: str, parts: list[dict[str, Any]], came_back: bool) -> None:
    used = {part["path"] for part in parts}
    for volume in opened(pool) if pool["encrypted"] else ():
        # It was replaced, so nothing on it is needed.
        if volume not in used:
            disk = disk_of(volume)
            if run(["cryptsetup", "close", Path(volume).name], timeout=180)[0] == 0:
                run(["cryptsetup", "erase", "--batch-mode", disk], timeout=300)
                run(["wipefs", "-a", disk], timeout=300)
    if not all(part["path"] for part in parts):
        return
    set_room(place, now=came_back)
    try:
        _, out = run(["btrfs", "filesystem", "df", "--raw", place], timeout=60)
        if re.search(r"^(Data|Metadata|System), (?!RAID1:)", out, re.M):
            # Written while a disk was missing: there is one copy of it. If that did not work, there is no
            # room, and trying it twice a minute would only wear the disks.
            if not is_unit(pool, "failed", "balance") or datetime.now().minute == 0:
                background(pool, "balance", ["btrfs", "balance", "start", "-f", "-dconvert=raid1,soft", "-mconvert=raid1,soft", "-sconvert=raid1,soft", place])
        elif came_back or check_due(place, pool["created"], datetime.now()):
            # A disk that was away has old copies of what was written meanwhile.
            background(pool, "check", itself("check", place))
    except Refused:
        pass  # it is tried again in half a minute


def follow(pool: sqlite3.Row) -> None:
    """After a restart of the machine: open and mount what is there."""
    unlock(pool)
    if pool["mount_point"] and not os.path.ismount(pool["mount_point"]):
        Path(pool["mount_point"]).mkdir(parents=True, exist_ok=True)
        mount(pool, pool["mount_point"])


if __name__ == "__main__":
    {"replace": replace, "check": check_disks}[sys.argv[1]](*sys.argv[2:])
