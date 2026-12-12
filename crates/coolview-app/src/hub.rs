//! Unified application facade (`AppHub`) coordinating telemetry, history, controllers, and settings.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use coolview_core::backend::traits::{
    ProcessController, SampleMask, ServiceController, SystemBackend,
};
use coolview_core::error::{CoreError, CoreResult};
use coolview_core::history::HistoryStore;
use coolview_core::model::{
    FileLockMatch, HistoryPoint, HostStaticInfo, NetworkSocketEntry, ProcessIdentity,
    ProcessMemoryDetail, ProcessSignal, ServiceScope, StartupEntry, SystemSnapshot, SystemdUnit,
};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::AppResult;
use crate::history_storage::{
    DEFAULT_HISTORY_MAX_AGE_SECS, HistoryPersistence, PERSISTENT_HISTORY_MIN_CAPACITY,
};
use crate::scheduler::{ActivePage, SchedulerContext, run_sampling_loop};
use crate::settings::AppSettings;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
}

/// Central application hub shared by the GPUI frontend and the optional MCP stdio server.
pub struct AppHub {
    static_info: HostStaticInfo,
    snapshot_tx: watch::Sender<Arc<SystemSnapshot>>,
    history: Arc<RwLock<HistoryStore>>,
    history_path: Option<PathBuf>,
    backend: Arc<Mutex<Box<dyn SystemBackend>>>,
    process_controller: Arc<dyn ProcessController>,
    service_controller: Arc<dyn ServiceController>,
    settings: Arc<RwLock<AppSettings>>,
    active_page: Arc<AtomicU8>,
    interval_ms: Arc<AtomicU64>,
    shutdown: Arc<AtomicBool>,
    scheduler_handle: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl AppHub {
    /// Initialize the telemetry backend, collect an immediate baseline snapshot,
    /// and spawn the background Fast/Slow sampling scheduler.
    pub fn start(force_mock: bool) -> AppResult<Arc<Self>> {
        let settings = AppSettings::load();
        let (mut backend, proc_ctrl, svc_ctrl) = coolview_core::backend::create_backend(force_mock);

        let static_info = backend.static_info()?;
        let initial_snapshot = backend.sample(SampleMask::default())?;

        let history_path = (!force_mock).then(HistoryPersistence::default_path);
        let history_capacity = if history_path.is_some() {
            settings
                .history_capacity
                .max(PERSISTENT_HISTORY_MIN_CAPACITY)
        } else {
            settings.history_capacity
        };

        let mut history_store = HistoryStore::new(history_capacity);
        if let Some(ref path) = history_path {
            let loaded = HistoryPersistence::load_recent_into(
                path,
                &mut history_store,
                DEFAULT_HISTORY_MAX_AGE_SECS,
                initial_snapshot.timestamp_ms,
            );
            if loaded > 0 {
                tracing::info!(
                    path = %path.display(),
                    loaded,
                    "restored persisted telemetry history"
                );
            }
        }
        history_store.push(initial_snapshot.to_history_point(10));

        let (snapshot_tx, _initial_rx) = watch::channel(Arc::new(initial_snapshot));

        let history = Arc::new(RwLock::new(history_store));
        let backend = Arc::new(Mutex::new(backend));
        let active_page = Arc::new(AtomicU8::new(ActivePage::Processes.to_u8()));
        let interval_ms = Arc::new(AtomicU64::new(settings.sample_interval_ms));
        let shutdown = Arc::new(AtomicBool::new(false));

        let ctx = SchedulerContext {
            backend: Arc::clone(&backend),
            snapshot_tx: snapshot_tx.clone(),
            history: Arc::clone(&history),
            history_path: history_path.clone(),
            active_page: Arc::clone(&active_page),
            interval_ms: Arc::clone(&interval_ms),
            shutdown: Arc::clone(&shutdown),
        };

        let scheduler_handle = if let Ok(rt_handle) = tokio::runtime::Handle::try_current() {
            Some(rt_handle.spawn(run_sampling_loop(ctx)))
        } else {
            // Allow `AppHub::start` to work seamlessly when invoked from a synchronous main thread.
            let _ = std::thread::Builder::new()
                .name("coolview-sampler".to_string())
                .spawn(move || {
                    match tokio::runtime::Builder::new_current_thread()
                        .enable_time()
                        .build()
                    {
                        Ok(rt) => rt.block_on(run_sampling_loop(ctx)),
                        Err(err) => tracing::error!("failed to start sampler runtime: {err}"),
                    }
                });
            None
        };

        Ok(Arc::new(Self {
            static_info,
            snapshot_tx,
            history,
            history_path,
            backend,
            process_controller: Arc::from(proc_ctrl),
            service_controller: Arc::from(svc_ctrl),
            settings: Arc::new(RwLock::new(settings)),
            active_page,
            interval_ms,
            shutdown,
            scheduler_handle: Mutex::new(scheduler_handle),
        }))
    }

    pub fn static_info(&self) -> &HostStaticInfo {
        &self.static_info
    }

    pub fn subscribe_snapshots(&self) -> watch::Receiver<Arc<SystemSnapshot>> {
        self.snapshot_tx.subscribe()
    }

    pub fn latest_snapshot(&self) -> Arc<SystemSnapshot> {
        Arc::clone(&self.snapshot_tx.borrow())
    }

    pub fn history_points(&self, range_secs: u64) -> Vec<HistoryPoint> {
        let now_ms = self.latest_snapshot().timestamp_ms;
        let min_ts_ms = now_ms.saturating_sub(range_secs.saturating_mul(1000));
        match self.history.read() {
            Ok(store) => store.points_since(min_ts_ms),
            Err(_) => Vec::new(),
        }
    }

    pub fn all_history_points(&self) -> Vec<HistoryPoint> {
        match self.history.read() {
            Ok(store) => store.all_points(),
            Err(_) => Vec::new(),
        }
    }

    pub fn set_active_page(&self, page: ActivePage) {
        self.active_page.store(page.to_u8(), Ordering::Relaxed);
    }

    pub fn active_page(&self) -> ActivePage {
        ActivePage::from_u8(self.active_page.load(Ordering::Relaxed))
    }

    pub fn set_sample_interval_ms(&self, ms: u64) {
        let clamped = ms.clamp(250, 10_000);
        self.interval_ms.store(clamped, Ordering::Relaxed);
        if let Ok(mut settings) = self.settings.write() {
            settings.sample_interval_ms = clamped;
        }
    }

    pub fn inspect_process(&self, id: ProcessIdentity) -> CoreResult<ProcessMemoryDetail> {
        let guard = self.lock_backend()?;
        guard.inspect_process_detail(id)
    }

    pub fn send_signal(&self, id: ProcessIdentity, signal: ProcessSignal) -> CoreResult<()> {
        self.process_controller.send_signal(id, signal)
    }

    pub fn set_nice(&self, id: ProcessIdentity, nice: i32) -> CoreResult<()> {
        self.process_controller.set_nice(id, nice)
    }

    pub fn list_sockets(&self) -> CoreResult<Vec<NetworkSocketEntry>> {
        let guard = self.lock_backend()?;
        guard.list_sockets()
    }

    pub fn list_services(&self) -> CoreResult<Vec<SystemdUnit>> {
        let guard = self.lock_backend()?;
        guard.list_services()
    }

    pub fn list_startup_entries(&self) -> CoreResult<Vec<StartupEntry>> {
        let guard = self.lock_backend()?;
        guard.list_startup_entries()
    }

    pub fn find_file_locks(&self, target: &Path) -> CoreResult<Vec<FileLockMatch>> {
        let guard = self.lock_backend()?;
        guard.find_file_locks(target)
    }

    pub fn control_service(
        &self,
        unit: &str,
        scope: ServiceScope,
        action: ServiceAction,
    ) -> CoreResult<()> {
        match action {
            ServiceAction::Start => self.service_controller.start(unit, scope),
            ServiceAction::Stop => self.service_controller.stop(unit, scope),
            ServiceAction::Restart => self.service_controller.restart(unit, scope),
        }
    }

    pub fn settings(&self) -> AppSettings {
        self.settings
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    pub fn update_settings(&self, f: impl FnOnce(&mut AppSettings)) -> AppResult<AppSettings> {
        let updated = {
            let mut guard = self
                .settings
                .write()
                .map_err(|_| CoreError::Backend("settings lock poisoned".into()))?;
            f(&mut guard);
            guard.sanitize();
            self.interval_ms
                .store(guard.sample_interval_ms, Ordering::Relaxed);
            guard.clone()
        };

        updated.save()?;
        Ok(updated)
    }

    fn lock_backend(&self) -> CoreResult<MutexGuard<'_, Box<dyn SystemBackend>>> {
        self.backend
            .lock()
            .map_err(|_| CoreError::Backend("backend mutex poisoned".into()))
    }
}

impl Drop for AppHub {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Ok(mut guard) = self.scheduler_handle.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
        if let Some(ref path) = self.history_path
            && let Ok(store) = self.history.read()
        {
            let points = store.all_points();
            if !points.is_empty() {
                let now_ms = self.latest_snapshot().timestamp_ms;
                if let Err(err) = HistoryPersistence::save_downsampled(
                    path,
                    &points,
                    DEFAULT_HISTORY_MAX_AGE_SECS,
                    now_ms,
                ) {
                    tracing::warn!(
                        path = %path.display(),
                        "failed to flush telemetry history on shutdown: {err}"
                    );
                }
            }
        }
    }
}
