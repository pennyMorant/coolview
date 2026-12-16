//! Lightweight 24-hour JSON-lines history persistence with automatic downsampling.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use coolview_core::history::HistoryStore;
use coolview_core::model::HistoryPoint;

/// Default retention window for persisted telemetry history (24 hours).
pub const DEFAULT_HISTORY_MAX_AGE_SECS: u64 = 86_400;

/// Window kept at full sampling resolution before downsampling kicks in (1 hour).
pub const FULL_RES_WINDOW_SECS: u64 = 3_600;

/// Minimum timestamp stride for persisted points older than [`FULL_RES_WINDOW_SECS`] (10 seconds).
pub const DOWNSAMPLED_STRIDE_MS: u64 = 10_000;

/// Minimum in-memory capacity when disk persistence is enabled so 1h full-res (~3,600) +
/// 23h downsampled at 10s stride (~8,280) + live points fit without immediate eviction.
pub const PERSISTENT_HISTORY_MIN_CAPACITY: usize = 12_288;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Stateless helper for loading and atomically persisting telemetry [`HistoryPoint`] streams.
pub struct HistoryPersistence;

impl HistoryPersistence {
    /// Default XDG state path: `$XDG_STATE_HOME/coolview/history.jsonl`
    /// (falling back to `dirs::data_local_dir()/coolview/history.jsonl`).
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("XDG_STATE_HOME")
            .filter(|val| !val.is_empty())
            .map(PathBuf::from)
            .or_else(dirs::data_local_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("coolview").join("history.jsonl")
    }

    /// Reads JSON-lines history from `path`, safely skipping malformed lines, filters points
    /// within `max_age_secs` of `now_ms`, and pushes them into `store` in chronological order.
    ///
    /// Returns the number of points loaded into `store`.
    pub fn load_recent_into(
        path: &Path,
        store: &mut HistoryStore,
        max_age_secs: u64,
        now_ms: u64,
    ) -> usize {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return 0,
            Err(err) => {
                tracing::warn!(
                    path = %path.display(),
                    "failed to open persisted telemetry history: {err}"
                );
                return 0;
            }
        };

        let cutoff_ms = now_ms.saturating_sub(max_age_secs.saturating_mul(1000));
        let reader = BufReader::new(file);
        let mut loaded = Vec::new();
        let mut malformed_lines: usize = 0;

        for line in reader.lines() {
            let Ok(raw) = line else {
                malformed_lines += 1;
                continue;
            };
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str::<HistoryPoint>(trimmed) {
                Ok(point) => {
                    if point.timestamp_ms >= cutoff_ms {
                        loaded.push(point);
                    }
                }
                Err(_) => {
                    malformed_lines += 1;
                }
            }
        }

        if malformed_lines > 0 {
            tracing::debug!(
                path = %path.display(),
                malformed_lines,
                "skipped malformed lines while loading telemetry history"
            );
        }

        loaded.sort_by_key(|point| point.timestamp_ms);
        let count = loaded.len();
        for point in loaded {
            store.push(point);
        }
        count
    }

    /// Persists `points` within `max_age_secs` of `now_ms` as JSON-lines using an atomic
    /// temp-file write + rename.
    ///
    /// Points within the most recent hour (`now_ms - 3600s`) are kept at full resolution;
    /// older points are downsampled to a 10-second stride so the on-disk file stays compact.
    pub fn save_downsampled(
        path: &Path,
        points: &[HistoryPoint],
        max_age_secs: u64,
        now_ms: u64,
    ) -> io::Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }

        let cutoff_ms = now_ms.saturating_sub(max_age_secs.saturating_mul(1000));
        let full_res_cutoff_ms = now_ms.saturating_sub(FULL_RES_WINDOW_SECS.saturating_mul(1000));

        let mut retained: Vec<&HistoryPoint> = Vec::with_capacity(points.len());
        let mut last_older_kept_ms: Option<u64> = None;

        for point in points {
            if point.timestamp_ms < cutoff_ms {
                continue;
            }
            if point.timestamp_ms < full_res_cutoff_ms {
                let keep = last_older_kept_ms.is_none_or(|prev| {
                    point.timestamp_ms.saturating_sub(prev) >= DOWNSAMPLED_STRIDE_MS
                });
                if keep {
                    retained.push(point);
                    last_older_kept_ms = Some(point.timestamp_ms);
                }
            } else {
                retained.push(point);
            }
        }

        let tmp_path = temp_path_for(path);
        let write_result = (|| -> io::Result<()> {
            let file = File::create(&tmp_path)?;
            let mut writer = BufWriter::new(file);
            for point in retained {
                serde_json::to_writer(&mut writer, point).map_err(io::Error::other)?;
                writer.write_all(b"\n")?;
            }
            writer.flush()?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }

        if let Err(err) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }

        Ok(())
    }
}

