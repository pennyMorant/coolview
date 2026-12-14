use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{
    backend::traits::{ProcessController, SampleMask, ServiceController, SystemBackend},
    error::{CoreError, CoreResult},
    model::{
        CpuCoreMetric, CpuSnapshot, HostStaticInfo, MemorySnapshot, ProcessEntry, ProcessIdentity,
        ProcessMemoryDetail, ProcessOrigin, ProcessSignal, ProcessState, PsiMetrics, ServiceScope,
        StartupEntry, SystemSnapshot,
    },
};

/// Lightweight macOS development backend for local preview and testing on Apple hardware.
#[derive(Debug, Default)]
pub struct MacosBackend {
    cached_static: Option<HostStaticInfo>,
}

/// Process controller for macOS using POSIX `kill` / `setpriority`.
#[derive(Debug, Default)]
pub struct MacosProcessController;

/// Service controller stub for macOS (systemd is Linux-only).
#[derive(Debug, Default)]
pub struct MacosServiceController;

impl MacosBackend {
    pub fn new() -> Self {
        Self {
            cached_static: None,
        }
    }

    fn collect_static_info() -> HostStaticInfo {
        let hostname = run_cmd("hostname", &[]).unwrap_or_else(|| "macos-dev".into());
        let product_name = run_cmd("sw_vers", &["-productName"]).unwrap_or_else(|| "macOS".into());
        let product_ver = run_cmd("sw_vers", &["-productVersion"]).unwrap_or_default();
        let os_name = if product_ver.is_empty() {
            product_name
        } else {
            format!("{product_name} {product_ver}")
        };
        let kernel_version = run_cmd("uname", &["-r"]).unwrap_or_else(|| "Darwin".into());
        let cpu_model = run_cmd("sysctl", &["-n", "machdep.cpu.brand_string"])
            .unwrap_or_else(|| "Apple Silicon".into());
        let logical_cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(8);
        let physical_cores = run_cmd("sysctl", &["-n", "hw.physicalcpu"])
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(logical_cores);
        let total_memory_bytes = run_cmd("sysctl", &["-n", "hw.memsize"])
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(16 * 1024 * 1024 * 1024);

        HostStaticInfo {
            hostname,
            os_name,
            kernel_version,
            cpu_model,
            physical_cores,
            logical_cores,
            total_memory_bytes,
            display_session: "Quartz Compositor (macOS Dev)".into(),
            cpu_l1_cache_bytes: None,
            cpu_l2_cache_bytes: None,
            cpu_l3_cache_bytes: None,
            cpu_max_freq_mhz: None,
            cpu_governor: None,
            cpu_features: Vec::new(),
            cpu_physical_core_map: Vec::new(),
            cpu_ccd_labels: Vec::new(),
            motherboard: None,
            bios_version: None,
            bios_date: None,
            memory_spec: None,
            memory_slots_total: None,
            memory_dimms: Vec::new(),
            cpu_microcode: None,
            cpu_scaling_driver: None,
            cpu_epp: None,
            cpu_boost_enabled: None,
            vm_swappiness: None,
            thp_mode: None,
            tcp_congestion_control: None,
            default_gateway: None,
            dns_servers: Vec::new(),
        }
    }

    fn read_uptime_secs() -> u64 {
        // sysctl -n kern.boottime -> "{ sec = 1712345678, usec = 0 } ..."
        let Some(raw) = run_cmd("sysctl", &["-n", "kern.boottime"]) else {
            return 0;
        };
        let boot_sec = raw
            .split("sec =")
            .nth(1)
            .and_then(|rest| rest.split(',').next())
            .and_then(|num| num.trim().parse::<u64>().ok());
        let now_sec = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        boot_sec.map(|b| now_sec.saturating_sub(b)).unwrap_or(0)
    }

    fn read_load_avg() -> [f32; 3] {
        // sysctl -n vm.loadavg -> "{ 1.52 1.84 1.91 }"
        let Some(raw) = run_cmd("sysctl", &["-n", "vm.loadavg"]) else {
            return [0.0; 3];
        };
        let nums: Vec<f32> = raw
            .trim_matches(|c| c == '{' || c == '}' || c == ' ')
            .split_whitespace()
            .filter_map(|s| s.parse::<f32>().ok())
            .collect();
        if nums.len() >= 3 {
            [nums[0], nums[1], nums[2]]
        } else {
            [0.0; 3]
        }
    }

