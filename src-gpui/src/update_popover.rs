use std::time::Duration;

use coolview_app::{AppLanguage, BuildInfo, InstallKind, UpdateChannel, UpdateStatus};
use coolview_view_logic::format_bytes;
use gpui_kit::{
    Animation, AnimationExt, App, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, assets::IconName, div, px,
};

use crate::i18n::t;
use crate::theme::{SHAPE_MD, SHAPE_SHEET, SHAPE_SM, SHAPE_XS, ThemePalette, mono_font_family};
use crate::widgets::anim::cubic_ease_out;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdatePopoverAction {
    CheckNow,
    InstallNow,
    SkipVersion(String),
    SwitchChannel(UpdateChannel),
    OpenThirdPartyUpdates,
    RelaunchNow,
    OpenSettings,
}

/// Renders the non-intrusive Update Popover anchored beneath the top-right header toolbar.
#[allow(clippy::too_many_arguments)]
pub fn render_update_popover<FClose, FAction>(
    build_info: BuildInfo,
    install_kind: &InstallKind,
    channel: UpdateChannel,
    status: &UpdateStatus,
    third_party_updatable: usize,
    lang: AppLanguage,
    viewport_w: f32,
    viewport_h: f32,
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
    let border_subtle = theme.border_subtle;
    let border_strong = theme.border_strong;
    let text_primary = theme.text_primary;

    let channel_badge = match channel {
        UpdateChannel::Stable => t(lang, "Stable 正式通道", "Stable Channel"),
        UpdateChannel::Preview => t(lang, "Preview 预览通道", "Preview Channel"),
    };

    let body = match status {
        UpdateStatus::Available(candidate) => {
            let action_install = on_action.clone();
            let can_auto = install_kind.supports_in_app_install();
            let cta_label = match install_kind {
                InstallKind::AppImage { .. } | InstallKind::StandaloneBinary { .. } => t(
                    lang,
                    "一键下载并热更替换 (SHA-256 校验)",
                    "Download & Atomic Update (SHA-256)",
                ),
                InstallKind::DebPackage { .. } | InstallKind::RpmPackage { .. } => t(
                    lang,
                    "下载并通过系统包管理器授权升级",
                    "Download & Upgrade via Package Manager",
                ),
                InstallKind::ManagedReadOnly { .. } => t(
                    lang,
                    "查看发行版包管理器升级指引",
                    "View Package Manager Upgrade Guide",
                ),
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
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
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
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.accent)
                                        .truncate()
                                        .child(if lang.is_zh() {
                                            format!("发现新版本 {}", candidate.version_label)
                                        } else {
                                            format!("New version {}", candidate.version_label)
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(6.5))
                                        .py(px(1.5))
                                        .rounded(px(SHAPE_XS))
                                        .bg(theme.status_healthy_bg)
                                        .border_1()
                                        .border_color(theme.border_subtle)
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.status_healthy)
                                        .child(t(lang, "SHA-256 强校验", "SHA-256 Verified")),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child(SharedString::from(candidate.notes_summary.clone())),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_family(crate::theme::mono_font_family())
                                .text_color(theme.text_muted)
                                .truncate()
                                .child(SharedString::from(size_label)),
                        ),
                )
                .child(
                    div()
                        .id("btn-update-install-now")
                        .w_full()
                        .h(px(32.0))
                        .px(px(14.0))
                        .rounded(px(SHAPE_SM))
                        .cursor_pointer()
                        .bg(if can_auto {
                            theme.accent
                        } else {
                            theme.surface_container
                        })
                        .border_1()
                        .border_color(if can_auto {
                            theme.transparent
                        } else {
                            theme.border_subtle
                        })
                        .hover(move |s| {
                            if can_auto {
                                s.opacity(0.90)
                            } else {
                                s.opacity(0.92).border_color(border_strong)
                            }
                        })
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if can_auto {
                            theme.on_accent
                        } else {
                            theme.text_primary
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .on_click(move |_ev, window, cx| {
                            action_install(UpdatePopoverAction::InstallNow, window, cx);
                        })
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.5))
                                .child(IconName::Download),
                        )
                        .child(cta_label),
                )
                .child({
                    let action_skip = on_action.clone();
                    let skip_ver = candidate.version_label.clone();
                    let skip_hover = theme.surface_high;
                    div()
                        .id("update-popover-skip-ver")
                        .w_full()
                        .py(px(5.0))
                        .rounded(px(SHAPE_SM))
                        .cursor_pointer()
                        .hover(move |s| s.bg(skip_hover))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .on_click(move |_ev, window, cx| {
                            action_skip(
                                UpdatePopoverAction::SkipVersion(skip_ver.clone()),
                                window,
                                cx,
                            );
                        })
                        .child(t(lang, "跳过此版本", "Skip This Version"))
                })
        }
        UpdateStatus::Downloading {
            candidate,
            progress_hint,
        } => {
            let title = if lang.is_zh() {
                format!("正在下载 {}", candidate.version_label)
            } else {
                format!("Downloading {}", candidate.version_label)
            };
            render_progress_card(&title, progress_hint, 0.48, &theme)
        }
        UpdateStatus::Verifying { candidate } => {
            let title = if lang.is_zh() {
                format!("正在校验 {} 完整性", candidate.version_label)
            } else {
                format!("Verifying {} integrity", candidate.version_label)
            };
            render_progress_card(
                &title,
                t(
                    lang,
                    "比对官方 SHA256SUMS.txt 密码学摘要，防止损坏或篡改…",
                    "Comparing official SHA256SUMS.txt cryptographic digest…",
                ),
                0.78,
                &theme,
            )
        }
        UpdateStatus::InstallingPackage { candidate } => {
            let title = if lang.is_zh() {
                format!("正在安装 {}", candidate.version_label)
            } else {
                format!("Installing {}", candidate.version_label)
            };
            render_progress_card(
                &title,
                t(
                    lang,
                    "等待桌面 Polkit 图形授权并执行系统包管理器事务…",
                    "Waiting for Polkit authorization and running package manager…",
                ),
                0.92,
                &theme,
            )
        }
        UpdateStatus::ReadyToRestart { candidate, .. } => {
            let action_relaunch = on_action.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .p(px(10.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.status_healthy_bg)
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
                                .gap(px(6.0))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.status_healthy)
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(14.0))
                                        .child(IconName::Check),
                                )
                                .child(div().flex_1().min_w_0().child(if lang.is_zh() {
                                    format!("{} 已验证并安装就绪", candidate.version_label)
                                } else {
                                    format!("{} verified and ready", candidate.version_label)
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child(t(
                                    lang,
                                    "SHA-256 校验通过且已完成原子替换，重启即可进入新版本。",
                                    "SHA-256 verified and atomically staged. Restart to launch the new version.",
                                )),
                        ),
                )
                .child(
                    div()
                        .id("btn-update-relaunch")
                        .w_full()
                        .h(px(32.0))
                        .px(px(14.0))
                        .rounded(px(SHAPE_SM))
                        .cursor_pointer()
                        .bg(theme.status_healthy)
                        .hover(|s| s.opacity(0.90))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.on_accent)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .on_click(move |_ev, window, cx| {
                            action_relaunch(UpdatePopoverAction::RelaunchNow, window, cx);
                        })
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.5))
                                .child(IconName::RefreshCw),
                        )
                        .child(t(lang, "立即重启 Coolview", "Restart Coolview Now")),
                )
        }
        UpdateStatus::ManualUpdateRequired {
            candidate,
            instruction,
        } => div()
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
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child(if lang.is_zh() {
                        format!("新版本 {} 请通过终端完成升级", candidate.version_label)
                    } else {
                        format!("Upgrade to {} via terminal", candidate.version_label)
                    }),
            )
            .child(
                div()
                    .p(px(8.0))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.surface_lowest)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .font_family(crate::theme::mono_font_family())
                    .text_size(px(11.0))
                    .text_color(theme.accent)
                    .child(SharedString::from(instruction.clone())),
            ),
        UpdateStatus::Checking => render_progress_card(
            t(lang, "正在检查软件更新…", "Checking for updates…"),
            t(
                lang,
                "正在查询 GitHub Releases 最新构建元数据",
                "Querying GitHub Releases for latest build metadata",
            ),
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
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(12.0))
                        .text_color(theme.status_healthy)
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.5))
                                .child(IconName::Check),
                        )
                        .child(div().flex_1().min_w_0().child(if lang.is_zh() {
                            format!("当前已是最新版本 ({checked_version})")
                        } else {
                            format!("Already up to date ({checked_version})")
                        })),
                )
                .child(
                    div()
                        .id("btn-update-recheck")
                        .w_full()
                        .h(px(32.0))
                        .px(px(14.0))
                        .rounded(px(SHAPE_SM))
                        .cursor_pointer()
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .hover(move |s| s.opacity(0.92).border_color(border_strong))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .on_click(move |_ev, window, cx| {
                            action_check(UpdatePopoverAction::CheckNow, window, cx);
                        })
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.0))
                                .child(IconName::RefreshCw),
                        )
                        .child(t(lang, "重新检查更新", "Check Again")),
                )
        }
        UpdateStatus::Idle => {
            let action_check = on_action.clone();
            div().child(
                div()
                    .id("btn-update-idle-check")
                    .w_full()
                    .h(px(32.0))
                    .px(px(14.0))
                    .rounded(px(SHAPE_SM))
                    .cursor_pointer()
                    .bg(theme.accent)
                    .border_1()
                    .border_color(theme.transparent)
                    .hover(move |s| s.opacity(0.90))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.on_accent)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .on_click(move |_ev, window, cx| {
                        action_check(UpdatePopoverAction::CheckNow, window, cx);
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.0))
                            .child(IconName::RefreshCw),
                    )
                    .child(t(lang, "立即检查更新", "Check for Updates")),
            )
        }
        UpdateStatus::Failed { message } => {
            let action_retry = on_action.clone();
            let copy_payload = format!("[{}] {}", install_kind.label(), message);
            let surface_high = theme.surface_high;
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .p(px(10.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.status_warning_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(px(6.0))
                        .text_size(px(11.5))
                        .text_color(theme.status_warning)
                        .child(
                            div()
                                .flex_shrink_0()
                                .pt(px(1.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.0))
                                .child(IconName::TriangleAlert),
                        )
                        .child(div().flex_1().min_w_0().child(if lang.is_zh() {
                            format!("更新失败 [{}]: {message}", install_kind.label())
                        } else {
                            format!("Update failed [{}]: {message}", install_kind.label())
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("btn-update-retry")
                                .flex_1()
                                .h(px(32.0))
                                .px(px(12.0))
                                .rounded(px(SHAPE_SM))
                                .cursor_pointer()
                                .bg(theme.surface_container)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .hover(move |s| s.opacity(0.92).border_color(border_strong))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(6.0))
                                .on_click(move |_ev, window, cx| {
                                    action_retry(UpdatePopoverAction::CheckNow, window, cx);
                                })
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(13.0))
                                        .child(IconName::RefreshCw),
                                )
                                .child(t(lang, "重新尝试检查", "Retry Check")),
                        )
                        .child(
                            div()
                                .id("btn-update-copy-err")
                                .h(px(32.0))
                                .px(px(12.0))
                                .rounded(px(SHAPE_SM))
                                .cursor_pointer()
                                .bg(theme.surface_container)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .hover(move |s| {
                                    s.bg(surface_high)
                                        .border_color(border_strong)
                                        .text_color(text_primary)
                                })
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_secondary)
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(5.0))
                                .on_click(move |_ev, _window, cx| {
                                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                        copy_payload.clone(),
                                    ));
                                })
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(12.5))
                                        .child(IconName::Copy),
                                )
                                .child(t(lang, "复制报错", "Copy Error")),
                        ),
                )
        }
    };

    let action_settings = on_action.clone();
    let popover_w = (viewport_w - 32.0).clamp(300.0, 380.0);
    let popover_max_h = (viewport_h - 80.0).max(240.0);

    div()
        .id("update-popover-backdrop")
        .absolute()
        .inset_0()
        .bg(theme.transparent)
        .on_click(move |_ev, window, cx| close_backdrop(window, cx))
        .child(
            div()
                .id("update-popover-card")
                .absolute()
                .overflow_hidden()
                .top(px(56.0))
                .right(px(16.0))
                .w(px(popover_w))
                .max_h(px(popover_max_h))
                .rounded(px(SHAPE_SHEET))
                .bg(theme.glass_sidebar_bg)
                .border_1()
                .border_color(theme.glass_outer_edge)
                .shadow_lg()
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .on_click(|_ev, _window, cx| {
                    cx.stop_propagation();
                })
                // 1px top specular light-refraction rim (matching floating_glass_sidebar)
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
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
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
                                        .w(px(28.0))
                                        .h(px(28.0))
                                        .rounded(px(SHAPE_SM))
                                        .bg(theme.accent.opacity(if theme.is_dark {
                                            0.16
                                        } else {
                                            0.11
                                        }))
                                        .border_1()
                                        .border_color(theme.accent.opacity(0.24))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(15.0))
                                        .text_color(theme.accent)
                                        .child(IconName::CircleArrowUp),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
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
                                                        .text_size(px(14.0))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(theme.text_primary)
                                                        .child(t(
                                                            lang,
                                                            "软件更新中心",
                                                            "Software Updates",
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .px(px(6.5))
                                                        .py(px(1.5))
                                                        .rounded(px(SHAPE_XS))
                                                        .bg(theme.accent.opacity(
                                                            if theme.is_dark { 0.16 } else { 0.11 },
                                                        ))
                                                        .border_1()
                                                        .border_color(theme.accent.opacity(0.24))
                                                        .font_family(mono_font_family())
                                                        .text_size(px(10.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.accent)
                                                        .child(channel_badge),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .font_family(mono_font_family())
                                                .text_size(px(11.5))
                                                .text_color(theme.text_muted)
                                                .child(if lang.is_zh() {
                                                    format!(
                                                        "当前 {} · {}",
                                                        build_info.display_badge(),
                                                        install_kind.label()
                                                    )
                                                } else {
                                                    format!(
                                                        "Current {} · {}",
                                                        build_info.display_badge(),
                                                        install_kind.label()
                                                    )
                                                }),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .id("update-popover-close")
                                .w(px(26.0))
                                .h(px(26.0))
                                .rounded(px(SHAPE_SM))
                                .border_1()
                                .border_color(theme.transparent)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(px(13.5))
                                .text_color(theme.text_secondary)
                                .hover(move |s| {
                                    s.bg(hover_bg)
                                        .border_color(border_subtle)
                                        .text_color(text_primary)
                                })
                                .on_click(move |_ev, window, cx| close_btn(window, cx))
                                .child(IconName::X),
                        ),
                )
                .child(
                    div()
                        .id("update-popover-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .pb(px(6.0))
                        .child(body),
                )
                // Third-Party Updates summary shortcut row
                .child({
                    let action_tp = on_action.clone();
                    let tp_hover = theme.surface_high;
                    let badge_bg = if third_party_updatable > 0 {
                        theme.status_warning_bg
                    } else {
                        theme.surface_container
                    };
                    let badge_fg = if third_party_updatable > 0 {
                        theme.status_warning
                    } else {
                        theme.text_muted
                    };
                    let badge_text = if third_party_updatable > 0 {
                        if lang.is_zh() {
                            format!("{third_party_updatable} 个可更新")
                        } else {
                            format!("{third_party_updatable} available")
                        }
                    } else {
                        t(lang, "打开更新中心", "Open Center").to_string()
                    };
                    div()
                        .id("update-popover-third-party-jump")
                        .flex_shrink_0()
                        .px(px(10.0))
                        .py(px(7.5))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(theme.border_subtle.opacity(if theme.is_dark {
                            0.62
                        } else {
                            1.0
                        }))
                        .cursor_pointer()
                        .hover(move |s| s.bg(tp_hover))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .on_click(move |_ev, window, cx| {
                            action_tp(UpdatePopoverAction::OpenThirdPartyUpdates, window, cx);
                        })
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_primary)
                                .child(IconName::Package)
                                .child(t(
                                    lang,
                                    "第三方与 GitHub 软件更新",
                                    "Third-Party & GitHub Updates",
                                )),
                        )
                        .child(
                            div()
                                .px(px(6.5))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(badge_bg)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(badge_fg)
                                .child(badge_text),
                        )
                })
                // Footer: quick Stable/Preview channel switch + Settings link
                .child({
                    let action_ch = on_action.clone();
                    let next_channel = match channel {
                        UpdateChannel::Stable => UpdateChannel::Preview,
                        UpdateChannel::Preview => UpdateChannel::Stable,
                    };
                    let switch_label = match next_channel {
                        UpdateChannel::Stable => t(lang, "切到 Stable", "Switch to Stable"),
                        UpdateChannel::Preview => t(lang, "切到 Preview", "Switch to Preview"),
                    };
                    let ch_hover = theme.surface_high;
                    div()
                        .flex_shrink_0()
                        .pt(px(8.0))
                        .border_t_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .text_size(px(11.5))
                        .child(
                            div()
                                .id("update-popover-switch-channel")
                                .px(px(7.0))
                                .py(px(3.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_container)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .cursor_pointer()
                                .hover(move |s| s.bg(ch_hover))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_secondary)
                                .on_click(move |_ev, window, cx| {
                                    action_ch(
                                        UpdatePopoverAction::SwitchChannel(next_channel),
                                        window,
                                        cx,
                                    );
                                })
                                .child(switch_label),
                        )
                        .child(
                            div()
                                .id("update-popover-open-settings")
                                .flex_shrink_0()
                                .px(px(6.0))
                                .py(px(3.0))
                                .rounded(px(SHAPE_SM))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(2.0))
                                .cursor_pointer()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.accent)
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(move |_ev, window, cx| {
                                    action_settings(UpdatePopoverAction::OpenSettings, window, cx);
                                })
                                .child(t(lang, "通道设置", "Channel Settings"))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(13.0))
                                        .child(IconName::ChevronRight),
                                ),
                        )
                })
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
    let track = theme.surface_highest;
    div()
        .p(px(10.0))
        .rounded(px(SHAPE_MD))
        .bg(theme.surface_container)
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
                .h(px(6.0))
                .rounded_full()
                .bg(track)
                .border_1()
                .border_color(theme.border_subtle)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(gpui_kit::relative(base_ratio.clamp(0.15, 0.96)))
                        .rounded_full()
                        .bg(accent),
                ),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .child(SharedString::from(subtitle.to_string())),
        )
}
