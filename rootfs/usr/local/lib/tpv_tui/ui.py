"""Interfície TUI moderna amb curses per a tpv-ctl."""

import curses
from typing import Callable

from .actions import check_bootc_updates, restart_kiosk, set_cpu_governor, set_gpu_mode, set_kiosk_nice
from .state import ControlState, SystemMetrics, get_control_state, get_metrics


GPU_ORDER = ["cpu", "vulkan", "opengl"]
GPU_LABELS = {
    "cpu": "CPU (--disable-gpu)",
    "vulkan": "Vulkan (v3dv)",
    "opengl": "OpenGL (ANGLE)",
    "stopped": "Aturat",
}


def _init_colors() -> None:
    curses.start_color()
    curses.use_default_colors()
    curses.init_pair(1, curses.COLOR_CYAN, -1)     # Capçalera / accents
    curses.init_pair(2, curses.COLOR_GREEN, -1)    # Actiu / OK
    curses.init_pair(3, curses.COLOR_YELLOW, -1)   # Pendent / Avís
    curses.init_pair(4, curses.COLOR_RED, -1)      # Error
    curses.init_pair(5, curses.COLOR_WHITE, -1)    # Text normal
    curses.init_pair(6, curses.COLOR_BLACK, curses.COLOR_CYAN)  # Selecció


def _safe_add(win: "curses._CursesWindow", y: int, x: int, text: str, attr: int = 0) -> None:
    h, w = win.getmaxyx()
    if y < 0 or y >= h or x >= w:
        return
    clipped = text[: max(0, w - x - 1)]
    if clipped:
        try:
            win.addstr(y, x, clipped, attr)
        except curses.error:
            pass


def _draw_box(win: "curses._CursesWindow", y: int, x: int, h: int, w: int, title: str = "", attr: int = 0) -> None:
    max_h, max_w = win.getmaxyx()
    if y + h > max_h or x + w > max_w or h < 3 or w < 10:
        return
    _safe_add(win, y, x, "╭" + "─" * (w - 2) + "╮", attr)
    for row in range(y + 1, y + h - 1):
        _safe_add(win, row, x, "│", attr)
        _safe_add(win, row, x + w - 1, "│", attr)
    _safe_add(win, y + h - 1, x, "╰" + "─" * (w - 2) + "╯", attr)
    if title:
        _safe_add(win, y, x + 2, f" {title} ", attr | curses.A_BOLD)


def _gpu_badge(st: ControlState) -> tuple[str, int]:
    live_lbl = GPU_LABELS.get(st.gpu_mode_live, st.gpu_mode_live)
    cfg_lbl = GPU_LABELS.get(st.gpu_mode_cfg, st.gpu_mode_cfg)
    if st.gpu_mode_live == "stopped":
        return f"Cfg: {cfg_lbl} │ En directe: ATURAT", curses.color_pair(4)
    if st.gpu_mode_cfg == st.gpu_mode_live:
        return f"[● {live_lbl} ]", curses.color_pair(2)
    return f"Cfg: {cfg_lbl} │ En directe: {live_lbl} (REINICIA)", curses.color_pair(3)


def _gov_badge(st: ControlState) -> tuple[str, int]:
    if st.governor_live == "unsupported":
        cfg = "performance" if st.governor_cfg == "performance" else "default"
        return f"[ VM / sense cpufreq ] (cfg: {cfg})", curses.color_pair(3)
    if st.governor_live == "performance":
        return "[● ON  ] performance", curses.color_pair(2)
    return f"[ OFF ○] {st.governor_live}", curses.color_pair(5)


def _nice_badge(st: ControlState) -> tuple[str, int]:
    is_high_cfg = st.nice_cfg < 0
    if st.nice_live is None:
        return f"Cfg: Nice={st.nice_cfg} │ En directe: N/D", curses.color_pair(3)
    if st.nice_live == st.nice_cfg:
        if is_high_cfg:
            return f"[● ON  ] Nice={st.nice_live}", curses.color_pair(2)
        return f"[ OFF ○] Nice={st.nice_live}", curses.color_pair(5)
    return f"Cfg: {st.nice_cfg} │ En directe: {st.nice_live} (REINICIA)", curses.color_pair(3)