    fn read_memory(total_bytes: u64) -> MemorySnapshot {
        let mut page_size: u64 = 16384;
        let mut pages_active: u64 = 0;
        let mut pages_wired: u64 = 0;
        let mut pages_compressed: u64 = 0;
        let mut pages_inactive: u64 = 0;

        if let Some(output) = run_cmd("vm_stat", &[]) {
            for line in output.lines() {
                if let Some(pos) = line.find("page size of ") {
                    let rest = &line[pos + "page size of ".len()..];
                    if let Some(ps) = rest.split_whitespace().next().and_then(|v| v.parse().ok()) {
                        page_size = ps;
                    }
                } else if let Some((k, v)) = line.split_once(':') {
                    let val = v.trim().trim_end_matches('.').parse::<u64>().unwrap_or(0);
                    match k.trim() {
                        "Pages active" => pages_active = val,
                        "Pages wired down" => pages_wired = val,
                        "Pages occupied by compressor" => pages_compressed = val,
                        "Pages inactive" => pages_inactive = val,
                        _ => {}
                    }
                }
            }
        }

        let used_bytes = (pages_active
            .saturating_add(pages_wired)
            .saturating_add(pages_compressed))
        .saturating_mul(page_size)
        .min(total_bytes);
        let cached_bytes = pages_inactive.saturating_mul(page_size);
        let available_bytes = total_bytes.saturating_sub(used_bytes);

        MemorySnapshot {
            total_bytes,
            used_bytes,
            available_bytes,
            cached_bytes,
            buffers_bytes: 0,
            swap_total_bytes: 0,
            swap_used_bytes: 0,
            zram: None,
            dirty_bytes: 0,
            writeback_bytes: 0,
            slab_bytes: 0,
            anon_huge_pages_bytes: 0,
        }
    }

    fn read_processes(logical_cores: usize) -> Vec<ProcessEntry> {
        let Some(output) = run_cmd(
            "ps",
            &[
                "-axo",
                "pid=,ppid=,uid=,user=,nice=,state=,pcpu=,rss=,comm=,args=",
            ],
        ) else {
            return Vec::new();
        };

        let divisor = (logical_cores.max(1)) as f32;
        let mut entries = Vec::new();

        for line in output.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut parts = trimmed.split_whitespace();
            let Some(pid) = parts.next().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let ppid = parts
                .next()
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            let uid = parts
                .next()
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            let user = parts.next().unwrap_or("unknown").to_string();
            let nice = parts
                .next()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            let state_raw = parts.next().unwrap_or("");
            let pcpu = parts
                .next()
                .and_then(|s| s.parse::<f32>().ok())
                .unwrap_or(0.0);
            let rss_kib = parts
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let comm = parts.next().unwrap_or("unknown").to_string();
            let args: String = parts.collect::<Vec<_>>().join(" ");

            let name = comm
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(&comm)
                .to_string();

            let state = match state_raw.chars().next() {
                Some('R') => ProcessState::Running,
                Some('S') => ProcessState::Sleeping,
                Some('U') => ProcessState::DiskSleep,
                Some('T') => ProcessState::Stopped,
                Some('Z') => ProcessState::Zombie,
                Some('I') => ProcessState::Idle,
                _ => ProcessState::Unknown,
            };

            let origin = if comm.contains(".app/Contents/") {
                let app_id = comm
                    .split(".app/Contents/")
                    .next()
                    .and_then(|p| p.rsplit('/').next())
                    .unwrap_or(&name)
                    .to_string();
                ProcessOrigin::DesktopApp { app_id }
            } else if uid == 0 {
                ProcessOrigin::SystemDaemon
            } else {
                ProcessOrigin::CliProcess
            };

            let rss_bytes = rss_kib.saturating_mul(1024);
            let cpu_pct = (pcpu / divisor).clamp(0.0, 100.0);

            entries.push(ProcessEntry {
                id: ProcessIdentity {
                    pid,
                    start_time_ticks: pid as u64,
                },
                ppid,
                uid,
                user,
                display_name: name.clone(),
                name,
                exe: if comm.starts_with('/') {
                    Some(comm)
                } else {
                    None
                },
                cmdline: if args.is_empty() { String::new() } else { args },
                cgroup_path: None,
                origin,
                state,
                cpu_pct,
                mem_private_bytes: (rss_bytes * 3) / 4,
                mem_rss_bytes: rss_bytes,
                disk_read_bps: 0,
                disk_write_bps: 0,
                gpu_pct: 0.0,
                gpu_mem_bytes: 0,
                threads: 1,
                nice,
            });
        }

        entries
    }
}

impl SystemBackend for MacosBackend {
    fn static_info(&self) -> CoreResult<HostStaticInfo> {
        if let Some(info) = &self.cached_static {
            return Ok(info.clone());
        }
        Ok(Self::collect_static_info())
    }

