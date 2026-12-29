//! Lightweight cross-platform telemetry collector for `oarchat-agent`.
//! Reads `/proc` natively on Linux, `sysctl`/`vm_stat` on macOS, and optional `docker stats`
//! without pulling heavy C dependencies or listening on any network port.

use oarchat_protocol::{
    MonitorAgentIngestRequest, MonitorContainerDto, MonitorDiskPartitionDto, MonitorProcessDto,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::process::Command;

pub const AGENT_VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));

const CMD_TIMEOUT: Duration = Duration::from_secs(4);
const WARMUP_WINDOW: Duration = Duration::from_millis(250);
const MAX_DOCKER_CONTAINERS: usize = 64;
#[cfg(unix)]
const MAX_DOCKER_CONCURRENCY: usize = 8;
#[cfg(unix)]
const DOCKER_SAMPLE_BUDGET: Duration = Duration::from_secs(5);

fn detect_default_host_root() -> Option<PathBuf> {
    if let Ok(env_root) = std::env::var("OARCHAT_HOST_ROOT") {
        let trimmed = env_root.trim();
        if !trimmed.is_empty() && trimmed != "/" {
            return Some(PathBuf::from(trimmed));
        }
        if trimmed == "/" {
            return None;
        }
    }
    let default_host_proc = Path::new("/host/proc/stat");
    default_host_proc.exists().then(|| PathBuf::from("/host"))
}

#[derive(Default)]
pub struct HostCollector {
    host_root: Option<PathBuf>,
    prev_cpu: Option<(u64, u64)>,
    prev_proc_cpu: Option<(u64, HashMap<u32, u64>)>,
    prev_net: Option<(Instant, u64, u64)>,
    prev_disk: Option<(Instant, u64, u64)>,
    prev_container_restarts: HashMap<String, u32>,
    prev_container_net: HashMap<String, (Instant, u64, u64)>,
    #[cfg(unix)]
    prev_container_cpu: HashMap<String, (u64, u64)>,
}

impl HostCollector {
    #[allow(dead_code)]
    pub fn new() -> Self {
        Self::with_host_root(None)
    }

    pub fn with_host_root(explicit_root: Option<PathBuf>) -> Self {
        let host_root = explicit_root
            .filter(|p| p != Path::new("/") && !p.as_os_str().is_empty())
            .or_else(detect_default_host_root);
        let mut collector = Self {
            host_root,
            ..Self::default()
        };
        collector.seed_baselines();
        collector
    }

    fn host_path(&self, abs_path: &str) -> PathBuf {
        match self.host_root.as_deref() {
            Some(root) => root.join(abs_path.trim_start_matches('/')),
            None => PathBuf::from(abs_path),
        }
    }

    fn host_root_str(&self) -> Option<&str> {
        self.host_root.as_deref().and_then(Path::to_str)
    }

    fn seed_baselines(&mut self) -> bool {
        let mut seeded = false;
        let proc_stat_path = self.host_path("/proc/stat");
        if let Ok(raw) = std::fs::read_to_string(&proc_stat_path)
            && let Some((total, idle)) = parse_proc_stat_cpu(&raw)
        {
            self.prev_cpu = Some((total, idle));
            let proc_ticks = read_all_proc_pid_ticks(&self.host_path("/proc"));
            if !proc_ticks.is_empty() {
                self.prev_proc_cpu = Some((total, proc_ticks));
            }
            seeded = true;
        }
        let proc_net_path = self.host_path("/proc/net/dev");
        if let Ok(raw) = std::fs::read_to_string(&proc_net_path) {
            let sys_excluded = read_virtual_sys_net_ifaces(&self.host_path("/sys/class/net"));
            let (rx, tx) = parse_proc_net_dev_filtered(&raw, sys_excluded.as_ref());
            self.prev_net = Some((Instant::now(), rx, tx));
            seeded = true;
        }
        let proc_disk_path = self.host_path("/proc/diskstats");
        if let Ok(raw) = std::fs::read_to_string(&proc_disk_path) {
            let allowed = read_sys_block_devices_at(&self.host_path("/sys/block"));
            let (rd, wr) = parse_proc_diskstats_for_devices(&raw, allowed.as_ref());
            self.prev_disk = Some((Instant::now(), rd, wr));
            seeded = true;
        }
        seeded
    }

    /// Seeds Linux `/proc` delta counters and (when `include_docker` is enabled) Unix Docker
    /// CPU/net baselines if not already seeded, then waits a brief delta window so the first
    /// `collect()` sample reports real non-zero rates instead of `0.0`.
    pub async fn warmup(&mut self, include_docker: bool) {
        let proc_seeded = self.prev_cpu.is_some()
            || self.prev_net.is_some()
            || self.prev_disk.is_some()
            || self.seed_baselines();
        #[cfg(unix)]
        let docker_seeded = if include_docker {
            if let Some(sock_path) = self.find_docker_unix_socket() {
                let _ = self.sample_docker_via_unix_socket(&sock_path).await;
            }
            !self.prev_container_cpu.is_empty() || !self.prev_container_net.is_empty()
        } else {
            false
        };
        #[cfg(not(unix))]
        let docker_seeded = {
            let _ = include_docker;
            false
        };
        if proc_seeded || docker_seeded {
            tokio::time::sleep(WARMUP_WINDOW).await;
        }
    }

