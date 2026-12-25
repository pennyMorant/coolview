use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{
    backend::{
        delta::DeltaCalculator,
        linux::{
            gpu_fdinfo::DrmFdinfoTracker,
            gpu_nvml::NvmlProbe,
            hw_ids::{
                LinuxHardwareCatalog, classify_and_sort_gpus, collapse_whitespace,
                parent_whole_disk_name, read_cpu_boost_enabled, read_cpu_cache_levels,
                read_cpu_epp, read_cpu_features, read_cpu_governor, read_cpu_max_freq_mhz,
                read_cpu_microcode, read_cpu_scaling_driver, read_disk_hwmon_temp,
                read_dmi_bios_date, read_dmi_bios_version, read_dmi_motherboard,
                read_gpu_hwmon_fan_rpm, read_gpu_hwmon_power, read_gpu_hwmon_temp,
                read_gpu_rebar_enabled, read_interface_ip_details, read_interface_mtu,
                read_memory_details, read_pcie_link, read_pcie_max_link,
                read_tcp_congestion_control, read_thp_mode, read_vm_swappiness,
            },
            parsers::{
                parse_cgroup_v2_origin, parse_desktop_entry, parse_proc_diskstats,
                parse_proc_loadavg, parse_proc_locks, parse_proc_meminfo, parse_proc_net_dev,
                parse_proc_net_route_gateway, parse_proc_net_sockets, parse_proc_net_wireless,
                parse_proc_pid_io, parse_proc_pid_maps_paths, parse_proc_pid_stat,
                parse_proc_pid_statm, parse_proc_stat_indexed, parse_proc_stat_kernel_counters,
                parse_proc_uptime, parse_psi_file, parse_resolv_conf_dns, parse_smaps_rollup,
                parse_zram_mm_stat,
            },
            static_cache::{ProcessStaticCache, ProcessStaticMeta},
        },
        traits::{ProcessController, SampleMask, ServiceController, SystemBackend},
    },
    error::{CoreError, CoreResult},
    model::{
        BatteryInfo, BootTimingReport, BootUnitTiming, CpuCoreMetric, CpuPhysicalCoreMap,
        CpuSnapshot, DiskMountInfo, DiskSnapshot, FileLockMatch, GpuSnapshot, HostStaticInfo,
        IoPriorityClass, MemorySnapshot, NetworkSnapshot, NetworkSocketEntry, ProcessEntry,
        ProcessIdentity, ProcessMemoryDetail, ProcessOrigin, ProcessSignal, PsiMetrics, SensorKind,
        SensorReading, ServiceScope, SocketProtocol, StartupEntry, SystemSnapshot, SystemdUnit,
        ZramInfo,
    },
};

/// Native Linux telemetry backend reading `/proc`, `/sys`, and cgroup v2 directly.
#[derive(Debug)]
pub struct LinuxBackend {
    static_cache: ProcessStaticCache,
    delta: DeltaCalculator,
    uid_cache: HashMap<u32, String>,
    page_size: u64,
    scratch: String,
    cached_static: Option<HostStaticInfo>,
    hw_catalog: LinuxHardwareCatalog,
    last_core_freqs: Vec<u32>,
    last_sensors: Vec<SensorReading>,
    last_battery: Option<BatteryInfo>,
    last_gpus: Vec<GpuSnapshot>,
    last_disks: Vec<DiskSnapshot>,
    last_networks: Vec<NetworkSnapshot>,
    /// Milliseconds since disk/network counters were last read. They are sampled less often
    /// than the main tick on most pages, so rates must not divide by a single tick.
    io_elapsed_ms: u64,
    nvml: Option<NvmlProbe>,
    fdinfo_tracker: DrmFdinfoTracker,
}

/// Safe Linux process controller that verifies `(pid, start_time_ticks)` before every signal
/// or priority mutation to prevent PID-reuse mis-kills.
#[derive(Debug, Default)]
pub struct LinuxProcessController;

/// Linux systemd service controller backed by `systemctl`.
#[derive(Debug, Default)]
pub struct LinuxServiceController;

impl Default for LinuxBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxBackend {
    pub fn new() -> Self {
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        let page_size = if page_size > 0 {
            page_size as u64
        } else {
            4096
        };
        Self {
            static_cache: ProcessStaticCache::new(),
            delta: DeltaCalculator::new(),
            uid_cache: load_uid_table(),
            page_size,
            scratch: String::with_capacity(4096),
            cached_static: Self::collect_static_info().ok(),
            hw_catalog: LinuxHardwareCatalog::discover(),
            last_core_freqs: Vec::new(),
            last_sensors: Vec::new(),
            last_battery: None,
            last_gpus: Vec::new(),
            last_disks: Vec::new(),
            last_networks: Vec::new(),
            io_elapsed_ms: 0,
            nvml: NvmlProbe::try_load(),
            fdinfo_tracker: DrmFdinfoTracker::new(),
        }
    }

    fn read_into_scratch(&mut self, path: &Path) -> std::io::Result<&str> {
        self.scratch.clear();
        let mut file = File::open(path)?;
        file.read_to_string(&mut self.scratch)?;
        Ok(&self.scratch)
    }

    fn collect_static_info() -> CoreResult<HostStaticInfo> {
        let hostname = read_trimmed("/etc/hostname")
            .or_else(|| read_trimmed("/proc/sys/kernel/hostname"))
            .unwrap_or_else(|| "linux".into());

        let os_name = read_os_pretty_name().unwrap_or_else(|| "Linux".into());
        let kernel_version = read_trimmed("/proc/sys/kernel/osrelease").unwrap_or_else(|| {
            read_trimmed("/proc/version")
                .and_then(|v| v.split_whitespace().nth(2).map(ToString::to_string))
                .unwrap_or_else(|| "unknown".into())
        });

        let topo = read_cpu_topology();
        let cpu_model = topo.model;
        let physical_cores = topo.physical_cores;
        let logical_cores = topo.logical_cores;
        let cpu_physical_core_map = topo.physical_core_map;
        let cpu_ccd_labels = topo.ccd_labels;
        let meminfo = fs::read_to_string("/proc/meminfo").map_err(|source| CoreError::Io {
            context: "/proc/meminfo".into(),
            source,
        })?;
        let total_memory_bytes = parse_proc_meminfo(&meminfo)?.total_bytes;

        let session_type = std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".into());
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let display_session = if desktop.is_empty() {
            session_type
        } else {
            format!("{session_type} ({desktop})")
        };

        let (cpu_l1_cache_bytes, cpu_l2_cache_bytes, cpu_l3_cache_bytes) = read_cpu_cache_levels();
        let (memory_spec, memory_slots_total, memory_dimms) = read_memory_details();
        let default_gateway = fs::read_to_string("/proc/net/route")
            .ok()
            .and_then(|s| parse_proc_net_route_gateway(&s));
        let dns_servers = fs::read_to_string("/etc/resolv.conf")
            .map(|s| parse_resolv_conf_dns(&s))
            .unwrap_or_default();

        Ok(HostStaticInfo {
            hostname,
            os_name,
            kernel_version,
            cpu_model: collapse_whitespace(&cpu_model),
            physical_cores,
            logical_cores,
            total_memory_bytes,
            display_session,
            cpu_l1_cache_bytes,
            cpu_l2_cache_bytes,
            cpu_l3_cache_bytes,
            cpu_max_freq_mhz: read_cpu_max_freq_mhz(),
            cpu_governor: read_cpu_governor(),
            cpu_features: read_cpu_features(),
            cpu_physical_core_map,
            cpu_ccd_labels,
            motherboard: read_dmi_motherboard(),
            bios_version: read_dmi_bios_version(),
            bios_date: read_dmi_bios_date(),
            memory_spec,
            memory_slots_total,
            memory_dimms,
            cpu_microcode: read_cpu_microcode(),
            cpu_scaling_driver: read_cpu_scaling_driver(),
            cpu_epp: read_cpu_epp(),
            cpu_boost_enabled: read_cpu_boost_enabled(),
            vm_swappiness: read_vm_swappiness(),
            thp_mode: read_thp_mode(),
            tcp_congestion_control: read_tcp_congestion_control(),
            default_gateway,
            dns_servers,
        })
    }

    fn sample_cpu(
        &mut self,
        sensors: &[SensorReading],
        refresh_freqs: bool,
        elapsed_ms: u64,
    ) -> CoreResult<(CpuSnapshot, u64)> {
        let stat_text = fs::read_to_string("/proc/stat").map_err(|source| CoreError::Io {
            context: "/proc/stat".into(),
            source,
        })?;
        let (total_ticks, indexed_ticks) = parse_proc_stat_indexed(&stat_text)?;
        let kernel_counters = parse_proc_stat_kernel_counters(&stat_text);
        let (ctxt_per_sec, intr_per_sec) =
            self.delta
                .update_kernel_rates(kernel_counters.ctxt, kernel_counters.intr, elapsed_ms);
        let cpu_ids: Vec<usize> = indexed_ticks.iter().map(|(id, _)| *id).collect();
        let core_ticks: Vec<_> = indexed_ticks.into_iter().map(|(_, t)| t).collect();
        let (agg_pcts, core_pcts, total_delta_ticks) =
            self.delta.update_cpu(total_ticks, core_ticks);

        let load_avg = fs::read_to_string("/proc/loadavg")
            .map(|s| parse_proc_loadavg(&s))
            .unwrap_or([0.0; 3]);

        let core_count = core_pcts.len();
        if refresh_freqs || self.last_core_freqs.len() != core_count {
            self.last_core_freqs.clear();
            self.last_core_freqs.reserve(core_count);
            for &cpu_id in &cpu_ids {
                let freq_path = PathBuf::from(format!(
                    "/sys/devices/system/cpu/cpu{cpu_id}/cpufreq/scaling_cur_freq"
                ));
                let freq_mhz = self
                    .read_into_scratch(&freq_path)
                    .ok()
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .map(|khz| (khz / 1000) as u32)
                    .unwrap_or(0);
                self.last_core_freqs.push(freq_mhz);
            }
        }

        let cores: Vec<CpuCoreMetric> = core_pcts
            .into_iter()
            .enumerate()
            .map(|(pos, usage_pct)| {
                let cpu_id = cpu_ids.get(pos).copied().unwrap_or(pos);
                let freq_mhz = self.last_core_freqs.get(pos).copied().unwrap_or(0);
                CpuCoreMetric {
                    index: cpu_id,
                    usage_pct,
                    freq_mhz,
                }
            })
            .collect();

        let avg_freq_mhz = if cores.is_empty() {
            0
        } else {
            let sum: u64 = cores.iter().map(|c| c.freq_mhz as u64).sum();
            (sum / cores.len() as u64) as u32
        };

        let temp_celsius = sensors
            .iter()
            .find(|s| {
                s.kind == SensorKind::Temperature
                    && (s.chip.contains("coretemp")
                        || s.chip.contains("k10temp")
                        || s.chip.contains("zenpower")
                        || s.label.contains("Package")
                        || s.label.contains("Tctl"))
            })
            .map(|s| s.value);

        let power_watts = sensors
            .iter()
            .find(|s| {
                s.kind == SensorKind::PowerWatts
                    && (s.label.contains("PPT")
                        || s.label.contains("package")
                        || s.chip.contains("rapl"))
            })
            .map(|s| s.value);

        Ok((
            CpuSnapshot {
                total_pct: agg_pcts.total_pct,
                user_pct: agg_pcts.user_pct,
                system_pct: agg_pcts.system_pct,
                iowait_pct: agg_pcts.iowait_pct,
                softirq_pct: agg_pcts.softirq_pct,
                steal_pct: agg_pcts.steal_pct,
                ctxt_per_sec,
                intr_per_sec,
                procs_running: kernel_counters.procs_running,
                procs_blocked: kernel_counters.procs_blocked,
                avg_freq_mhz,
                temp_celsius,
                power_watts,
                load_avg,
                cores,
            },
            total_delta_ticks,
        ))
    }

    fn sample_memory() -> CoreResult<MemorySnapshot> {
        let meminfo = fs::read_to_string("/proc/meminfo").map_err(|source| CoreError::Io {
            context: "/proc/meminfo".into(),
            source,
        })?;
        let mut mem = parse_proc_meminfo(&meminfo)?;
        mem.zram = read_zram_aggregate();
        Ok(mem)
    }

    fn sample_psi() -> PsiMetrics {
        let (cpu_some_avg10, _) = fs::read_to_string("/proc/pressure/cpu")
            .map(|s| parse_psi_file(&s))
            .unwrap_or((0.0, 0.0));
        let (mem_some_avg10, mem_full_avg10) = fs::read_to_string("/proc/pressure/memory")
            .map(|s| parse_psi_file(&s))
            .unwrap_or((0.0, 0.0));
        let (io_some_avg10, io_full_avg10) = fs::read_to_string("/proc/pressure/io")
            .map(|s| parse_psi_file(&s))
            .unwrap_or((0.0, 0.0));

        PsiMetrics {
            cpu_some_avg10,
            mem_some_avg10,
            mem_full_avg10,
            io_some_avg10,
            io_full_avg10,
        }
    }

    fn sample_processes(
        &mut self,
        total_cpu_delta_ticks: u64,
        elapsed_ms: u64,
    ) -> Vec<ProcessEntry> {
        let Ok(proc_dir) = fs::read_dir("/proc") else {
            return Vec::new();
        };

        let mut alive = HashSet::new();
        let mut entries = Vec::with_capacity(256);

        for dir_entry in proc_dir.flatten() {
            let file_name = dir_entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            if !name_str.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(pid) = name_str.parse::<u32>() else {
                continue;
            };

            let proc_path = dir_entry.path();
            let stat_path = proc_path.join("stat");
            let Ok(stat_text) = self.read_into_scratch(&stat_path) else {
                continue;
            };
            let Ok(stat) = parse_proc_pid_stat(stat_text) else {
                continue;
            };

            let id = ProcessIdentity {
                pid,
                start_time_ticks: stat.start_time_ticks,
            };
            alive.insert(id);

            let is_kernel_thread = stat.ppid == 2 || pid == 2;

            let (mem_rss_bytes, mem_private_bytes) = if is_kernel_thread {
                (0, 0)
            } else {
                let page_size = self.page_size;
                let statm_path = proc_path.join("statm");
                self.read_into_scratch(&statm_path)
                    .ok()
                    .and_then(|txt| parse_proc_pid_statm(txt, page_size).ok())
                    .unwrap_or((0, 0))
            };

            let cpu_pct = self.delta.update_process_cpu(
                id,
                stat.utime.saturating_add(stat.stime),
                total_cpu_delta_ticks,
            );

            let meta = if let Some(cached) = self.static_cache.get(&id) {
                Arc::clone(cached)
            } else {
                let built = Arc::new(self.load_process_static_meta(
                    &proc_path,
                    &stat.comm,
                    is_kernel_thread,
                ));
                self.static_cache.insert(id, Arc::clone(&built));
                built
            };

            let (disk_read_bps, disk_write_bps) = if is_kernel_thread || meta.io_denied {
                (0, 0)
            } else {
                let io_path = proc_path.join("io");
                self.read_into_scratch(&io_path)
                    .ok()
                    .map(parse_proc_pid_io)
                    .map(|io| self.delta.update_process_io(id, io, elapsed_ms))
                    .unwrap_or((0, 0))
            };

            entries.push(ProcessEntry {
                id,
                ppid: stat.ppid,
                uid: meta.uid,
                user: meta.user.clone(),
                name: stat.comm,
                display_name: meta.display_name.clone(),
                exe: meta.exe.clone(),
                cmdline: meta.cmdline.clone(),
                cgroup_path: meta.cgroup_path.clone(),
                origin: meta.origin.clone(),
                state: stat.state,
                cpu_pct,
                mem_private_bytes,
                mem_rss_bytes,
                disk_read_bps,
                disk_write_bps,
                gpu_pct: 0.0,
                gpu_mem_bytes: 0,
                threads: stat.num_threads,
                nice: stat.nice,
            });
        }

        self.static_cache.retain_alive(&alive);
        self.delta.retain_processes(&alive);
        entries
    }

