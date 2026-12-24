"""Punt d'entrada CLI per a tpv-ctl."""

import argparse
from dataclasses import asdict
import json
import os
import sys

from .state import get_control_state, get_metrics
from .ui import GPU_LABELS, run_tui


def main() -> int:
    parser = argparse.ArgumentParser(description="Tauler de control TUI del TPV Ca l'Antònia")
    parser.add_argument("--status", action="store_true", help="Mostra l'estat real verificat i surt")
    parser.add_argument("--json", action="store_true", help="Mostra l'estat en format JSON")
    args = parser.parse_args()

    if args.json:
        payload = {"metrics": asdict(get_metrics()), "state": asdict(get_control_state())}
        print(json.dumps(payload, indent=2, ensure_ascii=False))
        return 0

    if args.status:
        m = get_metrics()
        s = get_control_state()
        print(f"Host: {m.hostname} | RAM: {m.mem_used_mb}/{m.mem_total_mb} MiB")
        print(f"Chromium GPU  -> Config: {GPU_LABELS.get(s.gpu_mode_cfg)} | En directe: {GPU_LABELS.get(s.gpu_mode_live)}")
        print(f"CPU Governor  -> Config: {s.governor_cfg} | En directe: {s.governor_live}")
        print(f"Quiosc Nice   -> Config: {s.nice_cfg} | En directe: {s.nice_live}")
        print(f"Serveis       -> Quiosc: {'actiu' if s.kiosk_active else 'aturat'} | CUPS: {'actiu' if s.cups_active else 'aturat'} ({s.printer_status}) | RDP: {'actiu' if s.rdp_listening else 'inactiu'}")
        return 0

    if os.geteuid() != 0:
        os.execvp("sudo", ["sudo", sys.executable, "-m", "tpv_tui.cli", *sys.argv[1:]])

    return run_tui()


if __name__ == "__main__":
    sys.exit(main())
