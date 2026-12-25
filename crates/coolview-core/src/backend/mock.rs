use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{
    backend::traits::{ProcessController, SampleMask, ServiceController, SystemBackend},
    error::{CoreError, CoreResult},
    model::{
        BatteryInfo, BootTimingReport, BootUnitTiming, CpuCoreMetric, CpuSnapshot, DiskSnapshot,
        FileLockMatch, GpuSnapshot, HostStaticInfo, IoPriorityClass, MemoryDimmInfo,
        MemorySnapshot, NetworkSnapshot, NetworkSocketEntry, ProcessEntry, ProcessIdentity,
        ProcessMemoryDetail, ProcessOrigin, ProcessSignal, ProcessState, PsiMetrics, SensorKind,
        SensorReading, ServiceScope, SocketProtocol, StartupEntry, SystemSnapshot, SystemdUnit,
        ZramInfo,
    },
};

const GIB: u64 = 1024 * 1024 * 1024;
const MIB: u64 = 1024 * 1024;

#[derive(Debug, Clone)]
struct MockProcessTemplate {
    id: ProcessIdentity,
    ppid: u32,
    uid: u32,
    user: String,
    name: String,
    display_name: String,
    exe: Option<String>,
    cmdline: String,
    cgroup_path: Option<String>,
    origin: ProcessOrigin,
    state: ProcessState,
    base_cpu_pct: f32,
    cpu_amp: f32,
    phase: f64,
    spike_periodic: bool,
    base_mem_private: u64,
    base_mem_rss: u64,
    base_disk_read: u64,
    base_disk_write: u64,
    base_gpu_pct: f32,
    gpu_mem_bytes: u64,
    threads: u32,
    nice: i32,
    open_files: Vec<String>,
    alive: bool,
}

#[derive(Debug)]
struct MockState {
    tick: u64,
    uptime_base_secs: u64,
    processes: Vec<MockProcessTemplate>,
    services: Vec<SystemdUnit>,
    startup_entries: Vec<StartupEntry>,
}

impl MockState {
    fn new() -> Self {
        Self {
            tick: 0,
            uptime_base_secs: 14_820, // ~4h 07m
            processes: default_mock_processes(),
            services: default_mock_services(),
            startup_entries: default_mock_startup_entries(),
        }
    }
}

/// Deterministic, smoothly oscillating Linux desktop telemetry backend for `--mock` and UI demos.
#[derive(Debug, Clone)]
pub struct MockBackend {
    state: Arc<Mutex<MockState>>,
}

/// Stateful mock process controller sharing state with [`MockBackend`].
#[derive(Debug, Clone)]
pub struct MockProcessController {
    state: Arc<Mutex<MockState>>,
}

/// Stateful mock service controller sharing state with [`MockBackend`].
#[derive(Debug, Clone)]
pub struct MockServiceController {
    state: Arc<Mutex<MockState>>,
}

/// Creates a coordinated mock backend and controllers sharing the same in-memory state.
pub fn create_mock_bundle() -> (MockBackend, MockProcessController, MockServiceController) {
    let state = Arc::new(Mutex::new(MockState::new()));
    (
        MockBackend {
            state: Arc::clone(&state),
        },
        MockProcessController {
            state: Arc::clone(&state),
        },
        MockServiceController { state },
    )
}

impl Default for MockBackend {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(MockState::new())),
        }
    }
}

impl MockBackend {
    pub fn new() -> Self {
        Self::default()
    }
}

