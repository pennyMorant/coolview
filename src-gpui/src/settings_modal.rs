use std::time::Duration;

use coolview_app::{
    AppLanguage, AppSettings, BuildInfo, ChartRefreshMode, InstallKind, UpdateChannel, UpdateStatus,
};
use gpui_kit::{
    Animation, AnimationExt, App, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, hsla, px,
};

use crate::i18n::t;
use crate::theme::{SHAPE_MD, SHAPE_SM, SHAPE_XL, SHAPE_XS, ThemePalette};
use crate::tray::TrayCapabilities;
use crate::widgets::anim::cubic_ease_out;

/// User preference mutations emitted by the Settings Modal controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsAction {
    SampleIntervalMs(u64),
    ChartRefreshMode(ChartRefreshMode),
    DarkMode(bool),
    Language(AppLanguage),
    CloseToTray(bool),
    McpEnabled(bool),
    AutoCheckUpdates(bool),
    UpdateChannel(UpdateChannel),
    CheckUpdatesNow,
    InstallUpdateNow,
    RelaunchNow,
}

fn render_toggle_switch<FToggle>(
    id: &'static str,
    enabled: bool,
    theme: ThemePalette,
    on_toggle: FToggle,
) -> impl IntoElement
where
    FToggle: Fn(&mut Window, &mut App) + 'static,
{
    let track_bg = if enabled {
        theme.accent
    } else {
        theme.pill_track_bg
    };
    let track_border = if enabled {
        theme.accent
    } else {
        theme.border_strong
    };

    let switch = div()
        .id(id)
        .w(px(40.0))
        .h(px(22.0))
        .p(px(2.0))
        .rounded_full()
        .cursor_pointer()
        .bg(track_bg)
        .border_1()
        .border_color(track_border)
        .flex()
        .flex_row()
        .items_center()
        .on_click(move |_ev, window, cx| on_toggle(window, cx))
        .child(
            div()
                .w(px(16.0))
                .h(px(16.0))
                .rounded_full()
                .bg(hsla(0.0, 0.0, 1.0, 0.98)),
        );

    if enabled {
        switch.justify_end()
    } else {
        switch.justify_start()
    }
}