    fn load_process_static_meta(
        &self,
        proc_path: &Path,
        comm: &str,
        is_kernel_thread: bool,
    ) -> ProcessStaticMeta {
        let uid = fs::metadata(proc_path).map(|m| m.uid()).unwrap_or(0);
        let user = self
            .uid_cache
            .get(&uid)
            .cloned()
            .unwrap_or_else(|| uid.to_string());

        let exe = fs::read_link(proc_path.join("exe"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned());

        let cmdline = fs::read(proc_path.join("cmdline"))
            .ok()
            .map(|bytes| {
                bytes
                    .split(|&b| b == 0)
                    .filter(|s| !s.is_empty())
                    .map(|s| String::from_utf8_lossy(s).into_owned())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();

        let (cgroup_path, origin) = fs::read_to_string(proc_path.join("cgroup"))
            .map(|s| parse_cgroup_v2_origin(&s))
            .unwrap_or((None, ProcessOrigin::CliProcess));

        let display_name = derive_display_name(comm, &origin);
        let io_denied = is_kernel_thread
            || matches!(
                File::open(proc_path.join("io")),
                Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied
            );

        ProcessStaticMeta {
            uid,
            user,
            display_name,
            exe,
            cmdline,
            cgroup_path,
            origin,
            io_denied,
        }
    }

    fn sample_disks(&mut self, elapsed_ms: u64) -> Vec<DiskSnapshot> {
        let Ok(content) = fs::read_to_string("/proc/diskstats") else {
            return Vec::new();
        };
        let mut mounts_map = read_disk_mounts_map();
        parse_proc_diskstats(&content)
            .into_iter()
            .map(|(name, counters)| {
                let metrics = self.delta.update_disk_metrics(&name, counters, elapsed_ms);
                let meta = self.hw_catalog.disk_meta(&name);
                let model = meta.model.clone();
                let kind = meta.kind.clone();
                let total_bytes = meta.total_bytes;
                let interface = meta.interface.clone();
                let pcie_link = meta.pcie_link.clone();
                let firmware_rev = meta.firmware_rev.clone();
                let serial = meta.serial.clone();
                let io_scheduler = meta.io_scheduler.clone();
                let logical_block_size = meta.logical_block_size;
                let physical_block_size = meta.physical_block_size;
                let queue_depth = meta.queue_depth;
                let trim_supported = meta.trim_supported;
                let temp_celsius = meta
                    .hwmon_temp_path
                    .as_deref()
                    .and_then(read_disk_hwmon_temp);
                let mount_points = mounts_map.remove(&name).unwrap_or_default();
                DiskSnapshot {
                    name,
                    model,
                    kind,
                    total_bytes,
                    read_bps: metrics.read_bps,
                    write_bps: metrics.write_bps,
                    busy_pct: metrics.busy_pct,
                    temp_celsius,
                    smart_health_pct: None,
                    interface,
                    pcie_link,
                    firmware_rev,
                    serial,
                    io_scheduler,
                    logical_block_size,
                    physical_block_size,
                    queue_depth,
                    trim_supported,
                    read_iops: metrics.read_iops,
                    write_iops: metrics.write_iops,
                    avg_latency_ms: metrics.avg_latency_ms,
                    in_flight: metrics.in_flight,
                    mount_points,
                }
            })
            .collect()
    }

    fn sample_networks(&mut self, elapsed_ms: u64) -> Vec<NetworkSnapshot> {
        let Ok(content) = fs::read_to_string("/proc/net/dev") else {
            return Vec::new();
        };
        let ip_details = read_interface_ip_details();
        let wireless_map = fs::read_to_string("/proc/net/wireless")
            .map(|s| parse_proc_net_wireless(&s))
            .unwrap_or_default();
        parse_proc_net_dev(&content)
            .into_iter()
            .map(|(interface, counters)| {
                let net_m = self
                    .delta
                    .update_net_metrics(&interface, counters, elapsed_ms);
                let operstate = read_trimmed(&format!("/sys/class/net/{interface}/operstate"))
                    .unwrap_or_default();
                let is_up = operstate == "up" || (interface == "lo" && operstate == "unknown");
                let link_speed_mbps = read_trimmed(&format!("/sys/class/net/{interface}/speed"))
                    .and_then(|s| s.parse::<i32>().ok())
                    .filter(|&v| v > 0)
                    .map(|v| v as u32);
                let (ipv4, ipv4_cidr, ipv6) = ip_details
                    .get(&interface)
                    .cloned()
                    .unwrap_or((None, None, None));
                let mtu = read_interface_mtu(&interface);
                let wifi_signal_dbm = wireless_map.get(&interface).copied();
                let meta = self.hw_catalog.net_meta(&interface);
                NetworkSnapshot {
                    interface,
                    model: meta.model.clone(),
                    is_virtual: meta.is_virtual,
                    rx_bps: net_m.rx_bps,
                    tx_bps: net_m.tx_bps,
                    is_up,
                    link_speed_mbps,
                    driver: meta.driver.clone(),
                    ipv4,
                    ipv4_cidr,
                    ipv6,
                    mtu,
                    rx_pps: net_m.rx_pps,
                    tx_pps: net_m.tx_pps,
                    rx_errors: counters.rx_errors,
                    tx_errors: counters.tx_errors,
                    rx_drops: counters.rx_drops,
                    tx_drops: counters.tx_drops,
                    wifi_signal_dbm,
                    mac_address: meta.mac_address.clone(),
                }
            })
            .collect()
    }

    fn sample_drm_gpus(&self, sensors: &[SensorReading]) -> Vec<GpuSnapshot> {
        let mut gpus = Vec::with_capacity(self.hw_catalog.gpus.len());
        for card in &self.hw_catalog.gpus {
            let busy_pct = read_trimmed(&card.dev_path.join("gpu_busy_percent").to_string_lossy())
                .and_then(|s| s.parse::<f32>().ok())
                .unwrap_or(0.0);
            let vram_used_bytes =
                read_trimmed(&card.dev_path.join("mem_info_vram_used").to_string_lossy())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
            let vram_total_bytes =
                read_trimmed(&card.dev_path.join("mem_info_vram_total").to_string_lossy())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);

            let same_driver_count = self
                .hw_catalog
                .gpus
                .iter()
                .filter(|other| other.driver == card.driver)
                .count();

            // Read per-card temperature & power directly from this card's own hwmon directory
            // so dual-GPU setups (e.g. Ryzen iGPU + Radeon dGPU) never mix sensor readings.
            let temp_celsius = card
                .hwmon_dir
                .as_deref()
                .and_then(read_gpu_hwmon_temp)
                .or_else(|| {
                    (same_driver_count == 1)
                        .then(|| {
                            sensors
                                .iter()
                                .find(|s| {
                                    s.kind == SensorKind::Temperature
                                        && s.chip.contains(&card.driver)
                                })
                                .map(|s| s.value)
                        })
                        .flatten()
                });
            let power_watts = card
                .hwmon_dir
                .as_deref()
                .and_then(read_gpu_hwmon_power)
                .or_else(|| {
                    (same_driver_count == 1)
                        .then(|| {
                            sensors
                                .iter()
                                .find(|s| {
                                    s.kind == SensorKind::PowerWatts
                                        && s.chip.contains(&card.driver)
                                })
                                .map(|s| s.value)
                        })
                        .flatten()
                });

            let fan_rpm = card.hwmon_dir.as_deref().and_then(read_gpu_hwmon_fan_rpm);
            let pcie_link = read_pcie_link(&card.dev_path);
            let pcie_max_link = read_pcie_max_link(&card.dev_path);
            let rebar_enabled = read_gpu_rebar_enabled(&card.dev_path);

            gpus.push(GpuSnapshot {
                id: card.id.clone(),
                name: card.resolved_name.clone(),
                vendor: card.vendor.clone(),
                driver: card.driver.clone(),
                busy_pct,
                vram_used_bytes,
                vram_total_bytes,
                temp_celsius,
                power_watts,
                is_discrete: None,
                pcie_link,
                pcie_max_link,
                rebar_enabled,
                fan_rpm,
            });
        }
        gpus
    }
}

impl SystemBackend for LinuxBackend {
    fn static_info(&self) -> CoreResult<HostStaticInfo> {
        if let Some(info) = &self.cached_static {
            return Ok(info.clone());
        }
        Self::collect_static_info()
    }

    fn sample(&mut self, mask: SampleMask) -> CoreResult<SystemSnapshot> {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let elapsed_ms = self.delta.advance_timestamp(now_ms);

        if mask.sensors || self.last_sensors.is_empty() {
            self.last_sensors = sample_hwmon_sensors();
            self.last_battery = sample_battery();
        }
        let sensors = self.last_sensors.clone();
        let battery = self.last_battery.clone();

        let (cpu, total_cpu_delta_ticks) =
            self.sample_cpu(&sensors, mask.sensors || mask.disks_and_net, elapsed_ms)?;
        let memory = Self::sample_memory()?;
        let psi = Self::sample_psi();
        let uptime_secs = fs::read_to_string("/proc/uptime")
            .map(|s| parse_proc_uptime(&s))
            .unwrap_or(0);

        let (gpus, nvml_proc_vram) = if mask.gpu || self.last_gpus.is_empty() {
            let mut gpus = self.sample_drm_gpus(&sensors);
            let mut proc_vram = HashMap::new();
            if let Some(nvml) = &self.nvml {
                let (nvml_gpus, nvml_vram) = nvml.sample();
                proc_vram = nvml_vram;
                if !nvml_gpus.is_empty() {
                    // Replace stub NVIDIA DRM sysfs entries with full NVML telemetry while
                    // preserving non-NVIDIA (AMD/Intel) DRM GPUs in hybrid setups.
                    gpus.retain(|g| g.vendor != "NVIDIA" && g.driver != "nvidia");
                    gpus.extend(nvml_gpus);
                }
            }
            // Classify discrete vs integrated GPUs and sort discrete GPUs first.
            classify_and_sort_gpus(&mut gpus);
            self.last_gpus = gpus.clone();
            (gpus, proc_vram)
        } else {
            (self.last_gpus.clone(), HashMap::new())
        };
        self.io_elapsed_ms = self.io_elapsed_ms.saturating_add(elapsed_ms);
        let (disks, networks) = if mask.disks_and_net
            || (self.last_disks.is_empty() && self.last_networks.is_empty())
        {
            let io_elapsed_ms = std::mem::take(&mut self.io_elapsed_ms);
            let disks = self.sample_disks(io_elapsed_ms);
            let networks = self.sample_networks(io_elapsed_ms);
            self.last_disks = disks.clone();
            self.last_networks = networks.clone();
            (disks, networks)
        } else {
            (self.last_disks.clone(), self.last_networks.clone())
        };
        let mut processes = if mask.processes {
            self.sample_processes(total_cpu_delta_ticks, elapsed_ms)
        } else {
            Vec::new()
        };
        if mask.gpu && !processes.is_empty() {
            let scan_fdinfo = gpus
                .iter()
                .any(|g| g.vendor != "NVIDIA" && g.driver != "nvidia")
                || self.nvml.is_none();
            let fdinfo_gpu = if scan_fdinfo {
                let proc_specs: Vec<(ProcessIdentity, u64)> =
                    processes.iter().map(|p| (p.id, p.mem_rss_bytes)).collect();
                self.fdinfo_tracker.sample_process_gpu(&proc_specs)
            } else {
                HashMap::new()
            };
            for proc in &mut processes {
                if let Some(&(gpu_pct, vram_bytes)) = fdinfo_gpu.get(&proc.id) {
                    proc.gpu_pct = gpu_pct;
                    proc.gpu_mem_bytes = vram_bytes;
                }
                if let Some(&nvml_vram) = nvml_proc_vram.get(&proc.id.pid) {
                    proc.gpu_mem_bytes = proc.gpu_mem_bytes.saturating_add(nvml_vram);
                }
            }
        }

        Ok(SystemSnapshot {
            timestamp_ms: now_ms,
            uptime_secs,
            cpu,
            memory,
            psi,
            gpus,
            disks,
            networks,
            sensors,
            battery,
            processes,
        })
    }

    fn inspect_process_detail(&self, id: ProcessIdentity) -> CoreResult<ProcessMemoryDetail> {
        verify_linux_process_identity(id)?;

        let proc_dir = PathBuf::from(format!("/proc/{}", id.pid));
        let rollup_text = fs::read_to_string(proc_dir.join("smaps_rollup")).map_err(|source| {
            if source.kind() == std::io::ErrorKind::PermissionDenied {
                CoreError::PermissionDenied(format!("cannot read /proc/{}/smaps_rollup", id.pid))
            } else {
                CoreError::Io {
                    context: format!("/proc/{}/smaps_rollup", id.pid),
                    source,
                }
            }
        })?;
        let rollup = parse_smaps_rollup(&rollup_text)?;

        let mut open_fds = 0_usize;
        let mut open_files_preview = Vec::new();
        if let Ok(fd_dir) = fs::read_dir(proc_dir.join("fd")) {
            for entry in fd_dir.flatten() {
                open_fds += 1;
                if open_files_preview.len() < 16
                    && let Ok(target) = fs::read_link(entry.path())
                {
                    open_files_preview.push(target.to_string_lossy().into_owned());
                }
            }
        }

        let cwd = fs::read_link(proc_dir.join("cwd"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned());

        let mut environ = Vec::new();
        if let Ok(raw_env) = fs::read(proc_dir.join("environ")) {
            for slice in raw_env.split(|&b| b == 0) {
                if slice.is_empty() {
                    continue;
                }
                let entry_str = String::from_utf8_lossy(slice);
                if let Some((key, value)) = entry_str.split_once('=')
                    && !key.is_empty()
                {
                    environ.push((key.to_string(), sanitize_env_var(key, value)));
                }
            }
            environ.sort_by(|a, b| a.0.cmp(&b.0));
            environ.truncate(40);
        }

        Ok(ProcessMemoryDetail {
            id,
            rss_bytes: rollup.rss_bytes,
            pss_bytes: rollup.pss_bytes,
            private_bytes: rollup.private_bytes,
            shared_bytes: rollup.shared_bytes,
            swap_bytes: rollup.swap_bytes,
            open_fds,
            open_files_preview,
            cwd,
            environ,
        })
    }

    fn list_sockets(&self) -> CoreResult<Vec<NetworkSocketEntry>> {
        let inode_map = build_socket_inode_map();
        let mut result = Vec::new();

        let sources = [
            ("/proc/net/tcp", SocketProtocol::Tcp),
            ("/proc/net/tcp6", SocketProtocol::Tcp6),
            ("/proc/net/udp", SocketProtocol::Udp),
            ("/proc/net/udp6", SocketProtocol::Udp6),
        ];

        for (path, proto) in sources {
            let Ok(content) = fs::read_to_string(path) else {
                continue;
            };
            for raw in parse_proc_net_sockets(&content, proto) {
                let (pid, process_name) = inode_map
                    .get(&raw.inode)
                    .map(|(p, n)| (Some(*p), Some(n.clone())))
                    .unwrap_or((None, None));
                result.push(NetworkSocketEntry {
                    protocol: raw.protocol,
                    local_addr: raw.local_addr,
                    local_port: raw.local_port,
                    remote_addr: raw.remote_addr,
                    remote_port: raw.remote_port,
                    state: raw.state,
                    pid,
                    process_name,
                });
            }
        }

        Ok(result)
    }

    fn list_services(&self) -> CoreResult<Vec<SystemdUnit>> {
        let mut units = Vec::new();
        units.extend(query_systemctl_units(ServiceScope::System));
        units.extend(query_systemctl_units(ServiceScope::User));
        Ok(units)
    }

    fn list_startup_entries(&self) -> CoreResult<Vec<StartupEntry>> {
        let mut entries = Vec::new();
        collect_autostart_dir(Path::new("/etc/xdg/autostart"), true, &mut entries);

        let user_dir = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|base| base.join("autostart"));
        if let Some(dir) = user_dir {
            collect_autostart_dir(&dir, false, &mut entries);
        }

        Ok(entries)
    }

    fn find_file_locks(&self, target: &Path) -> CoreResult<Vec<FileLockMatch>> {
        let canonical = fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
        let target_str = canonical.to_string_lossy().into_owned();
        let target_inode = fs::metadata(&canonical).ok().map(|m| m.ino());

        let kernel_locks = fs::read_to_string("/proc/locks")
            .map(|s| parse_proc_locks(&s))
            .unwrap_or_default();

        let mut matches = Vec::new();
        let Ok(proc_dir) = fs::read_dir("/proc") else {
            return Ok(matches);
        };

        for entry in proc_dir.flatten() {
            let fname = entry.file_name();
            let Some(pid_str) = fname.to_str() else {
                continue;
            };
            if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(pid) = pid_str.parse::<u32>() else {
                continue;
            };
            let proc_path = entry.path();
            let Ok(stat_text) = fs::read_to_string(proc_path.join("stat")) else {
                continue;
            };
            let Ok(stat) = parse_proc_pid_stat(&stat_text) else {
                continue;
            };
            let id = ProcessIdentity {
                pid,
                start_time_ticks: stat.start_time_ticks,
            };

            let lock_mode_for_pid = target_inode.and_then(|ino| {
                kernel_locks
                    .iter()
                    .find(|l| l.pid == pid && l.inode == ino)
                    .map(|l| l.mode.clone())
            });

            if let Ok(fd_dir) = fs::read_dir(proc_path.join("fd")) {
                for fd_entry in fd_dir.flatten() {
                    if let Ok(link) = fs::read_link(fd_entry.path()) {
                        let link_str = link.to_string_lossy();
                        if link_str == target_str || link_str.starts_with(&target_str) {
                            let fd_num = fd_entry.file_name().to_string_lossy().into_owned();
                            matches.push(FileLockMatch {
                                id,
                                process_name: stat.comm.clone(),
                                fd_or_map: format!("fd:{fd_num}"),
                                matched_path: link_str.into_owned(),
                                lock_mode: lock_mode_for_pid
                                    .clone()
                                    .unwrap_or_else(|| "OPEN".into()),
                            });
                        }
                    }
                }
            }

            if let Ok(maps_text) = fs::read_to_string(proc_path.join("maps")) {
                for mapped in parse_proc_pid_maps_paths(&maps_text) {
                    if mapped == target_str || mapped.starts_with(&target_str) {
                        matches.push(FileLockMatch {
                            id,
                            process_name: stat.comm.clone(),
                            fd_or_map: "mmap".into(),
                            matched_path: mapped,
                            lock_mode: lock_mode_for_pid.clone().unwrap_or_else(|| "MMAP".into()),
                        });
                    }
                }
            }
        }

        Ok(matches)
    }

    fn boot_timing(&self) -> CoreResult<BootTimingReport> {
        let output = match Command::new("systemd-analyze").output() {
            Ok(out) => out,
            Err(_) => {
                return Ok(BootTimingReport {
                    available: false,
                    note: Some("systemd-analyze is not available on this system".into()),
                    ..Default::default()
                });
            }
        };

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);

        if !output.status.success() {
            let detail = stderr
                .lines()
                .chain(stdout.lines())
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("systemd-analyze exited with an error");
            return Ok(BootTimingReport {
                available: false,
                note: Some(detail.to_string()),
                ..Default::default()
            });
        }

        let Some(mut report) = parse_systemd_analyze_summary(&stdout) else {
            return Ok(BootTimingReport {
                available: false,
                note: Some("Boot timing unavailable (containerized or boot incomplete)".into()),
                ..Default::default()
            });
        };

        if let Ok(blame_out) = Command::new("systemd-analyze").arg("blame").output()
            && blame_out.status.success()
        {
            let blame_stdout = String::from_utf8_lossy(&blame_out.stdout);
            report.top_units = parse_systemd_analyze_blame(&blame_stdout, 25);
        }

        Ok(report)
    }
}

impl ProcessController for LinuxProcessController {
    fn send_signal(&self, id: ProcessIdentity, signal: ProcessSignal) -> CoreResult<()> {
        verify_linux_process_identity(id)?;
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
        verify_linux_process_identity(id)?;
        let clamped = nice.clamp(-20, 19);
        let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, id.pid as libc::id_t, clamped) };
        if rc == 0 {
            Ok(())
        } else {
            let err = std::io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::ESRCH) => Err(CoreError::ProcessNotFound(id.pid)),
                Some(libc::EPERM) | Some(libc::EACCES) => {
                    let nice_str = clamped.to_string();
                    let pid_str = id.pid.to_string();
                    match Command::new("pkexec")
                        .args(["renice", "-n", &nice_str, "-p", &pid_str])
                        .output()
                    {
                        Ok(out) if out.status.success() => Ok(()),
                        Ok(out) => {
                            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                            Err(CoreError::PermissionDenied(if stderr.is_empty() {
                                format!("insufficient privileges to renice PID {}", id.pid)
                            } else {
                                stderr
                            }))
                        }
                        Err(_) => Err(CoreError::PermissionDenied(format!(
                            "insufficient privileges to renice PID {}",
                            id.pid
                        ))),
                    }
                }
                _ => Err(CoreError::Io {
                    context: format!("setpriority({}, {clamped})", id.pid),
                    source: err,
                }),
            }
        }
    }

    fn set_cpu_affinity(&self, id: ProcessIdentity, cores: &[usize]) -> CoreResult<()> {
        if cores.is_empty() {
            return Err(CoreError::Backend(
                "CPU affinity core list must not be empty".into(),
            ));
        }
        verify_linux_process_identity(id)?;
        #[cfg(target_os = "linux")]
        {
            let rc = unsafe {
                let mut set: libc::cpu_set_t = std::mem::zeroed();
                libc::CPU_ZERO(&mut set);
                for &core in cores {
                    libc::CPU_SET(core, &mut set);
                }
                libc::sched_setaffinity(
                    id.pid as libc::pid_t,
                    std::mem::size_of::<libc::cpu_set_t>(),
                    &set,
                )
            };
            if rc == 0 {
                Ok(())
            } else {
                let err = std::io::Error::last_os_error();
                match err.raw_os_error() {
                    Some(libc::ESRCH) => Err(CoreError::ProcessNotFound(id.pid)),
                    Some(libc::EPERM) => Err(CoreError::PermissionDenied(format!(
                        "insufficient privileges to set CPU affinity for PID {}",
                        id.pid
                    ))),
                    _ => Err(CoreError::Io {
                        context: format!("sched_setaffinity({})", id.pid),
                        source: err,
                    }),
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = cores;
            Err(CoreError::Unsupported(
                "sched_setaffinity is only supported on Linux".into(),
            ))
        }
    }

    fn set_ionice(&self, id: ProcessIdentity, class: IoPriorityClass, level: u8) -> CoreResult<()> {
        verify_linux_process_identity(id)?;
        let args = build_ionice_args(id.pid, class, level);
        let output = Command::new("ionice")
            .args(&args)
            .output()
            .map_err(|source| CoreError::Io {
                context: format!("ionice {}", args.join(" ")),
                source,
            })?;
        if output.status.success() {
            return Ok(());
        }

        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let lower = stderr.to_ascii_lowercase();
        if lower.contains("no such process") || lower.contains("esrch") {
            return Err(CoreError::ProcessNotFound(id.pid));
        }

        if lower.contains("not permitted")
            || lower.contains("permission")
            || lower.contains("eperm")
            || lower.contains("access denied")
        {
            match Command::new("pkexec").arg("ionice").args(&args).output() {
                Ok(pk_out) if pk_out.status.success() => return Ok(()),
                Ok(pk_out) => {
                    let pk_stderr = String::from_utf8_lossy(&pk_out.stderr).trim().to_string();
                    return Err(CoreError::PermissionDenied(if pk_stderr.is_empty() {
                        format!(
                            "insufficient privileges to set I/O priority for PID {}",
                            id.pid
                        )
                    } else {
                        pk_stderr
                    }));
                }
                Err(_) => {
                    return Err(CoreError::PermissionDenied(if stderr.is_empty() {
                        format!(
                            "insufficient privileges to set I/O priority for PID {}",
                            id.pid
                        )
                    } else {
                        stderr
                    }));
                }
            }
        }

        Err(CoreError::Backend(format!(
            "ionice failed for PID {}: {}",
            id.pid,
            if stderr.is_empty() {
                "unknown error"
            } else {
                &stderr
            }
        )))
    }
}

impl ServiceController for LinuxServiceController {
    fn start(&self, unit: &str, scope: ServiceScope) -> CoreResult<()> {
        run_systemctl_action("start", unit, scope)
    }

    fn stop(&self, unit: &str, scope: ServiceScope) -> CoreResult<()> {
        run_systemctl_action("stop", unit, scope)
    }

    fn restart(&self, unit: &str, scope: ServiceScope) -> CoreResult<()> {
        run_systemctl_action("restart", unit, scope)
    }

    fn disable_unit(&self, unit: &str, scope: ServiceScope) -> CoreResult<()> {
        match scope {
            ServiceScope::User => run_systemctl_action("disable", unit, scope),
            ServiceScope::System => {
                let output = Command::new("pkexec")
                    .args(["systemctl", "disable", unit])
                    .output()
                    .map_err(|source| CoreError::Io {
                        context: format!("pkexec systemctl disable {unit}"),
                        source,
                    })?;
                if output.status.success() {
                    Ok(())
                } else {
                    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                    let lower = stderr.to_ascii_lowercase();
                    if lower.contains("access denied")
                        || lower.contains("permission")
                        || lower.contains("not authorized")
                        || lower.contains("dismissed")
                    {
                        Err(CoreError::PermissionDenied(stderr))
                    } else {
                        Err(CoreError::Backend(format!(
                            "pkexec systemctl disable {unit} failed: {stderr}"
                        )))
                    }
                }
            }
        }
    }

    fn read_service_logs(
        &self,
        unit: &str,
        scope: ServiceScope,
        lines: usize,
    ) -> CoreResult<String> {
        let mut cmd = Command::new("journalctl");
        if scope == ServiceScope::User {
            cmd.arg("--user");
        }
        let line_count = lines.clamp(10, 200).to_string();
        cmd.args([
            "-u",
            unit,
            "-n",
            &line_count,
            "--no-pager",
            "-o",
            "short-iso",
        ]);
        let output = cmd.output().map_err(|source| CoreError::Io {
            context: format!("journalctl -u {unit}"),
            source,
        })?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        if !stdout.trim().is_empty() {
            Ok(stdout)
        } else {
            Ok(String::from_utf8_lossy(&output.stderr).into_owned())
        }
    }

    fn set_startup_enabled(&self, entry: &StartupEntry, enabled: bool) -> CoreResult<()> {
        let user_dir = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|base| base.join("autostart"))
            .ok_or_else(|| {
                CoreError::Backend("cannot resolve user XDG autostart directory".into())
            })?;
        apply_xdg_autostart_toggle(&user_dir, entry, enabled)
    }
}

