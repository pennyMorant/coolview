use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use coolview_app::{
    ActivePage, AppHub, AppLanguage, ChartRefreshMode, CleanupRuleScan, CleanupRunSummary,
    DiskRadarScan, InstalledApp, ServiceAction, SystemPackageReport, SystemPkgManagerKind,
    UninstallResult, UpdateChannel, UpdateStatus, build_system_remove_command,
    build_system_upgrade_command, format_command_preview, run_cleanup_rules, scan_all_rules,
    scan_directory, toggle_whitelist_entry,
};
use coolview_core::model::{
    BootTimingReport, FileLockMatch, HistoryPoint, IoPriorityClass, NetworkSocketEntry,
    ProcessIdentity, ProcessMemoryDetail, ProcessSignal, ServiceScope, StartupEntry,
    SystemSnapshot, SystemdUnit,
};
use coolview_market::{
    CancelHandle, EnvItemStatus, HostCapabilities, InstallMethod, LogChunk, MachineProfileSnapshot,
    ManagedAppRecord, MarketApp, MarketCategory, MarketOrigin, MarketTask, ProfileDiffPlan,
    RuleRegistry, TaskKind, TaskPhase, ThirdPartySoftwareItem, ThirdPartyUpdateReport,
    TrackedAppRecord, TrackedTargetKind, add_manual_tracked_repo_with_options,
    apply_local_package_upgrade, augmented_user_path, binary_in_path, bind_repo_to_item,
    cleanup_rollback_backup, clear_completed_task_history, curated_catalog,
    detect_host_capabilities, diff_machine_profile, export_machine_profile,
    export_tracked_apps_json, format_size_human, import_tracked_apps_json, load_managed_apps,
    load_task_history, parse_github_repo_input, parse_profile_toml, preview_install_command,
    probe_all_environments, remove_tracked_app, resolve_github_latest_release,
    rollback_third_party_update, run_batch_third_party_updates_streaming, run_env_setup_streaming,
    run_market_install_streaming, run_profile_restore_streaming, run_third_party_update_streaming,
    save_task_history, scan_and_check_third_party_updates, search_flathub, search_github_apps,
    set_ignored_third_party_version, strip_ansi_codes, write_profile_to_file,
};
use coolview_view_logic::MetricKind;
use gpui_kit::{Context, Entity};

const MAX_PER_PROCESS_SAMPLES: usize = 30;
const MAX_HISTORY_CACHE: usize = 3600;

/// Central reactive GPUI Entity holding live telemetry snapshots, rolling per-process
/// sparkline history, on-demand inspector details, and adaptive refresh-rate state.
/// Transient macOS 27 Liquid Glass toast notification displayed by the root workspace.
#[derive(Debug, Clone)]
pub struct UiToast {
    pub message: String,
    pub is_error: bool,
    pub seq: u64,
}

pub struct TelemetryState {
    pub hub: Arc<AppHub>,
    pub latest: Arc<SystemSnapshot>,
    pub history_cache: Vec<HistoryPoint>,
    pub last_tick: Instant,
    pub sample_interval_ms: u64,
    pub is_frozen: bool,
    pub context_menu_frozen: bool,
    pub active_page: ActivePage,
    pub last_non_settings_page: ActivePage,
    pub secondary_sidebar_collapsed: bool,
    pub performance_metric: MetricKind,
    pub dark_mode: bool,
    pub language: AppLanguage,
    pub resolved_language: AppLanguage,

    pub selected_process: Option<ProcessIdentity>,
    pub selected_detail: Option<ProcessMemoryDetail>,
    pub per_process_history: HashMap<ProcessIdentity, Vec<f32>>,

    pub services_cache: Vec<SystemdUnit>,
    pub startup_cache: Vec<StartupEntry>,
    pub boot_timing_cache: Option<BootTimingReport>,
    pub boot_timing_loading: bool,
    pub containers_inventory: Option<coolview_app::ContainerInventory>,
    pub containers_loading: bool,
    pub container_action_busy: Option<String>,
    pub container_log_target: Option<String>,
    pub container_log_text: String,
    pub sockets_cache: Vec<NetworkSocketEntry>,
    pub file_locks_cache: Vec<FileLockMatch>,
    pub apps_cache: Vec<InstalledApp>,
    pub apps_loading: bool,
    pub last_uninstall_result: Option<UninstallResult>,
    pub system_packages_report: Option<SystemPackageReport>,
    pub system_packages_loading: bool,
    pub system_upgrade_needs_reboot: bool,

    // Safe Cleaner Engine state
    pub cleaner_items: Vec<CleanupRuleScan>,
    pub cleaner_scanning: bool,
    pub cleaner_running: bool,
    pub cleaner_last_summary: Option<CleanupRunSummary>,

    // Disk Space Radar state
    pub disk_radar_scan: Option<DiskRadarScan>,
    pub disk_radar_scanning: bool,
    pub disk_radar_root: PathBuf,
    disk_radar_cancel: Option<Arc<AtomicBool>>,

    // Lazy App Center & Environment Manager state (zero work until ActivePage::Apps is opened)
    pub market_caps: Option<HostCapabilities>,
    pub market_catalog: Vec<MarketApp>,
    pub market_flathub_results: Vec<MarketApp>,
    pub market_flathub_loading: bool,
    pub market_github_results: Vec<MarketApp>,
    pub market_github_loading: bool,
    pub market_github_error: Option<String>,
    pub market_managed_apps: Vec<ManagedAppRecord>,
    pub detected_bins: HashSet<String>,
    pub env_items: Vec<EnvItemStatus>,
    pub env_loading: bool,
    pub market_tasks: Vec<MarketTask>,
    market_history_loaded: bool,
    market_cancels: HashMap<u64, CancelHandle>,
    market_task_last_was_cr: HashMap<u64, bool>,
    next_market_task_id: u64,

    // Third-party / GitHub software tracking & updates state
    pub third_party_report: Option<ThirdPartyUpdateReport>,
    pub third_party_scanning: bool,
    pub third_party_include_toolchains: bool,
    pub third_party_error: Option<String>,

    pub update_status: UpdateStatus,
    pub status_message: Option<String>,
    pub ui_toast: Option<UiToast>,
    ui_toast_seq: u64,
}

