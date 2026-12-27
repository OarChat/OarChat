//! Lightweight cross-platform telemetry collector for `oarchat-agent`.
//! Reads `/proc` natively on Linux, `sysctl`/`vm_stat` on macOS, and optional `docker stats`
//! without pulling heavy C dependencies or listening on any network port.

use oarchat_protocol::{
    MonitorAgentIngestRequest, MonitorContainerDto, MonitorDiskPartitionDto, MonitorProcessDto,
};
use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::process::Command;

pub const AGENT_VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));

const CMD_TIMEOUT: Duration = Duration::from_secs(4);
const WARMUP_WINDOW: Duration = Duration::from_millis(250);
const MAX_DOCKER_CONTAINERS: usize = 64;

#[derive(Default)]
pub struct HostCollector {
    prev_cpu: Option<(u64, u64)>,
    prev_net: Option<(Instant, u64, u64)>,
    prev_disk: Option<(Instant, u64, u64)>,
    prev_container_restarts: HashMap<String, u32>,
}

impl HostCollector {
    pub fn new() -> Self {
        let mut collector = Self::default();
        collector.seed_baselines();
        collector
    }

    fn seed_baselines(&mut self) -> bool {
        let mut seeded = false;
        if let Ok(raw) = std::fs::read_to_string("/proc/stat")
            && let Some(cpu) = parse_proc_stat_cpu(&raw)
        {
            self.prev_cpu = Some(cpu);
            seeded = true;
        }
        if let Ok(raw) = std::fs::read_to_string("/proc/net/dev") {
            let (rx, tx) = parse_proc_net_dev(&raw);
            self.prev_net = Some((Instant::now(), rx, tx));
            seeded = true;
        }
        if let Ok(raw) = std::fs::read_to_string("/proc/diskstats") {
            let allowed = read_sys_block_devices();
            let (rd, wr) = parse_proc_diskstats_for_devices(&raw, allowed.as_ref());
            self.prev_disk = Some((Instant::now(), rd, wr));
            seeded = true;
        }
        seeded
    }

    /// Seeds Linux `/proc` delta counters (if not already seeded) and waits a brief
    /// delta window so the first `collect()` sample reports real non-zero rates
    /// instead of `0.0`.
    pub async fn warmup(&mut self) {
        let has_baselines = self.prev_cpu.is_some()
            || self.prev_net.is_some()
            || self.prev_disk.is_some()
            || self.seed_baselines();
        if has_baselines {
            tokio::time::sleep(WARMUP_WINDOW).await;
        }
    }

    pub async fn collect(
        &mut self,
        include_docker: bool,
        report_interval_secs: u32,
    ) -> MonitorAgentIngestRequest {
        let hostname = read_hostname().await;
        let os_name = read_os_name().await;
        let (cpu_model, vcpu_count) = read_cpu_info().await;
        let mut processes = sample_top_processes(12).await;
        let cpu_pct = self.sample_cpu_pct(&processes);
        processes.truncate(10);
        let (ram_total_gb, ram_used_gb, ram_pct, swap_pct) = sample_memory().await;
        let (load_1, load_5, load_15) = sample_load_avg().await;
        let uptime_secs = sample_uptime_secs();
        let temp_c = sample_temperature_c();
        let (net_in_mbps, net_out_mbps) = self.sample_net_mbps();
        let (disk_read_mbps, disk_write_mbps) = self.sample_disk_io_mbps();
        let partitions = sample_disk_partitions().await;
        let (disk_total_gb, disk_used_gb, disk_pct) = summarize_partitions(&partitions);
        let containers = if include_docker {
            self.sample_docker_containers().await
        } else {
            Vec::new()
        };

        MonitorAgentIngestRequest {
            agent_version: AGENT_VERSION.to_string(),
            report_interval_secs: Some(report_interval_secs.clamp(5, 300)),
            hostname: Some(hostname),
            os_name: Some(os_name),
            ip_addr: detect_primary_ip(),
            cpu_model: Some(cpu_model),
            vcpu_count: Some(vcpu_count),
            ram_total_gb: Some(round1(ram_total_gb)),
            disk_total_gb: Some(round1(disk_total_gb)),
            cpu_pct: round1(cpu_pct),
            ram_pct: round1(ram_pct),
            ram_used_gb: round1(ram_used_gb),
            swap_pct: round1(swap_pct),
            disk_pct: round1(disk_pct),
            disk_used_gb: round1(disk_used_gb),
            net_in_mbps: round2(net_in_mbps),
            net_out_mbps: round2(net_out_mbps),
            disk_read_mbps: round2(disk_read_mbps),
            disk_write_mbps: round2(disk_write_mbps),
            load_1: round2(load_1),
            load_5: round2(load_5),
            load_15: round2(load_15),
            temp_c: temp_c.map(round1),
            uptime_secs,
            latency_ms: None,
            partitions,
            containers,
            processes,
        }
    }

    fn sample_cpu_pct(&mut self, processes: &[MonitorProcessDto]) -> f64 {
        if let Ok(raw) = std::fs::read_to_string("/proc/stat")
            && let Some((total, idle)) = parse_proc_stat_cpu(&raw)
        {
            let pct = if let Some((pt, pi)) = self.prev_cpu {
                let dt = total.saturating_sub(pt);
                let di = idle.saturating_sub(pi);
                if dt > 0 {
                    ((dt.saturating_sub(di)) as f64 / dt as f64) * 100.0
                } else {
                    0.0
                }
            } else {
                0.0
            };
            self.prev_cpu = Some((total, idle));
            return pct.clamp(0.0, 100.0);
        }
        // macOS / fallback: estimate from top process CPU divided by logical cores.
        let cores = std::thread::available_parallelism()
            .map(|n| n.get() as f64)
            .unwrap_or(1.0);
        let sum: f64 = processes.iter().map(|p| p.cpu_pct).sum();
        (sum / cores).clamp(0.0, 100.0)
    }

