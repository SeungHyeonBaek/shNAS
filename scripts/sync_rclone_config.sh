#!/usr/bin/env bash
# Synchronize an operator-updated source, preserving a newer refreshed runtime.
set -euo pipefail
umask 077
REPO=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
SRC="${SHNAS_RCLONE_SOURCE:-$REPO/secrets/rclone.conf}"
DST_DIR="${SHNAS_RCLONE_RUNTIME_DIR:-$REPO/data/.shnas-rclone}"
RCLONE_BIN="${SHNAS_RCLONE_BIN:-/usr/bin/rclone}"
DST="$DST_DIR/rclone.conf"
install -d -o 1000 -g 1000 -m 0700 "$DST_DIR"
exec 9>"$DST_DIR/.sync.lock"
flock -x 9
if [ ! -f "$SRC" ]; then
  echo "rclone-source-missing: preserving runtime; explicit revocation required" >&2
  exit 1
fi
if [ -f "$DST" ] && [ "$DST" -nt "$SRC" ]; then
  echo "rclone-runtime-newer: preserving refreshed runtime"
  exit 0
fi
# This checks syntax, not OAuth validity. Readiness/probe reports auth failures.
if [ ! -x "$RCLONE_BIN" ] || ! "$RCLONE_BIN" --config "$SRC" listremotes >/dev/null 2>&1; then
  echo "rclone-config-invalid: keeping last known-good runtime copy" >&2
  exit 1
fi
tmp=$(mktemp "$DST_DIR/.rclone.conf.XXXXXX")
trap 'rm -f "$tmp"' EXIT
cat "$SRC" > "$tmp"
chown 1000:1000 "$tmp"
chmod 0600 "$tmp"
mv -f "$tmp" "$DST"
trap - EXIT
echo "rclone runtime configuration synchronized"
