use std::time::Duration;

use coolview_app::ActivePage;
use gpui_kit::{
    Animation, AnimationExt, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};

use crate::theme::ThemePalette;
use crate::widgets::anim::cubic_ease_out;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteCommand {
    Navigate(ActivePage),
    ToggleFreeze,
    FilterContainers,
    JumpPortDiagnostics,
    ToggleTheme,
    CheckForUpdates,
    OpenSettings,
}

#[derive(Debug, Clone)]
pub struct PaletteActionItem {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub shortcut: &'static str,
    pub command: PaletteCommand,
}

pub fn default_palette_items() -> Vec<PaletteActionItem> {
    vec![
        PaletteActionItem {
            id: "cmd-nav-processes",
            title: "跳转到：应用与进程",
            subtitle: "查看应用归组、进程树与悬浮检视卡",
            shortcut: "1",
            command: PaletteCommand::Navigate(ActivePage::Processes),
        },
        PaletteActionItem {
            id: "cmd-nav-performance",
            title: "跳转到：性能与时间轴",
            subtitle: "查看自适应高刷曲线、多核负载与时间机器回溯",
            shortcut: "2",
            command: PaletteCommand::Navigate(ActivePage::Performance),
        },
        PaletteActionItem {
            id: "cmd-nav-services",
            title: "跳转到：服务与容器",
            subtitle: "管理 systemd 系统/用户服务与 XDG 开机自启",
            shortcut: "3",
            command: PaletteCommand::Navigate(ActivePage::Services),
        },
        PaletteActionItem {
            id: "cmd-nav-diagnostics",
            title: "跳转到：网络与文件锁",
            subtitle: "Netlink 活跃端口反查与文件句柄占用定位",
            shortcut: "4",
            command: PaletteCommand::Navigate(ActivePage::Diagnostics),
        },
        PaletteActionItem {
            id: "cmd-toggle-freeze",
            title: "切换 LIVE / FROZEN 排序冻结",
            subtitle: "锁定进程行顺序防止高频刷新误点击",
            shortcut: "Space",
            command: PaletteCommand::ToggleFreeze,
        },
        PaletteActionItem {
            id: "cmd-filter-containers",
            title: "仅筛选 Flatpak 与容器进程",
            subtitle: "穿透 cgroup v2 聚焦 Flatpak / Snap / Docker / Podman",
            shortcut: "F",
            command: PaletteCommand::FilterContainers,
        },
        PaletteActionItem {
            id: "cmd-port-diagnostics",
            title: "端口反查诊断 (:port)",
            subtitle: "跳转到网络与文件锁页面按端口检索监听进程",
            shortcut: ":",
            command: PaletteCommand::JumpPortDiagnostics,
        },
        PaletteActionItem {
            id: "cmd-toggle-theme",
            title: "切换深色 / 浅色外观主题",
            subtitle: "在通透暗夜与明亮空间主题间即时切换",
            shortcut: "T",
            command: PaletteCommand::ToggleTheme,
        },
        PaletteActionItem {
            id: "cmd-check-updates",
            title: "检查软件更新 (Stable / Preview 双通道)",
            subtitle: "查询 GitHub Releases 最新版本并支持 SHA-256 校验一键热更",
            shortcut: "U",
            command: PaletteCommand::CheckForUpdates,
        },
        PaletteActionItem {
            id: "cmd-open-settings",
            title: "打开偏好设置 (采样率 / 省电高刷 / MCP 配置)",
            subtitle: "配置刷新周期、自适应 120Hz 高刷、外观主题、托盘保护与 AI MCP 接口",
            shortcut: "Ctrl+,",
            command: PaletteCommand::OpenSettings,
        },
    ]
}

/// Renders the Ctrl+K Command Palette floating glass overlay.
pub fn render_command_palette<FClose, FSelect>(
    query: &str,
    theme: &ThemePalette,
    on_close: FClose,
    on_select: FSelect,
) -> impl IntoElement
where
    FClose: Fn(&mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
    FSelect: Fn(PaletteCommand, &mut gpui_kit::Window, &mut gpui_kit::App) + Clone + 'static,
{
    let q = query.trim().to_lowercase();
    let items: Vec<PaletteActionItem> = default_palette_items()
        .into_iter()
        .filter(|item| {
            q.is_empty()
                || item.title.to_lowercase().contains(&q)
                || item.subtitle.to_lowercase().contains(&q)
        })
        .collect();

    let prompt_text = if query.is_empty() {
        "输入命令、页面名称或端口号（如 :5432）…".to_string()
    } else {
        query.to_string()
    };

    div()
        .id("command-palette-backdrop")
        .absolute()
        .inset_0()
        .bg(gpui_kit::hsla(224.0 / 360.0, 0.25, 0.04, 0.58))
        .flex()
        .items_start()
        .justify_center()
        .pt(px(88.0))
        .on_click(move |_ev, window, cx| on_close(window, cx))
        .child(
            div()
                .id("command-palette-card")
                .relative()
                .w(px(540.0))
                .rounded(px(16.0))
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
                // Header / Search preview bar
                .child(
                    div()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(10.0))
                        .bg(theme.input_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(if query.is_empty() {
                                    theme.text_muted
                                } else {
                                    theme.text_primary
                                })
                                .child(SharedString::from(prompt_text)),
                        )
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .bg(theme.pill_track_bg)
                                .text_size(px(10.0))
                                .text_color(theme.text_muted)
                                .child("ESC 关闭"),
                        ),
                )
                // Command list
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .children(items.into_iter().map(|item| {
                            let cmd = item.command.clone();
                            let on_select = on_select.clone();
                            let hover_bg = theme.row_hover;
                            div()
                                .id(item.id)
                                .px(px(12.0))
                                .py(px(9.0))
                                .rounded(px(9.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .on_click(move |_ev, window, cx| {
                                    on_select(cmd.clone(), window, cx);
                                })
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.text_primary)
                                                .child(item.title),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .child(item.subtitle),
                                        ),
                                )
                                .child(
                                    div()
                                        .px(px(7.0))
                                        .py(px(2.0))
                                        .rounded(px(5.0))
                                        .bg(theme.pill_track_bg)
                                        .text_size(px(10.0))
                                        .text_color(theme.text_secondary)
                                        .child(item.shortcut),
                                )
                        })),
                )
                .with_animation(
                    "command-palette-entrance",
                    Animation::new(Duration::from_millis(140)).with_easing(cubic_ease_out),
                    |card, delta| {
                        card.opacity((0.18 + 0.82 * delta).clamp(0.0, 1.0))
                            .top(px((1.0 - delta) * -6.0))
                    },
                ),
        )
}
