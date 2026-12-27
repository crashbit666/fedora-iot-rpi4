use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

pub const KIOSK_ENV_PATH: &str = "/etc/kiosk.env";
pub const CPUFREQ_SERVICE: &str = "/etc/systemd/system/tpv-cpufreq.service";
pub const WATCHDOG_CONF: &str = "/etc/systemd/system.conf.d/10-watchdog.conf";
pub const RDP_PASS_FILE: &str = "/var/lib/tpv/.local/share/gnome-remote-desktop/rdp-pass.txt";
pub const CHROMIUM_PROFILE_DEFAULT: &str = "/var/lib/tpv/chromium-profile/Default";

#[derive(Debug, Clone, Default, Serialize)]
pub struct SingleCounters {
    pub io_errors: u32,
    pub under_voltage: u32,
    pub v3d_resets: u32,
    pub oom_kills: u32,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct KernelCounters {
    pub boot: SingleCounters,
    pub week: SingleCounters,
    pub unclean_boots: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemMetrics {
    pub hostname: String,
    pub mem_used_mb: u64,
    pub mem_total_mb: u64,
    pub cpu_temp_c: Option<f64>,
    pub cpu_freq_mhz: Option<u64>,
    pub uptime_str: String,
    pub load_avg: String,
    pub disk_var: String,
    pub disk_var_pct: u8,
    pub disk_boot: String,
    pub bootc_version: String,
    pub bootc_age_days: Option<i64>,
    pub bootc_rollback: String,
    pub ssd_health: String,
    pub ssd_detail: String,
    pub kernel_counters: KernelCounters,
}

#[derive(Debug, Clone, Serialize)]
pub struct ControlState {
    pub gpu_mode_cfg: String,
    pub gpu_mode_live: String,
    pub governor_cfg: String,
    pub governor_live: String,
    pub nice_cfg: i32,
    pub nice_live: Option<i32>,
    pub kiosk_url: String,
    pub kiosk_extra_urls: String,
    pub kiosk_active: bool,
    pub kiosk_restarts: String,
    pub kiosk_pid: Option<u32>,
    pub chromium_alive: bool,
    pub odoo_https_ok: bool,
    pub odoo_https_status: String,
    pub cups_active: bool,
    pub printer_usb_connected: bool,
    pub printer_usb_name: String,
    pub printer_status: String,
    pub printer_enabled: bool,
    pub printer_jobs: Vec<String>,
    pub rdp_listening: bool,
    pub ssh_listening: bool,
    pub ntp_synced: bool,
    pub tailscale_ip: Option<String>,
    pub eth_info: String,
    pub fw_public: String,
    pub fw_tailscale: String,
    pub watchdog_active: bool,
}

pub fn run_cmd(prog: &str, args: &[&str]) -> (i32, String) {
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

pub fn get_tpv_uid() -> u32 {
    if let Ok(passwd) = fs::read_to_string("/etc/passwd") {
        for line in passwd.lines() {
            let mut parts = line.split(':');
            if parts.next() == Some("tpv") {
                if let Some(uid_str) = parts.nth(1) {
                    if let Ok(uid) = uid_str.parse::<u32>() {
                        return uid;
                    }
                }
            }
        }
    }
    973
}

pub fn get_user_nice_dropin_path() -> PathBuf {
    let uid = get_tpv_uid();
    PathBuf::from(format!("/etc/systemd/system/user@{uid}.service.d/nice.conf"))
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
    } else if flags.contains("--use-angle=vulkan") || flags.contains("exposeES32ForTesting") {
        "vulkan".to_string()
    } else {
        "opengl".to_string()
    }
}

pub fn classify_gpu_process_cmdline(
    cfg_mode: &str,
    gpu_cmdline: Option<&str>,
    main_running: bool,
) -> String {
    if !main_running {
        return "stopped".to_string();
    }
    match gpu_cmdline {
        None => {
            if cfg_mode == "cpu" {
                "cpu".to_string()
            } else {
                "fallback_cpu".to_string()
            }
        }
        Some(cmd) if cmd.contains("--use-gl=disabled") => {
            if cfg_mode == "cpu" {
                "cpu".to_string()
            } else {
                "fallback_cpu".to_string()
            }
        }
        Some(cmd) => {
            if cmd.contains("--use-angle=vulkan") {
                "vulkan".to_string()
            } else {
                "opengl".to_string()
            }
        }
    }
}

pub fn gpu_label(mode: &str) -> &'static str {
    match mode {
        "cpu" => "CPU (programari, recomanat)",
        "vulkan" => "Vulkan (Experimental, no recomanat)",
        "opengl" => "OpenGL (GPU activa)",
        "fallback_cpu" => "FALLA: ha passat a programari",
        "stopped" => "Aturat",
        _ => "Desconegut",
    }
}

fn find_chromium_proc(want_gpu_process: bool) -> Option<(u32, String)> {
    let entries = fs::read_dir("/proc").ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let Ok(pid) = name_str.parse::<u32>() else {
            continue;
        };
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
            if !text.contains("chromium-browser") {
                continue;
            }
            if want_gpu_process {
                if text.contains("--type=gpu-process") {
                    return Some((pid, text));
                }
            } else if !text.contains("--type=") {
                return Some((pid, text));
            }
        }
    }
    None
}