/// Automatically masks sensitive environment variable values before returning them to the UI.
fn sanitize_env_var(key: &str, value: &str) -> String {
    const SENSITIVE_MARKERS: [&str; 8] = [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASS",
        "AUTH",
        "CREDENTIAL",
        "COOKIE",
        "PRIVATE",
    ];
    let upper = key.to_ascii_uppercase();
    if SENSITIVE_MARKERS
        .iter()
        .any(|marker| upper.contains(marker))
    {
        "••••••••".to_string()
    } else {
        value.to_string()
    }
}

/// Toggles an XDG autostart `.desktop` entry by writing/updating a user-level override in
/// `user_autostart_dir` with `Hidden=true` (disabled) or `Hidden=false` (enabled).
fn apply_xdg_autostart_toggle(
    user_autostart_dir: &Path,
    entry: &StartupEntry,
    enabled: bool,
) -> CoreResult<()> {
    let filename = Path::new(&entry.source_path)
        .file_name()
        .filter(|n| !n.is_empty())
        .ok_or_else(|| {
            CoreError::Backend(format!(
                "invalid startup entry source path: {}",
                entry.source_path
            ))
        })?;

    fs::create_dir_all(user_autostart_dir).map_err(|source| CoreError::Io {
        context: format!("create {}", user_autostart_dir.display()),
        source,
    })?;

    let target_path = user_autostart_dir.join(filename);
    let base_content = if target_path.exists() {
        fs::read_to_string(&target_path).map_err(|source| CoreError::Io {
            context: format!("read {}", target_path.display()),
            source,
        })?
    } else if let Ok(orig) = fs::read_to_string(&entry.source_path) {
        orig
    } else {
        format!(
            "[Desktop Entry]\nType=Application\nName={}\nExec={}\n",
            entry.name, entry.exec
        )
    };

    let hidden_line = if enabled {
        "Hidden=false"
    } else {
        "Hidden=true"
    };
    let gnome_enabled_line = if enabled {
        "X-GNOME-Autostart-enabled=true"
    } else {
        "X-GNOME-Autostart-enabled=false"
    };

    let mut out_lines: Vec<String> = Vec::new();
    let mut in_desktop_entry = false;
    let mut saw_desktop_entry = false;
    let mut wrote_hidden = false;

    for raw_line in base_content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_desktop_entry && !wrote_hidden {
                out_lines.push(hidden_line.to_string());
                wrote_hidden = true;
            }
            in_desktop_entry = trimmed == "[Desktop Entry]";
            if in_desktop_entry {
                saw_desktop_entry = true;
            }
            out_lines.push(raw_line.to_string());
            continue;
        }

        if in_desktop_entry && let Some((key, _)) = trimmed.split_once('=') {
            let key = key.trim();
            if key == "Hidden" {
                if !wrote_hidden {
                    out_lines.push(hidden_line.to_string());
                    wrote_hidden = true;
                }
                continue;
            }
            if key == "X-GNOME-Autostart-enabled" {
                out_lines.push(gnome_enabled_line.to_string());
                continue;
            }
        }

        out_lines.push(raw_line.to_string());
    }

    if !saw_desktop_entry {
        out_lines.push("[Desktop Entry]".to_string());
        out_lines.push("Type=Application".to_string());
        out_lines.push(format!("Name={}", entry.name));
        out_lines.push(format!("Exec={}", entry.exec));
        out_lines.push(hidden_line.to_string());
    } else if !wrote_hidden {
        out_lines.push(hidden_line.to_string());
    }

    let mut rendered = out_lines.join("\n");
    rendered.push('\n');

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_name = format!(
        ".coolview-{}-{}-{nonce}.tmp",
        filename.to_string_lossy(),
        std::process::id()
    );
    let tmp_path = user_autostart_dir.join(tmp_name);

    fs::write(&tmp_path, rendered.as_bytes()).map_err(|source| CoreError::Io {
        context: format!("write {}", tmp_path.display()),
        source,
    })?;
    fs::rename(&tmp_path, &target_path).map_err(|source| {
        let _ = fs::remove_file(&tmp_path);
        CoreError::Io {
            context: format!("rename {} -> {}", tmp_path.display(), target_path.display()),
            source,
        }
    })?;

    Ok(())
}

