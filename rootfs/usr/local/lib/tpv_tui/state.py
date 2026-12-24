"""Lectura i verificació de l'estat real del sistema TPV."""

from dataclasses import dataclass
from pathlib import Path
import shutil
import subprocess
from typing import Optional


KIOSK_ENV_PATH = Path("/etc/kiosk.env")
KIOSK_NICE_DROPIN = Path("/etc/systemd/system/tpv-kiosk.service.d/nice.conf")
CPUFREQ_SERVICE = Path("/etc/systemd/system/tpv-cpufreq.service")


@dataclass
class SystemMetrics:
    hostname: str
    mem_used_mb: int
    mem_total_mb: int
    cpu_temp_c: Optional[float]
    cpu_freq_mhz: Optional[int]


@dataclass
class ControlState:
    gpu_mode_cfg: str        # "cpu" | "vulkan" | "opengl"
    gpu_mode_live: str       # "cpu" | "vulkan" | "opengl" | "stopped"
    governor_cfg: str        # "performance" | "default"
    governor_live: str       # "performance" | "schedutil" | "ondemand" | "unsupported"
    nice_cfg: int            # -5 | 0
    nice_live: Optional[int]
    kiosk_active: bool
    cups_active: bool
    printer_status: str
    rdp_listening: bool


def _run(cmd: list[str], timeout: int = 4) -> tuple[int, str]:
    try:
        res = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
        )
        return res.returncode, (res.stdout + res.stderr).strip()
    except (OSError, subprocess.TimeoutExpired):
        return 1, ""


def read_kiosk_env(path: Path = KIOSK_ENV_PATH) -> dict[str, str]:
    env: dict[str, str] = {}
    if not path.exists():
        return env
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        k, v = line.split("=", 1)
        env[k.strip()] = v.strip().strip('"').strip("'")
    return env


def classify_chromium_flags(flags: str) -> str:
    if "--disable-gpu" in flags:
        return "cpu"
    if "--use-angle=vulkan" in flags or "Vulkan" in flags:
        return "vulkan"
    return "opengl"


def get_live_chromium_cmdline() -> Optional[str]:
    proc = Path("/proc")
    if not proc.exists():
        return None
    for pid_dir in proc.iterdir():
        if not pid_dir.name.isdigit():
            continue
        cmdline_file = pid_dir / "cmdline"
        try:
            raw = cmdline_file.read_bytes()
        except OSError:
            continue
        if not raw:
            continue
        text = raw.replace(b"\x00", b" ").decode("utf-8", errors="replace")
        if "chromium-browser" in text and "--type=" not in text:
            return text
    return None


def get_live_governor() -> str:
    gov_files = sorted(Path("/sys/devices/system/cpu").glob("cpu[0-9]*/cpufreq/scaling_governor"))
    if not gov_files:
        return "unsupported"
    vals = set()
    for f in gov_files:
        try:
            vals.add(f.read_text(encoding="utf-8").strip())
        except OSError:
            pass
    if not vals:
        return "unsupported"
    return ", ".join(sorted(vals))


def get_configured_nice(dropin: Path = KIOSK_NICE_DROPIN) -> int:
    if not dropin.exists():
        return 0
    for line in dropin.read_text(encoding="utf-8").splitlines():
        s = line.strip()
        if s.startswith("Nice="):
            try:
                return int(s.split("=", 1)[1].strip())
            except ValueError:
                return 0
    return 0


def get_live_kiosk_nice() -> Optional[int]:
    rc, out = _run(["systemctl", "show", "-p", "MainPID", "--value", "tpv-kiosk.service"])
    if rc != 0 or not out.isdigit() or int(out) <= 0:
        return None
    rc2, nice_out = _run(["ps", "-o", "ni=", "-p", out])
    if rc2 != 0:
        return None
    try:
        return int(nice_out.strip())
    except ValueError:
        return None


def get_metrics() -> SystemMetrics:
    hostname = Path("/etc/hostname").read_text(encoding="utf-8").strip() if Path("/etc/hostname").exists() else "localhost"

    mem_total = 0
    mem_avail = 0
    if Path("/proc/meminfo").exists():
        for line in Path("/proc/meminfo").read_text(encoding="utf-8").splitlines():
            if line.startswith("MemTotal:"):
                mem_total = int(line.split()[1]) // 1024
            elif line.startswith("MemAvailable:"):
                mem_avail = int(line.split()[1]) // 1024

    temp_c: Optional[float] = None
    tz = Path("/sys/class/thermal/thermal_zone0/temp")
    if tz.exists():
        try:
            temp_c = int(tz.read_text(encoding="utf-8").strip()) / 1000.0
        except (OSError, ValueError):
            pass

    freq_mhz: Optional[int] = None
    cf = Path("/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq")
    if cf.exists():
        try:
            freq_mhz = int(cf.read_text(encoding="utf-8").strip()) // 1000
        except (OSError, ValueError):
            pass

    return SystemMetrics(
        hostname=hostname,
        mem_used_mb=max(0, mem_total - mem_avail),
        mem_total_mb=mem_total,
        cpu_temp_c=temp_c,
        cpu_freq_mhz=freq_mhz,
    )


def get_control_state() -> ControlState:
    env = read_kiosk_env()
    gpu_cfg = classify_chromium_flags(env.get("KIOSK_CHROMIUM_FLAGS", "--disable-gpu"))

    live_cmd = get_live_chromium_cmdline()
    gpu_live = classify_chromium_flags(live_cmd) if live_cmd else "stopped"

    gov_cfg = "performance" if CPUFREQ_SERVICE.exists() else "default"
    gov_live = get_live_governor()

    nice_cfg = get_configured_nice()
    nice_live = get_live_kiosk_nice()

    rc_kiosk, _ = _run(["systemctl", "is-active", "--quiet", "tpv-kiosk.service"])
    rc_cups, _ = _run(["systemctl", "is-active", "--quiet", "cups.service"])

    printer_status = "Desconeguda"
    if shutil.which("lpstat"):
        rc_p, out_p = _run(["lpstat", "-d", "-p", "POS-80"])
        if rc_p == 0 and out_p:
            printer_status = "Activa (POS-80)" if "idle" in out_p or "repòs" in out_p or "enabled" in out_p else out_p.splitlines()[0][:36]
        else:
            printer_status = "Sense cua POS-80"

    rc_ss, out_ss = _run(["ss", "-tln"])
    rdp_listening = rc_ss == 0 and ":3389 " in out_ss

    return ControlState(
        gpu_mode_cfg=gpu_cfg,
        gpu_mode_live=gpu_live,
        governor_cfg=gov_cfg,
        governor_live=gov_live,
        nice_cfg=nice_cfg,
        nice_live=nice_live,
        kiosk_active=(rc_kiosk == 0),
        cups_active=(rc_cups == 0),
        printer_status=printer_status,
        rdp_listening=rdp_listening,
    )
