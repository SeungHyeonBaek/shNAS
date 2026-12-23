#!/bin/sh
# Installs shNAS on this machine: ./install.sh
# See scripts/install.py for what it does and ./install.sh --help for the choices.
cd "$(dirname "$0")" || exit 1
if ! command -v python3 >/dev/null 2>&1; then
	echo "python3 is needed first. On Debian and Ubuntu: sudo apt install python3" >&2
	exit 1
fi
exec python3 scripts/install.py "$@"
