use std::fs;
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::state::{CPUFREQ_SERVICE, KIOSK_ENV_PATH, KIOSK_NICE_DROPIN, RDP_PASS_FILE};

#[derive(Clone, Copy)]
pub enum LogFilter {
    Kiosk,
    Greenboot,
    Printer,
    Errors,
}

pub fn gpu_flags_for_mode(mode: &str) -> Option<&'static str> {
    match mode {
        "cpu" => Some("--disable-gpu"),
        "vulkan" => Some("--use-angle=vulkan --ignore-gpu-blocklist --enable-angle-features=exposeES32ForTesting"),
        "opengl" => Some("--ignore-gpu-blocklist"),
        _ => None,
    }
}

pub fn set_gpu_mode(mode: &str, env_path: &Path) -> (bool, String) {
    let Some(flags_val) = gpu_flags_for_mode(mode) else {
        return (false, format!("Mode gràfic invàlid: {mode}"));
    };

    let existing = fs::read_to_string(env_path).unwrap_or_default();
    let mut new_lines = Vec::new();
    let mut found = false;
    for line in existing.lines() {
        if line.trim_start().starts_with("KIOSK_CHROMIUM_FLAGS=") {
            new_lines.push(format!("KIOSK_CHROMIUM_FLAGS=\"{flags_val}\""));
            found = true;
        } else {
            new_lines.push(line.to_string());
        }
    }
    if !found {
        new_lines.push(format!("KIOSK_CHROMIUM_FLAGS=\"{flags_val}\""));
    }

    let mut out = new_lines.join("\n");
    out.push('\n');

    match fs::write(env_path, out) {
        Ok(_) => (
            true,
            format!("Mode gràfic configurat a '{mode}'. Prem [R] per reiniciar el quiosc."),
        ),
        Err(e) => (false, format!("Error escrivint {}: {e}", env_path.display())),
    }
}

pub fn set_gpu_mode_default(mode: &str) -> (bool, String) {
    set_gpu_mode(mode, Path::new(KIOSK_ENV_PATH))
}

pub fn set_cpu_governor(performance: bool) -> (bool, String) {
    let gov = if performance { "performance" } else { "schedutil" };
    let cpufreq_path = Path::new(CPUFREQ_SERVICE);

    if performance {
        if let Some(parent) = cpufreq_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let unit = "[Unit]\n\
Description=Fixa el governador de CPU a performance per al TPV\n\
After=multi-user.target\n\n\
[Service]\n\
Type=oneshot\n\
ExecStart=/usr/bin/bash -c 'for f in /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor; do [ -w \"$f\" ] && echo performance > \"$f\"; done || true'\n\n\
[Install]\n\
WantedBy=multi-user.target\n";
        if let Err(e) = fs::write(cpufreq_path, unit) {
            return (false, format!("Error creant tpv-cpufreq.service: {e}"));
        }
        let _ = Command::new("systemctl").arg("daemon-reload").output();
        let _ = Command::new("systemctl").args(["enable", "tpv-cpufreq.service"]).output();
    } else {
        let _ = Command::new("systemctl").args(["disable", "tpv-cpufreq.service"]).output();
        let _ = fs::remove_file(cpufreq_path);
        let _ = Command::new("systemctl").arg("daemon-reload").output();
    }

    let mut applied = 0usize;
    let mut has_cpufreq = false;
    if let Ok(entries) = fs::read_dir("/sys/devices/system/cpu") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("cpu") || !name[3..].chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let gov_file = entry.path().join("cpufreq/scaling_governor");
            if gov_file.exists() {
                has_cpufreq = true;
                if fs::write(&gov_file, format!("{gov}\n")).is_ok() {
                    applied += 1;
                }
            }
        }
    }

    if !has_cpufreq {
        return (
            true,
            format!("Persistència '{gov}' desada (cpufreq no disponible en VM)."),
        );
    }
    if applied == 0 {
        return (
            false,
            "No s'ha pogut escriure a scaling_governor (cal root).".to_string(),
        );
    }
    (true, format!("Governador aplicat a '{gov}' en {applied} nuclis."))
}

