#!/bin/sh
# Fetch signatures before clamd starts, because clamd refuses to run with no
# database. After that freshclam keeps updating in the background and notifies
# clamd to reload, so a running appliance picks up new signatures without a
# restart. A failed initial update is fatal on purpose: starting without any
# database would let every file be reported clean.
set -eu

if [ ! -s /var/lib/clamav/daily.cvd ] && [ ! -s /var/lib/clamav/daily.cld ]; then
  echo 'clamav: fetching initial signature database'
  freshclam --config-file=/etc/clamav/freshclam.conf --stdout || {
    echo 'clamav: initial signature download failed' >&2
    exit 1
  }
fi

freshclam --config-file=/etc/clamav/freshclam.conf --daemon --stdout &

exec clamd --config-file=/etc/clamav/clamd.conf
