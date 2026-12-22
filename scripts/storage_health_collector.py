#!/usr/bin/env python3
"""Collect host-side storage health signals for shNAS.

The collector is intentionally read-only with respect to block devices. It writes only
normalized observations under the configured shNAS data directory. SMART/NVMe tools
are optional; when they are unavailable, the result explicitly reports that fact
instead of pretending the device is healthy.
"""
from __future__ import annotations

import argparse
import json
import os
import shutil
import stat
import subprocess
import tempfile
import time
from pathlib import Path
from typing import Any

VERSION = 1
DATA_ROOT = Path(os.environ.get("SHNAS_DATA_ROOT", "/srv/shnas-data"))
DEFAULT_OUTPUT = DATA_ROOT / ".storage-health/host-observation.json"
DEFAULT_HISTORY = DATA_ROOT / ".storage-health/history.jsonl"
MAX_HISTORY = 1008  # 7 days at a 10-minute cadence.
SUPPORTED_FS = {"ext2", "ext3", "ext4", "xfs", "btrfs", "zfs", "f2fs", "jfs"}
SKIP_BLOCK_PREFIXES = ("loop", "ram", "zram")


def read_text(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8", errors="replace").strip()
    except (OSError, UnicodeError):
        return ""


def read_int(path: Path) -> int | None:
    raw = read_text(path)
    try:
        return int(raw, 0)
    except ValueError:
        return None


def run_json(argv: list[str], timeout: int = 20) -> dict[str, Any] | None:
    try:
        proc = subprocess.run(
            argv,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            timeout=timeout,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if not proc.stdout.strip():
        return None
    try:
        value = json.loads(proc.stdout)
    except json.JSONDecodeError:
        return None
    return value if isinstance(value, dict) else None


def smartctl_supported(payload: dict[str, Any]) -> bool:
    support = payload.get("smart_support")
    if isinstance(support, dict) and support.get("available") is False:
        return False
    return any(
        isinstance(payload.get(name), dict) and bool(payload.get(name))
        for name in ("smart_status", "ata_smart_attributes", "nvme_smart_health_information_log", "temperature", "power_on_time")
    )


def ata_attribute(payload: dict[str, Any], attr_id: int) -> int | None:
    table = payload.get("ata_smart_attributes", {}).get("table", [])
    if not isinstance(table, list):
        return None
    for row in table:
        if not isinstance(row, dict) or row.get("id") != attr_id:
            continue
        raw = row.get("raw", {}).get("value")
        return raw if isinstance(raw, int) else None
    return None


def normalize_smartctl(payload: dict[str, Any]) -> dict[str, Any]:
    smart_status = payload.get("smart_status", {})
    passed = smart_status.get("passed") if isinstance(smart_status, dict) else None
    temp = payload.get("temperature", {})
    temperature = temp.get("current") if isinstance(temp, dict) else None
    power = payload.get("power_on_time", {})
    power_hours = power.get("hours") if isinstance(power, dict) else None
    nvme = payload.get("nvme_smart_health_information_log", {})
    if isinstance(nvme, dict):
        if not isinstance(temperature, int):
            temperature = nvme.get("temperature")
        media_errors = nvme.get("media_errors")
        unsafe_shutdowns = nvme.get("unsafe_shutdowns")
        percentage_used = nvme.get("percentage_used")
    else:
        media_errors = unsafe_shutdowns = percentage_used = None
    return {
        "health": "PASSED" if passed is True else ("FAILED" if passed is False else None),
        "temperature": temperature if isinstance(temperature, int) else None,
        "power_on_hours": power_hours if isinstance(power_hours, int) else None,
        "reallocated_sectors": ata_attribute(payload, 5),
        "pending_sectors": ata_attribute(payload, 197),
        "offline_uncorrectable": ata_attribute(payload, 198),
        "media_errors": media_errors if isinstance(media_errors, int) else None,
        "unsafe_shutdowns": unsafe_shutdowns if isinstance(unsafe_shutdowns, int) else None,
        "percentage_used": percentage_used if isinstance(percentage_used, int) else None,
    }


def normalize_nvme(payload: dict[str, Any]) -> dict[str, Any]:
    def number(name: str) -> int | None:
        value = payload.get(name)
        return value if isinstance(value, int) else None

    critical = number("critical_warning")
    return {
        "health": "PASSED" if critical == 0 else ("FAILED" if critical is not None else None),
        "temperature": number("temperature"),
        "power_on_hours": number("power_on_hours"),
        "reallocated_sectors": None,
        "pending_sectors": None,
        "offline_uncorrectable": None,
        "media_errors": number("media_errors"),
        "unsafe_shutdowns": number("unsafe_shutdowns"),
        "percentage_used": number("percentage_used"),
    }


def collect_device(name: str, smartctl: str | None, nvme: str | None) -> dict[str, Any]:
    base = Path("/sys/block") / name
    vendor = read_text(base / "device/vendor")
    model = read_text(base / "device/model")
    serial = read_text(base / "device/serial")
    model_text = " ".join(x for x in (vendor, model) if x).strip()
    real_sysfs = str((Path("/sys/class/block") / name).resolve())
    lowered = f"{model_text} {real_sysfs}".lower()
    virtual = "/virtual/" in lowered or "blockvolume" in lowered or "virtio" in lowered
    row: dict[str, Any] = {
        "name": name,
        "model": model_text or None,
        "serial": serial or None,
        "size": (read_int(base / "size") or 0) * 512,
        "rotational": read_text(base / "queue/rotational") == "1",
        "read_only": read_text(base / "ro") == "1",
        "io_errors": read_int(base / "device/ioerr_cnt"),
        "device_state": read_text(base / "device/state") or None,
        "virtual": virtual,
        "source_kind": "kernel-counters",
        "smart_capability": "unknown",
    }
    smart: dict[str, Any] | None = None
    dev = f"/dev/{name}"
    if smartctl and Path(dev).exists():
        raw = run_json([smartctl, "-j", "-a", dev])
        if raw and smartctl_supported(raw):
            smart = normalize_smartctl(raw)
            row["source_kind"] = "smartctl"
            row["smart_capability"] = "available"
    if smart is None and nvme and name.startswith("nvme") and Path(dev).exists():
        raw = run_json([nvme, "smart-log", "-o", "json", dev])
        if raw:
            smart = normalize_nvme(raw)
            row["source_kind"] = "nvme-cli"
            row["smart_capability"] = "available"
    if smart is None:
        row["smart_capability"] = "unavailable" if virtual else "collector-unavailable"
        smart = {
            "health": None,
            "temperature": None,
            "power_on_hours": None,
            "reallocated_sectors": None,
            "pending_sectors": None,
            "offline_uncorrectable": None,
            "media_errors": None,
            "unsafe_shutdowns": None,
            "percentage_used": None,
        }
    row.update(smart)
    return row


def decode_mount(value: str) -> str:
    return value.replace("\\040", " ").replace("\\011", "\t").replace("\\012", "\n").replace("\\134", "\\")


def filesystem_errors(device: str, fstype: str) -> int | None:
    name = Path(device).name
    if fstype.startswith("ext"):
        return read_int(Path("/sys/fs/ext4") / name / "errors_count")
    return None


def collect_filesystems() -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    try:
        lines = Path("/proc/self/mounts").read_text(encoding="utf-8").splitlines()
    except OSError:
        return rows
    seen: set[tuple[str, str]] = set()
    for line in lines:
        parts = line.split()
        if len(parts) < 4:
            continue
        device, mount, fstype, options = parts[:4]
        mount = decode_mount(mount)
        if not device.startswith("/dev/") or fstype not in SUPPORTED_FS:
            continue
        key = (device, mount)
        if key in seen:
            continue
        seen.add(key)
        try:
            sv = os.statvfs(mount)
        except OSError:
            continue
        total = sv.f_blocks * sv.f_frsize
        free = sv.f_bavail * sv.f_frsize
        inode_total = sv.f_files
        inode_free = sv.f_favail
        rows.append({
            "device": device,
            "mount": mount,
            "filesystem": fstype,
            "options": options,
            "read_only": "ro" in options.split(","),
            "total": total,
            "free": free,
            "used": max(total - free, 0),
            "inode_total": inode_total,
            "inode_free": inode_free,
            "inode_used": max(inode_total - inode_free, 0),
            "filesystem_errors": filesystem_errors(device, fstype),
        })
    return rows


def collect() -> dict[str, Any]:
    smartctl = shutil.which("smartctl")
    nvme = shutil.which("nvme")
    names: list[str] = []
    try:
        names = sorted(p.name for p in Path("/sys/block").iterdir())
    except OSError:
        pass
    devices = [
        collect_device(name, smartctl, nvme)
        for name in names
        if not name.startswith(SKIP_BLOCK_PREFIXES)
    ]
    return {
        "v": VERSION,
        "observed": int(time.time()),
        "collector": "shnas-storage-health",
        "tools": {"smartctl": bool(smartctl), "nvme": bool(nvme)},
        "devices": devices,
        "filesystems": collect_filesystems(),
    }


def atomic_json(path: Path, payload: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, temp_name = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            json.dump(payload, handle, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
            handle.write("\n")
            handle.flush()
            os.fsync(handle.fileno())
        os.chmod(temp_name, 0o644)
        os.replace(temp_name, path)
        directory_fd = os.open(path.parent, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
        try:
            os.fsync(directory_fd)
        finally:
            os.close(directory_fd)
    finally:
        try:
            os.unlink(temp_name)
        except FileNotFoundError:
            pass


def append_history(path: Path, payload: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    line = json.dumps(payload, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    try:
        existing = path.read_text(encoding="utf-8").splitlines()
    except OSError:
        existing = []
    existing.append(line)
    existing = existing[-MAX_HISTORY:]
    fd, temp_name = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            handle.write("\n".join(existing) + "\n")
            handle.flush()
            os.fsync(handle.fileno())
        os.chmod(temp_name, 0o644)
        os.replace(temp_name, path)
    finally:
        try:
            os.unlink(temp_name)
        except FileNotFoundError:
            pass


def selftest() -> None:
    ata = {
        "smart_status": {"passed": True},
        "temperature": {"current": 41},
        "power_on_time": {"hours": 120},
        "ata_smart_attributes": {"table": [
            {"id": 5, "raw": {"value": 2}},
            {"id": 197, "raw": {"value": 1}},
            {"id": 198, "raw": {"value": 0}},
        ]},
    }
    assert smartctl_supported(ata) is True
    assert smartctl_supported({"smart_support": {"available": False}, "smartctl": {"exit_status": 2}}) is False
    parsed = normalize_smartctl(ata)
    assert parsed["health"] == "PASSED"
    assert parsed["temperature"] == 41
    assert parsed["reallocated_sectors"] == 2
    assert parsed["pending_sectors"] == 1
    nv = normalize_nvme({"critical_warning": 0, "temperature": 38, "media_errors": 0, "unsafe_shutdowns": 3, "percentage_used": 7})
    assert nv["health"] == "PASSED" and nv["percentage_used"] == 7
    print(json.dumps({"selftest": "ok"}, sort_keys=True))


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT)
    parser.add_argument("--history", type=Path, default=DEFAULT_HISTORY)
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args()
    if args.selftest:
        selftest()
        return 0
    payload = collect()
    atomic_json(args.output, payload)
    append_history(args.history, payload)
    print(json.dumps({
        "observed": payload["observed"],
        "devices": len(payload["devices"]),
        "filesystems": len(payload["filesystems"]),
        "smartctl": payload["tools"]["smartctl"],
        "nvme": payload["tools"]["nvme"],
        "output": str(args.output),
    }, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
