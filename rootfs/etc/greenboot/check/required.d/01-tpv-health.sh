#!/usr/bin/bash
set -euo pipefail

# Comprova que CUPS està actiu
systemctl is-active --quiet cups.service

# Comprova que el servei del quiosc arrenca correctament (màxim 30s de marge)
for _ in $(seq 1 15); do
    if systemctl is-active --quiet tpv-kiosk.service; then
        exit 0
    fi
    sleep 2
done

echo "Error: tpv-kiosk.service no ha arrencat correctament." >&2
exit 1