def _confirm_restart(stdscr: "curses._CursesWindow", reason: str) -> bool:
    h, w = stdscr.getmaxyx()
    box_w = min(68, w - 4)
    box_h = 6
    y0 = max(1, (h - box_h) // 2)
    x0 = max(1, (w - box_w) // 2)
    _draw_box(stdscr, y0, x0, box_h, box_w, "Reinici necessari", curses.color_pair(3))
    _safe_add(stdscr, y0 + 1, x0 + 2, reason, curses.color_pair(5))
    _safe_add(stdscr, y0 + 2, x0 + 2, "Vols reiniciar el quiosc (tpv-kiosk.service) ara?", curses.color_pair(3) | curses.A_BOLD)
    _safe_add(stdscr, y0 + 4, x0 + 2, "[S / Enter] Sí, reinicia ara     [N / Esc] No, més tard", curses.color_pair(1))
    stdscr.refresh()
    while True:
        ch = stdscr.getch()
        if ch in (ord("s"), ord("S"), ord("y"), ord("Y"), 10, 13, curses.KEY_ENTER):
            return True
        if ch in (ord("n"), ord("N"), 27):
            return False


def run_tui() -> int:
    def _loop(stdscr: "curses._CursesWindow") -> int:
        curses.curs_set(0)
        stdscr.keypad(True)
        _init_colors()

        selected = 0
        toast_msg = "Fes servir ↑/↓ per moure't, Espai/Enter per canviar, [R] reiniciar quiosc, [Q] sortir."
        toast_ok = True

        while True:
            stdscr.erase()
            h, w = stdscr.getmaxyx()
            metrics: SystemMetrics = get_metrics()
            st: ControlState = get_control_state()

            # Capçalera
            box_w = min(84, w - 2)
            _draw_box(stdscr, 0, 1, 5, box_w, "TPV Ca l'Antònia · Centre de Control", curses.color_pair(1))

            temp_str = f"{metrics.cpu_temp_c:.1f}°C" if metrics.cpu_temp_c is not None else "N/D"
            freq_str = f"{metrics.cpu_freq_mhz} MHz" if metrics.cpu_freq_mhz is not None else "N/D"
            _safe_add(
                stdscr,
                1,
                3,
                f"Host: {metrics.hostname}   RAM: {metrics.mem_used_mb}/{metrics.mem_total_mb} MiB   CPU: {freq_str}   Temp: {temp_str}",
                curses.color_pair(5),
            )
            kiosk_txt = "ACTIU" if st.kiosk_active else "ATURAT"
            cups_txt = "ACTIU" if st.cups_active else "ATURAT"
            rdp_txt = "ACTIU (:3389)" if st.rdp_listening else "INACTIU"
            _safe_add(
                stdscr,
                2,
                3,
                f"Quiosc: {kiosk_txt}   │   CUPS: {cups_txt} ({st.printer_status})   │   RDP: {rdp_txt}",
                curses.color_pair(2) if (st.kiosk_active and st.cups_active) else curses.color_pair(3),
            )
            _safe_add(stdscr, 3, 3, "Lectura verificada en temps real contra /proc, sysfs i systemd.", curses.A_DIM)

            # Llista de controls interactius
            gpu_txt, gpu_attr = _gpu_badge(st)
            gov_txt, gov_attr = _gov_badge(st)
            nice_txt, nice_attr = _nice_badge(st)

            rows: list[tuple[str, str, int, Callable[[], tuple[bool, str]], bool]] = [
                (
                    "Mode gràfic Chromium",
                    gpu_txt,
                    gpu_attr,
                    lambda: set_gpu_mode(GPU_ORDER[(GPU_ORDER.index(st.gpu_mode_cfg) + 1) % len(GPU_ORDER)]),
                    True,
                ),
                (
                    "Governador CPU (performance)",
                    gov_txt,
                    gov_attr,
                    lambda: set_cpu_governor(st.governor_cfg != "performance"),
                    False,
                ),
                (
                    "Prioritat Quiosc (Nice=-5)",
                    nice_txt,
                    nice_attr,
                    lambda: set_kiosk_nice(st.nice_cfg >= 0),
                    True,
                ),
                (
                    "Reiniciar Quiosc (tpv-kiosk)",
                    "[ EXECUTA ]",
                    curses.color_pair(1),
                    restart_kiosk,
                    False,
                ),
                (
                    "Comprovar actualitzacions bootc",
                    "[ COMPROVA ]",
                    curses.color_pair(1),
                    check_bootc_updates,
                    False,
                ),
            ]

            _draw_box(stdscr, 5, 1, len(rows) + 4, box_w, "Ajustos i Proves", curses.color_pair(1))
            for idx, (label, badge, b_attr, _, _) in enumerate(rows):
                y = 7 + idx
                is_sel = idx == selected
                prefix = " ▸ " if is_sel else "   "
                lbl_attr = curses.color_pair(6) | curses.A_BOLD if is_sel else curses.color_pair(5)
                _safe_add(stdscr, y, 3, f"{prefix}{label:<34}", lbl_attr)
                _safe_add(stdscr, y, 40, badge, b_attr | (curses.A_BOLD if is_sel else 0))

            # Barra d'estat / missatges
            footer_y = len(rows) + 10
            _draw_box(stdscr, footer_y, 1, 4, box_w, "Estat", curses.color_pair(2 if toast_ok else 4))
            _safe_add(stdscr, footer_y + 1, 3, toast_msg, curses.color_pair(2 if toast_ok else 4))
            _safe_add(
                stdscr,
                footer_y + 2,
                3,
                "[↑/↓] Navegar   [Espai/Enter] Canviar   [R] Reiniciar quiosc   [F5] Refrescar   [Q] Sortir",
                curses.A_DIM,
            )

            stdscr.refresh()
            ch = stdscr.getch()
            if ch in (ord("q"), ord("Q"), 27):
                return 0
            if ch in (curses.KEY_UP, ord("k")):
                selected = (selected - 1) % len(rows)
            elif ch in (curses.KEY_DOWN, ord("j")):
                selected = (selected + 1) % len(rows)
            elif ch in (ord("r"), ord("R")):
                toast_ok, toast_msg = restart_kiosk()
            elif ch == curses.KEY_F5:
                toast_ok, toast_msg = True, "Estat refrescat."
            elif ch in (ord(" "), 10, 13, curses.KEY_ENTER):
                ok, msg = rows[selected][3]()
                needs_restart = rows[selected][4]
                if ok and needs_restart:
                    if _confirm_restart(stdscr, msg):
                        toast_ok, toast_msg = restart_kiosk()
                    else:
                        toast_ok, toast_msg = True, "Desat! Pendent reiniciar el quiosc ([R] per aplicar)."
                else:
                    toast_ok, toast_msg = ok, msg

    return curses.wrapper(_loop)
