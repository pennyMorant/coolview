use std::sync::Arc;

use coolview_app::{ActivePage, AppHub, AppLanguage, UpdateStatus};
use coolview_view_logic::{MetricKind, ProcessScopeFilter};
use gpui_kit::{
    AppContext, Context, Entity, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, WindowControlArea,
    assets::IconName,
    component::input::{Input, InputEvent, InputState},
    div, px,
};

use crate::command_palette::{PaletteCommand, default_palette_items, render_command_palette};
use crate::i18n::t;
use crate::state::{TelemetryEntity, TelemetryState};
use crate::theme::{
    SHAPE_LG, SHAPE_SHEET, SHAPE_SM, SHAPE_XS, ThemePalette, mono_font_family, ui_font_family,
};
use crate::tray::TrayCapabilities;
use crate::update_popover::{UpdatePopoverAction, render_update_popover};
use crate::views::{
    SystemInfoView, apps::AppsView, diagnostics::DiagnosticsView, performance::PerformanceView,
    processes::ProcessesView, services::ServicesView, settings::SettingsView,
};
use crate::widgets::brand_logo::brand_logo;

/// Format sampling interval in milliseconds as a concise human label (`1s`, `0.5s`, `2s`).
fn format_sample_pace(ms: u64) -> String {
    match ms {
        250 => "0.25s".to_string(),
        500 => "0.5s".to_string(),
        1000 => "1s".to_string(),
        2000 => "2s".to_string(),
        3000 => "3s".to_string(),
        5000 => "5s".to_string(),
        10_000 => "10s".to_string(),
        other if (other / 1000) * 1000 == other => format!("{}s", other / 1000),
        other => format!("{:.1}s", other as f32 / 1000.0),
    }
}

/// Root desktop workspace shell implementing Coolview's Original "Lumen Deck / 光幕舱" design:
/// - Outer architectural shell (`theme.shell_bg`) with flush `42px` frameless window topbar
/// - Left Inset Control Spine (`216px` expanded, collapsible to `68px` Icon Spine via user toggle
///   or auto-collapse when `vw < 900px`) with MD3 full-stadium nav pills and Live Health Pulse capsule
/// - Right Recessed Elevated Main Stage Sheet (`theme.stage_bg`, `SHAPE_SHEET = 18px`)
pub struct WorkspaceView {
    telemetry: TelemetryEntity,
    processes_view: Entity<ProcessesView>,
    performance_view: Entity<PerformanceView>,
    apps_view: Entity<AppsView>,
    services_view: Entity<ServicesView>,
    diagnostics_view: Entity<DiagnosticsView>,
    system_info_view: Entity<SystemInfoView>,
    settings_view: Entity<SettingsView>,

    focus_handle: FocusHandle,
    spine_collapsed: bool,
    search_input: Entity<InputState>,
    search_query: String,
    search_focused: bool,
    last_search_placeholder: &'static str,
    palette_input: Entity<InputState>,
    palette_open: bool,
    palette_query: String,
    update_popover_open: bool,
    tray_caps: TrayCapabilities,
    _subscriptions: Vec<Subscription>,
}

