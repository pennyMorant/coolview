//! Unified application facade (`AppHub`) coordinating telemetry, history, controllers, settings, and updates.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, Weak};
use std::time::Duration;

use coolview_core::backend::traits::{
    ProcessController, SampleMask, ServiceController, SystemBackend,
};
use coolview_core::error::{CoreError, CoreResult};
use coolview_core::history::HistoryStore;
use coolview_core::model::{
    BootTimingReport, FileLockMatch, HistoryPoint, HostStaticInfo, IoPriorityClass,
    NetworkSocketEntry, ProcessIdentity, ProcessMemoryDetail, ProcessSignal, ServiceScope,
    StartupEntry, SystemSnapshot, SystemdUnit,
};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::apps::{
    InstalledApp, UninstallResult, scan_installed_apps_with_mode,
    uninstall_app as run_app_uninstall,
};
use crate::history_storage::{
    DEFAULT_HISTORY_MAX_AGE_SECS, HistoryPersistence, PERSISTENT_HISTORY_MIN_CAPACITY,
};
use crate::scheduler::{ActivePage, SchedulerContext, run_sampling_loop};
use crate::settings::AppSettings;
use crate::system_packages::{
    RemovalImpactPreview, SystemPackageReport, SystemPkgManagerKind,
    preview_system_package_removal, scan_system_packages_with_mode,
};
use crate::updater::{
    BuildInfo, InstallKind, SystemHttpTransport, UpdateCandidate, UpdateStatus, check_for_updates,
    download_and_install_update, relaunch_process,
};
use crate::{AppError, AppResult};

const AUTO_UPDATE_INITIAL_DELAY: Duration = Duration::from_secs(5);
const AUTO_UPDATE_REPEAT_INTERVAL: Duration = Duration::from_secs(21_600);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
}

