use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use coolview_app::{AppLanguage, AppSource, InstalledApp, preview_uninstall_command};
use coolview_core::model::ProcessOrigin;
use coolview_market::{
    CpuArch, EnvCategory, EnvItemStatus, EnvMode, GitHubRateLimit, HostCapabilities,
    InstallMethod, ManagedAppRecord, MarketApp, MarketCategory, MarketOrigin, MarketTask,
    PkgManager, TaskKind, TaskPhase, ThirdPartySoftwareItem, ThirdPartySource,
    ThirdPartyUpdateReport, ThirdPartyUpdateStatus, TrackedTargetKind, filter_curated_catalog,
    format_size_human,
    parse_github_repo_input, preview_install_command, rank_methods_for_host,
};
use coolview_view_logic::{avatar_initials, format_bytes};
use gpui_kit::{
    AnyElement, AppContext, ClipboardItem, Context, Entity, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, Window,
    assets::IconName,
    component::input::{Input, InputState},
    div, hsla, img,
    prelude::FluentBuilder,
    px,
};

use crate::app_icons::resolve_process_icon;
use crate::i18n::t;
use crate::state::TelemetryEntity;
use crate::theme::{
    SHAPE_LG, SHAPE_MD, SHAPE_SHEET, SHAPE_SM, SHAPE_XS, ThemePalette, UiDensity, mono_font_family,
};
use crate::widgets::macos_chrome::{
    animated_sidebar_slot, content_stage_sheet, floating_glass_sidebar, glass_slider_bg,
    sidebar_nav_row, sidebar_section_title, subpage_transition,
};

/// Top-level sub-tabs for the App Center & Environment Manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppCenterTab {
    Discover,
    EnvSetup,
    Installed,
    Updates,
    Tasks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppSourceFilter {
    All,
    SystemPkg,
    Flatpak,
    Snap,
    AppImage,
}