    fn sample_net_mbps(&mut self) -> (f64, f64) {
        let Ok(raw) = std::fs::read_to_string("/proc/net/dev") else {
            return (0.0, 0.0);
        };
        let (rx, tx) = parse_proc_net_dev(&raw);
        let now = Instant::now();
        let res = if let Some((prev_t, prx, ptx)) = self.prev_net {
            let dt = now.duration_since(prev_t).as_secs_f64();
            if dt > 0.1 {
                let rx_mbps = (rx.saturating_sub(prx) as f64 * 8.0) / (dt * 1_000_000.0);
                let tx_mbps = (tx.saturating_sub(ptx) as f64 * 8.0) / (dt * 1_000_000.0);
                (rx_mbps, tx_mbps)
            } else {
                (0.0, 0.0)
            }
        } else {
            (0.0, 0.0)
        };
        self.prev_net = Some((now, rx, tx));
        res
    }

    fn sample_disk_io_mbps(&mut self) -> (f64, f64) {
        let Ok(raw) = std::fs::read_to_string("/proc/diskstats") else {
            return (0.0, 0.0);
        };
        let allowed = read_sys_block_devices();
        let (rd_sec, wr_sec) = parse_proc_diskstats_for_devices(&raw, allowed.as_ref());
        let now = Instant::now();
        let res = if let Some((prev_t, prd, pwr)) = self.prev_disk {
            let dt = now.duration_since(prev_t).as_secs_f64();
            if dt > 0.1 {
                let rd_mb = (rd_sec.saturating_sub(prd) as f64 * 512.0) / (dt * 1_048_576.0);
                let wr_mb = (wr_sec.saturating_sub(pwr) as f64 * 512.0) / (dt * 1_048_576.0);
                (rd_mb, wr_mb)
            } else {
                (0.0, 0.0)
            }
        } else {
            (0.0, 0.0)
        };
        self.prev_disk = Some((now, rd_sec, wr_sec));
        res
    }

    async fn sample_docker_containers(&mut self) -> Vec<MonitorContainerDto> {
        let ps_raw = run_cmd(
            "docker",
            &[
                "ps",
                "-a",
                "--format",
                "{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.State}}\t{{.Status}}",
            ],
        )
        .await;
        let ps_rows = ps_raw
            .as_deref()
            .map(|raw| parse_docker_ps_rows(raw, MAX_DOCKER_CONTAINERS))
            .unwrap_or_default();
        let ids: Vec<&str> = ps_rows.iter().map(|row| row.id.as_str()).collect();
        let inspect_raw = if !ids.is_empty() {
            let mut args = vec![
                "inspect",
                "--format",
                "{{.Id}}\t{{.RestartCount}}\t{{.State.OOMKilled}}",
            ];
            args.extend(ids.iter().copied());
            run_cmd_allow_partial("docker", &args).await
        } else {
            None
        };
        let stats_raw = if ps_raw.is_some() && ps_rows.is_empty() {
            None
        } else {
            run_cmd(
                "docker",
                &[
                    "stats",
                    "--no-stream",
                    "--format",
                    "{{.ID}}\t{{.Name}}\t{{.CPUPerc}}\t{{.MemUsage}}\t{{.NetIO}}",
                ],
            )
            .await
        };
        merge_docker_ps_and_stats(
            ps_raw.as_deref(),
            stats_raw.as_deref(),
            inspect_raw.as_deref(),
            &mut self.prev_container_restarts,
        )
    }
}

fn round1(v: f64) -> f64 {
    if v.is_finite() {
        (v * 10.0).round() / 10.0
    } else {
        0.0
    }
}

fn round2(v: f64) -> f64 {
    if v.is_finite() {
        (v * 100.0).round() / 100.0
    } else {
        0.0
    }
}

async fn run_cmd_with_timeout(
    bin: &str,
    args: &[&str],
    timeout: Duration,
    allow_nonzero_with_stdout: bool,
) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let child = cmd.spawn().ok()?;
    let out = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .ok()?
        .ok()?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() || (allow_nonzero_with_stdout && !stdout.is_empty()) {
        Some(stdout)
    } else {
        None
    }
}

async fn run_cmd(bin: &str, args: &[&str]) -> Option<String> {
    run_cmd_with_timeout(bin, args, CMD_TIMEOUT, false).await
}

async fn run_cmd_allow_partial(bin: &str, args: &[&str]) -> Option<String> {
    run_cmd_with_timeout(bin, args, CMD_TIMEOUT, true).await
}

async fn read_hostname() -> String {
    if let Ok(raw) = std::fs::read_to_string("/etc/hostname") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    run_cmd("hostname", &[])
        .await
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown-host".to_string())
}

async fn read_os_name() -> String {
    if let Ok(raw) = std::fs::read_to_string("/etc/os-release") {
        for line in raw.lines() {
            if let Some(rest) = line.strip_prefix("PRETTY_NAME=") {
                return rest.trim_matches('"').to_string();
            }
        }
    }
    if cfg!(target_os = "macos")
        && let Some(ver) = run_cmd("sw_vers", &["-productVersion"]).await
    {
        return format!("macOS {ver}");
    }
    std::env::consts::OS.to_string()
}

async fn read_cpu_info() -> (String, u32) {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);
    if let Ok(raw) = std::fs::read_to_string("/proc/cpuinfo") {
        for line in raw.lines() {
            if let Some(rest) = line.strip_prefix("model name")
                && let Some((_, val)) = rest.split_once(':')
            {
                let clean = val.trim().to_string();
                if !clean.is_empty() {
                    return (clean, cores);
                }
            }
        }
    }
    if cfg!(target_os = "macos")
        && let Some(brand) = run_cmd("sysctl", &["-n", "machdep.cpu.brand_string"]).await
        && !brand.is_empty()
    {
        return (brand, cores);
    }
    (std::env::consts::ARCH.to_string(), cores)
}

