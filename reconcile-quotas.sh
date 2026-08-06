#!/bin/sh
set -eu

PROJECT_DIR=${SHNAS_PROJECT_DIR:-/home/ubuntu/my/shNAS}
DATA_ROOT=${NAS_DATA_ROOT:-/srv/shnas-data}
STATE_ROOT=${NAS_STATE_ROOT:-/var/lib/shnas}
CONTAINER=${NAS_SAMBA_CONTAINER:-shnas-samba}

cd "$PROJECT_DIR"
python3 nasctl.py sync-identities --data-root "$DATA_ROOT" --state-root "$STATE_ROOT"
python3 nasctl.py reconcile-identities --data-root "$DATA_ROOT" --state-root "$STATE_ROOT" --container "$CONTAINER"
python3 nasctl.py reconcile-quotas --data-root "$DATA_ROOT" --state-root "$STATE_ROOT"
