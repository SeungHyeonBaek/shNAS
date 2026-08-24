#!/usr/bin/env bash
set -euo pipefail
SRC="${SHNAS_RCLONE_SOURCE:-/home/ubuntu/my/shNAS/secrets/rclone.conf}"
DST_DIR="${SHNAS_RCLONE_RUNTIME_DIR:-/home/ubuntu/my/shNAS/data/.shnas-rclone}"
RCLONE_BIN="${SHNAS_RCLONE_BIN:-/usr/bin/rclone}"
DST="$DST_DIR/rclone.conf"
install -d -o 1000 -g 1000 -m 0700 "$DST_DIR"
if [ ! -f "$SRC" ]; then
  rm -f "$DST"
  echo "rclone runtime config cleared"
  exit 0
fi
if [ ! -x "$RCLONE_BIN" ] || ! "$RCLONE_BIN" --config "$SRC" listremotes >/dev/null 2>&1; then
  echo "rclone-config-invalid: keeping last known-good runtime copy" >&2
  exit 1
fi
tmp=$(mktemp "$DST_DIR/.rclone.conf.XXXXXX")
trap 'rm -f "$tmp"' EXIT
cat "$SRC" > "$tmp"
chown 1000:1000 "$tmp"
chmod 0400 "$tmp"
mv -f "$tmp" "$DST"
trap - EXIT
printf 'synced %s\n' "$DST"
