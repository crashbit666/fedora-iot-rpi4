use std::io;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, List, ListItem, ListState, Paragraph, Tabs, Wrap};
use ratatui::Terminal;

use crate::actions::{
    apply_bootc_upgrade, apply_recommended_defaults, cancel_print_jobs, check_bootc_updates,
    clear_chromium_cache, fetch_logs_by_filter, fetch_tailscale_status, force_ntp_sync,
    generate_support_report, print_test_ticket, read_rdp_password, reconfigure_printer,
    regenerate_rdp_password, restart_cups, restart_kiosk, rollback_bootc, set_cpu_governor,
    set_gpu_mode_default, set_kiosk_nice_default, system_power, test_network_connectivity,
    toggle_kiosk, toggle_printer_queue, LogFilter,
};
use crate::state::{
    get_control_state_with_cached, get_metrics, get_metrics_with_cached, gpu_label,
    CachedExpensive, ControlState, KernelCounters, SystemMetrics,
};

const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const SALE_WARNING: &str = "Comprova que no hi hagi cap venda a mitges ni pendent de sincronitzar.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum TabKind {
    Kiosk = 0,
    Printer = 1,
    Network = 2,
    System = 3,
}

impl TabKind {
    fn from_idx(i: usize) -> Self {
        match i % 4 {
            0 => Self::Kiosk,
            1 => Self::Printer,
            2 => Self::Network,
            _ => Self::System,
        }
    }

    fn item_count(self) -> usize {
        match self {
            Self::Kiosk => 7,
            Self::Printer => 5,
            Self::Network => 5,
            Self::System => 11,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TaskKind {
    ApplyingRecommended,
    RestartingKiosk,
    ToggleKiosk(bool),
    ClearingCache,
    PrintingTest,
    CancelingJobs,
    TogglePrinter(bool),
    ReconfiguringPrinter,
    RestartingCups,
    TestingNetwork,
    SyncingNtp,
    CheckingUpdates,
    ApplyingUpgrade,
    RollingBack,
    GeneratingReport,
    Rebooting,
    PoweringOff,
}

impl TaskKind {
    fn label(self) -> &'static str {
        match self {
            Self::ApplyingRecommended => "Aplicant valors recomanats...",
            Self::RestartingKiosk => "Reiniciant tpv-kiosk.service...",
            Self::ToggleKiosk(true) => "Iniciant tpv-kiosk.service...",
            Self::ToggleKiosk(false) => "Aturant tpv-kiosk.service...",
            Self::ClearingCache => "Aturant quiosc i netejant cau de Chromium...",
            Self::PrintingTest => "Enviant tiquet de prova a POS-80...",
            Self::CancelingJobs => "Buidant cua de POS-80...",
            Self::TogglePrinter(true) => "Reprenent cua POS-80...",
            Self::TogglePrinter(false) => "Pausant cua POS-80...",
            Self::ReconfiguringPrinter => "Reconfigurant impressora POS-80...",
            Self::RestartingCups => "Reiniciant servei CUPS...",
            Self::TestingNetwork => "Provant Odoo i Inventari per HTTPS...",
            Self::SyncingNtp => "Sincronitzant rellotge amb chronyc...",
            Self::CheckingUpdates => "Comprovant actualitzacions a ghcr.io...",
            Self::ApplyingUpgrade => "Descarregant i preparant actualització bootc (sense reiniciar)...",
            Self::RollingBack => "Aplicant rollback bootc (reiniciarà en acabar)...",
            Self::GeneratingReport => "Generant informe de suport (0600)...",
            Self::Rebooting => "Reiniciant la Raspberry Pi...",
            Self::PoweringOff => "Apagant la Raspberry Pi...",
        }
    }
}

enum TaskOutcome {
    Standard(bool, String),
    UpdateCheck {
        ok: bool,
        has_update: bool,
        summary: String,
    },
}

struct RunningTask {
    kind: TaskKind,
    started: Instant,
    rx: Receiver<TaskOutcome>,
}

#[derive(Clone, Copy)]
enum ConfirmAction {
    ApplyRecommended,
    RestartKiosk,
    ClearCache,
    StopKiosk,
    PrintTest,
    CancelJobs,
    RegenRdp,
    ApplyUpgrade,
    RollbackBootc,
    RebootPi,
    PoweroffPi,
}

enum Modal {
    Confirm {
        title: String,
        body: String,
        yes_label: String,
        action: ConfirmAction,
    },
    TextViewer {
        title: String,
        lines: Vec<String>,
        scroll: u16,
    },
}

enum CaixaStatus {
    Green(String),
    Yellow(String),
    Red(String),
}

struct App {
    metrics: SystemMetrics,
    state: ControlState,
    tab: usize,
    selected: [usize; 4],
    status_msg: String,
    status_ok: bool,
    modal: Option<Modal>,
    running_task: Option<RunningTask>,
    bg_refresh_rx: Option<Receiver<(SystemMetrics, ControlState, bool, bool)>>,
    last_refresh: Instant,
    last_fw_refresh: Instant,
    last_odoo_refresh: Instant,
    spinner_idx: usize,
}

impl App {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            metrics: get_metrics(),
            state: get_control_state_fast_init(),
            tab: 0,
            selected: [0; 4],
            status_msg: "Lectura en temps real (fil en segon pla).".to_string(),
            status_ok: true,
            modal: None,
            running_task: None,
            bg_refresh_rx: None,
            last_refresh: now,
            last_fw_refresh: now,
            last_odoo_refresh: now,
            spinner_idx: 0,
        }
    }