/// Verifies that `id.pid` still exists and has the exact `start_time_ticks` before mutating it.
fn verify_linux_process_identity(id: ProcessIdentity) -> CoreResult<()> {
    let stat_text = fs::read_to_string(format!("/proc/{}/stat", id.pid))
        .map_err(|_| CoreError::ProcessNotFound(id.pid))?;
    let stat = parse_proc_pid_stat(&stat_text).map_err(|_| CoreError::ProcessNotFound(id.pid))?;
    if stat.start_time_ticks != id.start_time_ticks {
        return Err(CoreError::ProcessNotFound(id.pid));
    }
    Ok(())
}

fn read_trimmed(path: &str) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn read_os_pretty_name() -> Option<String> {
    let content = fs::read_to_string("/etc/os-release").ok()?;
    for line in content.lines() {
        if let Some(val) = line.strip_prefix("PRETTY_NAME=") {
            return Some(val.trim().trim_matches('"').to_string());
        }
    }
    None
}

struct ResolvedCpuTopology {
    model: String,
    physical_cores: usize,
    logical_cores: usize,
    physical_core_map: Vec<CpuPhysicalCoreMap>,
    ccd_labels: Vec<String>,
}

/// 4-layer authoritative Linux CPU topology resolver:
/// 1. `sysfs` L1 cache shared domain (`cache/index0/shared_cpu_list`) + `core_cpus_list`/`thread_siblings_list`
///    + L3 cache CCD clustering (`cache/index3/shared_cpu_list` + asymmetric 3D V-Cache detection)
/// 2. `lscpu -p=CPU,CORE,SOCKET` cross-check when sysfs is missing or inconsistent with SMT
/// 3. `/sys/devices/system/cpu/smt/active` + CPUID brand `"N-Core"` sanity cross-check
/// 4. `/proc/cpuinfo` fallback
fn read_cpu_topology() -> ResolvedCpuTopology {
    let cpuinfo = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let (mut model, cpuinfo_physical, cpuinfo_logical) = parse_proc_cpuinfo_topology(&cpuinfo);
    if model.is_empty()
        && let Some(fallback) = query_lscpu_model_name().or_else(read_device_tree_model)
    {
        model = fallback;
    }
    let cpu_root = Path::new("/sys/devices/system/cpu");
    let smt_active = read_sysfs_smt_active(cpu_root);

    let sysfs = read_sysfs_cpu_topology_detailed(cpu_root);
    let sysfs_single_thread_cores = sysfs
        .as_ref()
        .map(|s| s.single_thread_cores)
        .unwrap_or(false);
    let mut physical = sysfs
        .as_ref()
        .map(|s| s.physical_cores)
        .unwrap_or(cpuinfo_physical);
    let mut logical = sysfs
        .as_ref()
        .map(|s| s.logical_cores)
        .unwrap_or(cpuinfo_logical);
    let mut core_map = sysfs
        .as_ref()
        .map(|s| s.physical_core_map.clone())
        .unwrap_or_default();
    let mut ccd_labels = sysfs
        .as_ref()
        .map(|s| s.ccd_labels.clone())
        .unwrap_or_default();

    if logical == 0 {
        logical = cpuinfo_logical;
    }
    if logical == 0 {
        logical = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
    }

    let brand_cores = parse_brand_core_count(&model);

    // Layer 2: Cross-check with `lscpu -a -p=CPU,CORE,SOCKET,L3` if sysfs missed, conflicts with SMT,
    // or failed to separate multi-CCD L3 domains on a multi-CCD AMD processor.
    let amd_expected = infer_amd_ccd_topology(&model, physical.max(logical / 2));
    let missing_expected_ccds = amd_expected.is_some() && ccd_labels.len() < 2;
    let smt_mismatch = (smt_active == Some(true)
        && !sysfs_single_thread_cores
        && brand_cores != Some(physical)
        && (physical == logical || physical * 2 < logical))
        || (smt_active == Some(false) && physical != logical);
    let suspicious = physical == 0 || smt_mismatch || missing_expected_ccds;
    if suspicious
        && let Some((lscpu_phys, lscpu_log, lscpu_map, lscpu_ccd_labels)) = query_lscpu_topology()
    {
        if lscpu_log > 0 {
            logical = logical.max(lscpu_log);
        }
        if lscpu_phys > 0 && (physical == 0 || (smt_mismatch && lscpu_phys >= physical)) {
            physical = lscpu_phys;
            if core_map.len() != physical && !lscpu_map.is_empty() {
                core_map = lscpu_map.clone();
            }
        }
        if ccd_labels.len() < 2 && lscpu_ccd_labels.len() >= 2 {
            if core_map.len() == lscpu_map.len() {
                for (dst, src) in core_map.iter_mut().zip(lscpu_map.iter()) {
                    dst.ccd_index = src.ccd_index;
                }
            } else if !lscpu_map.is_empty() && lscpu_map.len() == physical {
                core_map = lscpu_map;
            }
            ccd_labels = lscpu_ccd_labels;
        }
    }

    // Layer 3: Cross-check with `/sys/devices/system/cpu/smt/active` & CPUID brand `"N-Core"`.
    // Never halve `physical` when sysfs already confirmed 1 thread per core (e.g. SMT disabled or
    // 16-vCPU VM) or when `physical` already matches the explicit CPUID brand core count (`16-Core`).
    if smt_active == Some(false) && logical > 0 {
        physical = logical;
    } else if smt_active == Some(true)
        && logical >= 2
        && logical.is_multiple_of(2)
        && !sysfs_single_thread_cores
    {
        let half = logical / 2;
        if let Some(bc) = brand_cores {
            if bc == half && physical != bc {
                physical = bc;
            } else if bc == physical && physical <= logical {
                // Brand explicitly matches detected physical cores (e.g. 16C / 16T); keep it!
            } else if physical == 0 || physical == logical || physical < half / 2 {
                physical = half;
            }
        } else if physical == 0 || physical == logical || physical < half / 2 {
            physical = half;
        }
    } else if physical == 0 {
        physical = if cpuinfo_physical > 0 {
            cpuinfo_physical
        } else {
            logical
        };
    }

    if physical > logical {
        physical = logical;
    }

    // Synthesize a clean deterministic core map if sysfs/lscpu couldn't provide one matching `physical`.
    if core_map.len() != physical && physical > 0 && logical >= physical {
        core_map = synthesize_physical_core_map(physical, logical);
    }

    // Layer 4: Authoritative AMD multi-CCD & 3D V-Cache fallback when BIOS/VM/kernel collapses L3 domains.
    apply_amd_ccd_fallback(&model, physical, &mut core_map, &mut ccd_labels);

    if !core_map.is_empty() {
        let max_ccd = core_map.iter().map(|c| c.ccd_index).max().unwrap_or(0);
        if ccd_labels.len() <= max_ccd {
            for i in ccd_labels.len()..=max_ccd {
                ccd_labels.push(format!("CCD {i}"));
            }
        }
    }

    if model.is_empty() {
        model = "Unknown Linux CPU".into();
    }

    ResolvedCpuTopology {
        model,
        physical_cores: physical,
        logical_cores: logical,
        physical_core_map: core_map,
        ccd_labels,
    }
}

/// Detects known multi-CCD AMD CPUs (12C/16C dual-CCD Ryzen 9, Threadripper, EPYC)
/// and asymmetric 3D V-Cache models (`7900X3D`, `7950X3D`, `9900X3D`, `9950X3D`).
/// Returns `Some((ccd_count, has_asymmetric_vcache))`.
fn infer_amd_ccd_topology(model: &str, physical: usize) -> Option<(usize, bool)> {
    let lower = model.to_ascii_lowercase();
    let is_amd = lower.contains("amd")
        || lower.contains("ryzen")
        || lower.contains("epyc")
        || lower.contains("threadripper");
    if !is_amd {
        return None;
    }

    let is_asymmetric_vcache = lower.contains("7900x3d")
        || lower.contains("7950x3d")
        || lower.contains("9900x3d")
        || lower.contains("9950x3d");

    let is_known_dual_ccd_ryzen = is_asymmetric_vcache
        || lower.contains("3900")
        || lower.contains("3950")
        || lower.contains("5900")
        || lower.contains("5950")
        || lower.contains("7900")
        || lower.contains("7950")
        || lower.contains("9900")
        || lower.contains("9950");

    if is_known_dual_ccd_ryzen && (12..=16).contains(&physical) {
        return Some((2, is_asymmetric_vcache));
    }

    if physical >= 12 {
        let ccds = if physical <= 16 {
            2
        } else {
            physical.div_ceil(8).max(2)
        };
        return Some((ccds, is_asymmetric_vcache));
    }

    None
}

fn apply_amd_ccd_fallback(
    model: &str,
    physical: usize,
    core_map: &mut [CpuPhysicalCoreMap],
    ccd_labels: &mut Vec<String>,
) {
    let Some((expected_ccds, is_asymmetric_vcache)) = infer_amd_ccd_topology(model, physical)
    else {
        return;
    };

    let current_max_ccd = core_map.iter().map(|c| c.ccd_index).max().unwrap_or(0);
    if current_max_ccd == 0 && expected_ccds >= 2 && core_map.len() >= expected_ccds {
        let cores_per_ccd = core_map.len().div_ceil(expected_ccds);
        for (idx, core) in core_map.iter_mut().enumerate() {
            core.ccd_index = (idx / cores_per_ccd).min(expected_ccds - 1);
        }
        ccd_labels.clear();
        for i in 0..expected_ccds {
            if is_asymmetric_vcache && i == 0 {
                ccd_labels.push("CCD 0 · 3D V-Cache".to_string());
            } else {
                ccd_labels.push(format!("CCD {i}"));
            }
        }
    } else if is_asymmetric_vcache
        && ccd_labels.len() >= 2
        && !ccd_labels
            .iter()
            .any(|l| l.contains("V-Cache") || l.contains("3D"))
    {
        ccd_labels[0] = "CCD 0 · 3D V-Cache".to_string();
    }
}