    fn sample(&mut self, mask: SampleMask) -> CoreResult<SystemSnapshot> {
        let info = self
            .cached_static
            .get_or_insert_with(Self::collect_static_info)
            .clone();

        let processes = if mask.processes {
            Self::read_processes(info.logical_cores)
        } else {
            Vec::new()
        };

        let total_cpu: f32 = processes
            .iter()
            .map(|p| p.cpu_pct)
            .sum::<f32>()
            .clamp(0.0, 100.0);

        let cores: Vec<CpuCoreMetric> = (0..info.logical_cores)
            .map(|index| CpuCoreMetric {
                index,
                usage_pct: total_cpu,
                freq_mhz: 3200,
            })
            .collect();

        let cpu = CpuSnapshot {
            total_pct: total_cpu,
            user_pct: total_cpu * 0.75,
            system_pct: total_cpu * 0.25,
            iowait_pct: 0.0,
            softirq_pct: 0.0,
            steal_pct: 0.0,
            ctxt_per_sec: 0,
            intr_per_sec: 0,
            procs_running: 0,
            procs_blocked: 0,
            avg_freq_mhz: 3200,
            temp_celsius: None,
            power_watts: None,
            load_avg: Self::read_load_avg(),
            cores,
        };

        let memory = Self::read_memory(info.total_memory_bytes);
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        Ok(SystemSnapshot {
            timestamp_ms,
            uptime_secs: Self::read_uptime_secs(),
            cpu,
            memory,
            psi: PsiMetrics::default(),
            gpus: Vec::new(),
            disks: Vec::new(),
            networks: Vec::new(),
            sensors: Vec::new(),
            battery: None,
            processes,
        })
    }

    fn inspect_process_detail(&self, id: ProcessIdentity) -> CoreResult<ProcessMemoryDetail> {
        let pid_str = id.pid.to_string();
        let output = run_cmd("ps", &["-o", "rss=", "-p", &pid_str])
            .ok_or(CoreError::ProcessNotFound(id.pid))?;
        let rss_kib = output
            .trim()
            .parse::<u64>()
            .map_err(|_| CoreError::ProcessNotFound(id.pid))?;
        let rss_bytes = rss_kib.saturating_mul(1024);
        let private_bytes = (rss_bytes * 3) / 4;

        Ok(ProcessMemoryDetail {
            id,
            rss_bytes,
            pss_bytes: (rss_bytes * 4) / 5,
            private_bytes,
            shared_bytes: rss_bytes.saturating_sub(private_bytes),
            swap_bytes: 0,
            open_fds: 0,
            open_files_preview: Vec::new(),
            cwd: None,
            environ: Vec::new(),
        })
    }
}

impl ProcessController for MacosProcessController {
    fn send_signal(&self, id: ProcessIdentity, signal: ProcessSignal) -> CoreResult<()> {
        let sig = match signal {
            ProcessSignal::Term => libc::SIGTERM,
            ProcessSignal::Kill => libc::SIGKILL,
            ProcessSignal::Stop => libc::SIGSTOP,
            ProcessSignal::Cont => libc::SIGCONT,
            ProcessSignal::Hup => libc::SIGHUP,
        };
        let rc = unsafe { libc::kill(id.pid as libc::pid_t, sig) };
        if rc == 0 {
            Ok(())
        } else {
            let err = std::io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::ESRCH) => Err(CoreError::ProcessNotFound(id.pid)),
                Some(libc::EPERM) => Err(CoreError::PermissionDenied(format!(
                    "insufficient privileges to signal PID {}",
                    id.pid
                ))),
                _ => Err(CoreError::Io {
                    context: format!("kill({}, {sig})", id.pid),
                    source: err,
                }),
            }
        }
    }

    fn set_nice(&self, id: ProcessIdentity, nice: i32) -> CoreResult<()> {
        let clamped = nice.clamp(-20, 19);
        let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, id.pid, clamped) };
        if rc == 0 {
            Ok(())
        } else {
            let err = std::io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::ESRCH) => Err(CoreError::ProcessNotFound(id.pid)),
                Some(libc::EPERM) | Some(libc::EACCES) => Err(CoreError::PermissionDenied(
                    format!("insufficient privileges to renice PID {}", id.pid),
                )),
                _ => Err(CoreError::Io {
                    context: format!("setpriority({}, {clamped})", id.pid),
                    source: err,
                }),
            }
        }
    }
}

impl ServiceController for MacosServiceController {
    fn start(&self, _unit: &str, _scope: ServiceScope) -> CoreResult<()> {
        Err(CoreError::Unsupported(
            "systemd service control is only supported on Linux".into(),
        ))
    }

    fn stop(&self, _unit: &str, _scope: ServiceScope) -> CoreResult<()> {
        Err(CoreError::Unsupported(
            "systemd service control is only supported on Linux".into(),
        ))
    }

    fn restart(&self, _unit: &str, _scope: ServiceScope) -> CoreResult<()> {
        Err(CoreError::Unsupported(
            "systemd service control is only supported on Linux".into(),
        ))
    }

    fn read_service_logs(
        &self,
        _unit: &str,
        _scope: ServiceScope,
        _lines: usize,
    ) -> CoreResult<String> {
        Err(CoreError::Unsupported(
            "systemd journal logs are only supported on Linux".into(),
        ))
    }

    fn set_startup_enabled(&self, _entry: &StartupEntry, _enabled: bool) -> CoreResult<()> {
        Err(CoreError::Unsupported(
            "XDG autostart management is only supported on Linux".into(),
        ))
    }
}

fn run_cmd(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}
