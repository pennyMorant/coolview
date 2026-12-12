use std::sync::Arc;
use std::time::{Duration, Instant};

use coolview_app::{ActivePage, AppHub, ChartRefreshMode, UpdateStatus};
use coolview_view_logic::{
    MetricKind, ProcessScopeFilter, compact_cpu_model, compact_disk_model, compact_gpu_model,
    compact_memory_label, compact_nic_model, format_bps, format_bytes, format_freq_mhz, format_pct,
    format_uptime,
};
use gpui_kit::{
    AppContext, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Task, Window, WindowControlArea, div, px,
};

use crate::command_palette::{PaletteCommand, render_command_palette};
use crate::settings_modal::{SettingsAction, render_settings_modal};
use crate::state::{TelemetryEntity, TelemetryState};
use crate::theme::{SHAPE_LG, SHAPE_SM, SHAPE_XS, ThemePalette};
use crate::tray::TrayCapabilities;
use crate::update_popover::{UpdatePopoverAction, render_update_popover};
use crate::views::{
    SystemInfoView, diagnostics::DiagnosticsView, performance::PerformanceView,
    processes::ProcessesView, services::ServicesView,
};
use crate::widgets::anim::exp_smooth;
use crate::widgets::brand_logo::brand_logo;
use crate::widgets::micro_bar::{dual_micro_bar, full_width_bar};

/// Root desktop workspace shell implementing Coolview's MD3 + 2D Responsive Linux CSD design:
/// - Adaptive MD3 Navigation Drawer (XL 248px / L 234px / M 204px) & 76px Navigation Rail (S < 860px)
/// - Compact, zero-overflow clickable Hardware Pulse Cards (3 core cards, auto-expanding to 5 on Tall >= 820px)
/// - Contextual MD3 Top App Bar with Linux CSD controls (`─ □ ✕`)
/// - Dynamically viewport-clamped MD3 modals & popovers
pub struct WorkspaceView {
    telemetry: TelemetryEntity,
    processes_view: Entity<ProcessesView>,
    performance_view: Entity<PerformanceView>,
    services_view: Entity<ServicesView>,
    diagnostics_view: Entity<DiagnosticsView>,
    system_info_view: Entity<SystemInfoView>,

    focus_handle: FocusHandle,
    search_query: String,
    palette_open: bool,
    palette_query: String,
    settings_open: bool,
    update_popover_open: bool,
    tray_caps: TrayCapabilities,

    // Zero-idle 30fps damped sidebar Hardware Pulse animation state
    smoothed_cpu_pct: f32,
    smoothed_mem_ratio: f32,
    smoothed_zram_ratio: f32,
    smoothed_gpu_pct: f32,
    last_sidebar_snapshot_ts: u64,
    sidebar_settling_since: Option<Instant>,
    last_sidebar_frame: Instant,
    sidebar_settle_task: Option<Task<()>>,
}

impl WorkspaceView {
    pub fn new(hub: Arc<AppHub>, tray_caps: TrayCapabilities, cx: &mut Context<Self>) -> Self {
        let telemetry = cx.new(|cx| TelemetryState::new(hub, cx));

        let processes_view = cx.new(|_| ProcessesView::new(telemetry.clone()));
        let performance_view = cx.new(|_| PerformanceView::new(telemetry.clone()));
        let services_view = cx.new(|_| ServicesView::new(telemetry.clone()));
        let diagnostics_view = cx.new(|_| DiagnosticsView::new(telemetry.clone()));
        let system_info_view = cx.new(|_| SystemInfoView::new(telemetry.clone()));

        let init_snap = telemetry.read(cx).latest.clone();
        let mem_total = init_snap.memory.total_bytes.max(1) as f32;
        let init_mem_ratio = (init_snap.memory.used_bytes as f32 / mem_total).clamp(0.0, 1.0);
        let init_zram_compr = init_snap
            .memory
            .zram
            .as_ref()
            .map(|z| z.compr_data_bytes)
            .unwrap_or(0);
        let init_zram_ratio = (init_zram_compr as f32 / mem_total).clamp(0.0, 0.5);
        let init_gpu_pct = init_snap.gpus.first().map(|g| g.busy_pct).unwrap_or(0.0);

        // Observe telemetry ticks so sidebar pulse cards & status bar stay live.
        cx.observe(&telemetry, |_this, _entity, cx| {
            cx.notify();
        })
        .detach();

        Self {
            telemetry,
            processes_view,
            performance_view,
            services_view,
            diagnostics_view,
            system_info_view,
            focus_handle: cx.focus_handle(),
            search_query: String::new(),
            palette_open: false,
            palette_query: String::new(),
            settings_open: false,
            update_popover_open: false,
            tray_caps,
            smoothed_cpu_pct: init_snap.cpu.total_pct,
            smoothed_mem_ratio: init_mem_ratio,
            smoothed_zram_ratio: init_zram_ratio,
            smoothed_gpu_pct: init_gpu_pct,
            last_sidebar_snapshot_ts: init_snap.timestamp_ms,
            sidebar_settling_since: None,
            last_sidebar_frame: Instant::now(),
            sidebar_settle_task: None,
        }
    }

