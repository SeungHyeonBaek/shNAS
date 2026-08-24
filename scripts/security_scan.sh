#!/usr/bin/env bash
set -euo pipefail

TRIVY_IMAGE='aquasec/trivy@sha256:7cced7cae583819fc7806d4cbc0dbbc7cad18b99f7d3e235192e6da8c091045c'

usage() {
  echo "usage: $0 REPO OUTPUT_DIR IMAGE [IMAGE ...]" >&2
  exit 64
}

[ "$#" -ge 3 ] || usage
REPO=$(readlink -f "$1")
OUT=$(readlink -m "$2")
shift 2
IMAGES=("$@")
CACHE_DIR=${SHNAS_TRIVY_CACHE:-/tmp/shnas-phase8-trivy-cache}

[ -d "$REPO" ] || { echo "repo-not-found:$REPO" >&2; exit 65; }
[ -f "$REPO/rust/Cargo.lock" ] || { echo "cargo-lock-not-found:$REPO/rust/Cargo.lock" >&2; exit 65; }
mkdir -p "$OUT" "$CACHE_DIR"

# Pull by immutable digest. No package is installed on the host.
docker pull "$TRIVY_IMAGE" >/dev/null

# Source dependency scan: read-only repository mount, vulnerability scanner only.
docker run --rm \
  -v "$CACHE_DIR:/root/.cache" \
  -v "$REPO:/src:ro" \
  -v "$OUT:/out" \
  "$TRIVY_IMAGE" fs --skip-version-check --scanners vuln \
  --format json --output /out/source-rust.json /src/rust

for image in "${IMAGES[@]}"; do
  docker image inspect "$image" >/dev/null
  safe=$(printf '%s' "$image" | sed 's/[^A-Za-z0-9._-]/_/g')
  docker run --rm \
    -v "$CACHE_DIR:/root/.cache" \
    -v /var/run/docker.sock:/var/run/docker.sock:ro \
    -v "$OUT:/out" \
    "$TRIVY_IMAGE" image --skip-version-check --scanners vuln \
    --format json --output "/out/image-${safe}.json" "$image"
done

python3 - "$OUT" "$TRIVY_IMAGE" <<'PY'
import collections
import hashlib
import json
import pathlib
import sys

out = pathlib.Path(sys.argv[1])
scanner = sys.argv[2]
reports = sorted([out / "source-rust.json", *out.glob("image-*.json")])
summary = {
    "format": 1,
    "scanner": scanner,
    "policy": "fail on any HIGH or CRITICAL vulnerability",
    "reports": [],
    "totals": {},
}
totals = collections.Counter()
blockers = []
for path in reports:
    doc = json.loads(path.read_text())
    vulns = []
    for result in doc.get("Results") or []:
        vulns.extend(result.get("Vulnerabilities") or [])
    counts = collections.Counter((v.get("Severity") or "UNKNOWN").upper() for v in vulns)
    totals.update(counts)
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    fixed = sum(1 for v in vulns if v.get("FixedVersion"))
    row = {
        "file": path.name,
        "sha256": digest,
        "vulnerabilities": len(vulns),
        "severity": dict(sorted(counts.items())),
        "fixed_available": fixed,
    }
    summary["reports"].append(row)
    for v in vulns:
        sev = (v.get("Severity") or "UNKNOWN").upper()
        if sev in {"HIGH", "CRITICAL"}:
            blockers.append({
                "report": path.name,
                "severity": sev,
                "id": v.get("VulnerabilityID"),
                "package": v.get("PkgName"),
                "installed": v.get("InstalledVersion"),
                "fixed": v.get("FixedVersion"),
            })
summary["totals"] = dict(sorted(totals.items()))
summary["blockers"] = blockers
summary["state"] = "pass" if not blockers else "fail"
payload = json.dumps(summary, sort_keys=True, indent=2) + "\n"
summary_path = out / "summary.json"
summary_path.write_text(payload)
print(payload, end="")
print("summary_sha256=" + hashlib.sha256(summary_path.read_bytes()).hexdigest())
if blockers:
    raise SystemExit(2)
PY
