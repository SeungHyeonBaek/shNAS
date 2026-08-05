#!/bin/sh
set -eu

PROJECT_DIR=${MYNAS_PROJECT_DIR:-/home/ubuntu/my/myNAS}
DATA_ROOT=${NAS_DATA_ROOT:-/srv/mynas-data}
STATE_ROOT=${NAS_STATE_ROOT:-/var/lib/mynas}
CONTAINER=${NAS_SAMBA_CONTAINER:-mynas-samba}

cd "$PROJECT_DIR"
python3 nasctl.py sync-identities --data-root "$DATA_ROOT" --state-root "$STATE_ROOT"
python3 nasctl.py reconcile-identities --data-root "$DATA_ROOT" --state-root "$STATE_ROOT" --container "$CONTAINER"
python3 nasctl.py reconcile-quotas --data-root "$DATA_ROOT" --state-root "$STATE_ROOT"
