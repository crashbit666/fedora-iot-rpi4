use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const KIOSK_ENV_PATH: &str = "/etc/kiosk.env";
pub const KIOSK_NICE_DROPIN: &str = "/etc/systemd/system/tpv-kiosk.service.d/nice.conf";
pub const CPUFREQ_SERVICE: &str = "/etc/systemd/system/tpv-cpufreq.service";

#[derive(Debug, Clone, Serialize)]
pub struct SystemMetrics {
    pub hostname: String,
    pub mem_used_mb: u64,
    pub mem_total_mb: u64,
    pub cpu_temp_c: Option<f64>,
    pub cpu_freq_mhz: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ControlState {
    pub gpu_mode_cfg: String,
    pub gpu_mode_live: String,
    pub governor_cfg: String,
    pub governor_live: String,
    pub nice_cfg: i32,
    pub nice_live: Option<i32>,
    pub kiosk_active: bool,
    pub cups_active: bool,
    pub printer_status: String,
    pub rdp_listening: bool,
}

fn run_cmd(prog: &str, args: &[&str]) -> (i32, String) {
    match Command::new(prog).args(args).output() {
        Ok(out) => {
            let code = out.status.code().unwrap_or(1);
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            if !out.stderr.is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&String::from_utf8_lossy(&out.stderr));
            }
            (code, text.trim().to_string())
        }
        Err(_) => (1, String::new()),
    }
}

pub fn read_kiosk_env(path: &Path) -> Vec<(String, String)> {
    let mut env = Vec::new();
    let Ok(content) = fs::read_to_string(path) else {
        return env;
    };
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
            env.push((k.trim().to_string(), val));
        }
    }
    env
}

pub fn get_env_value(env: &[(String, String)], key: &str) -> Option<String> {
    env.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

pub fn classify_chromium_flags(flags: &str) -> String {
    if flags.contains("--disable-gpu") {
        "cpu".to_string()
    } else if flags.contains("--use-angle=vulkan") || flags.contains("Vulkan") {
        "vulkan".to_string()
    } else {
        "opengl".to_string()
    }
}

pub fn gpu_label(mode: &str) -> &'static str {
    match mode {
        "cpu" => "CPU (--disable-gpu)",
        "vulkan" => "Vulkan (Experimental)",
        "opengl" => "OpenGL / ANGLE (GPU)",
        "stopped" => "Aturat",
        _ => "Desconegut",
    }
}

pub fn get_live_chromium_cmdline() -> Option<String> {
    let entries = fs::read_dir("/proc").ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let cmdline_path = entry.path().join("cmdline");
        if let Ok(bytes) = fs::read(cmdline_path) {
            if bytes.is_empty() {
                continue;
            }
            let text = bytes
                .split(|&b| b == 0)
                .map(|s| String::from_utf8_lossy(s))
                .collect::<Vec<_>>()
                .join(" ");
            if text.contains("chromium-browser") && !text.contains("--type=") {
                return Some(text);
            }
        }
    }
    None
}

pub fn get_live_governor() -> String {
    let Ok(entries) = fs::read_dir("/sys/devices/system/cpu") else {
        return "unsupported".to_string();
    };
    let mut vals = std::collections::BTreeSet::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("cpu") || !name[3..].chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let gov_path = entry.path().join("cpufreq/scaling_governor");
        if let Ok(val) = fs::read_to_string(gov_path) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                vals.insert(trimmed.to_string());
            }
        }
    }
    if vals.is_empty() {
        "unsupported".to_string()
    } else {
        vals.into_iter().collect::<Vec<_>>().join(", ")
    }
}

pub fn get_configured_nice(path: &Path) -> i32 {
    let Ok(content) = fs::read_to_string(path) else {
        return 0;
    };
    for line in content.lines() {
        let s = line.trim();
        if let Some(rest) = s.strip_prefix("Nice=") {
            if let Ok(v) = rest.trim().parse::<i32>() {
                return v;
            }
        }
    }
    0
}