impl WorkspaceView {
    pub fn new(
        hub: Arc<AppHub>,
        tray_caps: TrayCapabilities,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let telemetry = cx.new(|cx| TelemetryState::new(hub, cx));
        let lang = telemetry.read(cx).resolved_language;

        let processes_view = cx.new(|_| ProcessesView::new(telemetry.clone()));
        let performance_view = cx.new(|_| PerformanceView::new(telemetry.clone()));
        let apps_view = cx.new(|_| AppsView::new(telemetry.clone()));
        let services_view = cx.new(|_| ServicesView::new(telemetry.clone()));
        let diagnostics_view = cx.new(|_| DiagnosticsView::new(telemetry.clone()));
        let system_info_view = cx.new(|_| SystemInfoView::new(telemetry.clone()));
        let settings_view =
            cx.new(|cx| SettingsView::new(telemetry.clone(), tray_caps, window, cx));

        let initial_placeholder = Self::search_placeholder(ActivePage::Processes, lang);
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(initial_placeholder));
        let palette_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(
                lang,
                "输入命令、页面名称或端口号（如 :5432）…",
                "Type a command, page, or port (:5432)…",
            ))
        });

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe_in(
            &search_input,
            window,
            |this, state, event: &InputEvent, _window, cx| match event {
                InputEvent::Change => {
                    this.search_query = state.read(cx).value().to_string();
                    this.sync_search_to_views(cx);
                    cx.notify();
                }
                InputEvent::Focus => {
                    this.search_focused = true;
                    cx.notify();
                }
                InputEvent::Blur => {
                    this.search_focused = false;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {}
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &palette_input,
            window,
            |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.palette_query = state.read(cx).value().to_string();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let lang = this.telemetry.read(cx).resolved_language;
                    let q = this.palette_query.trim().to_lowercase();
                    if let Some(first) = default_palette_items(lang).into_iter().find(|item| {
                        q.is_empty()
                            || item.title.to_lowercase().contains(&q)
                            || item.subtitle.to_lowercase().contains(&q)
                    }) {
                        this.execute_palette_command(first.command, window, cx);
                    }
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        ));

        // Observe telemetry ticks so spine nav counts & PSI pressure capsule stay live.
        cx.observe(&telemetry, |_this, _entity, cx| {
            cx.notify();
        })
        .detach();

        Self {
            telemetry,
            processes_view,
            performance_view,
            apps_view,
            services_view,
            diagnostics_view,
            system_info_view,
            settings_view,
            focus_handle: cx.focus_handle(),
            spine_collapsed: false,
            search_input,
            search_query: String::new(),
            search_focused: false,
            last_search_placeholder: initial_placeholder,
            palette_input,
            palette_open: false,
            palette_query: String::new(),
            update_popover_open: false,
            tray_caps,
            _subscriptions: subscriptions,
        }
    }

    fn search_placeholder(page: ActivePage, lang: AppLanguage) -> &'static str {
        match page {
            ActivePage::Apps => t(
                lang,
                "搜索应用、GitHub 仓库 (owner/repo) 或已装软件…",
                "Search apps, GitHub repo (owner/repo), or installed…",
            ),
            ActivePage::Services => t(lang, "搜索服务名或自启项…", "Filter services or autostart…"),
            ActivePage::Diagnostics => t(
                lang,
                "筛选端口或地址 (:5432)…",
                "Filter port or address (:5432)…",
            ),
            _ => t(lang, "过滤应用、PID、容器…", "Filter app, PID, container…"),
        }
    }

    fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = true;
        self.palette_query.clear();
        self.update_popover_open = false;
        let lang = self.telemetry.read(cx).resolved_language;
        let placeholder = t(
            lang,
            "输入命令、页面名称或端口号（如 :5432）…",
            "Type a command, page, or port (:5432)…",
        );
        self.palette_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.set_placeholder(placeholder, window, cx);
            input.focus_handle(cx).focus(window, cx);
        });
        cx.notify();
    }

    fn close_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = false;
        self.palette_query.clear();
        self.palette_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn execute_palette_command(
        &mut self,
        cmd: PaletteCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_command_palette(window, cx);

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
                self.telemetry
                    .update(cx, |s, cx| s.trigger_update_check(cx));
            }
            PaletteCommand::OpenSettings => {
                self.update_popover_open = false;
                self.telemetry
                    .update(cx, |s, cx| s.open_or_toggle_settings(cx));
            }
        }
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
                self.telemetry
                    .update(cx, |s, cx| s.set_active_page(ActivePage::Settings, cx));
            }
        }
        cx.notify();
    }

    fn sync_search_to_views(&self, cx: &mut Context<Self>) {
        let q = self.search_query.clone();
        self.processes_view
            .update(cx, |v, cx| v.set_search(q.clone(), cx));
        self.apps_view
            .update(cx, |v, cx| v.set_search(q.clone(), cx));
        self.services_view
            .update(cx, |v, cx| v.set_search(q.clone(), cx));
        self.diagnostics_view
            .update(cx, |v, cx| v.set_port_filter(q, cx));
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = ev.keystroke.key.as_str();
        let ctrl_or_cmd = ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform;

        if ctrl_or_cmd && key.eq_ignore_ascii_case("k") {
            if self.palette_open {
                self.close_command_palette(window, cx);
            } else {
                self.open_command_palette(window, cx);
            }
            return;
        }

        if ctrl_or_cmd && key.eq_ignore_ascii_case("f") {
            let search_visible = matches!(
                self.telemetry.read(cx).active_page,
                ActivePage::Processes
                    | ActivePage::Apps
                    | ActivePage::Services
                    | ActivePage::Diagnostics
            );
            if search_visible && !self.palette_open {
                self.search_input
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
                return;
            }
        }

        if ctrl_or_cmd
            && (key == ","
                || key.eq_ignore_ascii_case("comma")
                || ev.keystroke.key_char.as_deref() == Some(","))
        {
            self.palette_open = false;
            self.palette_query.clear();
            self.update_popover_open = false;
            self.telemetry
                .update(cx, |s, cx| s.open_or_toggle_settings(cx));
            cx.notify();
            return;
        }

        if ctrl_or_cmd {
            let target_page = match key {
                "1" => Some(ActivePage::Processes),
                "2" => Some(ActivePage::Performance),
                "3" => Some(ActivePage::SystemInfo),
                "4" => Some(ActivePage::Apps),
                "5" => Some(ActivePage::Services),
                "6" => Some(ActivePage::Diagnostics),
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

        if self.palette_open {
            if key == "escape" {
                self.close_command_palette(window, cx);
            }
            return;
        }

        if self.telemetry.read(cx).active_page == ActivePage::Settings {
            if key == "escape" {
                self.telemetry
                    .update(cx, |s, cx| s.open_or_toggle_settings(cx));
                self.focus_handle.focus(window, cx);
                cx.notify();
            }
            return;
        }

        let search_visible = matches!(
            self.telemetry.read(cx).active_page,
            ActivePage::Processes
                | ActivePage::Apps
                | ActivePage::Services
                | ActivePage::Diagnostics
        );
        let search_is_focused = self
            .search_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);

        if key == "escape" && (search_is_focused || !self.search_query.is_empty()) {
            self.search_query.clear();
            self.search_input.update(cx, |input, cx| {
                input.set_value("", window, cx);
            });
            self.sync_search_to_views(cx);
            self.focus_handle.focus(window, cx);
            cx.notify();
        } else if !search_is_focused && search_visible && key == "/" && !ctrl_or_cmd {
            self.search_input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        } else if !search_is_focused && key == "space" {
            self.telemetry.update(cx, |s, cx| s.toggle_freeze(cx));
        }
    }

    fn render_kbd_chip(label: &'static str, bg: Hsla, theme: &ThemePalette) -> impl IntoElement {
        div()
            .flex_shrink_0()
            .h(px(18.0))
            .min_w(px(18.0))
            .px(px(5.5))
            .rounded(px(SHAPE_XS))
            .bg(bg)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_center()
            .justify_center()
            .font_family(mono_font_family())
            .text_size(px(10.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_muted)
            .child(label)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_pulse_row(
        id: &'static str,
        label: &'static str,
        value: String,
        accent: Hsla,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let hover_bg = theme.row_hover;
        let border_subtle = theme.border_subtle;
        let text_primary = theme.text_primary;
        let transparent = theme.transparent;
        div()
            .id(id)
            .h(px(26.0))
            .px(px(6.0))
            .mx(px(-6.0))
            .rounded(px(SHAPE_SM))
            .border_1()
            .border_color(transparent)
            .cursor_pointer()
            .hover(move |s| {
                s.bg(hover_bg)
                    .border_color(border_subtle)
                    .text_color(text_primary)
            })
            .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(accent))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .whitespace_nowrap()
                            .child(label),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .whitespace_nowrap()
                            .font_family(mono_font_family())
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(SharedString::from(value)),
                    ),
            )
    }

    fn render_spine(
        &self,
        vw: f32,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let state = self.telemetry.read(cx);
        let active_page = state.active_page;
        let is_dark = state.dark_mode;
        let lang = state.resolved_language;
        let is_frozen = state.is_frozen;
        let sample_interval_ms = state.sample_interval_ms;
        let settings_active = active_page == ActivePage::Settings;
        let snapshot = state.latest.clone();
        let apps_count = state.apps_cache.len();
        let services_count = state.services_cache.len();
        let sockets_count = state.sockets_cache.len();

        let collapsed = self.spine_collapsed || vw < 900.0;

        let phys_nics_count = snapshot.networks.iter().filter(|n| !n.is_virtual).count();
        let hw_device_count = 2 + snapshot.gpus.len() + snapshot.disks.len() + phys_nics_count;

        let nav_items: [(ActivePage, IconName, &'static str, Option<usize>); 6] = [
            (
                ActivePage::Processes,
                IconName::Layers,
                t(lang, "进程矩阵", "Processes"),
                Some(snapshot.processes.len()),
            ),
            (
                ActivePage::Performance,
                IconName::Activity,
                t(lang, "硬件透视", "Hardware"),
                Some(hw_device_count),
            ),
            (
                ActivePage::SystemInfo,
                IconName::Cpu,
                t(lang, "整机与温控", "System"),
                None,
            ),
            (
                ActivePage::Apps,
                IconName::Package,
                t(lang, "应用中心", "App Center"),
                (apps_count > 0).then_some(apps_count),
            ),
            (
                ActivePage::Services,
                IconName::ServerCog,
                t(lang, "服务与自启", "Services"),
                (services_count > 0).then_some(services_count),
            ),
            (
                ActivePage::Diagnostics,
                IconName::Network,
                t(lang, "端口与文件锁", "Diagnostics"),
                (sockets_count > 0).then_some(sockets_count),
            ),
        ];

        // Live Health Pulse metrics + Silent PSI Guard
        let cpu_psi = snapshot.psi.cpu_some_avg10;
        let mem_psi = snapshot.psi.mem_some_avg10;
        let io_psi = snapshot.psi.io_some_avg10;
        let max_psi = cpu_psi.max(mem_psi).max(io_psi);
        let psi_stalled = max_psi >= 1.0;
        let (psi_label, psi_fg, psi_bg) = if max_psi >= 15.0 {
            (
                t(lang, "严重阻塞", "Stalled"),
                theme.status_critical,
                theme.status_critical_bg,
            )
        } else if psi_stalled {
            (
                t(lang, "轻度压力", "Pressure"),
                theme.status_warning,
                theme.status_warning_bg,
            )
        } else {
            (
                t(lang, "流畅", "Smooth"),
                theme.status_healthy,
                theme.status_healthy_bg,
            )
        };

        let cpu_pulse_value = match (snapshot.cpu.temp_celsius, snapshot.cpu.power_watts) {
            (Some(temp), Some(watts)) => format!("{temp:.0}°C · {watts:.0}W"),
            (Some(temp), None) => format!("{temp:.0}°C · {:.0}%", snapshot.cpu.total_pct),
            (None, Some(watts)) => format!("{:.0}% · {watts:.0}W", snapshot.cpu.total_pct),
            (None, None) => format!("{:.0}%", snapshot.cpu.total_pct),
        };

        let gpu_pulse_value = match snapshot.gpus.first() {
            Some(gpu) => match (gpu.temp_celsius, gpu.power_watts) {
                (Some(temp), Some(watts)) => format!("{temp:.0}°C · {watts:.0}W"),
                (Some(temp), None) => format!("{temp:.0}°C · {:.0}%", gpu.busy_pct),
                (None, Some(watts)) => format!("{:.0}% · {watts:.0}W", gpu.busy_pct),
                (None, None) => format!("{:.0}%", gpu.busy_pct),
            },
            None => "—".to_string(),
        };

        let mem_pct = if snapshot.memory.total_bytes > 0 {
            (snapshot.memory.used_bytes as f32 / snapshot.memory.total_bytes as f32 * 100.0)
                .clamp(0.0, 100.0)
        } else {
            0.0
        };
        let load_mem_value = format!("{:.2} · {mem_pct:.0}%", snapshot.cpu.load_avg[0]);

        let collapsed_pulse_text = if psi_stalled {
            format!("{max_psi:.0}%")
        } else if let Some(temp) = snapshot.cpu.temp_celsius {
            format!("{temp:.0}°")
        } else {
            format!("{:.0}%", snapshot.cpu.total_pct)
        };

        let hover_bg = theme.row_hover;
        let text_primary = theme.text_primary;
        let surface_high = theme.surface_high;
        let border_subtle = theme.border_subtle;
        let border_strong = theme.border_strong;
        let transparent = theme.transparent;

        if collapsed {
            let render_collapsed_nav =
                |(idx, (page, icon, _label, _count)): (
                    usize,
                    (ActivePage, IconName, &'static str, Option<usize>),
                ),
                 cx: &mut Context<Self>| {
                    let active = active_page == page;
                    div()
                        .id(("spine-nav-collapsed", idx))
                        .w(px(46.0))
                        .h(px(40.0))
                        .rounded_full()
                        .border_1()
                        .border_color(if active {
                            theme.border_subtle
                        } else {
                            transparent
                        })
                        .cursor_pointer()
                        .bg(if active {
                            theme.secondary_container
                        } else {
                            transparent
                        })
                        .hover(move |s| {
                            if active {
                                s
                            } else {
                                s.bg(hover_bg).text_color(text_primary)
                            }
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(16.0))
                        .text_color(if active {
                            theme.on_secondary_container
                        } else {
                            theme.text_secondary
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.telemetry
                                .update(cx, |s, cx| s.set_active_page(page, cx));
                        }))
                        .child(icon)
                };

            let collapsed_trigger = {
                let mut trigger = div()
                    .id("spine-cmd-trigger-collapsed")
                    .w(px(46.0))
                    .h(px(36.0))
                    .rounded_full()
                    .bg(theme.surface_container)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(15.0))
                    .text_color(theme.text_muted)
                    .hover(move |s| {
                        s.bg(surface_high)
                            .text_color(text_primary)
                            .border_color(border_strong)
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_command_palette(window, cx);
                    }))
                    .child(IconName::Search);
                if !theme.is_dark {
                    trigger = trigger.shadow_xs();
                }
                trigger
            };

            let mut nav_iter = nav_items.into_iter().enumerate();
            let monitor_icons: Vec<_> = nav_iter
                .by_ref()
                .take(3)
                .map(|entry| render_collapsed_nav(entry, cx))
                .collect();
            let system_icons: Vec<_> = nav_iter
                .map(|entry| render_collapsed_nav(entry, cx))
                .collect();

            return div()
                .w(px(68.0))
                .flex_shrink_0()
                .h_full()
                .px(px(8.0))
                .pt(px(2.0))
                .pb(px(0.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                // Top: compact command trigger + grouped 3+3 icon pills
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(10.0))
                        .child(collapsed_trigger)
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(4.0))
                                .children(monitor_icons)
                                .child(
                                    div()
                                        .w(px(28.0))
                                        .h(px(1.0))
                                        .my(px(6.0))
                                        .bg(theme.border_subtle),
                                )
                                .children(system_icons),
                        ),
                )
                // Bottom compact vertical stack: live pulse chip, ●/⏸ circle, ☀/☾, ⚙
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id("spine-pulse-dot-chip")
                                .h(px(24.0))
                                .max_w(px(52.0))
                                .px(px(6.0))
                                .rounded(px(SHAPE_SM))
                                .bg(psi_bg)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .overflow_hidden()
                                .cursor_pointer()
                                .hover(move |s| s.border_color(border_strong).opacity(0.90))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(4.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if psi_stalled {
                                        this.telemetry.update(cx, |s, cx| {
                                            s.set_active_page(ActivePage::Diagnostics, cx)
                                        });
                                    } else {
                                        this.telemetry.update(cx, |s, cx| {
                                            s.open_performance_metric(MetricKind::Cpu, cx)
                                        });
                                    }
                                }))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(psi_fg),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .whitespace_nowrap()
                                        .font_family(mono_font_family())
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(psi_fg)
                                        .child(SharedString::from(collapsed_pulse_text)),
                                ),
                        )
                        .child(
                            div()
                                .id("spine-pace-circle")
                                .w(px(32.0))
                                .h(px(32.0))
                                .rounded_full()
                                .cursor_pointer()
                                .bg(if is_frozen {
                                    theme.status_warning_bg
                                } else {
                                    theme.status_healthy_bg
                                })
                                .border_1()
                                .border_color(theme.border_subtle)
                                .hover(move |s| s.border_color(border_strong).opacity(0.90))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.5))
                                .text_color(if is_frozen {
                                    theme.status_warning
                                } else {
                                    theme.status_healthy
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| s.toggle_freeze(cx));
                                }))
                                .child(if is_frozen {
                                    IconName::Pause
                                } else {
                                    IconName::Play
                                }),
                        )
                        .child(
                            div()
                                .id("spine-theme-collapsed")
                                .w(px(32.0))
                                .h(px(32.0))
                                .rounded_full()
                                .border_1()
                                .border_color(transparent)
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(15.5))
                                .text_color(theme.text_secondary)
                                .hover(move |s| {
                                    s.bg(hover_bg)
                                        .border_color(border_subtle)
                                        .text_color(text_primary)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| s.toggle_theme(cx));
                                }))
                                .child(if is_dark {
                                    IconName::Sun
                                } else {
                                    IconName::Moon
                                }),
                        )
                        .child(
                            div()
                                .id("spine-settings-collapsed")
                                .w(px(32.0))
                                .h(px(32.0))
                                .rounded_full()
                                .border_1()
                                .border_color(if settings_active {
                                    border_subtle
                                } else {
                                    transparent
                                })
                                .cursor_pointer()
                                .bg(if settings_active {
                                    theme.secondary_container
                                } else {
                                    transparent
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(15.5))
                                .text_color(if settings_active {
                                    theme.on_secondary_container
                                } else {
                                    theme.text_secondary
                                })
                                .hover(move |s| {
                                    if settings_active {
                                        s
                                    } else {
                                        s.bg(hover_bg)
                                            .border_color(border_subtle)
                                            .text_color(text_primary)
                                    }
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.palette_open = false;
                                    this.palette_query.clear();
                                    this.update_popover_open = false;
                                    this.telemetry
                                        .update(cx, |s, cx| s.open_or_toggle_settings(cx));
                                    cx.notify();
                                }))
                                .child(IconName::Settings),
                        ),
                );
        }

        let pace_label = if is_frozen {
            t(lang, "已冻结", "Frozen").to_string()
        } else {
            format!(
                "{} {}",
                format_sample_pace(sample_interval_ms),
                t(lang, "实时", "Live")
            )
        };

        let psi_alert_text = if lang.is_zh() {
            format!("PSI 阻塞 {max_psi:.1}% · 点击排查")
        } else {
            format!("PSI Stall {max_psi:.1}% · Inspect")
        };

        let expanded_trigger = {
            let mut trigger = div()
                .id("spine-cmd-trigger")
                .h(px(36.0))
                .w_full()
                .px(px(12.0))
                .rounded_full()
                .bg(theme.surface_container)
                .border_1()
                .border_color(theme.border_subtle)
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .text_size(px(12.5))
                .text_color(theme.text_muted)
                .hover(move |s| {
                    s.bg(surface_high)
                        .text_color(text_primary)
                        .border_color(border_strong)
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_command_palette(window, cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(14.0))
                                .child(IconName::Search),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(t(
                            lang,
                            "快速指令与检索…",
                            "Quick commands…",
                        ))),
                )
                .child(Self::render_kbd_chip("Ctrl K", theme.shell_bg, theme));
            if !theme.is_dark {
                trigger = trigger.shadow_xs();
            }
            trigger
        };

        let render_expanded_nav = |(idx, (page, icon, label, count)): (
            usize,
            (ActivePage, IconName, &'static str, Option<usize>),
        ),
                                   cx: &mut Context<Self>| {
            let active = active_page == page;
            let badge_bg = if active {
                theme.row_hover
            } else {
                theme.surface_container
            };
            div()
                .id(("spine-nav-item", idx))
                .relative()
                .h(px(40.0))
                .px(px(14.0))
                .rounded_full()
                .border_1()
                .border_color(if active {
                    theme.border_subtle
                } else {
                    transparent
                })
                .cursor_pointer()
                .bg(if active {
                    theme.secondary_container
                } else {
                    transparent
                })
                .hover(move |s| {
                    if active {
                        s
                    } else {
                        s.bg(hover_bg).text_color(text_primary)
                    }
                })
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .text_color(if active {
                    theme.on_secondary_container
                } else {
                    theme.text_secondary
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.telemetry
                        .update(cx, |s, cx| s.set_active_page(page, cx));
                }))
                .children(active.then(|| {
                    div()
                        .absolute()
                        .left(px(5.0))
                        .top(px(10.0))
                        .bottom(px(10.0))
                        .w(px(3.0))
                        .rounded_full()
                        .bg(theme.accent)
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .w(px(18.0))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(16.0))
                                .child(icon),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(13.5))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .child(label),
                        ),
                )
                .children(count.map(|n| {
                    div()
                        .flex_shrink_0()
                        .h(px(20.0))
                        .min_w(px(24.0))
                        .px(px(6.5))
                        .rounded(px(SHAPE_SM))
                        .bg(badge_bg)
                        .border_1()
                        .border_color(if active {
                            transparent
                        } else {
                            theme.border_subtle
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .font_family(mono_font_family())
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .child(n.to_string())
                }))
        };

        let mut expanded_nav_iter = nav_items.into_iter().enumerate();
        let monitor_nav_pills: Vec<_> = expanded_nav_iter
            .by_ref()
            .take(3)
            .map(|entry| render_expanded_nav(entry, cx))
            .collect();
        let system_nav_pills: Vec<_> = expanded_nav_iter
            .map(|entry| render_expanded_nav(entry, cx))
            .collect();

        // Expanded 216px Inset Control Spine
        div()
            .w(px(216.0))
            .flex_shrink_0()
            .h_full()
            .px(px(12.0))
            .pt(px(2.0))
            .pb(px(0.0))
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(12.0))
            // Top section: Raycast Quick Command Trigger + Grouped MD3 Full-Stadium Nav Pills
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    // Raycast-style Quick Command Trigger pill
                    .child(expanded_trigger)
                    // Grouped Navigation Sections: Core Monitoring (3) + System Management (3)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .px(px(14.0))
                                    .pt(px(2.0))
                                    .pb(px(3.0))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_muted)
                                    .child(t(lang, "核心监控", "MONITOR")),
                            )
                            .children(monitor_nav_pills)
                            .child(
                                div()
                                    .w_full()
                                    .px(px(14.0))
                                    .py(px(6.0))
                                    .child(div().w_full().h(px(1.0)).bg(theme.border_subtle)),
                            )
                            .child(
                                div()
                                    .px(px(14.0))
                                    .pt(px(2.0))
                                    .pb(px(3.0))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_muted)
                                    .child(t(lang, "系统管理", "SYSTEM")),
                            )
                            .children(system_nav_pills),
                    ),
            )
            // Bottom: Coolview Signature "Live Health Pulse" Capsule + Silent PSI Guard
            .child({
                let mut pulse_card = div()
                    .w_full()
                    .bg(theme.surface_container)
                    .rounded(px(SHAPE_LG))
                    .border_1()
                    .border_color(theme.border_subtle)
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(9.0));
                if !theme.is_dark {
                    pulse_card = pulse_card.shadow_xs();
                }
                pulse_card
                    // Capsule Header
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
                                    .truncate()
                                    .whitespace_nowrap()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_secondary)
                                    .child(t(lang, "系统脉搏", "System Pulse")),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .h(px(20.0))
                                    .px(px(7.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(psi_bg)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .font_family(mono_font_family())
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(psi_fg)
                                    .whitespace_nowrap()
                                    .child(psi_label),
                            ),
                    )
                    // 3 Clickable Live Health Pulse Rows (CPU / GPU / Load & Mem)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(Self::render_pulse_row(
                                "pulse-row-cpu",
                                "CPU",
                                cpu_pulse_value,
                                theme.cpu_blue,
                                theme,
                                cx,
                                |this, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        s.open_performance_metric(MetricKind::Cpu, cx)
                                    });
                                },
                            ))
                            .child(Self::render_pulse_row(
                                "pulse-row-gpu",
                                "GPU",
                                gpu_pulse_value,
                                theme.gpu_emerald,
                                theme,
                                cx,
                                |this, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        s.open_performance_metric(MetricKind::Gpu, cx)
                                    });
                                },
                            ))
                            .child(Self::render_pulse_row(
                                "pulse-row-load-mem",
                                t(lang, "负载 / 内存", "Load / Mem"),
                                load_mem_value,
                                theme.mem_violet,
                                theme,
                                cx,
                                |this, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        s.set_active_page(ActivePage::SystemInfo, cx)
                                    });
                                },
                            )),
                    )
                    // Silent PSI Guard: revealed ONLY when actual kernel stall occurs (max_psi >= 1.0%)
                    .children(psi_stalled.then(|| {
                        div()
                            .id("pulse-psi-alert")
                            .w_full()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(SHAPE_SM))
                            .bg(psi_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .cursor_pointer()
                            .hover(move |s| s.border_color(border_strong).opacity(0.90))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(5.0))
                            .font_family(mono_font_family())
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(psi_fg)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.telemetry.update(cx, |s, cx| {
                                    s.set_active_page(ActivePage::Diagnostics, cx)
                                });
                            }))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.5))
                                    .child(IconName::TriangleAlert),
                            )
                            .child(div().truncate().child(SharedString::from(psi_alert_text)))
                    }))
                    // Bottom controls row: pace_pill + theme + settings
                    .child(
                        div()
                            .pt(px(9.0))
                            .border_t_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id("spine-pace-pill")
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(30.0))
                                    .px(px(8.0))
                                    .rounded_full()
                                    .overflow_hidden()
                                    .cursor_pointer()
                                    .bg(if is_frozen {
                                        theme.status_warning_bg
                                    } else {
                                        theme.status_healthy_bg
                                    })
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .hover(move |s| s.border_color(border_strong).opacity(0.90))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(5.0))
                                    .font_family(mono_font_family())
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if is_frozen {
                                        theme.status_warning
                                    } else {
                                        theme.status_healthy
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.telemetry.update(cx, |s, cx| s.toggle_freeze(cx));
                                    }))
                                    .child(if is_frozen {
                                        div()
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(12.0))
                                            .child(IconName::Pause)
                                    } else {
                                        div()
                                            .flex_shrink_0()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(theme.status_healthy)
                                    })
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .whitespace_nowrap()
                                            .child(SharedString::from(pace_label)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("spine-theme-toggle")
                                    .flex_shrink_0()
                                    .w(px(30.0))
                                    .h(px(30.0))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(transparent)
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(15.5))
                                    .text_color(theme.text_secondary)
                                    .hover(move |s| {
                                        s.bg(hover_bg)
                                            .border_color(border_subtle)
                                            .text_color(text_primary)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.telemetry.update(cx, |s, cx| s.toggle_theme(cx));
                                    }))
                                    .child(if is_dark {
                                        IconName::Sun
                                    } else {
                                        IconName::Moon
                                    }),
                            )
                            .child(
                                div()
                                    .id("spine-settings-btn")
                                    .flex_shrink_0()
                                    .w(px(30.0))
                                    .h(px(30.0))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(if settings_active {
                                        border_subtle
                                    } else {
                                        transparent
                                    })
                                    .cursor_pointer()
                                    .bg(if settings_active {
                                        theme.secondary_container
                                    } else {
                                        transparent
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(15.5))
                                    .text_color(if settings_active {
                                        theme.on_secondary_container
                                    } else {
                                        theme.text_secondary
                                    })
                                    .hover(move |s| {
                                        if settings_active {
                                            s
                                        } else {
                                            s.bg(hover_bg)
                                                .border_color(border_subtle)
                                                .text_color(text_primary)
                                        }
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.palette_open = false;
                                        this.palette_query.clear();
                                        this.update_popover_open = false;
                                        this.telemetry
                                            .update(cx, |s, cx| s.open_or_toggle_settings(cx));
                                        cx.notify();
                                    }))
                                    .child(IconName::Settings),
                            ),
                    )
            })
    }

    fn render_window_topbar(
        &self,
        vw: f32,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let state = self.telemetry.read(cx);
        let active_page = state.active_page;
        let lang = state.resolved_language;
        let update_popover_open = self.update_popover_open;
        let update_status = state.update_status.clone();
        let collapsed = self.spine_collapsed || vw < 900.0;

        let (page_icon, page_title) = match active_page {
            ActivePage::Processes => (IconName::Layers, t(lang, "进程矩阵", "Processes")),
            ActivePage::Performance => (IconName::Activity, t(lang, "硬件透视", "Hardware Lens")),
            ActivePage::SystemInfo => (
                IconName::Cpu,
                t(lang, "整机拓扑与温控", "System & Thermals"),
            ),
            ActivePage::Apps => (IconName::Package, t(lang, "应用中心", "App Center")),
            ActivePage::Services => (
                IconName::ServerCog,
                t(lang, "服务与自启", "Services & Autostart"),
            ),
            ActivePage::Diagnostics => (
                IconName::Network,
                t(lang, "端口与文件锁", "Ports & File Locks"),
            ),
            ActivePage::Settings => (IconName::Settings, t(lang, "偏好设置", "Settings")),
        };

        let show_search = matches!(
            active_page,
            ActivePage::Processes
                | ActivePage::Apps
                | ActivePage::Services
                | ActivePage::Diagnostics
        );
        let search_w = if vw >= 1200.0 {
            256.0
        } else if vw >= 900.0 {
            210.0
        } else {
            155.0
        };
        let search_focused = self.search_focused;

        let hover_bg = theme.row_hover;
        let text_primary = theme.text_primary;
        let border_subtle = theme.border_subtle;
        let transparent = theme.transparent;
        let danger_bg = theme.err_container;
        let danger_fg = theme.danger;

        let left_brand_zone = if collapsed {
            div()
                .w(px(68.0))
                .flex_shrink_0()
                .h_full()
                .px(px(8.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .child(
                    div()
                        .id("topbar-brand-collapsed")
                        .flex_shrink_0()
                        .w(px(24.0))
                        .h(px(24.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(SHAPE_SM))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.90))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.spine_collapsed = !this.spine_collapsed;
                            cx.notify();
                        }))
                        .child(brand_logo(24.0)),
                )
                .child(
                    div()
                        .id("topbar-expand-spine-btn")
                        .flex_shrink_0()
                        .w(px(24.0))
                        .h(px(24.0))
                        .rounded_full()
                        .border_1()
                        .border_color(transparent)
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(15.0))
                        .text_color(theme.text_secondary)
                        .hover(move |s| {
                            s.bg(hover_bg)
                                .border_color(border_subtle)
                                .text_color(text_primary)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.spine_collapsed = false;
                            cx.notify();
                        }))
                        .child(IconName::PanelLeftOpen),
                )
        } else {
            div()
                .w(px(216.0))
                .flex_shrink_0()
                .h_full()
                .pl(px(14.0))
                .pr(px(12.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .id("topbar-brand-drag")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .window_control_area(WindowControlArea::Drag)
                        .on_mouse_down(MouseButton::Left, |_, window, _| {
                            window.start_window_move();
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(9.0))
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(brand_logo(26.0)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .text_size(px(15.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_primary)
                                .truncate()
                                .child("Coolview"),
                        ),
                )
                .child(
                    div()
                        .id("topbar-collapse-spine-btn")
                        .flex_shrink_0()
                        .w(px(28.0))
                        .h(px(28.0))
                        .rounded_full()
                        .border_1()
                        .border_color(transparent)
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(15.5))
                        .text_color(theme.text_secondary)
                        .hover(move |s| {
                            s.bg(hover_bg)
                                .border_color(border_subtle)
                                .text_color(text_primary)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.spine_collapsed = true;
                            cx.notify();
                        }))
                        .child(IconName::PanelLeftClose),
                )
        };

        div()
            .w_full()
            .h(px(42.0))
            .flex_shrink_0()
            .bg(theme.shell_bg)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            // Left: Brand + Spine collapse/expand aligned with Spine width (216px / 68px)
            .child(left_brand_zone)
            // Center: Page title + draggable Linux CSD zone
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pl(px(6.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(9.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.primary_container)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(14.0))
                                    .text_color(theme.on_primary_container)
                                    .child(page_icon),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .whitespace_nowrap()
                                    .child(page_title),
                            ),
                    )
                    .child(
                        div()
                            .id("window-topbar-drag")
                            .flex_1()
                            .min_w(px(48.0))
                            .h_full()
                            .window_control_area(WindowControlArea::Drag)
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.start_window_move();
                            }),
                    ),
            )
            // Right: Contextual Search Pill + Optional Update Pill + Flush Linux CSD Controls (─ □ ✕)
            .child(
                div()
                    .flex_shrink_0()
                    .h_full()
                    .pr(px(6.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    // Contextual Search Pill (Processes, Apps, Services, Diagnostics)
                    .children(show_search.then(|| {
                        let has_query = !self.search_query.is_empty();
                        let border_subtle = theme.border_subtle;
                        let border_strong = theme.border_strong;
                        let accent = theme.accent;
                        let focus_ring = theme.focus_ring;
                        let surface_high = theme.surface_high;
                        let focused_bg = theme.elevated_surface;
                        let mut search_pill = div()
                            .id("stage-search-pill")
                            .h(px(30.0))
                            .w(px(search_w))
                            .px(px(12.0))
                            .rounded_full()
                            .bg(if search_focused {
                                focused_bg
                            } else {
                                theme.surface_container
                            })
                            .border_1()
                            .border_color(if search_focused {
                                focus_ring
                            } else {
                                border_subtle
                            })
                            .hover(move |s| {
                                if search_focused {
                                    s
                                } else {
                                    s.bg(surface_high).border_color(border_strong)
                                }
                            })
                            .text_size(px(12.5))
                            .text_color(theme.text_primary)
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .cursor_text()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.search_input
                                    .read(cx)
                                    .focus_handle(cx)
                                    .focus(window, cx);
                            }))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(14.0))
                                    .text_color(if search_focused {
                                        accent
                                    } else {
                                        theme.text_muted
                                    })
                                    .child(IconName::Search),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .child(Input::new(&self.search_input).appearance(false)),
                            )
                            .children(has_query.then(|| {
                                div()
                                    .id("stage-search-clear")
                                    .flex_shrink_0()
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded_full()
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.5))
                                    .text_color(theme.text_muted)
                                    .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.search_query.clear();
                                        this.search_input.update(cx, |input, cx| {
                                            input.set_value("", window, cx);
                                        });
                                        this.sync_search_to_views(cx);
                                        cx.notify();
                                    }))
                                    .child(IconName::X)
                            }))
                            .children(
                                (!has_query && !search_focused && vw >= 1100.0)
                                    .then(|| Self::render_kbd_chip("/", theme.shell_bg, theme)),
                            );
                        if search_focused && !theme.is_dark {
                            search_pill = search_pill.shadow_xs();
                        }
                        search_pill
                    }))
                    // Optional Auto-Update Notification Pill
                    .children({
                        let pill_meta = match &update_status {
                            UpdateStatus::Available(c) => Some((
                                IconName::CircleArrowUp,
                                format!("{} {}", t(lang, "新版本", "New"), c.version_label),
                                theme.on_primary_container,
                                theme.primary_container,
                            )),
                            UpdateStatus::Downloading { .. }
                            | UpdateStatus::Verifying { .. }
                            | UpdateStatus::InstallingPackage { .. }
                            | UpdateStatus::Checking => Some((
                                IconName::RefreshCw,
                                t(lang, "更新中…", "Updating…").to_string(),
                                theme.on_primary_container,
                                theme.primary_container,
                            )),
                            UpdateStatus::ReadyToRestart { .. } => Some((
                                IconName::Check,
                                t(lang, "重启生效", "Restart to Update").to_string(),
                                theme.status_healthy,
                                theme.status_healthy_bg,
                            )),
                            UpdateStatus::ManualUpdateRequired { candidate, .. } => Some((
                                IconName::CircleArrowUp,
                                candidate.version_label.clone(),
                                theme.on_primary_container,
                                theme.primary_container,
                            )),
                            UpdateStatus::Failed { .. } if update_popover_open => Some((
                                IconName::TriangleAlert,
                                t(lang, "更新异常", "Update Failed").to_string(),
                                theme.status_warning,
                                theme.status_warning_bg,
                            )),
                            _ if update_popover_open => Some((
                                IconName::CircleArrowUp,
                                t(lang, "更新中心", "Updates").to_string(),
                                theme.on_primary_container,
                                theme.primary_container,
                            )),
                            _ => None,
                        };

                        pill_meta.map(|(icon, label, fg, bg)| {
                            let border_subtle = theme.border_subtle;
                            let border_strong = theme.border_strong;
                            div()
                                .id("stage-update-pill")
                                .h(px(30.0))
                                .px(px(11.0))
                                .rounded_full()
                                .cursor_pointer()
                                .bg(bg)
                                .border_1()
                                .border_color(border_subtle)
                                .hover(move |s| s.border_color(border_strong).opacity(0.90))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(5.0))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.update_popover_open = !this.update_popover_open;
                                    if this.update_popover_open {
                                        this.palette_open = false;
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(13.0))
                                        .child(icon),
                                )
                                .child(SharedString::from(label))
                        })
                    })
                    // Flush Top-Right Linux CSD Window Controls (Minimize, Maximize, Close)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .id("csd-minimize")
                                    .group("csd-min")
                                    .w(px(30.0))
                                    .h(px(30.0))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(|_, window, _| {
                                        window.minimize_window();
                                    })
                                    .child(
                                        div()
                                            .w(px(10.0))
                                            .h(px(1.5))
                                            .rounded_full()
                                            .bg(theme.text_secondary)
                                            .group_hover("csd-min", move |s| s.bg(text_primary)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("csd-maximize")
                                    .group("csd-max")
                                    .w(px(30.0))
                                    .h(px(30.0))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(|_, window, _| {
                                        window.zoom_window();
                                    })
                                    .child(
                                        div()
                                            .w(px(9.0))
                                            .h(px(9.0))
                                            .rounded(px(2.0))
                                            .border_1()
                                            .border_color(theme.text_secondary)
                                            .group_hover("csd-max", move |s| {
                                                s.border_color(text_primary)
                                            }),
                                    ),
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
                                    .text_size(px(14.0))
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
                                    .child(IconName::X),
                            ),
                    ),
            )
    }
}