fn read_sysfs_smt_active(cpu_root: &Path) -> Option<bool> {
    let raw = fs::read_to_string(cpu_root.join("smt/active")).ok()?;
    match raw.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// Extracts explicit core count from CPUID brand strings such as
/// `"AMD Ryzen 9 9950X3D 16-Core Processor"` -> `Some(16)`.
fn parse_brand_core_count(model: &str) -> Option<usize> {
    for tok in model.split_whitespace() {
        let lower = tok.to_ascii_lowercase();
        if let Some(num_str) = lower.strip_suffix("-core")
            && let Ok(n) = num_str.parse::<usize>()
            && (1..=512).contains(&n)
        {
            return Some(n);
        }
    }
    None
}

fn parse_lscpu_parseable_topology(
    output: &str,
) -> Option<(usize, usize, Vec<CpuPhysicalCoreMap>, Vec<String>)> {
    let mut groups: std::collections::BTreeMap<(usize, String, usize), Vec<usize>> =
        std::collections::BTreeMap::new();
    let mut cpu_l3_id: HashMap<usize, String> = HashMap::new();
    let mut logical_ids: HashSet<usize> = HashSet::new();

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split(',');
        let Ok(cpu) = parts.next()?.trim().parse::<usize>() else {
            continue;
        };
        let Ok(core) = parts.next()?.trim().parse::<usize>() else {
            continue;
        };
        let socket = parts
            .next()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(0);
        let l3_key = parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "-")
            .map(ToString::to_string)
            .unwrap_or_default();
        if !l3_key.is_empty() {
            cpu_l3_id.insert(cpu, l3_key.clone());
        }
        logical_ids.insert(cpu);
        groups.entry((socket, l3_key, core)).or_default().push(cpu);
    }

    if groups.is_empty() || logical_ids.is_empty() {
        return None;
    }

    let mut pairs: Vec<Vec<usize>> = groups
        .into_values()
        .map(|mut ts| {
            ts.sort_unstable();
            ts.dedup();
            ts
        })
        .collect();
    pairs.sort_by_key(|ts| ts.first().copied().unwrap_or(usize::MAX));

    // Order distinct L3 IDs by lowest logical CPU ID inside each L3 domain.
    let mut l3_groups: HashMap<String, usize> = HashMap::new();
    for (&cpu, l3_id) in &cpu_l3_id {
        l3_groups
            .entry(l3_id.clone())
            .and_modify(|min_cpu| *min_cpu = (*min_cpu).min(cpu))
            .or_insert(cpu);
    }
    let mut ordered_l3_ids: Vec<(String, usize)> = l3_groups.into_iter().collect();
    ordered_l3_ids.sort_by_key(|(_, min_cpu)| *min_cpu);
    let l3_index_by_id: HashMap<String, usize> = ordered_l3_ids
        .iter()
        .enumerate()
        .map(|(idx, (id, _))| (id.clone(), idx))
        .collect();

    let total_phys = pairs.len();
    let has_lscpu_l3 = l3_index_by_id.len() >= 2;
    let ccd_split = if total_phys >= 12 {
        total_phys / 2
    } else {
        total_phys
    };
    let core_map: Vec<CpuPhysicalCoreMap> = pairs
        .into_iter()
        .enumerate()
        .map(|(idx, threads)| {
            let lead_cpu = threads.first().copied().unwrap_or(idx);
            let ccd_index = if has_lscpu_l3 {
                cpu_l3_id
                    .get(&lead_cpu)
                    .and_then(|id| l3_index_by_id.get(id).copied())
                    .unwrap_or(0)
            } else if idx >= ccd_split {
                1
            } else {
                0
            };
            CpuPhysicalCoreMap {
                core_index: idx,
                ccd_index,
                threads,
            }
        })
        .collect();

    let ccd_labels = if has_lscpu_l3 {
        (0..ordered_l3_ids.len())
            .map(|i| format!("CCD {i}"))
            .collect()
    } else {
        Vec::new()
    };

    Some((total_phys, logical_ids.len(), core_map, ccd_labels))
}

fn query_lscpu_topology() -> Option<(usize, usize, Vec<CpuPhysicalCoreMap>, Vec<String>)> {
    for args in [
        &["-a", "-p=CPU,CORE,SOCKET,L3"][..],
        &["-p=CPU,CORE,SOCKET,L3"][..],
        &["-a", "-p=CPU,CORE,SOCKET"][..],
        &["-p=CPU,CORE,SOCKET"][..],
    ] {
        if let Ok(out) = Command::new("lscpu").args(args).output()
            && out.status.success()
        {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if let Some(parsed) = parse_lscpu_parseable_topology(&stdout) {
                return Some(parsed);
            }
        }
    }
    None
}

fn parse_lscpu_model_name(output: &str) -> Option<String> {
    let mut names: Vec<String> = Vec::new();
    for line in output.lines() {
        if let Some((key, val)) = line.split_once(':')
            && key.trim().eq_ignore_ascii_case("model name")
        {
            let trimmed = val.trim();
            if !trimmed.is_empty()
                && trimmed != "-"
                && !names.iter().any(|existing| existing == trimmed)
            {
                names.push(trimmed.to_string());
            }
        }
    }
    if names.is_empty() {
        None
    } else {
        Some(names.join(" / "))
    }
}

fn query_lscpu_model_name() -> Option<String> {
    let out = Command::new("lscpu").env("LC_ALL", "C").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_lscpu_model_name(&stdout)
}

