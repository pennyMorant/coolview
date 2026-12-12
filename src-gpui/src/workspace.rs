use std::sync::Arc;

use coolview_app::{ActivePage, AppHub};
use coolview_view_logic::{
    ProcessScopeFilter, format_bytes, format_freq_mhz, format_pct, format_uptime,
};
use gpui_kit::{
    AppContext, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowControlArea, div, px,
};

use crate::command_palette::{PaletteCommand, render_command_palette};
use crate::settings_modal::{SettingsAction, render_settings_modal};
use crate::state::{TelemetryEntity, TelemetryState};
use crate::theme::ThemePalette;
use crate::tray::TrayCapabilities;
use crate::views::{
    diagnostics::DiagnosticsView, performance::PerformanceView, processes::ProcessesView,
    services::ServicesView,
};
use crate::widgets::brand_logo::brand_logo;
use crate::widgets::micro_bar::dual_micro_bar;
use crate::widgets::mini_sparkline::mini_sparkline;

/// Root desktop workspace shell implementing Coolview's finalized Linux Native CSD design:
/// - Inset translucent sidebar with 4 navigation items, Hardware Pulse Cards & PSI pill
/// - Top-right Linux modern CSD window controls (Minimize `─`, Maximize `□`, Close `✕`)
/// - Contextual header with Spotlight search & `LIVE / FROZEN` toggle pill
/// - `Ctrl+K` Command Palette glass overlay
pub struct WorkspaceView {
    telemetry: TelemetryEntity,
    processes_view: Entity<ProcessesView>,
    performance_view: Entity<PerformanceView>,
    services_view: Entity<ServicesView>,
    diagnostics_view: Entity<DiagnosticsView>,

    focus_handle: FocusHandle,
    search_query: String,
    palette_open: bool,
    palette_query: String,
    settings_open: bool,
    tray_caps: TrayCapabilities,
}

