use std::sync::Arc;
use std::time::Duration;

use coolview_app::{ActivePage, AppHub, AppLanguage, UpdateStatus};
use coolview_view_logic::{MetricKind, ProcessScopeFilter};
use gpui_kit::{
    Animation, AnimationExt as _, AppContext, Context, Entity, FocusHandle, Focusable, FontWeight,
    Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, WindowControlArea,
    assets::IconName,
    component::{
        input::{Input, InputEvent, InputState},
        tab::{Tab, TabBar},
    },
    div, linear_color_stop, linear_gradient, px,
};

use crate::command_palette::{
    PaletteCommand, build_palette_items, open_local_port_in_browser, render_command_palette,
};
use crate::i18n::t;
use crate::state::{TelemetryEntity, TelemetryState};
use crate::theme::{
    SHAPE_MD, SHAPE_SHEET, SHAPE_SM, SHAPE_XS, ThemePalette, mono_font_family, ui_font_family,
};
use crate::tray::TrayCapabilities;
use crate::update_popover::{UpdatePopoverAction, render_update_popover};
use crate::views::{
    SystemInfoView, apps::AppsView, diagnostics::DiagnosticsView, performance::PerformanceView,
    processes::ProcessesView, services::ServicesView, settings::SettingsView,
};
use crate::widgets::anim::cubic_ease_out;
use crate::widgets::brand_logo::brand_logo;
use crate::widgets::macos_chrome::{content_stage_sheet, glass_cluster, glass_slider_bg};

const PRIMARY_PAGES: [ActivePage; 6] = [
    ActivePage::Processes,
    ActivePage::Performance,
    ActivePage::Services,
    ActivePage::Diagnostics,
    ActivePage::SystemInfo,
    ActivePage::Apps,
];

fn page_has_secondary_sidebar(page: ActivePage) -> bool {
    matches!(
        page,
        ActivePage::Performance
            | ActivePage::Services
            | ActivePage::Diagnostics
            | ActivePage::Apps
            | ActivePage::Settings
    )
}

