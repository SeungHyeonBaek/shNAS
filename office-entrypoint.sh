#!/usr/bin/env bash
set -euo pipefail

# The upstream image intentionally ships with a 100 MiB request ceiling.  This
# NAS has a 3 GiB Office container, so keep a generous but bounded 1 GiB file
# ceiling instead of accepting an unbounded request that could exhaust memory.
MAX_BYTES="${NAS_OFFICE_MAX_BYTES:-1073741824}"
MAX_UNCOMPRESSED="${NAS_OFFICE_MAX_UNCOMPRESSED:-2GB}"
MAX_CHANGES="${NAS_OFFICE_MAX_CHANGES:-1GB}"
NGINX_MAX_SIZE="${NAS_OFFICE_NGINX_MAX_SIZE:-1g}"
CONFIG="/etc/onlyoffice/documentserver/local.json"
NGINX_CONFIG="/etc/nginx/includes/ds-common.conf"

case "$MAX_BYTES" in
  ''|*[!0-9]*) echo "NAS_OFFICE_MAX_BYTES must be an integer" >&2; exit 2 ;;
esac
[[ "$MAX_UNCOMPRESSED" =~ ^[0-9]+(KB|MB|GB|TB)$ ]] || { echo "NAS_OFFICE_MAX_UNCOMPRESSED must use KB, MB, GB, or TB" >&2; exit 2; }
[[ "$MAX_CHANGES" =~ ^[0-9]+(KB|MB|GB|TB)$ ]] || { echo "NAS_OFFICE_MAX_CHANGES must use KB, MB, GB, or TB" >&2; exit 2; }
[[ "$NGINX_MAX_SIZE" =~ ^[0-9]+[kKmMgG]$ ]] || { echo "NAS_OFFICE_NGINX_MAX_SIZE must use k, m, or g" >&2; exit 2; }

JSON_BIN="/var/www/onlyoffice/documentserver/npm/json"
json_edit() { "$JSON_BIN" -q -f "$CONFIG" -I -e "$1"; }
json_edit "if(this.services===undefined)this.services={};"
json_edit "if(this.services.CoAuthoring===undefined)this.services.CoAuthoring={};"
json_edit "if(this.services.CoAuthoring.server===undefined)this.services.CoAuthoring.server={};"
json_edit "this.services.CoAuthoring.server.limits_tempfile_upload=${MAX_BYTES};"
json_edit "if(this.services.CoAuthoring.editor===undefined)this.services.CoAuthoring.editor={};"
json_edit "this.services.CoAuthoring.editor.maxChangesSize='${MAX_CHANGES}';"
json_edit "if(this.FileConverter===undefined)this.FileConverter={};"
json_edit "if(this.FileConverter.converter===undefined)this.FileConverter.converter={};"
json_edit "this.FileConverter.converter.maxDownloadBytes=${MAX_BYTES};"
json_edit "this.FileConverter.converter.inputLimits=[{type:'docx;dotx;docm;dotm',zip:{uncompressed:'${MAX_UNCOMPRESSED}',template:'*.xml'}},{type:'xlsx;xltx;xlsm;xltm',zip:{uncompressed:'${MAX_UNCOMPRESSED}',template:'*.xml'}},{type:'pptx;ppsx;potx;pptm;ppsm;potm',zip:{uncompressed:'${MAX_UNCOMPRESSED}',template:'*.xml'}},{type:'vsdx;vstx;vssx;vsdm;vstm;vssm',zip:{uncompressed:'${MAX_UNCOMPRESSED}',template:'*.xml'}}];"

sed -E -i "s/client_max_body_size[[:space:]]+[^;]+;/client_max_body_size ${NGINX_MAX_SIZE};/" "$NGINX_CONFIG"

exec /app/ds/run-document-server.sh
