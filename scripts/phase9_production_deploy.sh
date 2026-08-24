#!/usr/bin/env bash
set -Eeuo pipefail

repo=/home/ubuntu/my/shNAS
stage=/tmp/shnas-phase9-rc-src-20260813-1001
image=shnas-rust:all-features-20260813-r96-phase9-rc-candidate
image_id=sha256:c290be33b1f52e11123470e7a9d8bc81d851c6cc9647fde538d68c07f692f39f
stable=shnas-rust:all-features-20260812-r90
stable_id=sha256:076f74ecd71c8ed212a861c331899113f7917260af5e076b0b5c75fff3bef0be
stamp=$(date +%Y%m%d-%H%M%S)
bundle=/home/ubuntu/shnas-deploy-backups/r96-$stamp
prod_db=$repo/data/.shnas.db
rollback_db=$bundle/quiesced-schema47.db
success=0
obs_was_active=0

mkdir -p "$bundle/source-before/rust"
cd "$repo"

# Freeze exact source/compose state before mutation. Never copy .env or user data.
sudo cp -a Dockerfile Dockerfile.docrender Dockerfile.pdf-engine compose.yaml "$bundle/source-before/"
sudo cp -a rust/Cargo.toml rust/Cargo.lock "$bundle/source-before/rust/"
sudo cp -a rust/src "$bundle/source-before/rust/"
sudo cp -a web "$bundle/source-before/"
git rev-parse HEAD > "$bundle/git-head.txt"
git status --porcelain=v1 > "$bundle/git-status.txt"

# Freeze current service/image mapping for audit/rollback.
docker compose --env-file .env config --format json > "$bundle/compose-before.json"
python3 - "$bundle/compose-before.json" "$bundle/rust-services-before.txt" "$bundle/other-services-before.txt" <<'PY'
import json,sys,pathlib
j=json.load(open(sys.argv[1])); rust=[]; other=[]
for name,cfg in j.get('services',{}).items():
    image=str(cfg.get('image') or '')
    (rust if image.startswith('shnas-rust:') else other).append(name)
pathlib.Path(sys.argv[2]).write_text('\n'.join(sorted(rust))+'\n')
pathlib.Path(sys.argv[3]).write_text('\n'.join(sorted(other))+'\n')
print('rust_before',sorted(rust)); print('other_before',sorted(other))
PY
mapfile -t rust_before < "$bundle/rust-services-before.txt"
mapfile -t other_before < "$bundle/other-services-before.txt"

if systemctl is-active --quiet shnas-observability.timer; then obs_was_active=1; sudo systemctl stop shnas-observability.timer; fi