fn read_device_tree_model() -> Option<String> {
    let raw = fs::read_to_string("/proc/device-tree/model").ok()?;
    let trimmed = raw.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn synthesize_physical_core_map(physical: usize, logical: usize) -> Vec<CpuPhysicalCoreMap> {
    let ccd_split = if physical >= 12 {
        physical / 2
    } else {
        physical
    };
    if logical == physical * 2 {
        (0..physical)
            .map(|i| CpuPhysicalCoreMap {
                core_index: i,
                ccd_index: if i >= ccd_split { 1 } else { 0 },
                threads: vec![i, i + physical],
            })
            .collect()
    } else {
        (0..physical)
            .map(|i| CpuPhysicalCoreMap {
                core_index: i,
                ccd_index: if i >= ccd_split { 1 } else { 0 },
                threads: vec![i],
            })
            .collect()
    }
}

fn parse_cache_size_kib(raw: &str) -> u64 {
    let s = raw.trim().to_ascii_uppercase();
    if let Some(num) = s.strip_suffix('K') {
        num.trim().parse::<u64>().unwrap_or(0)
    } else if let Some(num) = s.strip_suffix('M') {
        num.trim().parse::<u64>().unwrap_or(0).saturating_mul(1024)
    } else if let Some(num) = s.strip_suffix('G') {
        num.trim()
            .parse::<u64>()
            .unwrap_or(0)
            .saturating_mul(1024 * 1024)
    } else {
        s.parse::<u64>().unwrap_or(0) / 1024
    }
}

/// Parses Linux kernel CPU list strings such as `"0-31"`, `"0,16"`, or `"0-7,16-23"`.
fn parse_cpu_list(spec: &str) -> Vec<usize> {
    let mut ids = Vec::new();
    for part in spec.trim().split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((start_s, end_s)) = part.split_once('-') {
            if let (Ok(start), Ok(end)) = (
                start_s.trim().parse::<usize>(),
                end_s.trim().parse::<usize>(),
            ) && start <= end
            {
                ids.extend(start..=end);
            }
        } else if let Ok(id) = part.parse::<usize>() {
            ids.push(id);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Parses Linux sysfs hex CPU bitmasks (`shared_cpu_map`, `core_cpus`, `thread_siblings`)
/// such as `"00ff00ff"` or `"00000000,00ff00ff"` (rightmost 32-bit chunk is CPUs 0..31).
fn parse_cpu_map_hex(mask: &str) -> Vec<usize> {
    let mut ids = Vec::new();
    let chunks: Vec<&str> = mask
        .trim()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    for (chunk_idx, hex_chunk) in chunks.iter().rev().enumerate() {
        let cleaned = hex_chunk.trim_start_matches("0x").trim_start_matches("0X");
        let Ok(bits) = u64::from_str_radix(cleaned, 16) else {
            continue;
        };
        let base = chunk_idx * 32;
        for bit in 0..32_usize {
            if (bits & (1u64 << bit)) != 0 {
                ids.push(base + bit);
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn read_cpu_set_files(dir: &Path, list_file: &str, map_file: &str) -> Option<Vec<usize>> {
    if let Ok(raw) = fs::read_to_string(dir.join(list_file)) {
        let cpus = parse_cpu_list(&raw);
        if !cpus.is_empty() {
            return Some(cpus);
        }
    }
    if let Ok(raw) = fs::read_to_string(dir.join(map_file)) {
        let cpus = parse_cpu_map_hex(&raw);
        if !cpus.is_empty() {
            return Some(cpus);
        }
    }
    None
}

struct SysfsCpuTopology {
    physical_cores: usize,
    logical_cores: usize,
    physical_core_map: Vec<CpuPhysicalCoreMap>,
    ccd_labels: Vec<String>,
    single_thread_cores: bool,
}

#[allow(dead_code)]
fn read_sysfs_cpu_topology(cpu_root: &Path) -> Option<(usize, usize)> {
    read_sysfs_cpu_topology_detailed(cpu_root).map(|t| (t.physical_cores, t.logical_cores))
}

/// Reads authoritative physical core & logical thread counts + real SMT pairs + L3 CCD clusters
/// from Linux sysfs (`/sys/devices/system/cpu/cpu*/`).
///
/// Dynamically scans `cache/index*` by cache `level` (`level == 1` for physical cores,
/// `level == 3` for per-CCD L3 domains), supporting both `shared_cpu_list` and hex `shared_cpu_map`,
/// plus `cache/index*/id`, `topology/cluster_id`, and `topology/die_id` fallbacks.
fn read_sysfs_cpu_topology_detailed(cpu_root: &Path) -> Option<SysfsCpuTopology> {
    let entries = fs::read_dir(cpu_root).ok()?;
    let mut unique_core_lists: HashSet<Vec<usize>> = HashSet::new();
    let mut tuple_groups: HashMap<(String, String, String, String), Vec<usize>> = HashMap::new();
    let mut logical_ids: HashSet<usize> = HashSet::new();
    let mut cpu_l3_domain: HashMap<usize, (Vec<usize>, u64)> = HashMap::new();
    let mut cpu_l3_id_fallback: HashMap<String, (Vec<usize>, u64)> = HashMap::new();
    let mut cpu_cluster_groups: HashMap<String, Vec<usize>> = HashMap::new();
    let mut cpu_die_groups: HashMap<String, Vec<usize>> = HashMap::new();

    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(name_str) = fname.to_str() else {
            continue;
        };
        let Some(suffix) = name_str.strip_prefix("cpu") else {
            continue;
        };
        if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(cpu_id) = suffix.parse::<usize>() else {
            continue;
        };
        let cpu_path = entry.path();
        let topo_dir = cpu_path.join("topology");
        let cache_dir = cpu_path.join("cache");

        // Dynamically scan `cache/index*` for Level 1 (physical core) and Level 3 (CCD domain).
        let mut l1_siblings: Option<Vec<usize>> = None;
        if let Ok(cache_entries) = fs::read_dir(&cache_dir) {
            for idx_entry in cache_entries.flatten() {
                let idx_name = idx_entry.file_name();
                let Some(idx_str) = idx_name.to_str() else {
                    continue;
                };
                if !idx_str.starts_with("index") {
                    continue;
                }
                let idx_path = idx_entry.path();
                let level = fs::read_to_string(idx_path.join("level"))
                    .ok()
                    .and_then(|s| s.trim().parse::<u8>().ok())
                    .or(match idx_str {
                        "index0" => Some(1),
                        "index3" => Some(3),
                        _ => None,
                    });

                match level {
                    Some(1) if l1_siblings.is_none() => {
                        l1_siblings =
                            read_cpu_set_files(&idx_path, "shared_cpu_list", "shared_cpu_map");
                    }
                    Some(3) => {
                        let l3_kib = fs::read_to_string(idx_path.join("size"))
                            .ok()
                            .map(|s| parse_cache_size_kib(&s))
                            .unwrap_or(0);
                        if let Some(l3_cpus) =
                            read_cpu_set_files(&idx_path, "shared_cpu_list", "shared_cpu_map")
                        {
                            cpu_l3_domain.insert(cpu_id, (l3_cpus, l3_kib));
                        } else if let Ok(id_raw) = fs::read_to_string(idx_path.join("id")) {
                            let id_key = id_raw.trim().to_string();
                            if !id_key.is_empty() {
                                let entry = cpu_l3_id_fallback
                                    .entry(id_key)
                                    .or_insert_with(|| (Vec::new(), l3_kib));
                                entry.0.push(cpu_id);
                                entry.1 = entry.1.max(l3_kib);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        if topo_dir.is_dir() {
            if let Ok(cluster_raw) = fs::read_to_string(topo_dir.join("cluster_id")) {
                let cluster_key = cluster_raw.trim().to_string();
                if !cluster_key.is_empty() && cluster_key != "65535" && cluster_key != "-1" {
                    cpu_cluster_groups
                        .entry(cluster_key)
                        .or_default()
                        .push(cpu_id);
                }
            }
            if let Ok(die_raw) = fs::read_to_string(topo_dir.join("die_id")) {
                let die_key = die_raw.trim().to_string();
                if !die_key.is_empty() && die_key != "65535" && die_key != "-1" {
                    cpu_die_groups.entry(die_key).or_default().push(cpu_id);
                }
            }
        }

        // Layer 1A: L1 cache shared domain is 1-to-1 with physical cores.
        // Layer 1B: `core_cpus_list`/`core_cpus` (Linux 5.3+) / `thread_siblings_list`/`thread_siblings`.
        let siblings_opt = l1_siblings
            .or_else(|| read_cpu_set_files(&topo_dir, "core_cpus_list", "core_cpus"))
            .or_else(|| read_cpu_set_files(&topo_dir, "thread_siblings_list", "thread_siblings"));
        if let Some(siblings) = siblings_opt {
            for &id in &siblings {
                logical_ids.insert(id);
            }
            unique_core_lists.insert(siblings);
            continue;
        }

        if !topo_dir.is_dir() {
            continue;
        }
        let pkg = fs::read_to_string(topo_dir.join("physical_package_id"))
            .unwrap_or_default()
            .trim()
            .to_string();
        let die = fs::read_to_string(topo_dir.join("die_id"))
            .unwrap_or_default()
            .trim()
            .to_string();
        let cluster = fs::read_to_string(topo_dir.join("cluster_id"))
            .unwrap_or_default()
            .trim()
            .to_string();
        let core = fs::read_to_string(topo_dir.join("core_id"))
            .unwrap_or_default()
            .trim()
            .to_string();
        if !pkg.is_empty() || !core.is_empty() {
            tuple_groups
                .entry((pkg, die, cluster, core))
                .or_default()
                .push(cpu_id);
            logical_ids.insert(cpu_id);
        }
    }

    let online_count = fs::read_to_string(cpu_root.join("online"))
        .ok()
        .map(|s| parse_cpu_list(&s).len())
        .unwrap_or(0);
    let present_cpus = fs::read_to_string(cpu_root.join("present"))
        .ok()
        .map(|s| parse_cpu_list(&s))
        .unwrap_or_default();
    let online_logical = logical_ids.len().max(online_count);
    let logical = online_logical.max(present_cpus.len());
    let single_thread_cores = !unique_core_lists.is_empty()
        && unique_core_lists.iter().all(|siblings| siblings.len() == 1);
    let mut sorted_cores: Vec<Vec<usize>> = if !unique_core_lists.is_empty() {
        unique_core_lists.into_iter().collect()
    } else {
        tuple_groups
            .into_values()
            .map(|mut ts| {
                ts.sort_unstable();
                ts.dedup();
                ts
            })
            .collect()
    };
    sorted_cores.sort_by_key(|ts| ts.first().copied().unwrap_or(usize::MAX));
    let mut physical = sorted_cores.len();

    // If Linux has runtime-offlined CPUs (e.g. CCD 1 parked via `echo 0 > cpuN/online` so
    // `present = 0-31` while `online = 0-7,16-23`), preserve true hardware core/thread counts
    // rather than misreporting a 16C/32T dual-CCD CPU as 8C/16T.
    if present_cpus.len() > online_logical
        && online_logical > 0
        && physical > 0
        && online_logical.is_multiple_of(physical)
    {
        let threads_per_core = online_logical / physical;
        if threads_per_core > 0 && present_cpus.len().is_multiple_of(threads_per_core) {
            physical = present_cpus.len() / threads_per_core;
        }
    }

    if physical == 0 || logical == 0 {
        return None;
    }

    // Build ordered L3 CCD domains + optional 3D V-Cache labeling (asymmetric L3 sizes like 96MB vs 32MB).
    let mut l3_domains: Vec<(Vec<usize>, u64)> = Vec::new();
    for (cpus, kib) in cpu_l3_domain.values() {
        if !l3_domains.iter().any(|(existing, _)| existing == cpus) {
            l3_domains.push((cpus.clone(), *kib));
        }
    }
    if l3_domains.len() < 2 && cpu_l3_id_fallback.len() >= 2 {
        l3_domains.clear();
        for (mut cpus, kib) in cpu_l3_id_fallback.into_values() {
            cpus.sort_unstable();
            cpus.dedup();
            if !cpus.is_empty() {
                l3_domains.push((cpus, kib));
            }
        }
    }
    if l3_domains.len() < 2 && cpu_cluster_groups.len() >= 2 {
        l3_domains.clear();
        for mut cpus in cpu_cluster_groups.into_values() {
            cpus.sort_unstable();
            cpus.dedup();
            if !cpus.is_empty() {
                l3_domains.push((cpus, 0));
            }
        }
    }
    if l3_domains.len() < 2 && cpu_die_groups.len() >= 2 {
        l3_domains.clear();
        for mut cpus in cpu_die_groups.into_values() {
            cpus.sort_unstable();
            cpus.dedup();
            if !cpus.is_empty() {
                l3_domains.push((cpus, 0));
            }
        }
    }
    l3_domains.sort_by_key(|(cpus, _)| cpus.first().copied().unwrap_or(usize::MAX));

    let min_l3 = l3_domains
        .iter()
        .map(|(_, k)| *k)
        .filter(|&k| k > 0)
        .min()
        .unwrap_or(0);
    let max_l3 = l3_domains.iter().map(|(_, k)| *k).max().unwrap_or(0);
    let has_vcache_asymmetry = l3_domains.len() >= 2 && min_l3 > 0 && max_l3 >= min_l3 * 2;

    let ccd_labels: Vec<String> = if l3_domains.is_empty() {
        vec!["CCD 0".to_string()]
    } else {
        l3_domains
            .iter()
            .enumerate()
            .map(|(i, (_, kib))| {
                if has_vcache_asymmetry && *kib == max_l3 {
                    format!("CCD {i} · 3D V-Cache")
                } else {
                    format!("CCD {i}")
                }
            })
            .collect()
    };

    let physical_core_map: Vec<CpuPhysicalCoreMap> = sorted_cores
        .into_iter()
        .enumerate()
        .map(|(core_index, threads)| {
            let lead_cpu = threads.first().copied().unwrap_or(core_index);
            let ccd_index = if l3_domains.len() >= 2 {
                l3_domains
                    .iter()
                    .position(|(domain, _)| domain.contains(&lead_cpu))
                    .unwrap_or(0)
            } else {
                0
            };
            CpuPhysicalCoreMap {
                core_index,
                ccd_index,
                threads,
            }
        })
        .collect();

    Some(SysfsCpuTopology {
        physical_cores: physical,
        logical_cores: logical,
        physical_core_map,
        ccd_labels,
        single_thread_cores,
    })
}

/// Parses `/proc/cpuinfo` for CPU model name and fallback physical/logical core counts.
///
/// Prefers summing per-socket `cpu cores` over `(physical id, core id)` deduplication because
/// multi-CCD AMD CPUs can repeat `core id` across CCDs inside the same `physical id`.
fn parse_proc_cpuinfo_topology(content: &str) -> (String, usize, usize) {
    let mut model = String::new();
    let mut board_model = String::new();
    let mut hardware = String::new();
    let mut logical = 0_usize;
    let mut physical_ids: HashSet<(String, String)> = HashSet::new();
    let mut socket_cpu_cores: HashMap<String, usize> = HashMap::new();

    let mut cur_phys = String::new();
    let mut cur_core = String::new();
    let mut cur_cpu_cores: Option<usize> = None;

    let flush_block = |cur_phys: &mut String,
                       cur_core: &mut String,
                       cur_cpu_cores: &mut Option<usize>,
                       physical_ids: &mut HashSet<(String, String)>,
                       socket_cpu_cores: &mut HashMap<String, usize>| {
        if let Some(cores) = cur_cpu_cores.take()
            && cores > 0
        {
            let key = if cur_phys.is_empty() {
                "0".to_string()
            } else {
                cur_phys.clone()
            };
            socket_cpu_cores
                .entry(key)
                .and_modify(|v| *v = (*v).max(cores))
                .or_insert(cores);
        }
        if !cur_phys.is_empty() || !cur_core.is_empty() {
            physical_ids.insert((cur_phys.clone(), cur_core.clone()));
        }
        cur_phys.clear();
        cur_core.clear();
    };

    for line in content.lines() {
        if line.trim().is_empty() {
            flush_block(
                &mut cur_phys,
                &mut cur_core,
                &mut cur_cpu_cores,
                &mut physical_ids,
                &mut socket_cpu_cores,
            );
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            match key {
                "processor" => logical += 1,
                "model name" if model.is_empty() && !val.is_empty() => model = val.to_string(),
                "Model" if board_model.is_empty() && !val.is_empty() => {
                    board_model = val.to_string()
                }
                "Hardware" if hardware.is_empty() && !val.is_empty() => hardware = val.to_string(),
                "physical id" => cur_phys = val.to_string(),
                "core id" => cur_core = val.to_string(),
                "cpu cores" => {
                    if let Ok(n) = val.parse::<usize>() {
                        cur_cpu_cores = Some(n);
                    }
                }
                _ => {}
            }
        }
    }
    flush_block(
        &mut cur_phys,
        &mut cur_core,
        &mut cur_cpu_cores,
        &mut physical_ids,
        &mut socket_cpu_cores,
    );

    if model.is_empty() {
        if !board_model.is_empty() {
            model = board_model;
        } else if !hardware.is_empty() {
            model = hardware;
        }
    }

    let sum_socket_cores: usize = socket_cpu_cores.values().sum();
    let physical = if sum_socket_cores > 0 {
        if logical > 0 {
            sum_socket_cores.min(logical)
        } else {
            sum_socket_cores
        }
    } else if !physical_ids.is_empty() {
        physical_ids.len()
    } else {
        logical
    };

    (model, physical, logical)
}

fn read_zram_aggregate() -> Option<ZramInfo> {
    let Ok(entries) = fs::read_dir("/sys/block") else {
        return None;
    };
    let mut total = ZramInfo::default();
    let mut found = false;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("zram") {
            continue;
        }
        if let Ok(content) = fs::read_to_string(entry.path().join("mm_stat"))
            && let Some(info) = parse_zram_mm_stat(&content)
            && info.orig_data_bytes > 0
        {
            found = true;
            total.orig_data_bytes = total.orig_data_bytes.saturating_add(info.orig_data_bytes);
            total.compr_data_bytes = total.compr_data_bytes.saturating_add(info.compr_data_bytes);
            total.mem_used_total_bytes = total
                .mem_used_total_bytes
                .saturating_add(info.mem_used_total_bytes);
        }
    }
    found.then_some(total)
}

fn load_uid_table() -> HashMap<u32, String> {
    let mut map = HashMap::new();
    if let Ok(content) = fs::read_to_string("/etc/passwd") {
        for line in content.lines() {
            let mut cols = line.split(':');
            let Some(user) = cols.next() else { continue };
            let _pw = cols.next();
            let Some(uid) = cols.next().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            map.insert(uid, user.to_string());
        }
    }
    map
}

fn derive_display_name(comm: &str, origin: &ProcessOrigin) -> String {
    match origin {
        ProcessOrigin::Flatpak { app_id } | ProcessOrigin::DesktopApp { app_id } => {
            if comm == "bwrap" || comm == "xdg-dbus-proxy" {
                app_id
                    .rsplit('.')
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(comm)
                    .to_string()
            } else {
                comm.to_string()
            }
        }
        _ => comm.to_string(),
    }
}

fn sample_hwmon_sensors() -> Vec<SensorReading> {
    let Ok(dir) = fs::read_dir("/sys/class/hwmon") else {
        return Vec::new();
    };
    let mut readings = Vec::new();
    for entry in dir.flatten() {
        let path = entry.path();
        let chip = read_trimmed(&path.join("name").to_string_lossy())
            .unwrap_or_else(|| entry.file_name().to_string_lossy().into_owned());

        let Ok(files) = fs::read_dir(&path) else {
            continue;
        };
        for file in files.flatten() {
            let fname = file.file_name();
            let Some(fname_str) = fname.to_str() else {
                continue;
            };
            let (prefix, kind, scale, unit) = if let Some(p) = fname_str.strip_suffix("_input") {
                if p.starts_with("temp") {
                    (p, SensorKind::Temperature, 1000.0_f32, "°C")
                } else if p.starts_with("fan") {
                    (p, SensorKind::FanRpm, 1.0_f32, "RPM")
                } else if p.starts_with("power") {
                    (p, SensorKind::PowerWatts, 1_000_000.0_f32, "W")
                } else if p.starts_with("in") {
                    (p, SensorKind::Voltage, 1000.0_f32, "V")
                } else {
                    continue;
                }
            } else if let Some(p) = fname_str.strip_suffix("_average") {
                if p.starts_with("power") {
                    (p, SensorKind::PowerWatts, 1_000_000.0_f32, "W")
                } else {
                    continue;
                }
            } else {
                continue;
            };

            let Some(raw_val) = fs::read_to_string(file.path())
                .ok()
                .and_then(|s| s.trim().parse::<f32>().ok())
            else {
                continue;
            };

            let label = read_trimmed(&path.join(format!("{prefix}_label")).to_string_lossy())
                .unwrap_or_else(|| prefix.to_string());

            readings.push(SensorReading {
                chip: chip.clone(),
                label,
                kind,
                value: raw_val / scale,
                unit: unit.to_string(),
            });
        }
    }
    readings
}

fn sample_battery() -> Option<BatteryInfo> {
    let entries = fs::read_dir("/sys/class/power_supply").ok()?;
    let mut bat_path: Option<PathBuf> = None;
    let mut ac_online = false;

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.starts_with("BAT") && bat_path.is_none() {
            bat_path = Some(entry.path());
        } else if (name_str.starts_with("AC") || name_str.starts_with("ADP"))
            && read_trimmed(&entry.path().join("online").to_string_lossy()).as_deref() == Some("1")
        {
            ac_online = true;
        }
    }

    let bat = bat_path?;
    let capacity_pct = read_trimmed(&bat.join("capacity").to_string_lossy())?
        .parse::<f32>()
        .ok()?;
    let status = read_trimmed(&bat.join("status").to_string_lossy()).unwrap_or_default();
    let charging = status.eq_ignore_ascii_case("charging");
    let on_ac_power = ac_online || charging || status.eq_ignore_ascii_case("full");
    let power_uw =
        read_trimmed(&bat.join("power_now").to_string_lossy()).and_then(|s| s.parse::<u64>().ok());
    let power_watts = power_uw.map(|uw| uw as f32 / 1_000_000.0);

    let energy_now =
        read_trimmed(&bat.join("energy_now").to_string_lossy()).and_then(|s| s.parse::<u64>().ok());
    let energy_full = read_trimmed(&bat.join("energy_full").to_string_lossy())
        .and_then(|s| s.parse::<u64>().ok());
    let time_remaining_mins = match (power_uw, energy_now, energy_full) {
        (Some(p), Some(now), Some(full)) if p > 0 => {
            let rem_uwh = if charging {
                full.saturating_sub(now)
            } else {
                now
            };
            Some(((rem_uwh as f64 / p as f64) * 60.0) as u32)
        }
        _ => None,
    };

    Some(BatteryInfo {
        capacity_pct,
        charging,
        on_ac_power,
        power_watts,
        time_remaining_mins,
    })
}

fn read_disk_mounts_map() -> HashMap<String, Vec<DiskMountInfo>> {
    let mut map: HashMap<String, Vec<DiskMountInfo>> = HashMap::new();
    let Ok(raw) = fs::read_to_string("/proc/mounts") else {
        return map;
    };
    let mut seen: HashSet<(String, String)> = HashSet::new();

    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let Some(source) = parts.next() else {
            continue;
        };
        let Some(raw_mount) = parts.next() else {
            continue;
        };
        let Some(fstype) = parts.next() else {
            continue;
        };
        if !source.starts_with("/dev/") {
            continue;
        }
        // Resolve `/dev/disk/by-uuid/...` or symlinks to the underlying block device node.
        let resolved = fs::canonicalize(source)
            .ok()
            .and_then(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string))
            .unwrap_or_else(|| source.rsplit('/').next().unwrap_or(source).to_string());

        let Some(disk_name) = parent_whole_disk_name(&resolved) else {
            continue;
        };
        let mount_point = raw_mount.replace("\\040", " ");
        if !seen.insert((disk_name.clone(), mount_point.clone())) {
            continue;
        }
        let (total_bytes, used_bytes, avail_bytes) =
            statvfs_space(&mount_point).unwrap_or((0, 0, 0));
        if total_bytes == 0 {
            continue;
        }
        map.entry(disk_name).or_default().push(DiskMountInfo {
            mount_point,
            filesystem: fstype.to_string(),
            total_bytes,
            used_bytes,
            avail_bytes,
        });
    }

    for mounts in map.values_mut() {
        mounts.sort_by(|a, b| {
            let a_root = a.mount_point == "/";
            let b_root = b.mount_point == "/";
            b_root
                .cmp(&a_root)
                .then_with(|| b.total_bytes.cmp(&a.total_bytes))
                .then_with(|| a.mount_point.cmp(&b.mount_point))
        });
    }
    map
}

#[allow(clippy::unnecessary_cast)]
fn statvfs_space(path: &str) -> Option<(u64, u64, u64)> {
    let c_path = std::ffi::CString::new(path).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
    if rc != 0 {
        return None;
    }
    let frsize = if stat.f_frsize > 0 {
        stat.f_frsize as u64
    } else {
        stat.f_bsize as u64
    };
    let total = (stat.f_blocks as u64).saturating_mul(frsize);
    let free = (stat.f_bfree as u64).saturating_mul(frsize);
    let avail = (stat.f_bavail as u64).saturating_mul(frsize);
    let used = total.saturating_sub(free);
    Some((total, used, avail))
}

fn build_socket_inode_map() -> HashMap<u64, (u32, String)> {
    let mut map = HashMap::new();
    let Ok(proc_dir) = fs::read_dir("/proc") else {
        return map;
    };
    for entry in proc_dir.flatten() {
        let fname = entry.file_name();
        let Some(pid_str) = fname.to_str() else {
            continue;
        };
        if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        let proc_path = entry.path();
        let Ok(fd_dir) = fs::read_dir(proc_path.join("fd")) else {
            continue;
        };
        let mut comm: Option<String> = None;
        for fd in fd_dir.flatten() {
            if let Ok(link) = fs::read_link(fd.path())
                && let Some(link_str) = link.to_str()
                && let Some(inner) = link_str
                    .strip_prefix("socket:[")
                    .and_then(|s| s.strip_suffix(']'))
                && let Ok(inode) = inner.parse::<u64>()
            {
                let name = comm.get_or_insert_with(|| {
                    read_trimmed(&proc_path.join("comm").to_string_lossy())
                        .unwrap_or_else(|| pid.to_string())
                });
                map.insert(inode, (pid, name.clone()));
            }
        }
    }
    map
}

fn collect_autostart_dir(dir: &Path, is_system_wide: bool, out: &mut Vec<StartupEntry>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
            continue;
        }
        if let Ok(content) = fs::read_to_string(&path)
            && let Some(item) =
                parse_desktop_entry(&content, &path.to_string_lossy(), is_system_wide)
        {
            out.push(item);
        }
    }
}

fn query_systemctl_units(scope: ServiceScope) -> Vec<SystemdUnit> {
    let mut cmd = Command::new("systemctl");
    if scope == ServiceScope::User {
        cmd.arg("--user");
    }
    cmd.args([
        "list-units",
        "--type=service",
        "--all",
        "--no-pager",
        "--no-legend",
        "--plain",
    ]);

    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let name = parts.next()?.to_string();
            let load_state = parts.next()?.to_string();
            let active_state = parts.next()?.to_string();
            let sub_state = parts.next()?.to_string();
            let description = parts.collect::<Vec<_>>().join(" ");
            Some(SystemdUnit {
                name,
                description,
                load_state,
                active_state,
                sub_state,
                scope,
                memory_bytes: None,
                main_pid: None,
            })
        })
        .collect()
}

fn run_systemctl_action(action: &str, unit: &str, scope: ServiceScope) -> CoreResult<()> {
    let mut cmd = Command::new("systemctl");
    if scope == ServiceScope::User {
        cmd.arg("--user");
    }
    cmd.args([action, unit]);
    let output = cmd.output().map_err(|source| CoreError::Io {
        context: format!("systemctl {action} {unit}"),
        source,
    })?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr.to_lowercase().contains("access denied")
            || stderr.to_lowercase().contains("permission")
        {
            Err(CoreError::PermissionDenied(stderr))
        } else {
            Err(CoreError::Backend(format!(
                "systemctl {action} {unit} failed: {stderr}"
            )))
        }
    }
}

fn build_ionice_args(pid: u32, class: IoPriorityClass, level: u8) -> Vec<String> {
    let pid_str = pid.to_string();
    match class {
        IoPriorityClass::RealTime => vec![
            "-c".into(),
            "1".into(),
            "-n".into(),
            level.min(7).to_string(),
            "-p".into(),
            pid_str,
        ],
        IoPriorityClass::BestEffort => vec![
            "-c".into(),
            "2".into(),
            "-n".into(),
            level.min(7).to_string(),
            "-p".into(),
            pid_str,
        ],
        IoPriorityClass::Idle => vec!["-c".into(), "3".into(), "-p".into(), pid_str],
    }
}

/// Parses a systemd duration token sequence such as `1min 2.345s`, `12.345s`, `456ms`, or `980us`
/// into integer milliseconds.
pub(crate) fn parse_systemd_duration_ms(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut total_ms = 0.0_f64;
    let mut parsed_any = false;

    for token in trimmed.split_whitespace() {
        let (num_str, multiplier_ms) = if let Some(v) = token.strip_suffix("ms") {
            (v, 1.0)
        } else if let Some(v) = token
            .strip_suffix("us")
            .or_else(|| token.strip_suffix("µs"))
            .or_else(|| token.strip_suffix("μs"))
        {
            (v, 0.001)
        } else if let Some(v) = token.strip_suffix("ns") {
            (v, 0.000_001)
        } else if let Some(v) = token.strip_suffix("min") {
            (v, 60_000.0)
        } else if let Some(v) = token.strip_suffix('h') {
            (v, 3_600_000.0)
        } else if let Some(v) = token.strip_suffix('d') {
            (v, 86_400_000.0)
        } else {
            let v = token.strip_suffix('s')?;
            (v, 1_000.0)
        };

        let value = num_str.parse::<f64>().ok()?;
        if !value.is_finite() || value < 0.0 {
            return None;
        }
        total_ms += value * multiplier_ms;
        parsed_any = true;
    }

    if !parsed_any || !total_ms.is_finite() || total_ms < 0.0 {
        return None;
    }

    Some(total_ms.round() as u64)
}

/// Parses the summary line of `systemd-analyze` output into a [`BootTimingReport`].
pub(crate) fn parse_systemd_analyze_summary(stdout: &str) -> Option<BootTimingReport> {
    let summary_line = stdout
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("Startup finished in "))?;

    let body = summary_line.strip_prefix("Startup finished in ")?.trim();
    let (phases_part, total_part) = match body.split_once('=') {
        Some((left, right)) => (left.trim(), Some(right.trim())),
        None => (body, None),
    };

    let mut report = BootTimingReport {
        available: true,
        ..Default::default()
    };
    let mut parsed_any = false;

    for segment in phases_part.split('+') {
        let seg = segment.trim();
        let Some((dur_part, label_part)) = seg.rsplit_once('(') else {
            continue;
        };
        let label = label_part.trim().trim_end_matches(')').trim();
        let Some(ms) = parse_systemd_duration_ms(dur_part) else {
            continue;
        };
        match label.to_ascii_lowercase().as_str() {
            "firmware" => {
                report.firmware_ms = Some(ms);
                parsed_any = true;
            }
            "loader" => {
                report.loader_ms = Some(ms);
                parsed_any = true;
            }
            "kernel" => {
                report.kernel_ms = Some(ms);
                parsed_any = true;
            }
            "initrd" => {
                report.initrd_ms = Some(ms);
                parsed_any = true;
            }
            "userspace" => {
                report.userspace_ms = Some(ms);
                parsed_any = true;
            }
            _ => {}
        }
    }

    if let Some(total_str) = total_part
        && let Some(ms) = parse_systemd_duration_ms(total_str)
    {
        report.total_ms = Some(ms);
        parsed_any = true;
    }

    if parsed_any { Some(report) } else { None }
}

/// Parses `systemd-analyze blame` stdout into up to `limit` [`BootUnitTiming`] entries sorted
/// by `duration_ms` descending.
pub(crate) fn parse_systemd_analyze_blame(stdout: &str, limit: usize) -> Vec<BootUnitTiming> {
    let mut units = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((dur_part, unit_part)) = trimmed.rsplit_once(char::is_whitespace) else {
            continue;
        };
        let unit = unit_part.trim();
        if unit.is_empty() {
            continue;
        }
        let Some(duration_ms) = parse_systemd_duration_ms(dur_part) else {
            continue;
        };
        units.push(BootUnitTiming {
            unit: unit.to_string(),
            duration_ms,
        });
    }

    units.sort_by(|a, b| {
        b.duration_ms
            .cmp(&a.duration_ms)
            .then_with(|| a.unit.cmp(&b.unit))
    });
    units.truncate(limit);
    units
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn parses_linux_cpu_list_ranges() {
        assert_eq!(parse_cpu_list("0-3"), vec![0, 1, 2, 3]);
        assert_eq!(parse_cpu_list("0,16"), vec![0, 16]);
        assert_eq!(parse_cpu_list("0-2,16-17"), vec![0, 1, 2, 16, 17]);
        assert_eq!(parse_cpu_list("7"), vec![7]);
        assert_eq!(parse_cpu_list(""), Vec::<usize>::new());
    }

    #[test]
    fn cpuinfo_dual_ccd_9950x3d_reports_16c_32t_even_when_core_ids_repeat() {
        let mut cpuinfo = String::new();
        for proc_id in 0..32_usize {
            // Simulate AMD dual-CCD where core_id repeats 0..7 on both CCD0 and CCD1.
            let core_id = proc_id % 8;
            cpuinfo.push_str(&format!(
                "processor\t: {proc_id}\n\
                 model name\t: AMD Ryzen 9 9950X3D 16-Core Processor\n\
                 physical id\t: 0\n\
                 siblings\t: 32\n\
                 core id\t\t: {core_id}\n\
                 cpu cores\t: 16\n\n"
            ));
        }

        let (model, physical, logical) = parse_proc_cpuinfo_topology(&cpuinfo);
        assert_eq!(model, "AMD Ryzen 9 9950X3D 16-Core Processor");
        assert_eq!(physical, 16);
        assert_eq!(logical, 32);
    }

    #[test]
    fn cpuinfo_dual_ccd_smt_off_reports_16c_16t_not_8c_16t() {
        let mut cpuinfo = String::new();
        for proc_id in 0..16_usize {
            let core_id = proc_id % 8;
            cpuinfo.push_str(&format!(
                "processor\t: {proc_id}\n\
                 model name\t: AMD Ryzen 9 9950X3D 16-Core Processor\n\
                 physical id\t: 0\n\
                 siblings\t: 16\n\
                 core id\t\t: {core_id}\n\
                 cpu cores\t: 16\n"
            ));
            if proc_id + 1 < 16 {
                cpuinfo.push('\n');
            }
        }

        let (_, physical, logical) = parse_proc_cpuinfo_topology(&cpuinfo);
        assert_eq!(physical, 16);
        assert_eq!(logical, 16);
    }

    #[test]
    fn cpuinfo_arm64_omitting_model_name_counts_cores_and_falls_back_cleanly() {
        // Typical ARM64 Linux /proc/cpuinfo (e.g., AWS Graviton / Ubuntu 24.04 ARM64)
        // omits `model name` and `Hardware` altogether.
        let mut arm64_no_model = String::new();
        for proc_id in 0..4_usize {
            arm64_no_model.push_str(&format!(
                "processor\t: {proc_id}\n\
                 BogoMIPS\t: 50.00\n\
                 Features\t: fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics\n\
                 CPU implementer\t: 0x41\n\
                 CPU architecture: 8\n\
                 CPU variant\t: 0x3\n\
                 CPU part\t: 0xd0c\n\
                 CPU revision\t: 1\n\n"
            ));
        }
        let (model, physical, logical) = parse_proc_cpuinfo_topology(&arm64_no_model);
        assert!(model.is_empty());
        assert_eq!(physical, 4);
        assert_eq!(logical, 4);

        // SBC /proc/cpuinfo (e.g., Raspberry Pi / Orange Pi) provides `Hardware` / `Model`.
        let arm64_sbc = format!(
            "{arm64_no_model}Hardware\t: BCM2835\nModel\t\t: Raspberry Pi 5 Model B Rev 1.0\n"
        );
        let (sbc_model, sbc_phys, sbc_log) = parse_proc_cpuinfo_topology(&arm64_sbc);
        assert_eq!(sbc_model, "Raspberry Pi 5 Model B Rev 1.0");
        assert_eq!(sbc_phys, 4);
        assert_eq!(sbc_log, 4);

        let arm64_hw_only = format!("{arm64_no_model}Hardware\t: Rockchip RK3588\n");
        let (hw_model, _, _) = parse_proc_cpuinfo_topology(&arm64_hw_only);
        assert_eq!(hw_model, "Rockchip RK3588");
    }

    #[test]
    fn lscpu_model_name_parser_handles_arm64_single_and_big_little() {
        let single = "\
Architecture:           aarch64
  CPU op-mode(s):       32-bit, 64-bit
  Model name:           Neoverse-N1
    Vendor ID:          ARM
";
        assert_eq!(
            parse_lscpu_model_name(single).as_deref(),
            Some("Neoverse-N1")
        );

        let big_little = "\
Architecture:           aarch64
  Model name:           Cortex-A55
  Model name:           Cortex-A76
  Model name:           Cortex-A76
";
        assert_eq!(
            parse_lscpu_model_name(big_little).as_deref(),
            Some("Cortex-A55 / Cortex-A76")
        );

        let placeholder = "Architecture: aarch64\nModel name: -\n";
        assert_eq!(parse_lscpu_model_name(placeholder), None);
    }

    #[test]
    fn sysfs_core_cpus_list_detects_16c_32t_dual_ccd() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("coolview-sysfs-topo-{nonce}"));
        fs::create_dir_all(&root).expect("create temp sysfs root");
        fs::write(root.join("online"), "0-31\n").expect("write online");

        for cpu in 0..32_usize {
            let topo = root.join(format!("cpu{cpu}")).join("topology");
            fs::create_dir_all(&topo).expect("create topology dir");
            let base = cpu % 16;
            fs::write(
                topo.join("core_cpus_list"),
                format!("{base},{}\n", base + 16),
            )
            .expect("write core_cpus_list");
        }

        let result = read_sysfs_cpu_topology(&root);
        let _ = fs::remove_dir_all(&root);
        assert_eq!(result, Some((16, 32)));
    }

    #[test]
    fn sysfs_l1_l3_cache_domains_detect_9950x3d_vcache_ccds_and_lscpu_parser_works() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("coolview-sysfs-l1l3-{nonce}"));
        fs::create_dir_all(&root).expect("create temp sysfs root");
        fs::write(root.join("online"), "0-31\n").expect("write online");

        for cpu in 0..32_usize {
            let l1 = root.join(format!("cpu{cpu}")).join("cache/index0");
            let l3 = root.join(format!("cpu{cpu}")).join("cache/index3");
            fs::create_dir_all(&l1).expect("create l1");
            fs::create_dir_all(&l3).expect("create l3");
            let base = cpu % 16;
            fs::write(
                l1.join("shared_cpu_list"),
                format!("{base},{}\n", base + 16),
            )
            .unwrap();
            if base < 8 {
                fs::write(l3.join("shared_cpu_list"), "0-7,16-23\n").unwrap();
                fs::write(l3.join("size"), "98304K\n").unwrap();
            } else {
                fs::write(l3.join("shared_cpu_list"), "8-15,24-31\n").unwrap();
                fs::write(l3.join("size"), "32768K\n").unwrap();
            }
        }

        let topo = read_sysfs_cpu_topology_detailed(&root).expect("detailed topo");
        let _ = fs::remove_dir_all(&root);
        assert_eq!(topo.physical_cores, 16);
        assert_eq!(topo.logical_cores, 32);
        assert_eq!(topo.physical_core_map.len(), 16);
        assert_eq!(topo.ccd_labels, vec!["CCD 0 · 3D V-Cache", "CCD 1"]);
        assert_eq!(topo.physical_core_map[0].ccd_index, 0);
        assert_eq!(topo.physical_core_map[0].threads, vec![0, 16]);
        assert_eq!(topo.physical_core_map[8].ccd_index, 1);
        assert_eq!(topo.physical_core_map[8].threads, vec![8, 24]);

        assert_eq!(
            parse_brand_core_count("AMD Ryzen 9 9950X3D 16-Core Processor"),
            Some(16)
        );
        let lscpu_out = "# CPU,CORE,SOCKET\n0,0,0\n1,1,0\n2,0,0\n3,1,0\n";
        let (p, l, map, ccd_labels) = parse_lscpu_parseable_topology(lscpu_out).expect("lscpu");
        assert_eq!((p, l, map.len()), (2, 4, 2));
        assert_eq!(map[0].threads, vec![0, 2]);
        assert!(ccd_labels.is_empty());
    }

    #[test]
    fn amd_dual_ccd_detection_handles_12c_hex_maps_dynamic_l3_index_lscpu_l3_and_fallback() {
        // 1. Hex `shared_cpu_map` + dynamic `cache/index2` with `level=3` on a 12C/24T 7900X3D
        assert_eq!(parse_cpu_map_hex("0003f03f"), {
            let mut v: Vec<usize> = (0..6).collect();
            v.extend(12..18);
            v
        });

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("coolview-sysfs-7900x3d-{nonce}"));
        fs::create_dir_all(&root).expect("create temp sysfs root");
        fs::write(root.join("online"), "0-23\n").expect("write online");

        for cpu in 0..24_usize {
            let l1 = root.join(format!("cpu{cpu}")).join("cache/index0");
            let l3 = root.join(format!("cpu{cpu}")).join("cache/index2");
            fs::create_dir_all(&l1).unwrap();
            fs::create_dir_all(&l3).unwrap();
            let base = cpu % 12;
            fs::write(l1.join("level"), "1\n").unwrap();
            fs::write(
                l1.join("shared_cpu_list"),
                format!("{base},{}\n", base + 12),
            )
            .unwrap();
            fs::write(l3.join("level"), "3\n").unwrap();
            if base < 6 {
                fs::write(l3.join("shared_cpu_map"), "0003f03f\n").unwrap();
                fs::write(l3.join("size"), "98304K\n").unwrap();
            } else {
                fs::write(l3.join("shared_cpu_map"), "00fc0fc0\n").unwrap();
                fs::write(l3.join("size"), "32768K\n").unwrap();
            }
        }

        let topo = read_sysfs_cpu_topology_detailed(&root).expect("7900x3d topo");
        let _ = fs::remove_dir_all(&root);
        assert_eq!(topo.physical_cores, 12);
        assert_eq!(topo.logical_cores, 24);
        assert_eq!(topo.ccd_labels, vec!["CCD 0 · 3D V-Cache", "CCD 1"]);
        assert_eq!(topo.physical_core_map[0].ccd_index, 0);
        assert_eq!(topo.physical_core_map[5].ccd_index, 0);
        assert_eq!(topo.physical_core_map[6].ccd_index, 1);
        assert_eq!(topo.physical_core_map[11].ccd_index, 1);

        // 2. `lscpu -p=CPU,CORE,SOCKET,L3` directly separates dual CCDs
        let mut lscpu_l3 = String::from("# CPU,CORE,SOCKET,L3\n");
        for core in 0..12_usize {
            let l3 = if core < 6 { 0 } else { 1 };
            lscpu_l3.push_str(&format!("{core},{core},0,{l3}\n"));
            lscpu_l3.push_str(&format!("{},{core},0,{l3}\n", core + 12));
        }
        let (p, l, map, labels) = parse_lscpu_parseable_topology(&lscpu_l3).expect("lscpu with L3");
        assert_eq!((p, l), (12, 24));
        assert_eq!(labels, vec!["CCD 0", "CCD 1"]);
        assert_eq!(map[0].ccd_index, 0);
        assert_eq!(map[6].ccd_index, 1);

        // 3. Collapsed L3 fallback on AMD Ryzen 9 7900X3D (12C) & 9950X3D (16C)
        let mut collapsed_12c: Vec<CpuPhysicalCoreMap> = (0..12)
            .map(|i| CpuPhysicalCoreMap {
                core_index: i,
                ccd_index: 0,
                threads: vec![i, i + 12],
            })
            .collect();
        let mut labels_12c = vec!["CCD 0".to_string()];
        apply_amd_ccd_fallback(
            "AMD Ryzen 9 7900X3D 12-Core Processor",
            12,
            &mut collapsed_12c,
            &mut labels_12c,
        );
        assert_eq!(labels_12c, vec!["CCD 0 · 3D V-Cache", "CCD 1"]);
        assert_eq!(collapsed_12c[5].ccd_index, 0);
        assert_eq!(collapsed_12c[6].ccd_index, 1);

        let mut collapsed_16c: Vec<CpuPhysicalCoreMap> = (0..16)
            .map(|i| CpuPhysicalCoreMap {
                core_index: i,
                ccd_index: 0,
                threads: vec![i, i + 16],
            })
            .collect();
        let mut labels_16c = vec!["CCD 0".to_string()];
        apply_amd_ccd_fallback(
            "AMD Ryzen 9 9950X 16-Core Processor",
            16,
            &mut collapsed_16c,
            &mut labels_16c,
        );
        assert_eq!(labels_16c, vec!["CCD 0", "CCD 1"]);
        assert_eq!(collapsed_16c[7].ccd_index, 0);
        assert_eq!(collapsed_16c[8].ccd_index, 1);

        // 4. `lscpu` where `CORE` repeats 0..7 across L3=0 and L3=1 must report 16C/32T, never 8C/32T.
        let mut lscpu_repeat = String::from("# CPU,CORE,SOCKET,L3\n");
        for core in 0..16_usize {
            let core_id = core % 8;
            let l3 = if core < 8 { 0 } else { 1 };
            lscpu_repeat.push_str(&format!("{core},{core_id},0,{l3}\n"));
            lscpu_repeat.push_str(&format!("{},{core_id},0,{l3}\n", core + 16));
        }
        let (p_rep, l_rep, map_rep, labels_rep) =
            parse_lscpu_parseable_topology(&lscpu_repeat).expect("lscpu repeat core_id");
        assert_eq!((p_rep, l_rep, map_rep.len()), (16, 32, 16));
        assert_eq!(labels_rep, vec!["CCD 0", "CCD 1"]);

        // 5. `sysfs` with `present=0-31` and CCD 1 runtime-offlined (`online=0-7,16-23`) still recovers 16C/32T.
        let root_parked = std::env::temp_dir().join(format!("coolview-sysfs-parked-{nonce}"));
        fs::create_dir_all(&root_parked).unwrap();
        fs::write(root_parked.join("present"), "0-31\n").unwrap();
        fs::write(root_parked.join("online"), "0-7,16-23\n").unwrap();
        for cpu in (0..8_usize).chain(16..24_usize) {
            let l1 = root_parked.join(format!("cpu{cpu}")).join("cache/index0");
            fs::create_dir_all(&l1).unwrap();
            let base = cpu % 16;
            fs::write(l1.join("level"), "1\n").unwrap();
            fs::write(
                l1.join("shared_cpu_list"),
                format!("{base},{}\n", base + 16),
            )
            .unwrap();
        }
        let topo_parked = read_sysfs_cpu_topology_detailed(&root_parked).expect("parked topo");
        let _ = fs::remove_dir_all(&root_parked);
        assert_eq!(topo_parked.physical_cores, 16);
        assert_eq!(topo_parked.logical_cores, 32);
    }

    #[test]
    fn sanitize_env_var_masks_secrets_and_preserves_normal_vars() {
        assert_eq!(sanitize_env_var("PATH", "/usr/bin:/bin"), "/usr/bin:/bin");
        assert_eq!(sanitize_env_var("LANG", "en_US.UTF-8"), "en_US.UTF-8");
        assert_eq!(
            sanitize_env_var("WAYLAND_DISPLAY", "wayland-0"),
            "wayland-0"
        );

        for secret_key in [
            "OPENAI_API_KEY",
            "github_token",
            "AWS_SECRET_ACCESS_KEY",
            "DB_PASSWORD",
            "OAUTH_BEARER_AUTH",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "SESSION_COOKIE",
            "SSH_PRIVATE_PEM",
        ] {
            assert_eq!(
                sanitize_env_var(secret_key, "super-sensitive-value"),
                "••••••••",
                "expected {secret_key} to be masked"
            );
        }
    }

    #[test]
    fn apply_xdg_autostart_toggle_disables_and_reenables_system_entry() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("coolview-xdg-autostart-{nonce}"));
        let sys_dir = root.join("etc/xdg/autostart");
        let user_dir = root.join("home/.config/autostart");
        fs::create_dir_all(&sys_dir).expect("create system autostart dir");

        let sys_file = sys_dir.join("demo-tray.desktop");
        fs::write(
            &sys_file,
            "[Desktop Entry]\nType=Application\nName=Demo Tray\nExec=/usr/bin/demo-tray\n",
        )
        .expect("write system desktop file");

        let entry = StartupEntry {
            name: "Demo Tray".to_string(),
            exec: "/usr/bin/demo-tray".to_string(),
            source_path: sys_file.to_string_lossy().into_owned(),
            enabled: true,
            is_system_wide: true,
        };

        // Disable system entry -> creates user override with Hidden=true
        apply_xdg_autostart_toggle(&user_dir, &entry, false).expect("disable entry");
        let user_file = user_dir.join("demo-tray.desktop");
        assert!(user_file.exists(), "user override desktop file must exist");
        let disabled_content = fs::read_to_string(&user_file).expect("read disabled override");
        let parsed_disabled =
            parse_desktop_entry(&disabled_content, &user_file.to_string_lossy(), false)
                .expect("parse disabled entry");
        assert!(!parsed_disabled.enabled);
        assert!(disabled_content.contains("Hidden=true"));

        // Re-enable -> updates user override to Hidden=false
        apply_xdg_autostart_toggle(&user_dir, &entry, true).expect("re-enable entry");
        let enabled_content = fs::read_to_string(&user_file).expect("read enabled override");
        let parsed_enabled =
            parse_desktop_entry(&enabled_content, &user_file.to_string_lossy(), false)
                .expect("parse enabled entry");
        assert!(parsed_enabled.enabled);
        assert!(enabled_content.contains("Hidden=false"));
        assert!(!enabled_content.contains("Hidden=true"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_systemd_durations_across_units() {
        assert_eq!(parse_systemd_duration_ms("1min 2.345s"), Some(62_345));
        assert_eq!(parse_systemd_duration_ms("12.345s"), Some(12_345));
        assert_eq!(parse_systemd_duration_ms("456ms"), Some(456));
        assert_eq!(parse_systemd_duration_ms("980us"), Some(1));
        assert_eq!(parse_systemd_duration_ms("980µs"), Some(1));
        assert_eq!(parse_systemd_duration_ms("120us"), Some(0));
        assert_eq!(parse_systemd_duration_ms("1h 2min 3.5s"), Some(3_723_500));
        assert_eq!(parse_systemd_duration_ms(""), None);
        assert_eq!(parse_systemd_duration_ms("-5s"), None);
        assert_eq!(parse_systemd_duration_ms("bogus"), None);
    }

    #[test]
    fn parses_systemd_analyze_summary_full_minimal_and_unavailable() {
        let full = "\
Startup finished in 4.215s (firmware) + 1.102s (loader) + 1.845s (kernel) + 1.430s (initrd) + 5.612s (userspace) = 14.204s
graphical.target reached after 5.598s in userspace.
";
        let parsed = parse_systemd_analyze_summary(full).expect("full summary");
        assert!(parsed.available);
        assert_eq!(parsed.firmware_ms, Some(4_215));
        assert_eq!(parsed.loader_ms, Some(1_102));
        assert_eq!(parsed.kernel_ms, Some(1_845));
        assert_eq!(parsed.initrd_ms, Some(1_430));
        assert_eq!(parsed.userspace_ms, Some(5_612));
        assert_eq!(parsed.total_ms, Some(14_204));
        assert!(parsed.top_units.is_empty());
        assert_eq!(parsed.note, None);

        let minimal = "\
Startup finished in 1.234s (kernel) + 1min 2.500s (userspace) = 1min 3.734s
multi-user.target reached after 1min 2.400s in userspace.
";
        let parsed_min = parse_systemd_analyze_summary(minimal).expect("minimal summary");
        assert_eq!(parsed_min.firmware_ms, None);
        assert_eq!(parsed_min.loader_ms, None);
        assert_eq!(parsed_min.kernel_ms, Some(1_234));
        assert_eq!(parsed_min.initrd_ms, None);
        assert_eq!(parsed_min.userspace_ms, Some(62_500));
        assert_eq!(parsed_min.total_ms, Some(63_734));

        let container = "\
Bootup is not yet finished (org.freedesktop.systemd1.Manager.FinishTimestampMonotonic=0).
Please try again later.
";
        assert_eq!(parse_systemd_analyze_summary(container), None);
    }

    #[test]
    fn parses_systemd_analyze_blame_sorted_and_limited() {
        let blame = "\
  842ms plymouth-quit-wait.service
 4.312s NetworkManager-wait-online.service
1min 2.100s apt-daily-upgrade.service
  980us sys-fs-fuse-connections.mount
 1.245s docker.service

malformed-line-without-space
";
        let top = parse_systemd_analyze_blame(blame, 3);
        assert_eq!(
            top,
            vec![
                BootUnitTiming {
                    unit: "apt-daily-upgrade.service".into(),
                    duration_ms: 62_100,
                },
                BootUnitTiming {
                    unit: "NetworkManager-wait-online.service".into(),
                    duration_ms: 4_312,
                },
                BootUnitTiming {
                    unit: "docker.service".into(),
                    duration_ms: 1_245,
                },
            ]
        );

        let all = parse_systemd_analyze_blame(blame, 25);
        assert_eq!(all.len(), 5);
        assert_eq!(all[4].unit, "sys-fs-fuse-connections.mount");
        assert_eq!(all[4].duration_ms, 1);
    }

    #[test]
    fn builds_ionice_cli_arguments_for_all_classes() {
        assert_eq!(
            build_ionice_args(1234, IoPriorityClass::RealTime, 2),
            vec!["-c", "1", "-n", "2", "-p", "1234"]
        );
        assert_eq!(
            build_ionice_args(5678, IoPriorityClass::BestEffort, 9),
            vec!["-c", "2", "-n", "7", "-p", "5678"]
        );
        assert_eq!(
            build_ionice_args(9012, IoPriorityClass::Idle, 4),
            vec!["-c", "3", "-p", "9012"]
        );
    }
}
