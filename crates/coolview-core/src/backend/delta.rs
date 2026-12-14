use std::collections::{HashMap, HashSet};

use crate::model::ProcessIdentity;

/// Raw cumulative CPU jiffies/ticks snapshot (matching Linux `/proc/stat` columns).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTickSnapshot {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuTickSnapshot {
    pub fn idle_all(&self) -> u64 {
        self.idle.saturating_add(self.iowait)
    }

    pub fn user_all(&self) -> u64 {
        self.user.saturating_add(self.nice)
    }

    pub fn system_all(&self) -> u64 {
        self.system
            .saturating_add(self.irq)
            .saturating_add(self.softirq)
            .saturating_add(self.steal)
    }

    pub fn active(&self) -> u64 {
        self.user_all().saturating_add(self.system_all())
    }

    pub fn total(&self) -> u64 {
        self.active().saturating_add(self.idle_all())
    }
}

/// Computed CPU utilization percentages over a sampling interval (`0.0..=100.0`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CpuDeltaPercentages {
    pub total_pct: f32,
    pub user_pct: f32,
    pub system_pct: f32,
    pub iowait_pct: f32,
    pub softirq_pct: f32,
    pub steal_pct: f32,
}

/// Cumulative block device I/O counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiskCounterSnapshot {
    pub read_bytes: u64,
    pub write_bytes: u64,
    pub io_ms: u64,
    pub reads_completed: u64,
    pub writes_completed: u64,
    pub read_ms: u64,
    pub write_ms: u64,
    pub in_flight: u32,
}

/// Instantaneous per-disk throughput, IOPS, latency, and queue telemetry.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DiskDeltaMetrics {
    pub read_bps: u64,
    pub write_bps: u64,
    pub busy_pct: f32,
    pub read_iops: u64,
    pub write_iops: u64,
    pub avg_latency_ms: Option<f32>,
    pub in_flight: u32,
}

/// Cumulative network interface byte, packet, error, and drop counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NetCounterSnapshot {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_packets: u64,
    pub tx_packets: u64,
    pub rx_errors: u64,
    pub tx_errors: u64,
    pub rx_drops: u64,
    pub tx_drops: u64,
}

/// Instantaneous network interface byte and packet rates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NetDeltaMetrics {
    pub rx_bps: u64,
    pub tx_bps: u64,
    pub rx_pps: u64,
    pub tx_pps: u64,
}

/// Cumulative per-process I/O byte counters (`/proc/<pid>/io`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcIoCounterSnapshot {
    pub read_bytes: u64,
    pub write_bytes: u64,
}

/// Stateful cross-platform delta calculator converting cumulative OS counters into
/// instantaneous percentages and bytes-per-second rates.
#[derive(Debug, Default)]
pub struct DeltaCalculator {
    last_sample_ms: Option<u64>,
    prev_total_cpu: Option<CpuTickSnapshot>,
    prev_core_cpus: Vec<CpuTickSnapshot>,
    prev_proc_ticks: HashMap<ProcessIdentity, u64>,
    prev_proc_io: HashMap<ProcessIdentity, ProcIoCounterSnapshot>,
    prev_disks: HashMap<String, DiskCounterSnapshot>,
    prev_nets: HashMap<String, NetCounterSnapshot>,
    prev_ctxt: Option<u64>,
    prev_intr: Option<u64>,
}