pub fn get_live_kiosk_nice() -> Option<i32> {
    let (rc, out) = run_cmd("systemctl", &["show", "-p", "MainPID", "--value", "tpv-kiosk.service"]);
    let pid: u32 = out.trim().parse().ok()?;
    if rc != 0 || pid == 0 {
        return None;
    }
    let (rc2, nice_out) = run_cmd("ps", &["-o", "ni=", "-p", &pid.to_string()]);
    if rc2 != 0 {
        return None;
    }
    nice_out.trim().parse::<i32>().ok()
}

pub fn get_metrics() -> SystemMetrics {
    let hostname = fs::read_to_string("/etc/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "localhost".to_string());

    let mut mem_total = 0u64;
    let mut mem_avail = 0u64;
    if let Ok(meminfo) = fs::read_to_string("/proc/meminfo") {
        for line in meminfo.lines() {
            if line.starts_with("MemTotal:") {
                if let Some(kb) = line.split_whitespace().nth(1).and_then(|s| s.parse::<u64>().ok()) {
                    mem_total = kb / 1024;
                }
            } else if line.starts_with("MemAvailable:") {
                if let Some(kb) = line.split_whitespace().nth(1).and_then(|s| s.parse::<u64>().ok()) {
                    mem_avail = kb / 1024;
                }
            }
        }
    }

    let cpu_temp_c = fs::read_to_string("/sys/class/thermal/thermal_zone0/temp")
        .ok()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .map(|v| v / 1000.0);

    let cpu_freq_mhz = fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|v| v / 1000);

    SystemMetrics {
        hostname,
        mem_used_mb: mem_total.saturating_sub(mem_avail),
        mem_total_mb: mem_total,
        cpu_temp_c,
        cpu_freq_mhz,
    }
}

pub fn get_control_state() -> ControlState {
    let env = read_kiosk_env(Path::new(KIOSK_ENV_PATH));
    let flags = get_env_value(&env, "KIOSK_CHROMIUM_FLAGS").unwrap_or_else(|| "--disable-gpu".to_string());
    let gpu_mode_cfg = classify_chromium_flags(&flags);

    let gpu_mode_live = match get_live_chromium_cmdline() {
        Some(cmd) => classify_chromium_flags(&cmd),
        None => "stopped".to_string(),
    };

    let governor_cfg = if PathBuf::from(CPUFREQ_SERVICE).exists() {
        "performance".to_string()
    } else {
        "default".to_string()
    };
    let governor_live = get_live_governor();

    let nice_cfg = get_configured_nice(Path::new(KIOSK_NICE_DROPIN));
    let nice_live = get_live_kiosk_nice();

    let (rc_kiosk, _) = run_cmd("systemctl", &["is-active", "--quiet", "tpv-kiosk.service"]);
    let (rc_cups, _) = run_cmd("systemctl", &["is-active", "--quiet", "cups.service"]);

    let (rc_p, out_p) = run_cmd("lpstat", &["-d", "-p", "POS-80"]);
    let printer_status = if rc_p == 0 && !out_p.is_empty() {
        if out_p.contains("idle") || out_p.contains("repòs") || out_p.contains("enabled") {
            "Activa (POS-80)".to_string()
        } else {
            out_p.lines().next().unwrap_or("Desconeguda").chars().take(36).collect()
        }
    } else {
        "Sense cua POS-80".to_string()
    };

    let (rc_ss, out_ss) = run_cmd("ss", &["-tln"]);
    let rdp_listening = rc_ss == 0 && out_ss.contains(":3389 ");

    ControlState {
        gpu_mode_cfg,
        gpu_mode_live,
        governor_cfg,
        governor_live,
        nice_cfg,
        nice_live,
        kiosk_active: rc_kiosk == 0,
        cups_active: rc_cups == 0,
        printer_status,
        rdp_listening,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_classify_chromium_flags() {
        assert_eq!(classify_chromium_flags("--disable-gpu"), "cpu");
        assert_eq!(classify_chromium_flags("--use-angle=vulkan --enable-features=Vulkan"), "vulkan");
        assert_eq!(classify_chromium_flags("--ignore-gpu-blocklist"), "opengl");
    }
}
