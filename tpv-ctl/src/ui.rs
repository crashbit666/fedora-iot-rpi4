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
    check_bootc_updates, restart_kiosk, set_cpu_governor, set_gpu_mode_default,
    set_kiosk_nice_default,
};
use crate::state::{get_control_state, get_metrics, gpu_label, ControlState, SystemMetrics};

const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum TaskKind {
    CheckingUpdates,
    RestartingKiosk,
}

struct RunningTask {
    kind: TaskKind,
    started: Instant,
    rx: Receiver<(bool, String)>,
}

struct App {
    metrics: SystemMetrics,
    state: ControlState,
    selected: usize,
    status_msg: String,
    status_ok: bool,
    pending_restart_prompt: bool,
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
            pending_restart_prompt: false,
            running_task: None,
            spinner_idx: 0,
            last_refresh: Instant::now(),
        }
    }

    fn refresh(&mut self) {
        self.metrics = get_metrics();
        self.state = get_control_state();
        self.last_refresh = Instant::now();
    }

    fn start_task(&mut self, kind: TaskKind) {
        if self.running_task.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let res = match kind {
                TaskKind::CheckingUpdates => check_bootc_updates(),
                TaskKind::RestartingKiosk => restart_kiosk(),
            };
            let _ = tx.send(res);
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
        if let Ok((ok, msg)) = task.rx.try_recv() {
            self.status_ok = ok;
            self.status_msg = msg;
            self.running_task = None;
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
                    self.pending_restart_prompt = true;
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
                    self.pending_restart_prompt = true;
                }
            }
            3 => self.start_task(TaskKind::RestartingKiosk),
            4 => self.start_task(TaskKind::CheckingUpdates),
            _ => {}
        }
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
        if app.running_task.is_none() && app.last_refresh.elapsed() >= Duration::from_secs(3) {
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

                if app.pending_restart_prompt {
                    match key.code {
                        KeyCode::Char('s' | 'S' | 'y' | 'Y') | KeyCode::Enter => {
                            app.pending_restart_prompt = false;
                            app.start_task(TaskKind::RestartingKiosk);
                        }
                        KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                            app.pending_restart_prompt = false;
                        }
                        _ => {}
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
                        if app.selected < 4 {
                            app.selected += 1;
                        }
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => app.activate_selected(),
                    KeyCode::Char('r' | 'R') => app.start_task(TaskKind::RestartingKiosk),
                    KeyCode::F(5) => {
                        app.refresh();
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
            Constraint::Length(5), // Capçalera i mètriques
            Constraint::Min(9),    // Llista d'opcions
            Constraint::Length(4), // Detall de l'opció seleccionada
            Constraint::Length(4), // Estat i dreceres
        ])
        .split(area);

    draw_header(f, chunks[0], app);
    draw_menu(f, chunks[1], app);
    draw_detail(f, chunks[2], app);
    draw_footer(f, chunks[3], app);

    if app.pending_restart_prompt {
        draw_restart_modal(f, area);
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

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(Line::from(vec![
            Span::styled(" TPV Ca l'Antònia · Centre de Control ", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
            badge,
            Span::raw(" "),
        ]));

    let para = Paragraph::new(vec![line1, Line::from(line2_spans)]).block(block);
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
            Span::raw(format!("{:<32}", "Reiniciar Quiosc (tpv-kiosk)")),
            restart_badge,
        ])),
        ListItem::new(Line::from(vec![
            Span::raw(format!("{:<32}", "Comprovar actualitzacions bootc")),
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
        3 => "Reinicia el servei tpv-kiosk.service per aplicar canvis de configuració o refrescar Chromium.".to_string(),
        _ => "Consulta al registre ghcr.io/crashbit666/fedora-iot-rpi4 si hi ha una nova versió disponible (no modifica el sistema).".to_string(),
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
            TaskKind::RestartingKiosk => format!(" {frame} Reiniciant tpv-kiosk.service... ({secs}s)"),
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
        Span::raw(" Reiniciar quiosc  "),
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

fn draw_restart_modal(f: &mut ratatui::Frame, area: Rect) {
    let w = area.width.min(58).max(36);
    let h = 6u16;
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
        .title(Span::styled(" Reiniciar quiosc? ", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)));

    let text = vec![
        Line::from("Cal reiniciar tpv-kiosk per aplicar aquest canvi."),
        Line::from(""),
        Line::from(vec![
            Span::styled("[S] Sí, reinicia ara", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
            Span::raw("    "),
            Span::styled("[N] Més tard", Style::default().fg(Color::Gray)),
        ]),
    ];

    let para = Paragraph::new(text).wrap(Wrap { trim: true }).block(block);
    f.render_widget(para, popup);
}