impl DeltaCalculator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Advances the internal sample clock and returns the elapsed milliseconds since the
    /// previous call (`0` on the first sample).
    pub fn advance_timestamp(&mut self, now_ms: u64) -> u64 {
        let elapsed = self
            .last_sample_ms
            .map(|prev| now_ms.saturating_sub(prev))
            .unwrap_or(0);
        self.last_sample_ms = Some(now_ms);
        elapsed
    }

    /// Computes total/user/system/iowait percentages between two [`CpuTickSnapshot`] samples.
    pub fn compute_cpu_delta(
        prev: &CpuTickSnapshot,
        curr: &CpuTickSnapshot,
    ) -> CpuDeltaPercentages {
        let d_user = curr.user_all().saturating_sub(prev.user_all());
        let d_sys = curr.system_all().saturating_sub(prev.system_all());
        let d_iowait = curr.iowait.saturating_sub(prev.iowait);
        let d_idle = curr.idle.saturating_sub(prev.idle);
        let d_softirq = curr.softirq.saturating_sub(prev.softirq);
        let d_steal = curr.steal.saturating_sub(prev.steal);
        let d_total = d_user
            .saturating_add(d_sys)
            .saturating_add(d_iowait)
            .saturating_add(d_idle);

        if d_total == 0 {
            return CpuDeltaPercentages::default();
        }

        let scale = 100.0 / d_total as f64;
        let user_pct = (d_user as f64 * scale).clamp(0.0, 100.0) as f32;
        let system_pct = (d_sys as f64 * scale).clamp(0.0, 100.0) as f32;
        let iowait_pct = (d_iowait as f64 * scale).clamp(0.0, 100.0) as f32;
        let softirq_pct = (d_softirq as f64 * scale).clamp(0.0, 100.0) as f32;
        let steal_pct = (d_steal as f64 * scale).clamp(0.0, 100.0) as f32;
        let total_pct = ((d_user.saturating_add(d_sys)) as f64 * scale).clamp(0.0, 100.0) as f32;

        CpuDeltaPercentages {
            total_pct,
            user_pct,
            system_pct,
            iowait_pct,
            softirq_pct,
            steal_pct,
        }
    }

    /// Updates aggregate and per-core CPU tick state.
    ///
    /// Returns `(aggregate_percentages, per_core_total_percentages, aggregate_delta_ticks)`.
    pub fn update_cpu(
        &mut self,
        total: CpuTickSnapshot,
        cores: Vec<CpuTickSnapshot>,
    ) -> (CpuDeltaPercentages, Vec<f32>, u64) {
        let (agg_pcts, total_delta_ticks) = match self.prev_total_cpu {
            Some(prev) => {
                let pcts = Self::compute_cpu_delta(&prev, &total);
                let delta_ticks = total.total().saturating_sub(prev.total());
                (pcts, delta_ticks)
            }
            None => (CpuDeltaPercentages::default(), 0),
        };

        let core_pcts = cores
            .iter()
            .enumerate()
            .map(|(idx, curr)| {
                self.prev_core_cpus
                    .get(idx)
                    .map(|prev| Self::compute_cpu_delta(prev, curr).total_pct)
                    .unwrap_or(0.0)
            })
            .collect();

        self.prev_total_cpu = Some(total);
        self.prev_core_cpus = cores;

        (agg_pcts, core_pcts, total_delta_ticks)
    }

    /// Computes per-process CPU usage as a percentage of total machine CPU capacity (`0.0..=100.0`).
    ///
    /// Because `/proc/stat`'s aggregate `cpu` delta sums ticks across all logical cores,
    /// `delta_proc / total_cpu_delta_ticks * 100.0` naturally sums across processes to
    /// match `cpu.total_pct`.
    pub fn compute_process_cpu_pct(
        prev_ticks: u64,
        curr_ticks: u64,
        total_cpu_delta_ticks: u64,
    ) -> f32 {
        if total_cpu_delta_ticks == 0 {
            return 0.0;
        }
        let delta_proc = curr_ticks.saturating_sub(prev_ticks);
        ((delta_proc as f64 / total_cpu_delta_ticks as f64) * 100.0).clamp(0.0, 100.0) as f32
    }

    /// Updates a process's cumulative CPU ticks (`utime + stime`) and returns its interval CPU%.
    pub fn update_process_cpu(
        &mut self,
        id: ProcessIdentity,
        curr_ticks: u64,
        total_cpu_delta_ticks: u64,
    ) -> f32 {
        let pct = match self.prev_proc_ticks.get(&id).copied() {
            Some(prev) => Self::compute_process_cpu_pct(prev, curr_ticks, total_cpu_delta_ticks),
            None => 0.0,
        };
        self.prev_proc_ticks.insert(id, curr_ticks);
        pct
    }

    /// Computes byte rate in bytes per second over `elapsed_ms`.
    pub fn compute_rate_bps(prev_bytes: u64, curr_bytes: u64, elapsed_ms: u64) -> u64 {
        if elapsed_ms == 0 {
            return 0;
        }
        let delta = curr_bytes.saturating_sub(prev_bytes) as u128;
        ((delta * 1000) / elapsed_ms as u128) as u64
    }

    /// Updates a process's cumulative I/O counters and returns `(read_bps, write_bps)`.
    pub fn update_process_io(
        &mut self,
        id: ProcessIdentity,
        curr: ProcIoCounterSnapshot,
        elapsed_ms: u64,
    ) -> (u64, u64) {
        let rates = match self.prev_proc_io.get(&id).copied() {
            Some(prev) => (
                Self::compute_rate_bps(prev.read_bytes, curr.read_bytes, elapsed_ms),
                Self::compute_rate_bps(prev.write_bytes, curr.write_bytes, elapsed_ms),
            ),
            None => (0, 0),
        };
        self.prev_proc_io.insert(id, curr);
        rates
    }

    /// Updates a disk's cumulative counters and returns `(read_bps, write_bps, busy_pct)`.
    pub fn update_disk(
        &mut self,
        device_name: &str,
        curr: DiskCounterSnapshot,
        elapsed_ms: u64,
    ) -> (u64, u64, f32) {
        let m = self.update_disk_metrics(device_name, curr, elapsed_ms);
        (m.read_bps, m.write_bps, m.busy_pct)
    }

    /// Updates a disk's cumulative counters and returns full throughput, IOPS, latency, and queue metrics.
    pub fn update_disk_metrics(
        &mut self,
        device_name: &str,
        curr: DiskCounterSnapshot,
        elapsed_ms: u64,
    ) -> DiskDeltaMetrics {
        let result = match self.prev_disks.get(device_name).copied() {
            Some(prev) => {
                let read_bps = Self::compute_rate_bps(prev.read_bytes, curr.read_bytes, elapsed_ms);
                let write_bps =
                    Self::compute_rate_bps(prev.write_bytes, curr.write_bytes, elapsed_ms);
                let read_iops =
                    Self::compute_rate_bps(prev.reads_completed, curr.reads_completed, elapsed_ms);
                let write_iops = Self::compute_rate_bps(
                    prev.writes_completed,
                    curr.writes_completed,
                    elapsed_ms,
                );
                let busy_pct = if elapsed_ms == 0 {
                    0.0
                } else {
                    let delta_io_ms = curr.io_ms.saturating_sub(prev.io_ms);
                    ((delta_io_ms as f64 / elapsed_ms as f64) * 100.0).clamp(0.0, 100.0) as f32
                };
                let delta_ops = curr
                    .reads_completed
                    .saturating_sub(prev.reads_completed)
                    .saturating_add(curr.writes_completed.saturating_sub(prev.writes_completed));
                let delta_wait_ms = curr
                    .read_ms
                    .saturating_sub(prev.read_ms)
                    .saturating_add(curr.write_ms.saturating_sub(prev.write_ms));
                let avg_latency_ms = if delta_ops > 0 {
                    Some((delta_wait_ms as f64 / delta_ops as f64) as f32)
                } else {
                    None
                };
                DiskDeltaMetrics {
                    read_bps,
                    write_bps,
                    busy_pct,
                    read_iops,
                    write_iops,
                    avg_latency_ms,
                    in_flight: curr.in_flight,
                }
            }
            None => DiskDeltaMetrics {
                in_flight: curr.in_flight,
                ..DiskDeltaMetrics::default()
            },
        };
        self.prev_disks.insert(device_name.to_string(), curr);
        result
    }

    /// Updates a network interface's cumulative counters and returns `(rx_bps, tx_bps)`.
    pub fn update_net(
        &mut self,
        interface: &str,
        curr: NetCounterSnapshot,
        elapsed_ms: u64,
    ) -> (u64, u64) {
        let m = self.update_net_metrics(interface, curr, elapsed_ms);
        (m.rx_bps, m.tx_bps)
    }

    /// Updates a network interface's cumulative counters and returns byte and packet rates.
    pub fn update_net_metrics(
        &mut self,
        interface: &str,
        curr: NetCounterSnapshot,
        elapsed_ms: u64,
    ) -> NetDeltaMetrics {
        let result = match self.prev_nets.get(interface).copied() {
            Some(prev) => NetDeltaMetrics {
                rx_bps: Self::compute_rate_bps(prev.rx_bytes, curr.rx_bytes, elapsed_ms),
                tx_bps: Self::compute_rate_bps(prev.tx_bytes, curr.tx_bytes, elapsed_ms),
                rx_pps: Self::compute_rate_bps(prev.rx_packets, curr.rx_packets, elapsed_ms),
                tx_pps: Self::compute_rate_bps(prev.tx_packets, curr.tx_packets, elapsed_ms),
            },
            None => NetDeltaMetrics::default(),
        };
        self.prev_nets.insert(interface.to_string(), curr);
        result
    }

    /// Updates cumulative kernel context-switch and interrupt counters, returning
    /// `(ctxt_per_sec, intr_per_sec)`.
    pub fn update_kernel_rates(
        &mut self,
        curr_ctxt: u64,
        curr_intr: u64,
        elapsed_ms: u64,
    ) -> (u64, u64) {
        let ctxt_per_sec = self
            .prev_ctxt
            .map(|prev| Self::compute_rate_bps(prev, curr_ctxt, elapsed_ms))
            .unwrap_or(0);
        let intr_per_sec = self
            .prev_intr
            .map(|prev| Self::compute_rate_bps(prev, curr_intr, elapsed_ms))
            .unwrap_or(0);
        self.prev_ctxt = Some(curr_ctxt);
        self.prev_intr = Some(curr_intr);
        (ctxt_per_sec, intr_per_sec)
    }

    /// Evicts per-process tracking state for processes that are no longer alive.
    pub fn retain_processes(&mut self, alive: &HashSet<ProcessIdentity>) {
        self.prev_proc_ticks.retain(|id, _| alive.contains(id));
        self.prev_proc_io.retain(|id, _| alive.contains(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_delta_percentages_match_expected() {
        let prev = CpuTickSnapshot {
            user: 100,
            nice: 0,
            system: 50,
            idle: 800,
            iowait: 50,
            irq: 0,
            softirq: 0,
            steal: 0,
        };
        let curr = CpuTickSnapshot {
            user: 130,
            nice: 10,
            system: 70,
            idle: 830,
            iowait: 60,
            irq: 0,
            softirq: 0,
            steal: 0,
        };
        // Deltas: user_all=40, sys_all=20, idle=30, iowait=10 => total=100
        let pcts = DeltaCalculator::compute_cpu_delta(&prev, &curr);
        assert!((pcts.user_pct - 40.0).abs() < 0.01);
        assert!((pcts.system_pct - 20.0).abs() < 0.01);
        assert!((pcts.iowait_pct - 10.0).abs() < 0.01);
        assert!((pcts.total_pct - 60.0).abs() < 0.01);
    }

    #[test]
    fn zero_delta_returns_zero_without_nan() {
        let snap = CpuTickSnapshot {
            user: 500,
            idle: 1000,
            ..Default::default()
        };
        let pcts = DeltaCalculator::compute_cpu_delta(&snap, &snap);
        assert_eq!(pcts.total_pct, 0.0);
        assert!(!pcts.total_pct.is_nan());
    }

    #[test]
    fn process_cpu_and_io_rates() {
        let mut calc = DeltaCalculator::new();
        let id = ProcessIdentity {
            pid: 42,
            start_time_ticks: 1234,
        };

        assert_eq!(calc.advance_timestamp(1000), 0);
        assert_eq!(calc.update_process_cpu(id, 100, 0), 0.0);
        assert_eq!(
            calc.update_process_io(
                id,
                ProcIoCounterSnapshot {
                    read_bytes: 1000,
                    write_bytes: 2000,
                },
                0
            ),
            (0, 0)
        );

        let elapsed = calc.advance_timestamp(3000);
        assert_eq!(elapsed, 2000);

        // 50 ticks out of 200 total ticks => 25%
        let pct = calc.update_process_cpu(id, 150, 200);
        assert!((pct - 25.0).abs() < 0.01);

        // +4000 read bytes and +10000 write bytes in 2s => 2000 B/s and 5000 B/s
        let (r_bps, w_bps) = calc.update_process_io(
            id,
            ProcIoCounterSnapshot {
                read_bytes: 5000,
                write_bytes: 12000,
            },
            elapsed,
        );
        assert_eq!(r_bps, 2000);
        assert_eq!(w_bps, 5000);
    }

    #[test]
    fn disk_and_net_rates_and_busy_pct() {
        let mut calc = DeltaCalculator::new();
        calc.update_disk(
            "nvme0n1",
            DiskCounterSnapshot {
                read_bytes: 0,
                write_bytes: 0,
                io_ms: 100,
                reads_completed: 10,
                writes_completed: 20,
                read_ms: 5,
                write_ms: 10,
                in_flight: 1,
            },
            0,
        );
        let m = calc.update_disk_metrics(
            "nvme0n1",
            DiskCounterSnapshot {
                read_bytes: 500_000,
                write_bytes: 250_000,
                io_ms: 350,
                reads_completed: 110,
                writes_completed: 70,
                read_ms: 35,
                write_ms: 55,
                in_flight: 4,
            },
            1000,
        );
        assert_eq!(m.read_bps, 500_000);
        assert_eq!(m.write_bps, 250_000);
        assert!((m.busy_pct - 25.0).abs() < 0.01);
        assert_eq!(m.read_iops, 100);
        assert_eq!(m.write_iops, 50);
        assert_eq!(m.in_flight, 4);
        assert!((m.avg_latency_ms.unwrap_or_default() - 0.5).abs() < 0.01);

        calc.update_net(
            "wlan0",
            NetCounterSnapshot {
                rx_bytes: 10_000,
                tx_bytes: 5_000,
                rx_packets: 100,
                tx_packets: 50,
                ..Default::default()
            },
            0,
        );
        let net_m = calc.update_net_metrics(
            "wlan0",
            NetCounterSnapshot {
                rx_bytes: 110_000,
                tx_bytes: 55_000,
                rx_packets: 350,
                tx_packets: 175,
                ..Default::default()
            },
            500,
        );
        assert_eq!(net_m.rx_bps, 200_000);
        assert_eq!(net_m.tx_bps, 100_000);
        assert_eq!(net_m.rx_pps, 500);
        assert_eq!(net_m.tx_pps, 250);

        assert_eq!(calc.update_kernel_rates(10_000, 5_000, 0), (0, 0));
        assert_eq!(
            calc.update_kernel_rates(15_000, 7_500, 500),
            (10_000, 5_000)
        );
    }
}