/// Central application hub shared by the GPUI frontend and the optional MCP stdio server.
pub struct AppHub {
    force_mock: bool,
    static_info: HostStaticInfo,
    build_info: BuildInfo,
    install_kind: InstallKind,
    snapshot_tx: watch::Sender<Arc<SystemSnapshot>>,
    update_tx: watch::Sender<UpdateStatus>,
    last_update_candidate: Mutex<Option<UpdateCandidate>>,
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
    updater_handle: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl AppHub {
    /// Initialize the telemetry backend, collect an immediate baseline snapshot,
    /// and spawn the background Fast/Slow sampling scheduler (plus periodic update checks when `!force_mock`).
    pub fn start(force_mock: bool) -> AppResult<Arc<Self>> {
        let settings = AppSettings::load();
        let build_info = BuildInfo::current();
        let install_kind = InstallKind::detect();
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
        let (update_tx, _initial_update_rx) = watch::channel(UpdateStatus::Idle);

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

        let hub = Arc::new(Self {
            force_mock,
            static_info,
            build_info,
            install_kind,
            snapshot_tx,
            update_tx,
            last_update_candidate: Mutex::new(None),
            history,
            history_path,
            backend,
            process_controller: Arc::from(proc_ctrl),
            service_controller: Arc::from(svc_ctrl),
            settings: Arc::new(RwLock::new(settings)),
            active_page,
            interval_ms,
            shutdown: Arc::clone(&shutdown),
            scheduler_handle: Mutex::new(None),
            updater_handle: Mutex::new(None),
        });

        let weak_hub = Arc::downgrade(&hub);
        let shutdown_for_updates = Arc::clone(&shutdown);

        if let Ok(rt_handle) = tokio::runtime::Handle::try_current() {
            let sampler_join = rt_handle.spawn(run_sampling_loop(ctx));
            if let Ok(mut guard) = hub.scheduler_handle.lock() {
                *guard = Some(sampler_join);
            }

            if !force_mock {
                let updater_join =
                    rt_handle.spawn(run_auto_update_loop(weak_hub, shutdown_for_updates));
                if let Ok(mut guard) = hub.updater_handle.lock() {
                    *guard = Some(updater_join);
                }
            }
        } else {
            // Allow `AppHub::start` to work seamlessly when invoked from a synchronous main thread.
            let _ = std::thread::Builder::new()
                .name("coolview-sampler".to_string())
                .spawn(move || {
                    match tokio::runtime::Builder::new_current_thread()
                        .enable_time()
                        .build()
                    {
                        Ok(rt) => {
                            if !force_mock {
                                rt.spawn(run_auto_update_loop(weak_hub, shutdown_for_updates));
                            }
                            rt.block_on(run_sampling_loop(ctx));
                        }
                        Err(err) => tracing::error!("failed to start sampler runtime: {err}"),
                    }
                });
        }

        Ok(hub)
    }

    pub fn static_info(&self) -> &HostStaticInfo {
        &self.static_info
    }

    pub fn build_info(&self) -> BuildInfo {
        self.build_info
    }

    pub fn install_kind(&self) -> &InstallKind {
        &self.install_kind
    }

    pub fn update_status(&self) -> UpdateStatus {
        self.update_tx.borrow().clone()
    }

    pub fn subscribe_updates(&self) -> watch::Receiver<UpdateStatus> {
        self.update_tx.subscribe()
    }

    /// Trigger an asynchronous GitHub Releases check on the configured `UpdateChannel`.
    /// Duplicate checks are skipped while a check, download, verification, or package install is active.
    pub fn trigger_update_check(self: &Arc<Self>) {
        let mut acquired = false;
        self.update_tx.send_if_modified(|status| {
            if matches!(
                status,
                UpdateStatus::Checking
                    | UpdateStatus::Downloading { .. }
                    | UpdateStatus::Verifying { .. }
                    | UpdateStatus::InstallingPackage { .. }
            ) {
                false
            } else {
                *status = UpdateStatus::Checking;
                acquired = true;
                true
            }
        });

        if !acquired {
            return;
        }

        let hub = Arc::clone(self);
        spawn_blocking_job("coolview-update-check", move || {
            let settings = hub.settings();
            let channel = settings.update_channel;
            let transport = SystemHttpTransport::with_github_token(settings.github_token);
            let mut next_status =
                check_for_updates(&transport, hub.build_info, channel, &hub.install_kind);
            if let UpdateStatus::Available(ref candidate) = next_status {
                let is_skipped = settings
                    .skipped_update_version
                    .as_deref()
                    .is_some_and(|sk| {
                        sk.trim()
                            .trim_start_matches(['v', 'V'])
                            .eq_ignore_ascii_case(
                                candidate
                                    .version_label
                                    .trim()
                                    .trim_start_matches(['v', 'V']),
                            )
                    });
                if is_skipped {
                    next_status = UpdateStatus::UpToDate {
                        checked_version: candidate.version_label.clone(),
                    };
                } else if let Ok(mut guard) = hub.last_update_candidate.lock() {
                    *guard = Some(candidate.clone());
                }
            }
            hub.update_tx.send_replace(next_status);
        });
    }

    /// Download, verify SHA-256 checksum, and install the currently available update candidate
    /// (or retry installation after a `Failed` attempt).
    pub fn trigger_update_install(self: &Arc<Self>) {
        let cached_candidate = self
            .last_update_candidate
            .lock()
            .ok()
            .and_then(|guard| guard.clone());

        let mut target_candidate: Option<UpdateCandidate> = None;
        let mut retry_check_instead = false;
        let is_read_only = matches!(self.install_kind, InstallKind::ManagedReadOnly { .. });

        self.update_tx.send_if_modified(|status| match status {
            UpdateStatus::Available(candidate) => {
                let chosen = candidate.clone();
                target_candidate = Some(chosen.clone());
                if is_read_only {
                    false
                } else {
                    *status = UpdateStatus::Downloading {
                        progress_hint: format!("Preparing {}...", chosen.asset_name),
                        candidate: chosen,
                    };
                    true
                }
            }
            UpdateStatus::Failed { .. } => {
                if let Some(chosen) = cached_candidate.clone() {
                    target_candidate = Some(chosen.clone());
                    if is_read_only {
                        false
                    } else {
                        *status = UpdateStatus::Downloading {
                            progress_hint: format!("Retrying {}...", chosen.asset_name),
                            candidate: chosen,
                        };
                        true
                    }
                } else {
                    retry_check_instead = true;
                    false
                }
            }
            _ => false,
        });

        if retry_check_instead {
            self.trigger_update_check();
            return;
        }

        let Some(candidate) = target_candidate else {
            return;
        };

        let hub = Arc::clone(self);
        spawn_blocking_job("coolview-update-install", move || {
            let transport = SystemHttpTransport::with_github_token(hub.settings().github_token);
            let _final_status = download_and_install_update(
                &transport,
                &candidate,
                &hub.install_kind,
                |progress_status| {
                    hub.update_tx.send_replace(progress_status);
                },
            );
        });
    }

    /// Persist `version` as skipped for self-updates and transition status to `UpToDate`.
    pub fn skip_update_version(&self, version: String) {
        let trimmed = version.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let _ = self.update_settings(|s| {
            s.skipped_update_version = Some(trimmed.clone());
        });
        if let Ok(mut guard) = self.last_update_candidate.lock() {
            *guard = None;
        }
        self.update_tx.send_replace(UpdateStatus::UpToDate {
            checked_version: trimmed,
        });
    }

    /// Clean up the single-instance IPC socket, spawn the updated executable detached, and exit.
    pub fn relaunch_into_update(&self) -> AppResult<()> {
        match self.update_status() {
            UpdateStatus::ReadyToRestart { target_exe, .. } => relaunch_process(&target_exe),
            _ => Err(AppError::Config(
                "no verified update is ready to restart".to_string(),
            )),
        }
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

    pub fn set_ionice(
        &self,
        id: ProcessIdentity,
        class: IoPriorityClass,
        level: u8,
    ) -> CoreResult<()> {
        self.process_controller.set_ionice(id, class, level)
    }

    pub fn set_cpu_affinity(&self, id: ProcessIdentity, cores: &[usize]) -> CoreResult<()> {
        self.process_controller.set_cpu_affinity(id, cores)
    }

    pub fn list_sockets(&self) -> CoreResult<Vec<NetworkSocketEntry>> {
        let guard = self.lock_backend()?;
        guard.list_sockets()
    }

    pub fn list_services(&self) -> CoreResult<Vec<SystemdUnit>> {
        let guard = self.lock_backend()?;
        guard.list_services()
    }

    pub fn boot_timing(&self) -> CoreResult<BootTimingReport> {
        let guard = self.lock_backend()?;
        guard.boot_timing()
    }

    pub fn disable_service(&self, unit: &str, scope: ServiceScope) -> CoreResult<()> {
        self.service_controller.disable_unit(unit, scope)
    }

    pub fn list_startup_entries(&self) -> CoreResult<Vec<StartupEntry>> {
        let guard = self.lock_backend()?;
        guard.list_startup_entries()
    }

    pub fn find_file_locks(&self, target: &Path) -> CoreResult<Vec<FileLockMatch>> {
        let guard = self.lock_backend()?;
        guard.find_file_locks(target)
    }

    pub fn list_installed_apps(&self) -> Vec<InstalledApp> {
        scan_installed_apps_with_mode(self.force_mock)
    }

    pub fn list_system_packages(&self) -> SystemPackageReport {
        scan_system_packages_with_mode(self.force_mock)
    }

    pub fn preview_system_package_removal(
        &self,
        manager: SystemPkgManagerKind,
        pkg: &str,
        purge: bool,
    ) -> RemovalImpactPreview {
        preview_system_package_removal(manager, pkg, purge, self.force_mock)
    }

    pub fn uninstall_app(&self, app: &InstalledApp, remove_residuals: bool) -> UninstallResult {
        run_app_uninstall(app, remove_residuals)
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

    pub fn read_service_logs(
        &self,
        unit: &str,
        scope: ServiceScope,
        lines: usize,
    ) -> CoreResult<String> {
        self.service_controller
            .read_service_logs(unit, scope, lines)
    }

    pub fn set_startup_enabled(&self, entry: &StartupEntry, enabled: bool) -> CoreResult<()> {
        self.service_controller.set_startup_enabled(entry, enabled)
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

fn spawn_blocking_job<F>(thread_name: &str, job: F)
where
    F: FnOnce() + Send + 'static,
{
    if let Ok(rt_handle) = tokio::runtime::Handle::try_current() {
        drop(rt_handle.spawn_blocking(job));
    } else if let Err(err) = std::thread::Builder::new()
        .name(thread_name.to_string())
        .spawn(job)
    {
        tracing::error!(
            thread = thread_name,
            "failed to spawn updater worker: {err}"
        );
    }
}

async fn run_auto_update_loop(weak_hub: Weak<AppHub>, shutdown: Arc<AtomicBool>) {
    if !sleep_with_shutdown(AUTO_UPDATE_INITIAL_DELAY, &shutdown, &weak_hub).await {
        return;
    }

    loop {
        if shutdown.load(Ordering::Relaxed) {
            break;
        }
        let Some(hub) = weak_hub.upgrade() else {
            break;
        };
        if hub.settings().auto_check_updates {
            hub.trigger_update_check();
        }
        drop(hub);

        if !sleep_with_shutdown(AUTO_UPDATE_REPEAT_INTERVAL, &shutdown, &weak_hub).await {
            break;
        }
    }
}

async fn sleep_with_shutdown(
    duration: Duration,
    shutdown: &AtomicBool,
    weak_hub: &Weak<AppHub>,
) -> bool {
    const SLICE: Duration = Duration::from_millis(250);
    let mut remaining = duration;

    while !remaining.is_zero() {
        if shutdown.load(Ordering::Relaxed) || weak_hub.strong_count() == 0 {
            return false;
        }
        let step = remaining.min(SLICE);
        tokio::time::sleep(step).await;
        remaining = remaining.saturating_sub(step);
    }

    !shutdown.load(Ordering::Relaxed) && weak_hub.strong_count() > 0
}

impl Drop for AppHub {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Ok(mut guard) = self.scheduler_handle.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
        if let Ok(mut guard) = self.updater_handle.lock()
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
