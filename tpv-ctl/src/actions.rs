use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::state::{
    check_odoo_https, get_control_state, get_metrics, get_tpv_uid, get_user_nice_dropin_path,
    run_cmd, CHROMIUM_PROFILE_DEFAULT, CPUFREQ_SERVICE, KIOSK_ENV_PATH, RDP_PASS_FILE,
};

#[derive(Clone, Copy)]
pub enum LogFilter {
    Kiosk,
    Greenboot,
    Printer,
    Errors,
    Actions,
}

fn audit_log(msg: &str) {
    let _ = Command::new("logger").args(["-t", "tpv-ctl", msg]).output();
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
        Ok(_) => {
            audit_log(&format!("Mode gràfic Chromium canviat a '{mode}'"));
            (
                true,
                format!("Mode gràfic configurat a '{mode}'. Prem [R] per reiniciar el quiosc."),
            )
        }
        Err(e) => {
            audit_log(&format!("Error canviant mode gràfic a '{mode}': {e}"));
            (false, format!("Error escrivint {}: {e}", env_path.display()))
        }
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
            if let Err(e) = fs::create_dir_all(parent) {
                return (false, format!("Error creant directori systemd: {e}"));
            }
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

    audit_log(&format!("Governador CPU configurat a '{gov}' ({applied} nuclis)"));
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
        "Prioritat alta (Nice=-5) configurada per a user@tpv. S'aplicarà en reiniciar la Pi."
    } else {
        if dropin.exists() {
            if let Err(e) = fs::remove_file(dropin) {
                return (false, format!("Error eliminant nice.conf: {e}"));
            }
        }
        "Prioritat normal (Nice=0) configurada per a user@tpv. S'aplicarà en reiniciar la Pi."
    };

    let _ = Command::new("systemctl").arg("daemon-reload").output();
    audit_log(&format!("Prioritat Chromium (user@tpv) configurada a Nice={}", if high_priority { -5 } else { 0 }));
    (true, msg.to_string())
}

pub fn set_kiosk_nice_default(high_priority: bool) -> (bool, String) {
    set_kiosk_nice(high_priority, &get_user_nice_dropin_path())
}

pub fn apply_recommended_defaults() -> (bool, String) {
    let (ok_gpu, msg_gpu) = set_gpu_mode_default("cpu");
    if !ok_gpu {
        return (false, msg_gpu);
    }
    let (ok_gov, msg_gov) = set_cpu_governor(false);
    if !ok_gov {
        return (false, msg_gov);
    }
    let (ok_nice, msg_nice) = set_kiosk_nice_default(false);
    if !ok_nice {
        return (false, msg_nice);
    }
    let _ = Command::new("cupsenable").arg("POS-80").output();
    let uid = get_tpv_uid();
    let _ = Command::new("systemctl")
        .args(["restart", &format!("user@{uid}.service"), "tpv-kiosk.service"])
        .output();
    audit_log("Aplicats tots els valors recomanats (--disable-gpu, schedutil, Nice=0, POS-80 activa)");
    (
        true,
        "Valors recomanats aplicats (--disable-gpu, schedutil, Nice=0, POS-80 activa).".to_string(),
    )
}

pub fn restart_kiosk() -> (bool, String) {
    match Command::new("systemctl")
        .args(["restart", "tpv-kiosk.service"])
        .output()
    {
        Ok(res) if res.status.success() => {
            audit_log("Quiosc reiniciat (tpv-kiosk.service)");
            (
                true,
                "Quiosc reiniciat. Verifica 'En directe' al cap de ~15s.".to_string(),
            )
        }
        Ok(res) => {
            let err = String::from_utf8_lossy(&res.stderr).trim().to_string();
            audit_log(&format!("Error reiniciant quiosc: {err}"));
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
        Ok(res) if res.status.success() => {
            audit_log(&format!("tpv-kiosk.service {action}"));
            (
                true,
                if start {
                    "Quiosc iniciat correctament.".to_string()
                } else {
                    "Quiosc aturat.".to_string()
                },
            )
        }
        Ok(res) => (
            false,
            format!("Error ({action}): {}", String::from_utf8_lossy(&res.stderr).trim()),
        ),
        Err(e) => (false, format!("Error executant systemctl: {e}")),
    }
}

pub fn clear_chromium_cache() -> (bool, String) {
    let stop = Command::new("systemctl")
        .args(["stop", "tpv-kiosk.service"])
        .output();
    match stop {
        Ok(r) if !r.status.success() => {
            let err = String::from_utf8_lossy(&r.stderr).trim().to_string();
            return (false, format!("No s'ha pogut aturar tpv-kiosk: {err}"));
        }
        Err(e) => return (false, format!("Error executant systemctl stop: {e}")),
        _ => {}
    }

    let base = Path::new(CHROMIUM_PROFILE_DEFAULT);
    let mut errors = Vec::new();
    for dir_name in ["Cache", "Code Cache", "GPUCache"] {
        let p = base.join(dir_name);
        if p.exists() {
            if let Err(e) = fs::remove_dir_all(&p) {
                errors.push(format!("{dir_name}: {e}"));
            }
        }
    }

    let start = Command::new("systemctl")
        .args(["start", "tpv-kiosk.service"])
        .output();
    let start_err = match start {
        Ok(r) if !r.status.success() => Some(String::from_utf8_lossy(&r.stderr).trim().to_string()),
        Err(e) => Some(e.to_string()),
        _ => None,
    };

    if !errors.is_empty() || start_err.is_some() {
        let mut msg = String::new();
        if !errors.is_empty() {
            msg.push_str(&format!("Errors esborrant cau: {}. ", errors.join(", ")));
        }
        if let Some(se) = start_err {
            msg.push_str(&format!("Error iniciant quiosc: {se}"));
        }
        audit_log(&msg);
        return (false, msg);
    }

    audit_log("Memòria cau de Chromium netejada (Cache, Code Cache, GPUCache) i quiosc reiniciat");
    (
        true,
        "Cau de Chromium netejada (IndexedDB/vendes intactes) i quiosc reiniciat.".to_string(),
    )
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
        Ok(res) if res.status.success() => {
            audit_log("Tiquet de prova CUPS enviat a POS-80");
            (true, "Tiquet de prova enviat a POS-80 (sense tocar Odoo).".to_string())
        }
        Ok(res) => (
            false,
            format!("Error imprimint: {}", String::from_utf8_lossy(&res.stderr).trim()),
        ),
        Err(e) => (false, format!("Error esperant 'lp': {e}")),
    }
}