fn temp_path_for(path: &Path) -> PathBuf {
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("history.jsonl");
    path.with_file_name(format!(".{file_name}.tmp.{}.{seq}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use coolview_core::model::{ProcessDigest, ProcessIdentity, PsiMetrics};

    fn unique_test_dir(label: &str) -> PathBuf {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "coolview-history-{label}-{}-{seq}",
            std::process::id()
        ))
    }

    fn make_point(ts_ms: u64, cpu_pct: f32) -> HistoryPoint {
        HistoryPoint {
            timestamp_ms: ts_ms,
            cpu_total_pct: cpu_pct,
            cpu_kernel_pct: cpu_pct * 0.2,
            mem_used_bytes: 6 * 1024 * 1024 * 1024,
            mem_total_bytes: 32 * 1024 * 1024 * 1024,
            gpu_total_pct: Some(22.5),
            gpu_temp_c: Some(52.0),
            disk_total_bps: 4096,
            disk_read_bps: 3072,
            disk_write_bps: 1024,
            net_rx_bps: 8192,
            net_tx_bps: 1024,
            psi: PsiMetrics::default(),
            top_processes: vec![ProcessDigest {
                id: ProcessIdentity {
                    pid: 4242,
                    start_time_ticks: 100,
                },
                name: "firefox".to_string(),
                origin_badge: "Native App".to_string(),
                cpu_pct,
                mem_private_bytes: 512 * 1024 * 1024,
                disk_total_bps: 2048,
                gpu_pct: 5.0,
            }],
        }
    }

    #[test]
    fn round_trip_save_and_load() {
        let dir = unique_test_dir("roundtrip");
        let path = dir.join("history.jsonl");
        let now_ms = 1_700_000_000_000_u64;

        let points = vec![
            make_point(now_ms - 3_000, 12.5),
            make_point(now_ms - 2_000, 24.0),
            make_point(now_ms - 1_000, 36.5),
        ];

        HistoryPersistence::save_downsampled(&path, &points, DEFAULT_HISTORY_MAX_AGE_SECS, now_ms)
            .expect("save should succeed");

        let mut store = HistoryStore::new(100);
        let loaded = HistoryPersistence::load_recent_into(
            &path,
            &mut store,
            DEFAULT_HISTORY_MAX_AGE_SECS,
            now_ms,
        );

        assert_eq!(loaded, 3);
        assert_eq!(store.len(), 3);
        let all = store.all_points();
        assert_eq!(all[0].timestamp_ms, now_ms - 3_000);
        assert!((all[1].cpu_total_pct - 24.0).abs() < f32::EPSILON);
        assert_eq!(all[2].top_processes.len(), 1);
        assert_eq!(all[2].top_processes[0].name, "firefox");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prunes_points_older_than_24h() {
        let dir = unique_test_dir("prune24h");
        let path = dir.join("history.jsonl");
        let now_ms = 2_000_000_000_000_u64;
        let day_ms = DEFAULT_HISTORY_MAX_AGE_SECS * 1000;

        let points = vec![
            make_point(now_ms - day_ms - 60_000, 5.0),
            make_point(now_ms - day_ms - 1, 10.0),
            make_point(now_ms - day_ms, 15.0),
            make_point(now_ms - 5_000, 25.0),
            make_point(now_ms, 35.0),
        ];

        HistoryPersistence::save_downsampled(&path, &points, DEFAULT_HISTORY_MAX_AGE_SECS, now_ms)
            .expect("save should succeed");

        let mut store = HistoryStore::new(100);
        let loaded = HistoryPersistence::load_recent_into(
            &path,
            &mut store,
            DEFAULT_HISTORY_MAX_AGE_SECS,
            now_ms,
        );
        assert_eq!(loaded, 3);
        let timestamps: Vec<u64> = store.all_points().iter().map(|p| p.timestamp_ms).collect();
        assert_eq!(timestamps, vec![now_ms - day_ms, now_ms - 5_000, now_ms]);

        // Also verify load_recent_into prunes stale entries when time advances.
        let mut later_store = HistoryStore::new(100);
        let later_now_ms = now_ms + 10_000;
        let later_loaded = HistoryPersistence::load_recent_into(
            &path,
            &mut later_store,
            DEFAULT_HISTORY_MAX_AGE_SECS,
            later_now_ms,
        );
        assert_eq!(later_loaded, 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn skips_malformed_lines_safely() {
        let dir = unique_test_dir("malformed");
        fs::create_dir_all(&dir).expect("dir creation should succeed");
        let path = dir.join("history.jsonl");
        let now_ms = 1_800_000_000_000_u64;

        let valid_a = serde_json::to_string(&make_point(now_ms - 2_000, 11.0)).unwrap();
        let valid_b = serde_json::to_string(&make_point(now_ms - 1_000, 22.0)).unwrap();
        let contents = format!(
            "{valid_a}\n{{not valid json\n\n   \n{{\"timestamp_ms\": \"oops\"}}\n{valid_b}\ntruncated"
        );
        fs::write(&path, contents).expect("write should succeed");

        let mut store = HistoryStore::new(100);
        let loaded = HistoryPersistence::load_recent_into(
            &path,
            &mut store,
            DEFAULT_HISTORY_MAX_AGE_SECS,
            now_ms,
        );

        assert_eq!(loaded, 2);
        let timestamps: Vec<u64> = store.all_points().iter().map(|p| p.timestamp_ms).collect();
        assert_eq!(timestamps, vec![now_ms - 2_000, now_ms - 1_000]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn downsamples_points_older_than_one_hour() {
        let dir = unique_test_dir("downsample");
        let path = dir.join("history.jsonl");
        let now_ms = 1_900_000_000_000_u64;
        let one_hour_ms = FULL_RES_WINDOW_SECS * 1000;

        // Build 1 Hz samples covering 2 hours: 100 older points (2h..2h+100s) + 30 recent points.
        let mut points = Vec::new();
        let older_start_ms = now_ms - (2 * one_hour_ms);
        for sec in 0..100_u64 {
            points.push(make_point(older_start_ms + sec * 1000, 20.0));
        }
        for sec in 0..30_u64 {
            points.push(make_point(now_ms - 29_000 + sec * 1000, 40.0));
        }

        HistoryPersistence::save_downsampled(&path, &points, DEFAULT_HISTORY_MAX_AGE_SECS, now_ms)
            .expect("save should succeed");

        let mut store = HistoryStore::new(1000);
        let loaded = HistoryPersistence::load_recent_into(
            &path,
            &mut store,
            DEFAULT_HISTORY_MAX_AGE_SECS,
            now_ms,
        );

        // 100 older 1s points downsampled at 10s stride => 10 points (0, 10, 20, ..., 90s)
        // plus all 30 recent full-res points => 40 total.
        assert_eq!(loaded, 40);

        let all = store.all_points();
        let older_kept: Vec<u64> = all
            .iter()
            .filter(|p| p.timestamp_ms < now_ms - one_hour_ms)
            .map(|p| p.timestamp_ms)
            .collect();
        assert_eq!(older_kept.len(), 10);
        for window in older_kept.windows(2) {
            assert!(window[1] - window[0] >= DOWNSAMPLED_STRIDE_MS);
        }

        let recent_kept = all
            .iter()
            .filter(|p| p.timestamp_ms >= now_ms - one_hour_ms)
            .count();
        assert_eq!(recent_kept, 30);

        let _ = fs::remove_dir_all(&dir);
    }
}