pub fn set_kiosk_nice(high_priority: bool, dropin: &Path) -> (bool, String) {
    let msg = if high_priority {
        if let Some(parent) = dropin.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                return (false, format!("Error creant directori drop-in: {e}"));
            }
        }
        if let Err(e) = fs::write(dropin, "[Service]\nNice=-5\n") {
            return (false, format!("Error escrivint nice.conf: {e}"));
        }
        "Prioritat alta (Nice=-5) configurada. Prem [R] per reiniciar el quiosc."
    } else {
        let _ = fs::remove_file(dropin);
        "Prioritat normal (Nice=0) configurada. Prem [R] per reiniciar el quiosc."
    };

    let _ = Command::new("systemctl").arg("daemon-reload").output();
    (true, msg.to_string())
}

pub fn set_kiosk_nice_default(high_priority: bool) -> (bool, String) {
    set_kiosk_nice(high_priority, Path::new(KIOSK_NICE_DROPIN))
}

pub fn restart_kiosk() -> (bool, String) {
    match Command::new("systemctl")
        .args(["restart", "tpv-kiosk.service"])
        .output()
    {
        Ok(res) if res.status.success() => (
            true,
            "Quiosc reiniciat. Verifica 'En directe' al cap de ~15s.".to_string(),
        ),
        Ok(res) => {
            let err = String::from_utf8_lossy(&res.stderr).trim().to_string();
            (false, format!("Error reiniciant el quiosc: {err}"))
        }
        Err(e) => (false, format!("Error executant systemctl: {e}")),
    }
}

pub fn toggle_kiosk(start: bool) -> (bool, String) {
    let action = if start { "start" } else { "stop" };
    match Command::new("systemctl")
        .args([action, "tpv-kiosk.service"])
        .output()
    {
        Ok(res) if res.status.success() => (
            true,
            if start {
                "Quiosc iniciat correctament.".to_string()
            } else {
                "Quiosc aturat.".to_string()
            },
        ),
        Ok(res) => (
            false,
            format!("Error: {}", String::from_utf8_lossy(&res.stderr).trim()),
        ),
        Err(e) => (false, format!("Error executant systemctl: {e}")),
    }
}

pub fn clear_chromium_cache() -> (bool, String) {
    let base = Path::new("/var/lib/tpv/.config/chromium/Default");
    let _ = fs::remove_dir_all(base.join("Cache"));
    let _ = fs::remove_dir_all(base.join("Code Cache"));
    let _ = fs::remove_dir_all(base.join("GPUCache"));
    let (ok, msg) = restart_kiosk();
    if ok {
        (true, "Memòria cau de Chromium netejada i quiosc reiniciat.".to_string())
    } else {
        (false, format!("Cau netejada, però error en reiniciar: {msg}"))
    }
}