fn now_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl SystemBackend for MockBackend {
    fn static_info(&self) -> CoreResult<HostStaticInfo> {
        Ok(HostStaticInfo {
            hostname: "thinkpad-z16".to_string(),
            os_name: "Fedora Linux 42 (Workstation Edition)".to_string(),
            kernel_version: "6.13.4-200.fc42.x86_64".to_string(),
            cpu_model: "AMD Ryzen 7 7840HS w/ Radeon 780M Graphics".to_string(),
            physical_cores: 8,
            logical_cores: 16,
            total_memory_bytes: 32 * GIB,
            display_session: "Wayland (KDE Plasma 6)".to_string(),
            cpu_l1_cache_bytes: Some(512 * 1024),
            cpu_l2_cache_bytes: Some(8 * MIB),
            cpu_l3_cache_bytes: Some(16 * MIB),
            cpu_max_freq_mhz: Some(5100),
            cpu_governor: Some("powersave".to_string()),
            cpu_features: vec![
                "AVX-512".to_string(),
                "AVX2".to_string(),
                "AES-NI".to_string(),
                "SHA".to_string(),
                "AMD-V".to_string(),
            ],
            cpu_physical_core_map: (0..8)
                .map(|i| crate::model::CpuPhysicalCoreMap {
                    core_index: i,
                    ccd_index: 0,
                    threads: vec![i, i + 8],
                })
                .collect(),
            cpu_ccd_labels: vec!["CCD 0".to_string()],
            motherboard: Some("Lenovo ThinkPad Z16 Gen 2".to_string()),
            bios_version: Some("N3GET64W (1.64)".to_string()),
            bios_date: Some("02/14/2025".to_string()),
            memory_spec: Some("DDR5 · 6000 MT/s (2 DIMMs)".to_string()),
            memory_slots_total: Some(4),
            memory_dimms: vec![
                MemoryDimmInfo {
                    slot: "DIMM_A1".to_string(),
                    size_bytes: 0,
                    mem_type: None,
                    speed_mts: None,
                    manufacturer: None,
                    part_number: None,
                    form_factor: Some("DIMM".to_string()),
                },
                MemoryDimmInfo {
                    slot: "DIMM_A2".to_string(),
                    size_bytes: 16 * GIB,
                    mem_type: Some("DDR5".to_string()),
                    speed_mts: Some(6000),
                    manufacturer: Some("G.Skill".to_string()),
                    part_number: Some("F5-6000J3038F16G".to_string()),
                    form_factor: Some("DIMM".to_string()),
                },
                MemoryDimmInfo {
                    slot: "DIMM_B1".to_string(),
                    size_bytes: 0,
                    mem_type: None,
                    speed_mts: None,
                    manufacturer: None,
                    part_number: None,
                    form_factor: Some("DIMM".to_string()),
                },
                MemoryDimmInfo {
                    slot: "DIMM_B2".to_string(),
                    size_bytes: 16 * GIB,
                    mem_type: Some("DDR5".to_string()),
                    speed_mts: Some(6000),
                    manufacturer: Some("G.Skill".to_string()),
                    part_number: Some("F5-6000J3038F16G".to_string()),
                    form_factor: Some("DIMM".to_string()),
                },
            ],
            cpu_microcode: Some("0xa704104".to_string()),
            cpu_scaling_driver: Some("amd-pstate-epp".to_string()),
            cpu_epp: Some("balance_performance".to_string()),
            cpu_boost_enabled: Some(true),
            vm_swappiness: Some(60),
            thp_mode: Some("madvise".to_string()),
            tcp_congestion_control: Some("bbr".to_string()),
            default_gateway: Some("192.168.1.1".to_string()),
            dns_servers: vec!["1.1.1.1".to_string(), "8.8.8.8".to_string()],
        })
    }

    fn sample(&mut self, mask: SampleMask) -> CoreResult<SystemSnapshot> {
        let mut st = self
            .state
            .lock()
            .map_err(|_| CoreError::Backend("mock state mutex poisoned".into()))?;
        st.tick = st.tick.saturating_add(1);
        let t = st.tick as f64;

        // Periodic rustc compile burst every ~15 ticks lasting ~4 ticks
        let cycle = st.tick % 18;
        let compile_burst = if (10..=13).contains(&cycle) {
            1.0_f64
        } else if cycle == 9 || cycle == 14 {
            0.45_f64
        } else {
            0.0_f64
        };

        let processes: Vec<ProcessEntry> = if mask.processes {
            st.processes
                .iter()
                .filter(|p| p.alive)
                .map(|p| {
                    let wave = (t * 0.35 + p.phase).sin();
                    let is_stopped = p.state == ProcessState::Stopped;
                    let cpu_pct = if is_stopped {
                        0.0
                    } else {
                        let burst_add = if p.spike_periodic {
                            (compile_burst * 34.0) as f32
                        } else {
                            0.0
                        };
                        (p.base_cpu_pct + p.cpu_amp * wave as f32 + burst_add).clamp(0.0, 98.0)
                    };

                    let mem_jitter = ((t * 0.12 + p.phase).cos() * (8 * MIB) as f64) as i64;
                    let mem_private_bytes =
                        (p.base_mem_private as i64 + mem_jitter).max(4 * MIB as i64) as u64;
                    let mem_rss_bytes = p
                        .base_mem_rss
                        .saturating_add(mem_private_bytes.saturating_sub(p.base_mem_private));

                    let io_factor = if is_stopped {
                        0.0
                    } else if p.spike_periodic {
                        1.0 + compile_burst * 6.0
                    } else {
                        0.7 + 0.3 * (t * 0.4 + p.phase).sin().abs()
                    };

                    ProcessEntry {
                        id: p.id,
                        ppid: p.ppid,
                        uid: p.uid,
                        user: p.user.clone(),
                        name: p.name.clone(),
                        display_name: p.display_name.clone(),
                        exe: p.exe.clone(),
                        cmdline: p.cmdline.clone(),
                        cgroup_path: p.cgroup_path.clone(),
                        origin: p.origin.clone(),
                        state: if is_stopped {
                            ProcessState::Stopped
                        } else if cpu_pct > 2.0 {
                            ProcessState::Running
                        } else {
                            p.state
                        },
                        cpu_pct,
                        mem_private_bytes,
                        mem_rss_bytes,
                        disk_read_bps: (p.base_disk_read as f64 * io_factor) as u64,
                        disk_write_bps: (p.base_disk_write as f64 * io_factor) as u64,
                        gpu_pct: if is_stopped {
                            0.0
                        } else {
                            (p.base_gpu_pct * (0.8 + 0.25 * wave as f32)).clamp(0.0, 100.0)
                        },
                        gpu_mem_bytes: p.gpu_mem_bytes,
                        threads: p.threads,
                        nice: p.nice,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };

        // Aggregate CPU metrics aligned with process load + gentle baseline
        let base_total =
            18.5 + 8.5 * (t * 0.22).sin() + 4.0 * (t * 0.55).cos() + compile_burst * 38.0;
        let total_pct = base_total.clamp(4.0, 96.0) as f32;
        let user_pct = (total_pct * 0.78).clamp(0.0, total_pct);
        let system_pct = (total_pct - user_pct).max(0.5);
        let iowait_pct = (1.1 + 0.8 * (t * 0.3).sin().abs() + compile_burst * 2.4) as f32;

        let cores: Vec<CpuCoreMetric> = (0..16)
            .map(|idx| {
                let core_wave = (t * 0.4 + idx as f64 * 0.65).sin() * 14.0;
                let burst_spread = if idx < 8 {
                    compile_burst * 44.0
                } else {
                    compile_burst * 26.0
                };
                let usage =
                    (total_pct as f64 + core_wave + burst_spread * 0.35).clamp(1.0, 99.5) as f32;
                let freq = (2400.0 + usage as f64 * 26.5) as u32;
                CpuCoreMetric {
                    index: idx,
                    usage_pct: usage,
                    freq_mhz: freq.clamp(1600, 5100),
                }
            })
            .collect();

        let avg_freq_mhz =
            (cores.iter().map(|c| c.freq_mhz as u64).sum::<u64>() / cores.len() as u64) as u32;
        let cpu_temp = 49.0 + (total_pct * 0.34) + (t * 0.15).sin() as f32 * 1.8;
        let cpu_watts = 11.5 + (total_pct * 0.36);

        let cpu = CpuSnapshot {
            total_pct,
            user_pct,
            system_pct,
            iowait_pct,
            softirq_pct: (0.4 + 0.3 * (t * 0.4).sin().abs() + compile_burst * 0.8) as f32,
            steal_pct: 0.0,
            ctxt_per_sec: (18_500.0 + total_pct as f64 * 420.0) as u64,
            intr_per_sec: (6_200.0 + total_pct as f64 * 185.0) as u64,
            procs_running: (2.0 + compile_burst * 6.0) as u32,
            procs_blocked: if compile_burst > 0.5 { 1 } else { 0 },
            avg_freq_mhz,
            temp_celsius: Some(cpu_temp),
            power_watts: Some(cpu_watts),
            load_avg: [
                1.45 + (compile_burst as f32 * 2.1),
                1.62 + (compile_burst as f32 * 0.7),
                1.38,
            ],
            cores,
        };

        // 32 GiB RAM + ZRAM (~3.1x compression ratio)
        let total_mem = 32 * GIB;
        let mem_wave = ((t * 0.08).sin() * (512 * MIB) as f64) as i64;
        let used_mem = ((14 * GIB + 620 * MIB) as i64
            + mem_wave
            + (compile_burst * 900.0 * MIB as f64) as i64) as u64;
        let cached_mem = 6 * GIB + 340 * MIB;
        let buffers_mem = 420 * MIB;
        let available_mem = total_mem.saturating_sub(used_mem);
        let zram_orig = 2 * GIB + 480 * MIB;
        let zram_compr = (zram_orig as f64 / 3.1) as u64; // ~3.1x ratio
        let memory = MemorySnapshot {
            total_bytes: total_mem,
            used_bytes: used_mem,
            available_bytes: available_mem,
            cached_bytes: cached_mem,
            buffers_bytes: buffers_mem,
            swap_total_bytes: 8 * GIB,
            swap_used_bytes: zram_orig,
            zram: Some(ZramInfo {
                orig_data_bytes: zram_orig,
                compr_data_bytes: zram_compr,
                mem_used_total_bytes: zram_compr + 38 * MIB,
            }),
            dirty_bytes: 12 * MIB + (compile_burst * (48 * MIB) as f64) as u64,
            writeback_bytes: if compile_burst > 0.4 { 4 * MIB } else { 0 },
            slab_bytes: GIB + 180 * MIB,
            anon_huge_pages_bytes: 2 * GIB + 512 * MIB,
        };

        let psi = PsiMetrics {
            cpu_some_avg10: (0.45 + compile_burst * 4.8 + (t * 0.2).sin().abs() * 0.6) as f32,
            mem_some_avg10: (0.12 + compile_burst * 0.55) as f32,
            mem_full_avg10: (0.02 + compile_burst * 0.14) as f32,
            io_some_avg10: (0.35 + compile_burst * 2.1 + (t * 0.3).cos().abs() * 0.4) as f32,
            io_full_avg10: (0.08 + compile_burst * 0.62) as f32,
        };

        // Mock data is free to compute, so ignore the mask: returning empty lists on fast ticks
        // made the disk and network readouts flicker to zero, which real backends never do.
        let gpus = {
            let gpu_busy =
                (14.0 + 9.0 * (t * 0.25).sin() + 4.0 * (t * 0.6).cos()).clamp(2.0, 95.0) as f32;
            vec![GpuSnapshot {
                id: "card0".to_string(),
                name: "AMD Radeon 780M Graphics".to_string(),
                vendor: "AMD".to_string(),
                driver: "amdgpu".to_string(),
                busy_pct: gpu_busy,
                vram_used_bytes: GIB
                    + 260 * MIB
                    + ((t * 0.1).sin().abs() * (140 * MIB) as f64) as u64,
                vram_total_bytes: 4 * GIB,
                temp_celsius: Some(46.0 + gpu_busy * 0.22),
                power_watts: Some(5.2 + gpu_busy * 0.18),
                is_discrete: Some(false),
                pcie_link: Some("PCIe 4.0 x16".to_string()),
                pcie_max_link: Some("PCIe 4.0 x16".to_string()),
                rebar_enabled: Some(true),
                fan_rpm: None,
            }]
        };

        let (disks, networks) = {
            let read_bps = (18 * MIB)
                + ((t * 0.45).sin().abs() * (42 * MIB) as f64) as u64
                + (compile_burst * (110 * MIB) as f64) as u64;
            let write_bps = (9 * MIB)
                + ((t * 0.35).cos().abs() * (28 * MIB) as f64) as u64
                + (compile_burst * (75 * MIB) as f64) as u64;
            let disk_busy =
                (6.0 + compile_burst * 32.0 + (t * 0.4).sin().abs() * 11.0).clamp(0.5, 98.0) as f32;

            let disks = vec![DiskSnapshot {
                name: "nvme0n1".to_string(),
                model: "Samsung SSD 990 PRO 2TB".to_string(),
                kind: "NVMe".to_string(),
                total_bytes: 2000 * GIB,
                read_bps,
                write_bps,
                busy_pct: disk_busy,
                temp_celsius: Some(39.5 + (disk_busy * 0.12)),
                smart_health_pct: Some(99),
                interface: Some("NVMe · PCIe 4.0 x4".to_string()),
                pcie_link: Some("PCIe 4.0 x4".to_string()),
                firmware_rev: Some("4B2QJXD7".to_string()),
                serial: Some("S73WNJ0W401298K".to_string()),
                io_scheduler: Some("none".to_string()),
                logical_block_size: Some(512),
                physical_block_size: Some(512),
                queue_depth: Some(1023),
                trim_supported: Some(true),
                read_iops: (read_bps / (16 * 1024)).max(12),
                write_iops: (write_bps / (16 * 1024)).max(8),
                avg_latency_ms: Some((0.18 + disk_busy * 0.012).clamp(0.1, 12.0)),
                in_flight: ((disk_busy / 12.0) as u32).max(1),
                mount_points: vec![
                    crate::model::DiskMountInfo {
                        mount_point: "/".to_string(),
                        filesystem: "btrfs".to_string(),
                        total_bytes: 1860 * GIB,
                        used_bytes: 612 * GIB,
                        avail_bytes: 1248 * GIB,
                    },
                    crate::model::DiskMountInfo {
                        mount_point: "/boot/efi".to_string(),
                        filesystem: "vfat".to_string(),
                        total_bytes: GIB,
                        used_bytes: 142 * MIB,
                        avail_bytes: 882 * MIB,
                    },
                ],
            }];

            let rx_bps = (420 * 1024) + ((t * 0.5).sin().abs() * (3 * MIB) as f64) as u64;
            let tx_bps = (115 * 1024) + ((t * 0.33).cos().abs() * (680 * 1024) as f64) as u64;
            let networks = vec![
                NetworkSnapshot {
                    interface: "wlan0".to_string(),
                    model: Some("Qualcomm WCN685x Wi-Fi 6E".to_string()),
                    is_virtual: false,
                    rx_bps,
                    tx_bps,
                    is_up: true,
                    link_speed_mbps: Some(1200),
                    driver: Some("ath11k_pci".to_string()),
                    ipv4: Some("192.168.1.42".to_string()),
                    ipv4_cidr: Some("192.168.1.42/24".to_string()),
                    ipv6: Some("fe80::a66b:b6ff:fe4c:91e2".to_string()),
                    mtu: Some(1500),
                    rx_pps: (rx_bps / 1100).max(24),
                    tx_pps: (tx_bps / 900).max(12),
                    rx_errors: 0,
                    tx_errors: 0,
                    rx_drops: 2,
                    tx_drops: 0,
                    wifi_signal_dbm: Some(-54),
                    mac_address: Some("a4:6b:b6:4c:91:e2".to_string()),
                },
                NetworkSnapshot {
                    interface: "lo".to_string(),
                    model: Some("Loopback".to_string()),
                    is_virtual: true,
                    rx_bps: 18_400,
                    tx_bps: 18_400,
                    is_up: true,
                    link_speed_mbps: None,
                    driver: None,
                    ipv4: Some("127.0.0.1".to_string()),
                    ipv4_cidr: Some("127.0.0.1/8".to_string()),
                    ipv6: Some("::1".to_string()),
                    mtu: Some(65536),
                    rx_pps: 18,
                    tx_pps: 18,
                    rx_errors: 0,
                    tx_errors: 0,
                    rx_drops: 0,
                    tx_drops: 0,
                    wifi_signal_dbm: None,
                    mac_address: None,
                },
            ];
            (disks, networks)
        };

        let (sensors, battery) = if mask.sensors {
            let sensors = vec![
                SensorReading {
                    chip: "k10temp-pci-00c3".to_string(),
                    label: "Tctl".to_string(),
                    kind: SensorKind::Temperature,
                    value: cpu_temp,
                    unit: "°C".to_string(),
                },
                SensorReading {
                    chip: "amdgpu-pci-c400".to_string(),
                    label: "edge".to_string(),
                    kind: SensorKind::Temperature,
                    value: 46.0 + (total_pct * 0.18),
                    unit: "°C".to_string(),
                },
                SensorReading {
                    chip: "amdgpu-pci-c400".to_string(),
                    label: "PPT".to_string(),
                    kind: SensorKind::PowerWatts,
                    value: cpu_watts,
                    unit: "W".to_string(),
                },
                SensorReading {
                    chip: "nvme-pci-0100".to_string(),
                    label: "Composite".to_string(),
                    kind: SensorKind::Temperature,
                    value: 40.2 + (t * 0.1).sin() as f32 * 1.4,
                    unit: "°C".to_string(),
                },
                SensorReading {
                    chip: "thinkpad-isa-0000".to_string(),
                    label: "fan1".to_string(),
                    kind: SensorKind::FanRpm,
                    value: 2150.0 + (total_pct * 22.0),
                    unit: "RPM".to_string(),
                },
                SensorReading {
                    chip: "BAT0-acpi-0".to_string(),
                    label: "in0".to_string(),
                    kind: SensorKind::Voltage,
                    value: 15.84,
                    unit: "V".to_string(),
                },
            ];

            let battery = Some(BatteryInfo {
                capacity_pct: (78.0 + ((st.tick as f32) * 0.02)).min(100.0),
                charging: true,
                on_ac_power: true,
                power_watts: Some(18.6),
                time_remaining_mins: Some(41),
            });

            (sensors, battery)
        } else {
            (Vec::new(), None)
        };

        Ok(SystemSnapshot {
            timestamp_ms: now_timestamp_ms(),
            uptime_secs: st.uptime_base_secs.saturating_add(st.tick),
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
        let st = self
            .state
            .lock()
            .map_err(|_| CoreError::Backend("mock state mutex poisoned".into()))?;
        let proc = st
            .processes
            .iter()
            .find(|p| p.alive && p.id == id)
            .ok_or(CoreError::ProcessNotFound(id.pid))?;

        let shared_bytes = proc.base_mem_rss.saturating_sub(proc.base_mem_private);
        let pss_bytes = proc.base_mem_private.saturating_add(shared_bytes / 3);
        let swap_bytes = proc.base_mem_private / 12;

        let cwd = if proc.uid == 0 {
            Some("/".to_string())
        } else {
            Some(format!("/home/{}/projects/coolview", proc.user))
        };
        let environ = vec![
            ("GITHUB_TOKEN".into(), "••••••••".into()),
            ("HOME".into(), format!("/home/{}", proc.user)),
            ("LANG".into(), "en_US.UTF-8".into()),
            ("PATH".into(), "/usr/local/bin:/usr/bin:/bin".into()),
            ("WAYLAND_DISPLAY".into(), "wayland-0".into()),
            ("XDG_SESSION_TYPE".into(), "wayland".into()),
        ];

        Ok(ProcessMemoryDetail {
            id,
            rss_bytes: proc.base_mem_rss,
            pss_bytes,
            private_bytes: proc.base_mem_private,
            shared_bytes,
            swap_bytes,
            open_fds: proc.open_files.len() + 18,
            open_files_preview: proc.open_files.clone(),
            cwd,
            environ,
        })
    }

    fn list_sockets(&self) -> CoreResult<Vec<NetworkSocketEntry>> {
        Ok(vec![
            NetworkSocketEntry {
                protocol: SocketProtocol::Tcp,
                local_addr: "127.0.0.1".into(),
                local_port: 5432,
                remote_addr: "0.0.0.0".into(),
                remote_port: 0,
                state: "LISTEN".into(),
                pid: Some(4100),
                process_name: Some("postgres".into()),
            },
            NetworkSocketEntry {
                protocol: SocketProtocol::Tcp,
                local_addr: "192.168.1.42".into(),
                local_port: 49182,
                remote_addr: "140.82.114.4".into(),
                remote_port: 443,
                state: "ESTABLISHED".into(),
                pid: Some(3200),
                process_name: Some("firefox".into()),
            },
            NetworkSocketEntry {
                protocol: SocketProtocol::Tcp6,
                local_addr: "::1".into(),
                local_port: 5432,
                remote_addr: "::".into(),
                remote_port: 0,
                state: "LISTEN".into(),
                pid: Some(4100),
                process_name: Some("postgres".into()),
            },
            NetworkSocketEntry {
                protocol: SocketProtocol::Tcp,
                local_addr: "127.0.0.1".into(),
                local_port: 38421,
                remote_addr: "127.0.0.1".into(),
                remote_port: 5432,
                state: "ESTABLISHED".into(),
                pid: Some(2100),
                process_name: Some("zed-editor".into()),
            },
            NetworkSocketEntry {
                protocol: SocketProtocol::Udp,
                local_addr: "127.0.0.53".into(),
                local_port: 53,
                remote_addr: "0.0.0.0".into(),
                remote_port: 0,
                state: "LISTEN".into(),
                pid: Some(1),
                process_name: Some("systemd-resolved".into()),
            },
        ])
    }

    fn list_services(&self) -> CoreResult<Vec<SystemdUnit>> {
        let st = self
            .state
            .lock()
            .map_err(|_| CoreError::Backend("mock state mutex poisoned".into()))?;
        Ok(st.services.clone())
    }

    fn list_startup_entries(&self) -> CoreResult<Vec<StartupEntry>> {
        let st = self
            .state
            .lock()
            .map_err(|_| CoreError::Backend("mock state mutex poisoned".into()))?;
        Ok(st.startup_entries.clone())
    }

    fn find_file_locks(&self, target: &Path) -> CoreResult<Vec<FileLockMatch>> {
        let st = self
            .state
            .lock()
            .map_err(|_| CoreError::Backend("mock state mutex poisoned".into()))?;
        let needle = target.to_string_lossy();
        let mut matches = Vec::new();

        for p in st.processes.iter().filter(|p| p.alive) {
            for (idx, file) in p.open_files.iter().enumerate() {
                if file == needle.as_ref() || (!needle.is_empty() && file.contains(needle.as_ref()))
                {
                    matches.push(FileLockMatch {
                        id: p.id,
                        process_name: p.display_name.clone(),
                        fd_or_map: format!("fd:{}", idx + 3),
                        matched_path: file.clone(),
                        lock_mode: if file.ends_with(".lock") || file.contains("pgdata") {
                            "FLOCK WRITE".into()
                        } else {
                            "OPEN RDWR".into()
                        },
                    });
                }
            }
        }

        Ok(matches)
    }

    fn boot_timing(&self) -> CoreResult<BootTimingReport> {
        Ok(BootTimingReport {
            available: true,
            firmware_ms: Some(4_200),
            loader_ms: Some(1_100),
            kernel_ms: Some(1_800),
            initrd_ms: Some(1_400),
            userspace_ms: Some(5_600),
            total_ms: Some(14_100),
            top_units: vec![
                BootUnitTiming {
                    unit: "NetworkManager-wait-online.service".into(),
                    duration_ms: 3_420,
                },
                BootUnitTiming {
                    unit: "docker.service".into(),
                    duration_ms: 1_680,
                },
                BootUnitTiming {
                    unit: "plymouth-quit-wait.service".into(),
                    duration_ms: 1_240,
                },
                BootUnitTiming {
                    unit: "systemd-udev-settle.service".into(),
                    duration_ms: 960,
                },
                BootUnitTiming {
                    unit: "fwupd.service".into(),
                    duration_ms: 740,
                },
                BootUnitTiming {
                    unit: "postgresql.service".into(),
                    duration_ms: 610,
                },
                BootUnitTiming {
                    unit: "ModemManager.service".into(),
                    duration_ms: 480,
                },
                BootUnitTiming {
                    unit: "udisks2.service".into(),
                    duration_ms: 350,
                },
                BootUnitTiming {
                    unit: "firewalld.service".into(),
                    duration_ms: 290,
                },
                BootUnitTiming {
                    unit: "systemd-journal-flush.service".into(),
                    duration_ms: 210,
                },
            ],
            note: None,
        })
    }
}

impl ProcessController for MockProcessController {
    fn send_signal(&self, id: ProcessIdentity, signal: ProcessSignal) -> CoreResult<()> {
        let mut st = self
            .state
            .lock()
            .map_err(|_| CoreError::Backend("mock state mutex poisoned".into()))?;
        let proc = st
            .processes
            .iter_mut()
            .find(|p| p.alive && p.id == id)
            .ok_or(CoreError::ProcessNotFound(id.pid))?;

        match signal {
            ProcessSignal::Term | ProcessSignal::Kill => {
                if proc.id.pid == 1 {
                    return Err(CoreError::PermissionDenied(
                        "cannot terminate PID 1 (systemd)".into(),
                    ));
                }
                proc.alive = false;
            }
            ProcessSignal::Stop => {
                proc.state = ProcessState::Stopped;
            }
            ProcessSignal::Cont => {
                proc.state = ProcessState::Running;
            }
            ProcessSignal::Hup => {}
        }

        Ok(())
    }

    fn set_nice(&self, id: ProcessIdentity, nice: i32) -> CoreResult<()> {
        let mut st = self
            .state
            .lock()
            .map_err(|_| CoreError::Backend("mock state mutex poisoned".into()))?;
        let proc = st
            .processes
            .iter_mut()
            .find(|p| p.alive && p.id == id)
            .ok_or(CoreError::ProcessNotFound(id.pid))?;

        proc.nice = nice.clamp(-20, 19);
        Ok(())
    }

    fn set_ionice(
        &self,
        _id: ProcessIdentity,
        _class: IoPriorityClass,
        _level: u8,
    ) -> CoreResult<()> {
        Ok(())
    }
}

impl ServiceController for MockServiceController {
    fn start(&self, unit: &str, scope: ServiceScope) -> CoreResult<()> {
        let mut st = self
            .state
            .lock()
            .map_err(|_| CoreError::Backend("mock state mutex poisoned".into()))?;
        let svc = st
            .services
            .iter_mut()
            .find(|s| s.name == unit && s.scope == scope)
            .ok_or_else(|| CoreError::Backend(format!("unit not found: {unit}")))?;
        svc.active_state = "active".into();
        svc.sub_state = "running".into();
        Ok(())
    }

    fn stop(&self, unit: &str, scope: ServiceScope) -> CoreResult<()> {
        let mut st = self
            .state
            .lock()
            .map_err(|_| CoreError::Backend("mock state mutex poisoned".into()))?;
        let svc = st
            .services
            .iter_mut()
            .find(|s| s.name == unit && s.scope == scope)
            .ok_or_else(|| CoreError::Backend(format!("unit not found: {unit}")))?;
        svc.active_state = "inactive".into();
        svc.sub_state = "dead".into();
        Ok(())
    }

    fn restart(&self, unit: &str, scope: ServiceScope) -> CoreResult<()> {
        let mut st = self
            .state
            .lock()
            .map_err(|_| CoreError::Backend("mock state mutex poisoned".into()))?;
        let svc = st
            .services
            .iter_mut()
            .find(|s| s.name == unit && s.scope == scope)
            .ok_or_else(|| CoreError::Backend(format!("unit not found: {unit}")))?;
        svc.active_state = "active".into();
        svc.sub_state = "running".into();
        Ok(())
    }

    fn disable_unit(&self, _unit: &str, _scope: ServiceScope) -> CoreResult<()> {
        Ok(())
    }

    fn read_service_logs(
        &self,
        unit: &str,
        scope: ServiceScope,
        _lines: usize,
    ) -> CoreResult<String> {
        let scope_label = match scope {
            ServiceScope::System => "system",
            ServiceScope::User => "user",
        };
        Ok(format!(
            "2026-04-12T08:10:01+0000 thinkpad-z16 systemd[1]: Starting {unit} ({scope_label})...\n\
             2026-04-12T08:10:01+0000 thinkpad-z16 {unit}[1240]: Configuration loaded cleanly\n\
             2026-04-12T08:10:02+0000 thinkpad-z16 {unit}[1240]: Listening on IPC socket\n\
             2026-04-12T08:10:02+0000 thinkpad-z16 systemd[1]: Started {unit}.\n\
             2026-04-12T08:14:30+0000 thinkpad-z16 {unit}[1240]: Health check passed (0 warnings)"
        ))
    }

    fn set_startup_enabled(&self, entry: &StartupEntry, enabled: bool) -> CoreResult<()> {
        if let Ok(mut st) = self.state.lock()
            && let Some(item) = st
                .startup_entries
                .iter_mut()
                .find(|s| s.source_path == entry.source_path || s.name == entry.name)
        {
            item.enabled = enabled;
        }
        Ok(())
    }
}

fn default_mock_processes() -> Vec<MockProcessTemplate> {
    vec![
        MockProcessTemplate {
            id: ProcessIdentity { pid: 1, start_time_ticks: 10 },
            ppid: 0,
            uid: 0,
            user: "root".into(),
            name: "systemd".into(),
            display_name: "systemd".into(),
            exe: Some("/usr/lib/systemd/systemd".into()),
            cmdline: "/usr/lib/systemd/systemd --switched-root --system".into(),
            cgroup_path: Some("/init.scope".into()),
            origin: ProcessOrigin::SystemDaemon,
            state: ProcessState::Sleeping,
            base_cpu_pct: 0.2,
            cpu_amp: 0.1,
            phase: 0.0,
            spike_periodic: false,
            base_mem_private: 14 * MIB,
            base_mem_rss: 22 * MIB,
            base_disk_read: 4096,
            base_disk_write: 2048,
            base_gpu_pct: 0.0,
            gpu_mem_bytes: 0,
            threads: 1,
            nice: 0,
            open_files: vec!["/run/systemd/journal/stdout".into()],
            alive: true,
        },
        MockProcessTemplate {
            id: ProcessIdentity { pid: 1024, start_time_ticks: 840 },
            ppid: 1,
            uid: 1000,
            user: "alex".into(),
            name: "kwin_wayland".into(),
            display_name: "KWin Wayland".into(),
            exe: Some("/usr/bin/kwin_wayland".into()),
            cmdline: "/usr/bin/kwin_wayland --wayland-fd 7 --socket wayland-0".into(),
            cgroup_path: Some("/user.slice/user-1000.slice/user@1000.service/session.slice/app-org.kde.kwin-1024.scope".into()),
            origin: ProcessOrigin::DesktopApp { app_id: "org.kde.kwin".into() },
            state: ProcessState::Running,
            base_cpu_pct: 3.4,
            cpu_amp: 1.5,
            phase: 0.6,
            spike_periodic: false,
            base_mem_private: 245 * MIB,
            base_mem_rss: 390 * MIB,
            base_disk_read: 0,
            base_disk_write: 0,
            base_gpu_pct: 6.5,
            gpu_mem_bytes: 310 * MIB,
            threads: 14,
            nice: -5,
            open_files: vec!["/dev/dri/renderD128".into(), "/run/user/1000/wayland-0".into()],
            alive: true,
        },
        MockProcessTemplate {
            id: ProcessIdentity { pid: 1150, start_time_ticks: 910 },
            ppid: 1,
            uid: 1000,
            user: "alex".into(),
            name: "pipewire".into(),
            display_name: "PipeWire".into(),
            exe: Some("/usr/bin/pipewire".into()),
            cmdline: "/usr/bin/pipewire".into(),
            cgroup_path: Some("/user.slice/user-1000.slice/user@1000.service/session.slice/pipewire.service".into()),
            origin: ProcessOrigin::UserService { unit: "pipewire.service".into() },
            state: ProcessState::Sleeping,
            base_cpu_pct: 0.9,
            cpu_amp: 0.4,
            phase: 1.1,
            spike_periodic: false,
            base_mem_private: 28 * MIB,
            base_mem_rss: 46 * MIB,
            base_disk_read: 0,
            base_disk_write: 0,
            base_gpu_pct: 0.0,
            gpu_mem_bytes: 0,
            threads: 4,
            nice: -11,
            open_files: vec!["/run/user/1000/pipewire-0".into(), "/dev/snd/pcmC0D0p".into()],
            alive: true,
        },
        MockProcessTemplate {
            id: ProcessIdentity { pid: 2100, start_time_ticks: 2450 },
            ppid: 1024,
            uid: 1000,
            user: "alex".into(),
            name: "zed-editor".into(),
            display_name: "Zed".into(),
            exe: Some("/usr/libexec/zed-editor".into()),
            cmdline: "/usr/libexec/zed-editor /home/alex/projects/coolview".into(),
            cgroup_path: Some("/user.slice/user-1000.slice/user@1000.service/app.slice/app-dev.zed.Zed-2100.scope".into()),
            origin: ProcessOrigin::DesktopApp { app_id: "dev.zed.Zed".into() },
            state: ProcessState::Running,
            base_cpu_pct: 5.2,
            cpu_amp: 2.8,
            phase: 1.7,
            spike_periodic: false,
            base_mem_private: 840 * MIB,
            base_mem_rss: 1040 * MIB,
            base_disk_read: MIB,
            base_disk_write: 320 * 1024,
            base_gpu_pct: 3.2,
            gpu_mem_bytes: 220 * MIB,
            threads: 28,
            nice: 0,
            open_files: vec![
                "/home/alex/projects/coolview/Cargo.toml".into(),
                "/home/alex/.local/share/zed/db/0-stable/db.sqlite".into(),
            ],
            alive: true,
        },
        MockProcessTemplate {
            id: ProcessIdentity { pid: 3200, start_time_ticks: 3100 },
            ppid: 1024,
            uid: 1000,
            user: "alex".into(),
            name: "firefox".into(),
            display_name: "Firefox".into(),
            exe: Some("/app/lib/firefox/firefox".into()),
            cmdline: "/app/lib/firefox/firefox --new-window".into(),
            cgroup_path: Some("/user.slice/user-1000.slice/user@1000.service/app.slice/app-flatpak-org.mozilla.firefox-3200.scope".into()),
            origin: ProcessOrigin::Flatpak { app_id: "org.mozilla.firefox".into() },
            state: ProcessState::Running,
            base_cpu_pct: 4.8,
            cpu_amp: 2.3,
            phase: 2.2,
            spike_periodic: false,
            base_mem_private: 620 * MIB,
            base_mem_rss: 860 * MIB,
            base_disk_read: 640 * 1024,
            base_disk_write: 512 * 1024,
            base_gpu_pct: 4.1,
            gpu_mem_bytes: 410 * MIB,
            threads: 62,
            nice: 0,
            open_files: vec![
                "/home/alex/.var/app/org.mozilla.firefox/.mozilla/firefox/default/places.sqlite".into(),
                "/dev/dri/renderD128".into(),
            ],
            alive: true,
        },
        MockProcessTemplate {
            id: ProcessIdentity { pid: 3245, start_time_ticks: 3142 },
            ppid: 3200,
            uid: 1000,
            user: "alex".into(),
            name: "Isolated Web Co".into(),
            display_name: "Firefox Web Content".into(),
            exe: Some("/app/lib/firefox/firefox".into()),
            cmdline: "/app/lib/firefox/firefox -contentproc -childID 4 -isForBrowser".into(),
            cgroup_path: Some("/user.slice/user-1000.slice/user@1000.service/app.slice/app-flatpak-org.mozilla.firefox-3200.scope".into()),
            origin: ProcessOrigin::Flatpak { app_id: "org.mozilla.firefox".into() },
            state: ProcessState::Running,
            base_cpu_pct: 3.1,
            cpu_amp: 1.9,
            phase: 2.8,
            spike_periodic: false,
            base_mem_private: 510 * MIB,
            base_mem_rss: 690 * MIB,
            base_disk_read: 128 * 1024,
            base_disk_write: 64 * 1024,
            base_gpu_pct: 0.0,
            gpu_mem_bytes: 0,
            threads: 24,
            nice: 0,
            open_files: vec!["/memfd:mozilla-ipc".into()],
            alive: true,
        },
        MockProcessTemplate {
            id: ProcessIdentity { pid: 3280, start_time_ticks: 3190 },
            ppid: 3200,
            uid: 1000,
            user: "alex".into(),
            name: "WebExtensions".into(),
            display_name: "Firefox WebExtensions".into(),
            exe: Some("/app/lib/firefox/firefox".into()),
            cmdline: "/app/lib/firefox/firefox -contentproc -childID 1 -isForBrowser".into(),
            cgroup_path: Some("/user.slice/user-1000.slice/user@1000.service/app.slice/app-flatpak-org.mozilla.firefox-3200.scope".into()),
            origin: ProcessOrigin::Flatpak { app_id: "org.mozilla.firefox".into() },
            state: ProcessState::Sleeping,
            base_cpu_pct: 0.6,
            cpu_amp: 0.4,
            phase: 3.4,
            spike_periodic: false,
            base_mem_private: 148 * MIB,
            base_mem_rss: 230 * MIB,
            base_disk_read: 0,
            base_disk_write: 0,
            base_gpu_pct: 0.0,
            gpu_mem_bytes: 0,
            threads: 16,
            nice: 0,
            open_files: vec!["/memfd:mozilla-ipc".into()],
            alive: true,
        },
        MockProcessTemplate {
            id: ProcessIdentity { pid: 3310, start_time_ticks: 3215 },
            ppid: 3200,
            uid: 1000,
            user: "alex".into(),
            name: "RDD Process".into(),
            display_name: "Firefox Media Decoder".into(),
            exe: Some("/app/lib/firefox/firefox".into()),
            cmdline: "/app/lib/firefox/firefox -contentproc -parentBuildID 20260201 -rdd".into(),
            cgroup_path: Some("/user.slice/user-1000.slice/user@1000.service/app.slice/app-flatpak-org.mozilla.firefox-3200.scope".into()),
            origin: ProcessOrigin::Flatpak { app_id: "org.mozilla.firefox".into() },
            state: ProcessState::Sleeping,
            base_cpu_pct: 1.2,
            cpu_amp: 0.7,
            phase: 3.9,
            spike_periodic: false,
            base_mem_private: 92 * MIB,
            base_mem_rss: 145 * MIB,
            base_disk_read: 0,
            base_disk_write: 0,
            base_gpu_pct: 2.8,
            gpu_mem_bytes: 165 * MIB,
            threads: 9,
            nice: 0,
            open_files: vec!["/dev/dri/renderD128".into()],
            alive: true,
        },
        MockProcessTemplate {
            id: ProcessIdentity { pid: 4100, start_time_ticks: 4020 },
            ppid: 1,
            uid: 999,
            user: "postgres".into(),
            name: "postgres".into(),
            display_name: "PostgreSQL (postgres:16-alpine)".into(),
            exe: Some("/usr/local/bin/postgres".into()),
            cmdline: "postgres -c shared_buffers=256MB -c max_connections=100".into(),
            cgroup_path: Some("/system.slice/docker-postgres16alpine9a4f2c.scope".into()),
            origin: ProcessOrigin::Container {
                runtime: "docker".into(),
                id: "postgres:16-alpine".into(),
            },
            state: ProcessState::Sleeping,
            base_cpu_pct: 1.8,
            cpu_amp: 1.1,
            phase: 4.5,
            spike_periodic: false,
            base_mem_private: 310 * MIB,
            base_mem_rss: 540 * MIB,
            base_disk_read: 2 * MIB,
            base_disk_write: 3 * MIB,
            base_gpu_pct: 0.0,
            gpu_mem_bytes: 0,
            threads: 8,
            nice: 0,
            open_files: vec![
                "/var/lib/postgresql/data/pgdata/postmaster.pid".into(),
                "/var/lib/postgresql/data/pgdata/pg_wal/000000010000000000000001".into(),
            ],
            alive: true,
        },
        MockProcessTemplate {
            id: ProcessIdentity { pid: 4118, start_time_ticks: 4055 },
            ppid: 4100,
            uid: 999,
            user: "postgres".into(),
            name: "postgres".into(),
            display_name: "PostgreSQL Background Writer".into(),
            exe: Some("/usr/local/bin/postgres".into()),
            cmdline: "postgres: background writer".into(),
            cgroup_path: Some("/system.slice/docker-postgres16alpine9a4f2c.scope".into()),
            origin: ProcessOrigin::Container {
                runtime: "docker".into(),
                id: "postgres:16-alpine".into(),
            },
            state: ProcessState::Sleeping,
            base_cpu_pct: 0.5,
            cpu_amp: 0.3,
            phase: 5.0,
            spike_periodic: false,
            base_mem_private: 68 * MIB,
            base_mem_rss: 290 * MIB,
            base_disk_read: 256 * 1024,
            base_disk_write: MIB,
            base_gpu_pct: 0.0,
            gpu_mem_bytes: 0,
            threads: 1,
            nice: 0,
            open_files: vec!["/var/lib/postgresql/data/pgdata/base/16384/1259".into()],
            alive: true,
        },
        MockProcessTemplate {
            id: ProcessIdentity { pid: 5200, start_time_ticks: 5800 },
            ppid: 2100,
            uid: 1000,
            user: "alex".into(),
            name: "cargo".into(),
            display_name: "cargo".into(),
            exe: Some("/home/alex/.cargo/bin/cargo".into()),
            cmdline: "cargo check --workspace --all-targets".into(),
            cgroup_path: Some("/user.slice/user-1000.slice/session-2.scope".into()),
            origin: ProcessOrigin::CliProcess,
            state: ProcessState::Sleeping,
            base_cpu_pct: 1.4,
            cpu_amp: 0.9,
            phase: 5.4,
            spike_periodic: false,
            base_mem_private: 112 * MIB,
            base_mem_rss: 140 * MIB,
            base_disk_read: 2 * MIB,
            base_disk_write: 512 * 1024,
            base_gpu_pct: 0.0,
            gpu_mem_bytes: 0,
            threads: 6,
            nice: 0,
            open_files: vec!["/home/alex/projects/coolview/Cargo.lock".into()],
            alive: true,
        },
        MockProcessTemplate {
            id: ProcessIdentity { pid: 5240, start_time_ticks: 5825 },
            ppid: 5200,
            uid: 1000,
            user: "alex".into(),
            name: "rustc".into(),
            display_name: "rustc".into(),
            exe: Some("/home/alex/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin/rustc".into()),
            cmdline: "rustc --crate-name coolview_core --edition=2024 crates/coolview-core/src/lib.rs".into(),
            cgroup_path: Some("/user.slice/user-1000.slice/session-2.scope".into()),
            origin: ProcessOrigin::CliProcess,
            state: ProcessState::Running,
            base_cpu_pct: 6.5,
            cpu_amp: 3.5,
            phase: 0.3,
            spike_periodic: true,
            base_mem_private: 490 * MIB,
            base_mem_rss: 560 * MIB,
            base_disk_read: 8 * MIB,
            base_disk_write: 4 * MIB,
            base_gpu_pct: 0.0,
            gpu_mem_bytes: 0,
            threads: 12,
            nice: 0,
            open_files: vec![
                "/home/alex/projects/coolview/target/debug/deps/libcoolview_core.rlib".into(),
                "/home/alex/projects/coolview/Cargo.lock".into(),
            ],
            alive: true,
        },
        MockProcessTemplate {
            id: ProcessIdentity { pid: 6000, start_time_ticks: 6100 },
            ppid: 1024,
            uid: 1000,
            user: "alex".into(),
            name: "coolview".into(),
            display_name: "Coolview".into(),
            exe: Some("/usr/bin/coolview".into()),
            cmdline: "coolview --mock".into(),
            cgroup_path: Some("/user.slice/user-1000.slice/user@1000.service/app.slice/app-io.coolview.Coolview-6000.scope".into()),
            origin: ProcessOrigin::DesktopApp { app_id: "io.coolview.Coolview".into() },
            state: ProcessState::Running,
            base_cpu_pct: 0.8,
            cpu_amp: 0.3,
            phase: 2.0,
            spike_periodic: false,
            base_mem_private: 64 * MIB,
            base_mem_rss: 112 * MIB,
            base_disk_read: 0,
            base_disk_write: 0,
            base_gpu_pct: 1.1,
            gpu_mem_bytes: 48 * MIB,
            threads: 6,
            nice: 0,
            open_files: vec!["/run/user/1000/coolview.sock".into()],
            alive: true,
        },
    ]
}

fn default_mock_services() -> Vec<SystemdUnit> {
    vec![
        SystemdUnit {
            name: "docker.service".into(),
            description: "Docker Application Container Engine".into(),
            load_state: "loaded".into(),
            active_state: "active".into(),
            sub_state: "running".into(),
            scope: ServiceScope::System,
            memory_bytes: Some(148 * MIB),
            main_pid: Some(980),
        },
        SystemdUnit {
            name: "NetworkManager.service".into(),
            description: "Network Manager".into(),
            load_state: "loaded".into(),
            active_state: "active".into(),
            sub_state: "running".into(),
            scope: ServiceScope::System,
            memory_bytes: Some(32 * MIB),
            main_pid: Some(742),
        },
        SystemdUnit {
            name: "sshd.service".into(),
            description: "OpenSSH server daemon".into(),
            load_state: "loaded".into(),
            active_state: "inactive".into(),
            sub_state: "dead".into(),
            scope: ServiceScope::System,
            memory_bytes: None,
            main_pid: None,
        },
        SystemdUnit {
            name: "pipewire.service".into(),
            description: "PipeWire Multimedia Service".into(),
            load_state: "loaded".into(),
            active_state: "active".into(),
            sub_state: "running".into(),
            scope: ServiceScope::User,
            memory_bytes: Some(46 * MIB),
            main_pid: Some(1150),
        },
        SystemdUnit {
            name: "wireplumber.service".into(),
            description: "Multimedia Service Session Manager".into(),
            load_state: "loaded".into(),
            active_state: "active".into(),
            sub_state: "running".into(),
            scope: ServiceScope::User,
            memory_bytes: Some(28 * MIB),
            main_pid: Some(1158),
        },
        SystemdUnit {
            name: "xdg-desktop-portal.service".into(),
            description: "Portal service".into(),
            load_state: "loaded".into(),
            active_state: "active".into(),
            sub_state: "running".into(),
            scope: ServiceScope::User,
            memory_bytes: Some(36 * MIB),
            main_pid: Some(1210),
        },
    ]
}

fn default_mock_startup_entries() -> Vec<StartupEntry> {
    vec![
        StartupEntry {
            name: "Coolview System Monitor".into(),
            exec: "/usr/bin/coolview --background".into(),
            source_path: "/home/alex/.config/autostart/coolview.desktop".into(),
            enabled: true,
            is_system_wide: false,
        },
        StartupEntry {
            name: "Polkit Authentication Agent".into(),
            exec: "/usr/libexec/kf6/polkit-kde-authentication-agent-1".into(),
            source_path: "/etc/xdg/autostart/polkit-kde-authentication-agent-1.desktop".into(),
            enabled: true,
            is_system_wide: true,
        },
        StartupEntry {
            name: "Nextcloud Sync".into(),
            exec: "/usr/bin/nextcloud --background".into(),
            source_path:
                "/home/alex/.config/autostart/com.nextcloud.desktopclient.nextcloud.desktop".into(),
            enabled: false,
            is_system_wide: false,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_bundle_samples_and_mutates_state() {
        let (mut backend, proc_ctrl, svc_ctrl) = create_mock_bundle();

        let info = backend.static_info().expect("static info");
        assert_eq!(info.physical_cores, 8);
        assert_eq!(info.logical_cores, 16);

        let snap = backend.sample(SampleMask::default()).expect("sample");
        assert_eq!(snap.cpu.cores.len(), 16);
        assert!(snap.memory.zram.as_ref().unwrap().compression_ratio() > 3.0);
        assert!(snap.processes.len() >= 12);

        let rustc = snap
            .processes
            .iter()
            .find(|p| p.name == "rustc")
            .expect("rustc process");
        let rustc_id = rustc.id;

        // Inspect detail
        let detail = backend.inspect_process_detail(rustc_id).expect("detail");
        assert!(detail.pss_bytes >= detail.private_bytes);
        assert!(detail.pss_bytes <= detail.rss_bytes);

        // Find file lock
        let locks = backend
            .find_file_locks(Path::new("Cargo.lock"))
            .expect("locks");
        assert!(!locks.is_empty());

        // Set nice & stop & kill
        proc_ctrl.set_nice(rustc_id, 10).expect("set nice");
        proc_ctrl
            .send_signal(rustc_id, ProcessSignal::Stop)
            .expect("stop");
        let snap2 = backend.sample(SampleMask::default()).expect("sample 2");
        let rustc2 = snap2
            .processes
            .iter()
            .find(|p| p.id == rustc_id)
            .expect("rustc still present");
        assert_eq!(rustc2.nice, 10);
        assert_eq!(rustc2.state, ProcessState::Stopped);

        proc_ctrl
            .send_signal(rustc_id, ProcessSignal::Term)
            .expect("term");
        let snap3 = backend.sample(SampleMask::default()).expect("sample 3");
        assert!(snap3.processes.iter().all(|p| p.id != rustc_id));

        // Service toggle
        svc_ctrl
            .start("sshd.service", ServiceScope::System)
            .expect("start sshd");
        let services = backend.list_services().expect("services");
        let sshd = services
            .iter()
            .find(|s| s.name == "sshd.service")
            .expect("sshd");
        assert_eq!(sshd.active_state, "active");
    }
}
