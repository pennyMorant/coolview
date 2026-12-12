use std::time::Duration;

use coolview_app::ActivePage;
use gpui_kit::{
    Animation, AnimationExt, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};

use crate::theme::{SHAPE_MD, SHAPE_XL, SHAPE_XS, ThemePalette};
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
            id: "cmd-nav-system-info",
            title: "切换到系统概览",
            subtitle: "查看整机软硬件全景档案（CPU / 主板 / 内存 / GPU / 存储 / 网卡）",
            shortcut: "5",
            command: PaletteCommand::Navigate(ActivePage::SystemInfo),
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

/// Renders the Ctrl+K Command Palette MD3 dialog overlay with dynamic viewport clamping.
pub fn render_command_palette<FClose, FSelect>(
    query: &str,
    viewport_w: f32,
    viewport_h: f32,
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

    let modal_w = (viewport_w - 48.0).clamp(380.0, 560.0);
    let modal_max_h = (viewport_h - 96.0).max(280.0);
    let top_pad = (viewport_h * 0.12).clamp(28.0, 88.0);

    div()
        .id("command-palette-backdrop")
        .absolute()
        .inset_0()
        .bg(gpui_kit::hsla(0.0, 0.0, 0.0, 0.52))
        .flex()
        .items_start()
        .justify_center()
        .pt(px(top_pad))
        .on_click(move |_ev, window, cx| on_close(window, cx))
        .child(
            div()
                .id("command-palette-card")
                .relative()
                .w(px(modal_w))
                .max_h(px(modal_max_h))
                .rounded(px(SHAPE_XL))
                .bg(theme.surface_high)
                .border_1()
                .border_color(theme.border_subtle)
                .shadow_lg()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .on_click(|_ev, _window, cx| {
                    cx.stop_propagation();
                })
                // Header / Search preview bar (MD3 Full pill)
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded_full()
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(13.0))
                                .text_color(if query.is_empty() {
                                    theme.text_muted
                                } else {
                                    theme.text_primary
                                })
                                .truncate()
                                .child(SharedString::from(prompt_text)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(SHAPE_XS))
                                .bg(theme.surface_low)
                                .text_size(px(10.0))
                                .text_color(theme.text_muted)
                                .child("ESC"),
                        ),
                )
                // Scrollable Command list
                .child(
                    div()
                        .id("command-palette-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .children(items.into_iter().map(|item| {
                            let cmd = item.command.clone();
                            let on_select = on_select.clone();
                            let hover_bg = theme.surface_highest;
                            div()
                                .id(item.id)
                                .px(px(12.0))
                                .py(px(9.0))
                                .rounded(px(SHAPE_MD))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .on_click(move |_ev, window, cx| {
                                    on_select(cmd.clone(), window, cx);
                                })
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
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.text_primary)
                                                .truncate()
                                                .child(item.title),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .truncate()
                                                .child(item.subtitle),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(7.0))
                                        .py(px(2.0))
                                        .rounded(px(SHAPE_XS))
                                        .bg(theme.surface_container)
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