pub fn print_test_ticket() -> (bool, String) {
    let Ok(mut child) = Command::new("lp")
        .args(["-d", "POS-80", "-t", "Prova TPV"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        return (false, "No s'ha pogut executar 'lp'.".to_string());
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = writeln!(stdin, "===============================");
        let _ = writeln!(stdin, "  TPV Ca l'Antonia - Prova");
        let _ = writeln!(stdin, "  Impressora POS-80 operativa");
        let _ = writeln!(stdin, "===============================");
    }
    match child.wait_with_output() {
        Ok(res) if res.status.success() => (
            true,
            "Tiquet de prova enviat a POS-80 (sense tocar Odoo).".to_string(),
        ),
        Ok(res) => (
            false,
            format!("Error imprimint: {}", String::from_utf8_lossy(&res.stderr).trim()),
        ),
        Err(e) => (false, format!("Error esperant 'lp': {e}")),
    }
}

pub fn cancel_print_jobs() -> (bool, String) {
    match Command::new("cancel").args(["-a", "POS-80"]).output() {
        Ok(res) if res.status.success() => (true, "Cua de POS-80 buidada.".to_string()),
        Ok(res) => (
            false,
            format!("Error netejant cua: {}", String::from_utf8_lossy(&res.stderr).trim()),
        ),
        Err(e) => (false, format!("Error executant cancel: {e}")),
    }
}

pub fn toggle_printer_queue(enable: bool) -> (bool, String) {
    let cmd = if enable { "cupsenable" } else { "cupsdisable" };
    match Command::new(cmd).arg("POS-80").output() {
        Ok(res) if res.status.success() => (
            true,
            if enable {
                "Cua POS-80 represa.".to_string()
            } else {
                "Cua POS-80 pausada.".to_string()
            },
        ),
        Ok(res) => (
            false,
            format!("Error ({cmd}): {}", String::from_utf8_lossy(&res.stderr).trim()),
        ),
        Err(e) => (false, format!("Error executant {cmd}: {e}")),
    }
}

pub fn reconfigure_printer() -> (bool, String) {
    match Command::new("systemctl")
        .args(["restart", "tpv-printer-setup.service"])
        .output()
    {
        Ok(res) if res.status.success() => (
            true,
            "Configuració de la impressora POS-80 actualitzada.".to_string(),
        ),
        Ok(res) => {
            let err = String::from_utf8_lossy(&res.stderr).trim().to_string();
            (false, format!("Error reconfigurant impressora: {err}"))
        }
        Err(e) => (false, format!("Error executant systemctl: {e}")),
    }
}

pub fn restart_cups() -> (bool, String) {
    match Command::new("systemctl").args(["restart", "cups.service"]).output() {
        Ok(res) if res.status.success() => (true, "Servei CUPS reiniciat.".to_string()),
        Ok(res) => (
            false,
            format!("Error reiniciant CUPS: {}", String::from_utf8_lossy(&res.stderr).trim()),
        ),
        Err(e) => (false, format!("Error executant systemctl: {e}")),
    }
}

fn tcp_probe(host_port: &str) -> String {
    let start = Instant::now();
    let Ok(mut addrs) = host_port.to_socket_addrs() else {
        return "Error DNS".to_string();
    };
    let Some(addr) = addrs.next() else {
        return "Sense IP".to_string();
    };
    match TcpStream::connect_timeout(&addr, Duration::from_secs(3)) {
        Ok(_) => format!("OK ({} ms)", start.elapsed().as_millis()),
        Err(e) => format!("Error ({e})"),
    }
}

pub fn test_network_connectivity() -> (bool, String) {
    let odoo = tcp_probe("erp.calantonia.cat:443");
    let inv = tcp_probe("inventari.tailecf82c.ts.net:443");
    let ok = odoo.starts_with("OK");
    (ok, format!("Odoo: {odoo} | Inventari: {inv}"))
}

pub fn force_ntp_sync() -> (bool, String) {
    match Command::new("chronyc").arg("makestep").output() {
        Ok(res) if res.status.success() => (true, "Hora sincronitzada amb chronyc makestep.".to_string()),
        Ok(res) => (
            false,
            format!("Error chronyc: {}", String::from_utf8_lossy(&res.stderr).trim()),
        ),
        Err(e) => (false, format!("No s'ha pogut executar chronyc: {e}")),
    }
}

pub fn read_rdp_password() -> Result<String, String> {
    fs::read_to_string(RDP_PASS_FILE)
        .map(|s| s.trim().to_string())
        .map_err(|e| format!("No s'ha pogut llegir {RDP_PASS_FILE}: {e}"))
}

pub fn regenerate_rdp_password() -> (bool, String) {
    let out = Command::new("openssl").args(["rand", "-base64", "12"]).output();
    let Ok(res) = out else {
        return (false, "No s'ha pogut executar openssl.".to_string());
    };
    if !res.status.success() {
        return (false, "Error generant contrasenya amb openssl.".to_string());
    }
    let pass = String::from_utf8_lossy(&res.stdout).trim().to_string();
    if let Some(parent) = Path::new(RDP_PASS_FILE).parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Err(e) = fs::write(RDP_PASS_FILE, format!("{pass}\n")) {
        return (false, format!("Error desant contrasenya: {e}"));
    }
    (
        true,
        format!("Nova contrasenya RDP: {pass} (reinicia el quiosc [R] per aplicar-la)."),
    )
}

pub fn fetch_tailscale_status() -> Vec<String> {
    match Command::new("tailscale").arg("status").output() {
        Ok(res) => {
            let mut txt = String::from_utf8_lossy(&res.stdout).into_owned();
            if !res.stderr.is_empty() {
                txt.push_str(&String::from_utf8_lossy(&res.stderr));
            }
            let lines: Vec<String> = txt.lines().map(|l| l.to_string()).collect();
            if lines.is_empty() {
                vec!["(Sense sortida de tailscale status)".to_string()]
            } else {
                lines
            }
        }
        Err(e) => vec![format!("Error executant tailscale status: {e}")],
    }
}

pub fn check_bootc_updates() -> (bool, bool, String) {
    match Command::new("bootc").args(["upgrade", "--check"]).output() {
        Ok(res) => {
            let mut combined = String::from_utf8_lossy(&res.stdout).into_owned();
            if !res.stderr.is_empty() {
                if !combined.is_empty() {
                    combined.push('\n');
                }
                combined.push_str(&String::from_utf8_lossy(&res.stderr));
            }
            let summary = combined
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("Sense resposta de bootc")
                .trim()
                .to_string();
            let has_update = res.status.success() && !combined.contains("No changes in:");
            (res.status.success(), has_update, summary)
        }
        Err(e) => (false, false, format!("No s'ha pogut executar bootc: {e}")),
    }
}

pub fn apply_bootc_upgrade() -> (bool, String) {
    match Command::new("bootc").args(["upgrade", "--apply"]).output() {
        Ok(res) if res.status.success() => (
            true,
            "Actualització aplicada; la Pi es reiniciarà tot seguit.".to_string(),
        ),
        Ok(res) => {
            let err = String::from_utf8_lossy(&res.stderr).trim().to_string();
            (false, format!("Error actualitzant amb bootc: {err}"))
        }
        Err(e) => (false, format!("No s'ha pogut executar bootc: {e}")),
    }
}

pub fn rollback_bootc() -> (bool, String) {
    match Command::new("bootc").args(["rollback", "--apply"]).output() {
        Ok(res) if res.status.success() => (
            true,
            "Rollback aplicat; la Pi es reiniciarà amb la versió anterior.".to_string(),
        ),
        Ok(res) => {
            let err = String::from_utf8_lossy(&res.stderr).trim().to_string();
            (false, format!("Error fent rollback: {err}"))
        }
        Err(e) => (false, format!("No s'ha pogut executar bootc: {e}")),
    }
}

pub fn fetch_logs_by_filter(filter: LogFilter) -> Vec<String> {
    let args: Vec<&str> = match filter {
        LogFilter::Kiosk => vec!["-u", "tpv-kiosk.service", "-n", "40", "--no-pager", "--output=short"],
        LogFilter::Greenboot => vec!["-u", "greenboot-healthcheck.service", "-n", "40", "--no-pager", "--output=short"],
        LogFilter::Printer => vec!["-u", "cups.service", "-u", "tpv-printer-setup.service", "-n", "40", "--no-pager", "--output=short"],
        LogFilter::Errors => vec!["-p", "err", "-b", "-n", "40", "--no-pager", "--output=short"],
    };
    match Command::new("journalctl").args(&args).output() {
        Ok(res) if res.status.success() => {
            let text = String::from_utf8_lossy(&res.stdout);
            let lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
            if lines.is_empty() {
                vec!["(Cap registre trobat)".to_string()]
            } else {
                lines
            }
        }
        Ok(res) => vec![format!(
            "Error llegint logs: {}",
            String::from_utf8_lossy(&res.stderr).trim()
        )],
        Err(e) => vec![format!("No s'ha pogut executar journalctl: {e}")],
    }
}

pub fn system_power(reboot: bool) -> (bool, String) {
    let arg = if reboot { "reboot" } else { "poweroff" };
    match Command::new("systemctl").arg(arg).output() {
        Ok(res) if res.status.success() => (
            true,
            if reboot {
                "Reiniciant la Raspberry Pi...".to_string()
            } else {
                "Apagant la Raspberry Pi...".to_string()
            },
        ),
        Ok(res) => (
            false,
            format!("Error ({arg}): {}", String::from_utf8_lossy(&res.stderr).trim()),
        ),
        Err(e) => (false, format!("Error executant systemctl: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{get_configured_nice, get_env_value, read_kiosk_env};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("tpv-ctl-test-{name}-{nanos}"))
    }

    #[test]
    fn test_read_and_set_gpu_mode() {
        let env = temp_path("kiosk.env");
        fs::write(&env, "KIOSK_LANG=ca\nKIOSK_CHROMIUM_FLAGS=\"--disable-gpu\"\n").unwrap();

        let (ok, _) = set_gpu_mode("vulkan", &env);
        assert!(ok);
        let parsed = read_kiosk_env(&env);
        assert_eq!(get_env_value(&parsed, "KIOSK_LANG").as_deref(), Some("ca"));
        assert!(get_env_value(&parsed, "KIOSK_CHROMIUM_FLAGS")
            .unwrap()
            .contains("exposeES32ForTesting"));

        let _ = fs::remove_file(&env);
    }

    #[test]
    fn test_set_and_read_kiosk_nice() {
        let dropin = temp_path("nice.conf");
        let (ok1, _) = set_kiosk_nice(true, &dropin);
        assert!(ok1);
        assert_eq!(get_configured_nice(&dropin), -5);

        let (ok2, _) = set_kiosk_nice(false, &dropin);
        assert!(ok2);
        assert_eq!(get_configured_nice(&dropin), 0);
    }
}