pub fn get_live_chromium_main() -> Option<(u32, String)> {
    find_chromium_proc(false)
}

pub fn get_live_chromium_gpu_cmdline() -> Option<String> {
    find_chromium_proc(true).map(|(_, cmd)| cmd)
}

pub fn get_proc_nice(pid: u32) -> Option<i32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rparen = stat.rfind(')')?;
    let after = stat.get(rparen + 2..)?;
    // Field 19 in /proc/[pid]/stat is nice; after ") ", state is field 3 (index 0), so nice is index 16.
    after.split_whitespace().nth(16)?.parse::<i32>().ok()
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

pub fn get_kiosk_service_info() -> (Option<u32>, String) {
    let (rc, pid_out) = run_cmd("systemctl", &["show", "-p", "MainPID", "--value", "tpv-kiosk.service"]);
    let pid = if rc == 0 {
        pid_out.trim().parse::<u32>().ok().filter(|&p| p > 0)
    } else {
        None
    };

    let (rc_r, res_out) = run_cmd("systemctl", &["show", "-p", "NRestarts", "--value", "tpv-kiosk.service"]);
    let restarts = if rc_r == 0 && !res_out.is_empty() {
        res_out.trim().to_string()
    } else {
        "0".to_string()
    };

    (pid, restarts)
}

pub fn detect_usb_printer() -> (bool, String) {
    let Ok(entries) = fs::read_dir("/sys/bus/usb/devices") else {
        return (false, "Cap".to_string());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let class_path = path.join("bInterfaceClass");
        if let Ok(class) = fs::read_to_string(&class_path) {
            if class.trim() == "07" {
                let prod = path
                    .parent()
                    .and_then(|p| fs::read_to_string(p.join("product")).ok())
                    .or_else(|| fs::read_to_string(path.join("product")).ok())
                    .unwrap_or_else(|| "Impressora USB".to_string());
                return (true, prod.trim().to_string());
            }
        }
    }
    (false, "No detectada".to_string())
}

fn find_primary_block_device() -> Option<String> {
    let entries = fs::read_dir("/sys/block").ok()?;
    let mut candidates: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("nvme") || name.starts_with("sd") {
                Some(format!("/dev/{name}"))
            } else {
                None
            }
        })
        .collect();
    candidates.sort();
    candidates.into_iter().next()
}

fn query_smart_json(dev: &str, device_type: Option<&str>) -> Option<serde_json::Value> {
    let (_rc, out) = match device_type {
        Some(dt) => run_cmd("smartctl", &["-d", dt, "-H", "-A", "-j", dev]),
        None => run_cmd("smartctl", &["-H", "-A", "-j", dev]),
    };
    if out.is_empty() {
        return None;
    }
    let val = serde_json::from_str::<serde_json::Value>(&out).ok()?;
    val.get("smart_status")
        .and_then(|s| s.get("passed"))
        .and_then(|p| p.as_bool())
        .map(|_| val)
}