fn detect_primary_ip_via(bind_addr: &str, probe_addr: &str) -> Option<String> {
    let sock = std::net::UdpSocket::bind(bind_addr).ok()?;
    sock.connect(probe_addr).ok()?;
    let ip = sock.local_addr().ok()?.ip();
    if ip.is_unspecified() {
        return None;
    }
    Some(ip.to_string())
}

fn detect_primary_ip() -> Option<String> {
    detect_primary_ip_via("0.0.0.0:0", "1.1.1.1:80")
        .or_else(|| detect_primary_ip_via("[::]:0", "[2001:4860:4860::8888]:80"))
}

pub fn parse_proc_stat_cpu(raw: &str) -> Option<(u64, u64)> {
    let first = raw.lines().find(|l| l.starts_with("cpu "))?;
    let nums: Vec<u64> = first
        .split_whitespace()
        .skip(1)
        .filter_map(|s| s.parse::<u64>().ok())
        .collect();
    if nums.len() < 4 {
        return None;
    }
    // Linux `/proc/stat` already folds `guest` (index 8) into `user` (index 0) and
    // `guest_nice` (index 9) into `nice` (index 1). Sum only the first 8 columns
    // (user, nice, system, idle, iowait, irq, softirq, steal) to avoid double counting.
    let total: u64 = nums.iter().take(8).sum();
    let idle = nums[3] + nums.get(4).copied().unwrap_or(0);
    Some((total, idle))
}

pub fn parse_proc_meminfo(raw: &str) -> (f64, f64, f64, f64) {
    let mut mem_total_kb = 0u64;
    let mut mem_avail_kb = 0u64;
    let mut swap_total_kb = 0u64;
    let mut swap_free_kb = 0u64;
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let Some(val) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        match key {
            "MemTotal:" => mem_total_kb = val,
            "MemAvailable:" => mem_avail_kb = val,
            "SwapTotal:" => swap_total_kb = val,
            "SwapFree:" => swap_free_kb = val,
            _ => {}
        }
    }
    let total_gb = mem_total_kb as f64 / 1_048_576.0;
    let used_kb = mem_total_kb.saturating_sub(mem_avail_kb);
    let used_gb = used_kb as f64 / 1_048_576.0;
    let ram_pct = if mem_total_kb > 0 {
        (used_kb as f64 / mem_total_kb as f64) * 100.0
    } else {
        0.0
    };
    let swap_pct = if swap_total_kb > 0 {
        (swap_total_kb.saturating_sub(swap_free_kb) as f64 / swap_total_kb as f64) * 100.0
    } else {
        0.0
    };
    (total_gb, used_gb, ram_pct, swap_pct)
}

async fn sample_memory() -> (f64, f64, f64, f64) {
    if let Ok(raw) = std::fs::read_to_string("/proc/meminfo") {
        return parse_proc_meminfo(&raw);
    }
    if cfg!(target_os = "macos")
        && let Some(total_bytes) = run_cmd("sysctl", &["-n", "hw.memsize"])
            .await
            .and_then(|s| s.parse::<u64>().ok())
    {
        let total_gb = total_bytes as f64 / 1_073_741_824.0;
        if let Some(vm) = run_cmd("vm_stat", &[]).await {
            let page_sz = vm
                .lines()
                .next()
                .and_then(|l| l.split("page size of ").nth(1))
                .and_then(|s| s.split_whitespace().next())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(16384);
            let mut active = 0u64;
            let mut wired = 0u64;
            let mut compressed = 0u64;
            for line in vm.lines() {
                let val = line
                    .split(':')
                    .nth(1)
                    .map(|s| s.trim().trim_end_matches('.'))
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
                if line.starts_with("Pages active") {
                    active = val;
                } else if line.starts_with("Pages wired down") {
                    wired = val;
                } else if line.starts_with("Pages occupied by compressor") {
                    compressed = val;
                }
            }
            let used_gb = ((active + wired + compressed) * page_sz) as f64 / 1_073_741_824.0;
            let pct = if total_gb > 0.0 {
                (used_gb / total_gb * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };
            return (total_gb, used_gb, pct, 0.0);
        }
        return (total_gb, 0.0, 0.0, 0.0);
    }
    (0.0, 0.0, 0.0, 0.0)
}

async fn sample_load_avg() -> (f64, f64, f64) {
    if let Ok(raw) = std::fs::read_to_string("/proc/loadavg") {
        let mut p = raw.split_whitespace();
        let l1 = p.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
        let l5 = p.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
        let l15 = p.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
        return (l1, l5, l15);
    }
    if cfg!(target_os = "macos")
        && let Some(raw) = run_cmd("sysctl", &["-n", "vm.loadavg"]).await
    {
        let clean = raw.trim_matches(|c| c == '{' || c == '}' || c == ' ');
        let mut p = clean.split_whitespace();
        let l1 = p.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
        let l5 = p.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
        let l15 = p.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
        return (l1, l5, l15);
    }
    (0.0, 0.0, 0.0)
}

fn sample_uptime_secs() -> u64 {
    if let Ok(raw) = std::fs::read_to_string("/proc/uptime")
        && let Some(first) = raw.split_whitespace().next()
        && let Ok(secs) = first.parse::<f64>()
    {
        return secs.max(0.0) as u64;
    }
    0
}

fn sample_temperature_c() -> Option<f64> {
    for idx in 0..8 {
        let p = format!("/sys/class/thermal/thermal_zone{idx}/temp");
        if let Ok(raw) = std::fs::read_to_string(&p)
            && let Ok(milli) = raw.trim().parse::<f64>()
        {
            let c = if milli > 200.0 { milli / 1000.0 } else { milli };
            if c > 0.0 && c < 130.0 {
                return Some(c);
            }
        }
    }
    None
}

pub fn parse_proc_net_dev(raw: &str) -> (u64, u64) {
    let mut rx_sum = 0u64;
    let mut tx_sum = 0u64;
    for line in raw.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface.trim();
        if iface == "lo" || iface.starts_with("veth") || iface.starts_with("docker") {
            continue;
        }
        let nums: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|s| s.parse::<u64>().ok())
            .collect();
        if nums.len() >= 9 {
            rx_sum = rx_sum.saturating_add(nums[0]);
            tx_sum = tx_sum.saturating_add(nums[8]);
        }
    }
    (rx_sum, tx_sum)
}

