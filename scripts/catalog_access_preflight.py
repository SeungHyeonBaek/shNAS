#!/usr/bin/env python3
"""Inspect catalog path permissions only; never open SQLite, read content or elevate privileges."""
from __future__ import annotations
import argparse
import json
import os
from pathlib import Path
import stat
from typing import Any


def inspect_access(database: Path) -> dict[str, Any]:
    raw_path = Path(database)
    path = Path(os.path.abspath(os.fspath(database)))
    result: dict[str, Any] = {
        'v': 1, 'status': 'unavailable', 'code': '',
        'effective_uid': os.geteuid(), 'effective_gid': os.getegid(),
        'database_opened': False, 'file_contents_read': False,
        'sqlite_query_executed': False, 'permissions_changed': False,
        'privilege_elevation_attempted': False, 'checks': [],
    }
    def finish(status: str, code: str, action: str) -> dict[str, Any]:
        result.update(status=status, code=code, next_action=action)
        return result
    def access(p: Path, mode: int) -> bool:
        return os.access(p, mode, effective_ids=True)
    if '..' in raw_path.parts:
        return finish('unavailable', 'catalog-parent-traversal-not-accepted', 'select-reviewed-direct-catalog-path')
    parents = list(reversed(path.parents))
    try:
        for parent in parents:
            metadata = parent.lstat()
            if stat.S_ISLNK(metadata.st_mode):
                return finish('unavailable', 'catalog-parent-is-symlink', 'select-reviewed-direct-catalog-path')
            if not stat.S_ISDIR(metadata.st_mode):
                return finish('unavailable', 'catalog-parent-not-directory', 'check-catalog-path')
            if not access(parent, os.X_OK):
                result['checks'].append({'name': 'parent-search-permission', 'passed': False})
                return finish('permission-denied', 'catalog-directory-not-searchable', 'use-authorized-service-identity-do-not-relax-permissions')
        result['checks'].append({'name': 'parent-search-permission', 'passed': True})
        metadata = path.lstat()
        if not stat.S_ISREG(metadata.st_mode):
            return finish('unavailable', 'catalog-not-regular-file', 'select-existing-regular-catalog-file')
        readable = access(path, os.R_OK)
        result['checks'].append({'name': 'catalog-read-permission', 'passed': readable})
        if not readable:
            return finish('permission-denied', 'catalog-file-not-readable', 'use-authorized-service-identity-do-not-relax-permissions')
        sidecars = []
        for suffix in ('-wal', '-shm'):
            sibling = path.with_name(path.name + suffix)
            try:
                meta = sibling.lstat()
            except FileNotFoundError:
                sidecars.append({'kind': suffix[1:], 'observed': False})
                continue
            regular = stat.S_ISREG(meta.st_mode)
            readable = regular and access(sibling, os.R_OK)
            sidecars.append({'kind': suffix[1:], 'observed': True, 'regular_file': regular, 'readable': readable})
        result['sidecars'] = sidecars
        if any(s.get('observed') and not s.get('readable') for s in sidecars):
            return finish('unavailable', 'catalog-sidecar-access-unavailable', 'check-database-and-wal-access-with-authorized-service-identity')
        return finish('access-ready', 'filesystem-access-only', 'run-read-only-diagnostic-no-integrity-or-recovery-assurance-inferred')
    except PermissionError:
        return finish('permission-denied', 'catalog-metadata-permission-denied', 'use-authorized-service-identity-do-not-relax-permissions')
    except FileNotFoundError:
        return finish('unavailable', 'catalog-path-not-found', 'select-existing-path-do-not-create-or-migrate-database')
    except (OSError, ValueError):
        return finish('unavailable', 'catalog-path-inspection-failed', 'inspect-filesystem-access-with-authorized-service-identity')


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--db', type=Path, required=True)
    args = parser.parse_args()
    report = inspect_access(args.db)
    print(json.dumps(report, ensure_ascii=False, indent=2))
    return 0 if report['status'] == 'access-ready' else 2


if __name__ == '__main__':
    raise SystemExit(main())
