use serde::{Deserialize, Serialize};

use super::{
    BatteryInfo, CpuSnapshot, DiskSnapshot, GpuSnapshot, MemorySnapshot, NetworkSnapshot,
    ProcessDigest, ProcessEntry, PsiMetrics, SensorReading,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemSnapshot {
    pub timestamp_ms: u64,
    pub uptime_secs: u64,
    pub cpu: CpuSnapshot,
    pub memory: MemorySnapshot,
    pub psi: PsiMetrics,
    pub gpus: Vec<GpuSnapshot>,
    pub disks: Vec<DiskSnapshot>,
    pub networks: Vec<NetworkSnapshot>,
    pub sensors: Vec<SensorReading>,
    pub battery: Option<BatteryInfo>,
    pub processes: Vec<ProcessEntry>,
}

impl SystemSnapshot {
    pub fn total_disk_read_bps(&self) -> u64 {
        self.disks.iter().map(|d| d.read_bps).sum()
    }

    pub fn total_disk_write_bps(&self) -> u64 {
        self.disks.iter().map(|d| d.write_bps).sum()
    }

    pub fn total_disk_bps(&self) -> u64 {
        self.total_disk_read_bps()
            .saturating_add(self.total_disk_write_bps())
    }

    pub fn total_net_rx_bps(&self) -> u64 {
        self.networks.iter().map(|n| n.rx_bps).sum()
    }

    pub fn total_net_tx_bps(&self) -> u64 {
        self.networks.iter().map(|n| n.tx_bps).sum()
    }

    pub fn primary_gpu_pct(&self) -> Option<f32> {
        self.gpus.first().map(|g| g.busy_pct)
    }

    pub fn primary_gpu_temp_c(&self) -> Option<f32> {
        self.gpus.first().and_then(|g| g.temp_celsius)
    }

    pub fn to_history_point(&self, top_n: usize) -> HistoryPoint {
        let mut procs: Vec<&ProcessEntry> = self.processes.iter().collect();
        procs.sort_by(|a, b| {
            b.cpu_pct
                .partial_cmp(&a.cpu_pct)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let top_processes = procs
            .into_iter()
            .take(top_n)
            .map(|p| ProcessDigest {
                id: p.id,
                name: p.display_name.clone(),
                origin_badge: p.origin.badge_label().to_string(),
                cpu_pct: p.cpu_pct,
                mem_private_bytes: p.mem_private_bytes,
                disk_total_bps: p.disk_read_bps.saturating_add(p.disk_write_bps),
                gpu_pct: p.gpu_pct,
            })
            .collect();

        HistoryPoint {
            timestamp_ms: self.timestamp_ms,
            cpu_total_pct: self.cpu.total_pct,
            cpu_kernel_pct: self.cpu.system_pct,
            mem_used_bytes: self.memory.used_bytes,
            mem_total_bytes: self.memory.total_bytes,
            gpu_total_pct: self.primary_gpu_pct(),
            gpu_temp_c: self.primary_gpu_temp_c(),
            disk_total_bps: self.total_disk_bps(),
            disk_read_bps: self.total_disk_read_bps(),
            disk_write_bps: self.total_disk_write_bps(),
            net_rx_bps: self.total_net_rx_bps(),
            net_tx_bps: self.total_net_tx_bps(),
            psi: self.psi,
            top_processes,
        }
    }
}

/// Compact historical point stored in RingBuffer for Time-Machine hover scrubbing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryPoint {
    pub timestamp_ms: u64,
    pub cpu_total_pct: f32,
    #[serde(default)]
    pub cpu_kernel_pct: f32,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub gpu_total_pct: Option<f32>,
    #[serde(default)]
    pub gpu_temp_c: Option<f32>,
    pub disk_total_bps: u64,
    #[serde(default)]
    pub disk_read_bps: u64,
    #[serde(default)]
    pub disk_write_bps: u64,
    pub net_rx_bps: u64,
    pub net_tx_bps: u64,
    pub psi: PsiMetrics,
    pub top_processes: Vec<ProcessDigest>,
}