fn is_excluded_block_device(dev: &str) -> bool {
    dev.starts_with("loop")
        || dev.starts_with("ram")
        || dev.starts_with("zram")
        || dev.starts_with("dm-")
        || dev.starts_with("md")
        || dev.starts_with("sr")
        || dev.starts_with("fd")
}

fn is_likely_partition(dev: &str) -> bool {
    // Letter-suffixed whole disks whose partitions append digits (e.g. sda1, sdaa2, vda1, xvda1).
    if (dev.starts_with("sd")
        || dev.starts_with("hd")
        || dev.starts_with("vd")
        || dev.starts_with("xvd")
        || dev.starts_with("dasd"))
        && dev.as_bytes().last().is_some_and(u8::is_ascii_digit)
    {
        return true;
    }
    // Digit-suffixed whole disks whose partitions append `p<digits>` (e.g. nvme0n1p1, mmcblk0p1).
    if let Some((prefix, suffix)) = dev.rsplit_once('p')
        && !suffix.is_empty()
        && suffix.bytes().all(|b| b.is_ascii_digit())
        && prefix.as_bytes().last().is_some_and(u8::is_ascii_digit)
    {
        return true;
    }
    false
}

fn read_sys_block_devices() -> Option<HashSet<String>> {
    let entries = std::fs::read_dir("/sys/block").ok()?;
    let mut set = HashSet::new();
    for entry in entries.flatten() {
        if let Some(name) = entry.file_name().to_str() {
            let dev = name.replace('!', "/");
            if !is_excluded_block_device(&dev) {
                set.insert(dev);
            }
        }
    }
    if set.is_empty() { None } else { Some(set) }
}

pub fn parse_proc_diskstats_for_devices(
    raw: &str,
    allowed_top_level: Option<&HashSet<String>>,
) -> (u64, u64) {
    let mut rd = 0u64;
    let mut wr = 0u64;
    for line in raw.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 10 {
            continue;
        }
        let dev = parts[2];
        if is_excluded_block_device(dev) {
            continue;
        }
        match allowed_top_level {
            Some(allowed) => {
                if !allowed.contains(dev) {
                    continue;
                }
            }
            None => {
                if is_likely_partition(dev) {
                    continue;
                }
            }
        }
        if let (Ok(r), Ok(w)) = (parts[5].parse::<u64>(), parts[9].parse::<u64>()) {
            rd = rd.saturating_add(r);
            wr = wr.saturating_add(w);
        }
    }
    (rd, wr)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn parse_proc_diskstats(raw: &str) -> (u64, u64) {
    parse_proc_diskstats_for_devices(raw, None)
}

fn is_virtual_or_readonly_fs(fs: &str) -> bool {
    let f = fs.trim().to_ascii_lowercase();
    matches!(
        f.as_str(),
        "overlay"
            | "overlayfs"
            | "squashfs"
            | "iso9660"
            | "devtmpfs"
            | "udev"
            | "tmpfs"
            | "efivarfs"
            | "proc"
            | "sysfs"
            | "autofs"
            | "devfs"
            | "map"
            | "none"
            | "shm"
            | "ramfs"
            | "nsfs"
            | "debugfs"
            | "tracefs"
            | "securityfs"
            | "hugetlbfs"
            | "mqueue"
            | "pstore"
            | "configfs"
            | "fusectl"
            | "bpf"
    ) || f.starts_with("tmpfs")
        || f.starts_with("devfs")
        || f.starts_with("cgroup")
        || f.starts_with("map ")
        || f.starts_with("/dev/loop")
        || f.starts_with("/dev/sr")
}

fn is_excluded_mount(mount: &str) -> bool {
    const EXACT_OR_PREFIX: &[&str] = &[
        "/System/Volumes/Preboot",
        "/System/Volumes/VM",
        "/System/Volumes/Update",
        "/System/Volumes/xarts",
        "/System/Volumes/iSCPreboot",
        "/System/Volumes/Hardware",
        "/System/Volumes/Recovery",
        "/System/Volumes/BaseSystem",
        "/Volumes/Recovery",
        "/Volumes/Preboot",
        "/Volumes/Update",
        "/snap",
        "/proc",
        "/sys",
    ];
    if EXACT_OR_PREFIX.iter().any(|p| {
        mount == *p
            || mount
                .strip_prefix(p)
                .is_some_and(|rest| rest.starts_with('/'))
    }) {
        return true;
    }
    if mount == "/dev" || mount.starts_with("/dev/") {
        return true;
    }
    let lower = mount.to_ascii_lowercase();
    lower.contains("/coresimulator/")
        || lower.contains("com.apple.security.cryptexd")
        || lower.contains("/cryptex/")
        || lower.contains("/cryptexes/")
        || lower.contains("/coredevice/devicefs")
}

fn apfs_container_prefix(fs: &str) -> Option<&str> {
    let rest = fs.strip_prefix("/dev/disk")?;
    let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 {
        return None;
    }
    let after_digits = &rest[digits_len..];
    if after_digits.starts_with('s') {
        Some(&fs[.."/dev/disk".len() + digits_len])
    } else {
        None
    }
}

