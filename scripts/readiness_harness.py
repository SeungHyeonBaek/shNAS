#!/usr/bin/env python3
"""Isolated shNAS readiness dataset/manifest harness.

All mutating operations are confined below SHNAS_READINESS_ROOT
(default: /tmp/shnas-readiness). The harness is intentionally stdlib-only so
it can run on the NAS host without installing packages.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import stat
import sys
import time
import zipfile
from pathlib import Path

DEFAULT_BASE = Path(os.environ.get("SHNAS_READINESS_ROOT", "/tmp/shnas-readiness"))
FIXED_MTIME_NS = 1_704_067_200_000_000_000  # 2024-01-01T00:00:00Z
CHUNK = 1024 * 1024


def _resolved(path: Path) -> Path:
    return path.expanduser().resolve(strict=False)


def _base() -> Path:
    base = _resolved(DEFAULT_BASE)
    if str(base) in {"/", "/tmp", "/home", "/home/ubuntu", "/home/ubuntu/my"}:
        raise RuntimeError(f"unsafe readiness root: {base}")
    return base


def require_isolated(path: Path, *, allow_base: bool = True) -> Path:
    base = _base()
    resolved = _resolved(path)
    if resolved != base and base not in resolved.parents:
        raise RuntimeError(f"refusing path outside isolated readiness root: {resolved}")
    if resolved == base and not allow_base:
        raise RuntimeError("operation requires a run directory below readiness root")
    return resolved


def safe_run_dir(run_id: str) -> Path:
    if not run_id or any(c not in "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_" for c in run_id):
        raise RuntimeError("run id must contain only A-Z, a-z, 0-9, '-' or '_'")
    return require_isolated(_base() / f"run-{run_id}", allow_base=False)


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        while True:
            block = handle.read(CHUNK)
            if not block:
                break
            digest.update(block)
    return digest.hexdigest()


def write_bytes(path: Path, payload: bytes, mode: int = 0o640) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(payload)
    os.chmod(path, mode)
    os.utime(path, ns=(FIXED_MTIME_NS, FIXED_MTIME_NS), follow_symlinks=False)


def make_minimal_pdf() -> bytes:
    # Small deterministic one-page PDF; sufficient for file-type coverage.
    body = (
        b"%PDF-1.4\n"
        b"1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n"
        b"2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n"
        b"3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 144]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>endobj\n"
        b"4 0 obj<</Length 44>>stream\nBT /F1 18 Tf 30 80 Td (shNAS readiness) Tj ET\nendstream endobj\n"
        b"5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\n"
        b"xref\n0 6\n0000000000 65535 f \n"
        b"trailer<</Root 1 0 R/Size 6>>\nstartxref\n0\n%%EOF\n"
    )
    return body


def make_minimal_docx(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr(
            "[Content_Types].xml",
            '<?xml version="1.0" encoding="UTF-8"?>'
            '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
            '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
            '<Default Extension="xml" ContentType="application/xml"/>'
            '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
            "</Types>",
        )
        zf.writestr(
            "_rels/.rels",
            '<?xml version="1.0" encoding="UTF-8"?>'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
            "</Relationships>",
        )
        zf.writestr(
            "word/document.xml",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
            '<w:body><w:p><w:r><w:t>shNAS readiness 문서</w:t></w:r></w:p></w:body></w:document>',
        )
    os.chmod(path, 0o640)
    os.utime(path, ns=(FIXED_MTIME_NS, FIXED_MTIME_NS), follow_symlinks=False)


def make_hwpx_fixture(path: Path) -> None:
    # A deterministic ZIP-shaped HWPX fixture for backup/path coverage. It is
    # not used to validate rHWP format semantics; only storage fidelity.
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("mimetype", "application/hwp+zip")
        zf.writestr("Contents/section0.xml", '<section><p>shNAS readiness HWPX fixture</p></section>')
    os.chmod(path, 0o600)
    os.utime(path, ns=(FIXED_MTIME_NS, FIXED_MTIME_NS), follow_symlinks=False)


def apply_dir_metadata(root: Path) -> None:
    directories = sorted((p for p in root.rglob("*") if p.is_dir()), key=lambda p: len(p.parts), reverse=True)
    directories.append(root)
    for path in directories:
        os.chmod(path, 0o750 if path.name != "private" else 0o700)
        os.utime(path, ns=(FIXED_MTIME_NS, FIXED_MTIME_NS), follow_symlinks=False)


def generate_dataset(source: Path) -> None:
    source = require_isolated(source, allow_base=False)
    if source.exists():
        raise RuntimeError(f"source already exists: {source}")
    source.mkdir(parents=True, mode=0o750)

    write_bytes(source / "small" / "empty.txt", b"")
    write_bytes(source / "small" / "hello.txt", ("shNAS readiness\n" * 256).encode("utf-8"))
    for index in range(1024):
        write_bytes(source / "fanout" / f"item-{index:04d}.txt", f"readiness-{index:04d}\n".encode("ascii"))
    write_bytes(source / "unicode" / "한글 폴더" / "문서 이름.txt", "한글/Unicode 경로 검증\n".encode("utf-8"))
    write_bytes(source / "nested" / "a" / "b" / "c" / "deep.bin", bytes(range(256)) * 4096)
    write_bytes(source / "private" / "secret.bin", hashlib.sha256(b"readiness-secret").digest() * 2048, mode=0o600)
    write_bytes(source / "documents" / "sample.pdf", make_minimal_pdf())
    make_minimal_docx(source / "documents" / "sample.docx")
    make_hwpx_fixture(source / "documents" / "sample.hwpx")

    sparse = source / "large" / "sparse-16m.bin"
    sparse.parent.mkdir(parents=True, exist_ok=True)
    with sparse.open("wb") as handle:
        handle.write(b"SHNAS-BEGIN\n")
        handle.seek(16 * 1024 * 1024 - 12)
        handle.write(b"SHNAS-END!!\n")
    os.chmod(sparse, 0o640)
    os.utime(sparse, ns=(FIXED_MTIME_NS, FIXED_MTIME_NS), follow_symlinks=False)

    apply_dir_metadata(source)


def manifest_for(root: Path) -> dict:
    root = require_isolated(root, allow_base=False)
    if not root.is_dir():
        raise RuntimeError(f"not a directory: {root}")
    entries: list[dict] = []
    paths = [root] + sorted(root.rglob("*"), key=lambda p: p.relative_to(root).as_posix())
    for path in paths:
        info = path.lstat()
        if stat.S_ISLNK(info.st_mode):
            raise RuntimeError(f"symlink forbidden in readiness dataset: {path}")
        rel = "." if path == root else path.relative_to(root).as_posix()
        if path.is_dir():
            entries.append(
                {
                    "path": rel,
                    "type": "dir",
                    "mode": stat.S_IMODE(info.st_mode),
                    "mtime_ns": info.st_mtime_ns,
                }
            )
        elif path.is_file():
            entries.append(
                {
                    "path": rel,
                    "type": "file",
                    "size": info.st_size,
                    "sha256": sha256_file(path),
                    "mode": stat.S_IMODE(info.st_mode),
                    "mtime_ns": info.st_mtime_ns,
                }
            )
        else:
            raise RuntimeError(f"unsupported special file: {path}")
    canonical = json.dumps(entries, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return {
        "version": 1,
        "root": str(root),
        "created": int(time.time()),
        "entry_count": len(entries),
        "inventory_sha256": hashlib.sha256(canonical).hexdigest(),
        "entries": entries,
    }


def save_manifest(root: Path, destination: Path) -> dict:
    data = manifest_for(root)
    destination = require_isolated(destination, allow_base=False)
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.write_text(json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return data


def load_manifest(path: Path) -> dict:
    path = require_isolated(path, allow_base=False)
    data = json.loads(path.read_text(encoding="utf-8"))
    if data.get("version") != 1 or not isinstance(data.get("entries"), list):
        raise RuntimeError("invalid readiness manifest")
    return data


def compare_manifest(expected_path: Path, actual_root: Path, strict_metadata: bool) -> tuple[list[str], list[str]]:
    expected = load_manifest(expected_path)
    actual = manifest_for(actual_root)
    e = {item["path"]: item for item in expected["entries"]}
    a = {item["path"]: item for item in actual["entries"]}
    content_errors: list[str] = []
    metadata_errors: list[str] = []

    for path in sorted(set(e) | set(a)):
        if path not in e:
            content_errors.append(f"unexpected: {path}")
            continue
        if path not in a:
            content_errors.append(f"missing: {path}")
            continue
        left, right = e[path], a[path]
        if left["type"] != right["type"]:
            content_errors.append(f"type: {path}: {left['type']} != {right['type']}")
            continue
        if left["type"] == "file":
            if left.get("size") != right.get("size"):
                content_errors.append(f"size: {path}: {left.get('size')} != {right.get('size')}")
            if left.get("sha256") != right.get("sha256"):
                content_errors.append(f"sha256: {path}")
        if left.get("mode") != right.get("mode"):
            metadata_errors.append(f"mode: {path}: {oct(left.get('mode', 0))} != {oct(right.get('mode', 0))}")
        if left.get("mtime_ns") != right.get("mtime_ns"):
            metadata_errors.append(f"mtime: {path}: {left.get('mtime_ns')} != {right.get('mtime_ns')}")

    if not strict_metadata:
        return content_errors, metadata_errors
    return content_errors + metadata_errors, metadata_errors


def create_run(run_id: str) -> dict:
    run = safe_run_dir(run_id)
    if run.exists():
        raise RuntimeError(f"run already exists: {run}")
    run.mkdir(parents=True, mode=0o700)
    source = run / "source"
    restore = run / "restore"
    backup = run / "backup"
    generate_dataset(source)
    restore.mkdir(mode=0o700)
    backup.mkdir(mode=0o700)
    manifest = run / "source-manifest.json"
    data = save_manifest(source, manifest)
    return {
        "run": str(run),
        "source": str(source),
        "restore": str(restore),
        "backup": str(backup),
        "manifest": str(manifest),
        "entry_count": data["entry_count"],
        "inventory_sha256": data["inventory_sha256"],
    }


def clean_run(run_id: str) -> None:
    run = safe_run_dir(run_id)
    if not run.name.startswith("run-"):
        raise RuntimeError("refusing to clean non-run directory")
    if run.exists():
        shutil.rmtree(run)


def selftest() -> None:
    run_id = f"selftest-{os.getpid()}"
    info = create_run(run_id)
    try:
        source = Path(info["source"])
        restore = Path(info["restore"])
        restore.rmdir()
        shutil.copytree(source, restore, copy_function=shutil.copy2)
        errors, metadata = compare_manifest(Path(info["manifest"]), restore, strict_metadata=True)
        if errors:
            raise RuntimeError("strict copy selftest failed: " + "; ".join(errors[:5]))
        target = restore / "small" / "hello.txt"
        target.write_bytes(b"corrupted\n")
        content_errors, _ = compare_manifest(Path(info["manifest"]), restore, strict_metadata=False)
        if not any(item.startswith("size:") or item.startswith("sha256:") for item in content_errors):
            raise RuntimeError("corruption selftest was not detected")
        print(json.dumps({"selftest": "ok", "metadata_differences": len(metadata)}, sort_keys=True))
    finally:
        clean_run(run_id)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("create", help="create an isolated synthetic readiness run")
    p.add_argument("--run-id", required=True)

    p = sub.add_parser("manifest", help="write a manifest for a path inside the readiness root")
    p.add_argument("root", type=Path)
    p.add_argument("output", type=Path)

    p = sub.add_parser("compare", help="compare a restored tree to a saved manifest")
    p.add_argument("manifest", type=Path)
    p.add_argument("root", type=Path)
    p.add_argument("--strict-metadata", action="store_true")

    p = sub.add_parser("clean", help="remove one isolated run directory")
    p.add_argument("--run-id", required=True)

    sub.add_parser("selftest", help="exercise guard, manifest, metadata and corruption detection")

    args = parser.parse_args()
    try:
        if args.command == "create":
            print(json.dumps(create_run(args.run_id), ensure_ascii=False, indent=2, sort_keys=True))
        elif args.command == "manifest":
            print(json.dumps(save_manifest(args.root, args.output), ensure_ascii=False, indent=2, sort_keys=True))
        elif args.command == "compare":
            errors, metadata = compare_manifest(args.manifest, args.root, args.strict_metadata)
            print(json.dumps({"ok": not errors, "errors": errors, "metadata_differences": metadata}, ensure_ascii=False, indent=2, sort_keys=True))
            return 0 if not errors else 2
        elif args.command == "clean":
            clean_run(args.run_id)
        elif args.command == "selftest":
            selftest()
    except Exception as exc:  # safe CLI boundary
        print(f"readiness-harness: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