pub fn cancel_print_jobs() -> (bool, String) {
    match Command::new("cancel").args(["-a", "POS-80"]).output() {
        Ok(res) if res.status.success() => {
            audit_log("Cua de POS-80 buidada (cancel -a POS-80)");
            (true, "Cua de POS-80 buidada.".to_string())
        }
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
        Ok(res) if res.status.success() => {
            audit_log(&format!("Cua POS-80: {cmd}"));
            (
                true,
                if enable {
                    "Cua POS-80 represa.".to_string()
                } else {
                    "Cua POS-80 pausada.".to_string()
                },
            )
        }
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
        Ok(res) if res.status.success() => {
            audit_log("Impressora POS-80 reconfigurada (tpv-printer-setup.service)");
            (true, "Configuració de la impressora POS-80 actualitzada.".to_string())
        }
        Ok(res) => (
            false,
            format!("Error reconfigurant impressora: {}", String::from_utf8_lossy(&res.stderr).trim()),
        ),
        Err(e) => (false, format!("Error executant systemctl: {e}")),
    }
}

pub fn restart_cups() -> (bool, String) {
    match Command::new("systemctl").args(["restart", "cups.service"]).output() {
        Ok(res) if res.status.success() => {
            audit_log("Servei CUPS reiniciat");
            (true, "Servei CUPS reiniciat.".to_string())
        }
        Ok(res) => (
            false,
            format!("Error reiniciant CUPS: {}", String::from_utf8_lossy(&res.stderr).trim()),
        ),
        Err(e) => (false, format!("Error executant systemctl: {e}")),
    }
}

pub fn test_network_connectivity() -> (bool, String) {
    let (ok_odoo, st_odoo) = check_odoo_https("https://erp.calantonia.cat/web/health");
    let (ok_inv, st_inv) = check_odoo_https("https://inventari.tailecf82c.ts.net");
    let msg = format!("Odoo: {st_odoo} | Inventari: {st_inv} (ok={ok_inv})");
    audit_log(&format!("Prova xarxa HTTPS: {msg}"));
    (ok_odoo, msg)
}

pub fn force_ntp_sync() -> (bool, String) {
    match Command::new("chronyc").arg("makestep").output() {
        Ok(res) if res.status.success() => {
            audit_log("Hora sincronitzada manualment amb chronyc makestep");
            (true, "Hora sincronitzada amb chronyc makestep.".to_string())
        }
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
    let _ = fs::set_permissions(RDP_PASS_FILE, fs::Permissions::from_mode(0o600));
    audit_log("Contrasenya RDP regenerada");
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
            audit_log(&format!("Comprovació bootc: {summary}"));
            (res.status.success(), has_update, summary)
        }
        Err(e) => (false, false, format!("No s'ha pogut executar bootc: {e}")),
    }
}

pub fn apply_bootc_upgrade() -> (bool, String) {
    audit_log("Executant bootc upgrade (sense --apply)");
    match Command::new("bootc").arg("upgrade").output() {
        Ok(res) if res.status.success() => (
            true,
            "Actualització preparada! Cal reiniciar (o apagar i engegar) la Pi manualment per aplicar-la.".to_string(),
        ),
        Ok(res) => (
            false,
            format!("Error actualitzant amb bootc: {}", String::from_utf8_lossy(&res.stderr).trim()),
        ),
        Err(e) => (false, format!("No s'ha pogut executar bootc: {e}")),
    }
}