    fn start_bg_refresh(&mut self, full: bool, refresh_fw: bool, refresh_odoo: bool) {
        if self.bg_refresh_rx.is_some() {
            return;
        }
        let cache = if full {
            CachedExpensive::default()
        } else {
            CachedExpensive {
                bootc_version: Some(self.metrics.bootc_version.clone()),
                bootc_age_days: Some(self.metrics.bootc_age_days),
                bootc_rollback: Some(self.metrics.bootc_rollback.clone()),
                ssd_health: Some((self.metrics.ssd_health.clone(), self.metrics.ssd_detail.clone())),
                fw_zones: if refresh_fw {
                    None
                } else {
                    Some((self.state.fw_public.clone(), self.state.fw_tailscale.clone()))
                },
                kernel_counters: Some(self.metrics.kernel_counters.clone()),
                odoo_https: if refresh_odoo {
                    None
                } else {
                    Some((self.state.odoo_https_ok, self.state.odoo_https_status.clone()))
                },
            }
        };
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let m = get_metrics_with_cached(&cache);
            let s = get_control_state_with_cached(&cache);
            let _ = tx.send((m, s, refresh_fw || full, refresh_odoo || full));
        });
        self.bg_refresh_rx = Some(rx);
    }

    fn poll_bg_refresh(&mut self) {
        let Some(rx) = &self.bg_refresh_rx else {
            return;
        };
        if let Ok((m, s, updated_fw, updated_odoo)) = rx.try_recv() {
            self.metrics = m;
            self.state = s;
            self.last_refresh = Instant::now();
            if updated_fw {
                self.last_fw_refresh = Instant::now();
            }
            if updated_odoo {
                self.last_odoo_refresh = Instant::now();
            }
            self.bg_refresh_rx = None;
        }
    }

    fn current_tab(&self) -> TabKind {
        TabKind::from_idx(self.tab)
    }

    fn current_idx(&self) -> usize {
        self.selected[self.tab]
    }

    fn caixa_status(&self) -> CaixaStatus {
        let mut reds = Vec::new();
        let mut yellows = Vec::new();

        if !self.state.chromium_alive {
            reds.push("Chromium aturat");
        }
        if !self.state.odoo_https_ok {
            reds.push("Odoo HTTPS caigut");
        }
        if self.metrics.ssd_health.starts_with("ERROR") {
            reds.push("Error SMART SSD");
        }
        if self.metrics.disk_var_pct >= 95 {
            reds.push("/var ple (>95%)");
        } else if self.metrics.disk_var_pct >= 85 {
            yellows.push("/var >85%");
        }

        if !self.state.cups_active || !self.state.printer_usb_connected || !self.state.printer_enabled {
            yellows.push("POS-80 no llesta");
        }
        if !self.state.ntp_synced {
            yellows.push("Sense hora NTP");
        }
        if let Some(days) = self.metrics.bootc_age_days {
            if days > 14 {
                yellows.push("Imatge >14 dies");
            }
        }

        if !reds.is_empty() {
            CaixaStatus::Red(reds.join(" · "))
        } else if !yellows.is_empty() {
            CaixaStatus::Yellow(yellows.join(" · "))
        } else {
            CaixaStatus::Green(format!(
                "Odoo HTTPS OK · POS-80 OK · Chromium OK · NTP OK · /var {}",
                self.metrics.disk_var
            ))
        }
    }

    fn start_task(&mut self, kind: TaskKind) {
        if self.running_task.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let out = match kind {
                TaskKind::ApplyingRecommended => {
                    let (ok, msg) = apply_recommended_defaults();
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::CheckingUpdates => {
                    let (ok, has_update, summary) = check_bootc_updates();
                    TaskOutcome::UpdateCheck {
                        ok,
                        has_update,
                        summary,
                    }
                }
                TaskKind::ApplyingUpgrade => {
                    let (ok, msg) = apply_bootc_upgrade();
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::RollingBack => {
                    let (ok, msg) = rollback_bootc();
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::RestartingKiosk => {
                    let (ok, msg) = restart_kiosk();
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::ToggleKiosk(s) => {
                    let (ok, msg) = toggle_kiosk(s);
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::ClearingCache => {
                    let (ok, msg) = clear_chromium_cache();
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::PrintingTest => {
                    let (ok, msg) = print_test_ticket();
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::CancelingJobs => {
                    let (ok, msg) = cancel_print_jobs();
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::TogglePrinter(en) => {
                    let (ok, msg) = toggle_printer_queue(en);
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::ReconfiguringPrinter => {
                    let (ok, msg) = reconfigure_printer();
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::RestartingCups => {
                    let (ok, msg) = restart_cups();
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::TestingNetwork => {
                    let (ok, msg) = test_network_connectivity();
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::SyncingNtp => {
                    let (ok, msg) = force_ntp_sync();
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::GeneratingReport => {
                    let (ok, msg) = generate_support_report();
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::Rebooting => {
                    let (ok, msg) = system_power(true);
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::PoweringOff => {
                    let (ok, msg) = system_power(false);
                    TaskOutcome::Standard(ok, msg)
                }
            };
            let _ = tx.send(out);
        });
        self.running_task = Some(RunningTask {
            kind,
            started: Instant::now(),
            rx,
        });
    }

    fn poll_task(&mut self) {
        let Some(task) = &self.running_task else {
            return;
        };
        if let Ok(outcome) = task.rx.try_recv() {
            self.running_task = None;
            match outcome {
                TaskOutcome::Standard(ok, msg) => {
                    self.status_ok = ok;
                    self.status_msg = msg;
                }
                TaskOutcome::UpdateCheck {
                    ok,
                    has_update,
                    summary,
                } => {
                    self.status_ok = ok;
                    self.status_msg = summary.clone();
                    if ok && has_update {
                        self.modal = Some(Modal::Confirm {
                            title: " Actualització disponible ".to_string(),
                            body: format!(
                                "Nova imatge detectada ({summary}).\n{SALE_WARNING}\nDescarregar-la i preparar-la ara? (Caldrà reiniciar la Pi a mà després)."
                            ),
                            yes_label: "[S] Prepara actualització".to_string(),
                            action: ConfirmAction::ApplyUpgrade,
                        });
                    }
                }
            }
            self.start_bg_refresh(false, false, false);
        }
    }

    fn open_viewer(&mut self, title: &str, lines: Vec<String>, scroll_bottom: bool) {
        let scroll = if scroll_bottom {
            lines.len().saturating_sub(14) as u16
        } else {
            0
        };
        self.modal = Some(Modal::TextViewer {
            title: title.to_string(),
            lines,
            scroll,
        });
    }

    fn ask_confirm(&mut self, title: &str, body: &str, yes_label: &str, action: ConfirmAction) {
        self.modal = Some(Modal::Confirm {
            title: title.to_string(),
            body: body.to_string(),
            yes_label: yes_label.to_string(),
            action,
        });
    }

    fn activate_selected(&mut self) {
        if self.running_task.is_some() {
            return;
        }
        let idx = self.current_idx();
        match self.current_tab() {
            TabKind::Kiosk => match idx {
                0 => {
                    let next = match self.state.gpu_mode_cfg.as_str() {
                        "cpu" => "vulkan",
                        "vulkan" => "opengl",
                        _ => "cpu",
                    };
                    let (ok, msg) = set_gpu_mode_default(next);
                    self.status_ok = ok;
                    self.status_msg = msg;
                    self.start_bg_refresh(false, false, false);
                    if ok {
                        self.ask_confirm(
                            " Reiniciar quiosc? ",
                            &format!("Cal reiniciar tpv-kiosk per aplicar el nou mode gràfic.\n{SALE_WARNING}"),
                            "[S] Sí, reinicia ara",
                            ConfirmAction::RestartKiosk,
                        );
                    }
                }
                1 => {
                    let next = self.state.governor_cfg != "performance";
                    let (ok, msg) = set_cpu_governor(next);
                    self.status_ok = ok;
                    self.status_msg = msg;
                    self.start_bg_refresh(false, false, false);
                }
                2 => {
                    let next = self.state.nice_cfg == 0;
                    let (ok, msg) = set_kiosk_nice_default(next);
                    self.status_ok = ok;
                    self.status_msg = msg;
                    self.start_bg_refresh(false, false, false);
                }
                3 => self.ask_confirm(
                    " Aplicar valors recomanats? ",
                    &format!("Fixarà --disable-gpu, schedutil, Nice=0 i cua POS-80 activa (reiniciarà el quiosc).\n{SALE_WARNING}"),
                    "[S] Aplica recomanats",
                    ConfirmAction::ApplyRecommended,
                ),
                4 => self.ask_confirm(
                    " Netejar cau de Chromium? ",
                    &format!("Aturarà el quiosc, esborrarà Cache/Code Cache/GPUCache (respectant IndexedDB) i el tornarà a engegar.\n{SALE_WARNING}"),
                    "[S] Neteja i reinicia",
                    ConfirmAction::ClearCache,
                ),
                5 => self.ask_confirm(
                    " Reiniciar el quiosc? ",
                    &format!("Es reiniciarà tpv-kiosk.service.\n{SALE_WARNING}"),
                    "[S] Sí, reinicia",
                    ConfirmAction::RestartKiosk,
                ),
                6 => {
                    if self.state.kiosk_active {
                        self.ask_confirm(
                            " Aturar el quiosc? ",
                            &format!("Es tancarà Odoo 20 de la pantalla.\n{SALE_WARNING}"),
                            "[S] Sí, atura",
                            ConfirmAction::StopKiosk,
                        );
                    } else {
                        self.start_task(TaskKind::ToggleKiosk(true));
                    }
                }
                _ => {}
            },
            TabKind::Printer => match idx {
                0 => self.ask_confirm(
                    " Imprimir tiquet de prova? ",
                    "S'enviarà un tiquet curt de prova CUPS a POS-80 (sense tocar Odoo ni VeriFactu).",
                    "[S] Imprimeix prova",
                    ConfirmAction::PrintTest,
                ),
                1 => self.ask_confirm(
                    " Buidar cua d'impressió? ",
                    &format!("S'eliminaran tots els treballs pendents de POS-80.\n{SALE_WARNING}"),
                    "[S] Buida cua",
                    ConfirmAction::CancelJobs,
                ),
                2 => self.start_task(TaskKind::TogglePrinter(!self.state.printer_enabled)),
                3 => self.start_task(TaskKind::ReconfiguringPrinter),
                4 => self.start_task(TaskKind::RestartingCups),
                _ => {}
            },
            TabKind::Network => match idx {
                0 => self.start_task(TaskKind::TestingNetwork),
                1 => self.start_task(TaskKind::SyncingNtp),
                2 => match read_rdp_password() {
                    Ok(pass) => self.open_viewer(
                        " Contrasenya RDP (usuari: tpv) ",
                        vec![
                            String::new(),
                            "  Usuari:      tpv".to_string(),
                            format!("  Contrasenya: {pass}"),
                            String::new(),
                            "  Túnel SSH:   ssh -N -L 3389:127.0.0.1:3389 -p 662 -i ~/.ssh/id_ed25519.3 crashbit@tpv-calantonia".to_string(),
                        ],
                        false,
                    ),
                    Err(e) => {
                        self.status_ok = false;
                        self.status_msg = e;
                    }
                },
                3 => self.ask_confirm(
                    " Regenerar contrasenya RDP? ",
                    "Es generarà una nova contrasenya aleatòria. Caldrà reiniciar el quiosc perquè tingui efecte.",
                    "[S] Genera nova contrasenya",
                    ConfirmAction::RegenRdp,
                ),
                4 => {
                    let lines = fetch_tailscale_status();
                    self.open_viewer(" Estat detallat de Tailscale ", lines, false);
                }
                _ => {}
            },
            TabKind::System => match idx {
                0 => self.start_task(TaskKind::CheckingUpdates),
                1 => self.ask_confirm(
                    " Preparar actualització bootc? ",
                    &format!("Descarregarà i prepararà la nova imatge (NO reiniciarà sola; caldrà reiniciar a mà).\n{SALE_WARNING}"),
                    "[S] Prepara actualització",
                    ConfirmAction::ApplyUpgrade,
                ),
                2 => self.ask_confirm(
                    " Tornar a la versió anterior (rollback)? ",
                    &format!("Reiniciarà la Pi amb la imatge anterior desada per bootc.\n{SALE_WARNING}"),
                    "[S] Fes rollback i reinicia",
                    ConfirmAction::RollbackBootc,
                ),
                3 => self.start_task(TaskKind::GeneratingReport),
                4 => self.open_viewer(
                    " Logs · Quiosc (journalctl _UID=tpv) ",
                    fetch_logs_by_filter(LogFilter::Kiosk),
                    true,
                ),
                5 => self.open_viewer(
                    " Logs · Control de salut (greenboot) ",
                    fetch_logs_by_filter(LogFilter::Greenboot),
                    true,
                ),
                6 => self.open_viewer(
                    " Logs · Impressora (CUPS / POS-80) ",
                    fetch_logs_by_filter(LogFilter::Printer),
                    true,
                ),
                7 => self.open_viewer(
                    " Logs · Errors del sistema ",
                    fetch_logs_by_filter(LogFilter::Errors),
                    true,
                ),
                8 => self.open_viewer(
                    " Logs · Accions tpv-ctl ",
                    fetch_logs_by_filter(LogFilter::Actions),
                    true,
                ),
                9 => self.ask_confirm(
                    " Reiniciar la Raspberry Pi? ",
                    &format!("Es reiniciarà tot el sistema.\n{SALE_WARNING}"),
                    "[S] Reinicia la Pi",
                    ConfirmAction::RebootPi,
                ),
                10 => self.ask_confirm(
                    " Apagar la Raspberry Pi? ",
                    &format!("S'apagarà del tot la Raspberry Pi.\n{SALE_WARNING}"),
                    "[S] Apaga la Pi",
                    ConfirmAction::PoweroffPi,
                ),
                _ => {}
            },
        }
    }

    fn execute_confirm(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::ApplyRecommended => self.start_task(TaskKind::ApplyingRecommended),
            ConfirmAction::RestartKiosk => self.start_task(TaskKind::RestartingKiosk),
            ConfirmAction::ClearCache => self.start_task(TaskKind::ClearingCache),
            ConfirmAction::StopKiosk => self.start_task(TaskKind::ToggleKiosk(false)),
            ConfirmAction::PrintTest => self.start_task(TaskKind::PrintingTest),
            ConfirmAction::CancelJobs => self.start_task(TaskKind::CancelingJobs),
            ConfirmAction::RegenRdp => {
                let (ok, msg) = regenerate_rdp_password();
                self.status_ok = ok;
                self.status_msg = msg;
            }
            ConfirmAction::ApplyUpgrade => self.start_task(TaskKind::ApplyingUpgrade),
            ConfirmAction::RollbackBootc => self.start_task(TaskKind::RollingBack),
            ConfirmAction::RebootPi => self.start_task(TaskKind::Rebooting),
            ConfirmAction::PoweroffPi => self.start_task(TaskKind::PoweringOff),
        }
    }
}

fn get_control_state_fast_init() -> ControlState {
    let cache = CachedExpensive {
        fw_zones: Some(("Prem [3] o [F5] per llegir".to_string(), "Prem [3] o [F5] per llegir".to_string())),
        ..Default::default()
    };
    get_control_state_with_cached(&cache)
}

pub fn run_tui() -> i32 {
    if let Err(e) = enable_raw_mode() {
        eprintln!("Error iniciant terminal raw: {e}");
        return 1;
    }
    let mut stdout = io::stdout();
    if let Err(e) = execute!(stdout, EnterAlternateScreen) {
        let _ = disable_raw_mode();
        eprintln!("Error entrant a pantalla alternativa: {e}");
        return 1;
    }

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = match Terminal::new(backend) {
        Ok(t) => t,
        Err(e) => {
            let _ = disable_raw_mode();
            eprintln!("Error creant terminal ratatui: {e}");
            return 1;
        }
    };

    let res = event_loop(&mut terminal);

    let _ = disable_raw_mode();
    let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen);
    let _ = terminal.show_cursor();

    match res {
        Ok(_) => 0,
        Err(e) => {
            eprintln!("Error a la TUI: {e}");
            1
        }
    }
}

fn event_loop(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
    let mut app = App::new();

    loop {
        app.poll_task();
        app.poll_bg_refresh();

        if app.running_task.is_none()
            && app.modal.is_none()
            && app.last_refresh.elapsed() >= Duration::from_secs(5)
        {
            let need_fw = app.current_tab() == TabKind::Network
                && app.last_fw_refresh.elapsed() >= Duration::from_secs(300);
            let need_odoo = app.last_odoo_refresh.elapsed() >= Duration::from_secs(60);
            app.start_bg_refresh(false, need_fw, need_odoo);
        }
        app.spinner_idx = (app.spinner_idx + 1) % SPINNER_FRAMES.len();

        terminal.draw(|f| draw_ui(f, &app))?;

        let tick = if app.running_task.is_some() {
            Duration::from_millis(100)
        } else {
            Duration::from_millis(250)
        };

        if event::poll(tick)? {
            if let Event::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press {
                    continue;
                }

                if let Some(modal) = &mut app.modal {
                    match modal {
                        Modal::Confirm { action, .. } => {
                            let act = *action;
                            match key.code {
                                KeyCode::Char('s' | 'S' | 'y' | 'Y') | KeyCode::Enter => {
                                    app.modal = None;
                                    app.execute_confirm(act);
                                }
                                KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                                    app.modal = None;
                                }
                                _ => {}
                            }
                        }
                        Modal::TextViewer { lines, scroll, .. } => match key.code {
                            KeyCode::Up | KeyCode::Char('k') => {
                                *scroll = scroll.saturating_sub(1);
                            }
                            KeyCode::Down | KeyCode::Char('j') => {
                                let max_scroll = lines.len().saturating_sub(5) as u16;
                                if *scroll < max_scroll {
                                    *scroll += 1;
                                }
                            }
                            KeyCode::Char('q' | 'Q' | 'l' | 'L') | KeyCode::Esc => {
                                app.modal = None;
                            }
                            _ => {}
                        },
                    }
                    continue;
                }

                let prev_tab = app.tab;
                match key.code {
                    KeyCode::Char('q' | 'Q') | KeyCode::Esc => break,
                    KeyCode::Tab | KeyCode::Right => app.tab = (app.tab + 1) % 4,
                    KeyCode::BackTab | KeyCode::Left => app.tab = (app.tab + 3) % 4,
                    KeyCode::Char('1') => app.tab = 0,
                    KeyCode::Char('2') => app.tab = 1,
                    KeyCode::Char('3') => app.tab = 2,
                    KeyCode::Char('4') => app.tab = 3,
                    KeyCode::Up | KeyCode::Char('k') => {
                        let s = &mut app.selected[app.tab];
                        if *s > 0 {
                            *s -= 1;
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        let max = app.current_tab().item_count() - 1;
                        let s = &mut app.selected[app.tab];
                        if *s < max {
                            *s += 1;
                        }
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => app.activate_selected(),
                    KeyCode::Char('r' | 'R') => app.ask_confirm(
                        " Reiniciar el quiosc? ",
                        &format!("Es reiniciarà tpv-kiosk.service.\n{SALE_WARNING}"),
                        "[S] Sí, reinicia",
                        ConfirmAction::RestartKiosk,
                    ),
                    KeyCode::Char('l' | 'L') => app.open_viewer(
                        " Logs · Quiosc (journalctl _UID=tpv) ",
                        fetch_logs_by_filter(LogFilter::Kiosk),
                        true,
                    ),
                    KeyCode::F(5) => {
                        app.start_bg_refresh(true, true, true);
                        app.status_ok = true;
                        app.status_msg = "Refrescant tot en segon pla...".to_string();
                    }
                    _ => {}
                }

                if app.tab != prev_tab && app.current_tab() == TabKind::Network {
                    if app.last_fw_refresh.elapsed() >= Duration::from_secs(300)
                        || app.state.fw_public.starts_with("Prem")
                    {
                        app.start_bg_refresh(false, true, false);
                    }
                }
            }
        }
    }
    Ok(())
}

fn draw_ui(f: &mut ratatui::Frame, app: &App) {
    let area = f.area();
    let root = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(6), // Capçalera + Semàfor "Puc obrir la caixa?"
            Constraint::Length(3), // Pestanyes
            Constraint::Min(10),   // Cos 2 columnes
            Constraint::Length(4), // Detall
            Constraint::Length(4), // Estat i dreceres
        ])
        .split(area);

    draw_header(f, root[0], app);
    draw_tabs(f, root[1], app);

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(56), Constraint::Percentage(44)])
        .split(root[2]);

    draw_menu(f, body[0], app);
    draw_live_panel(f, body[1], app);
    draw_detail(f, root[3], app);
    draw_footer(f, root[4], app);

    if let Some(modal) = &app.modal {
        match modal {
            Modal::Confirm {
                title,
                body,
                yes_label,
                ..
            } => draw_confirm_modal(f, area, title, body, yes_label, "[N] Cancel·la"),
            Modal::TextViewer {
                title,
                lines,
                scroll,
            } => draw_text_modal(f, area, title, lines, *scroll),
        }
    }
}

fn draw_header(f: &mut ratatui::Frame, area: Rect, app: &App) {
    let (caixa_badge, caixa_msg, caixa_col) = match app.caixa_status() {
        CaixaStatus::Green(m) => (" ● CAIXA LLESTA ", m, Color::Green),
        CaixaStatus::Yellow(m) => (" ▲ ATENCIÓ ", m, Color::Yellow),
        CaixaStatus::Red(m) => (" ✖ NO OPERATIVA ", m, Color::Red),
    };

    let badge = Span::styled(
        caixa_badge,
        Style::default().fg(Color::Black).bg(caixa_col).add_modifier(Modifier::BOLD),
    );

    let temp_span = match app.metrics.cpu_temp_c {
        Some(t) => {
            let color = if t >= 75.0 {
                Color::Red
            } else if t >= 65.0 {
                Color::Yellow
            } else {
                Color::Green
            };
            Span::styled(format!("{t:.1}°C"), Style::default().fg(color).add_modifier(Modifier::BOLD))
        }
        None => Span::styled("N/A", Style::default().fg(Color::DarkGray)),
    };

    let freq_str = app
        .metrics
        .cpu_freq_mhz
        .map(|f| format!("{f} MHz"))
        .unwrap_or_else(|| "N/A".to_string());

    let line1 = Line::from(vec![
        Span::styled(" Puc obrir la caixa? ", Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
        Span::styled(caixa_msg, Style::default().fg(caixa_col)),
    ]);

    let line2 = Line::from(vec![
        Span::styled(" Host: ", Style::default().fg(Color::DarkGray)),
        Span::styled(&app.metrics.hostname, Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
        Span::raw("   "),
        Span::styled("RAM: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            format!("{}/{} MiB", app.metrics.mem_used_mb, app.metrics.mem_total_mb),
            Style::default().fg(Color::Cyan),
        ),
        Span::raw("   "),
        Span::styled("CPU: ", Style::default().fg(Color::DarkGray)),
        Span::styled(freq_str, Style::default().fg(Color::White)),
        Span::raw("   "),
        Span::styled("Temp: ", Style::default().fg(Color::DarkGray)),
        temp_span,
        Span::raw("   "),
        Span::styled("Uptime: ", Style::default().fg(Color::DarkGray)),
        Span::styled(&app.metrics.uptime_str, Style::default().fg(Color::White)),
    ]);

    let age_warn = match app.metrics.bootc_age_days {
        Some(d) if d > 14 => Span::styled(format!(" ⚠ ({d}d > 14d)"), Style::default().fg(Color::Yellow)),
        Some(d) => Span::styled(format!(" ({d}d)"), Style::default().fg(Color::DarkGray)),
        None => Span::raw(""),
    };

    let line3 = Line::from(vec![
        Span::styled(" Odoo: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            &app.state.odoo_https_status,
            Style::default().fg(if app.state.odoo_https_ok { Color::Green } else { Color::Red }),
        ),
        Span::raw("  │  "),
        Span::styled("POS-80: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            &app.state.printer_status,
            Style::default().fg(if app.state.printer_usb_connected && app.state.printer_enabled {
                Color::Green
            } else {
                Color::Yellow
            }),
        ),
        Span::raw("  │  "),
        Span::styled("Imatge: ", Style::default().fg(Color::DarkGray)),
        Span::styled(&app.metrics.bootc_version, Style::default().fg(Color::Gray)),
        age_warn,
    ]);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(caixa_col))
        .title(Line::from(vec![
            Span::styled(" TPV Ca l'Antònia · Centre de Control ", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
            badge,
            Span::raw(" "),
        ]));

    let para = Paragraph::new(vec![line1, line2, line3]).block(block);
    f.render_widget(para, area);
}

fn draw_tabs(f: &mut ratatui::Frame, area: Rect, app: &App) {
    let titles = vec![
        " [1] Quiosc i Rendiment ",
        " [2] Impressora (POS-80) ",
        " [3] Xarxa i Seguretat ",
        " [4] Sistema, Disc i Logs ",
    ];
    let tabs = Tabs::new(titles)
        .select(app.tab)
        .block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(Color::DarkGray)),
        )
        .style(Style::default().fg(Color::Gray))
        .highlight_style(
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        );
    f.render_widget(tabs, area);
}

fn row_item<'a>(label: &str, badge: Span<'a>, extra: Option<Span<'a>>) -> ListItem<'a> {
    let mut spans = vec![Span::raw(format!("{:<30}", label)), badge];
    if let Some(ex) = extra {
        spans.push(ex);
    }
    ListItem::new(Line::from(spans))
}

fn draw_menu(f: &mut ratatui::Frame, area: Rect, app: &App) {
    let spin = SPINNER_FRAMES[app.spinner_idx];
    let active_task = app.running_task.as_ref().map(|t| t.kind);

    let rows: Vec<ListItem> = match app.current_tab() {
        TabKind::Kiosk => {
            let gpu_mismatch =
                app.state.gpu_mode_cfg != app.state.gpu_mode_live && app.state.kiosk_active;
            let gpu_failed = app.state.gpu_mode_live == "fallback_cpu";
            let nice_mismatch = app
                .state
                .nice_live
                .map(|n| n != app.state.nice_cfg)
                .unwrap_or(false);

            let gpu_badge = match app.state.gpu_mode_cfg.as_str() {
                "cpu" => Span::styled("[ ● CPU (recomanat) ]", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
                "vulkan" => Span::styled("[ ◆ Vulkan (Exp.) ]", Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD)),
                _ => Span::styled("[ ▲ OpenGL ]", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
            };
            let gpu_extra = if gpu_failed {
                Some(Span::styled(" ✖ FALLA", Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)))
            } else if gpu_mismatch {
                Some(Span::styled(" ⚠ Reinici", Style::default().fg(Color::Yellow)))
            } else {
                None
            };

            let gov_badge = if app.state.governor_cfg == "performance" {
                Span::styled("[ ON ● ] performance", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD))
            } else {
                Span::styled(format!("[ OFF ○ ] {}", app.state.governor_live), Style::default().fg(Color::Gray))
            };

            let nice_badge = if app.state.nice_cfg < 0 {
                Span::styled(format!("[ ON ● ] Nice={}", app.state.nice_cfg), Style::default().fg(Color::Green).add_modifier(Modifier::BOLD))
            } else {
                Span::styled("[ OFF ○ ] Nice=0", Style::default().fg(Color::Gray))
            };
            let nice_extra = if nice_mismatch {
                Some(Span::styled(" ⚠ Reinici", Style::default().fg(Color::Yellow)))
            } else {
                None
            };

            let rec_badge = if active_task == Some(TaskKind::ApplyingRecommended) {
                Span::styled(format!("[ {spin} APLICANT ]"), Style::default().fg(Color::Yellow))
            } else {
                Span::styled("[ APLICA TOT ]", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD))
            };

            let cache_badge = if active_task == Some(TaskKind::ClearingCache) {
                Span::styled(format!("[ {spin} NETEJANT ]"), Style::default().fg(Color::Yellow))
            } else {
                Span::styled("[ NETEJA CAU ]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD))
            };

            let restart_badge = if active_task == Some(TaskKind::RestartingKiosk) {
                Span::styled(format!("[ {spin} REINICIANT ]"), Style::default().fg(Color::Yellow))
            } else {
                Span::styled("[ REINICIA ]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD))
            };

            let toggle_badge = if app.state.kiosk_active {
                Span::styled("[ ATURA QUIOSC ]", Style::default().fg(Color::Red).add_modifier(Modifier::BOLD))
            } else {
                Span::styled("[ INICIA QUIOSC ]", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD))
            };

            vec![
                row_item("Mode gràfic Chromium", gpu_badge, gpu_extra),
                row_item("Governador CPU (performance)", gov_badge, None),
                row_item("Prioritat Chromium (user@tpv)", nice_badge, nice_extra),
                row_item("Valors recomanats", rec_badge, None),
                row_item("Netejar cau de Chromium", cache_badge, None),
                row_item("Reiniciar Quiosc", restart_badge, None),
                row_item("Estat servei Quiosc", toggle_badge, None),
            ]
        }
        TabKind::Printer => vec![
            row_item(
                "Imprimir tiquet de prova CUPS",
                if active_task == Some(TaskKind::PrintingTest) {
                    Span::styled(format!("[ {spin} IMPRIMINT ]"), Style::default().fg(Color::Yellow))
                } else {
                    Span::styled("[ IMPRIMEIX PROVA ]", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD))
                },
                None,
            ),
            row_item(
                "Netejar cua d'impressió",
                if active_task == Some(TaskKind::CancelingJobs) {
                    Span::styled(format!("[ {spin} NETEJANT ]"), Style::default().fg(Color::Yellow))
                } else {
                    Span::styled(
                        format!("[ BUIDA ({}) ]", app.state.printer_jobs.len()),
                        Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                    )
                },
                None,
            ),
            row_item(
                "Pausar / Reprendre cua POS-80",
                if app.state.printer_enabled {
                    Span::styled("[ ACTIVA · PAUSA ]", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD))
                } else {
                    Span::styled("[ PAUSADA · REPRÈN ]", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))
                },
                None,
            ),
            row_item(
                "Reconfigurar impressora POS-80",
                if active_task == Some(TaskKind::ReconfiguringPrinter) {
                    Span::styled(format!("[ {spin} RECONFIGURANT ]"), Style::default().fg(Color::Yellow))
                } else {
                    Span::styled("[ RECONFIGURA ]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD))
                },
                None,
            ),
            row_item(
                "Reiniciar servei CUPS",
                if active_task == Some(TaskKind::RestartingCups) {
                    Span::styled(format!("[ {spin} REINICIANT ]"), Style::default().fg(Color::Yellow))
                } else {
                    Span::styled("[ REINICIA CUPS ]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD))
                },
                None,
            ),
        ],
        TabKind::Network => vec![
            row_item(
                "Provar Odoo/Inventari HTTPS",
                if active_task == Some(TaskKind::TestingNetwork) {
                    Span::styled(format!("[ {spin} PROVANT... ]"), Style::default().fg(Color::Yellow))
                } else {
                    Span::styled("[ PROVA HTTPS ]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD))
                },
                None,
            ),
            row_item(
                "Sincronitzar hora NTP ara",
                if active_task == Some(TaskKind::SyncingNtp) {
                    Span::styled(format!("[ {spin} SINCRONITZANT ]"), Style::default().fg(Color::Yellow))
                } else {
                    Span::styled("[ FORÇA NTP ]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD))
                },
                None,
            ),
            row_item(
                "Veure contrasenya RDP",
                Span::styled("[ MOSTRA ]", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
                None,
            ),
            row_item(
                "Regenerar contrasenya RDP",
                Span::styled("[ REGENERA ]", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
                None,
            ),
            row_item(
                "Estat detallat Tailscale",
                Span::styled("[ VEURE NODES ]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
                None,
            ),
        ],
        TabKind::System => vec![
            row_item(
                "Comprovar actualitzacions bootc",
                if active_task == Some(TaskKind::CheckingUpdates) {
                    Span::styled(format!("[ {spin} COMPROVANT ]"), Style::default().fg(Color::Yellow))
                } else {
                    Span::styled("[ COMPROVA ]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD))
                },
                None,
            ),
            row_item(
                "Preparar actualització bootc",
                if active_task == Some(TaskKind::ApplyingUpgrade) {
                    Span::styled(format!("[ {spin} PREPARANT ]"), Style::default().fg(Color::Yellow))
                } else {
                    Span::styled("[ BOOTC UPGRADE ]", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD))
                },
                None,
            ),
            row_item(
                "Tornar a versió anterior",
                Span::styled(
                    format!("[ ROLLBACK ({}) ]", app.metrics.bootc_rollback),
                    Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                ),
                None,
            ),
            row_item(
                "Generar informe de suport",
                if active_task == Some(TaskKind::GeneratingReport) {
                    Span::styled(format!("[ {spin} GENERANT ]"), Style::default().fg(Color::Yellow))
                } else {
                    Span::styled("[ EXPORTA (0600) ]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD))
                },
                None,
            ),
            row_item("Logs · Quiosc (_UID=tpv)", Span::styled("[ OBRE LOGS ]", Style::default().fg(Color::Cyan)), None),
            row_item("Logs · Control de salut", Span::styled("[ OBRE LOGS ]", Style::default().fg(Color::Cyan)), None),
            row_item("Logs · Impressora (CUPS)", Span::styled("[ OBRE LOGS ]", Style::default().fg(Color::Cyan)), None),
            row_item("Logs · Errors del sistema", Span::styled("[ OBRE LOGS ]", Style::default().fg(Color::Yellow)), None),
            row_item("Logs · Accions tpv-ctl", Span::styled("[ AUDITORIA ]", Style::default().fg(Color::Green)), None),
            row_item("Reiniciar Raspberry Pi", Span::styled("[ REBOOT ]", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)), None),
            row_item("Apagar Raspberry Pi", Span::styled("[ POWEROFF ]", Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)), None),
        ],
    };

    let list = List::new(rows)
        .block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(Color::Blue))
                .title(Span::styled(" Accions ", Style::default().fg(Color::Blue).add_modifier(Modifier::BOLD))),
        )
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(30, 58, 95))
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");

    let mut list_state = ListState::default();
    list_state.select(Some(app.current_idx()));
    f.render_stateful_widget(list, area, &mut list_state);
}

fn kv_line(k: &str, v: String, col: Color) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!(" {:<16}", k), Style::default().fg(Color::DarkGray)),
        Span::styled(v, Style::default().fg(col)),
    ])
}

fn draw_live_panel(f: &mut ratatui::Frame, area: Rect, app: &App) {
    let kc: &KernelCounters = &app.metrics.kernel_counters;
    let lines: Vec<Line> = match app.current_tab() {
        TabKind::Kiosk => vec![
            kv_line("Servei:", if app.state.kiosk_active { "ACTIU".into() } else { "ATURAT".into() }, if app.state.kiosk_active { Color::Green } else { Color::Red }),
            kv_line("Chromium viu:", if app.state.chromium_alive { "Sí".into() } else { "No".into() }, if app.state.chromium_alive { Color::Green } else { Color::Red }),
            kv_line("PID / Reinicis:", format!("{} / NRestarts={}", app.state.kiosk_pid.map(|p| p.to_string()).unwrap_or_else(|| "-".into()), app.state.kiosk_restarts), Color::White),
            kv_line("GPU configurada:", gpu_label(&app.state.gpu_mode_cfg).into(), Color::Cyan),
            kv_line("GPU en directe:", gpu_label(&app.state.gpu_mode_live).into(), if app.state.gpu_mode_live == "fallback_cpu" { Color::Red } else { Color::Green }),
            kv_line("Governador:", app.state.governor_live.clone(), Color::White),
            kv_line("Nice Chromium:", app.state.nice_live.map(|n| n.to_string()).unwrap_or_else(|| "aturat".into()), Color::White),
            kv_line("URL principal:", app.state.kiosk_url.clone(), Color::Gray),
            kv_line("URLs extra:", app.state.kiosk_extra_urls.clone(), Color::DarkGray),
        ],
        TabKind::Printer => {
            let mut v = vec![
                kv_line("Servei CUPS:", if app.state.cups_active { "ACTIU".into() } else { "ATURAT".into() }, if app.state.cups_active { Color::Green } else { Color::Red }),
                kv_line("Estat cua:", app.state.printer_status.clone(), if app.state.printer_usb_connected { Color::Green } else { Color::Yellow }),
                kv_line("USB físic:", app.state.printer_usb_name.clone(), if app.state.printer_usb_connected { Color::Cyan } else { Color::Yellow }),
                kv_line("Cua habilitada:", if app.state.printer_enabled { "Sí".into() } else { "Pausada".into() }, Color::White),
                kv_line("Treballs pendents:", app.state.printer_jobs.len().to_string(), Color::White),
            ];
            for job in app.state.printer_jobs.iter().take(4) {
                v.push(Line::from(Span::styled(format!("  • {job}"), Style::default().fg(Color::Gray))));
            }
            v
        }
        TabKind::Network => vec![
            kv_line("Odoo HTTPS:", app.state.odoo_https_status.clone(), if app.state.odoo_https_ok { Color::Green } else { Color::Red }),
            kv_line("Ethernet end0:", app.state.eth_info.clone(), Color::White),
            kv_line("Tailscale IP:", app.state.tailscale_ip.clone().unwrap_or_else(|| "Desconnectat".into()), if app.state.tailscale_ip.is_some() { Color::Green } else { Color::Yellow }),
            kv_line("SSH (:662):", if app.state.ssh_listening { "Escoltant".into() } else { "Inactiu".into() }, if app.state.ssh_listening { Color::Green } else { Color::Red }),
            kv_line("RDP (:3389):", if app.state.rdp_listening { "Escoltant (túnel)".into() } else { "Inactiu".into() }, if app.state.rdp_listening { Color::Green } else { Color::Yellow }),
            kv_line("NTP:", if app.state.ntp_synced { "Sincronitzat".into() } else { "Sense hora".into() }, if app.state.ntp_synced { Color::Green } else { Color::Yellow }),
            kv_line("Zona public:", app.state.fw_public.clone(), Color::Cyan),
            kv_line("Zona tailscale:", app.state.fw_tailscale.clone(), Color::Cyan),
        ],
        TabKind::System => vec![
            kv_line("Imatge bootc:", app.metrics.bootc_version.clone(), Color::Cyan),
            kv_line("Rollback:", app.metrics.bootc_rollback.clone(), Color::White),
            kv_line("Disc /var:", app.metrics.disk_var.clone(), if app.metrics.disk_var_pct >= 85 { Color::Yellow } else { Color::White }),
            kv_line("Disc /boot:", app.metrics.disk_boot.clone(), Color::White),
            kv_line("SSD SMART:", app.metrics.ssd_health.clone(), if app.metrics.ssd_health.starts_with("SA") { Color::Green } else { Color::Gray }),
            kv_line("Detall SSD:", app.metrics.ssd_detail.clone(), Color::DarkGray),
            kv_line(
                "Nucli (arrencada):",
                format!(
                    "I/O:{} UV:{} V3D:{} OOM:{}",
                    kc.boot.io_errors, kc.boot.under_voltage, kc.boot.v3d_resets, kc.boot.oom_kills
                ),
                if kc.boot.io_errors + kc.boot.under_voltage + kc.boot.v3d_resets + kc.boot.oom_kills > 0 {
                    Color::Yellow
                } else {
                    Color::Green
                },
            ),
            kv_line(
                "Nucli (7 dies):",
                format!(
                    "I/O:{} UV:{} V3D:{} OOM:{} Brutes:{}",
                    kc.week.io_errors, kc.week.under_voltage, kc.week.v3d_resets, kc.week.oom_kills, kc.unclean_boots
                ),
                if kc.week.io_errors + kc.week.under_voltage + kc.week.v3d_resets + kc.week.oom_kills + kc.unclean_boots > 0 {
                    Color::Yellow
                } else {
                    Color::Green
                },
            ),
            kv_line("Càrrega / WDT:", format!("{} | {}", app.metrics.load_avg, if app.state.watchdog_active { "Watchdog 14s" } else { "WDT inactiu" }), Color::White),
        ],
    };

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::DarkGray))
        .title(Span::styled(" Informació en directe ", Style::default().fg(Color::Gray).add_modifier(Modifier::BOLD)));

    let para = Paragraph::new(lines).wrap(Wrap { trim: false }).block(block);
    f.render_widget(para, area);
}

