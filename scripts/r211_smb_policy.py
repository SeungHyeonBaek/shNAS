#!/usr/bin/env python3
"""Check the reviewed single-share Compose policy without reading credentials.

This is a static source policy check. It does not replace Docker Compose config,
Samba testparm, or an authenticated SMB wire test on the built image.
"""
from __future__ import annotations
import argparse
import fnmatch
import json
from pathlib import Path
import re


def validate(source: str) -> list[str]:
    lines = source.splitlines()
    start = next(i for i, line in enumerate(lines) if line == "  samba:")
    end = next((i for i in range(start + 1, len(lines))
                if re.match(r"^(?:  [A-Za-z0-9_-]+:|[^ #])", lines[i])), len(lines))
    block = "\n".join(lines[start:end])
    checks: list[str] = []

    def check(condition: bool, label: str) -> None:
        if not condition:
            raise AssertionError(label)
        checks.append(label)

    exports = re.findall(r"^      SAMBA_VOLUME_CONFIG_([^:]+): (.+)$", block, re.M)
    check(len(exports) == 1 and exports[0][0] == "shared", "exactly one shared export")
    # A quoted scalar is deliberate: a source format change must get reviewed.
    config = json.loads(exports[0][1])
    parts = [item.strip() for item in config.split(";")]
    check(parts[0] == "[shared]", "share name matches the sole export")
    settings = dict(tuple(part.strip() for part in item.split("=", 1)) for item in parts[1:])
    check(settings.get("path") == "/shares/shared", "export root is shared only")
    mounts = re.findall(r"^      - (.+)$", block, re.M)
    check(set(mounts) == {"${NAS_DATA_ROOT:-/srv/shnas-data}/shared:/shares/shared",
                          "samba-state:/var/lib/samba"}, "NAS homes and system state are not mounted")
    check(settings.get("valid users") == "shnasadmin" and settings.get("guest ok") == "no",
          "explicit separate SMB account and guest rejection")
    check(settings.get("force user") == "shnasfs" and settings.get("force group") == "shnas",
          "current shared administrator identity is explicit")
    patterns = settings.get("veto files", "").split("/")
    required = {".trash", ".versions", ".uploads", ".thumbs", ".previews", ".shnas-sync-state", ".zfs"}
    check(required.issubset(patterns), "all reserved namespace names are vetoed")
    check(settings.get("delete veto files") == "no", "parent deletion cannot delete vetoed metadata")
    check(settings.get("follow symlinks") == "no" and settings.get("wide links") == "no",
          "symlink export traversal is disabled")
    matches = lambda name: any(fnmatch.fnmatchcase(name, pattern) for pattern in patterns if pattern)
    check(all(matches(name) for name in [".report." + "a" * 32 + ".part",
                                        ".report." + "b" * 32 + ".copy", ".dav-" + "x" * 22]),
          "staging filename shapes have explicit veto masks")
    check(all(not matches(name) for name in [".env", ".gitignore", ".config", ".report.part"]),
          "ordinary dot names are not vetoed")
    return checks


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compose", type=Path, default=Path(__file__).resolve().parents[1] / "compose.yaml")
    args = parser.parse_args()
    checks = validate(args.compose.read_text())
    print(json.dumps({"passed": len(checks), "checks": checks,
                      "scope": "static Compose source policy; no daemon or network test"}, indent=2))


if __name__ == "__main__":
    main()