pub fn get_ssd_health() -> (String, String) {
    let Some(dev) = find_primary_block_device() else {
        return ("N/A".to_string(), "Cap disc detectat".to_string());
    };
    let val = query_smart_json(&dev, None)
        .or_else(|| query_smart_json(&dev, Some("sntjmicron")))
        .or_else(|| query_smart_json(&dev, Some("sat")));
    let Some(val) = val else {
        return (
            "Sense SMART (USB)".to_string(),
            format!("{dev}: cal root o pont sense pas SMART"),
        );
    };
    let ok = val["smart_status"]["passed"].as_bool().unwrap_or(false);

    let mut summary_parts = vec![if ok { "SA".to_string() } else { "ERROR!".to_string() }];
    let mut detail_parts = vec![dev];

    if let Some(nvme) = val.get("nvme_smart_health_information_log") {
        if let Some(wear) = nvme.get("percentage_used").and_then(|w| w.as_u64()) {
            summary_parts.push(format!("desgast {wear}%"));
            detail_parts.push(format!("Desgast: {wear}%"));
        }
        if let Some(poh) = nvme.get("power_on_hours").and_then(|h| h.as_u64()) {
            detail_parts.push(format!("Hores: {poh}h"));
        }
        if let Some(uns) = nvme.get("unsafe_shutdowns").and_then(|u| u.as_u64()) {
            detail_parts.push(format!("Apagades brusques: {uns}"));
        }
    }

    if let Some(temp) = val
        .get("temperature")
        .and_then(|t| t.get("current"))
        .and_then(|c| c.as_i64())
    {
        summary_parts.push(format!("{temp}°C"));
        detail_parts.push(format!("Temp: {temp}°C"));
    }

    (summary_parts.join(" · "), detail_parts.join(" | "))
}

pub fn parse_image_age_days(version_str: &str) -> Option<i64> {
    let start = version_str.find("20")?;
    let candidate = &version_str[start..];
    let iso = candidate.split([')', ' ']).next()?;
    let (rc, out) = run_cmd("date", &["-u", "-d", iso, "+%s"]);
    if rc != 0 {
        return None;
    }
    let img_secs = out.trim().parse::<i64>().ok()?;
    let now_secs = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() as i64;
    Some((now_secs - img_secs) / 86400)
}

pub fn get_bootc_info() -> (String, Option<i64>, String) {
    let (rc, out) = run_cmd("bootc", &["status", "--format=humanreadable"]);
    if rc != 0 {
        return ("N/A".to_string(), None, "Cal root per bootc status".to_string());
    }
    let mut version = "N/A".to_string();
    let mut has_rollback = false;
    let mut in_rollback = false;
    for line in out.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Rollback image:") {
            in_rollback = true;
            has_rollback = true;
            continue;
        }
        if trimmed.starts_with("Booted image:") || trimmed.starts_with("Staged image:") {
            in_rollback = false;
        }
        if !in_rollback && version == "N/A" {
            if let Some(rest) = trimmed.strip_prefix("Version:") {
                let ver = rest.trim();
                if !ver.is_empty() {
                    version = ver.to_string();
                }
            }
        }
    }
    let age_days = parse_image_age_days(&version);
    let rollback_str = if has_rollback {
        "Disponible".to_string()
    } else {
        "Cap".to_string()
    };
    (version, age_days, rollback_str)
}

fn get_df_summary(mount: &str) -> (String, u8) {
    let (rc, out) = run_cmd("df", &["-h", "--output=used,size,pcent", mount]);
    if rc == 0 {
        if let Some(line) = out.lines().nth(1) {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() == 3 {
                let pct = parts[2].trim_end_matches('%').parse::<u8>().unwrap_or(0);
                return (format!("{}/{} ({})", parts[0], parts[1], parts[2]), pct);
            }
        }
    }
    ("N/A".to_string(), 0)
}

fn get_uptime_str() -> String {
    let Ok(raw) = fs::read_to_string("/proc/uptime") else {
        return "N/A".to_string();
    };
    let secs = raw
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0) as u64;
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    if h > 0 {
        format!("{h}h {m:02}m")
    } else {
        format!("{m}m")
    }
}

