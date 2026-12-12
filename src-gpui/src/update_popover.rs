use std::time::Duration;

use coolview_app::{BuildInfo, InstallKind, UpdateChannel, UpdateStatus};
use coolview_view_logic::format_bytes;
use gpui_kit::{
    Animation, AnimationExt, App, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, hsla, px,
};

use crate::theme::ThemePalette;
use crate::widgets::anim::cubic_ease_out;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatePopoverAction {
    CheckNow,
    InstallNow,
    RelaunchNow,
    OpenSettings,
}

/// Renders the non-intrusive glass Update Popover anchored beneath the top-right header toolbar.
pub fn render_update_popover<FClose, FAction>(
    build_info: BuildInfo,
    install_kind: &InstallKind,
    channel: UpdateChannel,
    status: &UpdateStatus,
    theme: &ThemePalette,
    on_close: FClose,
    on_action: FAction,
) -> impl IntoElement
where
    FClose: Fn(&mut Window, &mut App) + Clone + 'static,
    FAction: Fn(UpdatePopoverAction, &mut Window, &mut App) + Clone + 'static,
{
    let theme = *theme;
    let close_backdrop = on_close.clone();
    let close_btn = on_close;
    let hover_bg = theme.row_hover;

    let channel_badge = match channel {
        UpdateChannel::Stable => "Stable 正式通道",
        UpdateChannel::Preview => "Preview 预览通道",
    };

    let body = match status {
        UpdateStatus::Available(candidate) => {
            let action_install = on_action.clone();
            let can_auto = install_kind.supports_in_app_install();
            let cta_label = match install_kind {
                InstallKind::AppImage { .. } | InstallKind::StandaloneBinary { .. } => {
                    "↑ 一键下载并热更替换 (SHA-256 校验)"
                }
                InstallKind::DebPackage { .. } | InstallKind::RpmPackage { .. } => {
                    "↑ 下载并通过系统包管理器授权升级"
                }
                InstallKind::ManagedReadOnly { .. } => "查看发行版包管理器升级指引",
            };
            let size_label = if candidate.asset_size_bytes > 0 {
                format!(
                    "{} · {}",
                    candidate.asset_name,
                    format_bytes(candidate.asset_size_bytes)
                )
            } else {
                candidate.asset_name.clone()
            };

            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .p(px(10.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_bg)
                        .border_1()
                        .border_color(theme.row_selected_border)
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.accent)
                                        .child(format!("发现新版本 {}", candidate.version_label)),
                                )
                                .child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(5.0))
                                        .bg(theme.status_healthy_bg)
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.status_healthy)
                                        .child("SHA-256 强校验"),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme.text_secondary)
                                .child(SharedString::from(candidate.notes_summary.clone())),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .font_family("monospace")
                                .text_color(theme.text_muted)
                                .truncate()
                                .child(SharedString::from(size_label)),
                        ),
                )
                .child(
                    div()
                        .id("btn-update-install-now")
                        .w_full()
                        .py(px(8.0))
                        .px(px(12.0))
                        .rounded(px(9.0))
                        .cursor_pointer()
                        .bg(if can_auto {
                            theme.accent
                        } else {
                            theme.accent_soft
                        })
                        .text_size(px(12.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(if can_auto {
                            hsla(222.0 / 360.0, 0.45, 0.06, 1.0)
                        } else {
                            theme.accent
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(move |_ev, window, cx| {
                            action_install(UpdatePopoverAction::InstallNow, window, cx);
                        })
                        .child(cta_label),
                )
        }
        UpdateStatus::Downloading {
            candidate,
            progress_hint,
        } => render_progress_card(
            &format!("正在下载 {}", candidate.version_label),
            progress_hint,
            0.48,
            &theme,
        ),
        UpdateStatus::Verifying { candidate } => render_progress_card(
            &format!("正在校验 {} 完整性", candidate.version_label),
            "比对官方 SHA256SUMS.txt 密码学摘要，防止损坏或篡改…",
            0.78,
            &theme,
        ),
        UpdateStatus::InstallingPackage { candidate } => render_progress_card(
            &format!("正在安装 {}", candidate.version_label),
            "等待桌面 Polkit 图形授权并执行系统包管理器事务…",
            0.92,
            &theme,
        ),
        UpdateStatus::ReadyToRestart { candidate, .. } => {
            let action_relaunch = on_action.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .p(px(10.0))
                        .rounded(px(10.0))
                        .bg(theme.status_healthy_bg)
                        .border_1()
                        .border_color(theme.status_healthy)
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.status_healthy)
                                .child(format!("✓ {} 已验证并安装就绪", candidate.version_label)),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme.text_secondary)
                                .child("SHA-256 校验通过且已完成原子替换，重启即可进入新版本。"),
                        ),
                )
                .child(
                    div()
                        .id("btn-update-relaunch")
                        .w_full()
                        .py(px(8.0))
                        .rounded(px(9.0))
                        .cursor_pointer()
                        .bg(theme.status_healthy)
                        .text_size(px(12.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(hsla(222.0 / 360.0, 0.45, 0.06, 1.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(move |_ev, window, cx| {
                            action_relaunch(UpdatePopoverAction::RelaunchNow, window, cx);
                        })
                        .child("↻ 立即重启 Coolview"),
                )
        }
        UpdateStatus::ManualUpdateRequired {
            candidate,
            instruction,
        } => div()
            .p(px(10.0))
            .rounded(px(10.0))
            .bg(theme.surface_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child(format!(
                        "新版本 {} 请通过终端完成升级",
                        candidate.version_label
                    )),
            )
            .child(
                div()
                    .p(px(8.0))
                    .rounded(px(7.0))
                    .bg(theme.input_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .font_family("monospace")
                    .text_size(px(11.0))
                    .text_color(theme.accent)
                    .child(SharedString::from(instruction.clone())),
            ),
        UpdateStatus::Checking => render_progress_card(
            "正在检查软件更新…",
            "正在查询 GitHub Releases 最新构建元数据",
            0.35,
            &theme,
        ),
        UpdateStatus::UpToDate { checked_version } => {
            let action_check = on_action.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .p(px(10.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .text_size(px(12.0))
                        .text_color(theme.status_healthy)
                        .child(format!("✓ 当前已是最新版本 ({checked_version})")),
                )
                .child(
                    div()
                        .id("btn-update-recheck")
                        .w_full()
                        .py(px(7.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .bg(theme.pill_track_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .hover(move |s| s.bg(hover_bg))
                        .text_size(px(12.0))
                        .text_color(theme.text_primary)
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(move |_ev, window, cx| {
                            action_check(UpdatePopoverAction::CheckNow, window, cx);
                        })
                        .child("重新检查更新"),
                )
        }
        UpdateStatus::Idle => {
            let action_check = on_action.clone();
            div().child(
                div()
                    .id("btn-update-idle-check")
                    .w_full()
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .bg(theme.accent_soft)
                    .border_1()
                    .border_color(theme.row_selected_border)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(move |_ev, window, cx| {
                        action_check(UpdatePopoverAction::CheckNow, window, cx);
                    })
                    .child("立即检查更新"),
            )
        }
        UpdateStatus::Failed { message } => {
            let action_retry = on_action.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .p(px(10.0))
                        .rounded(px(10.0))
                        .bg(theme.status_warning_bg)
                        .border_1()
                        .border_color(theme.status_warning)
                        .text_size(px(11.0))
                        .text_color(theme.status_warning)
                        .child(format!("⚠ 更新失败: {message}")),
                )
                .child(
                    div()
                        .id("btn-update-retry")
                        .w_full()
                        .py(px(7.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .bg(theme.pill_track_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .hover(move |s| s.bg(hover_bg))
                        .text_size(px(12.0))
                        .text_color(theme.text_primary)
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(move |_ev, window, cx| {
                            action_retry(UpdatePopoverAction::CheckNow, window, cx);
                        })
                        .child("重新尝试检查"),
                )
        }
    };

    let action_settings = on_action;

    div()
        .id("update-popover-backdrop")
        .absolute()
        .inset_0()
        .on_click(move |_ev, window, cx| close_backdrop(window, cx))
        .child(
            div()
                .id("update-popover-card")
                .absolute()
                .top(px(56.0))
                .right(px(16.0))
                .w(px(370.0))
                .rounded(px(15.0))
                .bg(theme.floating_card_bg)
                .border_1()
                .border_color(theme.border_strong)
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .on_click(|_ev, _window, cx| {
                    cx.stop_propagation();
                })
                // Header
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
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
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(theme.text_primary)
                                                .child("软件更新中心"),
                                        )
                                        .child(
                                            div()
                                                .px(px(6.0))
                                                .py(px(1.0))
                                                .rounded(px(5.0))
                                                .bg(theme.accent_soft)
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.accent)
                                                .child(channel_badge),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme.text_muted)
                                        .child(format!(
                                            "当前 {} · {}",
                                            build_info.display_badge(),
                                            install_kind.label()
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .id("update-popover-close")
                                .w(px(24.0))
                                .h(px(24.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .text_color(theme.text_secondary)
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(move |_ev, window, cx| close_btn(window, cx))
                                .child("✕"),
                        ),
                )
                .child(body)
                // Footer link to Settings
                .child(
                    div()
                        .pt(px(2.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .text_size(px(10.0))
                        .text_color(theme.text_muted)
                        .child("支持 Stable / Preview 双通道无缝切换")
                        .child(
                            div()
                                .id("update-popover-open-settings")
                                .cursor_pointer()
                                .text_color(theme.accent)
                                .on_click(move |_ev, window, cx| {
                                    action_settings(UpdatePopoverAction::OpenSettings, window, cx);
                                })
                                .child("通道设置 →"),
                        ),
                )
                .with_animation(
                    "update-popover-entrance",
                    Animation::new(Duration::from_millis(140)).with_easing(cubic_ease_out),
                    |card, delta| {
                        card.opacity((0.15 + 0.85 * delta).clamp(0.0, 1.0))
                            .top(px(50.0 + 6.0 * delta))
                    },
                ),
        )
}

fn render_progress_card(
    title: &str,
    subtitle: &str,
    base_ratio: f32,
    theme: &ThemePalette,
) -> gpui_kit::Div {
    let accent = theme.accent;
    let track = theme.pill_track_bg;
    div()
        .p(px(10.0))
        .rounded(px(10.0))
        .bg(theme.surface_bg)
        .border_1()
        .border_color(theme.border_subtle)
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_primary)
                .child(SharedString::from(title.to_string())),
        )
        .child(
            div()
                .w_full()
                .h(px(5.0))
                .rounded_full()
                .bg(track)
                .overflow_hidden()
                .child(
                    div()
                        .id("update-progress-pulse-bar")
                        .h_full()
                        .w(gpui_kit::relative(base_ratio.clamp(0.15, 0.96)))
                        .rounded_full()
                        .bg(accent)
                        .with_animation(
                            "update-progress-pulse",
                            Animation::new(Duration::from_millis(1200))
                                .repeat_synced()
                                .with_max_fps(24.0),
                            |bar, phase| {
                                let wave =
                                    0.55 + 0.45 * (phase * std::f32::consts::TAU).sin().abs();
                                bar.opacity(wave)
                            },
                        ),
                ),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .child(SharedString::from(subtitle.to_string())),
        )
}
