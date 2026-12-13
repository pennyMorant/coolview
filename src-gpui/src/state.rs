use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use coolview_app::{
    ActivePage, AppHub, AppLanguage, ChartRefreshMode, InstalledApp, ServiceAction,
    UninstallResult, UpdateChannel, UpdateStatus,
};
use coolview_core::model::{
    FileLockMatch, HistoryPoint, NetworkSocketEntry, ProcessIdentity, ProcessMemoryDetail,
    ProcessSignal, ServiceScope, StartupEntry, SystemSnapshot, SystemdUnit,
};
use coolview_view_logic::MetricKind;
use gpui_kit::{Context, Entity};

const MAX_PER_PROCESS_SAMPLES: usize = 30;
const MAX_HISTORY_CACHE: usize = 3600;

/// Central reactive GPUI Entity holding live telemetry snapshots, rolling per-process
/// sparkline history, on-demand inspector details, and adaptive refresh-rate state.
pub struct TelemetryState {
    pub hub: Arc<AppHub>,
    pub latest: Arc<SystemSnapshot>,
    pub history_cache: Vec<HistoryPoint>,
    pub last_tick: Instant,
    pub sample_interval_ms: u64,
    pub is_frozen: bool,
    pub context_menu_frozen: bool,
    pub active_page: ActivePage,
    pub performance_metric: MetricKind,
    pub dark_mode: bool,
    pub language: AppLanguage,
    pub resolved_language: AppLanguage,

    pub selected_process: Option<ProcessIdentity>,
    pub selected_detail: Option<ProcessMemoryDetail>,
    pub per_process_history: HashMap<ProcessIdentity, Vec<f32>>,

    pub services_cache: Vec<SystemdUnit>,
    pub startup_cache: Vec<StartupEntry>,
    pub sockets_cache: Vec<NetworkSocketEntry>,
    pub file_locks_cache: Vec<FileLockMatch>,
    pub apps_cache: Vec<InstalledApp>,
    pub apps_loading: bool,
    pub last_uninstall_result: Option<UninstallResult>,
    pub update_status: UpdateStatus,
    pub status_message: Option<String>,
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
            performance_metric: MetricKind::Cpu,
            dark_mode: settings.dark_mode,
            language: settings.language,
            resolved_language: settings.language.resolve(),
            selected_process: None,
            selected_detail: None,
            per_process_history,
            services_cache: Vec::new(),
            startup_cache: Vec::new(),
            sockets_cache: Vec::new(),
            file_locks_cache: Vec::new(),
            apps_cache: Vec::new(),
            apps_loading: false,
            last_uninstall_result: None,
            update_status: initial_update_status,
            status_message: None,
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
        self.active_page = page;
        if page != ActivePage::Processes {
            self.context_menu_frozen = false;
        }
        self.hub.set_active_page(page);

        match page {
            ActivePage::Services => self.refresh_services(),
            ActivePage::Diagnostics => self.refresh_sockets(),
            ActivePage::Apps if self.apps_cache.is_empty() && !self.apps_loading => {
                self.refresh_apps_async(cx);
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

    pub fn refresh_services(&mut self) {
        if let Ok(units) = self.hub.list_services() {
            self.services_cache = units;
        }
        if let Ok(entries) = self.hub.list_startup_entries() {
            self.startup_cache = entries;
        }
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
}

pub type TelemetryEntity = Entity<TelemetryState>;
