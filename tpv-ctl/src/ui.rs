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
use ratatui::widgets::{Block, BorderType, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Terminal;

use crate::actions::{
    apply_bootc_upgrade, check_bootc_updates, fetch_recent_logs, reconfigure_printer,
    restart_kiosk, set_cpu_governor, set_gpu_mode_default, set_kiosk_nice_default,
};
use crate::state::{
    get_control_state, get_metrics, get_metrics_with_cached, gpu_label, ControlState, SystemMetrics,
};

const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum TaskKind {
    CheckingUpdates,
    ApplyingUpgrade,
    RestartingKiosk,
    ReconfiguringPrinter,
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

enum Modal {
    ConfirmRestart,
    ConfirmUpgrade(String),
    Logs { lines: Vec<String>, scroll: u16 },
}

struct App {
    metrics: SystemMetrics,
    state: ControlState,
    selected: usize,
    status_msg: String,
    status_ok: bool,
    modal: Option<Modal>,
    running_task: Option<RunningTask>,
    spinner_idx: usize,
    last_refresh: Instant,
}

impl App {
    fn new() -> Self {
        Self {
            metrics: get_metrics(),
            state: get_control_state(),
            selected: 0,
            status_msg: "Lectura en temps real contra /proc, sysfs i systemd.".to_string(),
            status_ok: true,
            modal: None,
            running_task: None,
            spinner_idx: 0,
            last_refresh: Instant::now(),
        }
    }

    fn refresh(&mut self) {
        let cached_ver = self.metrics.bootc_version.clone();
        let cached_ssd = self.metrics.ssd_health.clone();
        self.metrics = get_metrics_with_cached(Some(&cached_ver), Some(&cached_ssd));
        self.state = get_control_state();
        self.last_refresh = Instant::now();
    }

    fn start_task(&mut self, kind: TaskKind) {
        if self.running_task.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let out = match kind {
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
                TaskKind::RestartingKiosk => {
                    let (ok, msg) = restart_kiosk();
                    TaskOutcome::Standard(ok, msg)
                }
                TaskKind::ReconfiguringPrinter => {
                    let (ok, msg) = reconfigure_printer();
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
                        self.modal = Some(Modal::ConfirmUpgrade(summary));
                    }
                }
            }
            self.refresh();
        }
    }

    fn activate_selected(&mut self) {
        if self.running_task.is_some() {
            return;
        }
        match self.selected {
            0 => {
                let next = match self.state.gpu_mode_cfg.as_str() {
                    "cpu" => "vulkan",
                    "vulkan" => "opengl",
                    _ => "cpu",
                };
                let (ok, msg) = set_gpu_mode_default(next);
                self.status_ok = ok;
                self.status_msg = msg;
                self.refresh();
                if ok {
                    self.modal = Some(Modal::ConfirmRestart);
                }
            }
            1 => {
                let next = self.state.governor_cfg != "performance";
                let (ok, msg) = set_cpu_governor(next);
                self.status_ok = ok;
                self.status_msg = msg;
                self.refresh();
            }
            2 => {
                let next = self.state.nice_cfg == 0;
                let (ok, msg) = set_kiosk_nice_default(next);
                self.status_ok = ok;
                self.status_msg = msg;
                self.refresh();
                if ok {
                    self.modal = Some(Modal::ConfirmRestart);
                }
            }
            3 => self.start_task(TaskKind::ReconfiguringPrinter),
            4 => self.start_task(TaskKind::RestartingKiosk),
            5 => self.start_task(TaskKind::CheckingUpdates),
            _ => {}
        }
    }

    fn open_logs(&mut self) {
        let lines = fetch_recent_logs();
        let scroll = lines.len().saturating_sub(14) as u16;
        self.modal = Some(Modal::Logs { lines, scroll });
    }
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
        if app.running_task.is_none()
            && app.modal.is_none()
            && app.last_refresh.elapsed() >= Duration::from_secs(3)
        {
            app.refresh();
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
                        Modal::ConfirmRestart => match key.code {
                            KeyCode::Char('s' | 'S' | 'y' | 'Y') | KeyCode::Enter => {
                                app.modal = None;
                                app.start_task(TaskKind::RestartingKiosk);
                            }
                            KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                                app.modal = None;
                            }
                            _ => {}
                        },
                        Modal::ConfirmUpgrade(_) => match key.code {
                            KeyCode::Char('s' | 'S' | 'y' | 'Y') | KeyCode::Enter => {
                                app.modal = None;
                                app.start_task(TaskKind::ApplyingUpgrade);
                            }
                            KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                                app.modal = None;
                            }
                            _ => {}
                        },
                        Modal::Logs { lines, scroll } => match key.code {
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

                match key.code {
                    KeyCode::Char('q' | 'Q') | KeyCode::Esc => break,
                    KeyCode::Up | KeyCode::Char('k') => {
                        if app.selected > 0 {
                            app.selected -= 1;
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if app.selected < 5 {
                            app.selected += 1;
                        }
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => app.activate_selected(),
                    KeyCode::Char('r' | 'R') => app.start_task(TaskKind::RestartingKiosk),
                    KeyCode::Char('l' | 'L') => app.open_logs(),
                    KeyCode::F(5) => {
                        app.metrics = get_metrics();
                        app.state = get_control_state();
                        app.last_refresh = Instant::now();
                        app.status_ok = true;
                        app.status_msg = "Estat refrescat en temps real.".to_string();
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

fn draw_ui(f: &mut ratatui::Frame, app: &App) {
    let area = f.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(6), // Capçalera i mètriques
            Constraint::Min(10),   // Llista d'opcions
            Constraint::Length(4), // Detall de l'opció seleccionada
            Constraint::Length(4), // Estat i dreceres
        ])
        .split(area);

    draw_header(f, chunks[0], app);
    draw_menu(f, chunks[1], app);
    draw_detail(f, chunks[2], app);
    draw_footer(f, chunks[3], app);

    if let Some(modal) = &app.modal {
        match modal {
            Modal::ConfirmRestart => draw_confirm_modal(
                f,
                area,
                " Reiniciar quiosc? ",
                "Cal reiniciar tpv-kiosk per aplicar aquest canvi.",
                "[S] Sí, reinicia ara",
                "[N] Més tard",
            ),
            Modal::ConfirmUpgrade(summary) => draw_confirm_modal(
                f,
                area,
                " Actualització disponible ",
                &format!("Nova imatge detectada ({summary}). Actualitzar i reiniciar la Pi ara?"),
                "[S] Actualitza i reinicia",
                "[N] Ara no",
            ),
            Modal::Logs { lines, scroll } => draw_logs_modal(f, area, lines, *scroll),
        }
    }
}

fn draw_header(f: &mut ratatui::Frame, area: Rect, app: &App) {
    let all_ok = app.state.kiosk_active && app.state.cups_active;
    let badge = if all_ok {
        Span::styled(
            " ● OPERATIU ",
            Style::default().fg(Color::Black).bg(Color::Green).add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            " ▲ REVISAR SERVEIS ",
            Style::default().fg(Color::Black).bg(Color::Yellow).add_modifier(Modifier::BOLD),
        )
    };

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
        Span::styled("Imatge: ", Style::default().fg(Color::DarkGray)),
        Span::styled(&app.metrics.bootc_version, Style::default().fg(Color::Gray)),
    ]);

    let svc_badge = |label: &str, active: bool, extra: Option<&str>| -> Vec<Span> {
        let (txt, col) = if active {
            ("ACTIU", Color::Green)
        } else {
            ("ATURAT", Color::Red)
        };
        let mut v = vec![
            Span::styled(format!(" {label}: "), Style::default().fg(Color::DarkGray)),
            Span::styled(txt, Style::default().fg(col).add_modifier(Modifier::BOLD)),
        ];
        if let Some(ex) = extra {
            v.push(Span::styled(format!(" ({ex})"), Style::default().fg(Color::Gray)));
        }
        v
    };

    let mut line2_spans = Vec::new();
    line2_spans.extend(svc_badge("Quiosc", app.state.kiosk_active, None));
    line2_spans.push(Span::raw("  │ "));
    line2_spans.extend(svc_badge(
        "CUPS",
        app.state.cups_active,
        Some(&app.state.printer_status),
    ));
    line2_spans.push(Span::raw("  │ "));
    line2_spans.extend(svc_badge(
        "RDP",
        app.state.rdp_listening,
        if app.state.rdp_listening { Some(":3389") } else { None },
    ));

    let line3 = Line::from(vec![
        Span::styled(" NTP: ", Style::default().fg(Color::DarkGray)),
        if app.state.ntp_synced {
            Span::styled("Sincronitzat", Style::default().fg(Color::Green))
        } else {
            Span::styled("Sense hora", Style::default().fg(Color::Yellow))
        },
        Span::raw("  │  "),
        Span::styled("Tailscale: ", Style::default().fg(Color::DarkGray)),
        match &app.state.tailscale_ip {
            Some(ip) => Span::styled(ip.clone(), Style::default().fg(Color::Green)),
            None => Span::styled("Desconnectat", Style::default().fg(Color::Yellow)),
        },
        Span::raw("  │  "),
        Span::styled("Watchdog: ", Style::default().fg(Color::DarkGray)),
        if app.state.watchdog_active {
            Span::styled("Actiu (14s)", Style::default().fg(Color::Green))
        } else {
            Span::styled("Inactiu", Style::default().fg(Color::DarkGray))
        },
        Span::raw("  │  "),
        Span::styled("SSD: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            &app.metrics.ssd_health,
            Style::default().fg(if app.metrics.ssd_health.starts_with("SA") {
                Color::Green
            } else if app.metrics.ssd_health.starts_with("ERROR") {
                Color::Red
            } else {
                Color::Gray
            }),
        ),
    ]);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(Line::from(vec![
            Span::styled(" TPV Ca l'Antònia · Centre de Control ", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
            badge,
            Span::raw(" "),
        ]));

    let para = Paragraph::new(vec![line1, Line::from(line2_spans), line3]).block(block);
    f.render_widget(para, area);
}

fn draw_menu(f: &mut ratatui::Frame, area: Rect, app: &App) {
    let gpu_mismatch = app.state.gpu_mode_cfg != app.state.gpu_mode_live && app.state.kiosk_active;
    let gpu_failed = app.state.gpu_mode_live == "fallback_cpu";
    let nice_mismatch = app.state.nice_live.map(|n| n != app.state.nice_cfg).unwrap_or(false);

    let gpu_badge = match app.state.gpu_mode_cfg.as_str() {
        "cpu" => Span::styled("[ ● CPU (--disable-gpu, recomanat) ]", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
        "vulkan" => Span::styled("[ ◆ Vulkan (Exp., no recomanat) ]", Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD)),
        _ => Span::styled("[ ▲ OpenGL / ANGLE ]", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
    };

    let gov_badge = if app.state.governor_cfg == "performance" {
        Span::styled(
            format!("[ ON ● ] ({})", app.state.governor_live),
            Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            format!("[ OFF ○ ] ({})", app.state.governor_live),
            Style::default().fg(Color::Gray),
        )
    };

    let nice_live_str = app
        .state
        .nice_live
        .map(|n| format!("en directe: {n}"))
        .unwrap_or_else(|| "aturat".to_string());
    let nice_badge = if app.state.nice_cfg < 0 {
        Span::styled(
            format!("[ ON ● ] Nice={} ({nice_live_str})", app.state.nice_cfg),
            Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            format!("[ OFF ○ ] Nice=0 ({nice_live_str})"),
            Style::default().fg(Color::Gray),
        )
    };

    let printer_badge = match &app.running_task {
        Some(t) if t.kind == TaskKind::ReconfiguringPrinter => Span::styled(
            format!("[ {} RECONFIGURANT... ]", SPINNER_FRAMES[app.spinner_idx]),
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        ),
        _ => {
            let col = if app.state.printer_usb_connected { Color::Cyan } else { Color::Yellow };
            Span::styled("[ RECONFIGURA ]", Style::default().fg(col).add_modifier(Modifier::BOLD))
        }
    };

    let restart_badge = match &app.running_task {
        Some(t) if t.kind == TaskKind::RestartingKiosk => Span::styled(
            format!("[ {} REINICIANT... ]", SPINNER_FRAMES[app.spinner_idx]),
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        ),
        _ => Span::styled("[ EXECUTA ]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
    };

    let bootc_badge = match &app.running_task {
        Some(t) if t.kind == TaskKind::CheckingUpdates => Span::styled(
            format!(
                "[ {} COMPROVANT... {}s ]",
                SPINNER_FRAMES[app.spinner_idx],
                t.started.elapsed().as_secs()
            ),
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        ),
        Some(t) if t.kind == TaskKind::ApplyingUpgrade => Span::styled(
            format!(
                "[ {} ACTUALITZANT... {}s ]",
                SPINNER_FRAMES[app.spinner_idx],
                t.started.elapsed().as_secs()
            ),
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        ),
        _ => Span::styled("[ COMPROVA ]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
    };

    let pending_tag = |show: bool| -> Span {
        if show {
            Span::styled("  ⚠ Reinici pendent", Style::default().fg(Color::Yellow))
        } else {
            Span::raw("")
        }
    };

    let gpu_status_tag = if gpu_failed {
        Span::styled("  ✖ FALLA: ha passat a programari", Style::default().fg(Color::Red).add_modifier(Modifier::BOLD))
    } else {
        pending_tag(gpu_mismatch)
    };

    let rows = vec![
        ListItem::new(Line::from(vec![
            Span::raw(format!("{:<32}", "Mode gràfic Chromium")),
            gpu_badge,
            gpu_status_tag,
        ])),
        ListItem::new(Line::from(vec![
            Span::raw(format!("{:<32}", "Governador CPU (performance)")),
            gov_badge,
        ])),
        ListItem::new(Line::from(vec![
            Span::raw(format!("{:<32}", "Prioritat Quiosc (Nice=-5)")),
            nice_badge,
            pending_tag(nice_mismatch),
        ])),
        ListItem::new(Line::from(vec![
            Span::raw(format!("{:<32}", "Reconfigurar impressora POS-80")),
            printer_badge,
        ])),
        ListItem::new(Line::from(vec![
            Span::raw(format!("{:<32}", "Reiniciar Quiosc (tpv-kiosk)")),
            restart_badge,
        ])),
        ListItem::new(Line::from(vec![
            Span::raw(format!("{:<32}", "Actualitzacions bootc")),
            bootc_badge,
        ])),
    ];

    let list = List::new(rows)
        .block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(Color::Blue))
                .title(Span::styled(" Ajustos i Proves ", Style::default().fg(Color::Blue).add_modifier(Modifier::BOLD))),
        )
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(30, 58, 95))
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");

    let mut list_state = ListState::default();
    list_state.select(Some(app.selected));
    f.render_stateful_widget(list, area, &mut list_state);
}

fn draw_detail(f: &mut ratatui::Frame, area: Rect, app: &App) {
    let text = match app.selected {
        0 => format!(
            "CPU (--disable-gpu) és el mode per defecte i recomanat. Vulkan/OpenGL són experimentals.\nConfigurat: {}  |  En directe (--type=gpu-process): {}",
            gpu_label(&app.state.gpu_mode_cfg),
            gpu_label(&app.state.gpu_mode_live)
        ),
        1 => format!(
            "Fixa la freqüència de la CPU al màxim (performance) o dinàmica (schedutil).\nS'aplica a l'instant i persisteix entre reinicis. Actual: {}",
            app.state.governor_live
        ),
        2 => "Dona prioritat de CPU (-5) al procés del quiosc i Chromium.\nRequereix reiniciar el quiosc ([R]) per aplicar-se al PID actual.".to_string(),
        3 => format!(
            "Reactiva la cua CUPS POS-80 si la impressora s'ha endollat després d'arrencar.\nEstat actual: {} (USB físic: {})",
            app.state.printer_status,
            if app.state.printer_usb_connected { "connectat" } else { "no detectat" }
        ),
        4 => "Reinicia el servei tpv-kiosk.service per aplicar canvis de configuració o refrescar Chromium.".to_string(),
        _ => "Comprova si hi ha una nova imatge a ghcr.io i permet aplicar-la (bootc upgrade --apply) amb confirmació.".to_string(),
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
        let msg = match task.kind {
            TaskKind::CheckingUpdates => format!(" {frame} Comprovant actualitzacions a ghcr.io... ({secs}s)"),
            TaskKind::ApplyingUpgrade => format!(" {frame} Aplicant actualització bootc (reiniciarà en acabar)... ({secs}s)"),
            TaskKind::RestartingKiosk => format!(" {frame} Reiniciant tpv-kiosk.service... ({secs}s)"),
            TaskKind::ReconfiguringPrinter => format!(" {frame} Reconfigurant impressora POS-80... ({secs}s)"),
        };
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
        Span::styled(" [↑/↓]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw(" Navegar  "),
        Span::styled("[Espai/Enter]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw(" Canviar  "),
        Span::styled("[R]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw(" Reiniciar  "),
        Span::styled("[L]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw(" Logs  "),
        Span::styled("[F5]", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw(" Refrescar  "),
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
    let w = area.width.min(64).max(38);
    let h = 7u16;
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

fn draw_logs_modal(f: &mut ratatui::Frame, area: Rect, lines: &[String], scroll: u16) {
    let w = area.width.saturating_sub(6).max(40);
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
            " Últims logs (tpv-kiosk / greenboot / impressora) · [↑/↓] Scroll · [Esc/L] Tancar ",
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