fn get_eth_info() -> String {
    let oper = fs::read_to_string("/sys/class/net/end0/operstate")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "desconegut".to_string());
    let speed = fs::read_to_string("/sys/class/net/end0/speed")
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .filter(|&s| s > 0)
        .map(|s| format!("{s} Mb/s"))
        .unwrap_or_else(|| "-".to_string());
    let (rc, ip_out) = run_cmd("ip", &["-4", "-o", "addr", "show", "dev", "end0"]);
    let ip = if rc == 0 {
        ip_out
            .split_whitespace()
            .nth(3)
            .unwrap_or("sense IP")
            .to_string()
    } else {
        "sense IP".to_string()
    };
    format!("{oper} ({speed}) · {ip}")
}

pub fn get_fw_zone_summary(zone: &str) -> String {
    let (rc_s, svcs) = run_cmd("firewall-cmd", &[&format!("--zone={zone}"), "--list-services"]);
    let (rc_p, ports) = run_cmd("firewall-cmd", &[&format!("--zone={zone}"), "--list-ports"]);
    if rc_s != 0 && rc_p != 0 {
        return "Cal root / firewalld inactiu".to_string();
    }
    let s = if svcs.trim().is_empty() { "cap servei" } else { svcs.trim() };
    let p = if ports.trim().is_empty() { "cap port" } else { ports.trim() };
    format!("serveis: [{s}] · ports: [{p}]")
}

pub fn check_odoo_https(url: &str) -> (bool, String) {
    let target = if url.contains("inventari") {
        "https://inventari.tailecf82c.ts.net"
    } else {
        "https://erp.calantonia.cat/web/health"
    };
    let (rc, code) = run_cmd("curl", &["-fsS", "-m", "4", "-o", "/dev/null", "-w", "%{http_code}", target]);
    if rc == 0 && (code.starts_with('2') || code.starts_with('3')) {
        (true, format!("HTTPS OK ({code})"))
    } else if !code.is_empty() && code != "000" {
        (false, format!("HTTP {code}"))
    } else {
        (false, "Sense resposta HTTPS".to_string())
    }
}

fn scan_kernel_log(args: &[&str]) -> SingleCounters {
    let (rc, out) = run_cmd("journalctl", args);
    let mut c = SingleCounters::default();
    if rc != 0 {
        return c;
    }
    for line in out.lines() {
        let low = line.to_ascii_lowercase();
        if low.contains("i/o error") || low.contains("blk_update_request") {
            c.io_errors += 1;
        }
        if low.contains("under-voltage") || low.contains("undervoltage") {
            c.under_voltage += 1;
        }
        if low.contains("v3d") && low.contains("reset") {
            c.v3d_resets += 1;
        }
        if low.contains("out of memory") || low.contains("oom-killer") {
            c.oom_kills += 1;
        }
    }
    c
}

fn count_unclean_boots() -> u32 {
    let (rc, out) = run_cmd("journalctl", &["--list-boots", "--no-pager"]);
    if rc != 0 {
        return 0;
    }
    let mut unclean = 0u32;
    for line in out.lines().rev().take(20) {
        let mut parts = line.split_whitespace();
        let Some(idx_str) = parts.next() else {
            continue;
        };
        if idx_str == "0" {
            continue; // Exclou l'arrencada actual
        }
        let Some(boot_id) = parts.next() else {
            continue;
        };
        let (rc_b, tail) = run_cmd("journalctl", &["-b", boot_id, "-n", "25", "--no-pager"]);
        if rc_b == 0 && !tail.contains("Journal stopped") {
            unclean += 1;
        }
    }
    unclean
}

pub fn get_kernel_counters() -> KernelCounters {
    KernelCounters {
        boot: scan_kernel_log(&["_TRANSPORT=kernel", "-b", "--no-pager", "--output=short"]),
        week: scan_kernel_log(&["_TRANSPORT=kernel", "--since", "7 days ago", "--no-pager", "--output=short"]),
        unclean_boots: count_unclean_boots(),
    }
}

