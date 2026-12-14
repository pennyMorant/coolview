use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuPhysicalCoreMap {
    /// Zero-based physical core index (`0..physical_cores`).
    pub core_index: usize,
    /// Zero-based CCD / L3 cache cluster index (`0` for CCD 0, `1` for CCD 1, etc.).
    pub ccd_index: usize,
    /// Logical OS CPU thread IDs belonging to this physical core (e.g. `[0, 16]` for SMT).
    pub threads: Vec<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryDimmInfo {
    pub slot: String,
    pub size_bytes: u64,
    pub mem_type: Option<String>,
    pub speed_mts: Option<u32>,
    pub manufacturer: Option<String>,
    pub part_number: Option<String>,
    pub form_factor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostStaticInfo {
    pub hostname: String,
    pub os_name: String,
    pub kernel_version: String,
    pub cpu_model: String,
    pub physical_cores: usize,
    pub logical_cores: usize,
    pub total_memory_bytes: u64,
    pub display_session: String,
    #[serde(default)]
    pub cpu_l1_cache_bytes: Option<u64>,
    #[serde(default)]
    pub cpu_l2_cache_bytes: Option<u64>,
    #[serde(default)]
    pub cpu_l3_cache_bytes: Option<u64>,
    #[serde(default)]
    pub cpu_max_freq_mhz: Option<u32>,
    #[serde(default)]
    pub cpu_governor: Option<String>,
    #[serde(default)]
    pub cpu_features: Vec<String>,
    #[serde(default)]
    pub cpu_physical_core_map: Vec<CpuPhysicalCoreMap>,
    #[serde(default)]
    pub cpu_ccd_labels: Vec<String>,
    #[serde(default)]
    pub motherboard: Option<String>,
    #[serde(default)]
    pub bios_version: Option<String>,
    #[serde(default)]
    pub bios_date: Option<String>,
    #[serde(default)]
    pub memory_spec: Option<String>,
    #[serde(default)]
    pub memory_slots_total: Option<usize>,
    #[serde(default)]
    pub memory_dimms: Vec<MemoryDimmInfo>,
    #[serde(default)]
    pub cpu_microcode: Option<String>,
    #[serde(default)]
    pub cpu_scaling_driver: Option<String>,
    #[serde(default)]
    pub cpu_epp: Option<String>,
    #[serde(default)]
    pub cpu_boost_enabled: Option<bool>,
    #[serde(default)]
    pub vm_swappiness: Option<u32>,
    #[serde(default)]
    pub thp_mode: Option<String>,
    #[serde(default)]
    pub tcp_congestion_control: Option<String>,
    #[serde(default)]
    pub default_gateway: Option<String>,
    #[serde(default)]
    pub dns_servers: Vec<String>,
}

/// Linux Pressure Stall Information (/proc/pressure/{cpu,memory,io}).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct PsiMetrics {
    pub cpu_some_avg10: f32,
    pub mem_some_avg10: f32,
    pub mem_full_avg10: f32,
    pub io_some_avg10: f32,
    pub io_full_avg10: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpuCoreMetric {
    pub index: usize,
    pub usage_pct: f32,
    pub freq_mhz: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpuSnapshot {
    pub total_pct: f32,
    pub user_pct: f32,
    pub system_pct: f32,
    pub iowait_pct: f32,
    #[serde(default)]
    pub softirq_pct: f32,
    #[serde(default)]
    pub steal_pct: f32,
    #[serde(default)]
    pub ctxt_per_sec: u64,
    #[serde(default)]
    pub intr_per_sec: u64,
    #[serde(default)]
    pub procs_running: u32,
    #[serde(default)]
    pub procs_blocked: u32,
    pub avg_freq_mhz: u32,
    pub temp_celsius: Option<f32>,
    pub power_watts: Option<f32>,
    pub load_avg: [f32; 3],
    pub cores: Vec<CpuCoreMetric>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ZramInfo {
    pub orig_data_bytes: u64,
    pub compr_data_bytes: u64,
    pub mem_used_total_bytes: u64,
}

impl ZramInfo {
    pub fn compression_ratio(&self) -> f32 {
        if self.compr_data_bytes == 0 {
            1.0
        } else {
            self.orig_data_bytes as f32 / self.compr_data_bytes as f32
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemorySnapshot {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub cached_bytes: u64,
    pub buffers_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub zram: Option<ZramInfo>,
    #[serde(default)]
    pub dirty_bytes: u64,
    #[serde(default)]
    pub writeback_bytes: u64,
    #[serde(default)]
    pub slab_bytes: u64,
    #[serde(default)]
    pub anon_huge_pages_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuSnapshot {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub driver: String,
    pub busy_pct: f32,
    pub vram_used_bytes: u64,
    pub vram_total_bytes: u64,
    pub temp_celsius: Option<f32>,
    pub power_watts: Option<f32>,
    #[serde(default)]
    pub is_discrete: Option<bool>,
    #[serde(default)]
    pub pcie_link: Option<String>,
    #[serde(default)]
    pub pcie_max_link: Option<String>,
    #[serde(default)]
    pub rebar_enabled: Option<bool>,
    #[serde(default)]
    pub fan_rpm: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiskMountInfo {
    pub mount_point: String,
    pub filesystem: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub avail_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskSnapshot {
    pub name: String,
    pub model: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub total_bytes: u64,
    pub read_bps: u64,
    pub write_bps: u64,
    pub busy_pct: f32,
    pub temp_celsius: Option<f32>,
    pub smart_health_pct: Option<u8>,
    #[serde(default)]
    pub interface: Option<String>,
    #[serde(default)]
    pub pcie_link: Option<String>,
    #[serde(default)]
    pub firmware_rev: Option<String>,
    #[serde(default)]
    pub serial: Option<String>,
    #[serde(default)]
    pub io_scheduler: Option<String>,
    #[serde(default)]
    pub logical_block_size: Option<u32>,
    #[serde(default)]
    pub physical_block_size: Option<u32>,
    #[serde(default)]
    pub queue_depth: Option<u32>,
    #[serde(default)]
    pub trim_supported: Option<bool>,
    #[serde(default)]
    pub read_iops: u64,
    #[serde(default)]
    pub write_iops: u64,
    #[serde(default)]
    pub avg_latency_ms: Option<f32>,
    #[serde(default)]
    pub in_flight: u32,
    #[serde(default)]
    pub mount_points: Vec<DiskMountInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkSnapshot {
    pub interface: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub is_virtual: bool,
    pub rx_bps: u64,
    pub tx_bps: u64,
    pub is_up: bool,
    pub link_speed_mbps: Option<u32>,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub ipv4: Option<String>,
    #[serde(default)]
    pub ipv4_cidr: Option<String>,
    #[serde(default)]
    pub ipv6: Option<String>,
    #[serde(default)]
    pub mtu: Option<u32>,
    #[serde(default)]
    pub rx_pps: u64,
    #[serde(default)]
    pub tx_pps: u64,
    #[serde(default)]
    pub rx_errors: u64,
    #[serde(default)]
    pub tx_errors: u64,
    #[serde(default)]
    pub rx_drops: u64,
    #[serde(default)]
    pub tx_drops: u64,
    #[serde(default)]
    pub wifi_signal_dbm: Option<i32>,
    #[serde(default)]
    pub mac_address: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SensorReading {
    pub chip: String,
    pub label: String,
    pub kind: SensorKind,
    pub value: f32,
    pub unit: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SensorKind {
    Temperature,
    FanRpm,
    PowerWatts,
    Voltage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatteryInfo {
    pub capacity_pct: f32,
    pub charging: bool,
    pub on_ac_power: bool,
    pub power_watts: Option<f32>,
    pub time_remaining_mins: Option<u32>,
}
