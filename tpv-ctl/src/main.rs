mod actions;
mod state;
mod ui;

use serde::Serialize;
use std::env;
use std::os::unix::process::CommandExt;
use std::process::Command;

use crate::state::{get_control_state, get_metrics, gpu_label, ControlState, SystemMetrics};

#[derive(Serialize)]
struct JsonPayload {
    metrics: SystemMetrics,
    state: ControlState,
}

fn is_root() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(2))
                .map(|uid| uid == "0")
        })
        .unwrap_or(false)
}

fn main() {
    let args: Vec<String> = env::args().collect();

    if args.iter().any(|a| a == "--json") {
        let payload = JsonPayload {
            metrics: get_metrics(),
            state: get_control_state(),
        };
        println!("{}", serde_json::to_string_pretty(&payload).unwrap_or_default());
        return;
    }

    if args.iter().any(|a| a == "--status") {
        let m = get_metrics();
        let s = get_control_state();
        println!("Host: {} | RAM: {}/{} MiB", m.hostname, m.mem_used_mb, m.mem_total_mb);
        println!(
            "Chromium GPU  -> Config: {} | En directe: {}",
            gpu_label(&s.gpu_mode_cfg),
            gpu_label(&s.gpu_mode_live)
        );
        println!("CPU Governor  -> Config: {} | En directe: {}", s.governor_cfg, s.governor_live);
        println!(
            "Quiosc Nice   -> Config: {} | En directe: {}",
            s.nice_cfg,
            s.nice_live.map(|v| v.to_string()).unwrap_or_else(|| "aturat".to_string())
        );
        println!(
            "Serveis       -> Quiosc: {} | CUPS: {} ({}) | RDP: {}",
            if s.kiosk_active { "actiu" } else { "aturat" },
            if s.cups_active { "actiu" } else { "aturat" },
            s.printer_status,
            if s.rdp_listening { "actiu" } else { "inactiu" }
        );
        println!(
            "Sistema       -> NTP: {} | Tailscale: {} | Watchdog: {} | /var: {} | SSD: {} | Imatge: {}",
            if s.ntp_synced { "sincronitzat" } else { "sense hora" },
            s.tailscale_ip.as_deref().unwrap_or("desconnectat"),
            if s.watchdog_active { "actiu (14s)" } else { "inactiu" },
            m.disk_var,
            m.ssd_health,
            m.bootc_version
        );
        return;
    }

    if !is_root() {
        let err = Command::new("sudo")
            .arg("/usr/local/bin/tpv-ctl")
            .args(&args[1..])
            .exec();
        eprintln!("Error executant sudo: {err}");
        std::process::exit(1);
    }

    std::process::exit(ui::run_tui());
}