impl AppSourceFilter {
    fn matches(self, source: AppSource) -> bool {
        match self {
            Self::All => true,
            Self::SystemPkg => {
                matches!(source, AppSource::Apt | AppSource::Dnf | AppSource::Pacman)
            }
            Self::Flatpak => matches!(source, AppSource::Flatpak),
            Self::Snap => matches!(source, AppSource::Snap),
            Self::AppImage => matches!(source, AppSource::AppImage | AppSource::LocalDesktop),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskFilter {
    All,
    Running,
    Failed,
}

impl TaskFilter {
    fn matches(self, phase: TaskPhase) -> bool {
        match self {
            Self::All => true,
            Self::Running => phase == TaskPhase::Running,
            Self::Failed => phase == TaskPhase::Failed,
        }
    }
}

/// App Center & Environment Manager — 4-tab unified hub combining:
/// 1. Discover (Curated 56-App Market + Flathub Search + GitHub Direct Install)
/// 2. Env Setup (25-item System, Languages & Frameworks Provisioner)
/// 3. Installed (Native Linux Desktop App Inventory & Safe Uninstaller)
/// 4. Tasks (Live Streaming Logs & Coolview-Managed AppImages)
pub struct AppsView {
    telemetry: TelemetryEntity,
    active_tab: AppCenterTab,
    last_active_tab: AppCenterTab,
    subpage_epoch: u64,
    search_query: String,

    // Discover state
    market_category: Option<MarketCategory>,
    selected_market_app: Option<MarketApp>,
    selected_method_idx: usize,

    // EnvSetup state
    env_category: Option<EnvCategory>,

    // Installed / Uninstaller state
    source_filter: AppSourceFilter,
    sort_by_size: bool,
    selected_id: Option<String>,
    remove_residuals: bool,
    confirm_target: Option<InstalledApp>,

    // Tasks / Terminal console state
    selected_task_id: Option<u64>,
    task_filter: TaskFilter,
    managed_apps_expanded: bool,
    console_scroll_handle: ScrollHandle,
    last_console_task_id: Option<u64>,
    last_console_log_len: usize,

    // Third-party / GitHub Updates state
    selected_update_ids: HashSet<String>,
    expanded_release_notes: HashSet<String>,
    up_to_date_expanded: bool,
    updates_auto_scanned: bool,
    track_modal_open: bool,
    track_repo_input: Entity<InputState>,
    track_path_input: Entity<InputState>,
    track_target_kind: TrackedTargetKind,
    track_modal_error: Option<String>,
    bind_target: Option<ThirdPartySoftwareItem>,
    bind_repo_input: Entity<InputState>,
    bind_modal_error: Option<String>,

    // Transient clipboard feedback key
    copied_key: Option<String>,

    // Reactive market icon download watcher
    icon_poll_active: bool,
    last_icon_rev: u64,
}

impl AppsView {
    pub fn new(telemetry: TelemetryEntity, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let track_repo_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("owner/repo or https://github.com/owner/repo")
        });
        let track_path_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("~/Applications/App.AppImage (optional)")
        });
        let bind_repo_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("owner/repo or https://github.com/owner/repo")
        });
        Self {
            telemetry,
            active_tab: AppCenterTab::Discover,
            last_active_tab: AppCenterTab::Discover,
            subpage_epoch: 0,
            search_query: String::new(),
            market_category: None,
            selected_market_app: None,
            selected_method_idx: 0,
            env_category: None,
            source_filter: AppSourceFilter::All,
            sort_by_size: true,
            selected_id: None,
            remove_residuals: false,
            confirm_target: None,
            selected_task_id: None,
            task_filter: TaskFilter::All,
            managed_apps_expanded: true,
            console_scroll_handle: ScrollHandle::new(),
            last_console_task_id: None,
            last_console_log_len: 0,
            selected_update_ids: HashSet::new(),
            expanded_release_notes: HashSet::new(),
            up_to_date_expanded: false,
            updates_auto_scanned: false,
            track_modal_open: false,
            track_repo_input,
            track_path_input,
            track_target_kind: TrackedTargetKind::AppImage,
            track_modal_error: None,
            bind_target: None,
            bind_repo_input,
            bind_modal_error: None,
            copied_key: None,
            icon_poll_active: false,
            last_icon_rev: crate::market_icons::icon_revision(),
        }
    }

    fn ensure_icon_poll(&mut self, cx: &mut Context<Self>) {
        if self.icon_poll_active || !crate::market_icons::has_pending_downloads() {
            return;
        }
        self.icon_poll_active = true;
        self.last_icon_rev = crate::market_icons::icon_revision();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
                let rev = crate::market_icons::icon_revision();
                let pending = crate::market_icons::has_pending_downloads();
                let keep_going = this
                    .update(cx, |view, cx| {
                        if rev != view.last_icon_rev {
                            view.last_icon_rev = rev;
                            cx.notify();
                        }
                        if !pending {
                            view.icon_poll_active = false;
                            false
                        } else {
                            true
                        }
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn set_search(&mut self, query: String, cx: &mut Context<Self>) {
        self.search_query = query.clone();
        let trimmed = query.trim().to_string();

        if self.active_tab == AppCenterTab::Discover {
            if trimmed.len() >= 2 && parse_github_repo_input(&trimmed).is_none() {
                let expected = self.search_query.clone();
                let search_q = trimmed;
                cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(350))
                        .await;
                    let _ = this.update(cx, |view, cx| {
                        if view.active_tab == AppCenterTab::Discover
                            && view.search_query == expected
                        {
                            let q = search_q.clone();
                            view.telemetry.update(cx, |state, cx| {
                                state.search_flathub_async(q, cx);
                            });
                        }
                    });
                })
                .detach();
            } else if trimmed.len() < 2 {
                self.telemetry.update(cx, |state, cx| {
                    if !state.market_flathub_results.is_empty() || state.market_flathub_loading {
                        state.search_flathub_async(String::new(), cx);
                    }
                    if trimmed.is_empty()
                        && (!state.market_github_results.is_empty()
                            || state.market_github_error.is_some())
                    {
                        state.search_github_apps_async(String::new(), cx);
                    }
                });
            }
        }

        cx.notify();
    }

    fn copy_with_feedback(&mut self, key: String, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied_key = Some(key.clone());
        cx.notify();
        cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1600))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.copied_key.as_deref() == Some(key.as_str()) {
                    view.copied_key = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn fallback_host_caps() -> HostCapabilities {
        HostCapabilities {
            arch: CpuArch::current(),
            pkg_manager: PkgManager::Unknown,
            distro_id: String::new(),
            session_type: String::new(),
            desktop_env: String::new(),
            has_flatpak: false,
            has_flathub_remote: false,
            has_pkexec: false,
            has_curl: false,
            has_npm: false,
            has_uv: false,
            has_pipx: false,
        }
    }

    fn source_badge_spec(source: AppSource, theme: &ThemePalette) -> (&'static str, Hsla, Hsla) {
        match source {
            AppSource::Apt => ("APT", theme.cpu_blue, theme.cpu_blue_fill),
            AppSource::Dnf => ("DNF", theme.mem_violet, theme.mem_violet_fill),
            AppSource::Pacman => ("Pacman", theme.net_cyan, theme.net_cyan_fill),
            AppSource::Flatpak => ("Flatpak", theme.gpu_emerald, theme.gpu_emerald_fill),
            AppSource::Snap => ("Snap", theme.disk_amber, theme.disk_amber_fill),
            AppSource::AppImage => (
                "AppImage",
                theme.accent,
                theme
                    .accent
                    .opacity(if theme.is_dark { 0.16 } else { 0.11 }),
            ),
            AppSource::LocalDesktop => ("Desktop", theme.text_secondary, theme.surface_high),
        }
    }

    fn origin_badge_spec(origin: MarketOrigin, theme: &ThemePalette) -> (&'static str, Hsla, Hsla) {
        match origin {
            MarketOrigin::GitHub => (origin.badge(), theme.mem_violet, theme.mem_violet_fill),
            MarketOrigin::Flathub => (origin.badge(), theme.gpu_emerald, theme.gpu_emerald_fill),
            MarketOrigin::Official => (origin.badge(), theme.cpu_blue, theme.cpu_blue_fill),
            MarketOrigin::System => (origin.badge(), theme.net_cyan, theme.net_cyan_fill),
        }
    }

    fn format_stars(stars: u64) -> String {
        if stars >= 1000 {
            format!("{:.1}k stars", stars as f64 / 1000.0)
        } else {
            format!("{stars} stars")
        }
    }

    fn now_unix_secs() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    fn format_elapsed(
        started_at_unix: u64,
        finished_at_unix: Option<u64>,
        now_unix: u64,
    ) -> String {
        if started_at_unix == 0 {
            return "--".to_string();
        }
        let end = finished_at_unix.unwrap_or(now_unix).max(started_at_unix);
        let secs = end.saturating_sub(started_at_unix);
        if secs < 60 {
            format!("{secs}s")
        } else if secs < 3600 {
            format!("{}m {}s", secs / 60, secs % 60)
        } else {
            format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
        }
    }

    fn format_relative_time(unix_ts: u64, now_unix: u64, lang: AppLanguage) -> String {
        if unix_ts == 0 {
            return t(lang, "刚刚", "Just now").to_string();
        }
        let diff = now_unix.saturating_sub(unix_ts);
        if diff < 10 {
            t(lang, "刚刚", "Just now").to_string()
        } else if diff < 60 {
            if lang.is_zh() {
                format!("{diff}秒前")
            } else {
                format!("{diff}s ago")
            }
        } else if diff < 3600 {
            let mins = diff / 60;
            if lang.is_zh() {
                format!("{mins}分钟前")
            } else {
                format!("{mins}m ago")
            }
        } else if diff < 86_400 {
            let hours = diff / 3600;
            if lang.is_zh() {
                format!("{hours}小时前")
            } else {
                format!("{hours}h ago")
            }
        } else {
            let days = diff / 86_400;
            if lang.is_zh() {
                format!("{days}天前")
            } else {
                format!("{days}d ago")
            }
        }
    }

    fn log_line_color(line: &str, theme: &ThemePalette) -> Hsla {
        let trimmed = line.trim_start();
        if trimmed.starts_with("$ ") || trimmed.starts_with("→ ") {
            theme.accent
        } else if trimmed.starts_with("✓ ") {
            theme.status_healthy
        } else if trimmed.starts_with("⚠ ") {
            theme.status_warning
        } else if trimmed.starts_with("✕ ") || trimmed.starts_with("⏹ ") {
            theme.status_critical
        } else {
            let lower = trimmed.to_ascii_lowercase();
            if lower.contains("error:") || lower.contains("failed") {
                theme.status_critical
            } else {
                theme.text_secondary
            }
        }
    }

    fn log_line_weight(line: &str) -> FontWeight {
        let trimmed = line.trim_start();
        if trimmed.starts_with("$ ")
            || trimmed.starts_with("✓ ")
            || trimmed.starts_with("⚠ ")
            || trimmed.starts_with("✕ ")
            || trimmed.starts_with("⏹ ")
        {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        }
    }

    fn is_market_app_installed(
        app: &MarketApp,
        installed: &[InstalledApp],
        managed: &[ManagedAppRecord],
        detected_bins: &HashSet<String>,
    ) -> bool {
        if app
            .detect_bin
            .as_ref()
            .is_some_and(|b| detected_bins.contains(b))
        {
            return true;
        }
        if managed
            .iter()
            .any(|m| m.app_id == app.id || m.name.eq_ignore_ascii_case(&app.name))
        {
            return true;
        }
        installed.iter().any(|inst| {
            if let Some(fp) = app.detect_flatpak.as_deref()
                && (inst.id.eq_ignore_ascii_case(fp) || inst.package_name.eq_ignore_ascii_case(fp))
            {
                return true;
            }
            if let Some(bin) = app.detect_bin.as_deref() {
                if inst.package_name.eq_ignore_ascii_case(bin) || inst.id.eq_ignore_ascii_case(bin)
                {
                    return true;
                }
                if let Some(exec) = inst.exec_path.as_deref() {
                    let exec_name = exec
                        .rsplit('/')
                        .next()
                        .unwrap_or(exec)
                        .split_whitespace()
                        .next()
                        .unwrap_or("");
                    if exec_name.eq_ignore_ascii_case(bin) {
                        return true;
                    }
                }
            }
            inst.name.eq_ignore_ascii_case(&app.name)
                || inst.package_name.eq_ignore_ascii_case(&app.id)
        })
    }

    fn render_chip(
        label: impl Into<SharedString>,
        fg: Hsla,
        bg: Hsla,
        use_mono: bool,
    ) -> impl IntoElement {
        let mut chip = div()
            .h(px(20.0))
            .px(px(6.5))
            .rounded(px(SHAPE_XS))
            .bg(bg)
            .border_1()
            .border_color(fg.opacity(0.20))
            .flex()
            .items_center()
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .flex_shrink_0()
            .whitespace_nowrap();
        if use_mono {
            chip = chip.font_family(mono_font_family());
        }
        chip.child(label.into())
    }

    fn render_icon(icon: IconName, size_px: f32, color: Hsla) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .text_size(px(size_px))
            .text_color(color)
            .child(icon)
    }

    fn render_icon_chip(
        icon: IconName,
        label: impl Into<SharedString>,
        fg: Hsla,
        bg: Hsla,
        use_mono: bool,
    ) -> impl IntoElement {
        let mut chip = div()
            .h(px(20.0))
            .px(px(6.5))
            .rounded(px(SHAPE_XS))
            .bg(bg)
            .border_1()
            .border_color(fg.opacity(0.20))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .flex_shrink_0()
            .whitespace_nowrap();
        if use_mono {
            chip = chip.font_family(mono_font_family());
        }
        chip.child(Self::render_icon(icon, 11.0, fg))
            .child(label.into())
    }

    fn render_task_phase_chip(
        phase: TaskPhase,
        lang: AppLanguage,
        theme: &ThemePalette,
    ) -> AnyElement {
        match phase {
            TaskPhase::Running => div()
                .h(px(20.0))
                .px(px(6.5))
                .rounded(px(SHAPE_XS))
                .bg(theme
                    .accent
                    .opacity(if theme.is_dark { 0.16 } else { 0.11 }))
                .border_1()
                .border_color(theme.accent.opacity(0.20))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.5))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.accent)
                .flex_shrink_0()
                .whitespace_nowrap()
                .child(
                    div()
                        .w(px(5.5))
                        .h(px(5.5))
                        .rounded_full()
                        .bg(theme.accent)
                        .flex_shrink_0(),
                )
                .child(t(lang, "运行中", "Running"))
                .into_any_element(),
            TaskPhase::Succeeded => Self::render_icon_chip(
                IconName::Check,
                t(lang, "完成", "Done"),
                theme.status_healthy,
                theme.status_healthy_bg,
                false,
            )
            .into_any_element(),
            TaskPhase::Failed => Self::render_icon_chip(
                IconName::X,
                t(lang, "失败", "Failed"),
                theme.status_critical,
                theme.err_container,
                false,
            )
            .into_any_element(),
            TaskPhase::Cancelled => Self::render_icon_chip(
                IconName::Pause,
                t(lang, "已取消", "Cancelled"),
                theme.text_muted,
                theme.surface_high,
                false,
            )
            .into_any_element(),
        }
    }

    fn render_app_icon(app: &InstalledApp, size_px: f32, theme: &ThemePalette) -> AnyElement {
        let resolved_path = app
            .icon_name
            .as_deref()
            .and_then(crate::app_icons::resolve_icon_name)
            .or_else(|| {
                let origin = ProcessOrigin::DesktopApp {
                    app_id: app.id.clone(),
                };
                resolve_process_icon(&app.name, &app.package_name, &origin)
            })
            .or_else(|| {
                crate::market_icons::resolve_or_fetch_market_icon(
                    &app.package_name,
                    None,
                    &app.name,
                    &app.package_name,
                )
            });

        let radius = (size_px * 0.24).clamp(6.0, 11.0);
        if let Some(path) = resolved_path {
            return div()
                .w(px(size_px))
                .h(px(size_px))
                .flex_shrink_0()
                .rounded(px(radius))
                .bg(theme.surface_lowest)
                .border_1()
                .border_color(theme.border_subtle)
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .child(img(path).w(px(size_px)).h(px(size_px)))
                .into_any_element();
        }

        let font_sz = (size_px * 0.42).clamp(10.0, 15.0);
        let initials = avatar_initials(&app.name);
        div()
            .w(px(size_px))
            .h(px(size_px))
            .flex_shrink_0()
            .rounded(px(radius))
            .bg(theme.avatar_color(&app.name))
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(font_sz))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(0.0, 0.0, 1.0, 0.96))
            .child(SharedString::from(initials))
            .into_any_element()
    }

    fn render_market_icon(app: &MarketApp, size_px: f32, theme: &ThemePalette) -> AnyElement {
        let radius = (size_px * 0.24).clamp(6.0, 11.0);
        let fallback_bin = app.detect_bin.as_deref().unwrap_or(&app.icon_hint);
        if let Some(path) = crate::market_icons::resolve_or_fetch_market_icon(
            &app.id,
            app.icon_url.as_deref(),
            &app.name,
            fallback_bin,
        ) {
            return div()
                .w(px(size_px))
                .h(px(size_px))
                .flex_shrink_0()
                .rounded(px(radius))
                .bg(theme.surface_lowest)
                .border_1()
                .border_color(theme.border_subtle)
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .child(img(path).w(px(size_px)).h(px(size_px)))
                .into_any_element();
        }

        let font_sz = (size_px * 0.42).clamp(10.0, 16.0);
        let initials = avatar_initials(&app.name);
        div()
            .w(px(size_px))
            .h(px(size_px))
            .flex_shrink_0()
            .rounded(px(radius))
            .bg(theme.avatar_color(&app.name))
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(font_sz))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(0.0, 0.0, 1.0, 0.96))
            .child(SharedString::from(initials))
            .into_any_element()
    }

    // -------------------------------------------------------------------------
    // macOS 27 Floating Liquid Glass Left Secondary Sidebar
    // -------------------------------------------------------------------------

    fn market_category_icon(cat: MarketCategory) -> IconName {
        match cat {
            MarketCategory::AiAgents => IconName::Bot,
            MarketCategory::DevTools => IconName::Terminal,
            MarketCategory::BrowsersNet => IconName::Network,
            MarketCategory::Social => IconName::Activity,
            MarketCategory::Productivity => IconName::Zap,
            MarketCategory::MediaCreative => IconName::Palette,
            MarketCategory::Gaming => IconName::Play,
            MarketCategory::SystemUtils => IconName::Settings,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_glass_sidebar(
        &self,
        caps: Option<&HostCapabilities>,
        env_ready: usize,
        env_total: usize,
        installed_count: usize,
        updatable_count: usize,
        tracked_count: usize,
        include_toolchains: bool,
        running_tasks: usize,
        failed_tasks: usize,
        total_tasks: usize,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active_tab = self.active_tab;

        let env_badge = if env_total > 0 {
            Some((
                format!("{env_ready}/{env_total}"),
                theme.text_secondary,
                theme.surface_high,
            ))
        } else {
            None
        };

        let installed_badge = Some((
            installed_count.to_string(),
            theme.text_secondary,
            theme.surface_high,
        ));

        let updates_badge = if updatable_count > 0 {
            Some((
                updatable_count.to_string(),
                theme.accent,
                theme.cpu_blue_fill,
            ))
        } else if tracked_count > 0 {
            Some((
                tracked_count.to_string(),
                theme.text_secondary,
                theme.surface_high,
            ))
        } else {
            None
        };

        let tasks_badge = if running_tasks > 0 {
            Some((
                format!("{running_tasks}/{total_tasks}"),
                theme.accent,
                theme.cpu_blue_fill,
            ))
        } else if total_tasks > 0 {
            Some((
                total_tasks.to_string(),
                theme.text_secondary,
                theme.surface_high,
            ))
        } else {
            None
        };

        let mut inner = div()
            .id("apps-sidebar-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(9.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            // Section 1: App Center primary sections
            .child(sidebar_section_title(
                t(lang, "应用中心", "App Center"),
                theme,
            ))
            .child(
                sidebar_nav_row(
                    "apps-sb-tab-discover",
                    IconName::Package,
                    t(lang, "探索商店", "Discover"),
                    None,
                    active_tab == AppCenterTab::Discover,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.active_tab != AppCenterTab::Discover {
                        this.active_tab = AppCenterTab::Discover;
                        cx.notify();
                    }
                })),
            )
            .child(
                sidebar_nav_row(
                    "apps-sb-tab-env",
                    IconName::Terminal,
                    t(lang, "基础与环境", "Env Setup"),
                    env_badge,
                    active_tab == AppCenterTab::EnvSetup,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.active_tab != AppCenterTab::EnvSetup {
                        this.active_tab = AppCenterTab::EnvSetup;
                        cx.notify();
                    }
                })),
            )
            .child(
                sidebar_nav_row(
                    "apps-sb-tab-installed",
                    IconName::Box,
                    t(lang, "已安装", "Installed"),
                    installed_badge,
                    active_tab == AppCenterTab::Installed,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.active_tab != AppCenterTab::Installed {
                        this.active_tab = AppCenterTab::Installed;
                        cx.notify();
                    }
                })),
            )
            .child(
                sidebar_nav_row(
                    "apps-sb-tab-updates",
                    IconName::RefreshCw,
                    t(lang, "第三方更新", "Updates"),
                    updates_badge,
                    active_tab == AppCenterTab::Updates,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.active_tab != AppCenterTab::Updates {
                        this.active_tab = AppCenterTab::Updates;
                        cx.notify();
                    }
                })),
            )
            .child(
                sidebar_nav_row(
                    "apps-sb-tab-tasks",
                    IconName::Activity,
                    t(lang, "任务与日志", "Tasks"),
                    tasks_badge,
                    active_tab == AppCenterTab::Tasks,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.active_tab != AppCenterTab::Tasks {
                        this.active_tab = AppCenterTab::Tasks;
                        cx.notify();
                    }
                })),
            )
            // Subtle divider before Section 2
            .child(
                div()
                    .h(px(1.0))
                    .mx(px(6.0))
                    .my(px(8.0))
                    .bg(theme.border_subtle),
            );

        // Section 2: Dynamic contextual sub-categories
        match active_tab {
            AppCenterTab::Discover => {
                inner = inner
                    .child(sidebar_section_title(
                        t(lang, "应用分类", "Categories"),
                        theme,
                    ))
                    .child(
                        sidebar_nav_row(
                            "apps-sb-cat-all",
                            IconName::Layers,
                            t(lang, "全部应用", "All Apps"),
                            None,
                            self.market_category.is_none(),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.market_category = None;
                            cx.notify();
                        })),
                    );
                for (idx, cat) in MarketCategory::ALL.into_iter().enumerate() {
                    let active = self.market_category == Some(cat);
                    inner = inner.child(
                        sidebar_nav_row(
                            ("apps-sb-cat", idx),
                            Self::market_category_icon(cat),
                            cat.label(lang.is_zh()),
                            None,
                            active,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.market_category = Some(cat);
                            cx.notify();
                        })),
                    );
                }
            }
            AppCenterTab::EnvSetup => {
                let env_cats = [
                    (
                        EnvCategory::SystemEssentials,
                        IconName::Settings,
                        EnvCategory::SystemEssentials.label(lang.is_zh()),
                    ),
                    (
                        EnvCategory::LanguageRuntimes,
                        IconName::Terminal,
                        EnvCategory::LanguageRuntimes.label(lang.is_zh()),
                    ),
                    (
                        EnvCategory::FrameworksGuided,
                        IconName::Package,
                        EnvCategory::FrameworksGuided.label(lang.is_zh()),
                    ),
                ];
                inner = inner
                    .child(sidebar_section_title(
                        t(lang, "环境分类", "Environments"),
                        theme,
                    ))
                    .child(
                        sidebar_nav_row(
                            "apps-sb-env-all",
                            IconName::Layers,
                            t(lang, "全部环境", "All"),
                            None,
                            self.env_category.is_none(),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.env_category = None;
                            cx.notify();
                        })),
                    );
                for (idx, (cat, icon, label)) in env_cats.into_iter().enumerate() {
                    let active = self.env_category == Some(cat);
                    inner = inner.child(
                        sidebar_nav_row(("apps-sb-env-cat", idx), icon, label, None, active, theme)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.env_category = Some(cat);
                                cx.notify();
                            })),
                    );
                }
            }
            AppCenterTab::Installed => {
                let sources = [
                    (
                        AppSourceFilter::All,
                        IconName::Layers,
                        t(lang, "全部", "All"),
                    ),
                    (
                        AppSourceFilter::SystemPkg,
                        IconName::Package,
                        t(lang, "系统包", "System"),
                    ),
                    (AppSourceFilter::Flatpak, IconName::Box, "Flatpak"),
                    (AppSourceFilter::Snap, IconName::Zap, "Snap"),
                    (
                        AppSourceFilter::AppImage,
                        IconName::HardDrive,
                        t(lang, "AppImage / 本地", "AppImage / Local"),
                    ),
                ];
                inner = inner.child(sidebar_section_title(t(lang, "安装来源", "Sources"), theme));
                for (idx, (filter, icon, label)) in sources.into_iter().enumerate() {
                    let active = self.source_filter == filter;
                    inner = inner.child(
                        sidebar_nav_row(("apps-sb-source", idx), icon, label, None, active, theme)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.source_filter = filter;
                                cx.notify();
                            })),
                    );
                }
            }
            AppCenterTab::Tasks => {
                let task_filters = [
                    (
                        TaskFilter::All,
                        IconName::Layers,
                        t(lang, "全部任务", "All"),
                        (total_tasks > 0).then(|| {
                            (
                                total_tasks.to_string(),
                                theme.text_secondary,
                                theme.surface_high,
                            )
                        }),
                    ),
                    (
                        TaskFilter::Running,
                        IconName::Play,
                        t(lang, "进行中", "Running"),
                        (running_tasks > 0).then(|| {
                            (running_tasks.to_string(), theme.accent, theme.cpu_blue_fill)
                        }),
                    ),
                    (
                        TaskFilter::Failed,
                        IconName::TriangleAlert,
                        t(lang, "失败", "Failed"),
                        (failed_tasks > 0).then(|| {
                            (
                                failed_tasks.to_string(),
                                theme.status_critical,
                                theme.err_container,
                            )
                        }),
                    ),
                ];
                inner = inner.child(sidebar_section_title(t(lang, "任务状态", "Status"), theme));
                for (idx, (filter, icon, label, badge)) in task_filters.into_iter().enumerate() {
                    let active = self.task_filter == filter;
                    inner = inner.child(
                        sidebar_nav_row(
                            ("apps-sb-task-filter", idx),
                            icon,
                            label,
                            badge,
                            active,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.task_filter = filter;
                            cx.notify();
                        })),
                    );
                }
            }
            AppCenterTab::Updates => {
                inner = inner
                    .child(sidebar_section_title(
                        t(lang, "扫描范围", "Scan Scope"),
                        theme,
                    ))
                    .child(
                        sidebar_nav_row(
                            "apps-sb-upd-toolchains",
                            IconName::Terminal,
                            t(lang, "Cargo / CLI 工具链", "Cargo / CLI Tools"),
                            Some((
                                if include_toolchains {
                                    t(lang, "开", "On")
                                } else {
                                    t(lang, "关", "Off")
                                }
                                .to_string(),
                                if include_toolchains {
                                    theme.status_healthy
                                } else {
                                    theme.text_muted
                                },
                                if include_toolchains {
                                    theme.status_healthy_bg
                                } else {
                                    theme.surface_high
                                },
                            )),
                            include_toolchains,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.telemetry.update(cx, |s, cx| {
                                s.set_third_party_include_toolchains(!include_toolchains, cx);
                            });
                        })),
                    )
                    .child(
                        sidebar_nav_row(
                            "apps-sb-upd-add",
                            IconName::Download,
                            t(lang, "+ 追踪 GitHub 仓库", "+ Track GitHub Repo"),
                            None,
                            false,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_track_modal(window, cx);
                        })),
                    );
            }
        }

        let caps_text = if let Some(c) = caps {
            let mut parts: Vec<&str> = vec![c.arch.as_str(), c.pkg_manager.label()];
            if c.has_flatpak {
                parts.push("Flatpak");
            }
            parts.join(" · ")
        } else {
            t(lang, "检测中…", "Detecting…").to_string()
        };

        let caps_ready = caps.is_some();
        let caps_dot_color = if caps_ready {
            theme.status_healthy
        } else {
            theme.text_muted
        };

        floating_glass_sidebar(208.0, theme).child(inner).child(
            div()
                .flex_shrink_0()
                .px(px(9.0))
                .py(px(8.0))
                .border_t_1()
                .border_color(theme.border_subtle)
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(5.5))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_lowest)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .font_family(mono_font_family())
                        .text_size(px(10.5))
                        .text_color(theme.text_secondary)
                        .child(
                            div()
                                .w(px(5.5))
                                .h(px(5.5))
                                .rounded_full()
                                .bg(caps_dot_color)
                                .flex_shrink_0(),
                        )
                        .child(Self::render_icon(IconName::Monitor, 11.0, theme.text_muted))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(SharedString::from(caps_text)),
                        ),
                ),
        )
    }

    // -------------------------------------------------------------------------
    // Compact Top Segmented Sub-Tab Bar (shown when sidebar is collapsed/narrow)
    // -------------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn render_sub_tab_bar(
        &self,
        caps: Option<&HostCapabilities>,
        env_ready: usize,
        env_total: usize,
        installed_count: usize,
        updatable_count: usize,
        running_tasks: usize,
        total_tasks: usize,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active_tab = self.active_tab;
        let hover_bg = theme.surface_high;
        let hover_fg = theme.text_primary;

        let env_label = if env_total > 0 {
            format!(
                "{} {env_ready}/{env_total}",
                t(lang, "基础与环境", "Env Setup")
            )
        } else {
            t(lang, "基础与环境", "Env Setup").to_string()
        };

        let installed_label = format!(
            "{} ({installed_count})",
            t(lang, "已安装与卸载", "Installed")
        );

        let updates_label = if updatable_count > 0 {
            format!("{} ({updatable_count})", t(lang, "第三方更新", "Updates"))
        } else {
            t(lang, "第三方更新", "Updates").to_string()
        };

        let tasks_label = if running_tasks > 0 {
            format!("{} ({running_tasks})", t(lang, "任务与日志", "Tasks"))
        } else if total_tasks > 0 {
            format!("{} ({total_tasks})", t(lang, "任务与日志", "Tasks"))
        } else {
            t(lang, "任务与日志", "Tasks").to_string()
        };

        let tabs = [
            (
                AppCenterTab::Discover,
                t(lang, "探索商店", "Discover").to_string(),
                false,
            ),
            (AppCenterTab::EnvSetup, env_label, false),
            (AppCenterTab::Installed, installed_label, false),
            (AppCenterTab::Updates, updates_label, updatable_count > 0),
            (AppCenterTab::Tasks, tasks_label, running_tasks > 0),
        ];

        let segmented = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .p(px(3.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.pill_track_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .gap(px(3.0))
            .children(
                tabs.into_iter()
                    .enumerate()
                    .map(|(idx, (tab, label, highlight))| {
                        let is_active = active_tab == tab;
                        let fg = if is_active {
                            theme.text_primary
                        } else if highlight {
                            theme.accent
                        } else {
                            theme.text_secondary
                        };

                        let mut btn = div()
                            .id(("app-center-subtab", idx))
                            .h(px(28.0))
                            .px(px(12.0))
                            .rounded(px(SHAPE_SM))
                            .border_1()
                            .border_color(if is_active {
                                theme.border_subtle
                            } else if highlight {
                                theme.accent.opacity(0.28)
                            } else {
                                theme.transparent
                            })
                            .cursor_pointer()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .text_size(px(12.5))
                            .whitespace_nowrap()
                            .font_weight(if is_active || highlight {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .when(is_active, |s| s.bg(glass_slider_bg(theme)))
                            .when(is_active && !theme.is_dark, |s| s.shadow_xs())
                            .when(!is_active && highlight, |s| {
                                s.bg(theme
                                    .accent
                                    .opacity(if theme.is_dark { 0.16 } else { 0.11 }))
                            })
                            .text_color(fg)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.active_tab != tab {
                                    this.active_tab = tab;
                                    cx.notify();
                                }
                            }));

                        if !is_active {
                            btn = btn.hover(move |s| {
                                if highlight {
                                    s.bg(hover_bg)
                                } else {
                                    s.bg(hover_bg).text_color(hover_fg)
                                }
                            });
                        }

                        btn.children(highlight.then(|| {
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(theme.accent)
                                .flex_shrink_0()
                        }))
                        .child(SharedString::from(label))
                    }),
            );

        let caps_badge_text = if let Some(c) = caps {
            let mut parts: Vec<&str> = vec![c.arch.as_str(), c.pkg_manager.label()];
            if c.has_flatpak {
                parts.push("Flatpak");
            }
            parts.join(" · ")
        } else {
            t(lang, "正在检测宿主能力…", "Detecting host…").to_string()
        };

        div()
            .flex_shrink_0()
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(segmented)
            .child(
                div()
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.surface_high)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.5))
                    .font_family(mono_font_family())
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_secondary)
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .child(Self::render_icon(IconName::Monitor, 11.5, theme.text_muted))
                    .child(SharedString::from(caps_badge_text)),
            )
    }

    // -------------------------------------------------------------------------
    // Sub-Tab 1: Discover (Curated 56-App Market + Flathub + GitHub)
    // -------------------------------------------------------------------------

    fn render_market_category_bar(
        &self,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let current = self.market_category;
        let hover_bg = theme.surface_high;
        let hover_border = theme.border_subtle;
        let hover_fg = theme.text_primary;

        let mut items: Vec<(Option<MarketCategory>, &'static str)> =
            Vec::with_capacity(1 + MarketCategory::ALL.len());
        items.push((None, t(lang, "全部", "All")));
        for cat in MarketCategory::ALL {
            items.push((Some(cat), cat.label(lang.is_zh())));
        }

        div()
            .flex_shrink_0()
            .py(px(2.0))
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .children(items.into_iter().enumerate().map(|(idx, (cat, label))| {
                let active = current == cat;
                let mut chip = div()
                    .id(("market-cat-chip", idx))
                    .h(px(28.0))
                    .px(px(11.0))
                    .rounded(px(SHAPE_SM))
                    .border_1()
                    .border_color(if active {
                        theme.border_subtle
                    } else {
                        theme.transparent
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .whitespace_nowrap()
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .when(active, |s| s.bg(glass_slider_bg(theme)))
                    .when(active && !theme.is_dark, |s| s.shadow_xs())
                    .text_color(if active {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.market_category = cat;
                        cx.notify();
                    }));

                if !active {
                    chip = chip.hover(move |s| {
                        s.bg(hover_bg)
                            .border_color(hover_border)
                            .text_color(hover_fg)
                    });
                }

                chip.child(label)
            }))
    }

    fn render_github_action_banner(
        &self,
        github_loading: bool,
        github_error: Option<&str>,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let trimmed = self.search_query.trim();
        if trimmed.is_empty() && github_error.is_none() {
            return None;
        }

        let mut container = div().flex_shrink_0().flex().flex_col().gap(px(8.0));

        if !trimmed.is_empty() {
            let query_owned = trimmed.to_string();
            let btn_hover = theme.surface_high;
            let btn_hover_border = theme.border_strong;

            if let Some((owner, repo)) = parse_github_repo_input(trimmed) {
                let title = if lang.is_zh() {
                    format!("检测到 GitHub 仓库：{owner}/{repo}")
                } else {
                    format!("GitHub Repository Detected: {owner}/{repo}")
                };
                let subtitle = t(
                    lang,
                    "点击直接解析最新 Release 的 AppImage / .deb / .rpm 安装包",
                    "Resolve the latest Release asset (AppImage / .deb / .rpm) for this host",
                );
                let btn_label = if github_loading {
                    t(lang, "正在解析 Release…", "Resolving Release…")
                } else {
                    t(lang, "解析并加载", "Resolve & Load")
                };

                container = container.child(
                    div()
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme
                            .accent
                            .opacity(if theme.is_dark { 0.16 } else { 0.10 }))
                        .border_1()
                        .border_color(theme.accent.opacity(0.32))
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child(SharedString::from(title)),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(theme.text_secondary)
                                        .child(subtitle),
                                ),
                        )
                        .child(
                            div()
                                .id("market-github-direct-resolve")
                                .px(px(14.0))
                                .py(px(6.5))
                                .rounded(px(SHAPE_SM))
                                .border_1()
                                .border_color(theme.border_subtle)
                                .cursor_pointer()
                                .bg(theme.surface_container)
                                .hover(move |s| s.bg(btn_hover).border_color(btn_hover_border))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .whitespace_nowrap()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let q = query_owned.clone();
                                    this.telemetry.update(cx, |state, cx| {
                                        state.search_github_apps_async(q, cx);
                                    });
                                }))
                                .child(btn_label),
                        ),
                );
            } else {
                let btn_label = if github_loading {
                    t(lang, "正在搜索 GitHub…", "Searching GitHub…")
                } else {
                    t(
                        lang,
                        "在 GitHub 搜索开源应用",
                        "Search GitHub Open-Source Apps",
                    )
                };
                let hint = if lang.is_zh() {
                    format!(
                        "找不到想要的应用？可按需搜索 GitHub 开源项目「{trimmed}」或直接输入 owner/repo"
                    )
                } else {
                    format!(
                        "Need more open-source apps? Search GitHub for \"{trimmed}\" or enter owner/repo"
                    )
                };

                container = container.child(
                    div()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.5))
                                .text_color(theme.text_secondary)
                                .child(SharedString::from(hint)),
                        )
                        .child(
                            div()
                                .id("market-github-search-btn")
                                .px(px(13.0))
                                .py(px(5.5))
                                .rounded(px(SHAPE_SM))
                                .border_1()
                                .border_color(theme.border_subtle)
                                .cursor_pointer()
                                .bg(theme.surface_container)
                                .hover(move |s| s.bg(btn_hover).border_color(btn_hover_border))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .whitespace_nowrap()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let q = query_owned.clone();
                                    this.telemetry.update(cx, |state, cx| {
                                        state.search_github_apps_async(q, cx);
                                    });
                                }))
                                .child(btn_label),
                        ),
                );
            }
        }

        if let Some(err) = github_error {
            container = container.child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.err_container)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(12.5))
                    .text_color(theme.status_critical)
                    .child(Self::render_icon(
                        IconName::TriangleAlert,
                        13.5,
                        theme.status_critical,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(SharedString::from(err.to_string())),
                    ),
            );
        }

        Some(container.into_any_element())
    }

    #[allow(clippy::too_many_arguments)]
    fn render_market_card(
        &self,
        id_prefix: &'static str,
        idx: usize,
        app: &MarketApp,
        is_selected: bool,
        is_installed: bool,
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (origin_label, origin_fg, origin_bg) = Self::origin_badge_spec(app.origin, theme);
        let summary = if lang.is_zh() {
            app.summary_zh.clone()
        } else {
            app.summary_en.clone()
        };
        let app_clone = app.clone();
        let hover_bg = theme.surface_high;
        let hover_border = theme.border_strong;
        let icon_size = match density {
            UiDensity::Spacious => 44.0,
            _ => 42.0,
        };

        let is_light = !theme.is_dark;
        let mut card = div()
            .id((id_prefix, idx))
            .flex_1()
            .min_w_0()
            .p(px(density.card_pad()))
            .rounded(px(SHAPE_LG))
            .border_1()
            .border_color(if is_selected {
                theme.accent.opacity(0.55)
            } else {
                theme.border_subtle
            })
            .cursor_pointer()
            .bg(if is_selected {
                theme
                    .accent
                    .opacity(if theme.is_dark { 0.14 } else { 0.08 })
            } else {
                theme.surface_container
            })
            .when(is_light, |s| s.shadow_xs())
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(10.0))
            .on_click(cx.listener(move |this, _, _, cx| {
                let changed = this
                    .selected_market_app
                    .as_ref()
                    .map(|a| a.id != app_clone.id)
                    .unwrap_or(true);
                this.selected_market_app = Some(app_clone.clone());
                if changed {
                    this.selected_method_idx = 0;
                }
                cx.notify();
            }));

        if !is_selected {
            card = card.hover(move |s| {
                let s = s.bg(hover_bg).border_color(hover_border);
                if is_light { s.shadow_sm() } else { s }
            });
        } else if is_light {
            card = card.hover(|s| s.shadow_sm());
        }

        let mut badges = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(4.5))
            .child(Self::render_chip(origin_label, origin_fg, origin_bg, false));

        if is_installed {
            badges = badges.child(Self::render_icon_chip(
                IconName::Check,
                t(lang, "已安装", "Installed"),
                theme.status_healthy,
                theme.status_healthy_bg,
                false,
            ));
        }

        let mut footer_right = div()
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0));

        if let Some(stars) = app.stars {
            footer_right = footer_right.child(
                div()
                    .flex_shrink_0()
                    .font_family(mono_font_family())
                    .text_size(px(11.0))
                    .text_color(if is_selected {
                        theme.text_secondary
                    } else {
                        theme.text_muted
                    })
                    .child(SharedString::from(Self::format_stars(stars))),
            );
        }

        let cta_pill = if is_installed {
            div()
                .flex_shrink_0()
                .px(px(8.5))
                .py(px(2.5))
                .rounded(px(SHAPE_SM))
                .bg(theme.surface_high)
                .border_1()
                .border_color(theme.border_subtle)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_secondary)
                .whitespace_nowrap()
                .child(t(lang, "查看", "Open"))
        } else {
            div()
                .flex_shrink_0()
                .px(px(9.5))
                .py(px(2.5))
                .rounded(px(SHAPE_SM))
                .bg(theme.accent)
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.on_accent)
                .whitespace_nowrap()
                .child(t(lang, "获取", "Get"))
        };
        footer_right = footer_right.child(cta_pill);

        let footer = div()
            .pt(px(8.0))
            .border_t_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(if is_selected {
                        theme.text_secondary
                    } else {
                        theme.text_muted
                    })
                    .truncate()
                    .child(app.category.label(lang.is_zh())),
            )
            .child(footer_right);

        card.child(
            div()
                .flex()
                .flex_col()
                .gap(px(9.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(11.0))
                        .child(Self::render_market_icon(app, icon_size, theme))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(px(14.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .truncate()
                                        .child(SharedString::from(app.name.clone())),
                                )
                                .child(badges),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(18.0))
                        .min_h(px(36.0))
                        .text_color(theme.text_secondary)
                        .child(SharedString::from(summary)),
                ),
        )
        .child(footer)
        .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_market_card_grid(
        &self,
        id_prefix: &'static str,
        apps: &[MarketApp],
        cols: usize,
        selected_id: Option<&str>,
        installed_apps: &[InstalledApp],
        managed_apps: &[ManagedAppRecord],
        detected_bins: &HashSet<String>,
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cols = cols.max(1);
        let mut grid = div().flex().flex_col().gap(px(12.0));

        for (row_idx, chunk) in apps.chunks(cols).enumerate() {
            let mut row = div().flex().flex_row().items_stretch().gap(px(12.0));
            for (col_idx, app) in chunk.iter().enumerate() {
                let global_idx = row_idx * cols + col_idx;
                let is_selected = selected_id == Some(app.id.as_str());
                let is_installed =
                    Self::is_market_app_installed(app, installed_apps, managed_apps, detected_bins);
                row = row.child(self.render_market_card(
                    id_prefix,
                    global_idx,
                    app,
                    is_selected,
                    is_installed,
                    density,
                    lang,
                    theme,
                    cx,
                ));
            }
            for _ in chunk.len()..cols {
                row = row.child(div().flex_1().min_w_0());
            }
            grid = grid.child(row);
        }

        grid.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_market_studio(
        &self,
        selected: Option<&MarketApp>,
        caps: &HostCapabilities,
        installed_apps: &[InstalledApp],
        managed_apps: &[ManagedAppRecord],
        detected_bins: &HashSet<String>,
        latest_task: Option<&MarketTask>,
        wide_layout: bool,
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut panel = div()
            .p(px(16.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .when(!theme.is_dark, |s| s.shadow_xs())
            .flex()
            .flex_col()
            .gap(px(12.0));

        if wide_layout {
            panel = panel.w(px(density.side_panel_w())).flex_shrink_0().h_full();
        } else {
            panel = panel.w_full().flex_shrink_0();
        }

        // Inline latest task status banner if a task is running
        if let Some(task) = latest_task
            && task.phase == TaskPhase::Running
        {
            let banner_hover = theme.surface_highest;
            let banner_hover_border = theme.border_strong;
            panel = panel.child(
                div()
                    .id("market-studio-running-banner")
                    .px(px(11.0))
                    .py(px(8.0))
                    .rounded(px(SHAPE_MD))
                    .border_1()
                    .border_color(theme.border_subtle)
                    .bg(theme.cpu_blue_fill)
                    .hover(move |s| s.bg(banner_hover).border_color(banner_hover_border))
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected_task_id = None;
                        this.task_filter = TaskFilter::All;
                        this.active_tab = AppCenterTab::Tasks;
                        cx.notify();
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
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(theme.accent)
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.accent)
                                    .truncate()
                                    .child(SharedString::from(format!(
                                        "{}: {}",
                                        t(lang, "正在执行", "Running"),
                                        task.title
                                    ))),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(2.5))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.accent)
                            .whitespace_nowrap()
                            .child(t(lang, "查看日志", "Logs"))
                            .child(Self::render_icon(
                                IconName::ChevronRight,
                                12.0,
                                theme.accent,
                            )),
                    ),
            );
        }

        let Some(app) = selected else {
            return panel.child(
                div()
                    .flex_1()
                    .min_h(px(180.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .p(px(20.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .text_center()
                            .child(t(lang, "应用安装工作台", "App Install Studio")),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(theme.text_muted)
                            .text_center()
                            .child(t(
                                lang,
                                "在左侧选择任意应用，查看跨发行版安装策略、命令预览并一键安装",
                                "Select any app on the left to inspect install methods, preview commands, and install in 1 click",
                            )),
                    ),
            );
        };

        let (origin_label, origin_fg, origin_bg) = Self::origin_badge_spec(app.origin, theme);
        let is_installed =
            Self::is_market_app_installed(app, installed_apps, managed_apps, detected_bins);
        let ranked = rank_methods_for_host(&app.methods, caps);
        let active_idx = if ranked.is_empty() {
            0
        } else {
            self.selected_method_idx.min(ranked.len() - 1)
        };
        let active_method = ranked.get(active_idx).cloned();
        let summary = if lang.is_zh() {
            app.summary_zh.clone()
        } else {
            app.summary_en.clone()
        };

        let mut hero_badges = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(5.0))
            .child(Self::render_chip(origin_label, origin_fg, origin_bg, false))
            .child(Self::render_chip(
                app.category.label(lang.is_zh()),
                theme.text_secondary,
                theme.surface_high,
                false,
            ));

        if is_installed {
            hero_badges = hero_badges.child(Self::render_icon_chip(
                IconName::Check,
                t(lang, "已安装", "Installed"),
                theme.status_healthy,
                theme.status_healthy_bg,
                false,
            ));
        }

        if let Some(stars) = app.stars {
            hero_badges = hero_badges.child(Self::render_chip(
                Self::format_stars(stars),
                theme.text_secondary,
                theme.surface_high,
                true,
            ));
        }

        let hp_key = format!("hp:{}", app.id);
        let hp_copied = self.copied_key.as_deref() == Some(hp_key.as_str());
        let hp_url = app.homepage.clone();
        let hover_bg = theme.surface_high;
        let hover_border = theme.border_strong;

        let mut scroll_body = div()
            .id("market-studio-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb(px(14.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            // Hero Header
            .child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            .child(Self::render_market_icon(app, 42.0, theme))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .text_size(px(15.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.text_primary)
                                            .truncate()
                                            .child(SharedString::from(app.name.clone())),
                                    )
                                    .child(hero_badges),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(theme.text_secondary)
                            .child(SharedString::from(summary)),
                    ),
            );

        // Homepage row (click to copy)
        if !app.homepage.trim().is_empty() {
            let hp_display = app.homepage.clone();
            scroll_body = scroll_body.child(
                div()
                    .id("market-studio-homepage")
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_with_feedback(hp_key.clone(), hp_url.clone(), cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_muted)
                                    .child(t(
                                        lang,
                                        "官方主页（点击复制）",
                                        "Homepage (Click to copy)",
                                    )),
                            )
                            .child(
                                div()
                                    .font_family(mono_font_family())
                                    .text_size(px(11.5))
                                    .text_color(theme.accent)
                                    .truncate()
                                    .child(SharedString::from(hp_display)),
                            ),
                    )
                    .child(Self::render_icon_chip(
                        if hp_copied {
                            IconName::Check
                        } else {
                            IconName::Copy
                        },
                        if hp_copied {
                            t(lang, "已复制", "Copied")
                        } else {
                            t(lang, "复制", "Copy")
                        },
                        if hp_copied {
                            theme.status_healthy
                        } else {
                            theme.text_secondary
                        },
                        if hp_copied {
                            theme.status_healthy_bg
                        } else {
                            theme.surface_high
                        },
                        false,
                    )),
            );
        }

        // Ranked Install Methods
        let mut methods_card = div()
            .p(px(12.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.stage_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child(t(lang, "选择安装方式", "Install Method")),
            );

        if ranked.is_empty() {
            methods_card = methods_card.child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(t(
                        lang,
                        "当前架构暂无可用安装方式",
                        "No install methods available for this architecture",
                    )),
            );
        } else {
            let pill_hover_border = theme.border_strong;
            methods_card =
                methods_card.child(div().flex().flex_row().flex_wrap().gap(px(6.0)).children(
                    ranked.iter().enumerate().map(|(idx, method)| {
                        let is_sel = idx == active_idx;
                        let label = method.label(lang.is_zh());
                        let mut pill = div()
                            .id(("market-method-pill", idx))
                            .px(px(11.0))
                            .py(px(5.5))
                            .rounded(px(SHAPE_SM))
                            .border_1()
                            .border_color(if is_sel {
                                theme.accent.opacity(0.32)
                            } else {
                                theme.border_subtle
                            })
                            .cursor_pointer()
                            .bg(if is_sel {
                                theme
                                    .accent
                                    .opacity(if theme.is_dark { 0.18 } else { 0.12 })
                            } else {
                                theme.surface_container
                            })
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.selected_method_idx != idx {
                                    this.selected_method_idx = idx;
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(if is_sel {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if is_sel {
                                        theme.accent
                                    } else {
                                        theme.text_secondary
                                    })
                                    .child(SharedString::from(label)),
                            );

                        if idx == 0 {
                            pill = pill.child(Self::render_chip(
                                t(lang, "推荐", "Recommended"),
                                theme.status_healthy,
                                theme.status_healthy_bg,
                                false,
                            ));
                        }
                        if !is_sel {
                            pill =
                                pill.hover(move |s| s.bg(hover_bg).border_color(pill_hover_border));
                        }
                        pill
                    }),
                ));
        }

        scroll_body = scroll_body.child(methods_card);

        // Command preview box
        if let Some(ref method) = active_method {
            let cmd = preview_install_command(app, method, caps);
            let cmd_copy = cmd.clone();
            let cmd_key = format!("cmd:{}:{active_idx}", app.id);
            let cmd_copied = self.copied_key.as_deref() == Some(cmd_key.as_str());
            let copy_hover_bg = theme.surface_highest;
            let copy_hover_border = theme.border_strong;
            let copy_hover_fg = theme.text_primary;

            let mut copy_pill = div()
                .id("market-copy-cmd-btn")
                .px(px(9.0))
                .py(px(3.0))
                .rounded(px(SHAPE_XS))
                .border_1()
                .border_color(if cmd_copied {
                    theme.status_healthy
                } else {
                    theme.border_subtle
                })
                .cursor_pointer()
                .bg(if cmd_copied {
                    theme.status_healthy_bg
                } else {
                    theme.surface_high
                })
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.5))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .whitespace_nowrap()
                .text_color(if cmd_copied {
                    theme.status_healthy
                } else {
                    theme.text_secondary
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.copy_with_feedback(cmd_key.clone(), cmd_copy.clone(), cx);
                }))
                .child(Self::render_icon(
                    if cmd_copied {
                        IconName::Check
                    } else {
                        IconName::Copy
                    },
                    11.5,
                    if cmd_copied {
                        theme.status_healthy
                    } else {
                        theme.text_secondary
                    },
                ))
                .child(if cmd_copied {
                    t(lang, "已复制", "Copied")
                } else {
                    t(lang, "复制命令", "Copy")
                });

            if !cmd_copied {
                copy_pill = copy_pill.hover(move |s| {
                    s.bg(copy_hover_bg)
                        .border_color(copy_hover_border)
                        .text_color(copy_hover_fg)
                });
            }

            scroll_body = scroll_body.child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_muted)
                                    .child(Self::render_icon(
                                        IconName::Terminal,
                                        12.5,
                                        theme.text_muted,
                                    ))
                                    .child(t(lang, "安装命令预览", "Install Command Preview")),
                            )
                            .child(copy_pill),
                    )
                    .child(
                        div()
                            .p(px(9.0))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.surface_lowest)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .font_family(mono_font_family())
                            .text_size(px(11.5))
                            .text_color(theme.accent)
                            .child(SharedString::from(cmd)),
                    ),
            );
        }

        // Primary 1-Click Install CTA
        let cta: AnyElement = if let Some(method) = active_method {
            let app_install = app.clone();
            let method_install: InstallMethod = method;
            let (cta_bg, cta_fg, cta_border, cta_hover, cta_hover_border) = if is_installed {
                (
                    theme.surface_container,
                    theme.text_primary,
                    theme.border_subtle,
                    theme.surface_high,
                    theme.border_strong,
                )
            } else {
                let accent_fg = theme.on_accent;
                let accent_hover = Hsla {
                    l: if theme.is_dark {
                        (theme.accent.l + 0.06).min(0.95)
                    } else {
                        (theme.accent.l - 0.06).max(0.15)
                    },
                    ..theme.accent
                };
                (
                    theme.accent,
                    accent_fg,
                    theme.accent,
                    accent_hover,
                    accent_hover,
                )
            };
            div()
                .id("market-install-cta")
                .flex_shrink_0()
                .w_full()
                .h(px(40.0))
                .px(px(16.0))
                .rounded(px(SHAPE_SM))
                .border_1()
                .border_color(cta_border)
                .cursor_pointer()
                .bg(cta_bg)
                .when(!theme.is_dark && !is_installed, |s| s.shadow_xs())
                .hover(move |s| s.bg(cta_hover).border_color(cta_hover_border))
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(7.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cta_fg)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let app_c = app_install.clone();
                    let method_c = method_install.clone();
                    this.telemetry.update(cx, |state, cx| {
                        state.start_market_install(app_c, method_c, cx);
                    });
                    this.selected_task_id = None;
                    this.task_filter = TaskFilter::All;
                    this.active_tab = AppCenterTab::Tasks;
                    cx.notify();
                }))
                .child(Self::render_icon(IconName::Download, 14.0, cta_fg))
                .child(if is_installed {
                    t(lang, "重新安装 / 更新", "Reinstall / Update")
                } else {
                    t(lang, "一键安装", "Install")
                })
                .into_any_element()
        } else {
            div()
                .flex_shrink_0()
                .w_full()
                .h(px(40.0))
                .px(px(16.0))
                .rounded(px(SHAPE_SM))
                .border_1()
                .border_color(theme.border_subtle)
                .bg(theme.surface_high)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(t(lang, "暂无可用安装方式", "Unavailable on this host"))
                .into_any_element()
        };

        panel.child(scroll_body).child(cta)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_discover_tab(
        &self,
        catalog: &[MarketApp],
        flathub_results: &[MarketApp],
        flathub_loading: bool,
        github_results: &[MarketApp],
        github_loading: bool,
        github_error: Option<&str>,
        installed_apps: &[InstalledApp],
        managed_apps: &[ManagedAppRecord],
        detected_bins: &HashSet<String>,
        caps: &HostCapabilities,
        latest_task: Option<&MarketTask>,
        vw: f32,
        wide_layout: bool,
        show_sidebar: bool,
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let filtered_curated =
            filter_curated_catalog(catalog, self.market_category, &self.search_query);
        let side_w = if wide_layout && self.selected_market_app.is_some() {
            density.side_panel_w() + 14.0
        } else {
            0.0
        };
        let sidebar_est = if show_sidebar { 216.0 } else { 0.0 };
        let avail_w = (vw - sidebar_est - side_w - 32.0).max(320.0);
        let cols = ((avail_w / 305.0).floor() as usize).clamp(1, 4);
        let selected_id = self.selected_market_app.as_ref().map(|a| a.id.as_str());

        let cat_bar = (!show_sidebar).then(|| self.render_market_category_bar(lang, theme, cx));
        let gh_banner =
            self.render_github_action_banner(github_loading, github_error, lang, theme, cx);

        let mut left_scroll = div()
            .id("market-discover-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .pr(px(4.0))
            .pb(px(14.0));

        // Curated Section
        left_scroll = left_scroll.child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_primary)
                                .child(format!(
                                    "{} ({})",
                                    t(lang, "精选应用商店", "Curated App Store"),
                                    filtered_curated.len()
                                )),
                        ),
                )
                .child(if filtered_curated.is_empty() {
                    div()
                        .p(px(20.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.5))
                        .text_color(theme.text_muted)
                        .text_center()
                        .child(t(
                            lang,
                            "精选目录中未找到匹配项，可查看下方 Flathub 或 GitHub 搜索结果",
                            "No matches in curated catalog — check Flathub or GitHub results below",
                        ))
                        .into_any_element()
                } else {
                    self.render_market_card_grid(
                        "market-curated-card",
                        &filtered_curated,
                        cols,
                        selected_id,
                        installed_apps,
                        managed_apps,
                        detected_bins,
                        density,
                        lang,
                        theme,
                        cx,
                    )
                }),
        );

        // Flathub Online Results Section
        if flathub_loading || !flathub_results.is_empty() {
            let mut fh_sec = div().flex().flex_col().gap(px(10.0)).child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child(format!(
                                "{} ({})",
                                t(lang, "Flathub 在线结果", "Flathub Online Results"),
                                flathub_results.len()
                            )),
                    )
                    .when(flathub_loading, |el| {
                        el.child(Self::render_chip(
                            t(lang, "搜索中…", "Searching…"),
                            theme.gpu_emerald,
                            theme.gpu_emerald_fill,
                            false,
                        ))
                    }),
            );
            if !flathub_results.is_empty() {
                fh_sec = fh_sec.child(self.render_market_card_grid(
                    "market-flathub-card",
                    flathub_results,
                    cols,
                    selected_id,
                    installed_apps,
                    managed_apps,
                    detected_bins,
                    density,
                    lang,
                    theme,
                    cx,
                ));
            }
            left_scroll = left_scroll.child(fh_sec);
        }

        // GitHub Open-Source Results Section
        if github_loading || !github_results.is_empty() {
            let mut gh_sec = div().flex().flex_col().gap(px(10.0)).child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child(format!(
                                "{} ({})",
                                t(lang, "GitHub 开源结果", "GitHub Open-Source Results"),
                                github_results.len()
                            )),
                    )
                    .when(github_loading, |el| {
                        el.child(Self::render_chip(
                            t(lang, "解析中…", "Resolving…"),
                            theme.mem_violet,
                            theme.mem_violet_fill,
                            false,
                        ))
                    }),
            );
            if !github_results.is_empty() {
                gh_sec = gh_sec.child(self.render_market_card_grid(
                    "market-github-card",
                    github_results,
                    cols,
                    selected_id,
                    installed_apps,
                    managed_apps,
                    detected_bins,
                    density,
                    lang,
                    theme,
                    cx,
                ));
            }
            left_scroll = left_scroll.child(gh_sec);
        }

        let studio = self.render_market_studio(
            self.selected_market_app.as_ref(),
            caps,
            installed_apps,
            managed_apps,
            detected_bins,
            latest_task,
            wide_layout,
            density,
            lang,
            theme,
            cx,
        );

        let has_top = cat_bar.is_some() || gh_banner.is_some();
        let top = has_top.then(|| {
            let mut el = div().flex_shrink_0().flex().flex_col().gap(px(10.0));
            if let Some(bar) = cat_bar {
                el = el.child(bar);
            }
            if let Some(banner) = gh_banner {
                el = el.child(banner);
            }
            el
        });

        let body: AnyElement = if wide_layout {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_row()
                .gap(px(14.0))
                .child(left_scroll)
                .when(self.selected_market_app.is_some(), |el| el.child(studio))
                .into_any_element()
        } else {
            div()
                .id("market-compact-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pb(px(14.0))
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(div().h(px(420.0)).flex().flex_col().child(left_scroll))
                .child(studio)
                .into_any_element()
        };

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .children(top)
            .child(body)
            .into_any_element()
    }

    // -------------------------------------------------------------------------
    // Sub-Tab 2: EnvSetup (25-Item System, Languages & Frameworks Provisioner)
    // -------------------------------------------------------------------------

    fn render_env_card(
        &self,
        idx: usize,
        item: &EnvItemStatus,
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = if lang.is_zh() {
            item.name_zh.clone()
        } else {
            item.name_en.clone()
        };
        let desc = if lang.is_zh() {
            item.desc_zh.clone()
        } else {
            item.desc_en.clone()
        };
        let post_note = if lang.is_zh() {
            item.post_note_zh.clone()
        } else {
            item.post_note_en.clone()
        };

        let status_chip: AnyElement = if item.installed {
            let mut chip = div()
                .h(px(20.0))
                .px(px(6.5))
                .rounded(px(SHAPE_XS))
                .bg(theme.status_healthy_bg)
                .border_1()
                .border_color(theme.status_healthy.opacity(0.28))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.status_healthy)
                .flex_shrink_0()
                .whitespace_nowrap()
                .child(Self::render_icon(
                    IconName::Check,
                    11.0,
                    theme.status_healthy,
                ))
                .child(t(lang, "已就绪", "Ready"));
            if let Some(ver) = item
                .detected_version
                .as_deref()
                .filter(|v| !v.trim().is_empty())
            {
                chip = chip.child("·").child(
                    div()
                        .font_family(mono_font_family())
                        .child(SharedString::from(ver.to_string())),
                );
            }
            chip.into_any_element()
        } else {
            div()
                .h(px(20.0))
                .px(px(6.5))
                .rounded(px(SHAPE_XS))
                .bg(theme.surface_high)
                .border_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.5))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .flex_shrink_0()
                .whitespace_nowrap()
                .child(
                    div()
                        .w(px(5.0))
                        .h(px(5.0))
                        .rounded_full()
                        .bg(theme.text_muted)
                        .flex_shrink_0(),
                )
                .child(t(lang, "未配置", "Not Configured"))
                .into_any_element()
        };

        let cmd_key = format!("env-cmd:{}", item.id);
        let cmd_copied = self.copied_key.as_deref() == Some(cmd_key.as_str());
        let cmd_for_copy = item.command_preview.clone();
        let hover_bg = theme.surface_highest;
        let hover_border = theme.border_strong;
        let hover_fg = theme.text_primary;

        let actions: AnyElement = match item.mode {
            EnvMode::OneClick => {
                let env_id = item.id.clone();
                let title_for_task = name.clone();
                let cmd_for_task = item.command_preview.clone();
                let primary_label = if item.installed {
                    t(lang, "重新配置", "Re-run")
                } else {
                    t(lang, "一键配置", "1-Click Setup")
                };

                let mut copy_btn = div()
                    .id(("env-copy-cmd-btn", idx))
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(SHAPE_SM))
                    .border_1()
                    .border_color(if cmd_copied {
                        theme.status_healthy
                    } else {
                        theme.border_subtle
                    })
                    .cursor_pointer()
                    .bg(if cmd_copied {
                        theme.status_healthy_bg
                    } else {
                        theme.surface_high
                    })
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if cmd_copied {
                        theme.status_healthy
                    } else {
                        theme.text_secondary
                    })
                    .whitespace_nowrap()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_with_feedback(cmd_key.clone(), cmd_for_copy.clone(), cx);
                    }))
                    .child(Self::render_icon(
                        if cmd_copied {
                            IconName::Check
                        } else {
                            IconName::Copy
                        },
                        12.0,
                        if cmd_copied {
                            theme.status_healthy
                        } else {
                            theme.text_secondary
                        },
                    ))
                    .child(if cmd_copied {
                        t(lang, "已复制", "Copied")
                    } else {
                        t(lang, "复制命令", "Copy")
                    });

                if !cmd_copied {
                    copy_btn = copy_btn.hover(move |s| {
                        s.bg(hover_bg)
                            .border_color(hover_border)
                            .text_color(hover_fg)
                    });
                }

                let (cta_bg, cta_fg, cta_border, cta_hover_bg, cta_hover_border) = if item.installed
                {
                    (
                        theme.surface_container,
                        theme.text_primary,
                        theme.border_subtle,
                        theme.surface_high,
                        theme.border_strong,
                    )
                } else {
                    let accent_hover = Hsla {
                        l: if theme.is_dark {
                            (theme.accent.l + 0.06).min(0.95)
                        } else {
                            (theme.accent.l - 0.06).max(0.15)
                        },
                        ..theme.accent
                    };
                    (
                        theme.accent,
                        theme.on_accent,
                        theme.accent,
                        accent_hover,
                        accent_hover,
                    )
                };

                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id(("env-oneclick-btn", idx))
                            .px(px(14.0))
                            .py(px(6.0))
                            .rounded(px(SHAPE_SM))
                            .border_1()
                            .border_color(cta_border)
                            .cursor_pointer()
                            .bg(cta_bg)
                            .hover(move |s| s.bg(cta_hover_bg).border_color(cta_hover_border))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(cta_fg)
                            .whitespace_nowrap()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let id_c = env_id.clone();
                                let title_c = title_for_task.clone();
                                let cmd_c = cmd_for_task.clone();
                                this.telemetry.update(cx, |state, cx| {
                                    state.start_env_setup(id_c, title_c, cmd_c, cx);
                                });
                                this.selected_task_id = None;
                                this.task_filter = TaskFilter::All;
                                this.active_tab = AppCenterTab::Tasks;
                                cx.notify();
                            }))
                            .child(primary_label),
                    )
                    .child(copy_btn)
                    .into_any_element()
            }
            EnvMode::GuidedManual => {
                let docs_key = format!("env-docs:{}", item.id);
                let docs_copied = self.copied_key.as_deref() == Some(docs_key.as_str());
                let docs_url = item.docs_url.clone();

                let mut guided_cmd_btn = div()
                    .id(("env-guided-copy-cmd", idx))
                    .px(px(13.0))
                    .py(px(6.0))
                    .rounded(px(SHAPE_SM))
                    .border_1()
                    .border_color(if cmd_copied {
                        theme.status_healthy
                    } else {
                        theme.border_subtle
                    })
                    .cursor_pointer()
                    .bg(if cmd_copied {
                        theme.status_healthy_bg
                    } else {
                        theme.surface_container
                    })
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if cmd_copied {
                        theme.status_healthy
                    } else {
                        theme.text_primary
                    })
                    .whitespace_nowrap()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_with_feedback(cmd_key.clone(), cmd_for_copy.clone(), cx);
                    }))
                    .child(Self::render_icon(
                        if cmd_copied {
                            IconName::Check
                        } else {
                            IconName::Copy
                        },
                        12.0,
                        if cmd_copied {
                            theme.status_healthy
                        } else {
                            theme.text_primary
                        },
                    ))
                    .child(if cmd_copied {
                        t(lang, "已复制命令", "Command Copied")
                    } else {
                        t(lang, "复制推荐命令", "Copy Command")
                    });

                if !cmd_copied {
                    guided_cmd_btn =
                        guided_cmd_btn.hover(move |s| s.bg(hover_bg).border_color(hover_border));
                }

                let mut guided_docs_btn = div()
                    .id(("env-guided-copy-docs", idx))
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(SHAPE_SM))
                    .border_1()
                    .border_color(if docs_copied {
                        theme.status_healthy
                    } else {
                        theme.border_subtle
                    })
                    .cursor_pointer()
                    .bg(if docs_copied {
                        theme.status_healthy_bg
                    } else {
                        theme.surface_high
                    })
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if docs_copied {
                        theme.status_healthy
                    } else {
                        theme.text_secondary
                    })
                    .whitespace_nowrap()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_with_feedback(docs_key.clone(), docs_url.clone(), cx);
                    }))
                    .child(Self::render_icon(
                        if docs_copied {
                            IconName::Check
                        } else {
                            IconName::Copy
                        },
                        12.0,
                        if docs_copied {
                            theme.status_healthy
                        } else {
                            theme.text_secondary
                        },
                    ))
                    .child(if docs_copied {
                        t(lang, "已复制链接", "URL Copied")
                    } else {
                        t(lang, "复制文档链接", "Copy Docs URL")
                    });

                if !docs_copied {
                    guided_docs_btn = guided_docs_btn.hover(move |s| {
                        s.bg(hover_bg)
                            .border_color(hover_border)
                            .text_color(hover_fg)
                    });
                }

                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(guided_cmd_btn)
                    .child(guided_docs_btn)
                    .into_any_element()
            }
        };

        let (env_icon, env_icon_fg, env_icon_bg) = if item.id.contains("fuse") {
            (IconName::HardDrive, theme.cpu_blue, theme.cpu_blue_fill)
        } else if item.id.contains("clock") || item.id.contains("rtc") {
            (IconName::Clock, theme.disk_amber, theme.disk_amber_fill)
        } else if item.id.contains("cache") || item.id.contains("font") {
            (IconName::RefreshCw, theme.net_cyan, theme.net_cyan_fill)
        } else {
            match item.category {
                EnvCategory::SystemEssentials => {
                    (IconName::Settings, theme.cpu_blue, theme.cpu_blue_fill)
                }
                EnvCategory::LanguageRuntimes => (
                    IconName::Terminal,
                    theme.gpu_emerald,
                    theme.gpu_emerald_fill,
                ),
                EnvCategory::FrameworksGuided => {
                    (IconName::Package, theme.mem_violet, theme.mem_violet_fill)
                }
            }
        };

        let card_hover_bg = theme.surface_high;
        let card_hover_border = theme.border_strong;
        let is_light = !theme.is_dark;
        let mut card = div()
            .id(("env-setup-card", idx))
            .flex_1()
            .min_w_0()
            .p(px(density.card_pad()))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .when(is_light, |s| s.shadow_xs())
            .hover(move |s| {
                let s = s.bg(card_hover_bg).border_color(card_hover_border);
                if is_light { s.shadow_sm() } else { s }
            })
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .w(px(26.0))
                                            .h(px(26.0))
                                            .flex_shrink_0()
                                            .rounded(px(SHAPE_SM))
                                            .bg(env_icon_bg)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(Self::render_icon(env_icon, 13.5, env_icon_fg)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .truncate()
                                            .child(SharedString::from(name)),
                                    ),
                            )
                            .child(status_chip),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .line_height(px(18.0))
                            .text_color(theme.text_secondary)
                            .child(SharedString::from(desc)),
                    ),
            );

        let mut bottom = div().flex().flex_col().gap(px(8.0));
        if let Some(note) = post_note
            && !note.trim().is_empty()
        {
            bottom = bottom.child(
                div()
                    .px(px(9.0))
                    .py(px(6.0))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.warn_container)
                    .border_1()
                    .border_color(theme.disk_amber.opacity(0.26))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(11.5))
                    .text_color(theme.disk_amber)
                    .child(Self::render_icon(
                        IconName::TriangleAlert,
                        12.0,
                        theme.disk_amber,
                    ))
                    .child(div().flex_1().min_w_0().child(SharedString::from(note))),
            );
        }

        bottom = bottom
            .child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.surface_lowest)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .font_family(mono_font_family())
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child(SharedString::from(item.command_preview.clone())),
            )
            .child(actions);

        card = card.child(bottom);
        card.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_env_setup_tab(
        &self,
        env_items: &[EnvItemStatus],
        env_loading: bool,
        vw: f32,
        show_sidebar: bool,
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ready_count = env_items.iter().filter(|i| i.installed).count();
        let total_count = env_items.len();
        let cols = if vw >= 1520.0 {
            3
        } else if vw >= 960.0 {
            2
        } else {
            1
        };
        let rescan_hover = theme.surface_high;
        let rescan_hover_border = theme.border_strong;

        let summary_text = if total_count > 0 {
            if lang.is_zh() {
                format!("系统与开发环境就绪状态：{ready_count} / {total_count}")
            } else {
                format!("System & Developer Environment Readiness: {ready_count} / {total_count}")
            }
        } else {
            t(
                lang,
                "系统基础与开发环境检测",
                "System & Developer Environment Probe",
            )
            .to_string()
        };

        let top_bar = div()
            .flex_shrink_0()
            .px(px(14.0))
            .py(px(11.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .when(!theme.is_dark, |s| s.shadow_xs())
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child(SharedString::from(summary_text)),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(theme.text_muted)
                            .child(t(
                                lang,
                                "涵盖系统依赖、主流编程语言运行时及进阶开发框架，支持跨发行版一键配置",
                                "Covers system essentials, language runtimes, and frameworks with cross-distro 1-click setup",
                            )),
                    ),
            )
            .child(
                div()
                    .id("env-rescan-btn")
                    .px(px(14.0))
                    .py(px(6.0))
                    .rounded(px(SHAPE_SM))
                    .border_1()
                    .border_color(theme.border_subtle)
                    .cursor_pointer()
                    .bg(theme.surface_container)
                    .hover(move |s| s.bg(rescan_hover).border_color(rescan_hover_border))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .whitespace_nowrap()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.telemetry.update(cx, |state, cx| {
                            state.refresh_env_items_async(cx);
                        });
                    }))
                    .child(if env_loading {
                        t(lang, "检测中…", "Scanning…")
                    } else {
                        t(lang, "重新检测", "Re-scan")
                    }),
            );

        if env_items.is_empty() {
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(top_bar)
                .child(
                    div()
                        .flex_1()
                        .p(px(20.0))
                        .rounded(px(SHAPE_LG))
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .text_center()
                                .child(if env_loading {
                                    t(
                                        lang,
                                        "正在检测 25 项系统与开发环境…",
                                        "Probing 25 system & developer environments…",
                                    )
                                } else {
                                    t(
                                        lang,
                                        "点击右上角「重新检测」扫描本机环境",
                                        "Click Re-scan to probe host environments",
                                    )
                                }),
                        ),
                )
                .into_any_element();
        }

        let query = self.search_query.trim().to_ascii_lowercase();
        let categories = [
            EnvCategory::SystemEssentials,
            EnvCategory::LanguageRuntimes,
            EnvCategory::FrameworksGuided,
        ];

        let compact_env_filter = (!show_sidebar).then(|| {
            let current = self.env_category;
            let hover_bg = theme.surface_high;
            let hover_border = theme.border_subtle;
            let hover_fg = theme.text_primary;
            let items = [
                (None, t(lang, "全部", "All")),
                (
                    Some(EnvCategory::SystemEssentials),
                    EnvCategory::SystemEssentials.label(lang.is_zh()),
                ),
                (
                    Some(EnvCategory::LanguageRuntimes),
                    EnvCategory::LanguageRuntimes.label(lang.is_zh()),
                ),
                (
                    Some(EnvCategory::FrameworksGuided),
                    EnvCategory::FrameworksGuided.label(lang.is_zh()),
                ),
            ];
            div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .children(items.into_iter().enumerate().map(|(idx, (cat, label))| {
                    let active = current == cat;
                    let mut chip = div()
                        .id(("env-cat-chip", idx))
                        .h(px(28.0))
                        .px(px(11.0))
                        .rounded(px(SHAPE_SM))
                        .border_1()
                        .border_color(if active {
                            theme.border_subtle
                        } else {
                            theme.transparent
                        })
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.0))
                        .whitespace_nowrap()
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .when(active, |s| s.bg(glass_slider_bg(theme)))
                        .when(active && !theme.is_dark, |s| s.shadow_xs())
                        .text_color(if active {
                            theme.text_primary
                        } else {
                            theme.text_secondary
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.env_category = cat;
                            cx.notify();
                        }));
                    if !active {
                        chip = chip.hover(move |s| {
                            s.bg(hover_bg)
                                .border_color(hover_border)
                                .text_color(hover_fg)
                        });
                    }
                    chip.child(label)
                }))
        });

        let mut scroll_body = div()
            .id("env-setup-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .pr(px(4.0))
            .pb(px(14.0));

        let mut global_idx: usize = 0;
        for category in categories {
            if self.env_category.is_some_and(|c| c != category) {
                continue;
            }
            let group_items: Vec<&EnvItemStatus> = env_items
                .iter()
                .filter(|item| item.category == category)
                .filter(|item| {
                    if query.is_empty() {
                        return true;
                    }
                    item.name_zh.to_ascii_lowercase().contains(&query)
                        || item.name_en.to_ascii_lowercase().contains(&query)
                        || item.desc_zh.to_ascii_lowercase().contains(&query)
                        || item.desc_en.to_ascii_lowercase().contains(&query)
                        || item.id.to_ascii_lowercase().contains(&query)
                })
                .collect();

            if group_items.is_empty() {
                continue;
            }

            let group_ready = group_items.iter().filter(|i| i.installed).count();
            let (cat_icon, cat_fg, cat_bg) = match category {
                EnvCategory::SystemEssentials => {
                    (IconName::Settings, theme.cpu_blue, theme.cpu_blue_fill)
                }
                EnvCategory::LanguageRuntimes => (
                    IconName::Terminal,
                    theme.gpu_emerald,
                    theme.gpu_emerald_fill,
                ),
                EnvCategory::FrameworksGuided => {
                    (IconName::Package, theme.mem_violet, theme.mem_violet_fill)
                }
            };
            let mut section = div().flex().flex_col().gap(px(10.0)).child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(6.0))
                            .bg(cat_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .child(Self::render_icon(cat_icon, 12.0, cat_fg)),
                    )
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child(category.label(lang.is_zh())),
                    )
                    .child(Self::render_chip(
                        format!("{group_ready}/{}", group_items.len()),
                        theme.text_secondary,
                        theme.surface_high,
                        true,
                    )),
            );

            for chunk in group_items.chunks(cols) {
                let mut row = div().flex().flex_row().items_stretch().gap(px(12.0));
                for item in chunk {
                    let card = self.render_env_card(global_idx, item, density, lang, theme, cx);
                    global_idx += 1;
                    row = row.child(card);
                }
                for _ in chunk.len()..cols {
                    row = row.child(div().flex_1().min_w_0());
                }
                section = section.child(row);
            }

            scroll_body = scroll_body.child(section);
        }

        if global_idx == 0 {
            scroll_body = scroll_body.child(
                div()
                    .p(px(24.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_container)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(theme.text_muted)
                            .text_center()
                            .child(t(
                                lang,
                                "没有匹配当前搜索的环境项",
                                "No environments match the current search",
                            )),
                    ),
            );
        }

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(top_bar)
            .children(compact_env_filter)
            .child(scroll_body)
            .into_any_element()
    }

    // -------------------------------------------------------------------------
    // Sub-Tab 4: Tasks (Live Streaming Logs & Managed AppImages)
    // -------------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn render_tasks_tab(
        &self,
        tasks: &[MarketTask],
        managed_apps: &[ManagedAppRecord],
        vw: f32,
        show_sidebar: bool,
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let split_layout = vw >= 980.0;
        let left_w = match density {
            UiDensity::Compact => 340.0,
            UiDensity::Standard => 380.0,
            UiDensity::Spacious => 420.0,
        };
        let terminal_font_sz = match density {
            UiDensity::Spacious => 13.0,
            _ => 12.5,
        };
        let now_unix = Self::now_unix_secs();

        let filtered_tasks: Vec<&MarketTask> = tasks
            .iter()
            .filter(|task| self.task_filter.matches(task.phase))
            .collect();

        let running_count = tasks
            .iter()
            .filter(|task| task.phase == TaskPhase::Running)
            .count();
        let failed_count = tasks
            .iter()
            .filter(|task| task.phase == TaskPhase::Failed)
            .count();
        let completed_count = tasks
            .iter()
            .filter(|task| task.phase != TaskPhase::Running)
            .count();

        let active_task: Option<&MarketTask> = self
            .selected_task_id
            .and_then(|id| tasks.iter().find(|task| task.task_id == id))
            .or_else(|| {
                filtered_tasks
                    .iter()
                    .copied()
                    .find(|task| task.phase == TaskPhase::Running)
            })
            .or_else(|| filtered_tasks.first().copied())
            .or_else(|| tasks.iter().find(|task| task.phase == TaskPhase::Running))
            .or_else(|| tasks.first());
        let active_task_id = active_task.map(|task| task.task_id);

        // ---------------------------------------------------------------------
        // Left Pane: Top Filter Bar + Single Scrollable Task History & Managed AppImages
        // ---------------------------------------------------------------------
        let filter_hover = theme.surface_high;
        let filter_hover_border = theme.border_strong;
        let filter_hover_fg = theme.text_primary;
        let clear_hover = theme.surface_highest;
        let current_filter = self.task_filter;

        let filter_specs = [
            (
                TaskFilter::All,
                if tasks.is_empty() {
                    t(lang, "全部", "All").to_string()
                } else {
                    format!("{} ({})", t(lang, "全部", "All"), tasks.len())
                },
            ),
            (
                TaskFilter::Running,
                if running_count > 0 {
                    format!("{} ({running_count})", t(lang, "进行中", "Running"))
                } else {
                    t(lang, "进行中", "Running").to_string()
                },
            ),
            (
                TaskFilter::Failed,
                if failed_count > 0 {
                    format!("{} ({failed_count})", t(lang, "失败", "Failed"))
                } else {
                    t(lang, "失败", "Failed").to_string()
                },
            ),
        ];

        let mut filter_chips = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(5.0));

        for (idx, (filter_val, label)) in filter_specs.into_iter().enumerate() {
            let is_active = current_filter == filter_val;
            let mut chip = div()
                .id(("task-filter-chip", idx))
                .px(px(9.0))
                .py(px(4.5))
                .rounded(px(SHAPE_SM))
                .border_1()
                .border_color(theme.border_subtle)
                .cursor_pointer()
                .text_size(px(11.5))
                .whitespace_nowrap()
                .font_weight(if is_active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .when(is_active, |s| s.bg(glass_slider_bg(theme)))
                .when(is_active && !theme.is_dark, |s| s.shadow_xs())
                .when(!is_active, |s| s.bg(theme.surface_container))
                .text_color(if is_active {
                    theme.text_primary
                } else {
                    theme.text_secondary
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.task_filter = filter_val;
                    cx.notify();
                }));

            if !is_active {
                chip = chip.hover(move |s| {
                    s.bg(filter_hover)
                        .border_color(filter_hover_border)
                        .text_color(filter_hover_fg)
                });
            }
            filter_chips = filter_chips.child(chip.child(SharedString::from(label)));
        }

        let clear_hover_border = theme.border_strong;
        let clear_hover_fg = theme.text_primary;
        let mut clear_btn = div()
            .id("tasks-clear-done-btn")
            .px(px(10.0))
            .py(px(4.5))
            .rounded(px(SHAPE_SM))
            .border_1()
            .border_color(theme.border_subtle)
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .bg(if completed_count > 0 {
                theme.surface_high
            } else {
                theme.surface_container
            })
            .text_color(if completed_count > 0 {
                theme.text_secondary
            } else {
                theme.text_muted
            });

        if completed_count > 0 {
            clear_btn = clear_btn
                .cursor_pointer()
                .hover(move |s| {
                    s.bg(clear_hover)
                        .border_color(clear_hover_border)
                        .text_color(clear_hover_fg)
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.telemetry.update(cx, |state, cx| {
                        state.clear_completed_tasks(cx);
                    });
                    cx.notify();
                }));
        }

        let top_filter_bar = div()
            .flex_shrink_0()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(if show_sidebar {
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_primary)
                    .child(format!(
                        "{} ({})",
                        t(lang, "任务队列", "Task Queue"),
                        filtered_tasks.len()
                    ))
                    .into_any_element()
            } else {
                filter_chips.into_any_element()
            })
            .child(clear_btn.child(t(lang, "清空已完成", "Clear Done")));

        let mut left_scroll = div()
            .id("market-tasks-list-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .pr(px(4.0))
            .pb(px(14.0));

        if filtered_tasks.is_empty() {
            let empty_title = if tasks.is_empty() {
                t(lang, "暂无运行中或历史任务", "No active or recent tasks")
            } else {
                t(lang, "当前筛选下无匹配任务", "No tasks match this filter")
            };
            let empty_hint = if tasks.is_empty() {
                t(
                    lang,
                    "在「探索商店」或「基础与环境」发起一键操作后，将在此实时显示任务历史",
                    "Start a 1-click install or env setup to track tasks here",
                )
            } else {
                t(
                    lang,
                    "切换到「全部」以查看其他任务记录",
                    "Switch to All to view other task records",
                )
            };
            left_scroll = left_scroll.child(
                div()
                    .p(px(18.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_container)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .text_center()
                            .child(empty_title),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .text_center()
                            .child(empty_hint),
                    ),
            );
        } else {
            let card_hover = theme.surface_high;
            let card_hover_border = theme.border_strong;
            let cancel_hover = theme.status_critical_bg;

            for task in &filtered_tasks {
                let task_id = task.task_id;
                let is_selected = active_task_id == Some(task_id);

                let (kind_label, kind_fg, kind_bg) = match task.kind {
                    TaskKind::AppInstall => {
                        (t(lang, "应用", "App"), theme.cpu_blue, theme.cpu_blue_fill)
                    }
                    TaskKind::EnvSetup => (
                        t(lang, "环境", "Env"),
                        theme.mem_violet,
                        theme.mem_violet_fill,
                    ),
                    TaskKind::ThirdPartyUpdate => (
                        t(lang, "更新", "Update"),
                        theme.gpu_emerald,
                        theme.gpu_emerald_fill,
                    ),
                };

                let rel_time = Self::format_relative_time(task.started_at_unix, now_unix, lang);
                let elapsed =
                    Self::format_elapsed(task.started_at_unix, task.finished_at_unix, now_unix);

                let mut bottom_row = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(Self::render_task_phase_chip(task.phase, lang, theme))
                            .child(
                                div()
                                    .font_family(mono_font_family())
                                    .text_size(px(11.5))
                                    .text_color(if is_selected {
                                        theme.text_secondary
                                    } else {
                                        theme.text_muted
                                    })
                                    .whitespace_nowrap()
                                    .child(SharedString::from(format!("{rel_time} · {elapsed}"))),
                            ),
                    );

                if task.phase == TaskPhase::Running {
                    let cancel_hover_border = theme.danger;
                    bottom_row = bottom_row.child(
                        div()
                            .id(("task-card-cancel-btn", task_id as usize))
                            .px(px(9.0))
                            .py(px(3.0))
                            .rounded(px(SHAPE_XS))
                            .border_1()
                            .border_color(theme.border_subtle)
                            .cursor_pointer()
                            .bg(theme.err_container)
                            .hover(move |s| s.bg(cancel_hover).border_color(cancel_hover_border))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.danger)
                            .whitespace_nowrap()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.telemetry.update(cx, |state, cx| {
                                    state.cancel_market_task(task_id, cx);
                                });
                            }))
                            .child(t(lang, "取消", "Cancel")),
                    );
                }

                let mut card = div()
                    .id(("task-history-card", task_id as usize))
                    .relative()
                    .p(px(11.0))
                    .pl(px(if is_selected { 14.0 } else { 11.0 }))
                    .rounded(px(SHAPE_LG))
                    .border_1()
                    .border_color(if is_selected {
                        theme.accent.opacity(0.45)
                    } else {
                        theme.border_subtle
                    })
                    .cursor_pointer()
                    .bg(if is_selected {
                        theme
                            .accent
                            .opacity(if theme.is_dark { 0.14 } else { 0.08 })
                    } else {
                        theme.surface_container
                    })
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_task_id = Some(task_id);
                        cx.notify();
                    }));

                if is_selected {
                    card = card.child(
                        div()
                            .absolute()
                            .left(px(4.0))
                            .top(px(10.0))
                            .bottom(px(10.0))
                            .w(px(3.0))
                            .rounded(px(SHAPE_XS))
                            .bg(theme.accent),
                    );
                } else {
                    card = card.hover(move |s| s.bg(card_hover).border_color(card_hover_border));
                }

                card = card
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
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(SharedString::from(task.title.clone())),
                            )
                            .child(Self::render_chip(kind_label, kind_fg, kind_bg, false)),
                    )
                    .child(bottom_row);

                left_scroll = left_scroll.child(card);
            }
        }

        // Compact Collapsible Section: Coolview-Managed AppImages
        let managed_toggle_hover = theme.surface_high;
        let managed_toggle_hover_border = theme.border_strong;
        let managed_header = div()
            .id("managed-apps-collapse-toggle")
            .mt(px(4.0))
            .px(px(11.0))
            .py(px(8.0))
            .rounded(px(SHAPE_MD))
            .border_1()
            .border_color(theme.border_subtle)
            .bg(theme.surface_container)
            .hover(move |s| {
                s.bg(managed_toggle_hover)
                    .border_color(managed_toggle_hover_border)
            })
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.managed_apps_expanded = !this.managed_apps_expanded;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.0))
                            .text_color(theme.text_muted)
                            .child(if self.managed_apps_expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(t(lang, "本地 AppImage 应用", "Local AppImages")),
                    ),
            )
            .child(Self::render_chip(
                format!("{}", managed_apps.len()),
                theme.text_secondary,
                theme.surface_high,
                true,
            ));

        left_scroll = left_scroll.child(managed_header);

        if self.managed_apps_expanded {
            if managed_apps.is_empty() {
                left_scroll = left_scroll.child(
                    div()
                        .px(px(14.0))
                        .py(px(12.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.0))
                        .text_color(theme.text_muted)
                        .text_center()
                        .child(t(
                            lang,
                            "尚未在 ~/Applications 安装任何本地 AppImage 应用",
                            "No local AppImages installed in ~/Applications yet",
                        )),
                );
            } else {
                let copy_hover = theme.surface_highest;
                let copy_hover_border = theme.border_strong;
                let copy_hover_fg = theme.text_primary;
                for (idx, rec) in managed_apps.iter().enumerate() {
                    let path_str = rec.install_path.to_string_lossy().into_owned();
                    let path_copy = path_str.clone();
                    let copy_key = format!("managed-path:{}", rec.app_id);
                    let is_copied = self.copied_key.as_deref() == Some(copy_key.as_str());

                    let mut copy_path_btn = div()
                        .id(("managed-copy-path-btn", idx))
                        .px(px(9.0))
                        .py(px(3.5))
                        .rounded(px(SHAPE_XS))
                        .border_1()
                        .border_color(if is_copied {
                            theme.status_healthy
                        } else {
                            theme.border_subtle
                        })
                        .cursor_pointer()
                        .bg(if is_copied {
                            theme.status_healthy_bg
                        } else {
                            theme.surface_high
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if is_copied {
                            theme.status_healthy
                        } else {
                            theme.text_secondary
                        })
                        .whitespace_nowrap()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.copy_with_feedback(copy_key.clone(), path_copy.clone(), cx);
                        }))
                        .child(Self::render_icon(
                            if is_copied {
                                IconName::Check
                            } else {
                                IconName::Copy
                            },
                            11.5,
                            if is_copied {
                                theme.status_healthy
                            } else {
                                theme.text_secondary
                            },
                        ))
                        .child(if is_copied {
                            t(lang, "已复制", "Copied")
                        } else {
                            t(lang, "复制路径", "Copy Path")
                        });

                    if !is_copied {
                        copy_path_btn = copy_path_btn.hover(move |s| {
                            s.bg(copy_hover)
                                .border_color(copy_hover_border)
                                .text_color(copy_hover_fg)
                        });
                    }

                    left_scroll = left_scroll.child(
                        div()
                            .p(px(10.0))
                            .rounded(px(SHAPE_MD))
                            .bg(theme.surface_container)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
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
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .truncate()
                                            .child(SharedString::from(rec.name.clone())),
                                    )
                                    .child(Self::render_chip(
                                        rec.version.clone(),
                                        theme.accent,
                                        theme.accent.opacity(if theme.is_dark {
                                            0.16
                                        } else {
                                            0.11
                                        }),
                                        true,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .font_family(mono_font_family())
                                            .text_size(px(11.5))
                                            .text_color(theme.text_muted)
                                            .truncate()
                                            .child(SharedString::from(path_str)),
                                    )
                                    .child(copy_path_btn),
                            ),
                    );
                }
            }
        }

        let mut left_pane = div().flex().flex_col().gap(px(10.0)).min_h_0();
        if split_layout {
            left_pane = left_pane.w(px(left_w)).flex_shrink_0().h_full();
        } else {
            left_pane = left_pane.w_full().h(px(280.0)).flex_shrink_0();
        }
        left_pane = left_pane.child(top_filter_bar).child(left_scroll);

        // ---------------------------------------------------------------------
        // Right Pane: Dedicated Full-Height Terminal Console
        // ---------------------------------------------------------------------
        let mut right_pane = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p(px(14.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .when(!theme.is_dark, |s| s.shadow_xs())
            .flex()
            .flex_col()
            .gap(px(10.0));
        if split_layout {
            right_pane = right_pane.h_full();
        } else {
            right_pane = right_pane.min_h(px(280.0));
        }

        if let Some(task) = active_task {
            let task_id = task.task_id;
            let dot_color = match task.phase {
                TaskPhase::Running => theme.accent,
                TaskPhase::Succeeded => theme.status_healthy,
                TaskPhase::Failed => theme.status_critical,
                TaskPhase::Cancelled => theme.text_muted,
            };

            let elapsed =
                Self::format_elapsed(task.started_at_unix, task.finished_at_unix, now_unix);
            let rel_time = Self::format_relative_time(task.started_at_unix, now_unix, lang);
            let copy_log_key = format!("task-log:{task_id}");
            let log_copied = self.copied_key.as_deref() == Some(copy_log_key.as_str());
            let full_log_text = if task.log_lines.is_empty() {
                format!("$ {}", task.command_preview)
            } else {
                format!("$ {}\n{}", task.command_preview, task.log_lines.join("\n"))
            };
            let cancel_hover = theme.status_critical_bg;
            let cancel_hover_border = theme.danger;
            let copy_hover = theme.surface_highest;
            let copy_hover_border = theme.border_strong;
            let copy_hover_fg = theme.text_primary;

            let mut header_actions = div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0));

            if task.phase == TaskPhase::Running {
                header_actions = header_actions.child(
                    div()
                        .id(("console-cancel-btn", task_id as usize))
                        .px(px(12.0))
                        .py(px(5.5))
                        .rounded(px(SHAPE_SM))
                        .border_1()
                        .border_color(theme.border_subtle)
                        .cursor_pointer()
                        .bg(theme.err_container)
                        .hover(move |s| s.bg(cancel_hover).border_color(cancel_hover_border))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.danger)
                        .whitespace_nowrap()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.telemetry.update(cx, |state, cx| {
                                state.cancel_market_task(task_id, cx);
                            });
                        }))
                        .child(t(lang, "取消任务", "Cancel")),
                );
            }

            let mut copy_log_btn = div()
                .id(("console-copy-log-btn", task_id as usize))
                .px(px(12.0))
                .py(px(5.5))
                .rounded(px(SHAPE_SM))
                .border_1()
                .border_color(if log_copied {
                    theme.status_healthy
                } else {
                    theme.border_subtle
                })
                .cursor_pointer()
                .bg(if log_copied {
                    theme.status_healthy_bg
                } else {
                    theme.surface_high
                })
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if log_copied {
                    theme.status_healthy
                } else {
                    theme.text_secondary
                })
                .whitespace_nowrap()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.copy_with_feedback(copy_log_key.clone(), full_log_text.clone(), cx);
                }))
                .child(Self::render_icon(
                    if log_copied {
                        IconName::Check
                    } else {
                        IconName::Copy
                    },
                    12.0,
                    if log_copied {
                        theme.status_healthy
                    } else {
                        theme.text_secondary
                    },
                ))
                .child(if log_copied {
                    t(lang, "已复制日志", "Log Copied")
                } else {
                    t(lang, "复制完整日志", "Copy Full Log")
                });

            if !log_copied {
                copy_log_btn = copy_log_btn.hover(move |s| {
                    s.bg(copy_hover)
                        .border_color(copy_hover_border)
                        .text_color(copy_hover_fg)
                });
            }

            header_actions = header_actions.child(copy_log_btn);

            let console_header = div()
                .flex_shrink_0()
                .px(px(14.0))
                .py(px(10.0))
                .bg(theme.surface_low)
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .w(px(14.0))
                                .h(px(14.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(dot_color.opacity(0.18))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_color)),
                        )
                        .child(Self::render_icon(
                            IconName::Terminal,
                            13.5,
                            theme.text_muted,
                        ))
                        .child(
                            div()
                                .min_w_0()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .truncate()
                                .child(SharedString::from(task.title.clone())),
                        )
                        .child(Self::render_task_phase_chip(task.phase, lang, theme))
                        .child(Self::render_chip(
                            format!("{rel_time} · {elapsed}"),
                            theme.text_secondary,
                            theme.surface_high,
                            true,
                        )),
                )
                .child(header_actions);

            let cmd_display = if task.command_preview.trim_start().starts_with("$ ") {
                task.command_preview.clone()
            } else {
                format!("$ {}", task.command_preview)
            };

            let command_strip = div()
                .flex_shrink_0()
                .px(px(14.0))
                .py(px(7.5))
                .bg(theme.surface_lowest)
                .border_b_1()
                .border_color(theme.border_subtle)
                .font_family(mono_font_family())
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.accent)
                .truncate()
                .child(SharedString::from(cmd_display));

            let mut terminal_output = div()
                .id(("task-console-scroll", task_id as usize))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.console_scroll_handle)
                .px(px(14.0))
                .pt(px(12.0))
                .pb(px(16.0))
                .font_family(mono_font_family())
                .font_weight(FontWeight::NORMAL)
                .text_size(px(terminal_font_sz))
                .line_height(px(terminal_font_sz + 6.0))
                .flex()
                .flex_col()
                .gap(px(4.5));

            if task.log_lines.is_empty() {
                terminal_output =
                    terminal_output.child(div().text_color(theme.text_muted).child(t(
                        lang,
                        "正在等待终端输出…",
                        "Waiting for terminal output…",
                    )));
            } else {
                terminal_output = terminal_output.children(task.log_lines.iter().map(|line| {
                    let color = Self::log_line_color(line, theme);
                    let weight = Self::log_line_weight(line);
                    div()
                        .font_weight(weight)
                        .text_color(color)
                        .child(SharedString::from(line.clone()))
                }));
            }

            let console_frame = div()
                .flex_1()
                .min_h_0()
                .rounded(px(SHAPE_MD))
                .bg(theme.surface_lowest)
                .border_1()
                .border_color(theme.border_subtle)
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(console_header)
                .child(command_strip)
                .child(terminal_output);

            right_pane = right_pane.child(console_frame);
        } else {
            right_pane = right_pane.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_lowest)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .p(px(24.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .font_family(mono_font_family())
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child(Self::render_icon(
                                IconName::Terminal,
                                14.5,
                                theme.text_secondary,
                            ))
                            .child(t(lang, "实时终端控制台", "Live Terminal Console")),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(theme.text_muted)
                            .text_center()
                            .child(t(
                                lang,
                                "发起任意应用安装或环境配置任务后，将在此实时输出完整终端日志",
                                "Run any app install or environment setup to stream live terminal output here",
                            )),
                    ),
            );
        }

        if split_layout {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_row()
                .gap(px(14.0))
                .child(left_pane)
                .child(right_pane)
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(left_pane)
                .child(right_pane)
                .into_any_element()
        }
    }

    // -------------------------------------------------------------------------
    // Sub-Tab 3: Installed (Existing Uninstaller — 100% preserved)
    // -------------------------------------------------------------------------

    fn render_filter_bar(
        &self,
        total_visible: usize,
        apps_loading: bool,
        show_source_chips: bool,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let filters = [
            (AppSourceFilter::All, t(lang, "全部", "All")),
            (AppSourceFilter::SystemPkg, t(lang, "系统包", "System")),
            (AppSourceFilter::Flatpak, "Flatpak"),
            (AppSourceFilter::Snap, "Snap"),
            (
                AppSourceFilter::AppImage,
                t(lang, "AppImage / 本地", "AppImage / Local"),
            ),
        ];
        let current = self.source_filter;
        let sort_by_size = self.sort_by_size;
        let hover_bg = theme.surface_high;
        let hover_border = theme.border_subtle;
        let hover_fg = theme.text_primary;
        let refresh_hover = theme.surface_high;

        let filter_chips = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .children(
                filters
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (filter, label))| {
                        let active = current == filter;
                        let mut chip = div()
                            .id(("apps-source-chip", idx))
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(SHAPE_SM))
                            .border_1()
                            .border_color(if active {
                                theme.border_subtle
                            } else {
                                theme.transparent
                            })
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .whitespace_nowrap()
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .when(active, |s| s.bg(glass_slider_bg(theme)))
                            .when(active && !theme.is_dark, |s| s.shadow_xs())
                            .text_color(if active {
                                theme.text_primary
                            } else {
                                theme.text_secondary
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.source_filter = filter;
                                cx.notify();
                            }));
                        if !active {
                            chip = chip.hover(move |s| {
                                s.bg(hover_bg)
                                    .border_color(hover_border)
                                    .text_color(hover_fg)
                            });
                        }
                        chip.flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .when(active, |el| {
                                el.child(Self::render_icon(IconName::Check, 11.5, theme.accent))
                            })
                            .child(label)
                    }),
            );

        let sort_segmented = div()
            .flex()
            .flex_row()
            .items_center()
            .p(px(3.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.pill_track_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .gap(px(2.0))
            .child(
                div()
                    .id("apps-sort-size")
                    .px(px(11.0))
                    .py(px(4.0))
                    .rounded(px(SHAPE_SM))
                    .border_1()
                    .border_color(if sort_by_size {
                        theme.border_subtle
                    } else {
                        theme.transparent
                    })
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .whitespace_nowrap()
                    .font_weight(if sort_by_size {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .when(sort_by_size, |s| s.bg(glass_slider_bg(theme)))
                    .when(sort_by_size && !theme.is_dark, |s| s.shadow_xs())
                    .text_color(if sort_by_size {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    })
                    .when(!sort_by_size, |el| {
                        el.hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.sort_by_size {
                            this.sort_by_size = true;
                            cx.notify();
                        }
                    }))
                    .child(t(lang, "按体积", "By Size")),
            )
            .child(
                div()
                    .id("apps-sort-name")
                    .px(px(11.0))
                    .py(px(4.0))
                    .rounded(px(SHAPE_SM))
                    .border_1()
                    .border_color(if !sort_by_size {
                        theme.border_subtle
                    } else {
                        theme.transparent
                    })
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .whitespace_nowrap()
                    .font_weight(if !sort_by_size {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .when(!sort_by_size, |s| s.bg(glass_slider_bg(theme)))
                    .when(!sort_by_size && !theme.is_dark, |s| s.shadow_xs())
                    .text_color(if !sort_by_size {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    })
                    .when(sort_by_size, |el| {
                        el.hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.sort_by_size {
                            this.sort_by_size = false;
                            cx.notify();
                        }
                    }))
                    .child(t(lang, "按名称", "By Name")),
            );

        let refresh_hover_border = theme.border_strong;
        let refresh_btn = div()
            .id("apps-refresh-btn")
            .px(px(13.0))
            .py(px(5.5))
            .rounded(px(SHAPE_SM))
            .border_1()
            .border_color(theme.border_subtle)
            .bg(theme.surface_container)
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.5))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text_primary)
            .whitespace_nowrap()
            .hover(move |s| s.bg(refresh_hover).border_color(refresh_hover_border))
            .on_click(cx.listener(|this, _, _, cx| {
                this.telemetry.update(cx, |state, cx| {
                    state.clear_uninstall_result(cx);
                    state.refresh_apps_async(cx);
                });
            }))
            .child(Self::render_icon(
                IconName::RefreshCw,
                12.0,
                theme.text_primary,
            ))
            .child(if apps_loading {
                t(lang, "扫描中…", "Scanning…")
            } else {
                t(lang, "刷新", "Refresh")
            });

        div()
            .flex_shrink_0()
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .whitespace_nowrap()
                            .child(format!(
                                "{} ({total_visible})",
                                t(lang, "已安装应用", "Installed Apps")
                            )),
                    )
                    .when(show_source_chips, |el| el.child(filter_chips)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(sort_segmented)
                    .child(refresh_btn),
            )
    }

    fn render_app_list(
        &self,
        apps: &[InstalledApp],
        apps_loading: bool,
        cache_empty: bool,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let hover_bg = theme.row_hover;
        let selected_bg = theme.row_selected;
        let selected_id = self.selected_id.clone();

        let body: AnyElement = if apps_loading && cache_empty {
            div()
                .id("apps-list-scroll")
                .flex_1()
                .min_h(px(180.0))
                .p(px(20.0))
                .rounded(px(SHAPE_MD))
                .border_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .text_center()
                        .child(t(
                            lang,
                            "正在扫描已安装桌面应用…",
                            "Scanning installed desktop applications…",
                        )),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(theme.text_muted)
                        .text_center()
                        .child(t(
                            lang,
                            "正在检索 APT / DNF / Pacman / Flatpak / Snap / AppImage 清单",
                            "Checking APT / DNF / Pacman / Flatpak / Snap / AppImage inventories",
                        )),
                )
                .into_any_element()
        } else if apps.is_empty() {
            div()
                .id("apps-list-scroll")
                .flex_1()
                .min_h(px(180.0))
                .p(px(20.0))
                .rounded(px(SHAPE_MD))
                .border_1()
                .border_color(theme.border_subtle)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.5))
                .text_color(theme.text_muted)
                .text_center()
                .child(t(
                    lang,
                    "没有匹配当前筛选条件的应用",
                    "No applications match the current filter",
                ))
                .into_any_element()
        } else {
            div()
                .id("apps-list-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pb(px(14.0))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .children(apps.iter().enumerate().map(|(idx, app)| {
                    let is_selected = selected_id.as_deref() == Some(app.id.as_str());
                    let (badge_label, badge_fg, badge_bg) =
                        Self::source_badge_spec(app.source, theme);
                    let size_label = if app.size_bytes > 0 {
                        format_bytes(app.size_bytes)
                    } else {
                        "—".to_string()
                    };
                    let subtitle = if app.version.trim().is_empty() {
                        app.package_name.clone()
                    } else if app.package_name.trim().is_empty()
                        || app.package_name.eq_ignore_ascii_case(&app.name)
                    {
                        app.version.clone()
                    } else {
                        format!("{} · {}", app.package_name, app.version)
                    };
                    let app_id = app.id.clone();

                    let row_hover_border = theme.border_strong;
                    let mut row = div()
                        .id(("apps-row", idx))
                        .relative()
                        .h(px(56.0))
                        .flex_shrink_0()
                        .pl(px(13.0))
                        .pr(px(11.0))
                        .rounded(px(SHAPE_MD))
                        .border_1()
                        .border_color(if is_selected {
                            theme.border_strong
                        } else {
                            theme.transparent
                        })
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.selected_id.as_deref() != Some(app_id.as_str()) {
                                this.selected_id = Some(app_id.clone());
                                this.remove_residuals = false;
                                this.telemetry.update(cx, |state, cx| {
                                    state.clear_uninstall_result(cx);
                                });
                                cx.notify();
                            }
                        }));

                    if is_selected {
                        row = row.bg(selected_bg).child(
                            div()
                                .absolute()
                                .left(px(4.0))
                                .top(px(10.0))
                                .bottom(px(10.0))
                                .w(px(3.0))
                                .rounded(px(SHAPE_XS))
                                .bg(theme.accent),
                        );
                    } else {
                        row = row.hover(move |s| s.bg(hover_bg).border_color(row_hover_border));
                    }

                    let mut name_row = div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .truncate()
                                .child(SharedString::from(app.name.clone())),
                        );
                    if app.is_protected {
                        name_row = name_row.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(12.5))
                                .text_color(theme.text_muted)
                                .flex_shrink_0()
                                .child(IconName::Shield),
                        );
                    }

                    row.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            .child(Self::render_app_icon(app, 36.0, theme))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(name_row)
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(theme.text_muted)
                                            .truncate()
                                            .child(SharedString::from(subtitle)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(Self::render_chip(badge_label, badge_fg, badge_bg, false))
                            .child(
                                div()
                                    .w(px(76.0))
                                    .flex()
                                    .justify_end()
                                    .font_family(mono_font_family())
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(SharedString::from(size_label)),
                            ),
                    )
                }))
                .into_any_element()
        };

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p(px(10.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .when(!theme.is_dark, |s| s.shadow_xs())
            .flex()
            .flex_col()
            .child(body)
    }

    fn render_kv_row(
        label: &'static str,
        value: String,
        use_mono: bool,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        let mut val_div = div()
            .min_w_0()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_primary)
            .text_right()
            .truncate();
        if use_mono {
            val_div = val_div.font_family(mono_font_family());
        }
        div()
            .min_h(px(20.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .text_size(px(12.5))
            .child(
                div()
                    .text_color(theme.text_muted)
                    .flex_shrink_0()
                    .child(label),
            )
            .child(val_div.child(SharedString::from(value)))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_studio_pane(
        &self,
        selected_app: Option<&InstalledApp>,
        last_result: Option<&coolview_app::UninstallResult>,
        apps_loading: bool,
        wide_layout: bool,
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut panel = div()
            .p(px(16.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .when(!theme.is_dark, |s| s.shadow_xs())
            .flex()
            .flex_col()
            .gap(px(12.0));

        if wide_layout {
            panel = panel.w(px(density.side_panel_w())).flex_shrink_0().h_full();
        } else {
            panel = panel.w_full().flex_shrink_0();
        }

        if let Some(res) = last_result {
            let (status_icon, fg, bg, title, subtitle) = if res.success {
                let title = if lang.is_zh() {
                    format!("已卸载「{}」", res.app_name)
                } else {
                    format!("Uninstalled \"{}\"", res.app_name)
                };
                let subtitle = if res.removed_residuals > 0 {
                    if lang.is_zh() {
                        format!(
                            "已同步清理 {} 项用户配置与缓存（释放 {}）",
                            res.removed_residuals,
                            format_bytes(res.removed_residual_bytes)
                        )
                    } else {
                        format!(
                            "Cleaned {} user config/cache item(s), freed {}",
                            res.removed_residuals,
                            format_bytes(res.removed_residual_bytes)
                        )
                    }
                } else {
                    t(
                        lang,
                        "应用本体已从系统移除",
                        "Application removed from system",
                    )
                    .to_string()
                };
                (
                    IconName::Check,
                    theme.status_healthy,
                    theme.status_healthy_bg,
                    title,
                    subtitle,
                )
            } else {
                let title = if lang.is_zh() {
                    format!("卸载「{}」失败", res.app_name)
                } else {
                    format!("Failed to uninstall \"{}\"", res.app_name)
                };
                let trimmed_output = res.output.trim();
                let subtitle = if !trimmed_output.is_empty() {
                    trimmed_output
                        .lines()
                        .take(2)
                        .collect::<Vec<_>>()
                        .join("\n")
                } else {
                    t(
                        lang,
                        "请检查权限或包管理器状态",
                        "Check permissions or package manager status",
                    )
                    .to_string()
                };
                (
                    IconName::TriangleAlert,
                    theme.status_critical,
                    theme.err_container,
                    title,
                    subtitle,
                )
            };

            let dismiss_hover = theme.row_hover;

            panel = panel.child(
                div()
                    .p(px(10.0))
                    .rounded(px(SHAPE_MD))
                    .bg(bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(Self::render_icon(status_icon, 13.0, fg))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(fg)
                                            .truncate()
                                            .child(SharedString::from(title)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("apps-dismiss-uninstall-result")
                                    .flex_shrink_0()
                                    .px(px(5.0))
                                    .py(px(1.5))
                                    .rounded(px(SHAPE_SM))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(13.0))
                                    .text_color(fg)
                                    .hover(move |s| s.bg(dismiss_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.telemetry.update(cx, |s, cx| {
                                            s.clear_uninstall_result(cx);
                                        });
                                    }))
                                    .child(IconName::X),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(fg)
                            .child(SharedString::from(subtitle)),
                    ),
            );
        }

        let Some(app) = selected_app else {
            return panel.child(
                div()
                    .flex_1()
                    .min_h(px(160.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .p(px(20.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .text_center()
                            .child(t(lang, "应用详情工作台", "App Inspector Studio")),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(theme.text_muted)
                            .text_center()
                            .child(t(
                                lang,
                                "在左侧选择一个应用以查看包信息、用户残留与安全卸载选项",
                                "Select an app from the list to inspect metadata, residual data, and uninstall options",
                            )),
                    ),
            );
        };

        let (badge_label, badge_fg, badge_bg) = Self::source_badge_spec(app.source, theme);
        let size_str = if app.size_bytes > 0 {
            format_bytes(app.size_bytes)
        } else {
            "—".to_string()
        };
        let version_str = if app.version.trim().is_empty() {
            "—".to_string()
        } else {
            app.version.clone()
        };
        let exec_str = app
            .exec_path
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "—".to_string());

        let residual_total_bytes: u64 = app.residuals.iter().map(|r| r.size_bytes).sum();
        let remove_residuals = self.remove_residuals;
        let toggle_hover = theme.row_hover;

        // Scrollable body inside the studio
        let mut scroll_body = div()
            .id("apps-studio-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb(px(14.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            // App Hero Header
            .child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(Self::render_app_icon(app, 40.0, theme))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(SharedString::from(app.name.clone())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(Self::render_chip(
                                        badge_label,
                                        badge_fg,
                                        badge_bg,
                                        false,
                                    ))
                                    .child(Self::render_chip(
                                        size_str.clone(),
                                        theme.text_secondary,
                                        theme.surface_high,
                                        true,
                                    )),
                            ),
                    ),
            )
            // Metadata KV block
            .child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(Self::render_kv_row(
                        t(lang, "软件包名", "Package"),
                        app.package_name.clone(),
                        true,
                        theme,
                    ))
                    .child(Self::render_kv_row(
                        t(lang, "版本", "Version"),
                        version_str,
                        true,
                        theme,
                    ))
                    .child(Self::render_kv_row(
                        t(lang, "安装体积", "Installed Size"),
                        size_str,
                        true,
                        theme,
                    ))
                    .child(Self::render_kv_row(
                        t(lang, "可执行路径", "Exec Path"),
                        exec_str,
                        true,
                        theme,
                    )),
            );

        // Residual user files section
        let mut residuals_card = div()
            .p(px(12.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.stage_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(t(
                                lang,
                                "用户配置与缓存残留",
                                "User Config & Cache Residuals",
                            )),
                    )
                    .child(Self::render_chip(
                        if residual_total_bytes > 0 {
                            format_bytes(residual_total_bytes)
                        } else {
                            format!("{}", app.residuals.len())
                        },
                        theme.text_secondary,
                        theme.surface_high,
                        true,
                    )),
            );

        if app.residuals.is_empty() {
            residuals_card = residuals_card.child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(t(
                        lang,
                        "未检测到关联的 ~/.config 或 ~/.cache 残留目录",
                        "No associated ~/.config or ~/.cache residual directories found",
                    )),
            );
        } else {
            let mut res_list = div()
                .rounded(px(SHAPE_SM))
                .bg(theme.surface_container)
                .border_1()
                .border_color(theme.border_subtle)
                .overflow_hidden()
                .flex()
                .flex_col();
            for (idx, residual) in app.residuals.iter().enumerate() {
                let path_text = residual.path.to_string_lossy().into_owned();
                let res_size = if residual.size_bytes > 0 {
                    format_bytes(residual.size_bytes)
                } else {
                    "—".to_string()
                };
                res_list = res_list.child(
                    div()
                        .px(px(9.0))
                        .py(px(6.0))
                        .when(idx > 0, |el| {
                            el.border_t_1().border_color(theme.border_subtle)
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(mono_font_family())
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .truncate()
                                .child(SharedString::from(path_text)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(mono_font_family())
                                .text_size(px(11.5))
                                .text_color(theme.text_muted)
                                .child(SharedString::from(res_size)),
                        ),
                );
            }
            residuals_card = residuals_card.child(res_list);
        }

        // Clickable residual cleanup toggle checkbox
        residuals_card = residuals_card.child(
            div()
                .id("apps-remove-residuals-toggle")
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(SHAPE_SM))
                .cursor_pointer()
                .hover(move |s| s.bg(toggle_hover))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.remove_residuals = !this.remove_residuals;
                    cx.notify();
                }))
                .child(
                    div()
                        .w(px(16.0))
                        .h(px(16.0))
                        .flex_shrink_0()
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(if remove_residuals {
                            theme.accent
                        } else {
                            theme.border_strong
                        })
                        .bg(if remove_residuals {
                            theme.accent
                        } else {
                            theme.surface_container
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.on_accent)
                        .children(remove_residuals.then_some(IconName::Check)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_primary)
                        .child(t(
                            lang,
                            "同时清理用户配置与缓存",
                            "Also remove user config & cache",
                        )),
                ),
        );

        scroll_body = scroll_body.child(residuals_card);

        // Footer CTA button
        let cta: AnyElement = if app.is_protected {
            div()
                .flex_shrink_0()
                .w_full()
                .h(px(40.0))
                .px(px(16.0))
                .rounded(px(SHAPE_SM))
                .border_1()
                .border_color(theme.border_subtle)
                .bg(theme.surface_high)
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(7.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(Self::render_icon(IconName::Shield, 14.0, theme.text_muted))
                .child(t(lang, "系统核心组件受保护", "Protected System Component"))
                .into_any_element()
        } else {
            let app_clone = app.clone();
            let err_hover = theme.status_critical_bg;
            let err_hover_border = theme.danger;
            div()
                .id("apps-uninstall-cta")
                .flex_shrink_0()
                .w_full()
                .h(px(40.0))
                .px(px(16.0))
                .rounded(px(SHAPE_SM))
                .border_1()
                .border_color(theme.border_subtle)
                .cursor_pointer()
                .bg(theme.err_container)
                .hover(move |s| s.bg(err_hover).border_color(err_hover_border))
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(7.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.danger)
                .whitespace_nowrap()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.confirm_target = Some(app_clone.clone());
                    cx.notify();
                }))
                .child(Self::render_icon(IconName::Trash, 14.0, theme.danger))
                .child(if apps_loading {
                    t(lang, "正在执行操作…", "Operation in progress…")
                } else {
                    t(lang, "卸载应用", "Uninstall App")
                })
                .into_any_element()
        };

        panel.child(scroll_body).child(cta)
    }

    fn render_confirm_modal(
        &self,
        app: &InstalledApp,
        vw: f32,
        vh: f32,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let max_modal_w = (vw - 32.0).max(260.0);
        let modal_w = (vw - 48.0).clamp(320.0_f32.min(max_modal_w), 540.0_f32.min(max_modal_w));
        let max_modal_h = (vh - 40.0).max(220.0);
        let modal_max_h = (vh - 64.0).clamp(240.0_f32.min(max_modal_h), 640.0_f32.min(max_modal_h));
        let backdrop_bg = theme.scrim;
        let remove_residuals = self.remove_residuals;
        let cmd_preview = preview_uninstall_command(app, remove_residuals);
        let (badge_label, badge_fg, badge_bg) = Self::source_badge_spec(app.source, theme);
        let app_confirm = app.clone();
        let cancel_hover = theme.surface_highest;
        let cancel_hover_border = theme.border_strong;
        let cancel_hover_fg = theme.text_primary;
        let exec_hover = theme.status_critical_bg;
        let exec_hover_border = theme.danger;

        let mut modal_body = div()
            .id("apps-confirm-modal-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(12.0))
            // Command preview
            .child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .child(Self::render_icon(
                                IconName::Terminal,
                                12.0,
                                theme.text_muted,
                            ))
                            .child(t(lang, "执行命令预览", "Command Preview")),
                    )
                    .child(
                        div()
                            .p(px(9.0))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.surface_lowest)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .font_family(mono_font_family())
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.accent)
                            .child(SharedString::from(cmd_preview)),
                    ),
            );

        // Optional residual paths preview
        if remove_residuals && !app.residuals.is_empty() {
            let mut res_items = div()
                .id("apps-modal-residuals-scroll")
                .max_h(px(140.0))
                .overflow_y_scroll()
                .pb(px(6.0))
                .flex()
                .flex_col()
                .gap(px(4.0));

            for r in &app.residuals {
                let path_str = r.path.to_string_lossy().into_owned();
                let sz = if r.size_bytes > 0 {
                    format_bytes(r.size_bytes)
                } else {
                    "—".to_string()
                };
                res_items = res_items.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .font_family(mono_font_family())
                        .text_size(px(11.5))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(theme.text_secondary)
                                .truncate()
                                .child(SharedString::from(path_str)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(theme.danger)
                                .child(SharedString::from(sz)),
                        ),
                );
            }

            modal_body = modal_body.child(
                div()
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.danger)
                            .child(format!(
                                "{} ({})",
                                t(
                                    lang,
                                    "同时删除以下用户残留目录",
                                    "User residual paths to be removed",
                                ),
                                app.residuals.len()
                            )),
                    )
                    .child(res_items),
            );
        }

        let modal_card = div()
            .id("apps-confirm-modal-card")
            .relative()
            .w(px(modal_w))
            .max_h(px(modal_max_h))
            .rounded(px(SHAPE_SHEET))
            .bg(theme.elevated_surface)
            .border_1()
            .border_color(theme.glass_outer_edge)
            .overflow_hidden()
            .shadow_lg()
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .on_click(|_ev, _window, cx| {
                cx.stop_propagation();
            })
            // 1px top specular light-refraction rim
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(12.0))
                    .right(px(12.0))
                    .h(px(1.0))
                    .bg(theme.glass_specular_rim),
            )
            // Header
            .child(
                div()
                    .flex_shrink_0()
                    .pb(px(12.0))
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(Self::render_app_icon(app, 36.0, theme))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_size(px(15.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.text_primary)
                                            .truncate()
                                            .child(SharedString::from(format!(
                                                "{} {}",
                                                t(lang, "确认卸载", "Confirm Uninstall"),
                                                app.name
                                            ))),
                                    )
                                    .child(Self::render_chip(badge_label, badge_fg, badge_bg, false)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(theme.text_secondary)
                                    .child(t(
                                        lang,
                                        "系统将通过原生包管理器执行以下卸载命令（可能需要 Polkit 授权）：",
                                        "The following native uninstall command will be executed (Polkit auth may be required):",
                                    )),
                            ),
                    ),
            )
            // Scrollable Body
            .child(modal_body)
            // Footer Action Buttons
            .child(
                div()
                    .flex_shrink_0()
                    .pt(px(12.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id("apps-confirm-cancel")
                            .px(px(18.0))
                            .py(px(8.5))
                            .rounded(px(SHAPE_SM))
                            .border_1()
                            .border_color(theme.border_subtle)
                            .cursor_pointer()
                            .bg(theme.surface_container)
                            .hover(move |s| {
                                s.bg(cancel_hover)
                                    .border_color(cancel_hover_border)
                                    .text_color(cancel_hover_fg)
                            })
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .whitespace_nowrap()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_target = None;
                                cx.notify();
                            }))
                            .child(t(lang, "取消", "Cancel")),
                    )
                    .child(
                        div()
                            .id("apps-confirm-execute")
                            .px(px(18.0))
                            .py(px(8.5))
                            .rounded(px(SHAPE_SM))
                            .border_1()
                            .border_color(theme.border_subtle)
                            .cursor_pointer()
                            .bg(theme.err_container)
                            .hover(move |s| s.bg(exec_hover).border_color(exec_hover_border))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.danger)
                            .whitespace_nowrap()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let target = app_confirm.clone();
                                let purge = this.remove_residuals;
                                this.confirm_target = None;
                                this.telemetry.update(cx, |state, cx| {
                                    state.uninstall_app_async(target, purge, cx);
                                });
                                cx.notify();
                            }))
                            .child(Self::render_icon(IconName::Trash, 13.5, theme.danger))
                            .child(t(lang, "确认卸载", "Confirm Uninstall")),
                    ),
            );

        div()
            .id("apps-confirm-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(backdrop_bg)
            .flex()
            .items_center()
            .justify_center()
            .p(px(20.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.confirm_target = None;
                cx.notify();
            }))
            .child(modal_card)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_installed_tab(
        &self,
        apps_cache: &[InstalledApp],
        apps_loading: bool,
        last_result: Option<&coolview_app::UninstallResult>,
        wide_layout: bool,
        show_sidebar: bool,
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = self.search_query.trim().to_ascii_lowercase();
        let mut visible_apps: Vec<InstalledApp> = apps_cache
            .iter()
            .filter(|app| self.source_filter.matches(app.source))
            .filter(|app| {
                if query.is_empty() {
                    return true;
                }
                app.name.to_ascii_lowercase().contains(&query)
                    || app.package_name.to_ascii_lowercase().contains(&query)
                    || app.id.to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        if self.sort_by_size {
            visible_apps.sort_by(|a, b| {
                b.size_bytes.cmp(&a.size_bytes).then_with(|| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                })
            });
        } else {
            visible_apps.sort_by(|a, b| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
                    .then_with(|| b.size_bytes.cmp(&a.size_bytes))
            });
        }

        let selected_app = self
            .selected_id
            .as_deref()
            .and_then(|id| apps_cache.iter().find(|a| a.id == id));

        let filter_bar = self.render_filter_bar(
            visible_apps.len(),
            apps_loading,
            !show_sidebar,
            lang,
            theme,
            cx,
        );
        let list_pane = self.render_app_list(
            &visible_apps,
            apps_loading,
            apps_cache.is_empty(),
            lang,
            theme,
            cx,
        );
        let studio_pane = self.render_studio_pane(
            selected_app,
            last_result,
            apps_loading,
            wide_layout,
            density,
            lang,
            theme,
            cx,
        );

        let content_area: AnyElement = if wide_layout {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_row()
                .gap(px(14.0))
                .child(list_pane)
                .child(studio_pane)
                .into_any_element()
        } else {
            div()
                .id("apps-compact-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pb(px(14.0))
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(div().h(px(360.0)).flex().flex_col().child(list_pane))
                .child(studio_pane)
                .into_any_element()
        };

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(filter_bar)
            .child(content_area)
            .into_any_element()
    }

    // =========================================================================
    // TAB 4: THIRD-PARTY / GITHUB UPDATES CENTER
    // =========================================================================

    fn open_track_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.track_modal_open = true;
        self.track_modal_error = None;
        self.track_target_kind = TrackedTargetKind::AppImage;
        self.track_repo_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.track_path_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        cx.notify();
    }

    fn open_bind_modal(
        &mut self,
        item: ThirdPartySoftwareItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bind_target = Some(item);
        self.bind_modal_error = None;
        self.bind_repo_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        cx.notify();
    }

    fn render_third_party_icon(
        item: &ThirdPartySoftwareItem,
        size_px: f32,
        theme: &ThemePalette,
    ) -> AnyElement {
        let lookup_key = item
            .managed_app_id
            .as_deref()
            .or(item.package_name.as_deref())
            .unwrap_or(&item.name);

        let resolved_path = crate::market_icons::resolve_or_fetch_market_icon(
            lookup_key,
            None,
            &item.name,
            lookup_key,
        )
        .or_else(|| {
            let origin = ProcessOrigin::DesktopApp {
                app_id: lookup_key.to_string(),
            };
            resolve_process_icon(&item.name, lookup_key, &origin)
        });

        let radius = (size_px * 0.24).clamp(6.0, 11.0);
        if let Some(path) = resolved_path {
            return div()
                .w(px(size_px))
                .h(px(size_px))
                .flex_shrink_0()
                .rounded(px(radius))
                .bg(theme.surface_lowest)
                .border_1()
                .border_color(theme.border_subtle)
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .child(img(path).w(px(size_px)).h(px(size_px)))
                .into_any_element();
        }

        let font_sz = (size_px * 0.42).clamp(10.0, 15.0);
        let initials = avatar_initials(&item.name);
        div()
            .w(px(size_px))
            .h(px(size_px))
            .flex_shrink_0()
            .rounded(px(radius))
            .bg(theme.avatar_color(&item.name))
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(font_sz))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(0.0, 0.0, 1.0, 0.96))
            .child(SharedString::from(initials))
            .into_any_element()
    }

    fn third_party_source_badge_colors(source: ThirdPartySource, theme: &ThemePalette) -> (Hsla, Hsla) {
        match source {
            ThirdPartySource::ManagedAppImage => (theme.gpu_emerald_fill, theme.gpu_emerald),
            ThirdPartySource::LocalAppImage => (theme.cpu_blue_fill, theme.cpu_blue),
            ThirdPartySource::SideloadedDeb
            | ThirdPartySource::SideloadedRpm
            | ThirdPartySource::ArchForeign => (theme.mem_violet_fill, theme.mem_violet),
            ThirdPartySource::LocalCliBinary | ThirdPartySource::CargoTool => {
                (theme.disk_amber_fill, theme.disk_amber)
            }
            ThirdPartySource::ManualTracked => (theme.accent.opacity(0.14), theme.accent),
        }
    }

    fn third_party_matches_query(item: &ThirdPartySoftwareItem, query_lower: &str, is_zh: bool) -> bool {
        if query_lower.is_empty() {
            return true;
        }
        item.name.to_ascii_lowercase().contains(query_lower)
            || item
                .github_repo
                .as_deref()
                .is_some_and(|r| r.to_ascii_lowercase().contains(query_lower))
            || item
                .package_name
                .as_deref()
                .is_some_and(|p| p.to_ascii_lowercase().contains(query_lower))
            || item
                .local_path
                .as_ref()
                .is_some_and(|p| p.to_string_lossy().to_ascii_lowercase().contains(query_lower))
            || item
                .source
                .badge(is_zh)
                .to_ascii_lowercase()
                .contains(query_lower)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_updates_tab(
        &self,
        report: Option<&ThirdPartyUpdateReport>,
        scanning: bool,
        include_toolchains: bool,
        error: Option<&str>,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_zh = lang == AppLanguage::ZhCn;
        let query_lower = self.search_query.trim().to_ascii_lowercase();
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let tracked_count = report.map(|r| r.tracked_count()).unwrap_or(0);
        let updatable_count = report.map(|r| r.updatable_count()).unwrap_or(0);
        let rate_limit: Option<&GitHubRateLimit> = report.and_then(|r| r.rate_limit.as_ref());
        let last_scanned_label = report
            .filter(|r| r.scanned_at_unix > 0)
            .map(|r| Self::format_relative_time(r.scanned_at_unix, now_unix, lang));

        let mut updatable_items: Vec<ThirdPartySoftwareItem> = Vec::new();
        let mut unbound_items: Vec<ThirdPartySoftwareItem> = Vec::new();
        let mut up_to_date_items: Vec<ThirdPartySoftwareItem> = Vec::new();
        let mut other_tracked_items: Vec<ThirdPartySoftwareItem> = Vec::new();

        if let Some(r) = report {
            for item in &r.items {
                if !Self::third_party_matches_query(item, &query_lower, is_zh) {
                    continue;
                }
                match &item.status {
                    ThirdPartyUpdateStatus::UpdateAvailable
                    | ThirdPartyUpdateStatus::NoCompatibleAsset => {
                        updatable_items.push(item.clone())
                    }
                    ThirdPartyUpdateStatus::Unbound => unbound_items.push(item.clone()),
                    ThirdPartyUpdateStatus::UpToDate => up_to_date_items.push(item.clone()),
                    ThirdPartyUpdateStatus::CheckFailed(_) => {
                        other_tracked_items.push(item.clone())
                    }
                }
            }
        }

        let auto_updatable_items: Vec<ThirdPartySoftwareItem> = updatable_items
            .iter()
            .filter(|item| item.can_auto_update)
            .cloned()
            .collect();

        let all_auto_ids: Vec<String> = auto_updatable_items.iter().map(|i| i.id.clone()).collect();
        let all_auto_selected = !all_auto_ids.is_empty()
            && all_auto_ids
                .iter()
                .all(|id| self.selected_update_ids.contains(id));

        let selected_batch_items: Vec<ThirdPartySoftwareItem> = if self.selected_update_ids.is_empty()
        {
            auto_updatable_items.clone()
        } else {
            auto_updatable_items
                .iter()
                .filter(|item| self.selected_update_ids.contains(&item.id))
                .cloned()
                .collect()
        };

        let is_dark = theme.is_dark;
        let btn_hover_bg = theme.surface_highest;
        let btn_hover_border = theme.border_strong;
        let btn_hover_fg = theme.text_primary;
        let accent_hover_bg = theme.accent.opacity(0.88);
        let row_hover_bg = theme.row_hover;
        let danger_hover_bg = theme.status_critical.opacity(0.18);

        let quota_value = match rate_limit {
            Some(rl) => format!("{} / {}", rl.remaining, rl.limit),
            None => t(lang, "未查询", "—").to_string(),
        };
        let quota_low = rate_limit.is_some_and(|rl| rl.remaining <= 10);

        // ── Top Summary & Controls Header ──
        let header_bar = div()
            .w_full()
            .p(px(14.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_start()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .w(px(26.0))
                                            .h(px(26.0))
                                            .rounded(px(SHAPE_SM))
                                            .bg(theme.accent.opacity(0.14))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(Self::render_icon(
                                                IconName::RefreshCw,
                                                14.0,
                                                theme.accent,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(14.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(t(
                                                lang,
                                                "第三方 / GitHub 软件更新中心",
                                                "Third-Party & GitHub Updates",
                                            )),
                                    )
                                    .when_some(last_scanned_label, |el, rel| {
                                        el.child(
                                            div()
                                                .px(px(7.0))
                                                .py(px(2.0))
                                                .rounded(px(999.0))
                                                .bg(theme.surface_high)
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.0))
                                                .text_size(px(10.5))
                                                .text_color(theme.text_muted)
                                                .child(Self::render_icon(
                                                    IconName::Clock,
                                                    10.0,
                                                    theme.text_muted,
                                                ))
                                                .child(SharedString::from(format!(
                                                    "{} {}",
                                                    t(lang, "上次检查", "Checked"),
                                                    rel
                                                ))),
                                        )
                                    }),
                            )
                            .child(
                                // KPI stat pills
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .px(px(9.0))
                                            .py(px(3.5))
                                            .rounded(px(SHAPE_SM))
                                            .bg(theme.surface_low)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(5.0))
                                            .text_size(px(11.5))
                                            .child(
                                                div()
                                                    .text_color(theme.text_muted)
                                                    .child(t(lang, "已追踪", "Tracked")),
                                            )
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.text_primary)
                                                    .child(SharedString::from(format!(
                                                        "{tracked_count}"
                                                    ))),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .px(px(9.0))
                                            .py(px(3.5))
                                            .rounded(px(SHAPE_SM))
                                            .bg(if updatable_count > 0 {
                                                theme.status_warning_bg
                                            } else {
                                                theme.surface_low
                                            })
                                            .border_1()
                                            .border_color(if updatable_count > 0 {
                                                theme.status_warning.opacity(0.35)
                                            } else {
                                                theme.border_subtle
                                            })
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(5.0))
                                            .text_size(px(11.5))
                                            .child(
                                                div()
                                                    .text_color(if updatable_count > 0 {
                                                        theme.status_warning
                                                    } else {
                                                        theme.text_muted
                                                    })
                                                    .child(t(lang, "可更新", "Updates")),
                                            )
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(if updatable_count > 0 {
                                                        theme.status_warning
                                                    } else {
                                                        theme.text_primary
                                                    })
                                                    .child(SharedString::from(format!(
                                                        "{updatable_count}"
                                                    ))),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .px(px(9.0))
                                            .py(px(3.5))
                                            .rounded(px(SHAPE_SM))
                                            .bg(if quota_low {
                                                theme.status_warning_bg
                                            } else {
                                                theme.surface_low
                                            })
                                            .border_1()
                                            .border_color(if quota_low {
                                                theme.status_warning.opacity(0.35)
                                            } else {
                                                theme.border_subtle
                                            })
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(5.0))
                                            .text_size(px(11.5))
                                            .child(
                                                div()
                                                    .text_color(theme.text_muted)
                                                    .child("GitHub API"),
                                            )
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(if quota_low {
                                                        theme.status_warning
                                                    } else {
                                                        theme.text_secondary
                                                    })
                                                    .child(SharedString::from(quota_value)),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        // Action buttons
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("upd-toggle-toolchains")
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(if include_toolchains {
                                        theme.accent.opacity(0.14)
                                    } else {
                                        theme.surface_high
                                    })
                                    .border_1()
                                    .border_color(if include_toolchains {
                                        theme.accent.opacity(0.45)
                                    } else {
                                        theme.border_subtle
                                    })
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.border_color(btn_hover_border)
                                            .bg(if include_toolchains {
                                                theme.accent.opacity(0.20)
                                            } else {
                                                btn_hover_bg
                                            })
                                    })
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if include_toolchains {
                                        theme.accent
                                    } else {
                                        theme.text_secondary
                                    })
                                    .child(Self::render_icon(
                                        if include_toolchains {
                                            IconName::Check
                                        } else {
                                            IconName::Terminal
                                        },
                                        12.0,
                                        if include_toolchains {
                                            theme.accent
                                        } else {
                                            theme.text_muted
                                        },
                                    ))
                                    .child(t(lang, "工具链 (Cargo/CLI)", "Toolchains (Cargo/CLI)"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.telemetry.update(cx, |s, cx| {
                                            s.set_third_party_include_toolchains(
                                                !include_toolchains,
                                                cx,
                                            );
                                        });
                                    })),
                            )
                            .child(
                                div()
                                    .id("upd-scan-btn")
                                    .px(px(11.0))
                                    .py(px(6.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg)
                                            .border_color(btn_hover_border)
                                            .text_color(btn_hover_fg)
                                    })
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_primary)
                                    .child(Self::render_icon(
                                        IconName::RefreshCw,
                                        12.0,
                                        if scanning {
                                            theme.accent
                                        } else {
                                            theme.text_secondary
                                        },
                                    ))
                                    .child(if scanning {
                                        t(lang, "检查中…", "Checking…")
                                    } else {
                                        t(lang, "扫描并检查更新", "Scan & Check")
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.telemetry.update(cx, |s, cx| {
                                            s.scan_third_party_updates_async(true, cx);
                                        });
                                    })),
                            )
                            .child(
                                div()
                                    .id("upd-add-track-btn")
                                    .px(px(11.0))
                                    .py(px(6.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg)
                                            .border_color(btn_hover_border)
                                            .text_color(btn_hover_fg)
                                    })
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_primary)
                                    .child(t(lang, "+ 追踪 GitHub 仓库", "+ Track GitHub Repo"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_track_modal(window, cx);
                                    })),
                            )
                            .when(!selected_batch_items.is_empty(), |el| {
                                let batch_count = selected_batch_items.len();
                                let batch_items_for_click = selected_batch_items.clone();
                                el.child(
                                    div()
                                        .id("upd-update-all-btn")
                                        .px(px(12.0))
                                        .py(px(6.0))
                                        .rounded(px(SHAPE_SM))
                                        .bg(theme.accent)
                                        .when(!is_dark, |s| s.shadow_xs())
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(accent_hover_bg))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.on_accent)
                                        .child(Self::render_icon(
                                            IconName::Download,
                                            12.0,
                                            theme.on_accent,
                                        ))
                                        .child(if self.selected_update_ids.is_empty() {
                                            SharedString::from(format!(
                                                "{} ({batch_count})",
                                                t(lang, "全部更新", "Update All")
                                            ))
                                        } else {
                                            SharedString::from(format!(
                                                "{} ({batch_count})",
                                                t(lang, "更新已选", "Update Selected")
                                            ))
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let items = batch_items_for_click.clone();
                                            this.telemetry.update(cx, |s, cx| {
                                                s.start_batch_third_party_updates(items, cx);
                                            });
                                            this.active_tab = AppCenterTab::Tasks;
                                            cx.notify();
                                        })),
                                )
                            }),
                    ),
            )
            .when_some(error, |el, err_msg| {
                el.child(
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.status_critical_bg)
                        .border_1()
                        .border_color(theme.status_critical.opacity(0.35))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(11.5))
                        .text_color(theme.status_critical)
                        .child(Self::render_icon(
                            IconName::TriangleAlert,
                            13.0,
                            theme.status_critical,
                        ))
                        .child(SharedString::from(err_msg.to_string())),
                )
            });

        // ── Body container ──
        let mut body = div()
            .id("updates-scroll-body")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .pr(px(4.0));

        let total_visible = updatable_items.len()
            + unbound_items.len()
            + up_to_date_items.len()
            + other_tracked_items.len();

        if report.is_none() && scanning {
            body = body.child(
                div()
                    .w_full()
                    .py(px(48.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_container)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(40.0))
                            .h(px(40.0))
                            .rounded(px(SHAPE_MD))
                            .bg(theme.accent.opacity(0.12))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Self::render_icon(IconName::RefreshCw, 20.0, theme.accent)),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .child(t(
                                lang,
                                "正在扫描本地第三方软件并向 GitHub 查询最新版本…",
                                "Scanning local third-party apps and checking GitHub Releases…",
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_muted)
                            .child(t(
                                lang,
                                "已启用 30 分钟本地缓存与 ETag 条件请求，304 响应不扣 API 配额",
                                "Using 30-min cache & ETag conditional requests (304 responses don't consume quota)",
                            )),
                    ),
            );
        } else if report.is_some() && total_visible == 0 {
            if !query_lower.is_empty() {
                body = body.child(
                    div()
                        .w_full()
                        .py(px(40.0))
                        .px(px(20.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_primary)
                                .child(SharedString::from(format!(
                                    "{} \"{}\"",
                                    t(lang, "未找到匹配的第三方软件：", "No matching third-party software for"),
                                    self.search_query.trim()
                                ))),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_muted)
                                .child(t(
                                    lang,
                                    "试试按软件名、owner/repo、包名或路径关键字搜索",
                                    "Try searching by app name, owner/repo, package name, or path",
                                )),
                        ),
                );
            } else {
                body = body.child(
                    div()
                        .w_full()
                        .py(px(44.0))
                        .px(px(24.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .w(px(44.0))
                                .h(px(44.0))
                                .rounded(px(SHAPE_MD))
                                .bg(theme.accent.opacity(0.12))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(Self::render_icon(IconName::Package, 22.0, theme.accent)),
                        )
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(t(
                                    lang,
                                    "暂未发现需要追踪的第三方软件",
                                    "No Third-Party Software Tracked Yet",
                                )),
                        )
                        .child(
                            div()
                                .max_w(px(460.0))
                                .text_size(px(12.0))
                                .text_color(theme.text_secondary)
                                .child(t(
                                    lang,
                                    "仅扫描非系统软件源的 AppImage、侧载 DEB/RPM 及手动绑定的 GitHub 仓库（自动跳过 APT/DNF/Pacman 官方包）。你可以直接粘贴任意 GitHub 仓库开始追更。",
                                    "Scans only non-system AppImages, sideloaded DEB/RPMs, and manually tracked GitHub repos (official APT/DNF/Pacman packages are excluded). Paste any GitHub repo to start tracking.",
                                )),
                        )
                        .child(
                            div()
                                .pt(px(4.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .id("upd-empty-track-btn")
                                        .px(px(14.0))
                                        .py(px(7.0))
                                        .rounded(px(SHAPE_SM))
                                        .bg(theme.accent)
                                        .when(!is_dark, |s| s.shadow_xs())
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(accent_hover_bg))
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.on_accent)
                                        .child(t(lang, "+ 追踪 GitHub 仓库", "+ Track GitHub Repo"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_track_modal(window, cx);
                                        })),
                                )
                                .when(!include_toolchains, |el| {
                                    el.child(
                                        div()
                                            .id("upd-empty-toolchain-btn")
                                            .px(px(12.0))
                                            .py(px(7.0))
                                            .rounded(px(SHAPE_SM))
                                            .bg(theme.surface_high)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .cursor_pointer()
                                            .hover(move |s| {
                                                s.bg(btn_hover_bg)
                                                    .border_color(btn_hover_border)
                                                    .text_color(btn_hover_fg)
                                            })
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_secondary)
                                            .child(t(
                                                lang,
                                                "开启 Cargo / CLI 工具链扫描",
                                                "Enable Cargo / CLI Scan",
                                            ))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.telemetry.update(cx, |s, cx| {
                                                    s.set_third_party_include_toolchains(true, cx);
                                                });
                                            })),
                                    )
                                }),
                        ),
                );
            }
        } else {
            // ── Group 1: Updatable (有新版本) ──
            let mut group1_header = div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .w(px(7.0))
                                .h(px(7.0))
                                .rounded(px(999.0))
                                .bg(if updatable_items.is_empty() {
                                    theme.status_healthy
                                } else {
                                    theme.status_warning
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(SharedString::from(format!(
                                    "{} ({})",
                                    t(lang, "有新版本", "Updates Available"),
                                    updatable_items.len()
                                ))),
                        ),
                );

            if auto_updatable_items.len() > 1 {
                let ids_for_toggle = all_auto_ids.clone();
                group1_header = group1_header.child(
                    div()
                        .id("upd-select-all-btn")
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_high)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .cursor_pointer()
                        .hover(move |s| {
                            s.bg(btn_hover_bg)
                                .border_color(btn_hover_border)
                                .text_color(btn_hover_fg)
                        })
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child(if all_auto_selected {
                            t(lang, "取消全选", "Clear Selection")
                        } else {
                            t(lang, "全选可一键更新", "Select All")
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if all_auto_selected {
                                for id in &ids_for_toggle {
                                    this.selected_update_ids.remove(id);
                                }
                            } else {
                                for id in &ids_for_toggle {
                                    this.selected_update_ids.insert(id.clone());
                                }
                            }
                            cx.notify();
                        })),
                );
            }

            let mut group1 = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(group1_header);

            if updatable_items.is_empty() {
                group1 = group1.child(
                    div()
                        .w_full()
                        .px(px(14.0))
                        .py(px(12.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(12.0))
                        .text_color(theme.text_secondary)
                        .child(Self::render_icon(IconName::Check, 14.0, theme.status_healthy))
                        .child(t(
                            lang,
                            "当前所有已追踪的第三方软件均已是最新版本。",
                            "All tracked third-party software is up to date.",
                        )),
                );
            } else {
                for (idx, item) in updatable_items.into_iter().enumerate() {
                    let item_id = item.id.clone();
                    let is_checked = self.selected_update_ids.contains(&item_id);
                    let notes_expanded = self.expanded_release_notes.contains(&item_id);
                    let (src_bg, src_fg) =
                        Self::third_party_source_badge_colors(item.source, theme);
                    let source_badge = item.source.badge(is_zh);
                    let cur_v = item
                        .current_version
                        .as_deref()
                        .unwrap_or("?")
                        .to_string();
                    let lat_v = item
                        .latest_version
                        .as_deref()
                        .unwrap_or("?")
                        .to_string();

                    let pkg_meta = match (&item.asset_format, item.asset_size_bytes) {
                        (Some(fmt), Some(sz)) if sz > 0 => {
                            Some(format!("{} · {}", fmt, format_size_human(sz)))
                        }
                        (Some(fmt), _) => Some(fmt.clone()),
                        (None, Some(sz)) if sz > 0 => Some(format_size_human(sz)),
                        _ => None,
                    };

                    let has_sha256 = item.sha256_url.is_some();
                    let from_cache = item.from_cache;
                    let can_auto = item.can_auto_update;
                    let release_url = item.release_url.clone();
                    let release_notes = item.release_notes_summary.clone();
                    let tracked_id = item.tracked_id.clone();
                    let github_repo = item.github_repo.clone();
                    let icon_el = Self::render_third_party_icon(&item, 34.0, theme);
                    let item_for_update = item;

                    let card_border = if is_checked {
                        theme.accent.opacity(0.55)
                    } else if can_auto {
                        theme.border_subtle
                    } else {
                        theme.status_warning.opacity(0.35)
                    };

                    let mut card = div()
                        .id(("upd-card", idx))
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(card_border)
                        .hover(move |s| s.border_color(btn_hover_border))
                        .flex()
                        .flex_col()
                        .gap(px(8.0));

                    let mut top_row = div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0));

                    // Left: checkbox + app icon + metadata
                    let mut left = div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0));

                    if can_auto {
                        let item_id_chk = item_id.clone();
                        left = left.child(
                            div()
                                .id(("upd-chk", idx))
                                .w(px(18.0))
                                .h(px(18.0))
                                .flex_shrink_0()
                                .rounded(px(5.0))
                                .bg(if is_checked {
                                    theme.accent
                                } else {
                                    theme.surface_high
                                })
                                .border_1()
                                .border_color(if is_checked {
                                    theme.accent
                                } else {
                                    theme.border_strong
                                })
                                .cursor_pointer()
                                .hover(move |s| s.border_color(theme.accent))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(is_checked, |el| {
                                    el.child(Self::render_icon(IconName::Check, 11.0, theme.on_accent))
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.selected_update_ids.remove(&item_id_chk) {
                                        this.selected_update_ids.insert(item_id_chk.clone());
                                    }
                                    cx.notify();
                                })),
                        );
                    }

                    left = left.child(icon_el);

                    let mut info_col = div().flex_1().min_w_0().flex().flex_col().gap(px(4.0));
                    info_col = info_col.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(SharedString::from(item_for_update.name.clone())),
                            )
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(src_bg)
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(src_fg)
                                    .child(source_badge),
                            )
                            .when_some(github_repo, |el, repo| {
                                el.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child(SharedString::from(repo)),
                                )
                            }),
                    );

                    // Version transition & security/cache chips
                    let mut meta_row = div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(
                            div()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_low)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(px(11.0))
                                .child(
                                    div()
                                        .text_color(theme.text_secondary)
                                        .child(SharedString::from(cur_v)),
                                )
                                .child(div().text_color(theme.text_muted).child("→"))
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.status_healthy)
                                        .child(SharedString::from(lat_v)),
                                ),
                        );

                    if let Some(pm) = pkg_meta {
                        meta_row = meta_row.child(
                            div()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_high)
                                .text_size(px(10.5))
                                .text_color(theme.text_secondary)
                                .child(SharedString::from(pm)),
                        );
                    }

                    if has_sha256 {
                        meta_row = meta_row.child(
                            div()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.status_healthy_bg)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(3.0))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.status_healthy)
                                .child(Self::render_icon(IconName::Shield, 10.0, theme.status_healthy))
                                .child("SHA256"),
                        );
                    }

                    if from_cache {
                        meta_row = meta_row.child(
                            div()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_high)
                                .text_size(px(10.0))
                                .text_color(theme.text_muted)
                                .child(t(lang, "304 缓存", "Cached")),
                        );
                    }

                    if !can_auto {
                        meta_row = meta_row.child(
                            div()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.status_warning_bg)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.status_warning)
                                .child(t(
                                    lang,
                                    "无匹配 Linux 资产 · 需手动下载",
                                    "No matching Linux asset · Manual download",
                                )),
                        );
                    }

                    info_col = info_col.child(meta_row);
                    left = left.child(info_col);

                    // Right action buttons
                    let mut actions = div()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0));

                    if let Some(tid) = tracked_id {
                        actions = actions.child(
                            div()
                                .id(("upd-untrack-1", idx))
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_high)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .cursor_pointer()
                                .hover(move |s| {
                                    s.bg(danger_hover_bg)
                                        .border_color(theme.status_critical.opacity(0.45))
                                })
                                .text_size(px(11.0))
                                .text_color(theme.status_critical)
                                .child(t(lang, "移除", "Untrack"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        let _ = s.remove_tracked_third_party_app(tid.clone(), cx);
                                    });
                                })),
                        );
                    }

                    if release_notes.is_some() {
                        let item_id_notes = item_id.clone();
                        actions = actions.child(
                            div()
                                .id(("upd-notes-btn", idx))
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(SHAPE_SM))
                                .bg(if notes_expanded {
                                    theme.accent.opacity(0.12)
                                } else {
                                    theme.surface_high
                                })
                                .border_1()
                                .border_color(if notes_expanded {
                                    theme.accent.opacity(0.35)
                                } else {
                                    theme.border_subtle
                                })
                                .cursor_pointer()
                                .hover(move |s| {
                                    s.bg(btn_hover_bg)
                                        .border_color(btn_hover_border)
                                        .text_color(btn_hover_fg)
                                })
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .text_size(px(11.0))
                                .text_color(if notes_expanded {
                                    theme.accent
                                } else {
                                    theme.text_secondary
                                })
                                .child(Self::render_icon(
                                    if notes_expanded {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    },
                                    11.0,
                                    if notes_expanded {
                                        theme.accent
                                    } else {
                                        theme.text_muted
                                    },
                                ))
                                .child(t(lang, "日志", "Notes"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.expanded_release_notes.remove(&item_id_notes) {
                                        this.expanded_release_notes.insert(item_id_notes.clone());
                                    }
                                    cx.notify();
                                })),
                        );
                    }

                    if let Some(url) = release_url.clone()
                        && can_auto
                    {
                        actions = actions.child(
                            div()
                                .id(("upd-release-link", idx))
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_high)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .cursor_pointer()
                                .hover(move |s| {
                                    s.bg(btn_hover_bg)
                                        .border_color(btn_hover_border)
                                        .text_color(btn_hover_fg)
                                })
                                .text_size(px(11.0))
                                .text_color(theme.text_secondary)
                                .child(t(lang, "Release 页", "Release"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        s.open_external_url(url.clone(), cx);
                                    });
                                })),
                        );
                    }

                    if can_auto {
                        actions = actions.child(
                            div()
                                .id(("upd-run-single", idx))
                                .px(px(12.0))
                                .py(px(5.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.accent)
                                .when(!is_dark, |s| s.shadow_xs())
                                .cursor_pointer()
                                .hover(move |s| s.bg(accent_hover_bg))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.on_accent)
                                .child(Self::render_icon(IconName::Download, 11.0, theme.on_accent))
                                .child(t(lang, "更新", "Update"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        s.start_third_party_update(item_for_update.clone(), cx);
                                    });
                                    this.active_tab = AppCenterTab::Tasks;
                                    cx.notify();
                                })),
                        );
                    } else if let Some(url) = release_url {
                        actions = actions.child(
                            div()
                                .id(("upd-open-release-fallback", idx))
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.status_warning_bg)
                                .border_1()
                                .border_color(theme.status_warning.opacity(0.4))
                                .cursor_pointer()
                                .hover(move |s| s.border_color(theme.status_warning))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.status_warning)
                                .child(t(lang, "打开 Release 页", "Open Release Page"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        s.open_external_url(url.clone(), cx);
                                    });
                                })),
                        );
                    }

                    top_row = top_row.child(left).child(actions);
                    card = card.child(top_row);

                    if notes_expanded
                        && let Some(notes) = release_notes
                    {
                        card = card.child(
                            div()
                                .w_full()
                                .p(px(10.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_low)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child(SharedString::from(notes)),
                        );
                    }

                    group1 = group1.child(card);
                }
            }

            body = body.child(group1);

            // ── Group 2: Auto-discovered but unbound (发现的第三方软件 · 未绑定仓库) ──
            if !unbound_items.is_empty() {
                let mut group2 = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .rounded(px(999.0))
                                    .bg(theme.cpu_blue),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(SharedString::from(format!(
                                        "{} ({})",
                                        t(
                                            lang,
                                            "自动发现但未绑定仓库的第三方软件",
                                            "Discovered Third-Party Apps (Unbound)"
                                        ),
                                        unbound_items.len()
                                    ))),
                            ),
                    );

                for (idx, item) in unbound_items.into_iter().enumerate() {
                    let (src_bg, src_fg) =
                        Self::third_party_source_badge_colors(item.source, theme);
                    let source_badge = item.source.badge(is_zh);
                    let detail_line = item
                        .local_path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .or_else(|| item.package_name.clone())
                        .unwrap_or_default();
                    let cur_v = item.current_version.clone();
                    let icon_el = Self::render_third_party_icon(&item, 30.0, theme);
                    let item_for_bind = item;

                    group2 = group2.child(
                        div()
                            .id(("upd-unbound-row", idx))
                            .w_full()
                            .px(px(12.0))
                            .py(px(10.0))
                            .rounded(px(SHAPE_MD))
                            .bg(theme.surface_container)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .hover(move |s| s.border_color(btn_hover_border))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(icon_el)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(3.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .flex_wrap()
                                                    .gap(px(6.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(12.5))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(theme.text_primary)
                                                            .child(SharedString::from(
                                                                item_for_bind.name.clone(),
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .px(px(6.0))
                                                            .py(px(1.5))
                                                            .rounded(px(SHAPE_SM))
                                                            .bg(src_bg)
                                                            .text_size(px(10.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(src_fg)
                                                            .child(source_badge),
                                                    )
                                                    .when_some(cur_v, |el, v| {
                                                        el.child(
                                                            div()
                                                                .text_size(px(11.0))
                                                                .text_color(theme.text_muted)
                                                                .child(SharedString::from(v)),
                                                        )
                                                    }),
                                            )
                                            .when(!detail_line.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(theme.text_muted)
                                                        .truncate()
                                                        .child(SharedString::from(detail_line)),
                                                )
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("upd-bind-btn", idx))
                                    .flex_shrink_0()
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(theme.accent.opacity(0.14))
                                            .border_color(theme.accent.opacity(0.5))
                                            .text_color(theme.accent)
                                    })
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_primary)
                                    .child(t(lang, "绑定仓库", "Bind Repo"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_bind_modal(item_for_bind.clone(), window, cx);
                                    })),
                            ),
                    );
                }

                body = body.child(group2);
            }

            // ── Group 3: Up-to-date & CheckFailed (已是最新 · 默认折叠) ──
            let collapsed_total = up_to_date_items.len() + other_tracked_items.len();
            if collapsed_total > 0 {
                let expanded = self.up_to_date_expanded;
                let mut group3 = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("upd-toggle-up-to-date")
                            .w_full()
                            .px(px(12.0))
                            .py(px(8.0))
                            .rounded(px(SHAPE_MD))
                            .bg(theme.surface_container)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .cursor_pointer()
                            .hover(move |s| {
                                s.bg(row_hover_bg).border_color(btn_hover_border)
                            })
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(Self::render_icon(
                                        if expanded {
                                            IconName::ChevronDown
                                        } else {
                                            IconName::ChevronRight
                                        },
                                        13.0,
                                        theme.text_muted,
                                    ))
                                    .child(
                                        div()
                                            .w(px(7.0))
                                            .h(px(7.0))
                                            .rounded(px(999.0))
                                            .bg(theme.status_healthy),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_secondary)
                                            .child(SharedString::from(format!(
                                                "{} ({})",
                                                t(lang, "已是最新", "Up to Date"),
                                                collapsed_total
                                            ))),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .child(if expanded {
                                        t(lang, "收起", "Collapse")
                                    } else {
                                        t(lang, "展开查看", "Expand")
                                    }),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.up_to_date_expanded = !this.up_to_date_expanded;
                                cx.notify();
                            })),
                    );

                if expanded {
                    let mut list = div()
                        .w_full()
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .overflow_hidden()
                        .flex()
                        .flex_col();

                    let all_group3: Vec<ThirdPartySoftwareItem> = up_to_date_items
                        .into_iter()
                        .chain(other_tracked_items)
                        .collect();

                    for (idx, item) in all_group3.into_iter().enumerate() {
                        let (src_bg, src_fg) =
                            Self::third_party_source_badge_colors(item.source, theme);
                        let source_badge = item.source.badge(is_zh);
                        let ver = item
                            .current_version
                            .as_deref()
                            .or(item.latest_version.as_deref())
                            .unwrap_or("—")
                            .to_string();
                        let err_detail = match &item.status {
                            ThirdPartyUpdateStatus::CheckFailed(msg) => Some(msg.clone()),
                            _ => None,
                        };
                        let from_cache = item.from_cache;
                        let tracked_id = item.tracked_id.clone();
                        let icon_el = Self::render_third_party_icon(&item, 24.0, theme);

                        list = list.child(
                            div()
                                .id(("upd-uptodate-row", idx))
                                .w_full()
                                .px(px(12.0))
                                .py(px(8.0))
                                .when(idx > 0, |el| {
                                    el.border_t_1().border_color(theme.border_subtle)
                                })
                                .hover(move |s| s.bg(row_hover_bg))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .flex_wrap()
                                        .gap(px(8.0))
                                        .child(icon_el)
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.text_primary)
                                                .child(SharedString::from(item.name)),
                                        )
                                        .child(
                                            div()
                                                .px(px(5.5))
                                                .py(px(1.0))
                                                .rounded(px(SHAPE_SM))
                                                .bg(src_bg)
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(src_fg)
                                                .child(source_badge),
                                        )
                                        .when_some(item.github_repo, |el, repo| {
                                            el.child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(theme.text_muted)
                                                    .child(SharedString::from(repo)),
                                            )
                                        })
                                        .when(from_cache, |el| {
                                            el.child(
                                                div()
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded(px(SHAPE_SM))
                                                    .bg(theme.surface_high)
                                                    .text_size(px(9.5))
                                                    .text_color(theme.text_muted)
                                                    .child(t(lang, "304 缓存", "Cached")),
                                            )
                                        })
                                        .when_some(err_detail, |el, err| {
                                            el.child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(theme.status_warning)
                                                    .child(SharedString::from(format!(
                                                        "{}: {err}",
                                                        t(lang, "检查失败", "Check failed")
                                                    ))),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .px(px(6.0))
                                                .py(px(1.5))
                                                .rounded(px(SHAPE_SM))
                                                .bg(theme.surface_low)
                                                .text_size(px(11.0))
                                                .text_color(theme.text_secondary)
                                                .child(SharedString::from(ver)),
                                        )
                                        .when_some(tracked_id, |el, tid| {
                                            el.child(
                                                div()
                                                    .id(("upd-untrack-3", idx))
                                                    .px(px(7.0))
                                                    .py(px(3.0))
                                                    .rounded(px(SHAPE_SM))
                                                    .bg(theme.surface_high)
                                                    .border_1()
                                                    .border_color(theme.border_subtle)
                                                    .cursor_pointer()
                                                    .hover(move |s| {
                                                        s.bg(danger_hover_bg).border_color(
                                                            theme.status_critical.opacity(0.45),
                                                        )
                                                    })
                                                    .text_size(px(10.5))
                                                    .text_color(theme.status_critical)
                                                    .child(t(lang, "移除追踪", "Untrack"))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.telemetry.update(cx, |s, cx| {
                                                            let _ = s.remove_tracked_third_party_app(
                                                                tid.clone(),
                                                                cx,
                                                            );
                                                        });
                                                    })),
                                            )
                                        }),
                                ),
                        );
                    }

                    group3 = group3.child(list);
                }

                body = body.child(group3);
            }
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(header_bar)
            .child(body)
            .into_any_element()
    }

    fn render_track_repo_modal(
        &self,
        vw: f32,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let max_modal_w = (vw - 32.0).max(260.0);
        let modal_w = (vw - 48.0).clamp(340.0_f32.min(max_modal_w), 480.0_f32.min(max_modal_w));
        let is_dark = theme.is_dark;
        let btn_hover_bg = theme.surface_highest;
        let btn_hover_border = theme.border_strong;
        let btn_hover_fg = theme.text_primary;
        let accent_hover_bg = theme.accent.opacity(0.88);

        let target_kinds = [
            (TrackedTargetKind::AppImage, "AppImage"),
            (TrackedTargetKind::Binary, t(lang, "CLI 二进制", "CLI Binary")),
            (TrackedTargetKind::DebPackage, "DEB"),
            (TrackedTargetKind::RpmPackage, "RPM"),
            (TrackedTargetKind::Directory, t(lang, "独立目录", "Directory")),
        ];

        div()
            .id("upd-track-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(theme.scrim)
            .flex()
            .items_center()
            .justify_center()
            .p(px(16.0))
            .child(
                div()
                    .id("upd-track-modal-card")
                    .w(px(modal_w))
                    .p(px(18.0))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_low)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .w(px(26.0))
                                            .h(px(26.0))
                                            .rounded(px(SHAPE_SM))
                                            .bg(theme.accent.opacity(0.14))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(Self::render_icon(
                                                IconName::Package,
                                                14.0,
                                                theme.accent,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(t(
                                                lang,
                                                "追踪 GitHub 软件仓库",
                                                "Track GitHub Repository",
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .id("upd-track-close")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(SHAPE_SM))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(btn_hover_bg))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(Self::render_icon(IconName::X, 14.0, theme.text_muted))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.track_modal_open = false;
                                        this.track_modal_error = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_secondary)
                            .child(t(
                                lang,
                                "粘贴 owner/repo 或 GitHub 仓库链接，可绑定本地 AppImage / 二进制路径以支持一键原子更新。",
                                "Paste owner/repo or a GitHub URL. Optionally bind a local AppImage or binary path for one-click atomic updates.",
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(t(lang, "GitHub 仓库 *", "GitHub Repository *")),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .text_size(px(12.5))
                                    .text_color(theme.text_primary)
                                    .child(Input::new(&self.track_repo_input)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(t(
                                        lang,
                                        "本地目标路径（可选）",
                                        "Local Target Path (optional)",
                                    )),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .text_size(px(12.5))
                                    .text_color(theme.text_primary)
                                    .child(Input::new(&self.track_path_input)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(t(lang, "安装包类型", "Target Type")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .gap(px(6.0))
                                    .children(target_kinds.into_iter().enumerate().map(
                                        |(idx, (kind, label))| {
                                            let active = self.track_target_kind == kind;
                                            div()
                                                .id(("upd-kind-chip", idx))
                                                .px(px(9.0))
                                                .py(px(4.5))
                                                .rounded(px(SHAPE_SM))
                                                .bg(if active {
                                                    theme.accent.opacity(0.16)
                                                } else {
                                                    theme.surface_high
                                                })
                                                .border_1()
                                                .border_color(if active {
                                                    theme.accent
                                                } else {
                                                    theme.border_subtle
                                                })
                                                .cursor_pointer()
                                                .hover(move |s| {
                                                    s.border_color(if active {
                                                        theme.accent
                                                    } else {
                                                        btn_hover_border
                                                    })
                                                    .bg(if active {
                                                        theme.accent.opacity(0.22)
                                                    } else {
                                                        btn_hover_bg
                                                    })
                                                })
                                                .text_size(px(11.5))
                                                .font_weight(if active {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(if active {
                                                    theme.accent
                                                } else {
                                                    theme.text_secondary
                                                })
                                                .child(label)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.track_target_kind = kind;
                                                    cx.notify();
                                                }))
                                        },
                                    )),
                            ),
                    )
                    .when_some(self.track_modal_error.clone(), |el, err| {
                        el.child(
                            div()
                                .px(px(9.0))
                                .py(px(6.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.status_critical_bg)
                                .border_1()
                                .border_color(theme.status_critical.opacity(0.35))
                                .text_size(px(11.5))
                                .text_color(theme.status_critical)
                                .child(SharedString::from(err)),
                        )
                    })
                    .child(
                        div()
                            .pt(px(2.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("upd-track-cancel")
                                    .px(px(13.0))
                                    .py(px(6.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg)
                                            .border_color(btn_hover_border)
                                            .text_color(btn_hover_fg)
                                    })
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(t(lang, "取消", "Cancel"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.track_modal_open = false;
                                        this.track_modal_error = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("upd-track-submit")
                                    .px(px(14.0))
                                    .py(px(6.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.accent)
                                    .when(!is_dark, |s| s.shadow_xs())
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(accent_hover_bg))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.on_accent)
                                    .child(t(lang, "添加追踪", "Add Tracker"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let repo = this
                                            .track_repo_input
                                            .read(cx)
                                            .value()
                                            .trim()
                                            .to_string();
                                        let raw_path = this
                                            .track_path_input
                                            .read(cx)
                                            .value()
                                            .trim()
                                            .to_string();
                                        let local_path = if raw_path.is_empty() {
                                            None
                                        } else {
                                            Some(PathBuf::from(raw_path))
                                        };
                                        let kind = Some(this.track_target_kind);
                                        let res = this.telemetry.update(cx, |s, cx| {
                                            s.add_tracked_github_repo(repo, local_path, kind, cx)
                                        });
                                        match res {
                                            Ok(_) => {
                                                this.track_modal_open = false;
                                                this.track_modal_error = None;
                                            }
                                            Err(err) => {
                                                this.track_modal_error = Some(err);
                                            }
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_bind_repo_modal(
        &self,
        target: &ThirdPartySoftwareItem,
        vw: f32,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let max_modal_w = (vw - 32.0).max(260.0);
        let modal_w = (vw - 48.0).clamp(320.0_f32.min(max_modal_w), 450.0_f32.min(max_modal_w));
        let is_dark = theme.is_dark;
        let btn_hover_bg = theme.surface_highest;
        let btn_hover_border = theme.border_strong;
        let btn_hover_fg = theme.text_primary;
        let accent_hover_bg = theme.accent.opacity(0.88);
        let target_clone = target.clone();
        let icon_el = Self::render_third_party_icon(target, 28.0, theme);

        div()
            .id("upd-bind-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(theme.scrim)
            .flex()
            .items_center()
            .justify_center()
            .p(px(16.0))
            .child(
                div()
                    .id("upd-bind-modal-card")
                    .w(px(modal_w))
                    .p(px(18.0))
                    .rounded(px(SHAPE_LG))
                    .bg(theme.surface_low)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(icon_el)
                                    .child(
                                        div()
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(SharedString::from(format!(
                                                "{} {}",
                                                t(lang, "绑定 GitHub 仓库：", "Bind GitHub Repo:"),
                                                target.name
                                            ))),
                                    ),
                            )
                            .child(
                                div()
                                    .id("upd-bind-close")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(SHAPE_SM))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(btn_hover_bg))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(Self::render_icon(IconName::X, 14.0, theme.text_muted))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.bind_target = None;
                                        this.bind_modal_error = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_secondary)
                            .child(t(
                                lang,
                                "粘贴 owner/repo 或 GitHub 链接后，该软件将自动纳入后续更新检查并支持一键更新。",
                                "Paste owner/repo or a GitHub URL to track this app for future one-click updates.",
                            )),
                    )
                    .child(
                        div()
                            .w_full()
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.surface_high)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .text_size(px(12.5))
                            .text_color(theme.text_primary)
                            .child(Input::new(&self.bind_repo_input)),
                    )
                    .when_some(self.bind_modal_error.clone(), |el, err| {
                        el.child(
                            div()
                                .px(px(9.0))
                                .py(px(6.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.status_critical_bg)
                                .border_1()
                                .border_color(theme.status_critical.opacity(0.35))
                                .text_size(px(11.5))
                                .text_color(theme.status_critical)
                                .child(SharedString::from(err)),
                        )
                    })
                    .child(
                        div()
                            .pt(px(2.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("upd-bind-cancel")
                                    .px(px(13.0))
                                    .py(px(6.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_high)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg)
                                            .border_color(btn_hover_border)
                                            .text_color(btn_hover_fg)
                                    })
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(t(lang, "取消", "Cancel"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.bind_target = None;
                                        this.bind_modal_error = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("upd-bind-submit")
                                    .px(px(14.0))
                                    .py(px(6.5))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.accent)
                                    .when(!is_dark, |s| s.shadow_xs())
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(accent_hover_bg))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.on_accent)
                                    .child(t(lang, "保存并检查更新", "Bind & Check"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let repo = this
                                            .bind_repo_input
                                            .read(cx)
                                            .value()
                                            .trim()
                                            .to_string();
                                        let res = this.telemetry.update(cx, |s, cx| {
                                            s.bind_repo_to_third_party_item(
                                                target_clone.clone(),
                                                repo,
                                                cx,
                                            )
                                        });
                                        match res {
                                            Ok(_) => {
                                                this.bind_target = None;
                                                this.bind_modal_error = None;
                                            }
                                            Err(err) => {
                                                this.bind_modal_error = Some(err);
                                            }
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for AppsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let vw: f32 = viewport.width.into();
        let vh: f32 = viewport.height.into();
        let wide_layout = vw >= 1080.0;
        let density = UiDensity::from_viewport(vw);

        let (
            theme,
            lang,
            secondary_sidebar_collapsed,
            apps_cache,
            apps_loading,
            last_result,
            market_caps,
            market_catalog,
            market_flathub_results,
            market_flathub_loading,
            market_github_results,
            market_github_loading,
            market_github_error,
            market_managed_apps,
            detected_bins,
            env_items,
            env_loading,
            market_tasks,
            third_party_report,
            third_party_scanning,
            third_party_include_toolchains,
            third_party_error,
        ) = {
            let state = self.telemetry.read(cx);
            (
                ThemePalette::from_dark(state.dark_mode),
                state.resolved_language,
                state.secondary_sidebar_collapsed,
                state.apps_cache.clone(),
                state.apps_loading,
                state.last_uninstall_result.clone(),
                state.market_caps.clone(),
                state.market_catalog.clone(),
                state.market_flathub_results.clone(),
                state.market_flathub_loading,
                state.market_github_results.clone(),
                state.market_github_loading,
                state.market_github_error.clone(),
                state.market_managed_apps.clone(),
                state.detected_bins.clone(),
                state.env_items.clone(),
                state.env_loading,
                state.market_tasks.clone(),
                state.third_party_report.clone(),
                state.third_party_scanning,
                state.third_party_include_toolchains,
                state.third_party_error.clone(),
            )
        };

        if self.active_tab != self.last_active_tab {
            self.last_active_tab = self.active_tab;
            self.subpage_epoch = self.subpage_epoch.wrapping_add(1);
        }

        if self.active_tab == AppCenterTab::Updates
            && !self.updates_auto_scanned
            && third_party_report.is_none()
            && !third_party_scanning
        {
            self.updates_auto_scanned = true;
            self.telemetry.update(cx, |s, cx| {
                s.scan_third_party_updates_async(false, cx);
            });
        }

        if let Some(report) = &third_party_report {
            let valid_ids: HashSet<&str> = report
                .items
                .iter()
                .filter(|item| {
                    item.status == ThirdPartyUpdateStatus::UpdateAvailable && item.can_auto_update
                })
                .map(|item| item.id.as_str())
                .collect();
            self.selected_update_ids
                .retain(|id| valid_ids.contains(id.as_str()));
        } else {
            self.selected_update_ids.clear();
        }

        let show_sidebar = vw >= 860.0 && !secondary_sidebar_collapsed;

        let env_ready = env_items.iter().filter(|i| i.installed).count();
        let env_total = env_items.len();
        let updatable_count = third_party_report
            .as_ref()
            .map(|r| r.updatable_count())
            .unwrap_or(0);
        let tracked_count = third_party_report
            .as_ref()
            .map(|r| r.tracked_count())
            .unwrap_or(0);
        let running_tasks = market_tasks
            .iter()
            .filter(|t| t.phase == TaskPhase::Running)
            .count();
        let failed_tasks = market_tasks
            .iter()
            .filter(|t| t.phase == TaskPhase::Failed)
            .count();

        let glass_sidebar = self.render_glass_sidebar(
            market_caps.as_ref(),
            env_ready,
            env_total,
            apps_cache.len(),
            updatable_count,
            tracked_count,
            third_party_include_toolchains,
            running_tasks,
            failed_tasks,
            market_tasks.len(),
            lang,
            &theme,
            cx,
        );

        let sub_tab_bar = (!show_sidebar).then(|| {
            self.render_sub_tab_bar(
                market_caps.as_ref(),
                env_ready,
                env_total,
                apps_cache.len(),
                updatable_count,
                running_tasks,
                market_tasks.len(),
                lang,
                &theme,
                cx,
            )
        });

        let effective_caps = market_caps.unwrap_or_else(Self::fallback_host_caps);

        let tab_body: AnyElement = match self.active_tab {
            AppCenterTab::Discover => self.render_discover_tab(
                &market_catalog,
                &market_flathub_results,
                market_flathub_loading,
                &market_github_results,
                market_github_loading,
                market_github_error.as_deref(),
                &apps_cache,
                &market_managed_apps,
                &detected_bins,
                &effective_caps,
                market_tasks.first(),
                vw,
                wide_layout,
                show_sidebar,
                density,
                lang,
                &theme,
                cx,
            ),
            AppCenterTab::EnvSetup => self.render_env_setup_tab(
                &env_items,
                env_loading,
                vw,
                show_sidebar,
                density,
                lang,
                &theme,
                cx,
            ),
            AppCenterTab::Installed => self.render_installed_tab(
                &apps_cache,
                apps_loading,
                last_result.as_ref(),
                wide_layout,
                show_sidebar,
                density,
                lang,
                &theme,
                cx,
            ),
            AppCenterTab::Updates => self.render_updates_tab(
                third_party_report.as_ref(),
                third_party_scanning,
                third_party_include_toolchains,
                third_party_error.as_deref(),
                lang,
                &theme,
                cx,
            ),
            AppCenterTab::Tasks => {
                let active_for_scroll = self
                    .selected_task_id
                    .and_then(|id| market_tasks.iter().find(|t| t.task_id == id))
                    .or_else(|| market_tasks.iter().find(|t| t.phase == TaskPhase::Running))
                    .or_else(|| market_tasks.first());
                if let Some(task) = active_for_scroll {
                    let task_changed = self.last_console_task_id != Some(task.task_id);
                    let len_grew = task.log_lines.len() != self.last_console_log_len;
                    if task.phase == TaskPhase::Running && (task_changed || len_grew) {
                        self.console_scroll_handle.scroll_to_bottom();
                    }
                    self.last_console_task_id = Some(task.task_id);
                    self.last_console_log_len = task.log_lines.len();
                } else {
                    self.last_console_task_id = None;
                    self.last_console_log_len = 0;
                }
                self.render_tasks_tab(
                    &market_tasks,
                    &market_managed_apps,
                    vw,
                    show_sidebar,
                    density,
                    lang,
                    &theme,
                    cx,
                )
            }
        };

        self.ensure_icon_poll(cx);

        let tab_body = subpage_transition("apps-subpage", self.subpage_epoch, tab_body);

        let stage_inner = div()
            .flex_1()
            .min_h_0()
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .children(sub_tab_bar)
            .child(tab_body);

        let stage = content_stage_sheet(&theme).child(stage_inner);

        let confirm_modal = self
            .confirm_target
            .clone()
            .map(|target| self.render_confirm_modal(&target, vw, vh, lang, &theme, cx));
        let track_modal = self
            .track_modal_open
            .then(|| self.render_track_repo_modal(vw, lang, &theme, cx));
        let bind_modal = self
            .bind_target
            .clone()
            .map(|target| self.render_bind_repo_modal(&target, vw, lang, &theme, cx));

        let sidebar_slot = animated_sidebar_slot(
            "apps-sidebar",
            208.0,
            show_sidebar,
            window,
            cx,
            glass_sidebar,
        );

        let mut root = div()
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .child(sidebar_slot)
            .child(stage);

        if let Some(modal) = confirm_modal {
            root = root.child(modal);
        }
        if let Some(modal) = track_modal {
            root = root.child(modal);
        }
        if let Some(modal) = bind_modal {
            root = root.child(modal);
        }

        root
    }
}
