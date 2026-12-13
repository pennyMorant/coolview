//! Multi-tier background sampling scheduler (Fast Tick / Slow Tick for sensors).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use coolview_core::backend::traits::{SampleMask, SystemBackend};
use coolview_core::history::HistoryStore;
use coolview_core::model::SystemSnapshot;
use tokio::sync::watch;

use crate::history_storage::{DEFAULT_HISTORY_MAX_AGE_SECS, HistoryPersistence};

/// Number of sampling ticks between periodic on-disk history flushes.
const HISTORY_FLUSH_EVERY_TICKS: u64 = 30;

/// Active workspace page used to tune telemetry collection effort.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum ActivePage {
    #[default]
    Processes = 0,
    Performance = 1,
    Services = 2,
    Diagnostics = 3,
    SystemInfo = 4,
    Apps = 5,
    Settings = 6,
}

impl ActivePage {
    pub fn to_u8(self) -> u8 {
        self as u8
    }

    pub fn from_u8(raw: u8) -> Self {
        match raw {
            0 => Self::Processes,
            1 => Self::Performance,
            2 => Self::Services,
            3 => Self::Diagnostics,
            4 => Self::SystemInfo,
            5 => Self::Apps,
            6 => Self::Settings,
            _ => Self::Processes,
        }
    }
}

/// Compute the `SampleMask` for the current tick given the active UI page and slow-tick flag.
pub fn sample_mask_for_tick(page: ActivePage, is_slow_tick: bool) -> SampleMask {
    SampleMask {
        processes: true,
        sensors: is_slow_tick,
        gpu: is_slow_tick || matches!(page, ActivePage::Performance | ActivePage::Processes),
        disks_and_net: is_slow_tick
            || matches!(page, ActivePage::Performance | ActivePage::Diagnostics),
    }
}

/// Shared state passed into the background sampling loop.
pub(crate) struct SchedulerContext {
    pub backend: Arc<Mutex<Box<dyn SystemBackend>>>,
    pub snapshot_tx: watch::Sender<Arc<SystemSnapshot>>,
    pub history: Arc<RwLock<HistoryStore>>,
    pub history_path: Option<PathBuf>,
    pub active_page: Arc<AtomicU8>,
    pub interval_ms: Arc<AtomicU64>,
    pub shutdown: Arc<AtomicBool>,
}

/// Run the background sampling loop until `shutdown` is set or the watch channel closes.
pub(crate) async fn run_sampling_loop(ctx: SchedulerContext) {
    let mut tick_count: u64 = 0;

    loop {
        if ctx.shutdown.load(Ordering::Relaxed) {
            break;
        }

        let sleep_ms = ctx.interval_ms.load(Ordering::Relaxed).clamp(250, 10_000);
        tokio::time::sleep(Duration::from_millis(sleep_ms)).await;

        if ctx.shutdown.load(Ordering::Relaxed) {
            break;
        }

        tick_count = tick_count.wrapping_add(1);
        let is_slow_tick = tick_count.is_multiple_of(3);
        let page = ActivePage::from_u8(ctx.active_page.load(Ordering::Relaxed));
        let mask = sample_mask_for_tick(page, is_slow_tick);

        let backend = Arc::clone(&ctx.backend);
        let sample_result = tokio::task::spawn_blocking(move || {
            let mut guard = backend.lock().map_err(|_| {
                coolview_core::error::CoreError::Backend("backend mutex poisoned".into())
            })?;
            guard.sample(mask)
        })
        .await;

        match sample_result {
            Ok(Ok(snapshot)) => {
                let snapshot_ts_ms = snapshot.timestamp_ms;
                let history_point = snapshot.to_history_point(10);
                if let Ok(mut store) = ctx.history.write() {
                    store.push(history_point);
                }
                ctx.snapshot_tx.send_replace(Arc::new(snapshot));

                if tick_count.is_multiple_of(HISTORY_FLUSH_EVERY_TICKS)
                    && let Some(path) = ctx.history_path.clone()
                {
                    let points = ctx
                        .history
                        .read()
                        .map(|store| store.all_points())
                        .unwrap_or_default();
                    if !points.is_empty() {
                        let _ = tokio::task::spawn_blocking(move || {
                            if let Err(err) = HistoryPersistence::save_downsampled(
                                &path,
                                &points,
                                DEFAULT_HISTORY_MAX_AGE_SECS,
                                snapshot_ts_ms,
                            ) {
                                tracing::warn!(
                                    path = %path.display(),
                                    "failed to persist telemetry history: {err}"
                                );
                            }
                        })
                        .await;
                    }
                }
            }
            Ok(Err(err)) => {
                tracing::warn!("telemetry sample tick failed: {err}");
            }
            Err(join_err) => {
                tracing::warn!("telemetry sampling task panicked or cancelled: {join_err}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_page_round_trips_via_u8() {
        for page in [
            ActivePage::Processes,
            ActivePage::Performance,
            ActivePage::Services,
            ActivePage::Diagnostics,
            ActivePage::SystemInfo,
            ActivePage::Apps,
        ] {
            assert_eq!(ActivePage::from_u8(page.to_u8()), page);
        }
        assert_eq!(ActivePage::from_u8(99), ActivePage::Processes);
    }

    #[test]
    fn slow_tick_enables_sensors_while_fast_tick_skips_them() {
        let fast = sample_mask_for_tick(ActivePage::Processes, false);
        assert!(fast.processes);
        assert!(!fast.sensors);
        assert!(fast.gpu);
        assert!(!fast.disks_and_net);

        let slow = sample_mask_for_tick(ActivePage::Services, true);
        assert!(slow.processes);
        assert!(slow.sensors);
        assert!(slow.gpu);
        assert!(slow.disks_and_net);
    }
}
