//! Time-Machine history windowing, series normalization, and hover scrubbing.

use std::cmp::Ordering;

use coolview_core::model::{HistoryPoint, ProcessDigest, PsiMetrics};
use serde::{Deserialize, Serialize};

use crate::format::{format_bps, format_pct};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TimeRange {
    #[default]
    Live60s,
    Min15,
    Hour1,
    Hour24,
}

impl TimeRange {
    pub fn duration_secs(self) -> u64 {
        match self {
            Self::Live60s => 60,
            Self::Min15 => 15 * 60,
            Self::Hour1 => 60 * 60,
            Self::Hour24 => 24 * 60 * 60,
        }
    }

    pub fn duration_ms(self) -> u64 {
        self.duration_secs().saturating_mul(1000)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Live60s => "60s",
            Self::Min15 => "15m",
            Self::Hour1 => "1h",
            Self::Hour24 => "24h",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MetricKind {
    #[default]
    Cpu,
    Memory,
    Gpu,
    Disk,
    Network,
}

impl MetricKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Memory => "Memory",
            Self::Gpu => "GPU",
            Self::Disk => "Disk I/O",
            Self::Network => "Network",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SeriesSample {
    pub timestamp_ms: u64,
    pub raw_value: f32,
    pub normalized_y: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScrubInspection {
    pub timestamp_ms: u64,
    pub seconds_ago: u64,
    pub raw_value: f32,
    pub formatted_value: String,
    pub psi: PsiMetrics,
    pub top_processes: Vec<ProcessDigest>,
}

fn extract_raw_value(point: &HistoryPoint, metric: MetricKind) -> f32 {
    match metric {
        MetricKind::Cpu => point.cpu_total_pct,
        MetricKind::Memory => {
            if point.mem_total_bytes == 0 {
                0.0
            } else {
                (point.mem_used_bytes as f64 / point.mem_total_bytes as f64 * 100.0) as f32
            }
        }
        MetricKind::Gpu => point.gpu_total_pct.unwrap_or(0.0),
        MetricKind::Disk => point.disk_total_bps as f32,
        MetricKind::Network => point.net_rx_bps.saturating_add(point.net_tx_bps) as f32,
    }
}

fn format_metric_value(metric: MetricKind, raw_value: f32) -> String {
    match metric {
        MetricKind::Cpu | MetricKind::Memory | MetricKind::Gpu => format_pct(raw_value),
        MetricKind::Disk | MetricKind::Network => {
            let bps = if raw_value.is_finite() && raw_value > 0.0 {
                raw_value as u64
            } else {
                0
            };
            format_bps(bps)
        }
    }
}

fn is_percentage_metric(metric: MetricKind) -> bool {
    matches!(
        metric,
        MetricKind::Cpu | MetricKind::Memory | MetricKind::Gpu
    )
}

/// Build a normalized time-series slice for the requested metric and time window.
pub fn build_metric_series(
    points: &[HistoryPoint],
    metric: MetricKind,
    range: TimeRange,
    now_ms: u64,
) -> Vec<SeriesSample> {
    let min_ts = now_ms.saturating_sub(range.duration_ms());

    let mut windowed: Vec<(u64, f32)> = points
        .iter()
        .filter(|p| p.timestamp_ms >= min_ts)
        .map(|p| (p.timestamp_ms, extract_raw_value(p, metric)))
        .collect();

    windowed.sort_by_key(|(ts, _)| *ts);

    let max_val = if is_percentage_metric(metric) {
        100.0_f32
    } else {
        windowed
            .iter()
            .map(|(_, v)| if v.is_finite() { *v } else { 0.0 })
            .fold(0.0_f32, f32::max)
    };

    windowed
        .into_iter()
        .map(|(timestamp_ms, raw_value)| {
            let clean = if raw_value.is_finite() {
                raw_value.max(0.0)
            } else {
                0.0
            };
            let normalized_y = if max_val <= 0.0 {
                0.0
            } else {
                (clean / max_val).clamp(0.0, 1.0)
            };
            SeriesSample {
                timestamp_ms,
                raw_value: clean,
                normalized_y,
            }
        })
        .collect()
}

/// Inspect the nearest historical sample to a normalized horizontal hover ratio (`0.0..=1.0`).
pub fn scrub_history_at_ratio(
    points: &[HistoryPoint],
    metric: MetricKind,
    range: TimeRange,
    now_ms: u64,
    ratio: f32,
) -> Option<ScrubInspection> {
    let clamped_ratio = if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let duration_ms = range.duration_ms();
    let min_ts = now_ms.saturating_sub(duration_ms);
    let target_ts =
        min_ts.saturating_add(((duration_ms as f64) * (clamped_ratio as f64)).round() as u64);

    let nearest = points
        .iter()
        .filter(|p| p.timestamp_ms >= min_ts)
        .min_by_key(|p| p.timestamp_ms.abs_diff(target_ts))?;

    let raw_value = extract_raw_value(nearest, metric);
    let clean_raw = if raw_value.is_finite() {
        raw_value.max(0.0)
    } else {
        0.0
    };

    let mut top_processes = nearest.top_processes.clone();
    sort_digests_for_metric(&mut top_processes, metric);

    Some(ScrubInspection {
        timestamp_ms: nearest.timestamp_ms,
        seconds_ago: now_ms.saturating_sub(nearest.timestamp_ms) / 1000,
        raw_value: clean_raw,
        formatted_value: format_metric_value(metric, clean_raw),
        psi: nearest.psi,
        top_processes,
    })
}

fn sort_digests_for_metric(digests: &mut [ProcessDigest], metric: MetricKind) {
    digests.sort_by(|a, b| match metric {
        MetricKind::Cpu | MetricKind::Network => {
            b.cpu_pct.partial_cmp(&a.cpu_pct).unwrap_or(Ordering::Equal)
        }
        MetricKind::Memory => b.mem_private_bytes.cmp(&a.mem_private_bytes),
        MetricKind::Gpu => b.gpu_pct.partial_cmp(&a.gpu_pct).unwrap_or(Ordering::Equal),
        MetricKind::Disk => b.disk_total_bps.cmp(&a.disk_total_bps),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use coolview_core::model::ProcessIdentity;

    fn sample_point(ts_ms: u64, cpu: f32, disk_bps: u64) -> HistoryPoint {
        HistoryPoint {
            timestamp_ms: ts_ms,
            cpu_total_pct: cpu,
            mem_used_bytes: 8_000_000_000,
            mem_total_bytes: 16_000_000_000,
            gpu_total_pct: Some(cpu * 0.5),
            disk_total_bps: disk_bps,
            net_rx_bps: 100_000,
            net_tx_bps: 50_000,
            psi: PsiMetrics {
                cpu_some_avg10: 1.5,
                mem_some_avg10: 0.2,
                mem_full_avg10: 0.0,
                io_some_avg10: 0.5,
                io_full_avg10: 0.1,
            },
            top_processes: vec![ProcessDigest {
                id: ProcessIdentity {
                    pid: 42,
                    start_time_ticks: 100,
                },
                name: "rustc".into(),
                origin_badge: "CLI / Process".into(),
                cpu_pct: cpu,
                mem_private_bytes: 500_000_000,
                disk_total_bps: disk_bps,
                gpu_pct: 0.0,
            }],
        }
    }

    #[test]
    fn builds_and_normalizes_percentage_and_throughput_series() {
        let now_ms = 100_000;
        let points = vec![
            sample_point(10_000, 99.0, 999_999), // outside 60s window
            sample_point(50_000, 25.0, 2_000_000),
            sample_point(80_000, 75.0, 8_000_000),
            sample_point(100_000, 50.0, 4_000_000),
        ];

        let cpu_series = build_metric_series(&points, MetricKind::Cpu, TimeRange::Live60s, now_ms);
        assert_eq!(cpu_series.len(), 3);
        assert!((cpu_series[0].normalized_y - 0.25).abs() < 1e-4);
        assert!((cpu_series[1].normalized_y - 0.75).abs() < 1e-4);
        assert!((cpu_series[2].normalized_y - 0.50).abs() < 1e-4);

        let disk_series =
            build_metric_series(&points, MetricKind::Disk, TimeRange::Live60s, now_ms);
        assert_eq!(disk_series.len(), 3);
        assert!((disk_series[0].normalized_y - 0.25).abs() < 1e-4);
        assert!((disk_series[1].normalized_y - 1.0).abs() < 1e-4);
        assert!((disk_series[2].normalized_y - 0.50).abs() < 1e-4);
    }

    #[test]
    fn scrubs_nearest_sample_at_hover_ratio() {
        let now_ms = 100_000;
        let points = vec![
            sample_point(40_000, 10.0, 1_000_000),
            sample_point(70_000, 88.5, 5_000_000),
            sample_point(100_000, 20.0, 500_000),
        ];

        // Ratio 0.5 across 60s window [40_000..=100_000] targets 70_000ms.
        let hit = scrub_history_at_ratio(&points, MetricKind::Cpu, TimeRange::Live60s, now_ms, 0.5)
            .expect("should hit middle sample");
        assert_eq!(hit.timestamp_ms, 70_000);
        assert_eq!(hit.seconds_ago, 30);
        assert_eq!(hit.formatted_value, "88.5%");
        assert_eq!(hit.top_processes.len(), 1);
        assert_eq!(hit.top_processes[0].name, "rustc");

        // Empty input returns None.
        assert!(
            scrub_history_at_ratio(&[], MetricKind::Cpu, TimeRange::Live60s, now_ms, 0.5).is_none()
        );
    }
}
