#!/bin/sh
set -eu
PROJECT_ROOT=${SHNAS_PROJECT_ROOT:-/home/ubuntu/my/shNAS}
DATA_ROOT=${NAS_DATA_ROOT:-$PROJECT_ROOT/data}
IMAGE=${SHNAS_MAINTENANCE_IMAGE:-shnas-rust:all-features-20260818-r116-maint-rclone-gate}
CONFIG_DIR=$DATA_ROOT/.shnas-rclone
CONFIG=$CONFIG_DIR/rclone.conf
REMOTE_ROOT=${SHNAS_GDRIVE_BACKUP_ROOT:-gdrive:shNAS-Backups}
sudo -n test -r "$CONFIG" || { echo "rclone runtime config is unavailable" >&2; exit 2; }
keys=$(docker run --rm --user 0:0 --entrypoint sh -v "$CONFIG_DIR:/run/shnas-rclone:ro" "$IMAGE" -lc "rclone --config /run/shnas-rclone/rclone.conf config redacted | sed -n '/^\\[gdrive\\]$/,/^\\[/p' | grep -E '^(client_id|client_secret) = ' | cut -d' ' -f1 || true")
printf '%s\n' "$keys" | grep -qx client_id || { echo "custom Google Drive OAuth client_id is required before backup resume" >&2; exit 3; }
printf '%s\n' "$keys" | grep -qx client_secret || { echo "custom Google Drive OAuth client_secret is required before backup resume" >&2; exit 3; }
tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
printf 'shNAS Google Drive backup resume probe\n' > "$tmp"
docker run --rm --user 0:0 --entrypoint sh \
  -e RCLONE_TPSLIMIT=1 -e RCLONE_TPSLIMIT_BURST=1 \
  -e RCLONE_DRIVE_PACER_MIN_SLEEP=1s -e RCLONE_DRIVE_PACER_BURST=1 \
  -v "$CONFIG_DIR:/run/shnas-rclone:ro" -v "$tmp:/tmp/probe:ro" "$IMAGE" -lc \
  'set -eu; target='"$REMOTE_ROOT"'/.shnas-health/resume-probe; rclone --config /run/shnas-rclone/rclone.conf --retries 2 --low-level-retries 3 copyto /tmp/probe "$target"; sleep 2; rclone --config /run/shnas-rclone/rclone.conf --retries 2 --low-level-retries 3 cat "$target" --count 4096 | cmp - /tmp/probe'
cd "$PROJECT_ROOT"
sudo -n python3 - <<'PY'
import sqlite3,time
p='data/.shnas.db'; now=int(time.time()); c=sqlite3.connect(p)
rows=c.execute("select id from backup_schedules where deleted=0 and enabled=0 and last_state='paused-google-drive-rate-limit' and target like 'rclone://gdrive/%' order by case scope when 'vaults' then 0 when 'shared' then 1 when 'system' then 3 else 2 end,id").fetchall()
for idx,(sid,) in enumerate(rows):
    c.execute("update backup_schedules set enabled=1,next_run=?,last_state='resumed-after-gdrive-probe' where id=?",(now+idx*1200,sid))
c.execute("update backup_prune_jobs set retry_at=? where state in ('queued','planned') and target like 'rclone://gdrive/%'",(now+7200,))
c.commit(); print(f'resumed_schedules={len(rows)}')
PY
docker compose up -d --no-deps maintenance-controller >/dev/null
echo "Google Drive backup schedules resumed after OAuth and write/read verification"