    pub async fn collect(
        &mut self,
        include_docker: bool,
        report_interval_secs: u32,
    ) -> MonitorAgentIngestRequest {
        let hostname = read_hostname(&self.host_path("/etc/hostname")).await;
        let os_name = read_os_name(&self.host_path("/etc/os-release")).await;
        let (cpu_model, vcpu_count) = read_cpu_info(&self.host_path("/proc/cpuinfo")).await;
        let (cpu_pct, mut processes) = self.sample_cpu_and_top_processes(12, vcpu_count).await;
        processes.truncate(10);
        let (ram_total_gb, ram_used_gb, ram_pct, swap_pct) =
            sample_memory(&self.host_path("/proc/meminfo")).await;
        let (load_1, load_5, load_15) = sample_load_avg(&self.host_path("/proc/loadavg")).await;
        let uptime_secs = sample_uptime_secs(&self.host_path("/proc/uptime"));
        let temp_c = sample_temperature_c(
            &self.host_path("/sys/class/hwmon"),
            &self.host_path("/sys/class/thermal"),
        );
        let (net_in_mbps, net_out_mbps) = self.sample_net_mbps();
        let (disk_read_mbps, disk_write_mbps) = self.sample_disk_io_mbps();
        let (disk_total_gb_opt, disk_used_gb, disk_pct, partitions) =
            match sample_disk_partitions(self.host_root_str()).await {
                Some(parts) => {
                    let (tot, used, pct) = summarize_partitions(&parts);
                    (Some(round1(tot)), round1(used), round1(pct), parts)
                }
                None => (None, 0.0, 0.0, Vec::new()),
            };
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
            disk_total_gb: disk_total_gb_opt,
            cpu_pct: round1(cpu_pct),
            ram_pct: round1(ram_pct),
            ram_used_gb: round1(ram_used_gb),
            swap_pct: round1(swap_pct),
            disk_pct,
            disk_used_gb,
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

    async fn sample_cpu_and_top_processes(
        &mut self,
        limit: usize,
        vcpu_count: u32,
    ) -> (f64, Vec<MonitorProcessDto>) {
        let proc_stat_path = self.host_path("/proc/stat");
        if let Ok(raw) = std::fs::read_to_string(&proc_stat_path)
            && let Some((total, idle)) = parse_proc_stat_cpu(&raw)
        {
            let cpu_pct = if let Some((pt, pi)) = self.prev_cpu {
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

            let ps_raw = run_cmd("ps", &["-Ao", "pid,user,pcpu,pmem,rss,state,comm"]).await;
            let mut rows = ps_raw
                .as_deref()
                .map(parse_ps_output_unsorted)
                .unwrap_or_default();

            let proc_dir = self.host_path("/proc");
            let dt_proc = self
                .prev_proc_cpu
                .as_ref()
                .map(|(pt, _)| total.saturating_sub(*pt))
                .unwrap_or(0);
            let mut next_ticks = HashMap::with_capacity(rows.len());
            let cores_f = f64::from(vcpu_count.max(1));

            for row in &mut rows {
                let stat_path = proc_dir.join(row.pid.to_string()).join("stat");
                if let Ok(stat_raw) = std::fs::read_to_string(&stat_path)
                    && let Some(ticks) = parse_proc_pid_stat_ticks(&stat_raw)
                {
                    next_ticks.insert(row.pid, ticks);
                    if dt_proc > 0
                        && let Some((_, prev_map)) = self.prev_proc_cpu.as_ref()
                        && let Some(&prev_t) = prev_map.get(&row.pid)
                    {
                        let d_ticks = ticks.saturating_sub(prev_t);
                        let realtime_pct = (d_ticks as f64 / dt_proc as f64) * cores_f * 100.0;
                        row.cpu_pct = round1(realtime_pct.clamp(0.0, cores_f * 100.0));
                    }
                }
            }
            if !next_ticks.is_empty() {
                self.prev_proc_cpu = Some((total, next_ticks));
            }
            rows.sort_by(|a, b| {
                b.cpu_pct
                    .partial_cmp(&a.cpu_pct)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            rows.truncate(limit);
            return (cpu_pct.clamp(0.0, 100.0), rows);
        }

        let processes = sample_top_processes_fallback(limit).await;
        // macOS / fallback: estimate from top process CPU divided by logical cores.
        let cores = f64::from(vcpu_count.max(1));
        let sum: f64 = processes.iter().map(|p| p.cpu_pct).sum();
        ((sum / cores).clamp(0.0, 100.0), processes)
    }

    fn sample_net_mbps(&mut self) -> (f64, f64) {
        let proc_net_path = self.host_path("/proc/net/dev");
        let Ok(raw) = std::fs::read_to_string(&proc_net_path) else {
            return (0.0, 0.0);
        };
        let sys_excluded = read_virtual_sys_net_ifaces(&self.host_path("/sys/class/net"));
        let (rx, tx) = parse_proc_net_dev_filtered(&raw, sys_excluded.as_ref());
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
        let proc_disk_path = self.host_path("/proc/diskstats");
        let Ok(raw) = std::fs::read_to_string(&proc_disk_path) else {
            return (0.0, 0.0);
        };
        let allowed = read_sys_block_devices_at(&self.host_path("/sys/block"));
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
        #[cfg(unix)]
        if let Some(sock_path) = self.find_docker_unix_socket()
            && let Some(list) = self.sample_docker_via_unix_socket(&sock_path).await
        {
            return list;
        }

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
        let inspect_fut = async {
            if !ids.is_empty() {
                let mut args = vec![
                    "inspect",
                    "--format",
                    "{{.Id}}\t{{.RestartCount}}\t{{.State.OOMKilled}}",
                ];
                args.extend(ids.iter().copied());
                run_cmd_allow_partial("docker", &args).await
            } else {
                None
            }
        };
        let stats_fut = async {
            if ps_raw.is_some() && ps_rows.is_empty() {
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
            }
        };
        let (inspect_raw, stats_raw) = tokio::join!(inspect_fut, stats_fut);
        merge_docker_ps_and_stats_with_net(
            ps_raw.as_deref(),
            stats_raw.as_deref(),
            inspect_raw.as_deref(),
            &mut self.prev_container_restarts,
            &mut self.prev_container_net,
            Instant::now(),
        )
    }

    #[cfg(unix)]
    fn find_docker_unix_socket(&self) -> Option<PathBuf> {
        if let Ok(dh) = std::env::var("DOCKER_HOST")
            && let Some(rest) = dh.trim().strip_prefix("unix://")
        {
            let p = PathBuf::from(rest);
            if p.exists() {
                return Some(p);
            }
        }
        let direct = PathBuf::from("/var/run/docker.sock");
        if direct.exists() {
            return Some(direct);
        }
        let hosted = self.host_path("/var/run/docker.sock");
        if hosted.exists() {
            return Some(hosted);
        }
        None
    }

    #[cfg(unix)]
    async fn sample_docker_via_unix_socket(
        &mut self,
        sock_path: &Path,
    ) -> Option<Vec<MonitorContainerDto>> {
        self.sample_docker_via_unix_socket_with_budget(sock_path, DOCKER_SAMPLE_BUDGET)
            .await
    }

    #[cfg(unix)]
    async fn sample_docker_via_unix_socket_with_budget(
        &mut self,
        sock_path: &Path,
        budget: Duration,
    ) -> Option<Vec<MonitorContainerDto>> {
        let deadline = Instant::now() + budget;
        let list_timeout = CMD_TIMEOUT.min(budget);
        let list_val =
            docker_unix_get_json_with_timeout(sock_path, "/containers/json?all=1", list_timeout)
                .await?;
        let arr = list_val.as_array()?;
        if arr.is_empty() {
            self.prev_container_restarts.clear();
            self.prev_container_net.clear();
            self.prev_container_cpu.clear();
            return Some(Vec::new());
        }

        struct UnixContainerMeta {
            full_id: String,
            short_id: String,
            name: String,
            image: String,
            state_raw: String,
            status_txt: String,
            is_running: bool,
        }

        let mut metas = Vec::with_capacity(arr.len().min(MAX_DOCKER_CONTAINERS));
        for item in arr.iter().take(MAX_DOCKER_CONTAINERS) {
            let full_id = item.get("Id").and_then(|v| v.as_str()).unwrap_or("").trim();
            if full_id.is_empty() {
                continue;
            }
            let short_id: String = full_id.chars().take(12).collect();
            let name = item
                .get("Names")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_str())
                .map(|s| s.trim_start_matches('/').to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| short_id.clone());
            let image = item
                .get("Image")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let state_raw = item
                .get("State")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let status_txt = item
                .get("Status")
                .and_then(|v| v.as_str())
                .unwrap_or(state_raw.as_str())
                .to_string();
            let is_running = state_raw.eq_ignore_ascii_case("running")
                || status_txt.to_ascii_lowercase().starts_with("up ");
            metas.push(UnixContainerMeta {
                full_id: full_id.to_string(),
                short_id,
                name,
                image,
                state_raw,
                status_txt,
                is_running,
            });
        }

        type ContainerSample = (
            Option<serde_json::Value>,
            Option<serde_json::Value>,
            Instant,
        );
        let mut fetched: Vec<Option<ContainerSample>> = vec![None; metas.len()];

        let mut join_set = tokio::task::JoinSet::new();
        let mut next_idx = 0usize;

        let spawn_batch = |join_set: &mut tokio::task::JoinSet<_>,
                           next_idx: &mut usize,
                           metas: &[UnixContainerMeta],
                           sock_path: &Path,
                           deadline: Instant| {
            while *next_idx < metas.len() && join_set.len() < MAX_DOCKER_CONCURRENCY {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let idx = *next_idx;
                *next_idx += 1;
                let sock = sock_path.to_path_buf();
                let full_id = metas[idx].full_id.clone();
                let is_running = metas[idx].is_running;
                let req_timeout = CMD_TIMEOUT.min(remaining);
                join_set.spawn(async move {
                    let inspect_path = format!("/containers/{full_id}/json");
                    let stats_path =
                        format!("/containers/{full_id}/stats?stream=false&one-shot=true");
                    let (inspect_opt, stats_opt) = if is_running {
                        tokio::join!(
                            docker_unix_get_json_with_timeout(&sock, &inspect_path, req_timeout),
                            docker_unix_get_json_with_timeout(&sock, &stats_path, req_timeout),
                        )
                    } else {
                        (
                            docker_unix_get_json_with_timeout(&sock, &inspect_path, req_timeout)
                                .await,
                            None,
                        )
                    };
                    (idx, inspect_opt, stats_opt, Instant::now())
                });
            }
        };

        spawn_batch(&mut join_set, &mut next_idx, &metas, sock_path, deadline);
        while !join_set.is_empty() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                join_set.abort_all();
                break;
            }
            match tokio::time::timeout(remaining, join_set.join_next()).await {
                Ok(Some(Ok((idx, inspect_opt, stats_opt, sampled_at)))) => {
                    fetched[idx] = Some((inspect_opt, stats_opt, sampled_at));
                    spawn_batch(&mut join_set, &mut next_idx, &metas, sock_path, deadline);
                }
                Ok(Some(Err(_))) => {
                    spawn_batch(&mut join_set, &mut next_idx, &metas, sock_path, deadline);
                }
                Ok(None) => break,
                Err(_) => {
                    join_set.abort_all();
                    break;
                }
            }
        }

        let fallback_now = Instant::now();
        let mut out = Vec::with_capacity(metas.len());
        let mut next_restarts = HashMap::new();
        let mut next_net = HashMap::new();
        let mut next_cpu = HashMap::new();

        for (meta, sample_opt) in metas.into_iter().zip(fetched) {
            let (inspect_opt, stats_opt, sampled_at) =
                sample_opt.unwrap_or((None, None, fallback_now));

            let (restart_count, oom_killed) = if let Some(ins) = inspect_opt {
                let rc = ins
                    .get("RestartCount")
                    .and_then(|v| v.as_u64())
                    .map(|n| n.min(u64::from(u32::MAX)) as u32)
                    .unwrap_or_else(|| {
                        self.prev_container_restarts
                            .get(&meta.short_id)
                            .copied()
                            .unwrap_or(0)
                    });
                let oom = ins
                    .get("State")
                    .and_then(|s| s.get("OOMKilled"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                (rc, oom)
            } else {
                (
                    self.prev_container_restarts
                        .get(&meta.short_id)
                        .copied()
                        .unwrap_or(0),
                    false,
                )
            };
            next_restarts.insert(meta.short_id.clone(), restart_count);

            let mut cpu_pct = 0.0;
            let mut mem_used_mb = 0.0;
            let mut mem_limit_mb = 0.0;
            let mut net_in_mbps = 0.0;
            let mut net_out_mbps = 0.0;

            if let Some(st) = stats_opt {
                if let Some(mem) = st.get("memory_stats") {
                    let usage = mem.get("usage").and_then(|v| v.as_u64()).unwrap_or(0);
                    let inactive_file = mem
                        .get("stats")
                        .and_then(|s| {
                            s.get("inactive_file")
                                .or_else(|| s.get("total_inactive_file"))
                        })
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let working_set = usage.saturating_sub(inactive_file);
                    let limit = mem.get("limit").and_then(|v| v.as_u64()).unwrap_or(0);
                    mem_used_mb = round1(working_set as f64 / 1_048_576.0);
                    mem_limit_mb = round1(limit as f64 / 1_048_576.0);
                }

                let (computed_cpu, next_cpu_sample) = compute_docker_stats_cpu_pct(
                    &st,
                    self.prev_container_cpu.get(&meta.short_id).copied(),
                );
                cpu_pct = computed_cpu;
                if let Some(sample) = next_cpu_sample {
                    next_cpu.insert(meta.short_id.clone(), sample);
                }

                if let Some(nets) = st.get("networks").and_then(|v| v.as_object()) {
                    let mut rx_bytes = 0u64;
                    let mut tx_bytes = 0u64;
                    for (_iface, obj) in nets {
                        rx_bytes = rx_bytes.saturating_add(
                            obj.get("rx_bytes").and_then(|v| v.as_u64()).unwrap_or(0),
                        );
                        tx_bytes = tx_bytes.saturating_add(
                            obj.get("tx_bytes").and_then(|v| v.as_u64()).unwrap_or(0),
                        );
                    }
                    let (in_m, out_m) = compute_container_net_rate(
                        self.prev_container_net.get(&meta.short_id).copied(),
                        sampled_at,
                        rx_bytes,
                        tx_bytes,
                    );
                    net_in_mbps = in_m;
                    net_out_mbps = out_m;
                    next_net.insert(meta.short_id.clone(), (sampled_at, rx_bytes, tx_bytes));
                }
            } else if meta.is_running {
                if let Some(&prev) = self.prev_container_cpu.get(&meta.short_id) {
                    next_cpu.insert(meta.short_id.clone(), prev);
                }
                if let Some(&prev) = self.prev_container_net.get(&meta.short_id) {
                    next_net.insert(meta.short_id.clone(), prev);
                }
            }

            let status =
                normalize_docker_state(&meta.state_raw, &meta.status_txt, oom_killed).to_string();
            out.push(MonitorContainerDto {
                container_id: meta.short_id,
                name: meta.name,
                image: meta.image,
                status,
                cpu_pct,
                mem_used_mb,
                mem_limit_mb,
                net_in_mbps,
                net_out_mbps,
                uptime_text: meta.status_txt,
                restart_count,
            });
        }

        self.prev_container_restarts = next_restarts;
        self.prev_container_net = next_net;
        self.prev_container_cpu = next_cpu;
        Some(out)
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
        .env("LC_ALL", "C")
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

async fn read_hostname(hostname_path: &Path) -> String {
    if let Ok(raw) = std::fs::read_to_string(hostname_path) {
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

async fn read_os_name(os_release_path: &Path) -> String {
    if let Ok(raw) = std::fs::read_to_string(os_release_path) {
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

async fn read_cpu_info(cpuinfo_path: &Path) -> (String, u32) {
    let mut cores = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);
    if let Ok(raw) = std::fs::read_to_string(cpuinfo_path) {
        let proc_count = raw
            .lines()
            .filter(|l| l.starts_with("processor\t") || l.starts_with("processor "))
            .count() as u32;
        if proc_count > 0 {
            cores = proc_count;
        }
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
    let mut mem_avail_kb: Option<u64> = None;
    let mut mem_free_kb = 0u64;
    let mut buffers_kb = 0u64;
    let mut cached_kb = 0u64;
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
            "MemAvailable:" => mem_avail_kb = Some(val),
            "MemFree:" => mem_free_kb = val,
            "Buffers:" => buffers_kb = val,
            "Cached:" => cached_kb = val,
            "SwapTotal:" => swap_total_kb = val,
            "SwapFree:" => swap_free_kb = val,
            _ => {}
        }
    }
    let avail_kb = mem_avail_kb.unwrap_or_else(|| {
        mem_free_kb
            .saturating_add(buffers_kb)
            .saturating_add(cached_kb)
            .min(mem_total_kb)
    });
    let total_gb = mem_total_kb as f64 / 1_048_576.0;
    let used_kb = mem_total_kb.saturating_sub(avail_kb);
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

async fn sample_memory(meminfo_path: &Path) -> (f64, f64, f64, f64) {
    if let Ok(raw) = std::fs::read_to_string(meminfo_path) {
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

async fn sample_load_avg(loadavg_path: &Path) -> (f64, f64, f64) {
    if let Ok(raw) = std::fs::read_to_string(loadavg_path) {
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

fn sample_uptime_secs(uptime_path: &Path) -> u64 {
    if let Ok(raw) = std::fs::read_to_string(uptime_path)
        && let Some(first) = raw.split_whitespace().next()
        && let Ok(secs) = first.parse::<f64>()
    {
        return secs.max(0.0) as u64;
    }
    0
}

fn parse_sysfs_temp_c(raw: &str) -> Option<f64> {
    let milli = raw.trim().parse::<f64>().ok()?;
    let c = if milli > 200.0 { milli / 1000.0 } else { milli };
    (c.is_finite() && c > 0.0 && c < 130.0).then_some(c)
}

pub fn pick_best_temperature_c(candidates: &[(&str, Option<&str>, f64)]) -> Option<f64> {
    let score = |driver: &str, label: Option<&str>| -> u8 {
        let d = driver.trim().to_ascii_lowercase();
        let l = label.unwrap_or("").trim().to_ascii_lowercase();
        let is_cpu_hwmon = matches!(
            d.as_str(),
            "coretemp"
                | "k10temp"
                | "zenpower"
                | "cpu_thermal"
                | "soc_thermal"
                | "asahi_soc_temp"
                | "arm_scmi"
        ) || d.contains("cpu")
            || d.contains("pkg_temp");
        if is_cpu_hwmon {
            if l.contains("package")
                || l.contains("tctl")
                || l.contains("tdie")
                || l.contains("cpu")
            {
                return 4;
            }
            return 3;
        }
        if d == "acpitz" || d.starts_with("pch_") {
            return 1;
        }
        2
    };

    candidates
        .iter()
        .filter(|(_, _, c)| c.is_finite() && *c > 0.0 && *c < 130.0)
        .max_by(|(d1, l1, c1), (d2, l2, c2)| {
            score(d1, *l1)
                .cmp(&score(d2, *l2))
                .then_with(|| c1.partial_cmp(c2).unwrap_or(std::cmp::Ordering::Equal))
        })
        .map(|(_, _, c)| *c)
}

fn sample_temperature_c(hwmon_dir: &Path, thermal_dir: &Path) -> Option<f64> {
    let mut owned: Vec<(String, Option<String>, f64)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(hwmon_dir) {
        for entry in entries.flatten().take(16) {
            let dir = entry.path();
            let driver = std::fs::read_to_string(dir.join("name"))
                .ok()
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            for idx in 1..=8 {
                let input_path = dir.join(format!("temp{idx}_input"));
                let Ok(raw) = std::fs::read_to_string(&input_path) else {
                    continue;
                };
                if let Some(c) = parse_sysfs_temp_c(&raw) {
                    let label = std::fs::read_to_string(dir.join(format!("temp{idx}_label")))
                        .ok()
                        .map(|s| s.trim().to_string());
                    owned.push((driver.clone(), label, c));
                }
            }
        }
    }
    for idx in 0..12 {
        let zone_dir = thermal_dir.join(format!("thermal_zone{idx}"));
        if let Ok(raw) = std::fs::read_to_string(zone_dir.join("temp"))
            && let Some(c) = parse_sysfs_temp_c(&raw)
        {
            let zone_type = std::fs::read_to_string(zone_dir.join("type"))
                .ok()
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            owned.push((zone_type, None, c));
        }
    }
    let refs: Vec<(&str, Option<&str>, f64)> = owned
        .iter()
        .map(|(d, l, c)| (d.as_str(), l.as_deref(), *c))
        .collect();
    pick_best_temperature_c(&refs)
}

pub fn is_virtual_net_iface(iface: &str) -> bool {
    let name = iface.trim();
    name == "lo"
        || name.starts_with("veth")
        || name.starts_with("docker")
        || name.starts_with("br-")
        || name.starts_with("cni")
        || name.starts_with("cali")
        || name.starts_with("flannel")
        || name.starts_with("cilium")
        || name.starts_with("kube-ipvs")
        || name.starts_with("virbr")
        || name.starts_with("lxcbr")
        || name.starts_with("podman")
        || name.starts_with("vnet")
        || name.starts_with("tun")
        || name.starts_with("tap")
        || name.starts_with("wg")
        || name.starts_with("tailscale")
        || name.starts_with("utun")
        || name.starts_with("bond")
        || name.starts_with("dummy")
        || name.starts_with("ifb")
        || name.starts_with("sit")
        || name.starts_with("ip6tnl")
        || name.starts_with("gre")
}

fn read_virtual_sys_net_ifaces(sys_net_dir: &Path) -> Option<HashSet<String>> {
    let entries = std::fs::read_dir(sys_net_dir).ok()?;
    let mut excluded = HashSet::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let p = entry.path();
        // Exclude Linux software bridges (`br0`, `br-<id>`) and bonding/team masters (`bond0`)
        // so traffic on underlying physical NICs is never double-counted 2x.
        if p.join("bridge").exists() || p.join("bonding").exists() {
            excluded.insert(name);
        }
    }
    (!excluded.is_empty()).then_some(excluded)
}

pub fn parse_proc_net_dev_filtered(
    raw: &str,
    extra_excluded: Option<&HashSet<String>>,
) -> (u64, u64) {
    let mut rx_sum = 0u64;
    let mut tx_sum = 0u64;
    for line in raw.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface.trim();
        if is_virtual_net_iface(iface) || extra_excluded.is_some_and(|set| set.contains(iface)) {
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

#[allow(dead_code)]
pub fn parse_proc_net_dev(raw: &str) -> (u64, u64) {
    parse_proc_net_dev_filtered(raw, None)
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

fn read_sys_block_devices_at(sys_block_dir: &Path) -> Option<HashSet<String>> {
    let entries = std::fs::read_dir(sys_block_dir).ok()?;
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

#[cfg_attr(not(test), allow(dead_code))]
pub fn parse_df_posix(raw: &str) -> Vec<MonitorDiskPartitionDto> {
    parse_df_posix_with_host_root(raw, None)
}

pub fn parse_df_posix_with_host_root(
    raw: &str,
    host_root: Option<&str>,
) -> Vec<MonitorDiskPartitionDto> {
    let normalized_prefix = host_root
        .map(|s| s.trim().trim_end_matches('/'))
        .filter(|s| !s.is_empty());
    let has_host_prefixed_mounts = normalized_prefix.is_some_and(|prefix| {
        raw.lines().skip(1).any(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 6 {
                return false;
            }
            let m = parts[5..].join(" ");
            m == prefix
                || m.strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    });

    let mut out = Vec::new();
    let mut seen_mounts = HashSet::new();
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
        let raw_mount = parts[5..].join(" ");
        let mount = if has_host_prefixed_mounts && let Some(prefix) = normalized_prefix {
            if raw_mount == prefix {
                "/".to_string()
            } else if let Some(rest) = raw_mount
                .strip_prefix(prefix)
                .filter(|r| r.starts_with('/'))
            {
                rest.to_string()
            } else {
                continue;
            }
        } else {
            raw_mount
        };
        if mount.is_empty() || is_excluded_mount(&mount) || !seen_mounts.insert(mount.clone()) {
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

async fn sample_disk_partitions(host_root: Option<&str>) -> Option<Vec<MonitorDiskPartitionDto>> {
    // Prefer local filesystems (`-l`) first so a stale/hung NFS or FUSE mount cannot
    // stall `df` past `CMD_TIMEOUT` and blank out local disk monitoring. Allow partial
    // stdout on non-zero exit so a single unreadable FUSE/gvfs mount (EACCES) does not
    // wipe out all valid partition telemetry.
    let raw = match run_cmd_allow_partial("df", &["-kPl"]).await {
        Some(s) => s,
        None => run_cmd_allow_partial("df", &["-kP"]).await?,
    };
    let parts = parse_df_posix_with_host_root(&raw, host_root);
    (!parts.is_empty()).then_some(parts)
}

pub fn summarize_partitions(parts: &[MonitorDiskPartitionDto]) -> (f64, f64, f64) {
    let mount_rank = |m: &str| -> u8 {
        match m {
            "/System/Volumes/Data" => 2,
            "/" => 1,
            _ => 0,
        }
    };
    let chosen = parts.iter().max_by(|a, b| {
        let diff = (a.pct - b.pct).abs();
        if diff >= 0.05 {
            a.pct
                .partial_cmp(&b.pct)
                .unwrap_or(std::cmp::Ordering::Equal)
        } else {
            mount_rank(&a.mount)
                .cmp(&mount_rank(&b.mount))
                .then_with(|| {
                    a.total_gb
                        .partial_cmp(&b.total_gb)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        }
    });
    if let Some(p) = chosen {
        return (p.total_gb, p.used_gb, p.pct);
    }
    (0.0, 0.0, 0.0)
}

pub fn parse_proc_pid_stat_ticks(raw: &str) -> Option<u64> {
    let (_, after_comm) = raw.rsplit_once(')')?;
    let fields: Vec<&str> = after_comm.split_whitespace().collect();
    // Fields after `(comm)`: [0]=state, [11]=utime (field 14), [12]=stime (field 15).
    let utime = fields.get(11)?.parse::<u64>().ok()?;
    let stime = fields.get(12)?.parse::<u64>().ok()?;
    Some(utime.saturating_add(stime))
}

fn read_all_proc_pid_ticks(proc_dir: &Path) -> HashMap<u32, u64> {
    let Ok(entries) = std::fs::read_dir(proc_dir) else {
        return HashMap::new();
    };
    let mut map = HashMap::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        if let Ok(raw) = std::fs::read_to_string(entry.path().join("stat"))
            && let Some(ticks) = parse_proc_pid_stat_ticks(&raw)
        {
            map.insert(pid, ticks);
        }
    }
    map
}

fn parse_ps_output_unsorted(raw: &str) -> Vec<MonitorProcessDto> {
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
    rows
}

pub fn parse_ps_output(raw: &str, limit: usize) -> Vec<MonitorProcessDto> {
    let mut rows = parse_ps_output_unsorted(raw);
    rows.sort_by(|a, b| {
        b.cpu_pct
            .partial_cmp(&a.cpu_pct)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    rows.truncate(limit);
    rows
}

async fn sample_top_processes_fallback(limit: usize) -> Vec<MonitorProcessDto> {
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

fn compute_container_net_rate(
    prev: Option<(Instant, u64, u64)>,
    now: Instant,
    rx_bytes: u64,
    tx_bytes: u64,
) -> (f64, f64) {
    let Some((prev_t, prev_rx, prev_tx)) = prev else {
        return (0.0, 0.0);
    };
    let dt = now.duration_since(prev_t).as_secs_f64();
    if dt <= 0.1 {
        return (0.0, 0.0);
    }
    let rx_mbps = (rx_bytes.saturating_sub(prev_rx) as f64 * 8.0) / (dt * 1_000_000.0);
    let tx_mbps = (tx_bytes.saturating_sub(prev_tx) as f64 * 8.0) / (dt * 1_000_000.0);
    (round2(rx_mbps), round2(tx_mbps))
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn merge_docker_ps_and_stats(
    ps_raw: Option<&str>,
    stats_raw: Option<&str>,
    inspect_raw: Option<&str>,
    prev_restarts: &mut HashMap<String, u32>,
) -> Vec<MonitorContainerDto> {
    let mut dummy_net = HashMap::new();
    merge_docker_ps_and_stats_with_net(
        ps_raw,
        stats_raw,
        inspect_raw,
        prev_restarts,
        &mut dummy_net,
        Instant::now(),
    )
}

pub fn merge_docker_ps_and_stats_with_net(
    ps_raw: Option<&str>,
    stats_raw: Option<&str>,
    inspect_raw: Option<&str>,
    prev_restarts: &mut HashMap<String, u32>,
    prev_net: &mut HashMap<String, (Instant, u64, u64)>,
    now: Instant,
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

    type StatsEntry = (String, f64, f64, f64, u64, u64);
    let mut stats_by_name: HashMap<String, StatsEntry> = HashMap::new();
    let mut stats_by_id: HashMap<String, (f64, f64, f64, u64, u64)> = HashMap::new();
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
            let (rx_bytes, tx_bytes) = parse_slash_sizes_bytes(cols[4]);
            if !short_id.is_empty() {
                stats_by_id.insert(
                    short_id,
                    (cpu_pct, mem_used_mb, mem_limit_mb, rx_bytes, tx_bytes),
                );
            }
            stats_by_name.insert(
                cols[1].to_string(),
                (cid, cpu_pct, mem_used_mb, mem_limit_mb, rx_bytes, tx_bytes),
            );
        }
    }

    let mut out = Vec::new();
    let mut seen_names = HashSet::new();
    let mut next_restarts = HashMap::new();
    let mut next_net = HashMap::new();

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
            let stats_hit = stats_by_id.get(&row.short_id).copied().or_else(|| {
                stats_by_name
                    .get(&row.name)
                    .map(|(_, c, u, l, rx, tx)| (*c, *u, *l, *rx, *tx))
            });
            let (cpu_pct, mem_used_mb, mem_limit_mb, net_in_mbps, net_out_mbps) =
                if let Some((c, u, l, rx, tx)) = stats_hit {
                    let net_key = if !row.short_id.is_empty() {
                        row.short_id.clone()
                    } else {
                        row.name.clone()
                    };
                    let (in_m, out_m) =
                        compute_container_net_rate(prev_net.get(&net_key).copied(), now, rx, tx);
                    next_net.insert(net_key, (now, rx, tx));
                    (c, u, l, in_m, out_m)
                } else {
                    (0.0, 0.0, 0.0, 0.0, 0.0)
                };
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
                net_in_mbps,
                net_out_mbps,
                uptime_text: row.status_text,
                restart_count,
            });
        }
    }

    for (name, (cid, cpu_pct, mem_used_mb, mem_limit_mb, rx, tx)) in stats_by_name {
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
        let net_key = if !short_id.is_empty() {
            short_id.clone()
        } else {
            name.clone()
        };
        let (net_in_mbps, net_out_mbps) =
            compute_container_net_rate(prev_net.get(&net_key).copied(), now, rx, tx);
        next_net.insert(net_key, (now, rx, tx));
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
            net_in_mbps,
            net_out_mbps,
            uptime_text: "running".to_string(),
            restart_count,
        });
    }

    // Only update/prune cached restart & net counters when Docker actually responded;
    // a transient daemon timeout shouldn't wipe prior counts.
    if ps_raw.is_some() || stats_raw.is_some() {
        *prev_restarts = next_restarts;
        if stats_raw.is_some() {
            *prev_net = next_net;
        }
    }

    out
}

fn parse_size_bytes(raw: &str) -> u64 {
    let s = raw.trim();
    let (num_str, mult): (&str, f64) = if let Some(n) = s.strip_suffix("TiB") {
        (n, 1_099_511_627_776.0)
    } else if let Some(n) = s.strip_suffix("TB") {
        (n, 1_000_000_000_000.0)
    } else if let Some(n) = s.strip_suffix("GiB") {
        (n, 1_073_741_824.0)
    } else if let Some(n) = s.strip_suffix("GB") {
        (n, 1_000_000_000.0)
    } else if let Some(n) = s.strip_suffix("MiB") {
        (n, 1_048_576.0)
    } else if let Some(n) = s.strip_suffix("MB") {
        (n, 1_000_000.0)
    } else if let Some(n) = s.strip_suffix("KiB") {
        (n, 1024.0)
    } else if let Some(n) = s.strip_suffix("KB").or_else(|| s.strip_suffix("kB")) {
        (n, 1000.0)
    } else if let Some(n) = s.strip_suffix('B') {
        (n, 1.0)
    } else {
        return 0;
    };
    let val = num_str.trim().parse::<f64>().unwrap_or(0.0);
    if val.is_finite() && val > 0.0 {
        (val * mult).round() as u64
    } else {
        0
    }
}

fn parse_slash_sizes_bytes(raw: &str) -> (u64, u64) {
    if let Some((a, b)) = raw.split_once('/') {
        (parse_size_bytes(a), parse_size_bytes(b))
    } else {
        (0, 0)
    }
}

fn parse_size_mb(raw: &str) -> f64 {
    let s = raw.trim();
    if let Some(n) = s.strip_suffix("TiB").or_else(|| s.strip_suffix("TB")) {
        return n.trim().parse::<f64>().unwrap_or(0.0) * 1_048_576.0;
    }
    if let Some(n) = s.strip_suffix("GiB").or_else(|| s.strip_suffix("GB")) {
        return n.trim().parse::<f64>().unwrap_or(0.0) * 1024.0;
    }
    if let Some(n) = s.strip_suffix("MiB").or_else(|| s.strip_suffix("MB")) {
        return n.trim().parse::<f64>().unwrap_or(0.0);
    }
    if let Some(n) = s
        .strip_suffix("KiB")
        .or_else(|| s.strip_suffix("KB"))
        .or_else(|| s.strip_suffix("kB"))
    {
        return n.trim().parse::<f64>().unwrap_or(0.0) / 1024.0;
    }
    if let Some(n) = s.strip_suffix('B') {
        return n.trim().parse::<f64>().unwrap_or(0.0) / 1_048_576.0;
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

#[cfg(unix)]
pub(crate) fn decode_http_response_body(raw: &[u8]) -> Option<Vec<u8>> {
    let sep = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head_str = std::str::from_utf8(&raw[..sep]).ok()?;
    let mut lines = head_str.lines();
    let status_line = lines.next()?;
    let status_code: u16 = status_line.split_whitespace().nth(1)?.parse().ok()?;
    if !(200..300).contains(&status_code) {
        return None;
    }
    let is_chunked = lines.any(|l| {
        l.split_once(':').is_some_and(|(k, v)| {
            k.trim().eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
        })
    });
    let body = &raw[sep + 4..];
    if !is_chunked {
        return Some(body.to_vec());
    }
    let mut decoded = Vec::with_capacity(body.len());
    let mut pos = 0usize;
    while pos < body.len() {
        let rel_end = body[pos..].windows(2).position(|w| w == b"\r\n")?;
        let size_str = std::str::from_utf8(&body[pos..pos + rel_end])
            .ok()?
            .split(';')
            .next()?
            .trim();
        let chunk_len = usize::from_str_radix(size_str, 16).ok()?;
        pos += rel_end + 2;
        if chunk_len == 0 {
            break;
        }
        let end = pos.checked_add(chunk_len)?;
        if end > body.len() {
            return None;
        }
        decoded.extend_from_slice(&body[pos..end]);
        pos = end;
        if body.get(pos..pos + 2) == Some(b"\r\n") {
            pos += 2;
        }
    }
    Some(decoded)
}

#[cfg(unix)]
fn compute_docker_stats_cpu_pct(
    st: &serde_json::Value,
    prev_cpu: Option<(u64, u64)>,
) -> (f64, Option<(u64, u64)>) {
    let Some(cpu_st) = st.get("cpu_stats") else {
        return (0.0, None);
    };
    let total_u = cpu_st
        .get("cpu_usage")
        .and_then(|u| u.get("total_usage"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let sys_u = cpu_st
        .get("system_cpu_usage")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if total_u == 0 || sys_u == 0 {
        return (0.0, None);
    }
    let online_cpus = cpu_st
        .get("online_cpus")
        .and_then(|v| v.as_u64())
        .filter(|&c| c > 0)
        .or_else(|| {
            cpu_st
                .get("cpu_usage")
                .and_then(|u| u.get("percpu_usage"))
                .and_then(|v| v.as_array())
                .map(|a| a.len() as u64)
                .filter(|&c| c > 0)
        })
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get() as u64)
                .unwrap_or(1)
        });

    let baseline = prev_cpu.or_else(|| {
        let pre = st.get("precpu_stats")?;
        let pre_tot = pre
            .get("cpu_usage")
            .and_then(|u| u.get("total_usage"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let pre_sys = pre
            .get("system_cpu_usage")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        (pre_tot > 0 && pre_sys > 0).then_some((pre_tot, pre_sys))
    });

    let mut cpu_pct = 0.0;
    if let Some((prev_tot, prev_sys)) = baseline {
        let d_cpu = total_u.saturating_sub(prev_tot);
        let d_sys = sys_u.saturating_sub(prev_sys);
        if d_sys > 0 {
            cpu_pct = round1((d_cpu as f64 / d_sys as f64) * (online_cpus as f64) * 100.0);
        }
    }
    (cpu_pct, Some((total_u, sys_u)))
}

#[cfg(unix)]
async fn docker_unix_get_json_with_timeout(
    sock_path: &Path,
    req_path: &str,
    timeout: Duration,
) -> Option<serde_json::Value> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    const MAX_DOCKER_HTTP_BYTES: usize = 2 * 1024 * 1024;

    if timeout.is_zero() {
        return None;
    }

    tokio::time::timeout(timeout, async {
        let mut stream = tokio::net::UnixStream::connect(sock_path).await.ok()?;
        let req = format!(
            "GET {req_path} HTTP/1.1\r\nHost: docker\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await.ok()?;
        let mut buf = Vec::with_capacity(8192);
        let mut tmp = [0u8; 8192];
        loop {
            let n = stream.read(&mut tmp).await.ok()?;
            if n == 0 {
                break;
            }
            let take = n.min(MAX_DOCKER_HTTP_BYTES.saturating_sub(buf.len()));
            buf.extend_from_slice(&tmp[..take]);
            if buf.len() >= MAX_DOCKER_HTTP_BYTES {
                return None;
            }
        }
        let body = decode_http_response_body(&buf)?;
        serde_json::from_slice(&body).ok()
    })
    .await
    .ok()
    .flatten()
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

    #[test]
    fn filters_docker_compose_bridges_bonds_and_overlays_in_proc_net_dev() {
        let raw = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo:   99999     100    0    0    0     0          0         0    99999     100    0    0    0     0       0          0
  eth0:    1000      10    0    0    0     0          0         0     2000      20    0    0    0     0       0          0
  ens5:    3000      30    0    0    0     0          0         0     4000      40    0    0    0     0       0          0
docker0:  50000      50    0    0    0     0          0         0    60000      60    0    0    0     0       0          0
br-9f8a7b6c5d4e: 70000 70  0    0    0     0          0         0    80000      80    0    0    0     0       0          0
veth42ab: 70000      70    0    0    0     0          0         0    80000      80    0    0    0     0       0          0
  cni0:   10000      10    0    0    0     0          0         0    10000      10    0    0    0     0       0          0
cali99:   10000      10    0    0    0     0          0         0    10000      10    0    0    0     0       0          0
virbr0:   10000      10    0    0    0     0          0         0    10000      10    0    0    0     0       0          0
 bond0:    4000      40    0    0    0     0          0         0     6000      60    0    0    0     0       0          0
   wg0:    5000      50    0    0    0     0          0         0     5000      50    0    0    0     0       0          0
tailscale0: 5000     50    0    0    0     0          0         0     5000      50    0    0    0     0       0          0
   br0:    4000      40    0    0    0     0          0         0     6000      60    0    0    0     0       0          0
";
        let extra: HashSet<String> = ["br0".to_string()].into_iter().collect();
        assert_eq!(parse_proc_net_dev_filtered(raw, Some(&extra)), (4000, 6000));
    }

    #[test]
    fn summarize_partitions_keeps_capacity_and_pct_consistent_and_supports_host_root() {
        let multi = vec![
            MonitorDiskPartitionDto {
                mount: "/".into(),
                fs: "/dev/sda1".into(),
                used_gb: 20.0,
                total_gb: 100.0,
                pct: 20.0,
            },
            MonitorDiskPartitionDto {
                mount: "/var/lib/postgresql".into(),
                fs: "/dev/nvme1n1".into(),
                used_gb: 950.0,
                total_gb: 1000.0,
                pct: 95.0,
            },
        ];
        let (tot, used, pct) = summarize_partitions(&multi);
        assert!((tot - 1000.0).abs() < 0.1);
        assert!((used - 950.0).abs() < 0.1);
        assert!((pct - 95.0).abs() < 0.1);

        let container_df = "\
Filesystem 1024-blocks Used Available Capacity Mounted on
overlay 104857600 10485760 94371840 10% /
/dev/sda1 104857600 20971520 83886080 20% /host
/dev/nvme1n1 1048576000 943718400 104857600 90% /host/var/lib/postgresql
tmpfs 102400 0 102400 0% /host/run
";
        let host_parts = parse_df_posix_with_host_root(container_df, Some("/host"));
        assert_eq!(host_parts.len(), 2);
        assert_eq!(host_parts[0].mount, "/");
        assert_eq!(host_parts[1].mount, "/var/lib/postgresql");
    }

    #[test]
    fn computes_container_network_mbps_and_parses_proc_pid_stat_and_hwmon_temps() {
        let mut prev_restarts = HashMap::new();
        let mut prev_net = HashMap::new();
        let t0 = Instant::now();
        let ps = "aaa111222333\tapi\tapp:v1\trunning\tUp 2 hours\n";
        let stats_t0 = "aaa111222333\tapi\t12.5%\t256MiB / 1GiB\t10MB / 5MB\n";
        let list0 = merge_docker_ps_and_stats_with_net(
            Some(ps),
            Some(stats_t0),
            None,
            &mut prev_restarts,
            &mut prev_net,
            t0,
        );
        assert_eq!(list0[0].net_in_mbps, 0.0);
        assert_eq!(list0[0].net_out_mbps, 0.0);

        // 10s later: +125 MB rx (100 Mbps), +25 MB tx (20 Mbps)
        let stats_t1 = "aaa111222333\tapi\t15.0%\t300MiB / 1GiB\t135MB / 30MB\n";
        let list1 = merge_docker_ps_and_stats_with_net(
            Some(ps),
            Some(stats_t1),
            None,
            &mut prev_restarts,
            &mut prev_net,
            t0 + Duration::from_secs(10),
        );
        assert!((list1[0].net_in_mbps - 100.0).abs() < 0.1);
        assert!((list1[0].net_out_mbps - 20.0).abs() < 0.1);

        // Process comm with spaces & nested parens
        let proc_stat = "1842 (Web Content (1)) R 1 1842 1842 0 -1 4194304 100 0 0 0 1200 300 0 0 20 0 8 0 1000 123456 5000";
        assert_eq!(parse_proc_pid_stat_ticks(proc_stat), Some(1500));

        // Prefer coretemp Package id 0 over acpitz 27.8C
        let temps = [
            ("acpitz", None, 27.8),
            ("coretemp", Some("Core 0"), 58.0),
            ("coretemp", Some("Package id 0"), 64.5),
        ];
        assert_eq!(pick_best_temperature_c(&temps), Some(64.5));
    }

    #[cfg(unix)]
    #[test]
    fn decodes_docker_http_identity_and_chunked_responses() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n[{\"Id\":\"abc\"}]";
        assert_eq!(
            decode_http_response_body(plain).as_deref(),
            Some(b"[{\"Id\":\"abc\"}]" as &[u8])
        );

        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n7\r\n[{\"Id\":\r\n7\r\n\"abc\"}]\r\n0\r\n\r\n";
        assert_eq!(
            decode_http_response_body(chunked).as_deref(),
            Some(b"[{\"Id\":\"abc\"}]" as &[u8])
        );
    }

    #[cfg(unix)]
    #[test]
    fn docker_stats_cpu_falls_back_to_precpu_stats_and_prefers_prev_sample() {
        // First sample with populated precpu_stats (no prev_cpu yet):
        // d_cpu = 500, d_sys = 2000, online_cpus = 2 => (500 / 2000) * 2 * 100 = 50.0%
        let stats_with_precpu = serde_json::json!({
            "cpu_stats": {
                "cpu_usage": { "total_usage": 1500 },
                "system_cpu_usage": 12000,
                "online_cpus": 2
            },
            "precpu_stats": {
                "cpu_usage": { "total_usage": 1000 },
                "system_cpu_usage": 10000
            }
        });
        let (pct, sample) = compute_docker_stats_cpu_pct(&stats_with_precpu, None);
        assert!((pct - 50.0).abs() < 0.01, "got {pct}");
        assert_eq!(sample, Some((1500, 12000)));

        // When prev_cpu is present, it takes precedence over precpu_stats:
        // d_cpu = 1500 - 1250 = 250, d_sys = 12000 - 11000 = 1000, online_cpus = 2 => 50.0%
        // Let's use distinct prev_cpu giving 25.0%: d_cpu = 250, d_sys = 2000 => 25.0%
        let (pct2, sample2) = compute_docker_stats_cpu_pct(&stats_with_precpu, Some((1250, 10000)));
        assert!((pct2 - 25.0).abs() < 0.01, "got {pct2}");
        assert_eq!(sample2, Some((1500, 12000)));

        // Zeroed precpu_stats (one-shot=true) without prev_cpu yields 0.0% while seeding sample.
        let stats_oneshot = serde_json::json!({
            "cpu_stats": {
                "cpu_usage": { "total_usage": 2000 },
                "system_cpu_usage": 20000,
                "online_cpus": 4
            },
            "precpu_stats": {
                "cpu_usage": { "total_usage": 0 },
                "system_cpu_usage": 0
            }
        });
        let (pct3, sample3) = compute_docker_stats_cpu_pct(&stats_oneshot, None);
        assert_eq!(pct3, 0.0);
        assert_eq!(sample3, Some((2000, 20000)));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_docker_sampler_bounds_concurrency_budget_and_warms_cpu_deltas() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let sock_dir = std::env::temp_dir().join(format!(
            "oarchat-agent-docker-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&sock_dir).unwrap();
        let sock_path = sock_dir.join("docker.sock");
        let listener = tokio::net::UnixListener::bind(&sock_path).unwrap();

        let stats_call_count = Arc::new(AtomicUsize::new(0));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));

        let stats_calls_srv = Arc::clone(&stats_call_count);
        let in_flight_srv = Arc::clone(&in_flight);
        let max_in_flight_srv = Arc::clone(&max_in_flight);

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let stats_calls = Arc::clone(&stats_calls_srv);
                let cur_in_flight = Arc::clone(&in_flight_srv);
                let peak_in_flight = Arc::clone(&max_in_flight_srv);
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 1024];
                    let n = stream.read(&mut req_buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&req_buf[..n]);
                    let path = req.split_whitespace().nth(1).unwrap_or("");

                    let body = if path == "/containers/json?all=1" {
                        let mut list = Vec::new();
                        for idx in 0..12usize {
                            let id = format!("c{idx:011}ffff");
                            list.push(serde_json::json!({
                                "Id": id,
                                "Names": [format!("/svc-{idx}")],
                                "Image": "app:v1",
                                "State": "running",
                                "Status": "Up 1 hour"
                            }));
                        }
                        serde_json::to_string(&list).unwrap()
                    } else if path.contains("/stats") {
                        let active = cur_in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                        peak_in_flight.fetch_max(active, Ordering::SeqCst);
                        // Container 11 intentionally stalls past the test budget.
                        if path.contains("c00000000011") {
                            tokio::time::sleep(Duration::from_secs(3)).await;
                        } else {
                            tokio::time::sleep(Duration::from_millis(15)).await;
                        }
                        cur_in_flight.fetch_sub(1, Ordering::SeqCst);
                        let call_n = stats_calls.fetch_add(1, Ordering::SeqCst);
                        // Second pass (call_n >= 11) advances ticks to produce 25.0% CPU on 2 cores.
                        let (tot, sys) = if call_n < 11 {
                            (1_000u64, 10_000u64)
                        } else {
                            (1_250u64, 12_000u64)
                        };
                        serde_json::json!({
                            "cpu_stats": {
                                "cpu_usage": { "total_usage": tot },
                                "system_cpu_usage": sys,
                                "online_cpus": 2
                            },
                            "precpu_stats": {
                                "cpu_usage": { "total_usage": 0 },
                                "system_cpu_usage": 0
                            },
                            "memory_stats": { "usage": 104_857_600u64, "limit": 1_073_741_824u64 }
                        })
                        .to_string()
                    } else {
                        serde_json::json!({
                            "RestartCount": 1,
                            "State": { "OOMKilled": false }
                        })
                        .to_string()
                    };

                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });

        let mut collector = HostCollector::default();
        let started = Instant::now();
        let pass1 = collector
            .sample_docker_via_unix_socket_with_budget(&sock_path, Duration::from_millis(250))
            .await
            .expect("first pass succeeds within budget");
        let elapsed = started.elapsed();

        assert_eq!(pass1.len(), 12);
        // Must respect overall budget rather than waiting 3s for the stalled container.
        assert!(
            elapsed < Duration::from_millis(1200),
            "exceeded budget: {elapsed:?}"
        );
        // Concurrency must be bounded to MAX_DOCKER_CONCURRENCY (8) and actually run in parallel (> 1).
        let peak = max_in_flight.load(Ordering::SeqCst);
        assert!(
            (2..=MAX_DOCKER_CONCURRENCY).contains(&peak),
            "unexpected peak concurrency: {peak}"
        );
        // First pass seeded prev_container_cpu for the fast containers.
        assert!(collector.prev_container_cpu.len() >= 10);
        // Stalled container 11 timed out and fell back to zero stats instead of stalling heartbeat.
        assert_eq!(pass1[11].cpu_pct, 0.0);

        // Second pass uses seeded prev_container_cpu -> reports real non-zero CPU % even with one-shot=true.
        let pass2 = collector
            .sample_docker_via_unix_socket_with_budget(&sock_path, Duration::from_millis(250))
            .await
            .expect("second pass succeeds");
        assert!(
            (pass2[0].cpu_pct - 25.0).abs() < 0.1,
            "expected ~25.0% CPU on second pass, got {}",
            pass2[0].cpu_pct
        );

        server.abort();
        let _ = std::fs::remove_dir_all(&sock_dir);
    }

    #[test]
    fn parse_proc_meminfo_falls_back_when_mem_available_missing() {
        let raw = "\
MemTotal:       16777216 kB
MemFree:         2097152 kB
Buffers:         1048576 kB
Cached:          5242880 kB
SwapTotal:       4194304 kB
SwapFree:        3145728 kB
";
        let (total_gb, used_gb, ram_pct, swap_pct) = parse_proc_meminfo(raw);
        assert!((total_gb - 16.0).abs() < 0.01);
        assert!((used_gb - 8.0).abs() < 0.01);
        assert!((ram_pct - 50.0).abs() < 0.1);
        assert!((swap_pct - 25.0).abs() < 0.1);
    }
}
