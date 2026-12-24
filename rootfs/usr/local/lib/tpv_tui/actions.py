"""Accions del sistema per aplicar canvis de configuració de forma atòmica."""

from pathlib import Path
import subprocess

from .state import CPUFREQ_SERVICE, KIOSK_ENV_PATH, KIOSK_NICE_DROPIN


GPU_FLAGS_MAP = {
    "cpu": "--disable-gpu",
    "vulkan": "--use-angle=vulkan --enable-features=Vulkan --ignore-gpu-blocklist",
    "opengl": "--ignore-gpu-blocklist",
}


def set_gpu_mode(mode: str, env_path: Path = KIOSK_ENV_PATH) -> tuple[bool, str]:
    if mode not in GPU_FLAGS_MAP:
        return False, f"Mode gràfic invàlid: {mode}"

    flags_val = GPU_FLAGS_MAP[mode]
    lines = env_path.read_text(encoding="utf-8").splitlines() if env_path.exists() else []
    new_lines = []
    found = False
    for line in lines:
        if line.strip().startswith("KIOSK_CHROMIUM_FLAGS="):
            new_lines.append(f'KIOSK_CHROMIUM_FLAGS="{flags_val}"')
            found = True
        else:
            new_lines.append(line)
    if not found:
        new_lines.append(f'KIOSK_CHROMIUM_FLAGS="{flags_val}"')

    env_path.write_text("\n".join(new_lines) + "\n", encoding="utf-8")
    return True, f"Mode gràfic configurat a '{mode}'. Prem [R] per reiniciar el quiosc i aplicar-lo."


def set_cpu_governor(performance: bool) -> tuple[bool, str]:
    gov = "performance" if performance else "schedutil"
    gov_files = sorted(Path("/sys/devices/system/cpu").glob("cpu[0-9]*/cpufreq/scaling_governor"))

    if performance:
        CPUFREQ_SERVICE.parent.mkdir(parents=True, exist_ok=True)
        CPUFREQ_SERVICE.write_text(
            "[Unit]\n"
            "Description=Fixa el governador de CPU a performance per al TPV\n"
            "After=multi-user.target\n\n"
            "[Service]\n"
            "Type=oneshot\n"
            "ExecStart=/usr/bin/bash -c 'for f in /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor; do [ -w \"$f\" ] && echo performance > \"$f\"; done || true'\n\n"
            "[Install]\n"
            "WantedBy=multi-user.target\n",
            encoding="utf-8",
        )
        subprocess.run(["systemctl", "daemon-reload"], check=False, capture_output=True)
        subprocess.run(["systemctl", "enable", "tpv-cpufreq.service"], check=False, capture_output=True)
    else:
        subprocess.run(["systemctl", "disable", "tpv-cpufreq.service"], check=False, capture_output=True)
        if CPUFREQ_SERVICE.exists():
            CPUFREQ_SERVICE.unlink()
        subprocess.run(["systemctl", "daemon-reload"], check=False, capture_output=True)

    if not gov_files:
        return True, f"Persistència '{gov}' desada (cpufreq no disponible en VM)."

    applied = 0
    for f in gov_files:
        try:
            f.write_text(gov + "\n", encoding="utf-8")
            applied += 1
        except OSError:
            pass
    if applied == 0:
        return False, "No s'ha pogut escriure a scaling_governor (cal root)."
    return True, f"Governador aplicat a {gov} en {applied} nuclis."


def set_kiosk_nice(high_priority: bool, dropin: Path = KIOSK_NICE_DROPIN) -> tuple[bool, str]:
    if high_priority:
        dropin.parent.mkdir(parents=True, exist_ok=True)
        dropin.write_text("[Service]\nNice=-5\n", encoding="utf-8")
        msg = "Prioritat alta (Nice=-5) configurada. Prem [R] per reiniciar el quiosc."
    else:
        if dropin.exists():
            dropin.unlink()
        msg = "Prioritat normal (Nice=0) configurada. Prem [R] per reiniciar el quiosc."

    subprocess.run(["systemctl", "daemon-reload"], check=False, capture_output=True)
    return True, msg


def restart_kiosk() -> tuple[bool, str]:
    res = subprocess.run(["systemctl", "restart", "tpv-kiosk.service"], capture_output=True, text=True, check=False)
    if res.returncode == 0:
        return True, "Quiosc reiniciat correctament."
    return False, f"Error reiniciant el quiosc: {res.stderr.strip()}"


def check_bootc_updates() -> tuple[bool, str]:
    res = subprocess.run(["bootc", "upgrade", "--check"], capture_output=True, text=True, timeout=30, check=False)
    out = (res.stdout + res.stderr).strip().splitlines()
    summary = out[-1] if out else "Sense resposta de bootc"
    return (res.returncode == 0), summary