    fn execute_palette_command(&mut self, cmd: PaletteCommand, cx: &mut Context<Self>) {
        self.palette_open = false;
        self.palette_query.clear();

        match cmd {
            PaletteCommand::Navigate(page) => {
                self.telemetry
                    .update(cx, |s, cx| s.set_active_page(page, cx));
            }
            PaletteCommand::ToggleFreeze => {
                self.telemetry.update(cx, |s, cx| s.toggle_freeze(cx));
            }
            PaletteCommand::FilterContainers => {
                self.telemetry
                    .update(cx, |s, cx| s.set_active_page(ActivePage::Processes, cx));
                self.processes_view.update(cx, |v, cx| {
                    v.set_scope(ProcessScopeFilter::SandboxAndContainers, cx);
                });
            }
            PaletteCommand::JumpPortDiagnostics => {
                self.telemetry
                    .update(cx, |s, cx| s.set_active_page(ActivePage::Diagnostics, cx));
            }
            PaletteCommand::ToggleTheme => {
                self.telemetry.update(cx, |s, cx| s.toggle_theme(cx));
            }
            PaletteCommand::CheckForUpdates => {
                self.update_popover_open = true;
                self.settings_open = false;
                self.telemetry
                    .update(cx, |s, cx| s.trigger_update_check(cx));
            }
            PaletteCommand::OpenSettings => {
                self.settings_open = true;
                self.update_popover_open = false;
            }
        }
        cx.notify();
    }

    fn apply_settings_action(&mut self, action: SettingsAction, cx: &mut Context<Self>) {
        self.telemetry.update(cx, |state, cx| match action {
            SettingsAction::SampleIntervalMs(ms) => state.set_sample_interval_ms(ms, cx),
            SettingsAction::ChartRefreshMode(mode) => {
                state.set_chart_refresh_mode(mode, cx);
            }
            SettingsAction::DarkMode(dark) => state.set_dark_mode(dark, cx),
            SettingsAction::CloseToTray(enabled) => state.set_close_to_tray(enabled, cx),
            SettingsAction::McpEnabled(enabled) => state.set_mcp_enabled(enabled, cx),
            SettingsAction::AutoCheckUpdates(enabled) => state.set_auto_check_updates(enabled, cx),
            SettingsAction::UpdateChannel(channel) => state.set_update_channel(channel, cx),
            SettingsAction::CheckUpdatesNow => state.trigger_update_check(cx),
            SettingsAction::InstallUpdateNow => state.trigger_update_install(cx),
            SettingsAction::RelaunchNow => state.relaunch_into_update(cx),
        });
        cx.notify();
    }

    fn apply_update_popover_action(&mut self, action: UpdatePopoverAction, cx: &mut Context<Self>) {
        match action {
            UpdatePopoverAction::CheckNow => {
                self.telemetry
                    .update(cx, |s, cx| s.trigger_update_check(cx));
            }
            UpdatePopoverAction::InstallNow => {
                self.telemetry
                    .update(cx, |s, cx| s.trigger_update_install(cx));
            }
            UpdatePopoverAction::RelaunchNow => {
                self.telemetry
                    .update(cx, |s, cx| s.relaunch_into_update(cx));
            }
            UpdatePopoverAction::OpenSettings => {
                self.update_popover_open = false;
                self.settings_open = true;
            }
        }
        cx.notify();
    }

    fn navigate_to_performance_metric(&mut self, metric: MetricKind, cx: &mut Context<Self>) {
        self.telemetry
            .update(cx, |s, cx| s.set_active_page(ActivePage::Performance, cx));
        self.performance_view
            .update(cx, |v, cx| v.set_metric(metric, cx));
        cx.notify();
    }

    fn sync_search_to_views(&self, cx: &mut Context<Self>) {
        let q = self.search_query.clone();
        self.processes_view
            .update(cx, |v, cx| v.set_search(q.clone(), cx));
        self.services_view
            .update(cx, |v, cx| v.set_search(q.clone(), cx));
        self.diagnostics_view
            .update(cx, |v, cx| v.set_port_filter(q, cx));
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let key = ev.keystroke.key.as_str();
        let ctrl_or_cmd = ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform;

        if ctrl_or_cmd && key.eq_ignore_ascii_case("k") {
            self.palette_open = !self.palette_open;
            self.palette_query.clear();
            if self.palette_open {
                self.settings_open = false;
            }
            cx.notify();
            return;
        }

        if ctrl_or_cmd
            && (key == ","
                || key.eq_ignore_ascii_case("comma")
                || ev.keystroke.key_char.as_deref() == Some(","))
        {
            self.settings_open = !self.settings_open;
            if self.settings_open {
                self.palette_open = false;
                self.palette_query.clear();
                self.update_popover_open = false;
            }
            cx.notify();
            return;
        }

        if ctrl_or_cmd {
            let target_page = match key {
                "1" => Some(ActivePage::Processes),
                "2" => Some(ActivePage::Performance),
                "3" => Some(ActivePage::Services),
                "4" => Some(ActivePage::Diagnostics),
                "5" => Some(ActivePage::SystemInfo),
                _ => None,
            };
            if let Some(page) = target_page {
                self.telemetry
                    .update(cx, |s, cx| s.set_active_page(page, cx));
                cx.notify();
                return;
            }
        }

        if self.update_popover_open && key == "escape" {
            self.update_popover_open = false;
            cx.notify();
            return;
        }

        if self.settings_open {
            if key == "escape" {
                self.settings_open = false;
                cx.notify();
            }
            return;
        }

        if self.palette_open {
            if key == "escape" {
                self.palette_open = false;
                self.palette_query.clear();
                cx.notify();
            } else if key == "backspace" {
                self.palette_query.pop();
                cx.notify();
            } else if let Some(ch) = &ev.keystroke.key_char
                && !ch.chars().all(char::is_control)
            {
                self.palette_query.push_str(ch);
                cx.notify();
            }
            return;
        }

        let search_visible = matches!(
            self.telemetry.read(cx).active_page,
            ActivePage::Processes | ActivePage::Services | ActivePage::Diagnostics
        );

        if key == "space" && self.search_query.is_empty() {
            self.telemetry.update(cx, |s, cx| s.toggle_freeze(cx));
        } else if key == "escape" && !self.search_query.is_empty() {
            self.search_query.clear();
            self.sync_search_to_views(cx);
            cx.notify();
        } else if search_visible && key == "backspace" && !self.search_query.is_empty() {
            self.search_query.pop();
            self.sync_search_to_views(cx);
            cx.notify();
        } else if search_visible
            && !ctrl_or_cmd
            && let Some(ch) = &ev.keystroke.key_char
            && !ch.chars().all(char::is_control)
            && ch != " "
        {
            self.search_query.push_str(ch);
            self.sync_search_to_views(cx);
            cx.notify();
        }
    }