#[derive(Default)]
pub struct CachedExpensive {
    pub bootc_version: Option<String>,
    pub bootc_age_days: Option<Option<i64>>,
    pub bootc_rollback: Option<String>,
    pub ssd_health: Option<(String, String)>,
    pub fw_zones: Option<(String, String)>,
    pub kernel_counters: Option<KernelCounters>,
    pub odoo_https: Option<(bool, String)>,
}

pub fn get_metrics_with_cached(cache: &CachedExpensive) -> SystemMetrics {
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

    let load_avg = fs::read_to_string("/proc/loadavg")
        .ok()
        .map(|s| s.split_whitespace().take(3).collect::<Vec<_>>().join(" "))
        .unwrap_or_else(|| "N/A".to_string());

    let (bootc_version, bootc_age_days, bootc_rollback) = match (
        &cache.bootc_version,
        &cache.bootc_age_days,
        &cache.bootc_rollback,
    ) {
        (Some(v), Some(a), Some(r)) => (v.clone(), *a, r.clone()),
        _ => get_bootc_info(),
    };

    let (ssd_health, ssd_detail) = match &cache.ssd_health {
        Some((h, d)) => (h.clone(), d.clone()),
        None => get_ssd_health(),
    };

    let kernel_counters = match &cache.kernel_counters {
        Some(k) => k.clone(),
        None => get_kernel_counters(),
    };

    let (disk_var, disk_var_pct) = get_df_summary("/var");
    let (disk_boot, _) = get_df_summary("/boot");

    SystemMetrics {
        hostname,
        mem_used_mb: mem_total.saturating_sub(mem_avail),
        mem_total_mb: mem_total,
        cpu_temp_c,
        cpu_freq_mhz,
        uptime_str: get_uptime_str(),
        load_avg,
        disk_var,
        disk_var_pct,
        disk_boot,
        bootc_version,
        bootc_age_days,
        bootc_rollback,
        ssd_health,
        ssd_detail,
        kernel_counters,
    }
}

pub fn get_metrics() -> SystemMetrics {
    get_metrics_with_cached(&CachedExpensive::default())
}

