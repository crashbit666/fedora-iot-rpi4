#!/usr/bin/bash
set -euo pipefail

# Comprova que CUPS i el servei del quiosc arrenquen correctament (màxim 60s de marge)
for _ in $(seq 1 30); do
    if systemctl is-active --quiet cups.service && systemctl is-active --quiet tpv-kiosk.service; then
        exit 0
    fi
    sleep 2
done

if ! systemctl is-active --quiet cups.service; then
    echo "Error: cups.service no ha arrencat correctament." >&2
fi
if ! systemctl is-active --quiet tpv-kiosk.service; then
    echo "Error: tpv-kiosk.service no ha arrencat correctament." >&2
fi
exit 1