fn draw_detail(f: &mut ratatui::Frame, area: Rect, app: &App) {
    let idx = app.current_idx();
    let text = match (app.current_tab(), idx) {
        (TabKind::Kiosk, 0) => "Canvia entre CPU (--disable-gpu, recomanat), Vulkan (experimental) i OpenGL.\nLa verificació en directe llegeix el procés fill --type=gpu-process.",
        (TabKind::Kiosk, 1) => "Fixa tots els nuclis de la RPi 4 a freqüència màxima (performance) o dinàmica (schedutil).",
        (TabKind::Kiosk, 2) => "Configura Nice=-5 o 0 a user@<uid>.service.d i llegeix el Nice real del procés Chromium.",
        (TabKind::Kiosk, 3) => "Restaura d'un sol cop els valors recomanats: --disable-gpu, schedutil, Nice=0 i cua POS-80 activa.",
        (TabKind::Kiosk, 4) => "Atura el quiosc, esborra NOMÉS Cache, Code Cache i GPUCache (sense tocar IndexedDB/vendes) i el reengega.",
        (TabKind::Kiosk, 5) => "Reinicia tpv-kiosk.service amb confirmació prèvia. Espera ~15 s per verificar la GPU en directe.",
        (TabKind::Kiosk, _) => "Atura o torna a engegar el quiosc gràfic Odoo 20 a la pantalla de la botiga.",

        (TabKind::Printer, 0) => "Envia un tiquet curt de prova directe via CUPS (lp -d POS-80) sense crear vendes a Odoo.",
        (TabKind::Printer, 1) => "Elimina tots els treballs pendents de la cua POS-80 (cancel -a POS-80) amb confirmació prèvia.",
        (TabKind::Printer, 2) => "Pausa o reprèn la cua CUPS de la POS-80.",
        (TabKind::Printer, 3) => "Torna a detectar la impressora USB i reconfigura la cua POS-80 amb el PPD de Zijiang/Xprinter.",
        (TabKind::Printer, _) => "Reinicia el dimoni d'impressió cups.service.",

        (TabKind::Network, 0) => "Comprova petició HTTPS real cap a erp.calantonia.cat i inventari.tailecf82c.ts.net.",
        (TabKind::Network, 1) => "Executa chronyc makestep per corregir el rellotge del sistema immediatament.",
        (TabKind::Network, 2) => "Llegeix i mostra per pantalla la contrasenya aleatòria d'RDP generada per a l'usuari tpv.",
        (TabKind::Network, 3) => "Genera una nova contrasenya aleatòria d'RDP a rdp-pass.txt (0600).",
        (TabKind::Network, _) => "Mostra la llista de nodes i l'estat complet de Tailscale (tailscale status).",

        (TabKind::System, 0) => "Consulta ghcr.io/crashbit666/fedora-iot-rpi4 per saber si hi ha una imatge nova (no modifica el sistema).",
        (TabKind::System, 1) => "Executa bootc upgrade (sense --apply): prepara la nova imatge i avisa que cal reiniciar a mà.",
        (TabKind::System, 2) => "Executa bootc rollback --apply per tornar a la versió anterior del sistema.",
        (TabKind::System, 3) => "Exporta un informe complet a /var/tmp/tpv-suport-*.txt (0600), sense contrasenyes ni /etc/kiosk.env cru.",
        (TabKind::System, 4..=8) => "Obre el visor de registres recents (journalctl) o l'auditoria d'accions de tpv-ctl.",
        (TabKind::System, 9) => "Reinicia netament tota la Raspberry Pi (systemctl reboot).",
        (TabKind::System, _) => "Apaga netament el sistema (systemctl poweroff) abans de tallar el corrent.",
    };

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::DarkGray))
        .title(Span::styled(" Detall ", Style::default().fg(Color::Gray)));

    let para = Paragraph::new(text)
        .style(Style::default().fg(Color::Gray))
        .wrap(Wrap { trim: true })
        .block(block);
    f.render_widget(para, area);
}