/// Root desktop workspace shell implementing macOS 27 (Golden Gate) Refined Liquid Glass:
/// - `48px` Unified Toolbar with grouped Liquid Glass control clusters and a centered
///   spring-animated `TabBar::segmented()` primary switcher (6 core modules)
/// - Top-right contextual search, command palette, theme switcher, settings gear, and CSD controls
/// - On-demand floating `13px` concentric Liquid Glass secondary sidebars rendered by views that
///   have sub-navigation (`Performance`, `Services`, `Diagnostics`, `Apps`, `Settings`), while
///   panoramic views (`Processes`, `SystemInfo`) occupy the full `13px` pure solid content stage.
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
    search_input: Entity<InputState>,
    search_query: String,
    search_focused: bool,
    search_expanded_narrow: bool,
    last_search_placeholder: &'static str,
    palette_input: Entity<InputState>,
    palette_open: bool,
    palette_query: String,
    update_popover_open: bool,
    last_active_page: ActivePage,
    page_transition_epoch: u64,
    page_slide_dir: f32,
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
        let apps_view = cx.new(|cx| AppsView::new(telemetry.clone(), window, cx));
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
                    if this.search_query.is_empty() {
                        this.search_expanded_narrow = false;
                    }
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
                    let (lang, sockets) = {
                        let s = this.telemetry.read(cx);
                        (s.resolved_language, s.sockets_cache.clone())
                    };
                    if let Some(first) = build_palette_items(&this.palette_query, &sockets, lang)
                        .into_iter()
                        .next()
                    {
                        this.execute_palette_command(first.command, window, cx);
                    }
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        ));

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
            search_input,
            search_query: String::new(),
            search_focused: false,
            search_expanded_narrow: false,
            last_search_placeholder: initial_placeholder,
            palette_input,
            palette_open: false,
            palette_query: String::new(),
            update_popover_open: false,
            last_active_page: ActivePage::Processes,
            page_transition_epoch: 0,
            page_slide_dir: 0.0,
            tray_caps,
            _subscriptions: subscriptions,
        }
    }

    fn search_placeholder(page: ActivePage, lang: AppLanguage) -> &'static str {
        match page {
            ActivePage::Apps => t(
                lang,
                "搜索应用、GitHub (owner/repo)…",
                "Search apps, GitHub…",
            ),
            ActivePage::Services => t(lang, "过滤 systemd 单元…", "Filter systemd units…"),
            ActivePage::Diagnostics => t(lang, "过滤端口 (:5432)…", "Filter port (:5432)…"),
            _ => t(lang, "搜索进程 / PID…", "Filter process / PID…"),
        }
    }

    fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.update_popover_open = false;
        self.palette_open = true;
        self.palette_query.clear();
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
            PaletteCommand::OpenThirdPartyUpdates => {
                self.telemetry
                    .update(cx, |s, cx| s.set_active_page(ActivePage::Apps, cx));
                self.apps_view.update(cx, |v, cx| v.open_updates_tab(cx));
            }
            PaletteCommand::OpenTrackGitHubModal => {
                self.telemetry
                    .update(cx, |s, cx| s.set_active_page(ActivePage::Apps, cx));
                self.apps_view
                    .update(cx, |v, cx| v.open_track_repo_modal(window, cx));
            }
            PaletteCommand::OpenProfileSnapshot => {
                self.telemetry
                    .update(cx, |s, cx| s.set_active_page(ActivePage::Apps, cx));
                self.apps_view
                    .update(cx, |v, cx| v.open_profile_snapshot_modal(window, cx));
            }
            PaletteCommand::OpenDiskRadar => {
                self.telemetry
                    .update(cx, |s, cx| s.set_active_page(ActivePage::Diagnostics, cx));
                self.diagnostics_view
                    .update(cx, |v, cx| v.open_disk_radar(cx));
            }
            PaletteCommand::OpenCleaner => {
                self.telemetry
                    .update(cx, |s, cx| s.set_active_page(ActivePage::Diagnostics, cx));
                self.diagnostics_view.update(cx, |v, cx| v.open_cleaner(cx));
            }
            PaletteCommand::OpenBootTiming => {
                self.telemetry
                    .update(cx, |s, cx| s.set_active_page(ActivePage::Services, cx));
                self.services_view
                    .update(cx, |v, cx| v.open_boot_timing(cx));
            }
            PaletteCommand::OpenContainers => {
                self.telemetry
                    .update(cx, |s, cx| s.set_active_page(ActivePage::Services, cx));
                self.services_view.update(cx, |v, cx| v.open_containers(cx));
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
            PaletteCommand::KillListeningPort {
                pid,
                port,
                process_name,
            } => {
                self.telemetry.update(cx, |s, cx| {
                    s.terminate_process_by_pid(pid, cx);
                    s.show_toast(
                        format!("Sent SIGTERM to {process_name} (PID {pid}) on :{port}"),
                        false,
                        cx,
                    );
                });
            }
            PaletteCommand::OpenListeningPortInBrowser { port } => {
                open_local_port_in_browser(port);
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
            UpdatePopoverAction::SkipVersion(ver) => {
                self.telemetry
                    .update(cx, |s, cx| s.skip_self_update_version(ver, cx));
            }
            UpdatePopoverAction::SwitchChannel(next_channel) => {
                self.telemetry
                    .update(cx, |s, cx| s.set_update_channel(next_channel, cx));
            }
            UpdatePopoverAction::OpenThirdPartyUpdates => {
                self.update_popover_open = false;
                self.telemetry
                    .update(cx, |s, cx| s.set_active_page(ActivePage::Apps, cx));
                self.apps_view.update(cx, |v, cx| v.open_updates_tab(cx));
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
                self.search_expanded_narrow = true;
                self.search_focused = true;
                self.search_input
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
                cx.notify();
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
                "3" => Some(ActivePage::Services),
                "4" => Some(ActivePage::Diagnostics),
                "5" => Some(ActivePage::SystemInfo),
                "6" => Some(ActivePage::Apps),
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

        if key == "escape"
            && (search_is_focused || self.search_expanded_narrow || !self.search_query.is_empty())
        {
            self.search_query.clear();
            self.search_expanded_narrow = false;
            self.search_focused = false;
            self.search_input.update(cx, |input, cx| {
                input.set_value("", window, cx);
            });
            self.sync_search_to_views(cx);
            self.focus_handle.focus(window, cx);
            cx.notify();
        } else if !search_is_focused && search_visible && key == "/" && !ctrl_or_cmd {
            self.search_expanded_narrow = true;
            self.search_focused = true;
            self.search_input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
            cx.notify();
        } else if !search_is_focused && key == "space" {
            self.telemetry.update(cx, |s, cx| s.toggle_freeze(cx));
        }
    }

    fn render_kbd_chip(label: &'static str, bg: Hsla, theme: &ThemePalette) -> impl IntoElement {
        div()
            .flex_shrink_0()
            .px(px(4.5))
            .py(px(1.0))
            .rounded(px(SHAPE_XS))
            .bg(bg)
            .border_1()
            .border_color(theme.border_subtle)
            .font_family(mono_font_family())
            .text_size(px(10.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_muted)
            .child(label)
    }

    fn primary_page_meta(page: ActivePage, lang: AppLanguage) -> (IconName, &'static str) {
        match page {
            ActivePage::Processes => (IconName::Layers, t(lang, "进程", "Processes")),
            ActivePage::Performance => (IconName::Activity, t(lang, "性能", "Perf")),
            ActivePage::Services => (IconName::ServerCog, t(lang, "服务", "Services")),
            ActivePage::Diagnostics => (IconName::Network, t(lang, "诊断", "Net")),
            ActivePage::SystemInfo => (IconName::Cpu, t(lang, "整机", "System")),
            ActivePage::Apps => (IconName::Package, t(lang, "应用", "Apps")),
            ActivePage::Settings => (IconName::Settings, t(lang, "设置", "Settings")),
        }
    }

    fn active_module_signal_color(
        page: ActivePage,
        perf_metric: MetricKind,
        theme: &ThemePalette,
    ) -> Hsla {
        match page {
            ActivePage::Processes => theme.cpu_blue,
            ActivePage::Performance => match perf_metric {
                MetricKind::Cpu => theme.cpu_blue,
                MetricKind::Memory => theme.mem_violet,
                MetricKind::Gpu => theme.gpu_emerald,
                MetricKind::Disk => theme.disk_amber,
                MetricKind::Network => theme.net_cyan,
            },
            ActivePage::Services => theme.gpu_emerald,
            ActivePage::Diagnostics => theme.net_cyan,
            ActivePage::SystemInfo | ActivePage::Apps | ActivePage::Settings => theme.accent,
        }
    }

    /// 48px macOS 27 (Golden Gate) Unified Toolbar:
    /// - Left (`flex_1`): Brand & contextual floating-sidebar toggle glass cluster + drag zone
    /// - Center (`flex_shrink_0`): Spring-animated `TabBar::segmented()` 6-module primary switcher
    /// - Right (`flex_1`): Drag zone + contextual search + utility glass cluster (⌘K / Theme / Settings) + CSD controls
    fn render_window_topbar(
        &self,
        vw: f32,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (active_page, perf_metric, lang, dark_mode, sidebar_collapsed, update_status) = {
            let state = self.telemetry.read(cx);
            (
                state.active_page,
                state.performance_metric,
                state.resolved_language,
                state.dark_mode,
                state.secondary_sidebar_collapsed,
                state.update_status.clone(),
            )
        };

        let module_signal = Self::active_module_signal_color(active_page, perf_metric, theme);
        let ambient_tint = module_signal.opacity(if theme.is_dark { 0.19 } else { 0.16 });
        let ambient_fade = module_signal.opacity(0.0);

        let has_sidebar = page_has_secondary_sidebar(active_page);
        let page_searchable = matches!(
            active_page,
            ActivePage::Processes
                | ActivePage::Apps
                | ActivePage::Services
                | ActivePage::Diagnostics
        );
        let search_inline = page_searchable
            && (vw >= 980.0
                || self.search_expanded_narrow
                || self.search_focused
                || !self.search_query.is_empty());
        let show_compact_search_btn = page_searchable && !search_inline;
        let show_brand_word = vw >= 980.0;
        let compact_tabs = vw < 940.0;
        let search_w = if vw >= 1400.0 {
            200.0
        } else if vw >= 1200.0 {
            172.0
        } else if vw >= 980.0 {
            142.0
        } else {
            136.0
        };
        let search_focused = self.search_focused;
        let update_popover_open = self.update_popover_open;

        let hover_bg = theme.row_hover;
        let text_primary = theme.text_primary;
        let danger_bg = theme.err_container;
        let danger_fg = theme.danger;

        // Left: Grouped Liquid Glass Brand + Contextual Sidebar Toggle + Draggable Zone
        let mut brand_cluster = glass_cluster(theme)
            .pl(px(5.0))
            .pr(px(if has_sidebar { 3.0 } else { 9.0 }))
            .gap(px(6.0))
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(brand_logo(21.0)),
            );

        if show_brand_word {
            brand_cluster = brand_cluster.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_primary)
                    .whitespace_nowrap()
                    .child("Coolview"),
            );
        }

        if has_sidebar {
            let active_toggle = !sidebar_collapsed;
            let mut toggle_btn = div()
                .id("topbar-toggle-secondary-sidebar")
                .w(px(26.0))
                .h(px(24.0))
                .rounded(px(SHAPE_SM))
                .border_1()
                .border_color(if active_toggle {
                    theme.glass_outer_edge
                } else {
                    theme.transparent
                })
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(14.0))
                .text_color(if active_toggle {
                    theme.text_primary
                } else {
                    theme.text_muted
                })
                .hover(move |s| {
                    if active_toggle {
                        s
                    } else {
                        s.bg(hover_bg).text_color(text_primary)
                    }
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.telemetry
                        .update(cx, |s, cx| s.toggle_secondary_sidebar(cx));
                }))
                .child(if sidebar_collapsed {
                    IconName::PanelLeftOpen
                } else {
                    IconName::PanelLeftClose
                });
            if active_toggle {
                toggle_btn = toggle_btn.bg(glass_slider_bg(theme));
                if !theme.is_dark {
                    toggle_btn = toggle_btn.shadow_xs();
                }
            }
            brand_cluster = brand_cluster
                .child(div().w(px(1.0)).h(px(14.0)).bg(theme.border_subtle))
                .child(toggle_btn);
        }

        let left_zone = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(brand_cluster)
            .child(
                div()
                    .id("window-topbar-drag-left")
                    .flex_1()
                    .min_w(px(16.0))
                    .h_full()
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |ev, window, _| {
                        if ev.click_count == 2 {
                            window.zoom_window();
                        } else {
                            window.start_window_move();
                        }
                    }),
            );

        // Center: Spring-Animated `gpui_kit::component::tab::TabBar::segmented()` (6 Primary Modules)
        // Native Medium size (32px outer, 24px inner slider) aligns dead-level with 32px glass clusters.
        let selected_primary_idx = PRIMARY_PAGES.iter().position(|&p| p == active_page);
        let telemetry_for_tabs = self.telemetry.clone();
        let mut tab_bar = TabBar::new("coolview-primary-segmented-nav")
            .segmented()
            .h(px(32.0))
            .bg(theme.glass_cluster_bg)
            .rounded(px(SHAPE_MD))
            .border_1()
            .border_color(theme.glass_outer_edge)
            .on_click(move |ix, _window, cx| {
                if let Some(&target) = PRIMARY_PAGES.get(*ix) {
                    telemetry_for_tabs.update(cx, |s, cx| s.set_active_page(target, cx));
                }
            });

        if let Some(ix) = selected_primary_idx {
            tab_bar = tab_bar.selected_index(ix);
        }

        for &page in &PRIMARY_PAGES {
            let (icon, label) = Self::primary_page_meta(page, lang);
            let is_active = page == active_page;
            let tab = if compact_tabs && !is_active {
                Tab::new().aria_label(label).icon(icon)
            } else {
                Tab::new().aria_label(label).child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.5))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.0))
                                .text_color(if is_active {
                                    theme.accent
                                } else {
                                    theme.text_muted
                                })
                                .child(icon),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(if is_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .whitespace_nowrap()
                                .child(label),
                        ),
                )
            };
            tab_bar = tab_bar.child(tab);
        }

        let center_zone = div()
            .relative()
            .h(px(32.0))
            .rounded(px(SHAPE_MD))
            .overflow_hidden()
            .shadow_xs()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(tab_bar)
            .child(
                // 1px top specular highlight matching glass_cluster
                div()
                    .absolute()
                    .top_0()
                    .left(px(8.0))
                    .right(px(8.0))
                    .h(px(1.0))
                    .bg(theme.glass_specular_rim),
            );

        // Right: Draggable Spacer + Contextual Search + Utility Glass Cluster + Update Pill + CSD
        let settings_active = active_page == ActivePage::Settings;
        let mut settings_btn = div()
            .id("topbar-settings-gear-btn")
            .w(px(26.0))
            .h(px(24.0))
            .rounded(px(SHAPE_SM))
            .border_1()
            .border_color(if settings_active {
                theme.glass_outer_edge
            } else {
                theme.transparent
            })
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(14.0))
            .text_color(if settings_active {
                theme.accent
            } else {
                theme.text_secondary
            })
            .hover(move |s| {
                if settings_active {
                    s
                } else {
                    s.bg(hover_bg).text_color(text_primary)
                }
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.telemetry
                    .update(cx, |s, cx| s.open_or_toggle_settings(cx));
            }))
            .child(IconName::Settings);
        if settings_active {
            settings_btn = settings_btn.bg(glass_slider_bg(theme));
            if !theme.is_dark {
                settings_btn = settings_btn.shadow_xs();
            }
        }

        let mut utility_cluster = glass_cluster(theme);
        if show_compact_search_btn {
            utility_cluster = utility_cluster.child(
                div()
                    .id("topbar-narrow-search-btn")
                    .w(px(26.0))
                    .h(px(24.0))
                    .rounded(px(SHAPE_SM))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.0))
                    .text_color(theme.text_secondary)
                    .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.search_expanded_narrow = true;
                        this.search_focused = true;
                        this.search_input
                            .read(cx)
                            .focus_handle(cx)
                            .focus(window, cx);
                        cx.notify();
                    }))
                    .child(IconName::Search),
            );
        }
        if vw >= 840.0 {
            utility_cluster = utility_cluster.child(
                div()
                    .id("topbar-palette-btn")
                    .h(px(24.0))
                    .px(px(6.5))
                    .rounded(px(SHAPE_SM))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family(mono_font_family())
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_secondary)
                    .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_command_palette(window, cx);
                    }))
                    .child("⌘K"),
            );
        }
        utility_cluster = utility_cluster
            .child(
                div()
                    .id("topbar-theme-toggle-btn")
                    .w(px(26.0))
                    .h(px(24.0))
                    .rounded(px(SHAPE_SM))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.5))
                    .text_color(theme.text_secondary)
                    .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.telemetry.update(cx, |s, cx| s.toggle_theme(cx));
                    }))
                    .child(if dark_mode {
                        IconName::Sun
                    } else {
                        IconName::Moon
                    }),
            )
            .child(settings_btn);

        let csd_cluster = glass_cluster(theme)
            .child(
                div()
                    .id("csd-minimize")
                    .group("csd-min")
                    .w(px(26.0))
                    .h(px(24.0))
                    .rounded(px(SHAPE_SM))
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
                            .w(px(9.0))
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
                    .w(px(26.0))
                    .h(px(24.0))
                    .rounded(px(SHAPE_SM))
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
                            .w(px(8.5))
                            .h(px(8.5))
                            .rounded(px(2.0))
                            .border_1()
                            .border_color(theme.text_secondary)
                            .group_hover("csd-max", move |s| s.border_color(text_primary)),
                    ),
            )
            .child(
                div()
                    .id("csd-close")
                    .w(px(26.0))
                    .h(px(24.0))
                    .rounded(px(SHAPE_SM))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(13.0))
                    .text_color(theme.text_secondary)
                    .hover(move |s| s.bg(danger_bg).text_color(danger_fg))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let close_to_tray = this.telemetry.read(cx).hub.settings().close_to_tray;
                        if this.tray_caps.can_close_to_tray(close_to_tray) {
                            window.minimize_window();
                        } else {
                            window.remove_window();
                        }
                    }))
                    .child(IconName::X),
            );

        let right_zone = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(6.0))
            .child(
                div()
                    .id("window-topbar-drag-right")
                    .flex_1()
                    .min_w(px(16.0))
                    .h_full()
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |ev, window, _| {
                        if ev.click_count == 2 {
                            window.zoom_window();
                        } else {
                            window.start_window_move();
                        }
                    }),
            )
            .children(search_inline.then(|| {
                let has_query = !self.search_query.is_empty();
                let accent = theme.accent;
                let focus_ring = theme.focus_ring;
                let border_strong = theme.border_strong;
                let surface_high = theme.surface_high;
                let focused_bg = theme.stage_bg;
                div()
                    .id("stage-search-pill")
                    .relative()
                    .overflow_hidden()
                    .h(px(32.0))
                    .w(px(search_w))
                    .px(px(9.0))
                    .rounded(px(SHAPE_MD))
                    .bg(if search_focused {
                        focused_bg
                    } else {
                        theme.glass_cluster_bg
                    })
                    .border_1()
                    .border_color(if search_focused {
                        focus_ring
                    } else {
                        theme.glass_outer_edge
                    })
                    .shadow_xs()
                    .hover(move |s| {
                        if search_focused {
                            s
                        } else {
                            s.bg(surface_high).border_color(border_strong)
                        }
                    })
                    .text_size(px(12.0))
                    .text_color(theme.text_primary)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(5.0))
                    .cursor_text()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.search_input
                            .read(cx)
                            .focus_handle(cx)
                            .focus(window, cx);
                    }))
                    .children((!search_focused).then(|| {
                        div()
                            .absolute()
                            .top_0()
                            .left(px(8.0))
                            .right(px(8.0))
                            .h(px(1.0))
                            .bg(theme.glass_specular_rim)
                    }))
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.0))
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
                            .rounded(px(SHAPE_XS))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.0))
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
                        (!has_query && !search_focused && vw >= 1220.0)
                            .then(|| Self::render_kbd_chip("/", theme.surface_container, theme)),
                    )
            }))
            .children({
                let accent_tint = theme
                    .accent
                    .opacity(if theme.is_dark { 0.16 } else { 0.11 });
                let pill_meta = match &update_status {
                    UpdateStatus::Available(c) => Some((
                        IconName::CircleArrowUp,
                        format!("{} {}", t(lang, "新版本", "New"), c.version_label),
                        theme.accent,
                        accent_tint,
                    )),
                    UpdateStatus::Downloading { .. }
                    | UpdateStatus::Verifying { .. }
                    | UpdateStatus::InstallingPackage { .. }
                    | UpdateStatus::Checking => Some((
                        IconName::RefreshCw,
                        t(lang, "更新中…", "Updating…").to_string(),
                        theme.accent,
                        accent_tint,
                    )),
                    UpdateStatus::ReadyToRestart { .. } => Some((
                        IconName::Check,
                        t(lang, "重启生效", "Restart").to_string(),
                        theme.status_healthy,
                        theme.status_healthy_bg,
                    )),
                    UpdateStatus::ManualUpdateRequired { candidate, .. } => Some((
                        IconName::CircleArrowUp,
                        candidate.version_label.clone(),
                        theme.accent,
                        accent_tint,
                    )),
                    UpdateStatus::Failed { .. } if update_popover_open => Some((
                        IconName::TriangleAlert,
                        t(lang, "更新异常", "Failed").to_string(),
                        theme.status_warning,
                        theme.status_warning_bg,
                    )),
                    _ if update_popover_open => Some((
                        IconName::CircleArrowUp,
                        t(lang, "更新中心", "Updates").to_string(),
                        theme.accent,
                        accent_tint,
                    )),
                    _ => None,
                };

                pill_meta.map(|(icon, label, fg, bg)| {
                    let border_strong = theme.border_strong;
                    div()
                        .id("stage-update-pill")
                        .h(px(32.0))
                        .px(px(9.0))
                        .rounded(px(SHAPE_MD))
                        .cursor_pointer()
                        .bg(bg)
                        .border_1()
                        .border_color(fg.opacity(0.24))
                        .hover(move |s| s.border_color(border_strong).opacity(0.92))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(5.0))
                        .text_size(px(11.5))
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
                                .text_size(px(12.5))
                                .child(icon),
                        )
                        .child(SharedString::from(label))
                })
            })
            .child(utility_cluster)
            .child(csd_cluster);

        let ambient_width = (vw * 0.34).clamp(200.0, 380.0);

        div()
            .relative()
            .w_full()
            .h(px(48.0))
            .px(px(10.0))
            .flex_shrink_0()
            .bg(theme.shell_bg)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                // Whisper-soft macOS 27 contextual ambient top-edge reflection line
                // tinted to the active module's signal color (feathered to zero, zero neon glow).
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(1.5))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .w(px(ambient_width))
                            .h_full()
                            .flex()
                            .flex_row()
                            .child(div().flex_1().h_full().bg(linear_gradient(
                                90.0,
                                linear_color_stop(ambient_fade, 0.0),
                                linear_color_stop(ambient_tint, 1.0),
                            )))
                            .child(div().flex_1().h_full().bg(linear_gradient(
                                90.0,
                                linear_color_stop(ambient_tint, 0.0),
                                linear_color_stop(ambient_fade, 1.0),
                            ))),
                    ),
            )
            .child(left_zone)
            .child(center_zone)
            .child(right_zone)
    }
}

