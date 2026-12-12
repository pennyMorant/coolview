use coolview_app::AppSettings;
use gpui_kit::{
    App, FontWeight, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, Window, div, hsla, px,
};

use crate::theme::ThemePalette;
use crate::tray::TrayCapabilities;

/// User preference mutations emitted by the Settings Modal controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsAction {
    SampleIntervalMs(u64),
    AdaptiveHighRefresh(bool),
    DarkMode(bool),
    CloseToTray(bool),
    McpEnabled(bool),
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
pub fn render_settings_modal<FClose, FAction>(
    settings: &AppSettings,
    tray_caps: TrayCapabilities,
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
    let adaptive_high_refresh = settings.adaptive_high_refresh;
    let dark_mode = settings.dark_mode;
    let close_to_tray = settings.close_to_tray;
    let mcp_enabled = settings.mcp_enabled;

    let close_backdrop = on_close.clone();
    let close_btn = on_close;
    let hover_bg = theme.row_hover;

    let interval_options: [(u64, &'static str); 4] =
        [(500, "500ms"), (1000, "1s"), (2000, "2s"), (5000, "5s")];

    let appearance_options: [(bool, &'static str); 2] = [(true, "☾ 深色"), (false, "☀ 浅色")];

    let (tray_note_text, tray_note_fg, tray_note_bg) = if tray_caps.status_notifier_available {
        (
            "● 已检测到 D-Bus StatusNotifierWatcher 系统托盘宿主，可安全驻留后台",
            theme.status_healthy,
            theme.status_healthy_bg,
        )
    } else {
        (
            "⚠ 当前桌面未检测到系统托盘宿主，已自动启用防幽灵驻留保护",
            theme.status_warning,
            theme.status_warning_bg,
        )
    };

    let action_high_refresh = on_action.clone();
    let action_close_tray = on_action.clone();
    let action_mcp = on_action.clone();

    div()
        .id("settings-modal-backdrop")
        .absolute()
        .inset_0()
        .bg(hsla(224.0 / 360.0, 0.25, 0.04, 0.62))
        .flex()
        .items_center()
        .justify_center()
        .p(px(20.0))
        .on_click(move |_ev, window, cx| close_backdrop(window, cx))
        .child(
            div()
                .id("settings-modal-card")
                .w(px(580.0))
                .rounded(px(18.0))
                .bg(theme.floating_card_bg)
                .border_1()
                .border_color(theme.border_strong)
                .p(px(18.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .on_click(|_ev, _window, cx| {
                    cx.stop_propagation();
                })
                // Modal Header
                .child(
                    div()
                        .pb(px(4.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .w(px(30.0))
                                        .h(px(30.0))
                                        .rounded(px(9.0))
                                        .bg(theme.accent_soft)
                                        .border_1()
                                        .border_color(theme.row_selected_border)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(14.0))
                                        .text_color(theme.accent)
                                        .child("⚙"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.0))
                                        .child(
                                            div()
                                                .text_size(px(15.0))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(theme.text_primary)
                                                .child("偏好设置"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .child("Coolview v0.1.0 · 变更实时生效并自动持久化至 XDG 配置"),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(5.0))
                                        .bg(theme.pill_track_bg)
                                        .text_size(px(10.0))
                                        .text_color(theme.text_muted)
                                        .child("ESC 关闭"),
                                )
                                .child(
                                    div()
                                        .id("settings-modal-close")
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .rounded(px(7.0))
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
                // 1. Sampling Interval
                .child(
                    div()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(theme.surface_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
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
                                        .child("采样刷新周期"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child("控制内核遥测与进程快照采集周期；高频适合瞬态抓包，低频更省电"),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(2.0))
                                .p(px(3.0))
                                .rounded(px(9.0))
                                .bg(theme.pill_track_bg)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .children(interval_options.into_iter().enumerate().map(
                                    |(idx, (ms, label))| {
                                        let active = current_interval == ms;
                                        let action_cb = on_action.clone();
                                        div()
                                            .id(("settings-interval-pill", idx))
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(px(6.0))
                                            .cursor_pointer()
                                            .text_size(px(11.0))
                                            .font_weight(if active {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .bg(if active {
                                                theme.pill_active_bg
                                            } else {
                                                hsla(0.0, 0.0, 0.0, 0.0)
                                            })
                                            .border_1()
                                            .border_color(if active {
                                                theme.row_selected_border
                                            } else {
                                                hsla(0.0, 0.0, 0.0, 0.0)
                                            })
                                            .text_color(if active {
                                                theme.accent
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
                                            .child(label)
                                    },
                                )),
                        ),
                )
                // 2. Adaptive 120Hz High-Refresh
                .child(
                    div()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(theme.surface_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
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
                                        .child("自适应 120Hz 高刷曲线"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child("在性能页且接入交流电源时启用子帧平滑平移，电池供电或失焦时自动降频省电"),
                                ),
                        )
                        .child(render_toggle_switch(
                            "settings-toggle-high-refresh",
                            adaptive_high_refresh,
                            theme,
                            move |window, cx| {
                                action_high_refresh(
                                    SettingsAction::AdaptiveHighRefresh(!adaptive_high_refresh),
                                    window,
                                    cx,
                                );
                            },
                        )),
                )
                // 3. Appearance (Dark / Light)
                .child(
                    div()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(theme.surface_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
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
                                        .child("深色 / 浅色外观"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child("在空间毛玻璃暗夜主题与高对比明亮主题间即时切换"),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(2.0))
                                .p(px(3.0))
                                .rounded(px(9.0))
                                .bg(theme.pill_track_bg)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .children(appearance_options.into_iter().enumerate().map(
                                    |(idx, (is_dark_opt, label))| {
                                        let active = dark_mode == is_dark_opt;
                                        let action_cb = on_action.clone();
                                        div()
                                            .id(("settings-theme-pill", idx))
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(px(6.0))
                                            .cursor_pointer()
                                            .text_size(px(11.0))
                                            .font_weight(if active {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .bg(if active {
                                                theme.pill_active_bg
                                            } else {
                                                hsla(0.0, 0.0, 0.0, 0.0)
                                            })
                                            .border_1()
                                            .border_color(if active {
                                                theme.row_selected_border
                                            } else {
                                                hsla(0.0, 0.0, 0.0, 0.0)
                                            })
                                            .text_color(if active {
                                                theme.accent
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
                                            .child(label)
                                    },
                                )),
                        ),
                )
                // 4. Close to Tray + StatusNotifierWatcher Protection Note
                .child(
                    div()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(theme.surface_bg)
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
                                                .child("关闭按钮最小化到托盘"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .child("点击右上角关闭按钮时隐藏至系统托盘并保持后台历史曲线采样"),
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
                                .rounded(px(8.0))
                                .bg(tray_note_bg)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .text_size(px(11.0))
                                .text_color(tray_note_fg)
                                .child(tray_note_text),
                        ),
                )
                // 5. AI Diagnostics Interface (Read-Only MCP Server)
                .child(
                    div()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(theme.surface_bg)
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
                                                        .child("AI 诊断接口 (Read-Only MCP Server)"),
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
                                                        .child("只读隔离"),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .child("供 Claude / Cursor 等 AI 助手通过 stdio 只读查询系统遥测、进程与端口占用"),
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
                                .rounded(px(9.0))
                                .bg(theme.input_bg)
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
                                        .text_size(px(10.0))
                                        .text_color(theme.text_muted)
                                        .child("Claude / Cursor MCP 配置片段 (mcpServers.coolview)")
                                        .child(
                                            div()
                                                .text_color(if mcp_enabled {
                                                    theme.status_healthy
                                                } else {
                                                    theme.text_muted
                                                })
                                                .child(if mcp_enabled {
                                                    "● stdio 接口已就绪"
                                                } else {
                                                    "○ 接口已关闭"
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .text_size(px(11.0))
                                        .text_color(if mcp_enabled {
                                            theme.text_primary
                                        } else {
                                            theme.text_muted
                                        })
                                        .child(r#"{ "command": "coolview", "args": ["--mcp"] }"#),
                                ),
                        ),
                ),
        )
}