fn draw_footer(f: &mut ratatui::Frame, area: Rect, app: &App) {
    let (status_line, border_col) = if let Some(task) = &app.running_task {
        let frame = SPINNER_FRAMES[app.spinner_idx];
        let secs = task.started.elapsed().as_secs();
        let msg = format!(" {frame} {} ({secs}s)", task.kind.label());
        (
            Line::from(Span::styled(msg, Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))),
            Color::Yellow,
        )
    } else {
        let col = if app.status_ok { Color::Green } else { Color::Red };
        (
            Line::from(Span::styled(format!(" {}", app.status_msg), Style::default().fg(col))),
            if app.status_ok { Color::Green } else { Color::Red },
        )
    };

    let help_line = Line::from(vec![
        Span::styled(" [Tab/1-4]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw(" Seccions  "),
        Span::styled("[↑/↓]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw(" Navegar  "),
        Span::styled("[Enter/Espai]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw(" Executa  "),
        Span::styled("[R]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw(" Reinicia quiosc  "),
        Span::styled("[L]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw(" Logs  "),
        Span::styled("[F5]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw(" Refresca  "),
        Span::styled("[Q]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw(" Sortir"),
    ]);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_col))
        .title(Span::styled(" Estat ", Style::default().fg(border_col).add_modifier(Modifier::BOLD)));

    let para = Paragraph::new(vec![status_line, help_line])
        .wrap(Wrap { trim: false })
        .block(block);
    f.render_widget(para, area);
}

fn draw_confirm_modal(
    f: &mut ratatui::Frame,
    area: Rect,
    title: &str,
    body: &str,
    yes_label: &str,
    no_label: &str,
) {
    let w = area.width.min(72).max(42);
    let h = 8u16;
    let popup = Rect {
        x: area.x + area.width.saturating_sub(w) / 2,
        y: area.y + area.height.saturating_sub(h) / 2,
        width: w,
        height: h,
    };

    f.render_widget(Clear, popup);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Yellow))
        .title(Span::styled(title, Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)));

    let text = vec![
        Line::from(body),
        Line::from(""),
        Line::from(vec![
            Span::styled(yes_label, Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
            Span::raw("    "),
            Span::styled(no_label, Style::default().fg(Color::Gray)),
        ]),
    ];

    let para = Paragraph::new(text).wrap(Wrap { trim: true }).block(block);
    f.render_widget(para, popup);
}

fn draw_text_modal(f: &mut ratatui::Frame, area: Rect, title: &str, lines: &[String], scroll: u16) {
    let w = area.width.saturating_sub(6).max(44);
    let h = area.height.saturating_sub(4).max(12);
    let popup = Rect {
        x: area.x + area.width.saturating_sub(w) / 2,
        y: area.y + area.height.saturating_sub(h) / 2,
        width: w,
        height: h,
    };

    f.render_widget(Clear, popup);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(Span::styled(
            format!("{title} · [↑/↓] Scroll · [Esc/Q] Tancar "),
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        ));

    let text: Vec<Line> = lines.iter().map(|l| Line::from(l.as_str())).collect();
    let para = Paragraph::new(text)
        .style(Style::default().fg(Color::Gray))
        .scroll((scroll, 0))
        .wrap(Wrap { trim: false })
        .block(block);
    f.render_widget(para, popup);
}