impl Focusable for WorkspaceView {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (dark_mode, active_page, lang, ui_toast) = {
            let state = self.telemetry.read(cx);
            (
                state.dark_mode,
                state.active_page,
                state.resolved_language,
                state.ui_toast.clone(),
            )
        };

        let next_placeholder = Self::search_placeholder(active_page, lang);
        if next_placeholder != self.last_search_placeholder {
            self.last_search_placeholder = next_placeholder;
            self.search_input.update(cx, |input, cx| {
                input.set_placeholder(next_placeholder, window, cx);
            });
        }

        if active_page != self.last_active_page {
            let prev_idx = PRIMARY_PAGES
                .iter()
                .position(|&p| p == self.last_active_page);
            let next_idx = PRIMARY_PAGES.iter().position(|&p| p == active_page);
            self.page_slide_dir = match (prev_idx, next_idx) {
                (Some(a), Some(b)) if b > a => 1.0,
                (Some(a), Some(b)) if b < a => -1.0,
                _ => 0.0,
            };
            self.last_active_page = active_page;
            self.page_transition_epoch = self.page_transition_epoch.wrapping_add(1);
        }

        let theme = ThemePalette::from_dark(dark_mode);
        let radii = gpui_kit::component::window_corner_radii(window, cx);
        let viewport = window.viewport_size();
        let vw = f32::from(viewport.width);
        let vh = f32::from(viewport.height);

