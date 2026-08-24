#!/bin/sh
set -eu

if [ "$(id -u)" -ne 0 ]; then
  echo "install-shnas-storage-health: run as root" >&2
  exit 1
fi

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
PROJECT_ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
COLLECTOR="$PROJECT_ROOT/scripts/storage_health_collector.py"
SERVICE="$PROJECT_ROOT/deploy/systemd/shnas-storage-health.service"
TIMER="$PROJECT_ROOT/deploy/systemd/shnas-storage-health.timer"

for path in "$COLLECTOR" "$SERVICE" "$TIMER"; do
  [ -f "$path" ] || { echo "missing required file: $path" >&2; exit 1; }
done

install -d -m 0755 /usr/local/libexec/shnas
install -o root -g root -m 0755 "$COLLECTOR" /usr/local/libexec/shnas/storage_health_collector.py
install -o root -g root -m 0644 "$SERVICE" /etc/systemd/system/shnas-storage-health.service
install -o root -g root -m 0644 "$TIMER" /etc/systemd/system/shnas-storage-health.timer

systemctl daemon-reload
systemctl enable --now shnas-storage-health.timer
systemctl start shnas-storage-health.service
systemctl is-active --quiet shnas-storage-health.timer

printf '%s\n' "shNAS storage health collector installed."
if ! command -v smartctl >/dev/null 2>&1; then
  printf '%s\n' "note: smartctl is unavailable; physical SMART health will remain UNKNOWN unless the device is virtual."
fi
if ! command -v nvme >/dev/null 2>&1; then
  printf '%s\n' "note: nvme-cli is unavailable; NVMe health will remain UNKNOWN for NVMe devices."
fi