impl WorkspaceView {
    pub fn new(hub: Arc<AppHub>, tray_caps: TrayCapabilities, cx: &mut Context<Self>) -> Self {
        let telemetry = cx.new(|cx| TelemetryState::new(hub, cx));

        let processes_view = cx.new(|_| ProcessesView::new(telemetry.clone()));
        let performance_view = cx.new(|_| PerformanceView::new(telemetry.clone()));
        let services_view = cx.new(|_| ServicesView::new(telemetry.clone()));
        let diagnostics_view = cx.new(|_| DiagnosticsView::new(telemetry.clone()));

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
            focus_handle: cx.focus_handle(),
            search_query: String::new(),
            palette_open: false,
            palette_query: String::new(),
            settings_open: false,
            tray_caps,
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
            PaletteCommand::OpenSettings => {
                self.settings_open = true;
            }
        }
        cx.notify();
    }

    fn apply_settings_action(&mut self, action: SettingsAction, cx: &mut Context<Self>) {
        self.telemetry.update(cx, |state, cx| match action {
            SettingsAction::SampleIntervalMs(ms) => state.set_sample_interval_ms(ms, cx),
            SettingsAction::AdaptiveHighRefresh(enabled) => {
                state.set_adaptive_high_refresh(enabled, cx);
            }
            SettingsAction::DarkMode(dark) => state.set_dark_mode(dark, cx),
            SettingsAction::CloseToTray(enabled) => state.set_close_to_tray(enabled, cx),
            SettingsAction::McpEnabled(enabled) => state.set_mcp_enabled(enabled, cx),
        });
        cx.notify();
    }

    fn sync_search_to_views(&self, cx: &mut Context<Self>) {
        let q = self.search_query.clone();
        self.processes_view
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
            }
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

        if key == "space" && self.search_query.is_empty() {
            self.telemetry.update(cx, |s, cx| s.toggle_freeze(cx));
        } else if key == "escape" && !self.search_query.is_empty() {
            self.search_query.clear();
            self.sync_search_to_views(cx);
            cx.notify();
        } else if key == "backspace" && !self.search_query.is_empty() {
            self.search_query.pop();
            self.sync_search_to_views(cx);
            cx.notify();
        } else if !ctrl_or_cmd
            && let Some(ch) = &ev.keystroke.key_char
            && !ch.chars().all(char::is_control)
            && ch != " "
        {
            self.search_query.push_str(ch);
            self.sync_search_to_views(cx);
            cx.notify();
        }
    }

    fn render_sidebar(&self, theme: &ThemePalette, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.telemetry.read(cx);
        let active_page = state.active_page;
        let snapshot = state.latest.clone();
        let cpu_spark = state.recent_cpu_sparkline(30);

        let nav_items = [
            (ActivePage::Processes, "◉", "应用与进程"),
            (ActivePage::Performance, "∿", "性能与时间轴"),
            (ActivePage::Services, "⚙", "服务与容器"),
            (ActivePage::Diagnostics, "⇄", "网络与文件锁"),
        ];

        // Memory + ZRAM bar ratios
        let mem_total = snapshot.memory.total_bytes.max(1) as f32;
        let mem_ratio = (snapshot.memory.used_bytes as f32 / mem_total).clamp(0.0, 1.0);
        let zram_compr = snapshot
            .memory
            .zram
            .as_ref()
            .map(|z| z.compr_data_bytes)
            .unwrap_or(0);
        let zram_ratio = (zram_compr as f32 / mem_total).clamp(0.0, 0.5);
        let zram_label = snapshot
            .memory
            .zram
            .as_ref()
            .map(|z| format!("ZRAM {:.1}x", z.compression_ratio()))
            .unwrap_or_else(|| "ZRAM 离线".into());

        // CPU telemetry subtitle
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

        // Linux PSI health pill
        let max_psi = snapshot
            .psi
            .cpu_some_avg10
            .max(snapshot.psi.mem_some_avg10)
            .max(snapshot.psi.io_some_avg10);
        let (psi_label, psi_fg, psi_bg) = theme.psi_health(max_psi);

        div().w(px(252.0)).h_full().p(px(10.0)).child(
            div()
                .size_full()
                .rounded(px(16.0))
                .bg(theme.sidebar_bg)
                .border_1()
                .border_color(theme.border_subtle)
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                // Top-left Coolview brand + Ctrl+K button (NO macOS traffic lights!)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .id("sidebar-drag-brand")
                                .flex_1()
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
                                        .child("Coolview"),
                                ),
                        )
                        .child(
                            div()
                                .id("sidebar-ctrl-k")
                                .px(px(7.0))
                                .py(px(3.0))
                                .rounded(px(6.0))
                                .bg(theme.pill_track_bg)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .cursor_pointer()
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_secondary)
                                .hover(|s| s.bg(theme.row_hover))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.palette_open = true;
                                    this.palette_query.clear();
                                    this.settings_open = false;
                                    cx.notify();
                                }))
                                .child("Ctrl+K"),
                        ),
                )
                // 4 Navigation items
                .child(
                    div().flex().flex_col().gap(px(3.0)).children(
                        nav_items
                            .into_iter()
                            .enumerate()
                            .map(|(idx, (page, icon, label))| {
                                let active = active_page == page;
                                let hover_bg = theme.row_hover;
                                div()
                                    .id(("nav-item", idx))
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .rounded(px(9.0))
                                    .cursor_pointer()
                                    .bg(if active {
                                        theme.row_selected
                                    } else {
                                        gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
                                    })
                                    .border_1()
                                    .border_color(if active {
                                        theme.row_selected_border
                                    } else {
                                        gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
                                    })
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(9.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.telemetry
                                            .update(cx, |s, cx| s.set_active_page(page, cx));
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(if active {
                                                theme.accent
                                            } else {
                                                theme.text_muted
                                            })
                                            .child(icon),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.0))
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
                                            .child(label),
                                    )
                            }),
                    ),
                )
                // Hardware Pulse Cards
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        // CPU Pulse Card
                        .child(
                            div()
                                .p(px(10.0))
                                .rounded(px(11.0))
                                .bg(theme.surface_bg)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .justify_between()
                                        .items_center()
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_secondary)
                                                .child("CPU"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(theme.cpu_blue)
                                                .child(format_pct(snapshot.cpu.total_pct)),
                                        ),
                                )
                                .child(mini_sparkline(
                                    cpu_spark,
                                    100.0,
                                    theme.cpu_blue,
                                    theme.cpu_blue_fill,
                                    34.0,
                                ))
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme.text_muted)
                                        .child(format!(
                                            "{}{cpu_temp}{cpu_power}",
                                            format_freq_mhz(snapshot.cpu.avg_freq_mhz)
                                        )),
                                ),
                        )
                        // Memory + ZRAM Pulse Card
                        .child(
                            div()
                                .p(px(10.0))
                                .rounded(px(11.0))
                                .bg(theme.surface_bg)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_secondary)
                                                .child("内存 + ZRAM"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.mem_violet)
                                                .child(format_bytes(snapshot.memory.used_bytes)),
                                        ),
                                )
                                .child(dual_micro_bar(
                                    mem_ratio,
                                    zram_ratio,
                                    theme.mem_violet,
                                    theme.zram_teal,
                                    theme.pill_track_bg,
                                    6.0,
                                ))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .justify_between()
                                        .text_size(px(10.0))
                                        .text_color(theme.text_muted)
                                        .child(format!(
                                            "总计 {}",
                                            format_bytes(snapshot.memory.total_bytes)
                                        ))
                                        .child(zram_label),
                                ),
                        )
                        // GPU Pulse Card
                        .child(
                            div()
                                .p(px(10.0))
                                .rounded(px(11.0))
                                .bg(theme.surface_bg)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_secondary)
                                                .child("GPU"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(theme.gpu_emerald)
                                                .child(
                                                    snapshot
                                                        .gpus
                                                        .first()
                                                        .map(|g| format_pct(g.busy_pct))
                                                        .unwrap_or_else(|| "N/A".into()),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme.text_muted)
                                        .truncate()
                                        .child(
                                            snapshot
                                                .gpus
                                                .first()
                                                .map(|g| {
                                                    format!(
                                                        "{} · {}",
                                                        g.name,
                                                        format_bytes(g.vram_used_bytes)
                                                    )
                                                })
                                                .unwrap_or_else(|| "无独立显卡活动".into()),
                                        ),
                                ),
                        ),
                )
                // Bottom Linux PSI Health Pill
                .child(
                    div()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(10.0))
                        .bg(psi_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(psi_fg)
                                .child(format!("PSI · {psi_label}")),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(psi_fg)
                                .child(format!("{max_psi:.1}%")),
                        ),
                ),
        )
    }

    fn render_header(&self, theme: &ThemePalette, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.telemetry.read(cx);
        let is_frozen = state.is_frozen;
        let is_dark = state.dark_mode;
        let settings_open = self.settings_open;
        let page_title = match state.active_page {
            ActivePage::Processes => "应用与进程",
            ActivePage::Performance => "性能与时间轴",
            ActivePage::Services => "服务与容器",
            ActivePage::Diagnostics => "网络与文件锁",
        };

        let search_display = if self.search_query.is_empty() {
            "搜索进程、容器或 :端口…".to_string()
        } else {
            self.search_query.clone()
        };

        let hover_bg = theme.row_hover;
        let danger_bg = theme.danger_soft;
        let danger_fg = theme.danger;

        div()
            .h(px(48.0))
            .px(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            // Contextual Title + Draggable CSD Header Bar Area
            .child(
                div()
                    .id("header-drag-region")
                    .flex_1()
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
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(page_title),
                    ),
            )
            // Right toolbar: Spotlight Search + LIVE/FROZEN pill + Theme + Linux CSD Window Controls
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    // Spotlight-style search box
                    .child(
                        div()
                            .w(px(230.0))
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded_full()
                            .bg(theme.input_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(if self.search_query.is_empty() {
                                        theme.text_muted
                                    } else {
                                        theme.text_primary
                                    })
                                    .truncate()
                                    .child(SharedString::from(search_display)),
                            ),
                    )
                    // LIVE / FROZEN dynamic pill
                    .child(
                        div()
                            .id("header-freeze-pill")
                            .px(px(11.0))
                            .py(px(5.0))
                            .rounded_full()
                            .cursor_pointer()
                            .bg(if is_frozen {
                                theme.status_warning_bg
                            } else {
                                theme.status_healthy_bg
                            })
                            .border_1()
                            .border_color(if is_frozen {
                                theme.status_warning
                            } else {
                                theme.status_healthy
                            })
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
                            .child(if is_frozen { "⏸ FROZEN" } else { "● LIVE" }),
                    )
                    // Theme toggle
                    .child(
                        div()
                            .id("header-theme-toggle")
                            .w(px(28.0))
                            .h(px(28.0))
                            .rounded(px(8.0))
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
                    // Settings / Preferences button (Ctrl+,)
                    .child(
                        div()
                            .id("header-settings-btn")
                            .w(px(28.0))
                            .h(px(28.0))
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .bg(if settings_open {
                                theme.row_selected
                            } else {
                                gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
                            })
                            .text_size(px(13.0))
                            .text_color(if settings_open {
                                theme.accent
                            } else {
                                theme.text_secondary
                            })
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_open = !this.settings_open;
                                if this.settings_open {
                                    this.palette_open = false;
                                    this.palette_query.clear();
                                }
                                cx.notify();
                            }))
                            .child("⚙"),
                    )
                    // Top-Right Linux Modern CSD Window Controls (Minimize ─, Maximize □, Close ✕)
                    .child(
                        div()
                            .pl(px(4.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .id("csd-minimize")
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .rounded(px(8.0))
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
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .rounded(px(8.0))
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
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .rounded(px(8.0))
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
        let state = self.telemetry.read(cx);
        let theme = ThemePalette::from_dark(state.dark_mode);
        let active_page = state.active_page;
        let radii = gpui_kit::component::window_corner_radii(window, cx);

        let page_body = match active_page {
            ActivePage::Processes => div().size_full().child(self.processes_view.clone()),
            ActivePage::Performance => div().size_full().child(self.performance_view.clone()),
            ActivePage::Services => div().size_full().child(self.services_view.clone()),
            ActivePage::Diagnostics => div().size_full().child(self.diagnostics_view.clone()),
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
            .child(self.render_sidebar(&theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .py(px(10.0))
                    .pr(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(self.render_header(&theme, cx))
                    .child(div().flex_1().min_h_0().child(page_body))
                    .child(self.render_status_bar(&theme, cx)),
            );

        if self.palette_open {
            let entity_close = cx.entity().downgrade();
            let entity_select = cx.entity().downgrade();
            root = root.child(render_command_palette(
                &self.palette_query,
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
            let current_settings = self.telemetry.read(cx).hub.settings();
            let entity_close = cx.entity().downgrade();
            let entity_action = cx.entity().downgrade();
            root = root.child(render_settings_modal(
                &current_settings,
                self.tray_caps,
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