pub fn parse_df_posix(raw: &str) -> Vec<MonitorDiskPartitionDto> {
    let mut out = Vec::new();
    for line in raw.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 6 {
            continue;
        }
        let fs = parts[0];
        if is_virtual_or_readonly_fs(fs) {
            continue;
        }
        let Ok(total_kb) = parts[1].parse::<u64>() else {
            continue;
        };
        let Ok(used_kb) = parts[2].parse::<u64>() else {
            continue;
        };
        let avail_kb = parts[3].parse::<u64>().ok();
        if total_kb == 0 {
            continue;
        }
        let mount = parts[5..].join(" ");
        if mount.is_empty() || is_excluded_mount(&mount) {
            continue;
        }
        let total_gb = round1(total_kb as f64 / 1_048_576.0);
        let used_gb = round1(used_kb as f64 / 1_048_576.0);
        // POSIX capacity: `used / (used + avail)` accounts for ext4 root-reserved blocks
        // and shared APFS container free space accurately.
        let pct = match avail_kb.and_then(|a| used_kb.checked_add(a)) {
            Some(denom) if denom > 0 => {
                round1((used_kb as f64 / denom as f64 * 100.0).clamp(0.0, 100.0))
            }
            _ => round1((used_kb as f64 / total_kb as f64 * 100.0).clamp(0.0, 100.0)),
        };
        out.push(MonitorDiskPartitionDto {
            mount,
            fs: fs.to_string(),
            used_gb,
            total_gb,
            pct,
        });
    }

    // On macOS APFS, `/` is a sealed read-only OS snapshot sharing the same APFS
    // container as `/System/Volumes/Data`. Deduplicate so we report the real data
    // volume rather than a misleading ~5% sealed snapshot alongside it.
    if let Some(data_vol) = out.iter().find(|p| p.mount == "/System/Volumes/Data") {
        let data_container = apfs_container_prefix(&data_vol.fs).map(str::to_string);
        out.retain(|p| {
            if p.mount != "/" {
                return true;
            }
            match (&data_container, apfs_container_prefix(&p.fs)) {
                (Some(dc), Some(rc)) => dc != rc,
                _ => false,
            }
        });
    }
    out
}

async fn sample_disk_partitions() -> Vec<MonitorDiskPartitionDto> {
    run_cmd("df", &["-kP"])
        .await
        .map(|s| parse_df_posix(&s))
        .unwrap_or_default()
}

pub fn summarize_partitions(parts: &[MonitorDiskPartitionDto]) -> (f64, f64, f64) {
    let primary = parts
        .iter()
        .find(|p| p.mount == "/System/Volumes/Data")
        .or_else(|| parts.iter().find(|p| p.mount == "/"))
        .or_else(|| parts.first());
    if let Some(p) = primary {
        let max_pct = parts.iter().map(|part| part.pct).fold(p.pct, f64::max);
        return (p.total_gb, p.used_gb, max_pct);
    }
    (0.0, 0.0, 0.0)
}

pub fn parse_ps_output(raw: &str, limit: usize) -> Vec<MonitorProcessDto> {
    let mut rows = Vec::new();
    for line in raw.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 7 {
            continue;
        }
        let Ok(pid) = parts[0].parse::<u32>() else {
            continue;
        };
        let user = parts[1].to_string();
        let cpu_pct = parts[2].parse::<f64>().unwrap_or(0.0);
        let mem_pct = parts[3].parse::<f64>().unwrap_or(0.0);
        let rss_kb = parts[4].parse::<f64>().unwrap_or(0.0);
        let state = parts[5].chars().take(2).collect::<String>();
        let command = parts[6..].join(" ");
        rows.push(MonitorProcessDto {
            pid,
            user,
            command,
            cpu_pct: round1(cpu_pct),
            mem_pct: round1(mem_pct),
            rss_mb: round1(rss_kb / 1024.0),
            state,
        });
    }
    rows.sort_by(|a, b| {
        b.cpu_pct
            .partial_cmp(&a.cpu_pct)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    rows.truncate(limit);
    rows
}

async fn sample_top_processes(limit: usize) -> Vec<MonitorProcessDto> {
    run_cmd("ps", &["-Ao", "pid,user,pcpu,pmem,rss,state,comm"])
        .await
        .map(|s| parse_ps_output(&s, limit))
        .unwrap_or_default()
}

fn normalize_docker_state(state: &str, status_text: &str, oom_killed: bool) -> &'static str {
    if oom_killed {
        return "oomkilled";
    }
    let st = state.trim().to_ascii_lowercase();
    let txt = status_text.trim().to_ascii_lowercase();
    if st == "restarting" || txt.starts_with("restarting") {
        "restarting"
    } else if st == "running" || txt.starts_with("up ") {
        "running"
    } else if txt.starts_with("exited (0)") {
        // Clean exit code 0 (e.g. finished one-shot migration container) is not a crash/OOM.
        "stopped"
    } else if st == "exited" || st == "dead" || txt.starts_with("exited") {
        "exited"
    } else {
        "unreachable"
    }
}

struct DockerPsRow {
    id: String,
    short_id: String,
    name: String,
    image: String,
    state: String,
    status_text: String,
}