/// Renders the glass-surface Preferences / Settings Modal overlay (`Ctrl+,`).
#[allow(clippy::too_many_arguments)]
pub fn render_settings_modal<FClose, FAction>(
    settings: &AppSettings,
    build_info: BuildInfo,
    install_kind: &InstallKind,
    update_status: &UpdateStatus,
    tray_caps: TrayCapabilities,
    viewport_w: f32,
    viewport_h: f32,
    theme: &ThemePalette,
    on_close: FClose,
    on_action: FAction,
) -> impl IntoElement
where
    FClose: Fn(&mut Window, &mut App) + Clone + 'static,
    FAction: Fn(SettingsAction, &mut Window, &mut App) + Clone + 'static,
{
    let theme = *theme;
    let current_interval = settings.sample_interval_ms;
    let chart_refresh_mode = settings.chart_refresh_mode;
    let dark_mode = settings.dark_mode;
    let language = settings.language;
    let lang = language.resolve();
    let close_to_tray = settings.close_to_tray;
    let mcp_enabled = settings.mcp_enabled;
    let auto_check_updates = settings.auto_check_updates;
    let update_channel = settings.update_channel;

    let close_backdrop = on_close.clone();
    let close_btn = on_close;
    let hover_bg = theme.row_hover;

    let interval_options: [(u64, &'static str); 4] =
        [(500, "500ms"), (1000, "1s"), (2000, "2s"), (5000, "5s")];

    let refresh_mode_options: [(ChartRefreshMode, &'static str); 3] = [
        (
            ChartRefreshMode::Eco1Hz,
            t(lang, "🍃 省电 1Hz", "🍃 Eco 1Hz"),
        ),
        (
            ChartRefreshMode::Balanced30Hz,
            t(lang, "⚡ 丝滑 30Hz", "⚡ Smooth 30Hz"),
        ),
        (
            ChartRefreshMode::NativeDisplay,
            t(lang, "🖥 跟随显示器", "🖥 Display VSync"),
        ),
    ];

    let appearance_options: [(bool, &'static str); 2] = [
        (true, t(lang, "☾ 深色", "☾ Dark")),
        (false, t(lang, "☀ 浅色", "☀ Light")),
    ];
    let language_options: [(AppLanguage, &'static str); 3] = [
        (AppLanguage::System, t(lang, "跟随系统", "System")),
        (AppLanguage::ZhCn, "简体中文"),
        (AppLanguage::EnUs, "English"),
    ];
    let channel_options: [(UpdateChannel, &'static str); 2] = [
        (UpdateChannel::Stable, t(lang, "Stable 正式版", "Stable")),
        (UpdateChannel::Preview, t(lang, "Preview 预览版", "Preview")),
    ];

    let (tray_note_text, tray_note_fg, tray_note_bg) = if tray_caps.status_notifier_available {
        (
            t(
                lang,
                "● 已检测到 D-Bus StatusNotifierWatcher 系统托盘宿主，可安全驻留后台",
                "● D-Bus StatusNotifierWatcher tray host detected — safe to run in background",
            ),
            theme.status_healthy,
            theme.status_healthy_bg,
        )
    } else {
        (
            t(
                lang,
                "⚠ 当前桌面未检测到系统托盘宿主，已自动启用防幽灵驻留保护",
                "⚠ No system tray host detected — ghost-process protection enabled automatically",
            ),
            theme.status_warning,
            theme.status_warning_bg,
        )
    };

    let action_close_tray = on_action.clone();
    let action_mcp = on_action.clone();
    let action_auto_update = on_action.clone();
    let action_update_cta = on_action.clone();

    let (update_summary, update_fg, update_cta_label, update_cta_action) = match update_status {
        UpdateStatus::Idle => (
            t(
                lang,
                "尚未执行手动检查（后台自动检查已待命）",
                "No manual check yet (background auto-check standing by)",
            )
            .to_string(),
            theme.text_muted,
            Some(t(lang, "立即检查", "Check Now")),
            Some(SettingsAction::CheckUpdatesNow),
        ),
        UpdateStatus::Checking => (
            t(
                lang,
                "⟳ 正在连接 GitHub Releases 检查最新构建…",
                "⟳ Checking GitHub Releases for latest build…",
            )
            .to_string(),
            theme.accent,
            None,
            None,
        ),
        UpdateStatus::UpToDate { checked_version } => (
            if lang.is_zh() {
                format!("✓ 已是最新版本 ({checked_version})")
            } else {
                format!("✓ Up to date ({checked_version})")
            },
            theme.status_healthy,
            Some(t(lang, "重新检查", "Recheck")),
            Some(SettingsAction::CheckUpdatesNow),
        ),
        UpdateStatus::Available(c) => (
            if lang.is_zh() {
                format!("↑ 发现可用更新 {} ({})", c.version_label, c.asset_name)
            } else {
                format!("↑ Update available {} ({})", c.version_label, c.asset_name)
            },
            theme.accent,
            Some(t(lang, "一键下载更新", "Download Update")),
            Some(SettingsAction::InstallUpdateNow),
        ),
        UpdateStatus::Downloading {
            candidate,
            progress_hint,
        } => (
            if lang.is_zh() {
                format!("⟳ 正在下载 {} · {progress_hint}", candidate.version_label)
            } else {
                format!(
                    "⟳ Downloading {} · {progress_hint}",
                    candidate.version_label
                )
            },
            theme.accent,
            None,
            None,
        ),
        UpdateStatus::Verifying { candidate } => (
            if lang.is_zh() {
                format!(
                    "⟳ 正在校验 {} 的 SHA-256 哈希签名…",
                    candidate.version_label
                )
            } else {
                format!(
                    "⟳ Verifying SHA-256 checksum for {}…",
                    candidate.version_label
                )
            },
            theme.accent,
            None,
            None,
        ),
        UpdateStatus::InstallingPackage { candidate } => (
            if lang.is_zh() {
                format!("⟳ 正在调用系统包管理器安装 {}…", candidate.version_label)
            } else {
                format!(
                    "⟳ Installing {} via system package manager…",
                    candidate.version_label
                )
            },
            theme.accent,
            None,
            None,
        ),
        UpdateStatus::ReadyToRestart { candidate, .. } => (
            if lang.is_zh() {
                format!("✓ {} 已验证就绪，重启即可生效", candidate.version_label)
            } else {
                format!(
                    "✓ {} verified and ready — restart to apply",
                    candidate.version_label
                )
            },
            theme.status_healthy,
            Some(t(lang, "立即重启", "Restart Now")),
            Some(SettingsAction::RelaunchNow),
        ),
        UpdateStatus::ManualUpdateRequired { instruction, .. } => (
            if lang.is_zh() {
                format!("请执行: {instruction}")
            } else {
                format!("Run: {instruction}")
            },
            theme.status_warning,
            Some(t(lang, "重新检查", "Recheck")),
            Some(SettingsAction::CheckUpdatesNow),
        ),
        UpdateStatus::Failed { message } => (
            if lang.is_zh() {
                format!("⚠ 检查/更新失败: {message}")
            } else {
                format!("⚠ Update check failed: {message}")
            },
            theme.status_warning,
            Some(t(lang, "重试检查", "Retry")),
            Some(SettingsAction::CheckUpdatesNow),
        ),
    };

    let header_subtitle = if lang.is_zh() {
        format!(
            "Coolview {} · {} · 变更自动持久化至 XDG 配置",
            build_info.display_badge(),
            install_kind.label()
        )
    } else {
        format!(
            "Coolview {} · {} · Changes auto-saved to XDG config",
            build_info.display_badge(),
            install_kind.label()
        )
    };

    let modal_w = (viewport_w - 48.0).clamp(420.0, 600.0);
    let modal_max_h = (viewport_h - 56.0).max(320.0);

    div()
        .id("settings-modal-backdrop")
        .absolute()
        .inset_0()
        .bg(hsla(0.0, 0.0, 0.0, 0.52))
        .flex()
        .items_center()
        .justify_center()
        .p(px(20.0))
        .on_click(move |_ev, window, cx| close_backdrop(window, cx))
        .child(
            div()
                .id("settings-modal-card")
                .relative()
                .w(px(modal_w))
                .max_h(px(modal_max_h))
                .rounded(px(SHAPE_XL))
                .bg(theme.surface_high)
                .border_1()
                .border_color(theme.border_subtle)
                .shadow_lg()
                .p(px(20.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .on_click(|_ev, _window, cx| {
                    cx.stop_propagation();
                })
                // Fixed Modal Header (stays pinned while body scrolls)
                .child(
                    div()
                        .flex_shrink_0()
                        .pb(px(4.0))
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
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .w(px(34.0))
                                        .h(px(34.0))
                                        .rounded_full()
                                        .bg(theme.primary_container)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(15.0))
                                        .text_color(theme.on_primary_container)
                                        .child("⚙"),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.0))
                                        .child(
                                            div()
                                                .text_size(px(16.0))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(theme.text_primary)
                                                .child(t(lang, "偏好设置", "Preferences")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .truncate()
                                                .child(SharedString::from(header_subtitle)),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(SHAPE_XS))
                                        .bg(theme.surface_container)
                                        .text_size(px(10.0))
                                        .text_color(theme.text_muted)
                                        .child("ESC"),
                                )
                                .child(
                                    div()
                                        .id("settings-modal-close")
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
                                        .on_click(move |_ev, window, cx| close_btn(window, cx))
                                        .child("✕"),
                                ),
                        ),
                )
                // Scrollable Body
                .child(
                    div()
                        .id("settings-modal-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        // 1. Sampling Interval
                        .child(
                            div()
                                .p(px(12.0))
                                .rounded(px(SHAPE_MD))
                                .bg(theme.surface_container)
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(180.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_primary)
                                                .child(t(lang, "采样刷新周期", "Sampling Interval")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .child(t(
                                                    lang,
                                                    "控制内核遥测与进程快照采集周期；高频适合瞬态抓包，低频更省电",
                                                    "Kernel telemetry & process snapshot cadence; faster catches spikes, slower saves battery",
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(2.0))
                                        .p(px(3.0))
                                        .rounded_full()
                                        .bg(theme.surface_low)
                                        .border_1()
                                        .border_color(theme.outline_variant)
                                        .children(interval_options.into_iter().enumerate().map(
                                            |(idx, (ms, label))| {
                                                let active = current_interval == ms;
                                                let action_cb = on_action.clone();
                                                let pill_text = if active {
                                                    format!("✓ {label}")
                                                } else {
                                                    label.to_string()
                                                };
                                                div()
                                                    .id(("settings-interval-pill", idx))
                                                    .px(px(10.0))
                                                    .py(px(4.0))
                                                    .rounded_full()
                                                    .cursor_pointer()
                                                    .text_size(px(11.0))
                                                    .font_weight(if active {
                                                        FontWeight::SEMIBOLD
                                                    } else {
                                                        FontWeight::NORMAL
                                                    })
                                                    .bg(if active {
                                                        theme.secondary_container
                                                    } else {
                                                        hsla(0.0, 0.0, 0.0, 0.0)
                                                    })
                                                    .text_color(if active {
                                                        theme.on_secondary_container
                                                    } else {
                                                        theme.text_secondary
                                                    })
                                                    .hover(move |s| {
                                                        if active {
                                                            s
                                                        } else {
                                                            s.bg(hover_bg)
                                                        }
                                                    })
                                                    .on_click(move |_ev, window, cx| {
                                                        action_cb(
                                                            SettingsAction::SampleIntervalMs(ms),
                                                            window,
                                                            cx,
                                                        );
                                                    })
                                                    .child(SharedString::from(pill_text))
                                            },
                                        )),
                                ),
                        )
                        // 2. Chart Refresh Mode (Eco 1Hz / Balanced 30Hz / Smooth 60Hz)
                        .child(
                            div()
                                .p(px(12.0))
                                .rounded(px(SHAPE_MD))
                                .bg(theme.surface_container)
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(180.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_primary)
                                                .child(t(lang, "实时曲线刷新模式", "Chart Refresh Mode")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .child(t(
                                                    lang,
                                                    "默认 1Hz 零独显唤醒；按需开启 30Hz / 60Hz 示波器平滑卷动，电池或失焦自动回落 1Hz",
                                                    "Default 1Hz avoids waking dGPU; enable 30Hz / Display VSync for smooth scrolling (auto-drops to 1Hz on battery or unfocused)",
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(2.0))
                                        .p(px(3.0))
                                        .rounded_full()
                                        .bg(theme.surface_low)
                                        .border_1()
                                        .border_color(theme.outline_variant)
                                        .children(refresh_mode_options.into_iter().enumerate().map(
                                            |(idx, (mode_opt, label))| {
                                                let active = chart_refresh_mode == mode_opt;
                                                let action_cb = on_action.clone();
                                                let pill_text = if active {
                                                    format!("✓ {label}")
                                                } else {
                                                    label.to_string()
                                                };
                                                div()
                                                    .id(("settings-refresh-mode-pill", idx))
                                                    .px(px(9.0))
                                                    .py(px(4.0))
                                                    .rounded_full()
                                                    .cursor_pointer()
                                                    .text_size(px(11.0))
                                                    .font_weight(if active {
                                                        FontWeight::SEMIBOLD
                                                    } else {
                                                        FontWeight::NORMAL
                                                    })
                                                    .bg(if active {
                                                        theme.secondary_container
                                                    } else {
                                                        hsla(0.0, 0.0, 0.0, 0.0)
                                                    })
                                                    .text_color(if active {
                                                        theme.on_secondary_container
                                                    } else {
                                                        theme.text_secondary
                                                    })
                                                    .hover(move |s| {
                                                        if active {
                                                            s
                                                        } else {
                                                            s.bg(hover_bg)
                                                        }
                                                    })
                                                    .on_click(move |_ev, window, cx| {
                                                        action_cb(
                                                            SettingsAction::ChartRefreshMode(mode_opt),
                                                            window,
                                                            cx,
                                                        );
                                                    })
                                                    .child(SharedString::from(pill_text))
                                            },
                                        )),
                                ),
                        )
                        // 3. Appearance (Dark / Light)
                        .child(
                            div()
                                .p(px(12.0))
                                .rounded(px(SHAPE_MD))
                                .bg(theme.surface_container)
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(180.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_primary)
                                                .child(t(lang, "深色 / 浅色外观", "Appearance (Dark / Light)")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .child(t(
                                                    lang,
                                                    "在 MD3 暗夜色阶与高对比明亮色阶间即时切换",
                                                    "Switch immediately between dark and light MD3 surfaces",
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(2.0))
                                        .p(px(3.0))
                                        .rounded_full()
                                        .bg(theme.surface_low)
                                        .border_1()
                                        .border_color(theme.outline_variant)
                                        .children(appearance_options.into_iter().enumerate().map(
                                            |(idx, (is_dark_opt, label))| {
                                                let active = dark_mode == is_dark_opt;
                                                let action_cb = on_action.clone();
                                                let pill_text = if active {
                                                    format!("✓ {label}")
                                                } else {
                                                    label.to_string()
                                                };
                                                div()
                                                    .id(("settings-theme-pill", idx))
                                                    .px(px(10.0))
                                                    .py(px(4.0))
                                                    .rounded_full()
                                                    .cursor_pointer()
                                                    .text_size(px(11.0))
                                                    .font_weight(if active {
                                                        FontWeight::SEMIBOLD
                                                    } else {
                                                        FontWeight::NORMAL
                                                    })
                                                    .bg(if active {
                                                        theme.secondary_container
                                                    } else {
                                                        hsla(0.0, 0.0, 0.0, 0.0)
                                                    })
                                                    .text_color(if active {
                                                        theme.on_secondary_container
                                                    } else {
                                                        theme.text_secondary
                                                    })
                                                    .hover(move |s| {
                                                        if active {
                                                            s
                                                        } else {
                                                            s.bg(hover_bg)
                                                        }
                                                    })
                                                    .on_click(move |_ev, window, cx| {
                                                        action_cb(
                                                            SettingsAction::DarkMode(is_dark_opt),
                                                            window,
                                                            cx,
                                                        );
                                                    })
                                                    .child(SharedString::from(pill_text))
                                            },
                                        )),
                                ),
                        )
                        // 3b. Language Switcher (System / 简体中文 / English)
                        .child(
                            div()
                                .p(px(12.0))
                                .rounded(px(SHAPE_MD))
                                .bg(theme.surface_container)
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(180.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_primary)
                                                .child(t(lang, "界面语言", "Display Language")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .child(t(
                                                    lang,
                                                    "切换简体中文 / English，无需重启即时生效",
                                                    "Switch between Simplified Chinese & English immediately",
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(2.0))
                                        .p(px(3.0))
                                        .rounded_full()
                                        .bg(theme.surface_low)
                                        .border_1()
                                        .border_color(theme.outline_variant)
                                        .children(language_options.into_iter().enumerate().map(
                                            |(idx, (lang_opt, label))| {
                                                let active = language == lang_opt;
                                                let action_cb = on_action.clone();
                                                let pill_text = if active {
                                                    format!("✓ {label}")
                                                } else {
                                                    label.to_string()
                                                };
                                                div()
                                                    .id(("settings-lang-pill", idx))
                                                    .px(px(10.0))
                                                    .py(px(4.0))
                                                    .rounded_full()
                                                    .cursor_pointer()
                                                    .text_size(px(11.0))
                                                    .font_weight(if active {
                                                        FontWeight::SEMIBOLD
                                                    } else {
                                                        FontWeight::NORMAL
                                                    })
                                                    .bg(if active {
                                                        theme.secondary_container
                                                    } else {
                                                        hsla(0.0, 0.0, 0.0, 0.0)
                                                    })
                                                    .text_color(if active {
                                                        theme.on_secondary_container
                                                    } else {
                                                        theme.text_secondary
                                                    })
                                                    .hover(move |s| {
                                                        if active {
                                                            s
                                                        } else {
                                                            s.bg(hover_bg)
                                                        }
                                                    })
                                                    .on_click(move |_ev, window, cx| {
                                                        action_cb(
                                                            SettingsAction::Language(lang_opt),
                                                            window,
                                                            cx,
                                                        );
                                                    })
                                                    .child(SharedString::from(pill_text))
                                            },
                                        )),
                                ),
                        )
                        // 4. Close to Tray + StatusNotifierWatcher Protection Note
                        .child(
                            div()
                                .p(px(12.0))
                                .rounded(px(SHAPE_MD))
                                .bg(theme.surface_container)
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(12.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .flex()
                                                .flex_col()
                                                .gap(px(2.0))
                                                .child(
                                                    div()
                                                        .text_size(px(13.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.text_primary)
                                                        .child(t(
                                                            lang,
                                                            "关闭按钮最小化到托盘",
                                                            "Minimize to Tray on Close",
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(theme.text_muted)
                                                        .child(t(
                                                            lang,
                                                            "点击右上角关闭按钮时隐藏至系统托盘并保持后台历史曲线采样",
                                                            "Hide window to system tray on close while keeping background history sampling active",
                                                        )),
                                                ),
                                        )
                                        .child(render_toggle_switch(
                                            "settings-toggle-close-to-tray",
                                            close_to_tray,
                                            theme,
                                            move |window, cx| {
                                                action_close_tray(
                                                    SettingsAction::CloseToTray(!close_to_tray),
                                                    window,
                                                    cx,
                                                );
                                            },
                                        )),
                                )
                                .child(
                                    div()
                                        .px(px(10.0))
                                        .py(px(6.0))
                                        .rounded(px(SHAPE_SM))
                                        .bg(tray_note_bg)
                                        .text_size(px(11.0))
                                        .text_color(tray_note_fg)
                                        .child(tray_note_text),
                                ),
                        )
                        // 5. AI Diagnostics Interface (Read-Only MCP Server)
                        .child(
                            div()
                                .p(px(12.0))
                                .rounded(px(SHAPE_MD))
                                .bg(theme.surface_container)
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(12.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .flex()
                                                .flex_col()
                                                .gap(px(2.0))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(6.0))
                                                        .child(
                                                            div()
                                                                .text_size(px(13.0))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(theme.text_primary)
                                                                .child(t(
                                                                    lang,
                                                                    "AI 诊断接口 (Read-Only MCP Server)",
                                                                    "AI Diagnostics (Read-Only MCP Server)",
                                                                )),
                                                        )
                                                        .child(
                                                            div()
                                                                .px(px(7.0))
                                                                .py(px(1.0))
                                                                .rounded(px(SHAPE_SM))
                                                                .bg(theme.primary_container)
                                                                .text_size(px(10.0))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(theme.on_primary_container)
                                                                .child(t(lang, "只读隔离", "Read-Only")),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(theme.text_muted)
                                                        .child(t(
                                                            lang,
                                                            "供 Claude / Cursor 等 AI 助手通过 stdio 只读查询系统遥测、进程与端口占用",
                                                            "Allow AI assistants like Claude / Cursor to query telemetry, processes & ports over stdio",
                                                        )),
                                                ),
                                        )
                                        .child(render_toggle_switch(
                                            "settings-toggle-mcp",
                                            mcp_enabled,
                                            theme,
                                            move |window, cx| {
                                                action_mcp(
                                                    SettingsAction::McpEnabled(!mcp_enabled),
                                                    window,
                                                    cx,
                                                );
                                            },
                                        )),
                                )
                                .child(
                                    div()
                                        .p(px(10.0))
                                        .rounded(px(SHAPE_SM))
                                        .bg(theme.surface_lowest)
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .text_size(px(10.0))
                                                .text_color(theme.text_muted)
                                                .child(t(
                                                    lang,
                                                    "Claude / Cursor MCP 配置片段 (mcpServers.coolview)",
                                                    "Claude / Cursor MCP Snippet (mcpServers.coolview)",
                                                ))
                                                .child(
                                                    div()
                                                        .text_color(if mcp_enabled {
                                                            theme.status_healthy
                                                        } else {
                                                            theme.text_muted
                                                        })
                                                        .child(if mcp_enabled {
                                                            t(lang, "● stdio 接口已就绪", "● stdio Ready")
                                                        } else {
                                                            t(lang, "○ 接口已关闭", "○ Disabled")
                                                        }),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .font_family(crate::theme::mono_font_family())
                                                .text_size(px(11.0))
                                                .text_color(if mcp_enabled {
                                                    theme.text_primary
                                                } else {
                                                    theme.text_muted
                                                })
                                                .child(r#"{ "command": "coolview", "args": ["--mcp"] }"#),
                                        ),
                                ),
                        )
                        // 6. Software Auto-Update & Release Channel
                        .child(
                            div()
                                .p(px(12.0))
                                .rounded(px(SHAPE_MD))
                                .bg(theme.surface_container)
                                .flex()
                                .flex_col()
                                .gap(px(9.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(10.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(180.0))
                                                .flex()
                                                .flex_col()
                                                .gap(px(2.0))
                                                .child(
                                                    div()
                                                        .text_size(px(13.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.text_primary)
                                                        .child(t(
                                                            lang,
                                                            "自动更新与发布通道",
                                                            "Auto-Update & Release Channel",
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(theme.text_muted)
                                                        .child(t(
                                                            lang,
                                                            "支持 Stable 正式版与 Preview 滚动预览版切换，全流程强制 SHA-256 校验",
                                                            "Switch between Stable and Preview channels with mandatory SHA-256 verification",
                                                        )),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(2.0))
                                                .p(px(3.0))
                                                .rounded_full()
                                                .bg(theme.surface_low)
                                                .border_1()
                                                .border_color(theme.outline_variant)
                                                .children(channel_options.into_iter().enumerate().map(
                                                    |(idx, (ch_opt, label))| {
                                                        let active = update_channel == ch_opt;
                                                        let action_cb = on_action.clone();
                                                        let pill_text = if active {
                                                            format!("✓ {label}")
                                                        } else {
                                                            label.to_string()
                                                        };
                                                        div()
                                                            .id(("settings-channel-pill", idx))
                                                            .px(px(10.0))
                                                            .py(px(4.0))
                                                            .rounded_full()
                                                            .cursor_pointer()
                                                            .text_size(px(11.0))
                                                            .font_weight(if active {
                                                                FontWeight::SEMIBOLD
                                                            } else {
                                                                FontWeight::NORMAL
                                                            })
                                                            .bg(if active {
                                                                theme.secondary_container
                                                            } else {
                                                                hsla(0.0, 0.0, 0.0, 0.0)
                                                            })
                                                            .text_color(if active {
                                                                theme.on_secondary_container
                                                            } else {
                                                                theme.text_secondary
                                                            })
                                                            .hover(move |s| {
                                                                if active {
                                                                    s
                                                                } else {
                                                                    s.bg(hover_bg)
                                                                }
                                                            })
                                                            .on_click(move |_ev, window, cx| {
                                                                action_cb(
                                                                    SettingsAction::UpdateChannel(ch_opt),
                                                                    window,
                                                                    cx,
                                                                );
                                                            })
                                                            .child(SharedString::from(pill_text))
                                                    },
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .text_color(theme.text_secondary)
                                                .child(t(
                                                    lang,
                                                    "启动后及后台每 6 小时静默检查新版本",
                                                    "Silently check for updates on launch and every 6 hours",
                                                )),
                                        )
                                        .child(render_toggle_switch(
                                            "settings-toggle-auto-update",
                                            auto_check_updates,
                                            theme,
                                            move |window, cx| {
                                                action_auto_update(
                                                    SettingsAction::AutoCheckUpdates(!auto_check_updates),
                                                    window,
                                                    cx,
                                                );
                                            },
                                        )),
                                )
                                .child(
                                    div()
                                        .px(px(10.0))
                                        .py(px(7.0))
                                        .rounded(px(SHAPE_SM))
                                        .bg(theme.surface_lowest)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(10.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(11.0))
                                                .text_color(update_fg)
                                                .truncate()
                                                .child(SharedString::from(update_summary)),
                                        )
                                        .children(update_cta_label.zip(update_cta_action).map(
                                            |(cta_text, cta_act)| {
                                                div()
                                                    .id("settings-update-cta-btn")
                                                    .flex_shrink_0()
                                                    .px(px(12.0))
                                                    .py(px(5.0))
                                                    .rounded_full()
                                                    .cursor_pointer()
                                                    .bg(theme.primary_container)
                                                    .text_size(px(11.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.on_primary_container)
                                                    .on_click(move |_ev, window, cx| {
                                                        action_update_cta(cta_act, window, cx);
                                                    })
                                                    .child(cta_text)
                                            },
                                        )),
                                ),
                        ),
                )
                .with_animation(
                    "settings-modal-entrance",
                    Animation::new(Duration::from_millis(140)).with_easing(cubic_ease_out),
                    |card, delta| {
                        card.opacity((0.18 + 0.82 * delta).clamp(0.0, 1.0))
                            .top(px((1.0 - delta) * 6.0))
                    },
                ),
        )
}
