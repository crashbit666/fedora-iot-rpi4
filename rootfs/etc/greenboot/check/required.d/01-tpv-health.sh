#!/usr/bin/bash
set -euo pipefail

# Comprova que CUPS, el servei del quiosc i Chromium arrenquen correctament (màxim 240s de marge per si no hi ha Internet)
for _ in $(seq 1 120); do
    if systemctl is-active --quiet cups.service \
        && systemctl is-active --quiet tpv-kiosk.service \
        && pgrep -u tpv -f chromium-browser >/dev/null 2>&1; then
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
if ! pgrep -u tpv -f chromium-browser >/dev/null 2>&1; then
    echo "Error: chromium-browser no és viu per a l'usuari tpv." >&2
fi
exit 1