        // Panoramic views (`Processes`, `SystemInfo`) sit directly inside one full-width
        // `13px` concentric solid content stage.
        // Split views (`Performance`, `Services`, `Diagnostics`, `Apps`, `Settings`) compose
        // their own floating `13px` Liquid Glass left sidebar + `13px` solid content stage.
        let workspace_body = match active_page {
            ActivePage::Processes => content_stage_sheet(&theme)
                .child(self.processes_view.clone())
                .into_any_element(),
            ActivePage::SystemInfo => content_stage_sheet(&theme)
                .child(self.system_info_view.clone())
                .into_any_element(),
            ActivePage::Performance => div()
                .size_full()
                .child(self.performance_view.clone())
                .into_any_element(),
            ActivePage::Services => div()
                .size_full()
                .child(self.services_view.clone())
                .into_any_element(),
            ActivePage::Diagnostics => div()
                .size_full()
                .child(self.diagnostics_view.clone())
                .into_any_element(),
            ActivePage::Apps => div()
                .size_full()
                .child(self.apps_view.clone())
                .into_any_element(),
            ActivePage::Settings => div()
                .size_full()
                .child(self.settings_view.clone())
                .into_any_element(),
        };

        let transition_epoch = self.page_transition_epoch;
        let slide_dir = self.page_slide_dir;
        let animated_body = if transition_epoch == 0 {
            div()
                .size_full()
                .flex()
                .child(workspace_body)
                .into_any_element()
        } else {
            div()
                .size_full()
                .relative()
                .flex()
                .child(workspace_body)
                .with_animation(
                    ("workspace-page-transition", transition_epoch),
                    Animation::new(Duration::from_millis(160)),
                    move |el, delta| {
                        let ease = cubic_ease_out(delta);
                        let offset_x = slide_dir * (1.0 - ease) * 10.0;
                        let offset_y = if slide_dir == 0.0 {
                            (1.0 - ease) * 5.0
                        } else {
                            0.0
                        };
                        el.left(px(offset_x))
                            .top(px(offset_y))
                            .opacity(0.72 + 0.28 * ease)
                    },
                )
                .into_any_element()
        };