impl TelemetryState {
    pub fn new(hub: Arc<AppHub>, cx: &mut Context<Self>) -> Self {
        let latest = hub.latest_snapshot();
        let settings = hub.settings();
        let initial_history = hub.all_history_points();
        let initial_update_status = hub.update_status();

        let mut per_process_history = HashMap::new();
        for proc_entry in &latest.processes {
            per_process_history.insert(proc_entry.id, vec![proc_entry.cpu_pct]);
        }

        let state = Self {
            hub: hub.clone(),
            latest,
            history_cache: initial_history,
            last_tick: Instant::now(),
            sample_interval_ms: settings.sample_interval_ms.max(250),
            is_frozen: false,
            context_menu_frozen: false,
            active_page: ActivePage::Processes,
            last_non_settings_page: ActivePage::Processes,
            secondary_sidebar_collapsed: false,
            performance_metric: MetricKind::Cpu,
            dark_mode: settings.dark_mode,
            language: settings.language,
            resolved_language: settings.language.resolve(),
            selected_process: None,
            selected_detail: None,
            per_process_history,
            services_cache: Vec::new(),
            startup_cache: Vec::new(),
            boot_timing_cache: None,
            boot_timing_loading: false,
            containers_inventory: None,
            containers_loading: false,
            container_action_busy: None,
            container_log_target: None,
            container_log_text: String::new(),
            sockets_cache: Vec::new(),
            file_locks_cache: Vec::new(),
            apps_cache: Vec::new(),
            apps_loading: false,
            last_uninstall_result: None,
            system_packages_report: None,
            system_packages_loading: false,
            system_upgrade_needs_reboot: false,
            cleaner_items: Vec::new(),
            cleaner_scanning: false,
            cleaner_running: false,
            cleaner_last_summary: None,
            disk_radar_scan: None,
            disk_radar_scanning: false,
            disk_radar_root: dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")),
            disk_radar_cancel: None,
            market_caps: None,
            market_catalog: Vec::new(),
            market_flathub_results: Vec::new(),
            market_flathub_loading: false,
            market_github_results: Vec::new(),
            market_github_loading: false,
            market_github_error: None,
            market_managed_apps: Vec::new(),
            detected_bins: HashSet::new(),
            env_items: Vec::new(),
            env_loading: false,
            market_tasks: Vec::new(),
            market_history_loaded: false,
            market_cancels: HashMap::new(),
            market_task_last_was_cr: HashMap::new(),
            next_market_task_id: 1,
            third_party_report: None,
            third_party_scanning: false,
            third_party_include_toolchains: false,
            third_party_error: None,
            update_status: initial_update_status,
            status_message: None,
            ui_toast: None,
            ui_toast_seq: 0,
        };

        // Spawn async snapshot watcher subscribed to the lock-free watch channel.
        let mut rx = hub.subscribe_snapshots();
        let mut update_rx = hub.subscribe_updates();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            while rx.changed().await.is_ok() {
                let snapshot = rx.borrow_and_update().clone();
                let updated = this.update(cx, |state, cx| {
                    state.apply_snapshot(snapshot);
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        // Spawn async watcher subscribed to auto-updater status transitions.
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            while update_rx.changed().await.is_ok() {
                let next_status = update_rx.borrow_and_update().clone();
                let updated = this.update(cx, |state, cx| {
                    state.update_status = next_status;
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        // Silent background third-party update scan (uses 30-min ETag 304 cache, zero quota waste)
        // so the App Center Updates sidebar badge populates automatically.
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(2500))
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.third_party_report.is_none() && !state.third_party_scanning {
                    state.scan_third_party_updates_async(false, cx);
                }
            });
        })
        .detach();

        state
    }

    fn apply_snapshot(&mut self, snapshot: Arc<SystemSnapshot>) {
        self.last_tick = Instant::now();

        // Append compact history point for Time-Machine scrubbing and sidebar sparklines.
        let point = snapshot.to_history_point(10);
        self.history_cache.push(point);
        if self.history_cache.len() > MAX_HISTORY_CACHE {
            let overflow = self.history_cache.len() - MAX_HISTORY_CACHE;
            self.history_cache.drain(0..overflow);
        }

        // Maintain rolling 30-sample per-process CPU history for Floating Inspector sparkline.
        let mut seen_ids = std::collections::HashSet::with_capacity(snapshot.processes.len());
        for proc_entry in &snapshot.processes {
            seen_ids.insert(proc_entry.id);
            let hist = self.per_process_history.entry(proc_entry.id).or_default();
            hist.push(proc_entry.cpu_pct);
            if hist.len() > MAX_PER_PROCESS_SAMPLES {
                let drop_n = hist.len() - MAX_PER_PROCESS_SAMPLES;
                hist.drain(0..drop_n);
            }
        }
        self.per_process_history
            .retain(|id, _| seen_ids.contains(id));

        self.latest = snapshot;

        // Refresh on-demand memory detail only for the currently selected process.
        if let Some(selected_id) = self.selected_process
            && let Ok(detail) = self.hub.inspect_process(selected_id)
        {
            self.selected_detail = Some(detail);
        }
    }

    /// Effective freeze state combining manual `FROZEN` toggle and temporary
    /// context-menu auto-freeze (preventing accidental mis-kills while rows jump).
    pub fn effective_frozen(&self) -> bool {
        self.is_frozen || self.context_menu_frozen
    }

    pub fn set_context_menu_freeze(&mut self, frozen: bool, cx: &mut Context<Self>) {
        if self.context_menu_frozen != frozen {
            self.context_menu_frozen = frozen;
            cx.notify();
        }
    }

    /// Returns `true` when the chart should pace frames directly to the monitor's native VSync
    /// via `window.request_animation_frame()` (60/120/144/240Hz), automatically sleeping when
    /// unfocused, frozen, not on Performance, or on battery.
    pub fn chart_uses_native_vsync(&self, window_active: bool) -> bool {
        if self.active_page != ActivePage::Performance || !window_active || self.effective_frozen()
        {
            return false;
        }
        let on_ac = self
            .latest
            .battery
            .as_ref()
            .map(|b| b.on_ac_power)
            .unwrap_or(true);
        on_ac && self.hub.settings().chart_refresh_mode.is_native_vsync()
    }

    /// Target chart animation FPS governed by `AppSettings::chart_refresh_mode`:
    /// Returns `None` (`1Hz` zero-idle mode or native VSync) whenever `Eco1Hz` or `NativeDisplay`
    /// is selected, not on Performance page, unfocused, frozen, or running on battery power.
    pub fn chart_target_fps(&self, window_active: bool) -> Option<u32> {
        if self.active_page != ActivePage::Performance || !window_active || self.effective_frozen()
        {
            return None;
        }
        let on_ac = self
            .latest
            .battery
            .as_ref()
            .map(|b| b.on_ac_power)
            .unwrap_or(true);
        if !on_ac {
            return None;
        }
        self.hub.settings().chart_refresh_mode.target_fps()
    }

    /// Fractional phase `[0.0, 0.99]` elapsed since the last telemetry tick for smooth
    /// sub-frame horizontal translation in high-refresh mode.
    pub fn subframe_phase(&self) -> f32 {
        let interval_s = (self.sample_interval_ms.max(250) as f32) / 1000.0;
        (self.last_tick.elapsed().as_secs_f32() / interval_s).clamp(0.0, 0.99)
    }

    pub fn set_active_page(&mut self, page: ActivePage, cx: &mut Context<Self>) {
        if page != ActivePage::Settings {
            self.last_non_settings_page = page;
        }
        self.active_page = page;
        if page != ActivePage::Processes {
            self.context_menu_frozen = false;
        }
        self.hub.set_active_page(page);

        match page {
            ActivePage::Services => self.refresh_services(),
            ActivePage::Diagnostics => self.refresh_sockets(),
            ActivePage::Apps => {
                self.ensure_market_initialized(cx);
                if self.apps_cache.is_empty() && !self.apps_loading {
                    self.refresh_apps_async(cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub fn refresh_apps_async(&mut self, cx: &mut Context<Self>) {
        if self.apps_loading {
            return;
        }
        self.apps_loading = true;
        let hub = self.hub.clone();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let apps = cx
                .background_executor()
                .spawn(async move { hub.list_installed_apps() })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.apps_cache = apps;
                state.apps_loading = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn refresh_system_packages_async(&mut self, cx: &mut Context<Self>) {
        if self.system_packages_loading {
            return;
        }
        self.system_packages_loading = true;
        let hub = self.hub.clone();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let report = cx
                .background_executor()
                .spawn(async move { hub.list_system_packages() })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.system_packages_report = Some(report);
                state.system_packages_loading = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn spawn_system_pkg_task(
        &mut self,
        title: String,
        kind: TaskKind,
        program: String,
        args: Vec<String>,
        sets_reboot_hint: bool,
        cx: &mut Context<Self>,
    ) -> u64 {
        let task_id = self.next_market_task_id;
        self.next_market_task_id += 1;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let cancel = CancelHandle::new();
        self.market_cancels.insert(task_id, cancel.clone());
        self.market_task_last_was_cr.insert(task_id, false);

        let command_preview = format_command_preview(&program, &args);
        self.market_tasks.insert(
            0,
            MarketTask {
                task_id,
                title: title.clone(),
                kind,
                command_preview: command_preview.clone(),
                phase: TaskPhase::Running,
                log_lines: vec![format!("▶ {command_preview}")],
                started_at_unix: now,
                finished_at_unix: None,
            },
        );

        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let force_mock = cfg!(not(target_os = "linux"));

        std::thread::spawn(move || {
            if force_mock {
                let _ = tx.send("Reading package lists...".to_string());
                std::thread::sleep(std::time::Duration::from_millis(250));
                let _ = tx.send("Simulated execution on non-Linux host completed.".to_string());
                let _ = done_tx.send(Ok(()));
                return;
            }
            if program.is_empty() {
                let _ = done_tx.send(Err("No supported system package manager detected.".into()));
                return;
            }
            use std::io::{BufRead, BufReader};
            use std::process::{Command, Stdio};
            let mut child = match Command::new(&program)
                .args(&args)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
            {
                Ok(c) => c,
                Err(e) => {
                    let _ = done_tx.send(Err(format!("Failed to launch {program}: {e}")));
                    return;
                }
            };
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            let tx_err = tx.clone();
            let err_handle = stderr.map(|se| {
                std::thread::spawn(move || {
                    for line in BufReader::new(se).lines().map_while(Result::ok) {
                        let _ = tx_err.send(line);
                    }
                })
            });
            if let Some(so) = stdout {
                for line in BufReader::new(so).lines().map_while(Result::ok) {
                    if cancel.is_cancelled() {
                        let _ = child.kill();
                        break;
                    }
                    let _ = tx.send(line);
                }
            }
            if let Some(h) = err_handle {
                let _ = h.join();
            }
            match child.wait() {
                Ok(_) if cancel.is_cancelled() => {
                    let _ = done_tx.send(Err("Cancelled by user.".to_string()));
                }
                Ok(status) if status.success() => {
                    let _ = done_tx.send(Ok(()));
                }
                Ok(status) => {
                    let _ = done_tx.send(Err(format!("Exited with status {status}")));
                }
                Err(e) => {
                    let _ = done_tx.send(Err(format!("Wait error: {e}")));
                }
            }
        });

        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            loop {
                let mut batch = Vec::new();
                while let Ok(line) = rx.try_recv() {
                    batch.push(line);
                }
                let finished = done_rx.try_recv().ok();
                let should_break = finished.is_some();
                if !batch.is_empty() || finished.is_some() {
                    let _ = this.update(cx, |state, cx| {
                        if let Some(task) =
                            state.market_tasks.iter_mut().find(|t| t.task_id == task_id)
                        {
                            for line in batch {
                                task.log_lines.push(line);
                            }
                            if let Some(res) = finished {
                                let fin_unix = SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .map(|d| d.as_secs())
                                    .unwrap_or(0);
                                task.finished_at_unix = Some(fin_unix);
                                match res {
                                    Ok(()) => {
                                        task.phase = TaskPhase::Succeeded;
                                        task.log_lines
                                            .push("✓ Completed successfully.".to_string());
                                        if sets_reboot_hint {
                                            state.system_upgrade_needs_reboot = true;
                                        }
                                        state.refresh_system_packages_async(cx);
                                        state.refresh_apps_async(cx);
                                    }
                                    Err(err) => {
                                        task.phase = if err.contains("Cancelled") {
                                            TaskPhase::Cancelled
                                        } else {
                                            TaskPhase::Failed
                                        };
                                        task.log_lines.push(format!("✗ {err}"));
                                    }
                                }
                                state.market_cancels.remove(&task_id);
                                save_task_history(&state.market_tasks);
                            }
                        }
                        cx.notify();
                    });
                }
                if should_break {
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(80))
                    .await;
            }
        })
        .detach();
        cx.notify();
        task_id
    }

    pub fn start_system_upgrade(
        &mut self,
        full_upgrade: bool,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let report = self.system_packages_report.as_ref()?;
        let manager = report.manager;
        let is_kde_neon = report.is_kde_neon;
        let has_pkcon = report.upgrade_command_preview.contains("pkcon");
        let has_kernel_or_driver = report.upgradable.iter().any(|u| u.is_kernel_or_driver);
        let (program, args) =
            build_system_upgrade_command(manager, is_kde_neon, full_upgrade, has_pkcon);
        if program.is_empty() {
            return None;
        }
        let title = if self.resolved_language == AppLanguage::ZhCn {
            format!("系统源全部更新 ({})", manager.label())
        } else {
            format!("System Upgrade ({})", manager.label())
        };
        Some(self.spawn_system_pkg_task(
            title,
            TaskKind::SystemUpgrade,
            program,
            args,
            has_kernel_or_driver,
            cx,
        ))
    }

    pub fn start_system_package_remove(
        &mut self,
        manager: SystemPkgManagerKind,
        pkg_name: String,
        purge: bool,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let (program, args) = build_system_remove_command(manager, &pkg_name, purge);
        if program.is_empty() {
            return None;
        }
        let title = if self.resolved_language == AppLanguage::ZhCn {
            format!("卸载系统包 {pkg_name}")
        } else {
            format!("Remove System Package {pkg_name}")
        };
        Some(self.spawn_system_pkg_task(title, TaskKind::SystemRemove, program, args, false, cx))
    }

    pub fn uninstall_app_async(
        &mut self,
        app: InstalledApp,
        remove_residuals: bool,
        cx: &mut Context<Self>,
    ) {
        self.apps_loading = true;
        self.last_uninstall_result = None;
        let hub = self.hub.clone();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let (result, refreshed) = cx
                .background_executor()
                .spawn(async move {
                    let res = hub.uninstall_app(&app, remove_residuals);
                    let list = if res.success {
                        Some(hub.list_installed_apps())
                    } else {
                        None
                    };
                    (res, list)
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                if let Some(list) = refreshed {
                    state.apps_cache = list;
                }
                state.apps_loading = false;
                state.last_uninstall_result = Some(result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn clear_uninstall_result(&mut self, cx: &mut Context<Self>) {
        if self.last_uninstall_result.take().is_some() {
            cx.notify();
        }
    }

    pub fn open_or_toggle_settings(&mut self, cx: &mut Context<Self>) {
        if self.active_page == ActivePage::Settings {
            let back = self.last_non_settings_page;
            self.set_active_page(back, cx);
        } else {
            self.set_active_page(ActivePage::Settings, cx);
        }
    }

    pub fn toggle_secondary_sidebar(&mut self, cx: &mut Context<Self>) {
        self.secondary_sidebar_collapsed = !self.secondary_sidebar_collapsed;
        cx.notify();
    }

    pub fn set_github_token(&mut self, token: Option<String>, cx: &mut Context<Self>) {
        let cleaned = token
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        if let Err(err) = self.hub.update_settings(|s| {
            s.github_token = cleaned;
        }) {
            tracing::warn!("failed to persist github_token setting: {err}");
        }
        cx.notify();
    }

    pub fn clear_completed_tasks(&mut self, cx: &mut Context<Self>) {
        clear_completed_task_history(&mut self.market_tasks);
        cx.notify();
    }

    /// Lazily initializes the curated 66-app catalog, managed AppImage records,
    /// persisted task history, host distro capabilities, and 25 environment probes.
    pub fn ensure_market_initialized(&mut self, cx: &mut Context<Self>) {
        if self.market_catalog.is_empty() {
            self.market_catalog = curated_catalog();
        }
        if self.market_managed_apps.is_empty() {
            self.market_managed_apps = load_managed_apps();
        }
        if !self.market_history_loaded {
            self.market_history_loaded = true;
            let loaded = load_task_history();
            let max_id = loaded.iter().map(|t| t.task_id).max().unwrap_or(0);
            self.next_market_task_id = self.next_market_task_id.max(max_id + 1);
            self.market_tasks = loaded;
        }
        if self.market_caps.is_none() && !self.env_loading {
            self.refresh_env_items_async(cx);
        }
    }

    pub fn refresh_env_items_async(&mut self, cx: &mut Context<Self>) {
        if self.env_loading {
            return;
        }
        self.env_loading = true;
        let bin_candidates: Vec<String> = self
            .market_catalog
            .iter()
            .filter_map(|a| a.detect_bin.clone())
            .collect();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let (caps, items, managed, found_bins) = cx
                .background_executor()
                .spawn(async move {
                    let caps = detect_host_capabilities();
                    let items = probe_all_environments(&caps);
                    let managed = load_managed_apps();
                    let path_str = augmented_user_path();
                    let found_bins: HashSet<String> = bin_candidates
                        .into_iter()
                        .filter(|b| binary_in_path(b, &path_str))
                        .collect();
                    (caps, items, managed, found_bins)
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.market_caps = Some(caps);
                state.env_items = items;
                state.market_managed_apps = managed;
                state.detected_bins = found_bins;
                state.env_loading = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn search_flathub_async(&mut self, query: String, cx: &mut Context<Self>) {
        let trimmed = query.trim().to_string();
        if trimmed.len() < 2 {
            self.market_flathub_results.clear();
            self.market_flathub_loading = false;
            cx.notify();
            return;
        }
        self.market_flathub_loading = true;
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let results = cx
                .background_executor()
                .spawn(async move { search_flathub(&trimmed).unwrap_or_default() })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.market_flathub_results = results;
                state.market_flathub_loading = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn search_github_apps_async(&mut self, query: String, cx: &mut Context<Self>) {
        let trimmed = query.trim().to_string();
        if trimmed.is_empty() {
            self.market_github_results.clear();
            self.market_github_error = None;
            self.market_github_loading = false;
            cx.notify();
            return;
        }
        let token = self.hub.settings().github_token.clone();
        let caps = self
            .market_caps
            .clone()
            .unwrap_or_else(detect_host_capabilities);
        self.market_github_loading = true;
        self.market_github_error = None;

        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let res: Result<Vec<MarketApp>, String> = cx
                .background_executor()
                .spawn(async move {
                    if let Some((owner, repo)) = parse_github_repo_input(&trimmed) {
                        let resolved = resolve_github_latest_release(
                            &owner,
                            &repo,
                            caps.arch,
                            caps.pkg_manager,
                            None,
                            token.as_deref(),
                        )?;
                        let app = MarketApp {
                            id: format!(
                                "github:{}/{}",
                                owner.to_ascii_lowercase(),
                                repo.to_ascii_lowercase()
                            ),
                            name: repo.clone(),
                            summary_zh: format!(
                                "GitHub 开源发布 {} · {} ({:.1} MB)",
                                resolved.tag_name,
                                resolved.asset_name,
                                resolved.size_bytes as f64 / (1024.0 * 1024.0)
                            ),
                            summary_en: format!(
                                "GitHub Release {} · {} ({:.1} MB)",
                                resolved.tag_name,
                                resolved.asset_name,
                                resolved.size_bytes as f64 / (1024.0 * 1024.0)
                            ),
                            category: MarketCategory::DevTools,
                            origin: MarketOrigin::GitHub,
                            homepage: resolved.release_url,
                            icon_hint: repo.to_ascii_lowercase(),
                            icon_url: None,
                            tags: vec![owner.clone(), repo.clone(), resolved.format.clone()],
                            methods: vec![InstallMethod::GitHubRelease {
                                owner,
                                repo,
                                preferred_format: Some(resolved.format),
                            }],
                            detect_bin: None,
                            detect_flatpak: None,
                            stars: None,
                            featured_rank: None,
                        };
                        Ok(vec![app])
                    } else {
                        search_github_apps(&trimmed, token.as_deref())
                    }
                })
                .await;

            let _ = this.update(cx, |state, cx| {
                match res {
                    Ok(apps) => {
                        state.market_github_results = apps;
                        state.market_github_error = None;
                    }
                    Err(err) => {
                        state.market_github_results.clear();
                        state.market_github_error = Some(err);
                    }
                }
                state.market_github_loading = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn now_unix_secs() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    fn push_cleaned_log(lines: &mut Vec<String>, last_was_cr: &mut bool, raw: String) {
        let replace_last = raw.starts_with('\r');
        let cleaned = strip_ansi_codes(raw.trim_start_matches('\r'))
            .trim_end()
            .to_string();
        if cleaned.is_empty() {
            return;
        }
        let chunk = LogChunk {
            text: cleaned,
            replace_last,
        };
        if chunk.replace_last
            && *last_was_cr
            && let Some(last) = lines.last_mut()
        {
            *last = chunk.text;
        } else {
            lines.push(chunk.text);
        }
        *last_was_cr = chunk.replace_last;
        if lines.len() > 150 {
            let excess = lines.len() - 150;
            lines.drain(0..excess);
        }
    }

    pub fn start_market_install(
        &mut self,
        app: MarketApp,
        method: InstallMethod,
        cx: &mut Context<Self>,
    ) {
        let caps = self
            .market_caps
            .clone()
            .unwrap_or_else(detect_host_capabilities);
        let token = self.hub.settings().github_token.clone();
        let task_id = self.next_market_task_id;
        self.next_market_task_id += 1;

        let command_preview = preview_install_command(&app, &method, &caps);
        let cancel = CancelHandle::new();
        self.market_cancels.insert(task_id, cancel.clone());
        let started = Self::now_unix_secs();
        self.market_tasks.insert(
            0,
            MarketTask {
                task_id,
                title: app.name.clone(),
                kind: TaskKind::AppInstall,
                command_preview: command_preview.clone(),
                phase: TaskPhase::Running,
                started_at_unix: started,
                finished_at_unix: None,
                log_lines: vec![
                    format!("$ {command_preview}"),
                    format!("→ Preparing installation for {}...", app.name),
                ],
            },
        );
        if self.market_tasks.len() > 50 {
            self.market_tasks.truncate(50);
        }
        save_task_history(&self.market_tasks);

        let (log_tx, mut log_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let hub = self.hub.clone();
        let detect_bin_after = app.detect_bin.clone();

        // Forward live streaming log lines into GPUI state.
        let log_forwarder = cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            while let Some(line) = log_rx.recv().await {
                let updated = this.update(cx, |state, cx| {
                    let last_was_cr = state
                        .market_task_last_was_cr
                        .entry(task_id)
                        .or_insert(false);
                    if let Some(task) = state.market_tasks.iter_mut().find(|t| t.task_id == task_id)
                    {
                        Self::push_cleaned_log(&mut task.log_lines, last_was_cr, line);
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        });

        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let cancel_for_bg = cancel.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let res = run_market_install_streaming(
                        &app,
                        &method,
                        &caps,
                        token.as_deref(),
                        &cancel_for_bg,
                        |line| {
                            let _ = log_tx.send(line);
                        },
                    );
                    drop(log_tx);
                    let managed = load_managed_apps();
                    let installed = if res.is_ok() {
                        Some(hub.list_installed_apps())
                    } else {
                        None
                    };
                    let bin_present = detect_bin_after.and_then(|bin| {
                        let p = augmented_user_path();
                        binary_in_path(&bin, &p).then_some(bin)
                    });
                    (res, managed, installed, bin_present)
                })
                .await;

            // Ensure every streamed log line is applied before writing the final status line.
            log_forwarder.await;

            let (res, managed, installed, bin_present) = result;
            let _ = this.update(cx, |state, cx| {
                state.market_cancels.remove(&task_id);
                state.market_task_last_was_cr.remove(&task_id);
                state.market_managed_apps = managed;
                if let Some(list) = installed {
                    state.apps_cache = list;
                }
                if let Some(bin) = bin_present {
                    state.detected_bins.insert(bin);
                }
                if let Some(task) = state.market_tasks.iter_mut().find(|t| t.task_id == task_id) {
                    task.finished_at_unix = Some(Self::now_unix_secs());
                    match res {
                        Ok(summary) => {
                            task.phase = TaskPhase::Succeeded;
                            task.log_lines.push(format!("✓ {summary}"));
                        }
                        Err(err) => {
                            task.phase = if cancel.is_cancelled() {
                                TaskPhase::Cancelled
                            } else {
                                TaskPhase::Failed
                            };
                            task.log_lines.push(format!("✕ {err}"));
                        }
                    }
                }
                save_task_history(&state.market_tasks);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn start_env_setup(
        &mut self,
        env_id: String,
        title: String,
        command_preview: String,
        cx: &mut Context<Self>,
    ) {
        let caps = self
            .market_caps
            .clone()
            .unwrap_or_else(detect_host_capabilities);
        let task_id = self.next_market_task_id;
        self.next_market_task_id += 1;

        let cancel = CancelHandle::new();
        self.market_cancels.insert(task_id, cancel.clone());
        let started = Self::now_unix_secs();
        self.market_tasks.insert(
            0,
            MarketTask {
                task_id,
                title: title.clone(),
                kind: TaskKind::EnvSetup,
                command_preview: command_preview.clone(),
                phase: TaskPhase::Running,
                started_at_unix: started,
                finished_at_unix: None,
                log_lines: vec![
                    format!("$ {command_preview}"),
                    format!("→ Starting setup: {title}..."),
                ],
            },
        );
        if self.market_tasks.len() > 50 {
            self.market_tasks.truncate(50);
        }
        save_task_history(&self.market_tasks);

        let (log_tx, mut log_rx) = tokio::sync::mpsc::unbounded_channel::<String>();

        let log_forwarder = cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            while let Some(line) = log_rx.recv().await {
                let updated = this.update(cx, |state, cx| {
                    let last_was_cr = state
                        .market_task_last_was_cr
                        .entry(task_id)
                        .or_insert(false);
                    if let Some(task) = state.market_tasks.iter_mut().find(|t| t.task_id == task_id)
                    {
                        Self::push_cleaned_log(&mut task.log_lines, last_was_cr, line);
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        });

        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let cancel_for_bg = cancel.clone();
            let (res, new_caps, new_env_items) = cx
                .background_executor()
                .spawn(async move {
                    let res = run_env_setup_streaming(&env_id, &caps, &cancel_for_bg, |line| {
                        let _ = log_tx.send(line);
                    });
                    drop(log_tx);
                    let refreshed_caps = detect_host_capabilities();
                    let refreshed_items = probe_all_environments(&refreshed_caps);
                    (res, refreshed_caps, refreshed_items)
                })
                .await;

            // Ensure every streamed log line is applied before writing the final status line.
            log_forwarder.await;

            let _ = this.update(cx, |state, cx| {
                state.market_cancels.remove(&task_id);
                state.market_task_last_was_cr.remove(&task_id);
                state.market_caps = Some(new_caps);
                state.env_items = new_env_items;
                if let Some(task) = state.market_tasks.iter_mut().find(|t| t.task_id == task_id) {
                    task.finished_at_unix = Some(Self::now_unix_secs());
                    match res {
                        Ok(summary) => {
                            task.phase = TaskPhase::Succeeded;
                            task.log_lines.push(format!("✓ {summary}"));
                        }
                        Err(err) => {
                            task.phase = if cancel.is_cancelled() {
                                TaskPhase::Cancelled
                            } else {
                                TaskPhase::Failed
                            };
                            task.log_lines.push(format!("✕ {err}"));
                        }
                    }
                }
                save_task_history(&state.market_tasks);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn cancel_market_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        if let Some(cancel) = self.market_cancels.get(&task_id) {
            cancel.cancel();
            if let Some(task) = self.market_tasks.iter_mut().find(|t| t.task_id == task_id) {
                task.log_lines
                    .push("⏹ Cancellation requested...".to_string());
            }
            cx.notify();
        }
    }

    pub fn scan_third_party_updates_async(&mut self, force_refresh: bool, cx: &mut Context<Self>) {
        if self.third_party_scanning {
            return;
        }
        self.third_party_scanning = true;
        self.third_party_error = None;
        let caps = self
            .market_caps
            .clone()
            .unwrap_or_else(detect_host_capabilities);
        let token = self.hub.settings().github_token.clone();
        let include_toolchains = self.third_party_include_toolchains;
        cx.notify();

        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let report = cx
                .background_executor()
                .spawn(async move {
                    scan_and_check_third_party_updates(
                        &caps,
                        token.as_deref(),
                        include_toolchains,
                        force_refresh,
                    )
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.third_party_scanning = false;
                state.third_party_report = Some(report);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn set_third_party_include_toolchains(&mut self, include: bool, cx: &mut Context<Self>) {
        if self.third_party_include_toolchains == include {
            return;
        }
        self.third_party_include_toolchains = include;
        cx.notify();
        self.scan_third_party_updates_async(false, cx);
    }

    pub fn add_tracked_github_repo_with_options(
        &mut self,
        repo_input: String,
        local_path: Option<PathBuf>,
        target_kind: Option<TrackedTargetKind>,
        include_prerelease: bool,
        asset_pattern: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<TrackedAppRecord, String> {
        let record = add_manual_tracked_repo_with_options(
            &repo_input,
            local_path,
            target_kind,
            include_prerelease,
            asset_pattern,
        )?;
        self.third_party_error = None;
        self.show_toast(format!("Tracked {}", record.github_repo), false, cx);
        self.scan_third_party_updates_async(false, cx);
        Ok(record)
    }

    pub fn bind_repo_to_third_party_item(
        &mut self,
        item: ThirdPartySoftwareItem,
        repo_input: String,
        cx: &mut Context<Self>,
    ) -> Result<TrackedAppRecord, String> {
        let record = bind_repo_to_item(&item, &repo_input)?;
        self.third_party_error = None;
        cx.notify();
        self.scan_third_party_updates_async(false, cx);
        Ok(record)
    }

    pub fn show_toast(
        &mut self,
        message: impl Into<String>,
        is_error: bool,
        cx: &mut Context<Self>,
    ) {
        self.ui_toast_seq = self.ui_toast_seq.wrapping_add(1);
        let seq = self.ui_toast_seq;
        self.ui_toast = Some(UiToast {
            message: message.into(),
            is_error,
            seq,
        });
        cx.notify();

        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(2600))
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.ui_toast.as_ref().is_some_and(|t| t.seq == seq) {
                    state.ui_toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn remove_tracked_third_party_app(
        &mut self,
        id: String,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        remove_tracked_app(&id)?;
        self.third_party_error = None;
        self.show_toast("Removed tracked repository", false, cx);
        self.scan_third_party_updates_async(false, cx);
        Ok(())
    }

    pub fn rollback_third_party_item(
        &mut self,
        item: ThirdPartySoftwareItem,
        cx: &mut Context<Self>,
    ) {
        let name = item.name.clone();
        match rollback_third_party_update(&item) {
            Ok(msg) => {
                self.third_party_error = None;
                self.show_toast(msg, false, cx);
                self.scan_third_party_updates_async(false, cx);
            }
            Err(err) => {
                let msg = format!("Rollback failed for {name}: {err}");
                self.third_party_error = Some(msg.clone());
                self.show_toast(msg, true, cx);
            }
        }
    }

    pub fn cleanup_third_party_backup(
        &mut self,
        item: ThirdPartySoftwareItem,
        cx: &mut Context<Self>,
    ) {
        let Some(target_path) = item.local_path.as_deref() else {
            let msg = format!("No local path recorded for {}", item.name);
            self.show_toast(msg, true, cx);
            return;
        };
        match cleanup_rollback_backup(target_path) {
            Ok(freed) => {
                self.third_party_error = None;
                let msg = format!(
                    "Cleaned backup for {} ({})",
                    item.name,
                    format_size_human(freed)
                );
                self.show_toast(msg, false, cx);
                self.scan_third_party_updates_async(false, cx);
            }
            Err(err) => {
                let msg = format!("Cleanup failed for {}: {err}", item.name);
                self.third_party_error = Some(msg.clone());
                self.show_toast(msg, true, cx);
            }
        }
    }

    pub fn start_local_package_upgrade(
        &mut self,
        item: ThirdPartySoftwareItem,
        local_pkg_input: String,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let trimmed = local_pkg_input.trim();
        if trimmed.is_empty() {
            return Err(
                "Please enter the path to a downloaded local package or archive.".to_string(),
            );
        }
        let pkg_path = if let Some(rest) = trimmed.strip_prefix("~/") {
            dirs::home_dir()
                .map(|h| h.join(rest))
                .unwrap_or_else(|| std::path::PathBuf::from(trimmed))
        } else {
            std::path::PathBuf::from(trimmed)
        };
        if !pkg_path.is_file() {
            return Err(format!(
                "Local package file not found: {}",
                pkg_path.display()
            ));
        }

        let task_id = self.next_market_task_id;
        self.next_market_task_id += 1;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let cancel = CancelHandle::new();
        self.market_cancels.insert(task_id, cancel.clone());
        self.market_task_last_was_cr.insert(task_id, false);

        let title = format!("{} (Local Pkg)", item.name);
        let command_preview = pkg_path.display().to_string();
        self.market_tasks.insert(
            0,
            MarketTask {
                task_id,
                title,
                kind: TaskKind::ThirdPartyUpdate,
                command_preview,
                phase: TaskPhase::Running,
                log_lines: vec![format!(
                    "▶ Applying local package upgrade for {} from {}...",
                    item.name,
                    pkg_path.display()
                )],
                started_at_unix: now,
                finished_at_unix: None,
            },
        );
        self.third_party_error = None;
        cx.notify();

        let (log_tx, mut log_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let this_for_logs = this.clone();
            let log_forwarder = cx.spawn(async move |cx| {
                while let Some(line) = log_rx.recv().await {
                    let updated = this_for_logs.update(cx, |state, cx| {
                        let last_was_cr = state
                            .market_task_last_was_cr
                            .entry(task_id)
                            .or_insert(false);
                        if let Some(task) =
                            state.market_tasks.iter_mut().find(|t| t.task_id == task_id)
                        {
                            Self::push_cleaned_log(&mut task.log_lines, last_was_cr, line);
                        }
                        cx.notify();
                    });
                    if updated.is_err() {
                        break;
                    }
                }
            });

            let result = cx
                .background_executor()
                .spawn(async move {
                    let registry = RuleRegistry::load_default();
                    let rule = item.rule_id.as_deref().and_then(|id| registry.get(id));
                    let res = apply_local_package_upgrade(
                        &pkg_path,
                        item.local_path.as_deref(),
                        item.target_kind,
                        rule,
                        &mut |line| {
                            let _ = log_tx.send(line.to_string());
                        },
                    );
                    drop(log_tx);
                    res
                })
                .await;

            log_forwarder.await;

            let end_ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);

            let _ = this.update(cx, |state, cx| {
                state.market_cancels.remove(&task_id);
                state.market_task_last_was_cr.remove(&task_id);
                let succeeded = result.is_ok();
                if let Some(task) = state.market_tasks.iter_mut().find(|t| t.task_id == task_id) {
                    task.finished_at_unix = Some(end_ts);
                    match result {
                        Ok(summary) => {
                            task.phase = TaskPhase::Succeeded;
                            task.log_lines.push(format!("✓ {summary}"));
                        }
                        Err(err) if cancel.is_cancelled() => {
                            task.phase = TaskPhase::Cancelled;
                            task.log_lines.push(format!("⏹ {err}"));
                        }
                        Err(err) => {
                            task.phase = TaskPhase::Failed;
                            task.log_lines.push(format!("✗ {err}"));
                        }
                    }
                }
                save_task_history(&state.market_tasks);
                if succeeded {
                    state.market_managed_apps = load_managed_apps();
                    state.scan_third_party_updates_async(false, cx);
                    state.refresh_apps_async(cx);
                }
                cx.notify();
            });
        })
        .detach();

        Ok(())
    }

    fn expand_user_path(raw: &str) -> std::path::PathBuf {
        let trimmed = raw.trim();
        if let Some(rest) = trimmed.strip_prefix("~/")
            && let Some(home) = dirs::home_dir()
        {
            return home.join(rest);
        }
        std::path::PathBuf::from(trimmed)
    }

    fn collect_host_package_lists(&self) -> (Vec<String>, Vec<String>) {
        let mut sys_pkgs = Vec::new();
        let mut flatpaks = Vec::new();
        for app in &self.apps_cache {
            match app.source {
                coolview_app::AppSource::Flatpak => flatpaks.push(app.package_name.clone()),
                coolview_app::AppSource::Apt
                | coolview_app::AppSource::Dnf
                | coolview_app::AppSource::Pacman => sys_pkgs.push(app.package_name.clone()),
                _ => {}
            }
        }
        if let Some(ref rep) = self.system_packages_report {
            for p in &rep.packages {
                if p.is_manual {
                    sys_pkgs.push(p.name.clone());
                }
            }
        }
        sys_pkgs.sort();
        sys_pkgs.dedup();
        flatpaks.sort();
        flatpaks.dedup();
        (sys_pkgs, flatpaks)
    }

    pub fn export_machine_profile_to_path(
        &mut self,
        dest_input: String,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        if dest_input.trim().is_empty() {
            return Err("Please provide a destination path for coolview-profile.toml".to_string());
        }
        let dest = Self::expand_user_path(&dest_input);
        let caps = self
            .market_caps
            .clone()
            .unwrap_or_else(detect_host_capabilities);
        let (sys_pkgs, flatpaks) = self.collect_host_package_lists();
        let profile = export_machine_profile(&caps, &sys_pkgs, &flatpaks);
        let bytes = write_profile_to_file(&profile, &dest)?;
        let msg = format!("Exported profile ({} B) → {}", bytes, dest.display());
        self.show_toast(msg.clone(), false, cx);
        Ok(msg)
    }

    pub fn preview_machine_profile_from_path(
        &self,
        src_input: &str,
    ) -> Result<(MachineProfileSnapshot, ProfileDiffPlan), String> {
        if src_input.trim().is_empty() {
            return Err("Please enter the path to coolview-profile.toml".to_string());
        }
        let src = Self::expand_user_path(src_input);
        let raw = std::fs::read_to_string(&src)
            .map_err(|e| format!("Failed to read {}: {e}", src.display()))?;
        let snap = parse_profile_toml(&raw)?;
        let caps = self
            .market_caps
            .clone()
            .unwrap_or_else(detect_host_capabilities);
        let (sys_pkgs, flatpaks) = self.collect_host_package_lists();
        let plan = diff_machine_profile(&snap, &caps, &sys_pkgs, &flatpaks);
        Ok((snap, plan))
    }

    pub fn start_profile_restore(
        &mut self,
        profile: MachineProfileSnapshot,
        selected_ids: std::collections::HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        let caps = self
            .market_caps
            .clone()
            .unwrap_or_else(detect_host_capabilities);
        let task_id = self.next_market_task_id;
        self.next_market_task_id += 1;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let cancel = CancelHandle::new();
        self.market_cancels.insert(task_id, cancel.clone());
        self.market_task_last_was_cr.insert(task_id, false);

        let count = selected_ids.len();
        self.market_tasks.insert(
            0,
            MarketTask {
                task_id,
                title: format!("Machine Profile Restore ({count} items)"),
                kind: TaskKind::ThirdPartyUpdate,
                command_preview: format!("From {} ({count} selected)", profile.source_distro),
                phase: TaskPhase::Running,
                log_lines: vec![format!(
                    "▶ Starting profile restore ({count} items from {})...",
                    profile.source_distro
                )],
                started_at_unix: now,
                finished_at_unix: None,
            },
        );
        cx.notify();

        let (log_tx, mut log_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let this_for_logs = this.clone();
            let log_forwarder = cx.spawn(async move |cx| {
                while let Some(line) = log_rx.recv().await {
                    let updated = this_for_logs.update(cx, |state, cx| {
                        let last_was_cr = state
                            .market_task_last_was_cr
                            .entry(task_id)
                            .or_insert(false);
                        if let Some(task) =
                            state.market_tasks.iter_mut().find(|t| t.task_id == task_id)
                        {
                            Self::push_cleaned_log(&mut task.log_lines, last_was_cr, line);
                        }
                        cx.notify();
                    });
                    if updated.is_err() {
                        break;
                    }
                }
            });

            let cancel_for_bg = cancel.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let res = run_profile_restore_streaming(
                        &profile,
                        &selected_ids,
                        &caps,
                        &cancel_for_bg,
                        |line| {
                            let _ = log_tx.send(line);
                        },
                    );
                    drop(log_tx);
                    res
                })
                .await;

            log_forwarder.await;
            let end_ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);

            let _ = this.update(cx, |state, cx| {
                state.market_cancels.remove(&task_id);
                state.market_task_last_was_cr.remove(&task_id);
                let succeeded = result.is_ok();
                if let Some(task) = state.market_tasks.iter_mut().find(|t| t.task_id == task_id) {
                    task.finished_at_unix = Some(end_ts);
                    match result {
                        Ok(summary) => {
                            task.phase = TaskPhase::Succeeded;
                            task.log_lines.push(format!("✓ {summary}"));
                        }
                        Err(err) if cancel.is_cancelled() => {
                            task.phase = TaskPhase::Cancelled;
                            task.log_lines.push(format!("⏹ {err}"));
                        }
                        Err(err) => {
                            task.phase = TaskPhase::Failed;
                            task.log_lines.push(format!("✗ {err}"));
                        }
                    }
                }
                save_task_history(&state.market_tasks);
                if succeeded {
                    state.market_managed_apps = load_managed_apps();
                    state.scan_third_party_updates_async(false, cx);
                    state.refresh_apps_async(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn skip_third_party_version(
        &mut self,
        item: ThirdPartySoftwareItem,
        version: String,
        cx: &mut Context<Self>,
    ) {
        let label = format!("Skipped {} {}", item.name, version);
        match set_ignored_third_party_version(&item, Some(version)) {
            Ok(()) => {
                self.third_party_error = None;
                self.show_toast(label, false, cx);
                self.scan_third_party_updates_async(false, cx);
            }
            Err(err) => {
                self.third_party_error = Some(err.clone());
                self.show_toast(err, true, cx);
            }
        }
    }

    pub fn unskip_third_party_version(
        &mut self,
        item: ThirdPartySoftwareItem,
        cx: &mut Context<Self>,
    ) {
        let label = format!("Restored update alerts for {}", item.name);
        match set_ignored_third_party_version(&item, None) {
            Ok(()) => {
                self.third_party_error = None;
                self.show_toast(label, false, cx);
                self.scan_third_party_updates_async(false, cx);
            }
            Err(err) => {
                self.third_party_error = Some(err.clone());
                self.show_toast(err, true, cx);
            }
        }
    }

    pub fn export_tracked_third_party_json(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let json = export_tracked_apps_json()?;
        self.show_toast("Copied tracked apps JSON to clipboard", false, cx);
        Ok(json)
    }

    pub fn import_tracked_third_party_json(
        &mut self,
        raw_json: String,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        let count = import_tracked_apps_json(&raw_json)?;
        self.third_party_error = None;
        self.show_toast(format!("Imported {count} tracked repositories"), false, cx);
        self.scan_third_party_updates_async(false, cx);
        Ok(count)
    }

    pub fn start_third_party_update(
        &mut self,
        item: ThirdPartySoftwareItem,
        cx: &mut Context<Self>,
    ) {
        let caps = self
            .market_caps
            .clone()
            .unwrap_or_else(detect_host_capabilities);
        let task_id = self.next_market_task_id;
        self.next_market_task_id += 1;

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let cancel = CancelHandle::new();
        self.market_cancels.insert(task_id, cancel.clone());
        self.market_task_last_was_cr.insert(task_id, false);

        let command_preview = item
            .github_repo
            .clone()
            .or_else(|| item.package_name.clone())
            .unwrap_or_else(|| item.source.badge(false).to_string());
        let title = if let Some(latest) = &item.latest_version {
            format!("{} → {}", item.name, latest)
        } else {
            item.name.clone()
        };

        self.market_tasks.insert(
            0,
            MarketTask {
                task_id,
                title,
                kind: TaskKind::ThirdPartyUpdate,
                command_preview,
                phase: TaskPhase::Running,
                log_lines: vec![format!(
                    "▶ Starting third-party update for {}...",
                    item.name
                )],
                started_at_unix: now,
                finished_at_unix: None,
            },
        );
        cx.notify();

        let (log_tx, mut log_rx) = tokio::sync::mpsc::unbounded_channel::<String>();

        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let this_for_logs = this.clone();
            let log_forwarder = cx.spawn(async move |cx| {
                while let Some(line) = log_rx.recv().await {
                    let updated = this_for_logs.update(cx, |state, cx| {
                        let last_was_cr = state
                            .market_task_last_was_cr
                            .entry(task_id)
                            .or_insert(false);
                        if let Some(task) =
                            state.market_tasks.iter_mut().find(|t| t.task_id == task_id)
                        {
                            Self::push_cleaned_log(&mut task.log_lines, last_was_cr, line);
                        }
                        cx.notify();
                    });
                    if updated.is_err() {
                        break;
                    }
                }
            });

            let cancel_for_bg = cancel.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let res =
                        run_third_party_update_streaming(&item, &caps, &cancel_for_bg, |line| {
                            let _ = log_tx.send(line);
                        });
                    drop(log_tx);
                    res
                })
                .await;

            log_forwarder.await;

            let end_ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);

            let _ = this.update(cx, |state, cx| {
                state.market_cancels.remove(&task_id);
                state.market_task_last_was_cr.remove(&task_id);
                let succeeded = result.is_ok();
                if let Some(task) = state.market_tasks.iter_mut().find(|t| t.task_id == task_id) {
                    task.finished_at_unix = Some(end_ts);
                    match result {
                        Ok(summary) => {
                            task.phase = TaskPhase::Succeeded;
                            task.log_lines.push(format!("✓ {summary}"));
                        }
                        Err(err) if cancel.is_cancelled() => {
                            task.phase = TaskPhase::Cancelled;
                            task.log_lines.push(format!("⏹ {err}"));
                        }
                        Err(err) => {
                            task.phase = TaskPhase::Failed;
                            task.log_lines.push(format!("✗ {err}"));
                        }
                    }
                }
                save_task_history(&state.market_tasks);
                if succeeded {
                    state.market_managed_apps = load_managed_apps();
                    state.scan_third_party_updates_async(false, cx);
                    state.refresh_apps_async(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn start_batch_third_party_updates(
        &mut self,
        items: Vec<ThirdPartySoftwareItem>,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() {
            return;
        }
        if items.len() == 1 {
            let single = items.into_iter().next().expect("non-empty");
            self.start_third_party_update(single, cx);
            return;
        }

        let caps = self
            .market_caps
            .clone()
            .unwrap_or_else(detect_host_capabilities);
        let task_id = self.next_market_task_id;
        self.next_market_task_id += 1;

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let cancel = CancelHandle::new();
        self.market_cancels.insert(task_id, cancel.clone());
        self.market_task_last_was_cr.insert(task_id, false);

        let count = items.len();
        let preview = items
            .iter()
            .map(|i| i.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        self.market_tasks.insert(
            0,
            MarketTask {
                task_id,
                title: format!("Batch Update ({count} apps)"),
                kind: TaskKind::ThirdPartyUpdate,
                command_preview: preview,
                phase: TaskPhase::Running,
                log_lines: vec![format!("▶ Starting batch update for {count} apps...")],
                started_at_unix: now,
                finished_at_unix: None,
            },
        );
        cx.notify();

        let (log_tx, mut log_rx) = tokio::sync::mpsc::unbounded_channel::<String>();

        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let this_for_logs = this.clone();
            let log_forwarder = cx.spawn(async move |cx| {
                while let Some(line) = log_rx.recv().await {
                    let updated = this_for_logs.update(cx, |state, cx| {
                        let last_was_cr = state
                            .market_task_last_was_cr
                            .entry(task_id)
                            .or_insert(false);
                        if let Some(task) =
                            state.market_tasks.iter_mut().find(|t| t.task_id == task_id)
                        {
                            Self::push_cleaned_log(&mut task.log_lines, last_was_cr, line);
                        }
                        cx.notify();
                    });
                    if updated.is_err() {
                        break;
                    }
                }
            });

            let cancel_for_bg = cancel.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let res = run_batch_third_party_updates_streaming(
                        &items,
                        &caps,
                        &cancel_for_bg,
                        |line| {
                            let _ = log_tx.send(line);
                        },
                    );
                    drop(log_tx);
                    res
                })
                .await;

            log_forwarder.await;

            let end_ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);

            let _ = this.update(cx, |state, cx| {
                state.market_cancels.remove(&task_id);
                state.market_task_last_was_cr.remove(&task_id);
                if let Some(task) = state.market_tasks.iter_mut().find(|t| t.task_id == task_id) {
                    task.finished_at_unix = Some(end_ts);
                    match result {
                        Ok(summary) => {
                            task.phase = TaskPhase::Succeeded;
                            task.log_lines.push(format!("✓ {summary}"));
                        }
                        Err(err) if cancel.is_cancelled() => {
                            task.phase = TaskPhase::Cancelled;
                            task.log_lines.push(format!("⏹ {err}"));
                        }
                        Err(err) => {
                            task.phase = TaskPhase::Failed;
                            task.log_lines.push(format!("✗ {err}"));
                        }
                    }
                }
                save_task_history(&state.market_tasks);
                state.market_managed_apps = load_managed_apps();
                state.scan_third_party_updates_async(false, cx);
                state.refresh_apps_async(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_external_url(&mut self, url: String, cx: &mut Context<Self>) {
        let trimmed = url.trim().to_string();
        if (!trimmed.starts_with("https://") && !trimmed.starts_with("http://"))
            || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return;
        }
        cx.background_executor()
            .spawn(async move {
                #[cfg(target_os = "macos")]
                let _ = std::process::Command::new("open").arg(&trimmed).spawn();
                #[cfg(not(target_os = "macos"))]
                let _ = std::process::Command::new("xdg-open").arg(&trimmed).spawn();
            })
            .detach();
    }

    pub fn toggle_freeze(&mut self, cx: &mut Context<Self>) {
        self.is_frozen = !self.is_frozen;
        cx.notify();
    }

    pub fn set_dark_mode(&mut self, dark_mode: bool, cx: &mut Context<Self>) {
        self.dark_mode = dark_mode;
        crate::theme::sync_gpui_theme(dark_mode, cx);
        if let Err(err) = self.hub.update_settings(|s| {
            s.dark_mode = dark_mode;
        }) {
            tracing::warn!("failed to persist dark_mode setting: {err}");
        }
        cx.notify();
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.set_dark_mode(!self.dark_mode, cx);
    }

    pub fn set_sample_interval_ms(&mut self, ms: u64, cx: &mut Context<Self>) {
        let clamped = ms.clamp(250, 10_000);
        self.sample_interval_ms = clamped;
        self.hub.set_sample_interval_ms(clamped);
        if let Err(err) = self.hub.update_settings(|s| {
            s.sample_interval_ms = clamped;
        }) {
            tracing::warn!("failed to persist sample_interval_ms setting: {err}");
        }
        cx.notify();
    }

    pub fn set_language(&mut self, language: AppLanguage, cx: &mut Context<Self>) {
        self.language = language;
        self.resolved_language = language.resolve();
        if let Err(err) = self.hub.update_settings(|s| {
            s.language = language;
        }) {
            tracing::warn!("failed to persist language setting: {err}");
        }
        cx.notify();
    }

    pub fn set_chart_refresh_mode(&mut self, mode: ChartRefreshMode, cx: &mut Context<Self>) {
        if let Err(err) = self.hub.update_settings(|s| {
            s.chart_refresh_mode = mode;
            s.adaptive_high_refresh = mode != ChartRefreshMode::Eco1Hz;
        }) {
            tracing::warn!("failed to persist chart_refresh_mode setting: {err}");
        }
        cx.notify();
    }

    pub fn set_close_to_tray(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if let Err(err) = self.hub.update_settings(|s| {
            s.close_to_tray = enabled;
        }) {
            tracing::warn!("failed to persist close_to_tray setting: {err}");
        }
        cx.notify();
    }

    pub fn set_mcp_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if let Err(err) = self.hub.update_settings(|s| {
            s.mcp_enabled = enabled;
        }) {
            tracing::warn!("failed to persist mcp_enabled setting: {err}");
        }
        cx.notify();
    }

    pub fn set_auto_check_updates(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if let Err(err) = self.hub.update_settings(|s| {
            s.auto_check_updates = enabled;
        }) {
            tracing::warn!("failed to persist auto_check_updates setting: {err}");
        }
        cx.notify();
    }

    pub fn set_update_channel(&mut self, channel: UpdateChannel, cx: &mut Context<Self>) {
        if let Err(err) = self.hub.update_settings(|s| {
            s.update_channel = channel;
            s.skipped_update_version = None;
        }) {
            tracing::warn!("failed to persist update_channel setting: {err}");
        }
        self.hub.trigger_update_check();
        cx.notify();
    }

    pub fn trigger_update_check(&mut self, cx: &mut Context<Self>) {
        self.hub.trigger_update_check();
        cx.notify();
    }

    pub fn trigger_update_install(&mut self, cx: &mut Context<Self>) {
        self.hub.trigger_update_install();
        cx.notify();
    }

    pub fn skip_self_update_version(&mut self, version: String, cx: &mut Context<Self>) {
        let label = if self.resolved_language == AppLanguage::ZhCn {
            format!("已跳过 Coolview {version}")
        } else {
            format!("Skipped Coolview {version}")
        };
        self.hub.skip_update_version(version);
        self.show_toast(label, false, cx);
    }

    pub fn relaunch_into_update(&mut self, cx: &mut Context<Self>) {
        if let Err(err) = self.hub.relaunch_into_update() {
            let prefix = crate::i18n::t(
                self.resolved_language,
                "重启更新失败",
                "Failed to relaunch update",
            );
            self.status_message = Some(format!("{prefix}: {err}"));
            cx.notify();
        }
    }

    pub fn select_process(&mut self, id: Option<ProcessIdentity>, cx: &mut Context<Self>) {
        self.selected_process = id;
        self.selected_detail = id.and_then(|pid| self.hub.inspect_process(pid).ok());
        cx.notify();
    }

    pub fn send_process_signal(
        &mut self,
        id: ProcessIdentity,
        signal: ProcessSignal,
        cx: &mut Context<Self>,
    ) {
        match self.hub.send_signal(id, signal) {
            Ok(()) => {
                self.status_message = Some(format!("Sent {signal:?} to PID {}", id.pid));
            }
            Err(err) => {
                self.status_message = Some(format!("Signal failed: {err}"));
            }
        }
        cx.notify();
    }

    pub fn set_process_nice(&mut self, id: ProcessIdentity, nice: i32, cx: &mut Context<Self>) {
        match self.hub.set_nice(id, nice) {
            Ok(()) => {
                self.status_message = Some(format!("Set PID {} nice to {nice}", id.pid));
            }
            Err(err) => {
                self.status_message = Some(format!("Renice failed: {err}"));
            }
        }
        cx.notify();
    }

    pub fn set_process_cpu_affinity(
        &mut self,
        id: ProcessIdentity,
        cores: &[usize],
        label: &str,
        cx: &mut Context<Self>,
    ) {
        match self.hub.set_cpu_affinity(id, cores) {
            Ok(()) => {
                self.status_message = Some(format!("Pinned PID {} to {label}", id.pid));
            }
            Err(err) => {
                self.status_message = Some(format!("CPU affinity failed: {err}"));
            }
        }
        cx.notify();
    }

    pub fn inspect_process_by_pid(&mut self, pid: u32, cx: &mut Context<Self>) {
        if let Some(proc_entry) = self.latest.processes.iter().find(|p| p.id.pid == pid) {
            let id = proc_entry.id;
            self.set_active_page(ActivePage::Processes, cx);
            self.select_process(Some(id), cx);
        } else {
            self.status_message = Some(format!("PID {pid} not found in live process table"));
            cx.notify();
        }
    }

    pub fn terminate_process_by_pid(&mut self, pid: u32, cx: &mut Context<Self>) {
        if let Some(proc_entry) = self.latest.processes.iter().find(|p| p.id.pid == pid) {
            let id = proc_entry.id;
            self.send_process_signal(id, ProcessSignal::Term, cx);
            self.refresh_sockets();
        } else {
            self.status_message = Some(format!("PID {pid} no longer running"));
            cx.notify();
        }
    }

    pub fn refresh_services(&mut self) {
        if let Ok(units) = self.hub.list_services() {
            self.services_cache = units;
        }
        if let Ok(entries) = self.hub.list_startup_entries() {
            self.startup_cache = entries;
        }
    }

    pub fn toggle_startup_entry(
        &mut self,
        entry: &StartupEntry,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        match self.hub.set_startup_enabled(entry, enabled) {
            Ok(()) => {
                let verb = if enabled { "Enabled" } else { "Disabled" };
                self.status_message = Some(format!("{verb} autostart: {}", entry.name));
                self.refresh_services();
            }
            Err(err) => {
                self.status_message = Some(format!("Autostart toggle failed: {err}"));
            }
        }
        cx.notify();
    }

    pub fn read_service_logs(
        &self,
        unit: &str,
        scope: ServiceScope,
        lines: usize,
    ) -> Result<String, String> {
        self.hub
            .read_service_logs(unit, scope, lines)
            .map_err(|e| e.to_string())
    }

    pub fn control_service(
        &mut self,
        unit: &str,
        scope: ServiceScope,
        action: ServiceAction,
        cx: &mut Context<Self>,
    ) {
        match self.hub.control_service(unit, scope, action) {
            Ok(()) => {
                self.status_message = Some(format!("{action:?} succeeded for {unit}"));
                self.refresh_services();
            }
            Err(err) => {
                self.status_message = Some(format!("Service action failed: {err}"));
            }
        }
        cx.notify();
    }

    pub fn refresh_sockets(&mut self) {
        if let Ok(sockets) = self.hub.list_sockets() {
            self.sockets_cache = sockets;
        }
    }

    pub fn query_file_locks(&mut self, target_path: &str, cx: &mut Context<Self>) {
        let trimmed = target_path.trim();
        if trimmed.is_empty() {
            self.file_locks_cache.clear();
            cx.notify();
            return;
        }
        match self.hub.find_file_locks(Path::new(trimmed)) {
            Ok(matches) => {
                self.status_message = Some(format!(
                    "Found {} lock/handle match(es) for {trimmed}",
                    matches.len()
                ));
                self.file_locks_cache = matches;
            }
            Err(err) => {
                self.status_message = Some(format!("File lock lookup failed: {err}"));
            }
        }
        cx.notify();
    }

    pub fn process_sparkline(&self, id: ProcessIdentity) -> Vec<f32> {
        self.per_process_history
            .get(&id)
            .cloned()
            .unwrap_or_default()
    }

    /// Update the active Hardware Perspective lens metric without changing pages.
    pub fn set_performance_metric(&mut self, metric: MetricKind, cx: &mut Context<Self>) {
        if self.performance_metric != metric {
            self.performance_metric = metric;
            cx.notify();
        }
    }

    /// Jump directly to the Hardware Perspective page focused on `metric`.
    pub fn open_performance_metric(&mut self, metric: MetricKind, cx: &mut Context<Self>) {
        self.performance_metric = metric;
        self.set_active_page(ActivePage::Performance, cx);
    }

    /// Compact rolling sparkline series (normalized 0..100 for percentages or raw throughput)
    /// for Lumen Horizon and Hardware Lens Deck cards.
    pub fn recent_metric_sparkline(&self, metric: MetricKind, limit: usize) -> Vec<f32> {
        let start = self.history_cache.len().saturating_sub(limit);
        let mem_total = self.latest.memory.total_bytes.max(1) as f32;
        self.history_cache[start..]
            .iter()
            .map(|p| match metric {
                MetricKind::Cpu => p.cpu_total_pct,
                MetricKind::Memory => {
                    (p.mem_used_bytes as f32 / mem_total * 100.0).clamp(0.0, 100.0)
                }
                MetricKind::Gpu => p.gpu_total_pct.unwrap_or(0.0),
                MetricKind::Disk => p.disk_total_bps as f32,
                MetricKind::Network => (p.net_rx_bps.saturating_add(p.net_tx_bps)) as f32,
            })
            .collect()
    }

    // -----------------------------------------------------------------------
    // Safe Cleaner Engine (async scan / run / whitelist)
    // -----------------------------------------------------------------------

    /// Scan all curated Linux cleanup rules asynchronously on the background executor.
    pub fn scan_cleaner(&mut self, cx: &mut Context<Self>) {
        if self.cleaner_scanning || self.cleaner_running {
            return;
        }
        self.cleaner_scanning = true;
        cx.notify();

        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let scanned = cx
                .background_executor()
                .spawn(async move { scan_all_rules() })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.cleaner_items = scanned;
                state.cleaner_scanning = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// Execute cleanup for the selected rule IDs in the background, then trigger a fresh scan.
    pub fn run_cleaner(&mut self, rule_ids: Vec<String>, cx: &mut Context<Self>) {
        if self.cleaner_running || rule_ids.is_empty() {
            return;
        }
        self.cleaner_running = true;
        cx.notify();

        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let summary = cx
                .background_executor()
                .spawn(async move { run_cleanup_rules(&rule_ids) })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.cleaner_running = false;
                state.cleaner_last_summary = Some(summary);
                state.scan_cleaner(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Toggle persistent whitelist status for a rule ID and update local scan state.
    pub fn toggle_cleaner_whitelist(&mut self, rule_id: String, cx: &mut Context<Self>) {
        let target_id = rule_id.clone();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { toggle_whitelist_entry(&target_id) })
                .await;
            let _ = this.update(cx, |state, cx| {
                match result {
                    Ok(now_whitelisted) => {
                        if let Some(item) = state
                            .cleaner_items
                            .iter_mut()
                            .find(|item| item.id == rule_id)
                        {
                            item.whitelisted = now_whitelisted;
                        }
                    }
                    Err(err) => {
                        state.status_message = Some(format!("Failed to update whitelist: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // -----------------------------------------------------------------------
    // Process Scheduling Control (renice + ionice)
    // -----------------------------------------------------------------------

    /// Apply CPU nice value and optional I/O priority class/level asynchronously.
    pub fn set_process_scheduling(
        &mut self,
        id: ProcessIdentity,
        nice: i32,
        io_class: IoPriorityClass,
        io_level: u8,
        preset_label: String,
        cx: &mut Context<Self>,
    ) {
        let hub = self.hub.clone();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let (nice_res, io_res) = cx
                .background_executor()
                .spawn(async move {
                    let nr = hub.set_nice(id, nice);
                    let ir = hub.set_ionice(id, io_class, io_level);
                    (nr, ir)
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                match (nice_res, io_res) {
                    (Ok(()), Ok(())) => {
                        state.status_message =
                            Some(format!("PID {} → {preset_label} (nice {nice:+})", id.pid));
                    }
                    (Ok(()), Err(io_err)) => {
                        state.status_message = Some(format!(
                            "PID {} nice {nice:+} ok · ionice skipped: {io_err}",
                            id.pid
                        ));
                    }
                    (Err(err), _) => {
                        state.status_message =
                            Some(format!("PID {} priority update failed: {err}", id.pid));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // -----------------------------------------------------------------------
    // Boot Time Waterfall (systemd-analyze)
    // -----------------------------------------------------------------------

    /// Load boot timing report asynchronously on the background executor.
    pub fn refresh_boot_timing(&mut self, cx: &mut Context<Self>) {
        if self.boot_timing_loading {
            return;
        }
        self.boot_timing_loading = true;
        cx.notify();

        let hub = self.hub.clone();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { hub.boot_timing() })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.boot_timing_loading = false;
                match result {
                    Ok(report) => state.boot_timing_cache = Some(report),
                    Err(err) => {
                        state.status_message = Some(format!("Boot timing check failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh_containers(&mut self, cx: &mut Context<Self>) {
        if self.containers_loading {
            return;
        }
        self.containers_loading = true;
        cx.notify();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let inventory = cx
                .background_executor()
                .spawn(async move { coolview_app::probe_containers() })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.containers_loading = false;
                state.containers_inventory = Some(inventory);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn run_container_action(
        &mut self,
        runtime: coolview_app::ContainerRuntime,
        id_or_name: String,
        action: coolview_app::ContainerAction,
        cx: &mut Context<Self>,
    ) {
        if self.container_action_busy.is_some() {
            return;
        }
        self.container_action_busy = Some(id_or_name.clone());
        cx.notify();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = coolview_app::run_container_action(runtime, &id_or_name, action);
                    let inv = coolview_app::probe_containers();
                    (r, inv)
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.container_action_busy = None;
                state.containers_inventory = Some(res.1);
                match res.0 {
                    Ok(msg) => state.status_message = Some(msg),
                    Err(err) => state.status_message = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn fetch_container_logs_async(
        &mut self,
        runtime: coolview_app::ContainerRuntime,
        id_or_name: String,
        cx: &mut Context<Self>,
    ) {
        self.container_log_target = Some(format!("{} · {id_or_name}", runtime.label()));
        self.container_log_text = "Loading logs...".to_string();
        cx.notify();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { coolview_app::fetch_container_logs(runtime, &id_or_name, 120) })
                .await;
            let _ = this.update(cx, |state, cx| {
                match res {
                    Ok(text) => state.container_log_text = text,
                    Err(err) => state.container_log_text = format!("Failed to fetch logs: {err}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn clear_container_logs(&mut self, cx: &mut Context<Self>) {
        self.container_log_target = None;
        self.container_log_text.clear();
        cx.notify();
    }

    pub fn open_container_shell_action(
        &mut self,
        runtime: coolview_app::ContainerRuntime,
        id_or_name: String,
        cx: &mut Context<Self>,
    ) {
        match coolview_app::open_container_shell(runtime, &id_or_name) {
            Ok(msg) => self.status_message = Some(msg),
            Err(err) => self.status_message = Some(err),
        }
        cx.notify();
    }

    pub fn prune_container_cache_async(
        &mut self,
        runtime: coolview_app::ContainerRuntime,
        cx: &mut Context<Self>,
    ) {
        if self.container_action_busy.is_some() {
            return;
        }
        self.container_action_busy = Some("prune".to_string());
        cx.notify();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = coolview_app::prune_container_cache(runtime);
                    let inv = coolview_app::probe_containers();
                    (r, inv)
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.container_action_busy = None;
                state.containers_inventory = Some(res.1);
                match res.0 {
                    Ok(msg) => state.status_message = Some(msg),
                    Err(err) => state.status_message = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Disable a systemd unit from booting at startup asynchronously.
    pub fn disable_service(&mut self, unit: String, scope: ServiceScope, cx: &mut Context<Self>) {
        let hub = self.hub.clone();
        let unit_for_bg = unit.clone();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { hub.disable_service(&unit_for_bg, scope) })
                .await;
            let _ = this.update(cx, |state, cx| {
                match result {
                    Ok(()) => {
                        state.status_message = Some(format!("Disabled boot unit: {unit}"));
                        state.refresh_services();
                    }
                    Err(err) => {
                        state.status_message = Some(format!("Disable {unit} failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // -----------------------------------------------------------------------
    // Disk Space Radar (async cancellable scanner)
    // -----------------------------------------------------------------------

    /// Start a multi-threaded Disk Space Radar scan for `root` in the background.
    pub fn scan_disk_radar(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        if let Some(prev_cancel) = self.disk_radar_cancel.take() {
            prev_cancel.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.disk_radar_cancel = Some(cancel.clone());
        self.disk_radar_root = root.clone();
        self.disk_radar_scanning = true;
        cx.notify();

        let target = root.clone();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { scan_directory(&target, &cancel) })
                .await;
            let _ = this.update(cx, |state, cx| {
                // Only apply result if this scan is still the active root.
                if state.disk_radar_root == root {
                    state.disk_radar_scanning = false;
                    state.disk_radar_cancel = None;
                    match result {
                        Ok(scan) => {
                            if !scan.cancelled {
                                state.disk_radar_scan = Some(scan);
                            }
                        }
                        Err(err) => {
                            state.status_message = Some(format!(
                                "Disk Radar scan failed ({}): {err}",
                                root.display()
                            ));
                        }
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Cancel any in-progress Disk Space Radar scan.
    pub fn cancel_disk_radar(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.disk_radar_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.disk_radar_scanning = false;
        cx.notify();
    }
}

pub type TelemetryEntity = Entity<TelemetryState>;