pub fn get_control_state_with_cached(cache: &CachedExpensive) -> ControlState {
    let env = read_kiosk_env(Path::new(KIOSK_ENV_PATH));
    let flags = get_env_value(&env, "KIOSK_CHROMIUM_FLAGS").unwrap_or_else(|| "--disable-gpu".to_string());
    let kiosk_url = get_env_value(&env, "KIOSK_URL").unwrap_or_else(|| "https://erp.calantonia.cat/pos/ui/1".to_string());
    let kiosk_extra_urls = get_env_value(&env, "KIOSK_EXTRA_URLS").unwrap_or_else(|| "-".to_string());
    let gpu_mode_cfg = classify_chromium_flags(&flags);

    let main_proc = get_live_chromium_main();
    let chromium_alive = main_proc.is_some();
    let gpu_cmdline = get_live_chromium_gpu_cmdline();
    let gpu_mode_live = classify_gpu_process_cmdline(&gpu_mode_cfg, gpu_cmdline.as_deref(), chromium_alive);

    let governor_cfg = if PathBuf::from(CPUFREQ_SERVICE).exists() {
        "performance".to_string()
    } else {
        "default".to_string()
    };
    let governor_live = get_live_governor();

    let nice_cfg = get_configured_nice(&get_user_nice_dropin_path());
    let nice_live = main_proc.and_then(|(pid, _)| get_proc_nice(pid));
    let (kiosk_pid, kiosk_restarts) = get_kiosk_service_info();

    let (rc_kiosk, _) = run_cmd("systemctl", &["is-active", "--quiet", "tpv-kiosk.service"]);
    let (rc_cups, _) = run_cmd("systemctl", &["is-active", "--quiet", "cups.service"]);

    let (printer_usb_connected, printer_usb_name) = detect_usb_printer();
    let (rc_p, out_p) = run_cmd("lpstat", &["-p", "POS-80"]);
    let printer_enabled = rc_p == 0 && !out_p.contains("disabled") && !out_p.contains("inhabilitada");
    let printer_status = if rc_p == 0 && !out_p.is_empty() {
        if !printer_usb_connected {
            "Cua OK, USB apagada/desconnectada".to_string()
        } else if !printer_enabled {
            "Cua PAUSADA (POS-80)".to_string()
        } else if out_p.contains("idle") || out_p.contains("repòs") || out_p.contains("enabled") {
            "Connectada (POS-80)".to_string()
        } else {
            out_p.lines().next().unwrap_or("Desconeguda").chars().take(36).collect()
        }
    } else if printer_usb_connected {
        "USB detectada, sense cua".to_string()
    } else {
        "Sense cua POS-80".to_string()
    };

    let (rc_jobs, out_jobs) = run_cmd("lpstat", &["-o", "POS-80"]);
    let printer_jobs = if rc_jobs == 0 && !out_jobs.trim().is_empty() {
        out_jobs.lines().map(|l| l.to_string()).collect()
    } else {
        Vec::new()
    };

    let (rc_ss, out_ss) = run_cmd("ss", &["-tln"]);
    let rdp_listening = rc_ss == 0 && out_ss.contains(":3389 ");
    let ssh_listening = rc_ss == 0 && out_ss.contains(":662 ");

    let (rc_ntp, out_ntp) = run_cmd("timedatectl", &["show", "-p", "NTPSynchronized", "--value"]);
    let ntp_synced = rc_ntp == 0 && out_ntp.trim() == "yes";

    let (rc_ts, out_ts) = run_cmd("tailscale", &["ip", "-4"]);
    let tailscale_ip = if rc_ts == 0 {
        out_ts.lines().next().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    } else {
        None
    };

    let (fw_public, fw_tailscale) = match &cache.fw_zones {
        Some((p, t)) => (p.clone(), t.clone()),
        None => (get_fw_zone_summary("public"), get_fw_zone_summary("tpv-tailscale")),
    };

    let (odoo_https_ok, odoo_https_status) = match &cache.odoo_https {
        Some((ok, st)) => (*ok, st.clone()),
        None => check_odoo_https(&kiosk_url),
    };

    let watchdog_active = Path::new("/dev/watchdog0").exists() && Path::new(WATCHDOG_CONF).exists();

    ControlState {
        gpu_mode_cfg,
        gpu_mode_live,
        governor_cfg,
        governor_live,
        nice_cfg,
        nice_live,
        kiosk_url,
        kiosk_extra_urls,
        kiosk_active: rc_kiosk == 0,
        kiosk_restarts,
        kiosk_pid,
        chromium_alive,
        odoo_https_ok,
        odoo_https_status,
        cups_active: rc_cups == 0,
        printer_usb_connected,
        printer_usb_name,
        printer_status,
        printer_enabled,
        printer_jobs,
        rdp_listening,
        ssh_listening,
        ntp_synced,
        tailscale_ip,
        eth_info: get_eth_info(),
        fw_public,
        fw_tailscale,
        watchdog_active,
    }
}

pub fn get_control_state() -> ControlState {
    get_control_state_with_cached(&CachedExpensive::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_classify_chromium_flags() {
        assert_eq!(classify_chromium_flags("--disable-gpu"), "cpu");
        assert_eq!(
            classify_chromium_flags("--use-angle=vulkan --ignore-gpu-blocklist --enable-angle-features=exposeES32ForTesting"),
            "vulkan"
        );
        assert_eq!(classify_chromium_flags("--ignore-gpu-blocklist"), "opengl");
    }

    #[test]
    fn test_classify_gpu_process_cmdline() {
        assert_eq!(classify_gpu_process_cmdline("cpu", None, false), "stopped");
        assert_eq!(
            classify_gpu_process_cmdline("cpu", Some("chromium-browser --type=gpu-process --use-gl=disabled"), true),
            "cpu"
        );
        assert_eq!(
            classify_gpu_process_cmdline("vulkan", Some("chromium-browser --type=gpu-process --use-gl=disabled"), true),
            "fallback_cpu"
        );
        assert_eq!(
            classify_gpu_process_cmdline("vulkan", Some("chromium-browser --type=gpu-process --use-angle=vulkan"), true),
            "vulkan"
        );
        assert_eq!(
            classify_gpu_process_cmdline("opengl", Some("chromium-browser --type=gpu-process --use-gl=angle"), true),
            "opengl"
        );
    }
}