fn parse_docker_ps_rows(raw: &str, limit: usize) -> Vec<DockerPsRow> {
    let mut rows = Vec::new();
    for line in raw.lines() {
        if rows.len() >= limit {
            break;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 5 {
            continue;
        }
        let id = cols[0].trim();
        if id.is_empty() {
            continue;
        }
        rows.push(DockerPsRow {
            id: id.to_string(),
            short_id: id.chars().take(12).collect(),
            name: cols[1].to_string(),
            image: cols[2].to_string(),
            state: cols[3].to_string(),
            status_text: cols[4].to_string(),
        });
    }
    rows
}

pub fn merge_docker_ps_and_stats(
    ps_raw: Option<&str>,
    stats_raw: Option<&str>,
    inspect_raw: Option<&str>,
    prev_restarts: &mut HashMap<String, u32>,
) -> Vec<MonitorContainerDto> {
    let mut inspect_by_id: HashMap<String, (u32, bool)> = HashMap::new();
    if let Some(raw) = inspect_raw {
        for line in raw.lines() {
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 3 {
                continue;
            }
            let short_id = cols[0].trim().chars().take(12).collect::<String>();
            if short_id.is_empty() {
                continue;
            }
            let Ok(restarts) = cols[1].trim().parse::<u32>() else {
                continue;
            };
            let oom = cols[2].trim().eq_ignore_ascii_case("true");
            inspect_by_id.insert(short_id, (restarts, oom));
        }
    }

    let mut stats_by_name: HashMap<String, (String, f64, f64, f64)> = HashMap::new();
    let mut stats_by_id: HashMap<String, (f64, f64, f64)> = HashMap::new();
    if let Some(raw) = stats_raw {
        for line in raw.lines() {
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 5 {
                continue;
            }
            let cid = cols[0].trim().to_string();
            let short_id: String = cid.chars().take(12).collect();
            let cpu_pct = round1(cols[2].trim_end_matches('%').parse::<f64>().unwrap_or(0.0));
            let (mem_used_mb, mem_limit_mb) = parse_slash_sizes_mb(cols[3]);
            if !short_id.is_empty() {
                stats_by_id.insert(short_id, (cpu_pct, mem_used_mb, mem_limit_mb));
            }
            stats_by_name.insert(
                cols[1].to_string(),
                (cid, cpu_pct, mem_used_mb, mem_limit_mb),
            );
        }
    }

    let mut out = Vec::new();
    let mut seen_names = HashSet::new();
    let mut next_restarts = HashMap::new();

    if let Some(raw) = ps_raw {
        for row in parse_docker_ps_rows(raw, MAX_DOCKER_CONTAINERS) {
            let (restart_count, oom_killed) = match inspect_by_id.get(&row.short_id).copied() {
                Some(info) => info,
                None => (
                    prev_restarts.get(&row.short_id).copied().unwrap_or(0),
                    false,
                ),
            };
            let status =
                normalize_docker_state(&row.state, &row.status_text, oom_killed).to_string();
            let (cpu_pct, mem_used_mb, mem_limit_mb) = stats_by_id
                .get(&row.short_id)
                .copied()
                .or_else(|| {
                    stats_by_name
                        .get(&row.name)
                        .map(|(_, c, u, l)| (*c, *u, *l))
                })
                .unwrap_or((0.0, 0.0, 0.0));
            seen_names.insert(row.name.clone());
            next_restarts.insert(row.short_id, restart_count);
            out.push(MonitorContainerDto {
                container_id: row.id,
                name: row.name,
                image: row.image,
                status,
                cpu_pct,
                mem_used_mb,
                mem_limit_mb,
                net_in_mbps: 0.0,
                net_out_mbps: 0.0,
                uptime_text: row.status_text,
                restart_count,
            });
        }
    }

    for (name, (cid, cpu_pct, mem_used_mb, mem_limit_mb)) in stats_by_name {
        if out.len() >= MAX_DOCKER_CONTAINERS {
            break;
        }
        if seen_names.contains(&name) {
            continue;
        }
        let short_id = cid.chars().take(12).collect::<String>();
        let restart_count = match inspect_by_id.get(&short_id).copied() {
            Some((restarts, _)) => restarts,
            None => prev_restarts.get(&short_id).copied().unwrap_or(0),
        };
        if !short_id.is_empty() {
            next_restarts.insert(short_id, restart_count);
        }
        out.push(MonitorContainerDto {
            container_id: cid,
            name,
            image: String::new(),
            status: "running".to_string(),
            cpu_pct,
            mem_used_mb,
            mem_limit_mb,
            net_in_mbps: 0.0,
            net_out_mbps: 0.0,
            uptime_text: "running".to_string(),
            restart_count,
        });
    }

    // Only update/prune cached restart counts when Docker actually responded;
    // a transient daemon timeout shouldn't wipe prior counts.
    if ps_raw.is_some() || stats_raw.is_some() {
        *prev_restarts = next_restarts;
    }

    out
}

fn parse_size_mb(raw: &str) -> f64 {
    let s = raw.trim();
    if let Some(n) = s.strip_suffix("GiB").or_else(|| s.strip_suffix("GB")) {
        return n.trim().parse::<f64>().unwrap_or(0.0) * 1024.0;
    }
    if let Some(n) = s.strip_suffix("MiB").or_else(|| s.strip_suffix("MB")) {
        return n.trim().parse::<f64>().unwrap_or(0.0);
    }
    if let Some(n) = s.strip_suffix("KiB").or_else(|| s.strip_suffix("KB")) {
        return n.trim().parse::<f64>().unwrap_or(0.0) / 1024.0;
    }
    0.0
}

fn parse_slash_sizes_mb(raw: &str) -> (f64, f64) {
    if let Some((a, b)) = raw.split_once('/') {
        (round1(parse_size_mb(a)), round1(parse_size_mb(b)))
    } else {
        (0.0, 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linux_proc_stat_without_double_counting_guest() {
        // user=1000 nice=50 sys=300 idle=4000 iowait=100 irq=0 softirq=20 steal=10 guest=400 guest_nice=25
        // First 8 fields sum = 5480 (guest 400 + guest_nice 25 must NOT be added again).
        let stat =
            "cpu  1000 50 300 4000 100 0 20 10 400 25\ncpu0 500 25 150 2000 50 0 10 5 200 12\n";
        assert_eq!(parse_proc_stat_cpu(stat), Some((5480, 4100)));

        let mem = "MemTotal:       16777216 kB\nMemAvailable:    8388608 kB\nSwapTotal:       2097152 kB\nSwapFree:        1048576 kB\n";
        let (tot, used, pct, swap) = parse_proc_meminfo(mem);
        assert!((tot - 16.0).abs() < 0.01);
        assert!((used - 8.0).abs() < 0.01);
        assert!((pct - 50.0).abs() < 0.01);
        assert!((swap - 50.0).abs() < 0.01);
    }

    #[test]
    fn parses_proc_diskstats_excluding_partitions_and_virtual_devices() {
        let raw = "\
   8       0 sda 100 0 1000 50 200 0 2000 80 0 10 130
   8       1 sda1 80 0 800 40 150 0 1500 60 0 8 100
   8       2 sda2 20 0 200 10 50 0 500 20 0 2 30
 259       0 nvme0n1 300 0 3000 90 400 0 4000 120 0 20 210
 259       1 nvme0n1p1 150 0 1500 45 200 0 2000 60 0 10 105
 259       2 nvme0n1p2 150 0 1500 45 200 0 2000 60 0 10 105
 254       0 vda 50 0 500 10 60 0 600 15 0 2 25
 254       1 vda1 50 0 500 10 60 0 600 15 0 2 25
 179       0 mmcblk0 20 0 250 5 30 0 350 8 0 1 13
 179       1 mmcblk0p1 20 0 250 5 30 0 350 8 0 1 13
 253       0 dm-0 200 0 2000 40 300 0 3000 60 0 10 100
   9       0 md0 200 0 2000 40 300 0 3000 60 0 10 100
   9     127 md127 200 0 2000 40 300 0 3000 60 0 10 100
   7       0 loop0 50 0 500 5 0 0 0 0 0 1 5
   1       0 ram0 10 0 100 1 10 0 100 1 0 1 2
 252       0 zram0 10 0 100 1 10 0 100 1 0 1 2
  11       0 sr0 5 0 50 1 0 0 0 0 0 0 1
   2       0 fd0 5 0 50 1 0 0 0 0 0 0 1
";
        // Heuristic fallback (no /sys/block set): only sda + nvme0n1 + vda + mmcblk0 counted.
        assert_eq!(parse_proc_diskstats(raw), (4750, 6950));

        // Explicit /sys/block set (even if sys/block contains dm-0, md0, loop0, etc.):
        let sys_block: HashSet<String> = [
            "sda", "nvme0n1", "vda", "mmcblk0", "dm-0", "md0", "md127", "loop0", "zram0", "sr0",
            "fd0",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        assert_eq!(
            parse_proc_diskstats_for_devices(raw, Some(&sys_block)),
            (4750, 6950)
        );
    }

    #[test]
    fn parses_df_posix_filters_virtual_fs_preserves_spaces_and_uses_posix_pct() {
        let df = "\
Filesystem 1024-blocks Used Available Capacity Mounted on
/dev/nvme0n1p1 104857600 94371840 5242880 95% /
/dev/sdb1 209715200 104857600 104857600 50% /Volumes/My Drive
overlay 104857600 94371840 5242880 95% /var/lib/docker/overlay2/abc/merged
squashfs 131072 131072 0 100% /snap/core22/1
/dev/loop0 131072 131072 0 100% /snap/lxd/2
iso9660 655360 655360 0 100% /mnt/cdrom
devtmpfs 8192000 0 8192000 0% /dev
udev 8192000 0 8192000 0% /dev
tmpfs 102400 100 102300 1% /run
efivarfs 128 64 64 50% /sys/firmware/efi/efivars
proc 0 0 0 0% /proc
sysfs 0 0 0 0% /sys
cgroup2 0 0 0 0% /sys/fs/cgroup
autofs 0 0 0 0% /proc/sys/fs/binfmt_misc
";
        let parts = parse_df_posix(df);
        assert_eq!(parts.len(), 2);

        // Root has 90 GiB used, 5 GiB avail (5 GiB reserved for root -> 90 / 95 = 94.7%).
        assert_eq!(parts[0].mount, "/");
        assert!((parts[0].pct - 94.7).abs() < 0.1, "got {}", parts[0].pct);

        // Mount path with spaces preserved intact.
        assert_eq!(parts[1].mount, "/Volumes/My Drive");
        assert!((parts[1].pct - 50.0).abs() < 0.1);

        let (tot, used, max_pct) = summarize_partitions(&parts);
        assert!((tot - 100.0).abs() < 0.1);
        assert!((used - 90.0).abs() < 0.1);
        assert!((max_pct - 94.7).abs() < 0.1);
    }

    #[test]
    fn parses_macos_apfs_data_volume_and_filters_system_and_simulator_mounts() {
        let df = "\
Filesystem 1024-blocks Used Available Capacity Mounted on
/dev/disk3s1s1 1948455240 13433120 217378552 6% /
devfs 254 254 0 100% /dev
/dev/disk3s6 1948455240 2097176 217378552 1% /System/Volumes/VM
/dev/disk3s4 1948455240 9455196 217378552 5% /System/Volumes/Preboot
/dev/disk3s2 1948455240 90268 217378552 1% /System/Volumes/Update
/dev/disk1s2 512000 6164 490172 2% /System/Volumes/xarts
/dev/disk1s1 512000 5964 490172 2% /System/Volumes/iSCPreboot
/dev/disk1s3 512000 4840 490172 2% /System/Volumes/Hardware
/dev/disk3s3 1948455240 1704216060 217378552 89% /System/Volumes/Data
map auto_home 0 0 0 100% /System/Volumes/Data/home
/dev/disk3s5 1948455240 1492476 217378552 1% /Volumes/Recovery
/dev/disk16s1 17815552 17288240 482056 98% /private/var/run/com.apple.security.cryptexd/mnt/com.apple.iPhoneOS.SimulatorRuntime-v24
/dev/disk20s1 17659904 17159516 455144 98% /Library/Developer/CoreSimulator/Volumes/iOS_23F77
/dev/disk26s1 8916992 8631196 257900 98% /Library/Developer/CoreSimulator/Cryptex/Images/bundle/SimRuntime
/dev/disk4s1 104857600 26214400 78643200 25% /Volumes/Backup Drive
";
        let parts = parse_df_posix(df);
        assert_eq!(parts.len(), 2, "unexpected partitions: {parts:?}");
        assert_eq!(parts[0].mount, "/System/Volumes/Data");
        assert!((parts[0].pct - 88.7).abs() < 0.1, "got {}", parts[0].pct);
        assert_eq!(parts[1].mount, "/Volumes/Backup Drive");
        assert!((parts[1].pct - 25.0).abs() < 0.1);

        let (tot, used, max_pct) = summarize_partitions(&parts);
        assert!(tot > 1800.0);
        assert!(used > 1600.0);
        assert!((max_pct - 88.7).abs() < 0.1);

        // Even if both sealed `/` and `/System/Volumes/Data` are passed directly to
        // `summarize_partitions`, `/System/Volumes/Data` is chosen as primary.
        let both = vec![
            MonitorDiskPartitionDto {
                mount: "/".to_string(),
                fs: "/dev/disk3s1s1".to_string(),
                used_gb: 12.8,
                total_gb: 1858.2,
                pct: 5.8,
            },
            parts[0].clone(),
        ];
        let (tot2, used2, pct2) = summarize_partitions(&both);
        assert!((tot2 - parts[0].total_gb).abs() < 0.1);
        assert!((used2 - parts[0].used_gb).abs() < 0.1);
        assert!((pct2 - 88.7).abs() < 0.1);
    }

    #[test]
    fn parses_ps_output_cleanly() {
        let ps = "PID USER %CPU %MEM RSS STAT COMM\n1842 postgres 28.4 31.2 2048000 R postgres\n904 oarchat 0.2 0.1 7680 S oarchat-agent\n";
        let procs = parse_ps_output(ps, 5);
        assert_eq!(procs.len(), 2);
        assert_eq!(procs[0].pid, 1842);
        assert_eq!(procs[0].user, "postgres");
    }

    #[test]
    fn merges_docker_ps_partial_inspect_and_preserves_previous_restarts() {
        let mut prev_restarts = HashMap::new();
        let ps = "\
aaa111222333\tapi\tapp:v1\trunning\tUp 2 hours
bbb222333444\tworker\tapp:v1\trestarting\tRestarting (137) 5 seconds ago
ccc333444555\tmigrate\tapp:v1\texited\tExited (0) 3 days ago
";
        let stats = "aaa111222333\tapi\t12.5%\t256MiB / 1GiB\t1MB / 2MB\n";
        let inspect = "\
aaa1112223330000\t2\tfalse
bbb2223334440000\t5\ttrue
ccc3334445550000\t0\tfalse
";
        let list =
            merge_docker_ps_and_stats(Some(ps), Some(stats), Some(inspect), &mut prev_restarts);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].name, "api");
        assert_eq!(list[0].status, "running");
        assert_eq!(list[0].restart_count, 2);
        assert_eq!(list[1].name, "worker");
        assert_eq!(list[1].status, "oomkilled");
        assert_eq!(list[1].restart_count, 5);
        assert_eq!(list[2].name, "migrate");
        assert_eq!(list[2].status, "stopped");

        // Tick 2: `docker inspect` partially fails (exited non-zero and omitted `bbb`),
        // while still returning valid stdout for `aaa` (now 3 restarts).
        // `bbb` MUST preserve its previous restart_count (5) instead of resetting to 0!
        let partial_inspect = "aaa1112223330000\t3\tfalse\n";
        let list2 = merge_docker_ps_and_stats(
            Some(ps),
            Some(stats),
            Some(partial_inspect),
            &mut prev_restarts,
        );
        assert_eq!(list2[0].restart_count, 3);
        assert_eq!(list2[1].restart_count, 5);
        assert_eq!(list2[2].restart_count, 0);

        // Tick 3: `docker inspect` fails completely (None); all previous restart counts preserved!
        let list3 = merge_docker_ps_and_stats(Some(ps), Some(stats), None, &mut prev_restarts);
        assert_eq!(list3[0].restart_count, 3);
        assert_eq!(list3[1].restart_count, 5);
        assert_eq!(list3[2].restart_count, 0);
    }

    #[test]
    fn caps_docker_containers_consistently_at_max_limit() {
        let mut ps = String::new();
        let mut stats = String::new();
        for idx in 0..80 {
            let id = format!("{idx:012x}");
            ps.push_str(&format!("{id}\tctr-{idx}\timg:v1\trunning\tUp 1 hour\n"));
            stats.push_str(&format!("{id}\tctr-{idx}\t1.0%\t10MiB / 1GiB\t0B / 0B\n"));
        }
        let rows = parse_docker_ps_rows(&ps, MAX_DOCKER_CONTAINERS);
        assert_eq!(rows.len(), MAX_DOCKER_CONTAINERS);

        let mut prev_restarts = HashMap::new();
        let merged = merge_docker_ps_and_stats(Some(&ps), Some(&stats), None, &mut prev_restarts);
        assert_eq!(merged.len(), MAX_DOCKER_CONTAINERS);
        assert_eq!(prev_restarts.len(), MAX_DOCKER_CONTAINERS);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_cmd_times_out_and_allow_partial_keeps_stdout_on_nonzero() {
        let start = Instant::now();
        let res = run_cmd_with_timeout("sleep", &["10"], Duration::from_millis(80), false).await;
        assert!(res.is_none());
        assert!(start.elapsed() < Duration::from_secs(2));

        // Partial output on non-zero exit: disallowed returns None, allowed returns stdout.
        let strict = run_cmd_with_timeout(
            "sh",
            &["-c", "printf 'aaa111222333\\t4\\tfalse\\n'; exit 1"],
            Duration::from_secs(2),
            false,
        )
        .await;
        assert!(strict.is_none());

        let partial = run_cmd_with_timeout(
            "sh",
            &["-c", "printf 'aaa111222333\\t4\\tfalse\\n'; exit 1"],
            Duration::from_secs(2),
            true,
        )
        .await;
        assert_eq!(partial.as_deref(), Some("aaa111222333\t4\tfalse"));
    }

    #[test]
    fn detect_primary_ip_via_rejects_unreachable_or_invalid_probe() {
        // Invalid probe address must return None, never Some("0.0.0.0").
        assert_eq!(detect_primary_ip_via("0.0.0.0:0", "invalid:addr"), None);
    }
}