        let is_windowed = radii.top_left > px(0.0)
            || radii.top_right > px(0.0)
            || radii.bottom_left > px(0.0)
            || radii.bottom_right > px(0.0);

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
            .child(self.render_window_topbar(vw, &theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .px(px(7.0))
                    .pb(px(7.0))
                    .flex()
                    .flex_row()
                    .child(animated_body),
            );
        if is_windowed {
            root = root.border_1().border_color(theme.glass_outer_edge);
        }

        if self.update_popover_open {
            let (build_info, install_kind, channel, update_status, third_party_updatable) = {
                let s = self.telemetry.read(cx);
                (
                    s.hub.build_info(),
                    s.hub.install_kind().clone(),
                    s.hub.settings().update_channel,
                    s.update_status.clone(),
                    s.third_party_report
                        .as_ref()
                        .map(|r| {
                            r.items
                                .iter()
                                .filter(|i| {
                                    i.status
                                        == coolview_market::ThirdPartyUpdateStatus::UpdateAvailable
                                })
                                .count()
                        })
                        .unwrap_or(0),
                )
            };
            let entity_close = cx.entity().downgrade();
            let entity_action = cx.entity().downgrade();
            root = root.child(render_update_popover(
                build_info,
                &install_kind,
                channel,
                &update_status,
                third_party_updatable,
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
            let sockets_for_palette = self.telemetry.read(cx).sockets_cache.clone();
            let entity_close = cx.entity().downgrade();
            let entity_select = cx.entity().downgrade();
            root = root.child(render_command_palette(
                &self.palette_query,
                &sockets_for_palette,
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

        if let Some(toast) = ui_toast {
            let toast_accent = if toast.is_error {
                theme.danger
            } else {
                theme.status_healthy
            };
            let toast_bg = theme.elevated_surface;
            let toast_border = if toast.is_error {
                theme.danger.opacity(0.55)
            } else {
                theme.glass_outer_edge
            };
            let toast_icon = if toast.is_error {
                IconName::TriangleAlert
            } else {
                IconName::CircleCheck
            };
            let toast_seq = toast.seq;
            root = root.child(
                div()
                    .id(SharedString::from(format!("workspace-toast-{toast_seq}")))
                    .absolute()
                    .bottom(px(20.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("workspace-toast-pill")
                            .relative()
                            .max_w(px((vw - 48.0).clamp(240.0, 520.0)))
                            .px(px(14.0))
                            .py(px(9.0))
                            .rounded(px(SHAPE_SHEET))
                            .bg(toast_bg)
                            .border_1()
                            .border_color(toast_border)
                            .shadow_lg()
                            .cursor_pointer()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.telemetry.update(cx, |s, cx| {
                                    s.ui_toast = None;
                                    cx.notify();
                                });
                            }))
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left(px(12.0))
                                    .right(px(12.0))
                                    .h(px(1.0))
                                    .bg(theme.glass_specular_rim),
                            )
                            .child(
                                gpui_kit::svg()
                                    .path(toast_icon.path())
                                    .size(px(14.0))
                                    .text_color(toast_accent)
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .text_size(px(crate::theme::TYPE_BODY))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_primary)
                                    .child(toast.message),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .pl(px(4.0))
                                    .text_size(px(12.0))
                                    .text_color(theme.text_muted)
                                    .child(IconName::X),
                            ),
                    ),
            );
        }

        root
    }
}