    fn render_sidebar(
        &self,
        vw: f32,
        vh: f32,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let state = self.telemetry.read(cx);
        let active_page = state.active_page;
        let is_dark = state.dark_mode;
        let settings_open = self.settings_open;
        let snapshot = state.latest.clone();
        let static_info = state.hub.static_info().clone();

        let nav_items = [
            (ActivePage::Processes, "◉", "进程管理", "进程"),
            (ActivePage::Performance, "∿", "性能监控", "性能"),
            (ActivePage::Services, "⚙", "服务管理", "服务"),
            (ActivePage::Diagnostics, "⇄", "系统诊断", "诊断"),
            (ActivePage::SystemInfo, "◈", "系统概览", "系统"),
        ];

        // Linux PSI health status
        let max_psi = snapshot
            .psi
            .cpu_some_avg10
            .max(snapshot.psi.mem_some_avg10)
            .max(snapshot.psi.io_some_avg10);
        let (psi_label, psi_fg, psi_bg) = theme.psi_health(max_psi);
        let hover_bg = theme.row_hover;

        // Tier S (vw < 860px): 76px Official MD3 Navigation Rail
        if vw < 860.0 {
            return div().w(px(76.0)).h_full().py(px(10.0)).pl(px(8.0)).child(
                div()
                    .size_full()
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_low)
                    .py(px(12.0))
                    .px(px(6.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    // Top centered Brand Logo (draggable CSD area)
                    .child(
                        div()
                            .id("rail-drag-brand")
                            .w_full()
                            .py(px(2.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .window_control_area(WindowControlArea::Drag)
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.start_window_move();
                            })
                            .child(brand_logo(28.0)),
                    )
                    // 5 Vertical MD3 Rail Items
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.0))
                            .children(nav_items.into_iter().enumerate().map(
                                |(idx, (page, icon, _full_label, short_label))| {
                                    let active = active_page == page;
                                    div()
                                        .id(("rail-nav-item", idx))
                                        .w_full()
                                        .cursor_pointer()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap(px(3.0))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.telemetry
                                                .update(cx, |s, cx| s.set_active_page(page, cx));
                                        }))
                                        .child(
                                            div()
                                                .w(px(56.0))
                                                .h(px(32.0))
                                                .rounded_full()
                                                .bg(if active {
                                                    theme.secondary_container
                                                } else {
                                                    gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
                                                })
                                                .hover(
                                                    move |s| {
                                                        if active { s } else { s.bg(hover_bg) }
                                                    },
                                                )
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(px(14.0))
                                                .text_color(if active {
                                                    theme.on_secondary_container
                                                } else {
                                                    theme.text_secondary
                                                })
                                                .child(icon),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_weight(if active {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(if active {
                                                    theme.text_primary
                                                } else {
                                                    theme.text_secondary
                                                })
                                                .child(short_label),
                                        )
                                },
                            )),
                    )
                    // Bottom compact PSI badge + Theme & Settings icon buttons
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id("rail-psi-chip")
                                    .px(px(6.0))
                                    .py(px(3.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(psi_bg)
                                    .border_1()
                                    .border_color(theme.outline_variant)
                                    .font_family("monospace")
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(psi_fg)
                                    .child(format!("{max_psi:.0}%")),
                            )
                            .child(
                                div()
                                    .id("rail-theme-toggle")
                                    .w(px(32.0))
                                    .h(px(32.0))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(13.0))
                                    .text_color(theme.text_secondary)
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.telemetry.update(cx, |s, cx| s.toggle_theme(cx));
                                    }))
                                    .child(if is_dark { "☀" } else { "☾" }),
                            )
                            .child(
                                div()
                                    .id("rail-settings-btn")
                                    .w(px(32.0))
                                    .h(px(32.0))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .bg(if settings_open {
                                        theme.secondary_container
                                    } else {
                                        gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
                                    })
                                    .text_size(px(13.0))
                                    .text_color(if settings_open {
                                        theme.on_secondary_container
                                    } else {
                                        theme.text_secondary
                                    })
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings_open = !this.settings_open;
                                        if this.settings_open {
                                            this.palette_open = false;
                                            this.palette_query.clear();
                                            this.update_popover_open = false;
                                        }
                                        cx.notify();
                                    }))
                                    .child("⚙"),
                            ),
                    ),
            );
        }

        // Drawer width breakpoints: XL >= 1440 (248px), L >= 1080 (234px), M >= 860 (204px)
        let drawer_w = if vw >= 1440.0 {
            248.0
        } else if vw >= 1080.0 {
            234.0
        } else {
            204.0
        };
        let is_tall = vh >= 820.0;
        let is_short = vh < 660.0;
        let card_py = if is_short { 7.0 } else { 9.0 };
        let card_hover = theme.surface_high;

        // Damped telemetry ratios & compact hardware labels (zero-overflow pure formatters)
        let mem_ratio = self.smoothed_mem_ratio.clamp(0.0, 1.0);
        let zram_ratio = self.smoothed_zram_ratio.clamp(0.0, 0.5);
        let cpu_display_pct = self.smoothed_cpu_pct;
        let gpu_display_pct = self.smoothed_gpu_pct;

        let cpu_badge = format!("CPU · {}", compact_cpu_model(&static_info.cpu_model));
        let cpu_temp = snapshot
            .cpu
            .temp_celsius
            .map(|t| format!(" · {t:.0}°C"))
            .unwrap_or_default();
        let cpu_power = snapshot
            .cpu
            .power_watts
            .map(|w| format!(" · {w:.0}W"))
            .unwrap_or_default();
        let cpu_sub = format!(
            "{}{cpu_temp}{cpu_power}",
            format_freq_mhz(snapshot.cpu.avg_freq_mhz)
        );

        let mem_badge = compact_memory_label(static_info.memory_spec.as_deref());
        let mem_pct = mem_ratio * 100.0;
        let mem_sub_left = format!(
            "{} / {}",
            format_bytes(snapshot.memory.used_bytes),
            format_bytes(snapshot.memory.total_bytes)
        );
        let zram_label = snapshot
            .memory
            .zram
            .as_ref()
            .map(|z| format!("ZRAM {:.1}x", z.compression_ratio()))
            .unwrap_or_default();

        let primary_gpu = snapshot.gpus.first();
        let gpu_badge = primary_gpu
            .map(|g| compact_gpu_model(&g.name))
            .unwrap_or_else(|| "GPU".to_string());
        let gpu_val = primary_gpu
            .map(|_| format_pct(gpu_display_pct))
            .unwrap_or_else(|| "N/A".to_string());
        let gpu_sub = primary_gpu
            .map(|g| {
                if g.vram_total_bytes > 0 {
                    format!(
                        "VRAM {} / {}",
                        format_bytes(g.vram_used_bytes),
                        format_bytes(g.vram_total_bytes)
                    )
                } else {
                    format!("VRAM {}", format_bytes(g.vram_used_bytes))
                }
            })
            .unwrap_or_else(|| "无独立显卡活动".to_string());

        // Tall viewport (vh >= 820px) expands pulse stack with primary Disk & physical Network cards
        let primary_disk = snapshot
            .disks
            .iter()
            .max_by_key(|d| d.read_bps.saturating_add(d.write_bps))
            .or_else(|| snapshot.disks.first());
        let primary_nic = snapshot
            .networks
            .iter()
            .find(|n| !n.is_virtual && n.is_up)
            .or_else(|| snapshot.networks.iter().find(|n| !n.is_virtual))
            .or_else(|| snapshot.networks.first());

        let mut pulse_cards = div()
            .id("sidebar-pulse-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(if is_short { 6.0 } else { 8.0 }))
            // 1. CPU Pulse Card
            .child(
                div()
                    .id("pulse-card-cpu")
                    .px(px(12.0))
                    .py(px(card_py))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .hover(move |s| s.bg(card_hover))
                    .overflow_hidden()
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.navigate_to_performance_metric(MetricKind::Cpu, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(theme.cpu_blue),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .truncate()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_secondary)
                                            .child(SharedString::from(cpu_badge)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family("monospace")
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.cpu_blue)
                                    .child(format_pct(cpu_display_pct)),
                            ),
                    )
                    .child(full_width_bar(
                        cpu_display_pct / 100.0,
                        theme.cpu_blue,
                        theme.surface_highest,
                        3.5,
                    ))
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .truncate()
                            .text_size(px(10.0))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(cpu_sub)),
                    ),
            )
            // 2. Memory + ZRAM Pulse Card
            .child(
                div()
                    .id("pulse-card-memory")
                    .px(px(12.0))
                    .py(px(card_py))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .hover(move |s| s.bg(card_hover))
                    .overflow_hidden()
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.navigate_to_performance_metric(MetricKind::Memory, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(theme.mem_violet),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .truncate()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_secondary)
                                            .child(SharedString::from(mem_badge)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family("monospace")
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.mem_violet)
                                    .child(format_pct(mem_pct)),
                            ),
                    )
                    .child(dual_micro_bar(
                        mem_ratio,
                        zram_ratio,
                        theme.mem_violet,
                        theme.zram_teal,
                        theme.surface_highest,
                        3.5,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .text_size(px(10.0))
                            .text_color(theme.text_muted)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .truncate()
                                    .child(SharedString::from(mem_sub_left)),
                            )
                            .children((!zram_label.is_empty()).then(|| {
                                div()
                                    .flex_shrink_0()
                                    .text_color(theme.zram_teal)
                                    .child(SharedString::from(zram_label))
                            })),
                    ),
            )
            // 3. GPU Pulse Card
            .child(
                div()
                    .id("pulse-card-gpu")
                    .px(px(12.0))
                    .py(px(card_py))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .hover(move |s| s.bg(card_hover))
                    .overflow_hidden()
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.navigate_to_performance_metric(MetricKind::Gpu, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(theme.gpu_emerald),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .truncate()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_secondary)
                                            .child(SharedString::from(gpu_badge)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family("monospace")
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.gpu_emerald)
                                    .child(SharedString::from(gpu_val)),
                            ),
                    )
                    .child(full_width_bar(
                        gpu_display_pct / 100.0,
                        theme.gpu_emerald,
                        theme.surface_highest,
                        3.5,
                    ))
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .truncate()
                            .text_size(px(10.0))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(gpu_sub)),
                    ),
            );

        if is_tall {
            // 4. Primary Disk Pulse Card (Tall >= 820px)
            let (disk_badge, disk_total_str, disk_ratio, disk_sub) = match primary_disk {
                Some(d) => {
                    let prefix = if d.kind.is_empty() { "Disk" } else { &d.kind };
                    let badge = format!("{prefix} · {}", compact_disk_model(&d.model, &d.name));
                    let total_bps = d.read_bps.saturating_add(d.write_bps);
                    let ratio = (d.busy_pct / 100.0).clamp(0.0, 1.0);
                    let sub = format!(
                        "R {} · W {}",
                        format_bps(d.read_bps),
                        format_bps(d.write_bps)
                    );
                    (badge, format_bps(total_bps), ratio, sub)
                }
                None => (
                    "磁盘 I/O".to_string(),
                    "0 B/s".to_string(),
                    0.0,
                    "无活跃物理磁盘".to_string(),
                ),
            };
            pulse_cards = pulse_cards.child(
                div()
                    .id("pulse-card-disk")
                    .px(px(12.0))
                    .py(px(card_py))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .hover(move |s| s.bg(card_hover))
                    .overflow_hidden()
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.navigate_to_performance_metric(MetricKind::Disk, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(theme.disk_amber),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .truncate()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_secondary)
                                            .child(SharedString::from(disk_badge)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family("monospace")
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.disk_amber)
                                    .child(SharedString::from(disk_total_str)),
                            ),
                    )
                    .child(full_width_bar(
                        disk_ratio,
                        theme.disk_amber,
                        theme.surface_highest,
                        3.5,
                    ))
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .truncate()
                            .text_size(px(10.0))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(disk_sub)),
                    ),
            );

            // 5. Primary Physical Network Pulse Card (Tall >= 820px)
            let (net_badge, net_total_str, net_ratio, net_sub) = match primary_nic {
                Some(n) => {
                    let badge = compact_nic_model(n.model.as_deref(), &n.interface);
                    let total_bps = n.rx_bps.saturating_add(n.tx_bps);
                    let cap_bps = n
                        .link_speed_mbps
                        .map(|mbps| (mbps as f32) * 125_000.0)
                        .unwrap_or(125_000_000.0)
                        .max(1_000_000.0);
                    let ratio = (total_bps as f32 / cap_bps).clamp(0.0, 1.0);
                    let sub = format!("↓ {} · ↑ {}", format_bps(n.rx_bps), format_bps(n.tx_bps));
                    (badge, format_bps(total_bps), ratio, sub)
                }
                None => (
                    "网络".to_string(),
                    "0 B/s".to_string(),
                    0.0,
                    "无在线物理网卡".to_string(),
                ),
            };
            pulse_cards = pulse_cards.child(
                div()
                    .id("pulse-card-network")
                    .px(px(12.0))
                    .py(px(card_py))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_container)
                    .hover(move |s| s.bg(card_hover))
                    .overflow_hidden()
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.navigate_to_performance_metric(MetricKind::Network, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(theme.net_cyan),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .truncate()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_secondary)
                                            .child(SharedString::from(net_badge)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family("monospace")
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.net_cyan)
                                    .child(SharedString::from(net_total_str)),
                            ),
                    )
                    .child(full_width_bar(
                        net_ratio,
                        theme.net_cyan,
                        theme.surface_highest,
                        3.5,
                    ))
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .truncate()
                            .text_size(px(10.0))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(net_sub)),
                    ),
            );
        }

        div().w(px(drawer_w)).h_full().p(px(10.0)).child(
            div()
                .size_full()
                .rounded(px(SHAPE_LG))
                .bg(theme.surface_low)
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(if is_short { 8.0 } else { 12.0 }))
                // Top-left Coolview brand + Ctrl+K button (strict Linux CSD — NO macOS traffic lights!)
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id("sidebar-drag-brand")
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .window_control_area(WindowControlArea::Drag)
                                .on_mouse_down(MouseButton::Left, |_, window, _| {
                                    window.start_window_move();
                                })
                                .child(brand_logo(26.0))
                                .child(
                                    div()
                                        .text_size(px(14.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.text_primary)
                                        .truncate()
                                        .child("Coolview"),
                                ),
                        )
                        .child(
                            div()
                                .id("sidebar-ctrl-k")
                                .flex_shrink_0()
                                .px(px(7.0))
                                .py(px(3.0))
                                .rounded(px(SHAPE_XS))
                                .bg(theme.surface_container)
                                .cursor_pointer()
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_secondary)
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.palette_open = true;
                                    this.palette_query.clear();
                                    this.settings_open = false;
                                    cx.notify();
                                }))
                                .child("Ctrl+K"),
                        ),
                )
                // 5 MD3 Navigation Drawer items (40px height full stadium pill when active)
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .children(nav_items.into_iter().enumerate().map(
                            |(idx, (page, icon, label, _short_label))| {
                                let active = active_page == page;
                                div()
                                    .id(("nav-item", idx))
                                    .h(px(40.0))
                                    .px(px(12.0))
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(if active {
                                        theme.secondary_container
                                    } else {
                                        gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
                                    })
                                    .hover(move |s| if active { s } else { s.bg(hover_bg) })
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(10.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.telemetry
                                            .update(cx, |s, cx| s.set_active_page(page, cx));
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .text_color(if active {
                                                theme.on_secondary_container
                                            } else {
                                                theme.text_muted
                                            })
                                            .child(icon),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(13.0))
                                            .font_weight(if active {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if active {
                                                theme.on_secondary_container
                                            } else {
                                                theme.text_secondary
                                            })
                                            .child(label),
                                    )
                            },
                        )),
                )
                // Hardware Pulse Cards (3 core cards on Normal/Short, 5 cards on Tall >= 820px)
                .child(pulse_cards)
                // Bottom Linux PSI Health Assist Chip (strictly SHAPE_SM = 8px, zero idle GPU wakeups)
                .child(
                    div()
                        .id("sidebar-psi-health-pill")
                        .flex_shrink_0()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(SHAPE_SM))
                        .bg(psi_bg)
                        .border_1()
                        .border_color(theme.outline_variant)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(psi_fg)
                                .child(format!("PSI · {psi_label}")),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family("monospace")
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(psi_fg)
                                .child(format!("{max_psi:.1}%")),
                        ),
                ),
        )
    }

    fn render_header(
        &self,
        vw: f32,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let state = self.telemetry.read(cx);
        let is_frozen = state.is_frozen;
        let is_dark = state.dark_mode;
        let active_page = state.active_page;
        let settings_open = self.settings_open;
        let update_popover_open = self.update_popover_open;
        let update_status = state.update_status.clone();
        let is_rail = vw < 860.0;

        let page_title = match active_page {
            ActivePage::Processes => "进程管理",
            ActivePage::Performance => "性能监控",
            ActivePage::Services => "服务管理",
            ActivePage::Diagnostics => "系统诊断",
            ActivePage::SystemInfo => "系统概览",
        };

        let show_search = matches!(
            active_page,
            ActivePage::Processes | ActivePage::Services | ActivePage::Diagnostics
        );
        let search_w = if vw >= 1440.0 {
            280.0
        } else if vw >= 1080.0 {
            230.0
        } else if vw >= 860.0 {
            155.0
        } else {
            130.0
        };
        let search_placeholder = match active_page {
            ActivePage::Services => "搜索服务名或自启项…",
            ActivePage::Diagnostics => "筛选端口或地址 (:5432)…",
            _ => "搜索进程、容器或 :端口…",
        };
        let search_display = if self.search_query.is_empty() {
            search_placeholder.to_string()
        } else {
            self.search_query.clone()
        };

        let hover_bg = theme.row_hover;
        let danger_bg = theme.err_container;
        let danger_fg = theme.danger;

        div()
            .h(px(48.0))
            .px(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            // Contextual Title + Draggable CSD Header Bar Area
            .child(
                div()
                    .id("header-drag-region")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |_, window, _| {
                        window.start_window_move();
                    })
                    .child(
                        div()
                            .text_size(px(16.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .truncate()
                            .child(page_title),
                    ),
            )
            // Right toolbar: Contextual MD3 Search + Update Pill + LIVE/已暂停 + Theme/Settings + Linux CSD Controls
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    // Contextual MD3 Full-Pill Search Bar (hidden on Performance & SystemInfo)
                    .children(show_search.then(|| {
                        let has_query = !self.search_query.is_empty();
                        div()
                            .w(px(search_w))
                            .px(px(12.0))
                            .py(px(6.0))
                            .rounded_full()
                            .bg(theme.surface_high)
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.0))
                                    .text_color(if has_query {
                                        theme.text_primary
                                    } else {
                                        theme.text_muted
                                    })
                                    .truncate()
                                    .child(SharedString::from(search_display)),
                            )
                            .children(has_query.then(|| {
                                div()
                                    .id("header-search-clear")
                                    .flex_shrink_0()
                                    .w(px(16.0))
                                    .h(px(16.0))
                                    .rounded_full()
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(10.0))
                                    .text_color(theme.text_muted)
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.search_query.clear();
                                        this.sync_search_to_views(cx);
                                        cx.notify();
                                    }))
                                    .child("✕")
                            }))
                    }))
                    // Optional Auto-Update Notification Pill (MD3 Full Pill)
                    .children({
                        let pill_meta = match &update_status {
                            UpdateStatus::Available(c) => Some((
                                format!("↑ 新版本 {}", c.version_label),
                                theme.on_primary_container,
                                theme.primary_container,
                            )),
                            UpdateStatus::Downloading { .. }
                            | UpdateStatus::Verifying { .. }
                            | UpdateStatus::InstallingPackage { .. }
                            | UpdateStatus::Checking => Some((
                                "⟳ 更新中…".to_string(),
                                theme.on_primary_container,
                                theme.primary_container,
                            )),
                            UpdateStatus::ReadyToRestart { .. } => Some((
                                "✓ 重启生效".to_string(),
                                theme.status_healthy,
                                theme.status_healthy_bg,
                            )),
                            UpdateStatus::ManualUpdateRequired { candidate, .. } => Some((
                                format!("↑ {}", candidate.version_label),
                                theme.on_primary_container,
                                theme.primary_container,
                            )),
                            UpdateStatus::Failed { .. } if update_popover_open => Some((
                                "⚠ 更新异常".to_string(),
                                theme.status_warning,
                                theme.status_warning_bg,
                            )),
                            _ if update_popover_open => Some((
                                "↑ 更新中心".to_string(),
                                theme.on_primary_container,
                                theme.primary_container,
                            )),
                            _ => None,
                        };

                        pill_meta.map(|(label, fg, bg)| {
                            div()
                                .id("header-update-pill")
                                .px(px(11.0))
                                .py(px(5.0))
                                .rounded_full()
                                .cursor_pointer()
                                .bg(bg)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(fg)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.update_popover_open = !this.update_popover_open;
                                    if this.update_popover_open {
                                        this.settings_open = false;
                                        this.palette_open = false;
                                    }
                                    cx.notify();
                                }))
                                .child(SharedString::from(label))
                        })
                    })
                    // LIVE / 已暂停 MD3 Full-Pill toggle button (zero idle GPU wakeups)
                    .child(
                        div()
                            .id("header-freeze-pill")
                            .px(px(if is_rail { 9.0 } else { 11.0 }))
                            .py(px(5.0))
                            .rounded_full()
                            .cursor_pointer()
                            .bg(if is_frozen {
                                theme.status_warning_bg
                            } else {
                                theme.status_healthy_bg
                            })
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(if is_frozen {
                                theme.status_warning
                            } else {
                                theme.status_healthy
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.telemetry.update(cx, |s, cx| s.toggle_freeze(cx));
                            }))
                            .child(if is_frozen { "⏸" } else { "●" })
                            .children((!is_rail).then_some(if is_frozen {
                                "已暂停"
                            } else {
                                "LIVE"
                            })),
                    )
                    // Theme toggle & Settings (shown in header when in Drawer mode; moved to Rail bottom in S mode)
                    .children((!is_rail).then(|| {
                        div()
                            .id("header-theme-toggle")
                            .w(px(30.0))
                            .h(px(30.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(13.0))
                            .text_color(theme.text_secondary)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.telemetry.update(cx, |s, cx| s.toggle_theme(cx));
                            }))
                            .child(if is_dark { "☀" } else { "☾" })
                    }))
                    .children((!is_rail).then(|| {
                        div()
                            .id("header-settings-btn")
                            .w(px(30.0))
                            .h(px(30.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .bg(if settings_open {
                                theme.secondary_container
                            } else {
                                gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
                            })
                            .text_size(px(13.0))
                            .text_color(if settings_open {
                                theme.on_secondary_container
                            } else {
                                theme.text_secondary
                            })
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_open = !this.settings_open;
                                if this.settings_open {
                                    this.palette_open = false;
                                    this.palette_query.clear();
                                    this.update_popover_open = false;
                                }
                                cx.notify();
                            }))
                            .child("⚙")
                    }))
                    // Top-Right Linux Modern CSD Window Controls ONLY (Minimize ─, Maximize □, Close ✕)
                    .child(
                        div()
                            .pl(px(2.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .id("csd-minimize")
                                    .w(px(30.0))
                                    .h(px(30.0))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_secondary)
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(|_, window, _| {
                                        window.minimize_window();
                                    })
                                    .child("─"),
                            )
                            .child(
                                div()
                                    .id("csd-maximize")
                                    .w(px(30.0))
                                    .h(px(30.0))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_secondary)
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(|_, window, _| {
                                        window.zoom_window();
                                    })
                                    .child("□"),
                            )
                            .child(
                                div()
                                    .id("csd-close")
                                    .w(px(30.0))
                                    .h(px(30.0))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_secondary)
                                    .hover(move |s| s.bg(danger_bg).text_color(danger_fg))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let close_to_tray =
                                            this.telemetry.read(cx).hub.settings().close_to_tray;
                                        if this.tray_caps.can_close_to_tray(close_to_tray) {
                                            window.minimize_window();
                                        } else {
                                            window.remove_window();
                                        }
                                    }))
                                    .child("✕"),
                            ),
                    ),
            )
    }

    fn render_status_bar(&self, theme: &ThemePalette, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.telemetry.read(cx);
        let snapshot = &state.latest;
        let total_procs = snapshot.processes.len();
        let container_count = snapshot
            .processes
            .iter()
            .filter(|p| p.origin.is_sandbox_or_container())
            .count();
        let uptime_str = format_uptime(snapshot.uptime_secs);
        let tray_label = if self.tray_caps.status_notifier_available {
            "托盘就绪"
        } else {
            "直退模式 (无托盘宿主)"
        };
        let status_note = state
            .status_message
            .clone()
            .unwrap_or_else(|| format!("Coolview · {tray_label}"));

        div()
            .h(px(26.0))
            .px(px(6.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .text_size(px(11.0))
            .text_color(theme.text_muted)
            .child(format!(
                "进程数: {total_procs} · Flatpak/容器: {container_count} · 运行时间: {uptime_str}"
            ))
            .child(SharedString::from(status_note))
    }
}

impl Focusable for WorkspaceView {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let dt_secs = now
            .saturating_duration_since(self.last_sidebar_frame)
            .as_secs_f32()
            .clamp(0.0, 0.25);
        self.last_sidebar_frame = now;

        let window_active = window.is_window_active();
        let (
            dark_mode,
            active_page,
            effective_frozen,
            on_ac_power,
            refresh_mode,
            snap_ts,
            target_cpu,
            target_mem_ratio,
            target_zram_ratio,
            target_gpu,
        ) = {
            let state = self.telemetry.read(cx);
            let snap = &state.latest;
            let mem_total = snap.memory.total_bytes.max(1) as f32;
            let mem_r = (snap.memory.used_bytes as f32 / mem_total).clamp(0.0, 1.0);
            let zram_c = snap
                .memory
                .zram
                .as_ref()
                .map(|z| z.compr_data_bytes)
                .unwrap_or(0);
            let zram_r = (zram_c as f32 / mem_total).clamp(0.0, 0.5);
            let gpu_p = snap.gpus.first().map(|g| g.busy_pct).unwrap_or(0.0);
            let on_ac = snap.battery.as_ref().map(|b| b.on_ac_power).unwrap_or(true);
            (
                state.dark_mode,
                state.active_page,
                state.effective_frozen(),
                on_ac,
                state.hub.settings().chart_refresh_mode,
                snap.timestamp_ms,
                snap.cpu.total_pct,
                mem_r,
                zram_r,
                gpu_p,
            )
        };

        let allow_sidebar_damping = window_active
            && !effective_frozen
            && on_ac_power
            && refresh_mode != ChartRefreshMode::Eco1Hz;

        if snap_ts != self.last_sidebar_snapshot_ts {
            self.last_sidebar_snapshot_ts = snap_ts;
            let delta_exceeds_deadband = (target_cpu - self.smoothed_cpu_pct).abs() >= 2.0
                || (target_gpu - self.smoothed_gpu_pct).abs() >= 2.0
                || (target_mem_ratio - self.smoothed_mem_ratio).abs() >= 0.015
                || (target_zram_ratio - self.smoothed_zram_ratio).abs() >= 0.015;
            if allow_sidebar_damping && delta_exceeds_deadband {
                self.sidebar_settling_since = Some(now);
                self.sidebar_settle_task = Some(cx.spawn(async move |this, cx| {
                    for _ in 0..6 {
                        cx.background_executor()
                            .timer(Duration::from_millis(33))
                            .await;
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            break;
                        }
                    }
                }));
            } else {
                self.sidebar_settling_since = None;
                self.sidebar_settle_task = None;
            }
        }

        let sidebar_settling = allow_sidebar_damping
            && self
                .sidebar_settling_since
                .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(220));

        if sidebar_settling {
            let tau = 0.085;
            self.smoothed_cpu_pct = exp_smooth(self.smoothed_cpu_pct, target_cpu, dt_secs, tau);
            self.smoothed_mem_ratio =
                exp_smooth(self.smoothed_mem_ratio, target_mem_ratio, dt_secs, tau);
            self.smoothed_zram_ratio =
                exp_smooth(self.smoothed_zram_ratio, target_zram_ratio, dt_secs, tau);
            self.smoothed_gpu_pct = exp_smooth(self.smoothed_gpu_pct, target_gpu, dt_secs, tau);
        } else {
            self.smoothed_cpu_pct = target_cpu;
            self.smoothed_mem_ratio = target_mem_ratio;
            self.smoothed_zram_ratio = target_zram_ratio;
            self.smoothed_gpu_pct = target_gpu;
            self.sidebar_settling_since = None;
            self.sidebar_settle_task = None;
        }

        let theme = ThemePalette::from_dark(dark_mode);
        let radii = gpui_kit::component::window_corner_radii(window, cx);
        let viewport = window.viewport_size();
        let vw = f32::from(viewport.width);
        let vh = f32::from(viewport.height);

        let page_body = match active_page {
            ActivePage::Processes => div().size_full().child(self.processes_view.clone()),
            ActivePage::Performance => div().size_full().child(self.performance_view.clone()),
            ActivePage::Services => div().size_full().child(self.services_view.clone()),
            ActivePage::Diagnostics => div().size_full().child(self.diagnostics_view.clone()),
            ActivePage::SystemInfo => div().size_full().child(self.system_info_view.clone()),
        };

        let mut root = div()
            .id("coolview-workspace-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .overflow_hidden()
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .bg(theme.window_bg)
            .text_color(theme.text_primary)
            .flex()
            .flex_row()
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(self.render_sidebar(vw, vh, &theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .py(px(10.0))
                    .pl(px(if vw < 860.0 { 8.0 } else { 0.0 }))
                    .pr(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(self.render_header(vw, &theme, cx))
                    .child(div().flex_1().min_h_0().child(page_body))
                    .child(self.render_status_bar(&theme, cx)),
            );

        if self.update_popover_open {
            let (build_info, install_kind, channel, update_status) = {
                let s = self.telemetry.read(cx);
                (
                    s.hub.build_info(),
                    s.hub.install_kind().clone(),
                    s.hub.settings().update_channel,
                    s.update_status.clone(),
                )
            };
            let entity_close = cx.entity().downgrade();
            let entity_action = cx.entity().downgrade();
            root = root.child(render_update_popover(
                build_info,
                &install_kind,
                channel,
                &update_status,
                vw,
                vh,
                &theme,
                move |_window, cx| {
                    let _ = entity_close.update(cx, |this, cx| {
                        this.update_popover_open = false;
                        cx.notify();
                    });
                },
                move |action, _window, cx| {
                    let _ = entity_action.update(cx, |this, cx| {
                        this.apply_update_popover_action(action, cx);
                    });
                },
            ));
        }

        if self.palette_open {
            let entity_close = cx.entity().downgrade();
            let entity_select = cx.entity().downgrade();
            root = root.child(render_command_palette(
                &self.palette_query,
                vw,
                vh,
                &theme,
                move |_window, cx| {
                    let _ = entity_close.update(cx, |this, cx| {
                        this.palette_open = false;
                        this.palette_query.clear();
                        cx.notify();
                    });
                },
                move |cmd, _window, cx| {
                    let _ = entity_select.update(cx, |this, cx| {
                        this.execute_palette_command(cmd, cx);
                    });
                },
            ));
        }

        if self.settings_open {
            let (current_settings, build_info, install_kind, update_status) = {
                let s = self.telemetry.read(cx);
                (
                    s.hub.settings(),
                    s.hub.build_info(),
                    s.hub.install_kind().clone(),
                    s.update_status.clone(),
                )
            };
            let entity_close = cx.entity().downgrade();
            let entity_action = cx.entity().downgrade();
            root = root.child(render_settings_modal(
                &current_settings,
                build_info,
                &install_kind,
                &update_status,
                self.tray_caps,
                vw,
                vh,
                &theme,
                move |_window, cx| {
                    let _ = entity_close.update(cx, |this, cx| {
                        this.settings_open = false;
                        cx.notify();
                    });
                },
                move |action, _window, cx| {
                    let _ = entity_action.update(cx, |this, cx| {
                        this.apply_settings_action(action, cx);
                    });
                },
            ));
        }

        root
    }
}