rollback() {
  local rc=$?
  if [ "$success" = 1 ]; then return 0; fi
  echo "ROLLBACK_BEGIN rc=$rc" >&2
  set +e
  cd "$repo"
  docker compose --env-file .env stop >/tmp/shnas-r96-rollback-stop.log 2>&1
  # Restore source that references r90 and prior runtime configuration.
  sudo cp -a "$bundle/source-before/Dockerfile" "$bundle/source-before/Dockerfile.docrender" "$bundle/source-before/Dockerfile.pdf-engine" "$bundle/source-before/compose.yaml" "$repo/"
  sudo cp -a "$bundle/source-before/rust/Cargo.toml" "$bundle/source-before/rust/Cargo.lock" "$repo/rust/"
  sudo cp -a "$bundle/source-before/rust/src/." "$repo/rust/src/"
  sudo cp -a "$bundle/source-before/web/." "$repo/web/"
  sudo chown -R ubuntu:ubuntu "$repo/rust" "$repo/web" "$repo/Dockerfile" "$repo/Dockerfile.docrender" "$repo/Dockerfile.pdf-engine" "$repo/compose.yaml"
  # Restore the quiesced pre-migration DB with SQLite Backup API; do not delete WAL sidecars manually.
  if [ -s "$rollback_db" ]; then
    sudo python3 - "$rollback_db" "$prod_db" <<'PY'
import sqlite3,sys,os
src=sqlite3.connect(f'file:{sys.argv[1]}?mode=ro',uri=True); src.execute('pragma query_only=on')
dst=sqlite3.connect(sys.argv[2]); src.backup(dst); dst.execute('pragma wal_checkpoint(truncate)'); dst.commit(); dst.close(); src.close()
os.chown(sys.argv[2],1000,1000); os.chmod(sys.argv[2],0o600)
PY
  fi
  docker compose --env-file .env config --quiet
  # Recreate only Rust services from restored r90 compose. Start existing third-party containers without recreation.
  if [ ${#rust_before[@]} -gt 0 ]; then docker compose --env-file .env up -d --no-deps "${rust_before[@]}"; fi
  if [ ${#other_before[@]} -gt 0 ]; then docker compose --env-file .env start "${other_before[@]}"; fi
  if [ "$obs_was_active" = 1 ]; then sudo systemctl start shnas-observability.timer; fi
  for i in $(seq 1 60); do
    h=$(docker inspect shnas-web -f '{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}' 2>/dev/null || true)
    [ "$h" = healthy ] && break
    sleep 2
  done
  sudo python3 - "$prod_db" <<'PY'
import sqlite3,sys
c=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True); c.execute('pragma query_only=on')
print('rollback_db',c.execute('pragma quick_check').fetchone()[0],c.execute('select max(version) from schema_migrations').fetchone()[0],c.execute('select count(*) from users').fetchone()[0])
PY
  echo "ROLLBACK_END" >&2
  exit "$rc"
}
trap rollback ERR INT TERM

# Quiesce every Compose service before making the rollback DB.
docker compose --env-file .env stop
if docker compose --env-file .env ps -q | xargs -r docker inspect -f '{{.State.Running}}' | grep -q true; then
  echo 'compose-service-still-running-after-stop' >&2; false
fi

# Quiesced schema47 rollback DB. The backup is outside the NAS data tree.
sudo python3 - "$prod_db" "$rollback_db" <<'PY'
import sqlite3,sys,os,pathlib
prod,backup=sys.argv[1:]
s=sqlite3.connect(prod,timeout=10); s.execute('pragma wal_checkpoint(truncate)'); s.commit()
d=sqlite3.connect(backup); s.backup(d); d.commit(); d.close(); s.close()
os.chmod(backup,0o600)
c=sqlite3.connect(f'file:{backup}?mode=ro',uri=True); c.execute('pragma query_only=on')
state=(c.execute('pragma quick_check').fetchone()[0],c.execute('select max(version) from schema_migrations').fetchone()[0],c.execute('select count(*) from users').fetchone()[0]); print('rollback_state',state); assert state==('ok',47,7),state
PY
sudo sha256sum "$rollback_db" > "$bundle/quiesced-schema47.sha256"
sudo stat -c '%a %u:%g %s %n' "$rollback_db" > "$bundle/quiesced-schema47.stat"

# Overlay the exact isolated RC source. No deletion/reset/clean; other dirty files remain untouched.
# Use privileged copy because an earlier rollback may have inherited root-owned source metadata;
# normalize only the source paths touched by this release back to the repository owner afterwards.
sudo cp -a "$stage/rust/Cargo.toml" "$stage/rust/Cargo.lock" rust/
sudo cp -a "$stage/rust/src/." rust/src/
sudo cp -a "$stage/web/." web/
sudo cp -a "$stage/Dockerfile" "$stage/Dockerfile.docrender" "$stage/Dockerfile.pdf-engine" "$stage/compose.yaml" ./
sudo chown -R ubuntu:ubuntu rust web Dockerfile Dockerfile.docrender Dockerfile.pdf-engine compose.yaml
node --check web/app.js
node --check web/sw.js
docker compose --env-file .env config --quiet
git diff --check

test "$(docker image inspect "$image" -f '{{.Id}}')" = "$image_id"
test "$(docker run --rm --entrypoint sha256sum "$image" /usr/local/bin/shnas | awk '{print $1}')" = '1acb0ac84472ba8563c18456f96c872bb3bd4b61897209d8449abea4aa291f93'

# One-shot exact-image migration while all application services are stopped.
docker run --rm --env-file .env -e NAS_ROOT=/data -e NAS_DB=/data/.shnas.db -v "$repo/data:/data" "$image" shnas storage-health > "$bundle/migration.stdout.json"

sudo python3 - "$prod_db" <<'PY'
import sqlite3,sys,os
c=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True); c.execute('pragma query_only=on')
state=(c.execute('pragma quick_check').fetchone()[0],c.execute('select max(version) from schema_migrations').fetchone()[0],c.execute('select count(*) from users').fetchone()[0]); print('post_migration',state); assert state==('ok',49,7),state
st=os.stat(sys.argv[1]); assert st.st_mode & 0o777 == 0o600,(oct(st.st_mode & 0o777)); assert (st.st_uid,st.st_gid)==(1000,1000),(st.st_uid,st.st_gid)
PY

# Derive new service groups from exact RC compose.
docker compose --env-file .env config --format json > "$bundle/compose-r96.json"
python3 - "$bundle/compose-r96.json" "$bundle/rust-services-r96.txt" "$bundle/other-services-r96.txt" <<'PY'
import json,sys,pathlib
j=json.load(open(sys.argv[1])); rust=[]; other=[]
for name,cfg in j.get('services',{}).items():
    image=str(cfg.get('image') or '')
    (rust if image=='shnas-rust:all-features-20260813-r96-phase9-rc-candidate' else other).append(name)
assert rust, 'no-r96-services-found'
pathlib.Path(sys.argv[2]).write_text('\n'.join(sorted(rust))+'\n'); pathlib.Path(sys.argv[3]).write_text('\n'.join(sorted(other))+'\n')
print('rust_r96',sorted(rust)); print('other_r96',sorted(other))
PY
mapfile -t rust_r96 < "$bundle/rust-services-r96.txt"
mapfile -t other_r96 < "$bundle/other-services-r96.txt"

# Recreate only Rust services with r96; start existing third-party containers without changing them.
docker compose --env-file .env up -d --no-deps "${rust_r96[@]}"
if [ ${#other_r96[@]} -gt 0 ]; then docker compose --env-file .env start "${other_r96[@]}"; fi

# Exact image and restart gate for every r96 service.
for svc in "${rust_r96[@]}"; do
  cid=$(docker compose --env-file .env ps -q "$svc")
  test -n "$cid"
  test "$(docker inspect "$cid" -f '{{.Image}}')" = "$image_id"
  test "$(docker inspect "$cid" -f '{{.RestartCount}}')" = 0
  test "$(docker inspect "$cid" -f '{{.State.Running}}')" = true
  echo "$svc $cid $image_id restart0" >> "$bundle/r96-runtime.txt"
done

# Wait for web health and verify recovery state from inside exact r96.
for i in $(seq 1 90); do
  h=$(docker inspect shnas-web -f '{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}' 2>/dev/null || true)
  [ "$h" = healthy ] && break
  sleep 2
done
test "$(docker inspect shnas-web -f '{{.State.Health.Status}}')" = healthy
docker exec shnas-web curl -fsS http://127.0.0.1:8080/api/health > "$bundle/http-health.json"
python3 - "$bundle/http-health.json" <<'PY'
import json,sys
j=json.load(open(sys.argv[1])); print(j); assert j.get('status')=='ok',j; r=j.get('recovery',{}); assert r.get('db_quick_check')=='ok' and r.get('read_only') is False and r.get('marker') is None,r
PY

# DB final state after real service startup.
sudo python3 - "$prod_db" <<'PY'
import sqlite3,sys
c=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True); c.execute('pragma query_only=on')
state=(c.execute('pragma quick_check').fetchone()[0],c.execute('select max(version) from schema_migrations').fetchone()[0],c.execute('select count(*) from users').fetchone()[0],c.execute('select count(*) from schema_migrations where version=48').fetchone()[0],c.execute('select count(*) from schema_migrations where version=49').fetchone()[0]); print('final_db',state); assert state==('ok',49,7,1,1),state
PY

# Bring observability back and force one read-only sample against the new runtime.
if [ "$obs_was_active" = 1 ]; then sudo systemctl start shnas-observability.timer; fi
sudo systemctl start shnas-observability.service
systemctl is-active shnas-observability.timer > "$bundle/observability-timer.txt"
systemctl show shnas-observability.service -p Result -p ExecMainStatus --no-pager > "$bundle/observability-service.txt"
grep -q '^Result=success$' "$bundle/observability-service.txt"
grep -q '^ExecMainStatus=0$' "$bundle/observability-service.txt"

printf 'ioerr_cnt=' > "$bundle/storage-final.txt"; sudo cat /sys/block/sda/device/ioerr_cnt >> "$bundle/storage-final.txt"
df -h / >> "$bundle/storage-final.txt"
# Kernel exposes this counter as hex (currently 0x39 == 57). Compare numerically.
ioerr_raw=$(sudo cat /sys/block/sda/device/ioerr_cnt)
ioerr_dec=$((ioerr_raw))
test "$ioerr_dec" -eq 57

# Final runtime/source hashes and no hidden production promotion ambiguity.
sha256sum compose.yaml Dockerfile rust/src/{auth.rs,db.rs,server.rs,media.rs,uploads.rs,main.rs,workers.rs,webdav.rs,sync_client.rs,sync_catalog.rs,control.rs} web/{app.js,index.html,sw.js} > "$bundle/source-after.sha256"
docker compose --env-file .env ps > "$bundle/compose-ps.txt"

success=1
trap - ERR INT TERM
echo "DEPLOY_PASS bundle=$bundle"