impl Focusable for WorkspaceView {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (dark_mode, active_page, lang) = {
            let state = self.telemetry.read(cx);
            (state.dark_mode, state.active_page, state.resolved_language)
        };

        let next_placeholder = Self::search_placeholder(active_page, lang);
        if next_placeholder != self.last_search_placeholder {
            self.last_search_placeholder = next_placeholder;
            self.search_input.update(cx, |input, cx| {
                input.set_placeholder(next_placeholder, window, cx);
            });
        }

        let theme = ThemePalette::from_dark(dark_mode);
        let radii = gpui_kit::component::window_corner_radii(window, cx);
        let viewport = window.viewport_size();
        let vw = f32::from(viewport.width);
        let vh = f32::from(viewport.height);

        let page_body = match active_page {
            ActivePage::Processes => div().size_full().child(self.processes_view.clone()),
            ActivePage::Performance => div().size_full().child(self.performance_view.clone()),
            ActivePage::Apps => div().size_full().child(self.apps_view.clone()),
            ActivePage::Services => div().size_full().child(self.services_view.clone()),
            ActivePage::Diagnostics => div().size_full().child(self.diagnostics_view.clone()),
            ActivePage::SystemInfo => div().size_full().child(self.system_info_view.clone()),
            ActivePage::Settings => div().size_full().child(self.settings_view.clone()),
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
            .bg(theme.shell_bg)
            .font_family(ui_font_family())
            .text_color(theme.text_primary)
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::handle_key_down))
            // Top: Full-width flush 42px frameless window topbar (directly on shell_bg)
            .child(self.render_window_topbar(vw, &theme, cx))
            // Bottom: Left Inset Control Spine + Right Elevated Stage Sheet
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .pr(px(8.0))
                    .pb(px(8.0))
                    // Left Inset Control Spine (216px -> 68px)
                    .child(self.render_spine(vw, &theme, cx))
                    // Right Recessed Elevated Main Stage Sheet
                    .child({
                        let mut stage = div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .bg(theme.stage_bg)
                            .rounded(px(SHAPE_SHEET))
                            .border_1()
                            .border_color(theme.border_subtle)
                            .overflow_hidden()
                            .child(page_body);
                        if !theme.is_dark {
                            stage = stage.shadow_xs();
                        }
                        stage
                    }),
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
                lang,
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
                &self.palette_input,
                lang,
                vw,
                vh,
                &theme,
                move |window, cx| {
                    let _ = entity_close.update(cx, |this, cx| {
                        this.close_command_palette(window, cx);
                    });
                },
                move |cmd, window, cx| {
                    let _ = entity_select.update(cx, |this, cx| {
                        this.execute_palette_command(cmd, window, cx);
                    });
                },
            ));
        }

        root
    }
}