pub fn rollback_bootc() -> (bool, String) {
    audit_log("Executant bootc rollback --apply");
    match Command::new("bootc").args(["rollback", "--apply"]).output() {
        Ok(res) if res.status.success() => (
            true,
            "Rollback aplicat; la Pi es reiniciarà amb la versió anterior.".to_string(),
        ),
        Ok(res) => (
            false,
            format!("Error fent rollback: {}", String::from_utf8_lossy(&res.stderr).trim()),
        ),
        Err(e) => (false, format!("No s'ha pogut executar bootc: {e}")),
    }
}

pub fn generate_support_report() -> (bool, String) {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = format!("/var/tmp/tpv-suport-{ts}.txt");
    let m = get_metrics();
    let s = get_control_state();

    let (_, bootc_st) = run_cmd("bootc", &["status", "--format=humanreadable"]);
    let (_, fw_pub) = run_cmd("firewall-cmd", &["--zone=public", "--list-all"]);
    let (_, fw_ts) = run_cmd("firewall-cmd", &["--zone=tpv-tailscale", "--list-all"]);
    let (_, lp_t) = run_cmd("lpstat", &["-t"]);
    let (_, j_err) = run_cmd("journalctl", &["-b", "-p", "err", "-n", "40", "--no-pager"]);

    let report = format!(
        "=== INFORME DE SUPORT TPV CA L'ANTÒNIA ===\n\
         Timestamp: {ts}\n\
         Host: {} | Uptime: {} | Load: {}\n\
         RAM: {}/{} MiB | CPU: {:?} MHz | Temp: {:?} C\n\
         Disc /var: {} | /boot: {}\n\
         Imatge: {} (edat dies: {:?}, rollback: {})\n\
         SSD SMART: {} ({})\n\
         Comptadors nucli (aquesta arrencada): I/O={}, undervolt={}, v3d_reset={}, OOM={}\n\
         Comptadors nucli (7 dies): I/O={}, undervolt={}, v3d_reset={}, OOM={}, arrencades no netes={}\n\
         GPU cfg={} | live={} | Nice cfg={} | live={:?} | Gov cfg={} | live={}\n\
         Odoo HTTPS: {} | NTP: {} | Tailscale: {:?} | Ethernet: {}\n\n\
         --- bootc status ---\n{bootc_st}\n\n\
         --- firewalld public ---\n{fw_pub}\n\n\
         --- firewalld tpv-tailscale ---\n{fw_ts}\n\n\
         --- lpstat -t ---\n{lp_t}\n\n\
         --- journalctl -b -p err ---\n{j_err}\n",
        m.hostname,
        m.uptime_str,
        m.load_avg,
        m.mem_used_mb,
        m.mem_total_mb,
        m.cpu_freq_mhz,
        m.cpu_temp_c,
        m.disk_var,
        m.disk_boot,
        m.bootc_version,
        m.bootc_age_days,
        m.bootc_rollback,
        m.ssd_health,
        m.ssd_detail,
        m.kernel_counters.boot.io_errors,
        m.kernel_counters.boot.under_voltage,
        m.kernel_counters.boot.v3d_resets,
        m.kernel_counters.boot.oom_kills,
        m.kernel_counters.week.io_errors,
        m.kernel_counters.week.under_voltage,
        m.kernel_counters.week.v3d_resets,
        m.kernel_counters.week.oom_kills,
        m.kernel_counters.unclean_boots,
        s.gpu_mode_cfg,
        s.gpu_mode_live,
        s.nice_cfg,
        s.nice_live,
        s.governor_cfg,
        s.governor_live,
        s.odoo_https_status,
        s.ntp_synced,
        s.tailscale_ip,
        s.eth_info,
    );

    if let Err(e) = fs::write(&path, report) {
        return (false, format!("Error escrivint informe a {path}: {e}"));
    }
    if let Err(e) = fs::set_permissions(&path, fs::Permissions::from_mode(0o600)) {
        return (false, format!("Informe creat a {path}, però error chmod 0600: {e}"));
    }
    audit_log(&format!("Informe de suport generat a {path} (0600)"));
    (true, format!("Informe desat a {path} (permisos 0600, sense secrets)."))
}

pub fn fetch_logs_by_filter(filter: LogFilter) -> Vec<String> {
    let uid_arg = format!("_UID={}", get_tpv_uid());
    let args: Vec<&str> = match filter {
        LogFilter::Kiosk => vec!["-b", &uid_arg, "-n", "45", "--no-pager", "--output=short"],
        LogFilter::Greenboot => vec!["-u", "greenboot-healthcheck.service", "-n", "40", "--no-pager", "--output=short"],
        LogFilter::Printer => vec!["-u", "cups.service", "-u", "tpv-printer-setup.service", "-n", "40", "--no-pager", "--output=short"],
        LogFilter::Errors => vec!["-p", "err", "-b", "-n", "45", "--no-pager", "--output=short"],
        LogFilter::Actions => vec!["-t", "tpv-ctl", "-n", "50", "--no-pager", "--output=short"],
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
    audit_log(&format!("Executant systemctl {arg}"));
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
