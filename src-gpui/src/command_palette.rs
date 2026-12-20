use std::time::Duration;

use coolview_app::{ActivePage, AppLanguage};
use coolview_core::{NetworkSocketEntry, SocketProtocol};
use gpui_kit::{
    Animation, AnimationExt, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled,
    assets::IconName,
    component::input::{Input, InputState},
    div, px,
};

use crate::i18n::t;
use crate::theme::{SHAPE_SHEET, SHAPE_SM, SHAPE_XS, TYPE_MICRO, ThemePalette, mono_font_family};
use crate::widgets::anim::cubic_ease_out;
use crate::widgets::macos_chrome::empty_state_card;

/// Open `127.0.0.1:<port>` in the user's default browser without blocking the UI thread.
pub fn open_local_port_in_browser(port: u16) {
    let target = format!("{}://127.0.0.1:{port}", "http");
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(&target).spawn();
    #[cfg(not(target_os = "macos"))]
    let _ = std::process::Command::new("xdg-open").arg(&target).spawn();
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteCommand {
    Navigate(ActivePage),
    OpenThirdPartyUpdates,
    OpenTrackGitHubModal,
    OpenProfileSnapshot,
    OpenDiskRadar,
    OpenCleaner,
    OpenBootTiming,
    OpenContainers,
    ToggleFreeze,
    FilterContainers,
    JumpPortDiagnostics,
    KillListeningPort {
        pid: u32,
        port: u16,
        process_name: String,
    },
    OpenListeningPortInBrowser {
        port: u16,
    },
    ToggleTheme,
    CheckForUpdates,
    OpenSettings,
}

#[derive(Debug, Clone)]
pub struct PaletteActionItem {
    pub id: &'static str,
    pub icon: IconName,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub shortcut: &'static str,
    pub command: PaletteCommand,
}

#[derive(Debug, Clone)]
pub struct PaletteEntry {
    pub id: SharedString,
    pub icon: IconName,
    pub title: SharedString,
    pub subtitle: SharedString,
    pub shortcut: SharedString,
    pub command: PaletteCommand,
}

pub fn default_palette_items(lang: AppLanguage) -> Vec<PaletteActionItem> {
    vec![
        PaletteActionItem {
            id: "cmd-nav-processes",
            icon: IconName::Layers,
            title: t(lang, "跳转到：进程矩阵", "Go to: Processes"),
            subtitle: t(
                lang,
                "查看应用归组、进程树与右侧光幕工作室",
                "Inspect app groups, process tree, and Process X-Ray",
            ),
            shortcut: "1",
            command: PaletteCommand::Navigate(ActivePage::Processes),
        },
        PaletteActionItem {
            id: "cmd-nav-performance",
            icon: IconName::Activity,
            title: t(lang, "跳转到：硬件透视", "Go to: Hardware Lens"),
            subtitle: t(
                lang,
                "查看实时示波器、多核热力矩阵与时间机器回溯",
                "View live oscilloscopes, per-core matrix, and Time-Machine scrub",
            ),
            shortcut: "2",
            command: PaletteCommand::Navigate(ActivePage::Performance),
        },
        PaletteActionItem {
            id: "cmd-nav-system-info",
            icon: IconName::Cpu,
            title: t(lang, "跳转到：整机与温控", "Go to: System & Thermals"),
            subtitle: t(
                lang,
                "查看整机软硬件全景档案（CPU / 主板 / 内存 / GPU / 存储 / 网卡）",
                "Inspect full hardware & firmware inventory",
            ),
            shortcut: "3",
            command: PaletteCommand::Navigate(ActivePage::SystemInfo),
        },
        PaletteActionItem {
            id: "cmd-nav-apps",
            icon: IconName::Package,
            title: t(lang, "跳转到：应用中心", "Go to: App Center"),
            subtitle: t(
                lang,
                "应用商店一键安装、开发环境配置与已安装应用卸载",
                "App store, dev environment setup, and installed app manager",
            ),
            shortcut: "4",
            command: PaletteCommand::Navigate(ActivePage::Apps),
        },
        PaletteActionItem {
            id: "cmd-nav-services",
            icon: IconName::ServerCog,
            title: t(lang, "跳转到：系统服务", "Go to: Services"),
            subtitle: t(
                lang,
                "管理 systemd 系统/用户服务与 XDG 开机自启",
                "Manage systemd units and XDG autostart entries",
            ),
            shortcut: "5",
            command: PaletteCommand::Navigate(ActivePage::Services),
        },
        PaletteActionItem {
            id: "cmd-nav-diagnostics",
            icon: IconName::Network,
            title: t(lang, "跳转到：连接与诊断", "Go to: Diagnostics"),
            subtitle: t(
                lang,
                "Netlink 活跃端口反查与文件句柄占用定位",
                "Inspect active sockets, ports, and file lock holders",
            ),
            shortcut: "6",
            command: PaletteCommand::Navigate(ActivePage::Diagnostics),
        },
        PaletteActionItem {
            id: "cmd-third-party-updates",
            icon: IconName::ArrowUp,
            title: t(
                lang,
                "打开：第三方软件更新中心",
                "Open: Third-Party Updates",
            ),
            subtitle: t(
                lang,
                "扫描并一键更新 GitHub Release / AppImage / 本地工具链",
                "Scan and update GitHub Releases, AppImages, and local toolchains",
            ),
            shortcut: "U",
            command: PaletteCommand::OpenThirdPartyUpdates,
        },
        PaletteActionItem {
            id: "cmd-track-github-repo",
            icon: IconName::Plus,
            title: t(lang, "追踪新的 GitHub 仓库", "Track New GitHub Repository"),
            subtitle: t(
                lang,
                "在应用中心绑定 owner/repo 以便自动追踪新版本",
                "Bind an owner/repo to track releases automatically",
            ),
            shortcut: "G",
            command: PaletteCommand::OpenTrackGitHubModal,
        },
        PaletteActionItem {
            id: "cmd-disk-radar",
            icon: IconName::HardDrive,
            title: t(lang, "打开：磁盘空间雷达", "Open: Disk Space Radar"),
            subtitle: t(
                lang,
                "跳转到连接与诊断并扫描目录占用热点",
                "Jump to Diagnostics and scan directory disk usage",
            ),
            shortcut: "D",
            command: PaletteCommand::OpenDiskRadar,
        },
        PaletteActionItem {
            id: "cmd-boot-timing",
            icon: IconName::Clock,
            title: t(lang, "打开：开机耗时分析", "Open: Boot Timing Analysis"),
            subtitle: t(
                lang,
                "跳转到系统服务查看 systemd-analyze 启动阶段耗时",
                "Jump to Services to inspect systemd-analyze boot timing",
            ),
            shortcut: "B",
            command: PaletteCommand::OpenBootTiming,
        },
        PaletteActionItem {
            id: "cmd-toggle-freeze",
            icon: IconName::Pause,
            title: t(
                lang,
                "切换 LIVE / FROZEN 排序冻结",
                "Toggle LIVE / FROZEN Sort Lock",
            ),
            subtitle: t(
                lang,
                "锁定进程行顺序防止高频刷新误点击",
                "Freeze process row order while metrics keep updating",
            ),
            shortcut: "Space",
            command: PaletteCommand::ToggleFreeze,
        },
        PaletteActionItem {
            id: "cmd-filter-containers",
            icon: IconName::Box,
            title: t(
                lang,
                "仅筛选 Flatpak 与容器进程",
                "Filter Flatpak & Container Processes",
            ),
            subtitle: t(
                lang,
                "穿透 cgroup v2 聚焦 Flatpak / Snap / Docker / Podman",
                "Focus on cgroup v2 sandboxed & container workloads",
            ),
            shortcut: "F",
            command: PaletteCommand::FilterContainers,
        },
        PaletteActionItem {
            id: "cmd-port-diagnostics",
            icon: IconName::Search,
            title: t(
                lang,
                "端口反查诊断 (:port)",
                "Port Lookup Diagnostics (:port)",
            ),
            subtitle: t(
                lang,
                "跳转到连接与诊断页面按端口检索监听进程",
                "Jump to Diagnostics to inspect listening ports",
            ),
            shortcut: ":",
            command: PaletteCommand::JumpPortDiagnostics,
        },
        PaletteActionItem {
            id: "cmd-toggle-theme",
            icon: IconName::Sun,
            title: t(lang, "切换深色 / 浅色外观主题", "Toggle Dark / Light Theme"),
            subtitle: t(
                lang,
                "在通透暗夜与明亮空间主题间即时切换",
                "Switch immediately between dark and light macOS 27 palettes",
            ),
            shortcut: "T",
            command: PaletteCommand::ToggleTheme,
        },
        PaletteActionItem {
            id: "cmd-check-updates",
            icon: IconName::CircleArrowUp,
            title: t(
                lang,
                "检查软件更新 (Stable / Preview 双通道)",
                "Check for Updates (Stable / Preview)",
            ),
            subtitle: t(
                lang,
                "查询 GitHub Releases 最新版本并支持 SHA-256 校验一键热更",
                "Query GitHub Releases with SHA-256 verified atomic updates",
            ),
            shortcut: "U",
            command: PaletteCommand::CheckForUpdates,
        },
        PaletteActionItem {
            id: "cmd-open-settings",
            icon: IconName::Settings,
            title: t(
                lang,
                "打开偏好设置 (语言 / 采样率 / 渲染帧率)",
                "Open Settings (Language / Refresh / Updates)",
            ),
            subtitle: t(
                lang,
                "配置显示语言、刷新周期、外观主题、托盘保护与 AI MCP 接口",
                "Configure language, sampling cadence, theme, tray, and MCP",
            ),
            shortcut: "Ctrl+,",
            command: PaletteCommand::OpenSettings,
        },
        PaletteActionItem {
            id: "cmd-open-profile-snapshot",
            icon: IconName::Download,
            title: t(
                lang,
                "整机装机配置快照 (导出 / 导入一键复原)",
                "Machine Profile Snapshot (Export / Restore)",
            ),
            subtitle: t(
                lang,
                "导出 coolview-profile.toml 或在新机器跨发行版一键复原应用与启动器微调",
                "Export coolview-profile.toml or restore apps & launcher tweaks across distros",
            ),
            shortcut: "P",
            command: PaletteCommand::OpenProfileSnapshot,
        },
        PaletteActionItem {
            id: "cmd-open-containers",
            icon: IconName::Layers,
            title: t(
                lang,
                "打开：轻量容器面板 (Docker / Podman / Distrobox)",
                "Open: Containers (Docker / Podman / Distrobox)",
            ),
            subtitle: t(
                lang,
                "一键启停容器、查看日志、进入终端并回收悬空镜像与构建缓存",
                "Start/stop containers, inspect logs, open shell, and prune dangling cache",
            ),
            shortcut: "D",
            command: PaletteCommand::OpenContainers,
        },
        PaletteActionItem {
            id: "cmd-open-cleaner",
            icon: IconName::Delete,
            title: t(lang, "打开：系统清理与缓存回收", "Open: System Cleaner"),
            subtitle: t(
                lang,
                "扫描包管理缓存、构建产物、日志与容器悬空缓存",
                "Scan package caches, build artifacts, logs, and container caches",
            ),
            shortcut: "C",
            command: PaletteCommand::OpenCleaner,
        },
    ]
}

/// Builds static + live dynamic command palette entries (e.g. `:3000` listening port actions).
pub fn build_palette_items(
    query: &str,
    sockets: &[NetworkSocketEntry],
    lang: AppLanguage,
) -> Vec<PaletteEntry> {
    let q = query.trim().to_lowercase();
    let mut items: Vec<PaletteEntry> = Vec::new();

    let port_needle = q.strip_prefix(':').unwrap_or(&q);
    let wants_ports = !q.is_empty()
        && (q.starts_with(':')
            || port_needle.chars().all(|c| c.is_ascii_digit())
            || q.contains("port")
            || q.contains("端口")
            || q.contains("kill")
            || q.contains("释放"));
    if wants_ports {
        let mut seen = std::collections::HashSet::new();
        for sock in sockets {
            if !sock.state.eq_ignore_ascii_case("LISTEN") || sock.local_port == 0 {
                continue;
            }
            let Some(pid) = sock.pid else {
                continue;
            };
            let port_str = sock.local_port.to_string();
            let proc_name = sock
                .process_name
                .clone()
                .unwrap_or_else(|| format!("PID {pid}"));
            let matches_port = port_needle.is_empty()
                || port_str.contains(port_needle)
                || proc_name.to_lowercase().contains(port_needle)
                || q.contains("port")
                || q.contains("端口");
            if !matches_port || !seen.insert((sock.local_port, pid)) {
                continue;
            }
            let exposed = matches!(sock.local_addr.as_str(), "0.0.0.0" | "::" | "*" | "[::]");
            let scope_tag = if exposed {
                t(lang, " · 对外暴露", " · LAN Exposed")
            } else {
                ""
            };
            items.push(PaletteEntry {
                id: SharedString::from(format!("cmd-kill-port-{}-{pid}", sock.local_port)),
                icon: IconName::X,
                title: SharedString::from(format!(
                    "{} :{} ({proc_name})",
                    t(lang, "释放端口", "Release Port"),
                    sock.local_port
                )),
                subtitle: SharedString::from(format!(
                    "PID {pid} · {}:{}{scope_tag}",
                    sock.local_addr, sock.local_port
                )),
                shortcut: "KILL".into(),
                command: PaletteCommand::KillListeningPort {
                    pid,
                    port: sock.local_port,
                    process_name: proc_name.clone(),
                },
            });
            if matches!(sock.protocol, SocketProtocol::Tcp | SocketProtocol::Tcp6) {
                items.push(PaletteEntry {
                    id: SharedString::from(format!("cmd-open-port-{}-{pid}", sock.local_port)),
                    icon: IconName::ExternalLink,
                    title: SharedString::from(format!(
                        "{} :{} ({proc_name})",
                        t(lang, "浏览器打开", "Open in Browser"),
                        sock.local_port
                    )),
                    subtitle: SharedString::from(format!("127.0.0.1:{}", sock.local_port)),
                    shortcut: "OPEN".into(),
                    command: PaletteCommand::OpenListeningPortInBrowser {
                        port: sock.local_port,
                    },
                });
            }
            if items.len() >= 8 {
                break;
            }
        }
    }

    items.extend(
        default_palette_items(lang)
            .into_iter()
            .filter(|item| {
                q.is_empty()
                    || item.title.to_lowercase().contains(&q)
                    || item.subtitle.to_lowercase().contains(&q)
            })
            .map(|item| PaletteEntry {
                id: SharedString::from(item.id),
                icon: item.icon,
                title: SharedString::from(item.title),
                subtitle: SharedString::from(item.subtitle),
                shortcut: SharedString::from(item.shortcut),
                command: item.command,
            }),
    );
    items
}

/// Renders the Ctrl+K Command Palette floating dialog overlay with dynamic viewport clamping.
#[allow(clippy::too_many_arguments)]
pub fn render_command_palette<FClose, FSelect>(
    query: &str,
    sockets: &[NetworkSocketEntry],
    palette_input: &Entity<InputState>,
    lang: AppLanguage,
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
    let items = build_palette_items(query, sockets, lang);

    let modal_w = (viewport_w - 48.0).clamp(380.0, 560.0);
    let modal_max_h = (viewport_h - 96.0).max(280.0);
    let top_pad = (viewport_h * 0.12).clamp(28.0, 88.0);
    let accent_focus_border = theme.focus_ring;
    let is_empty = items.is_empty();

    let render_kbd = |label: SharedString, bg: gpui_kit::Hsla| {
        div()
            .flex_shrink_0()
            .h(px(20.0))
            .min_w(px(20.0))
            .px(px(5.5))
            .rounded(px(SHAPE_XS))
            .bg(bg)
            .border_1()
            .border_color(theme.glass_outer_edge)
            .flex()
            .items_center()
            .justify_center()
            .font_family(mono_font_family())
            .text_size(px(10.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text_secondary)
            .child(label)
    };

    let render_icon_kbd = |icon: IconName, bg: gpui_kit::Hsla| {
        div()
            .flex_shrink_0()
            .w(px(20.0))
            .h(px(20.0))
            .rounded(px(SHAPE_XS))
            .bg(bg)
            .border_1()
            .border_color(theme.glass_outer_edge)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(11.0))
            .text_color(theme.text_secondary)
            .child(icon)
    };

    div()
        .id("command-palette-backdrop")
        .absolute()
        .inset_0()
        .bg(theme.scrim)
        .flex()
        .items_start()
        .justify_center()
        .pt(px(top_pad))
        .on_click(move |_ev, window, cx| on_close(window, cx))
        .child(
            div()
                .id("command-palette-card")
                .relative()
                .overflow_hidden()
                .w(px(modal_w))
                .max_h(px(modal_max_h))
                .rounded(px(SHAPE_SHEET))
                .bg(theme.glass_sidebar_bg)
                .border_1()
                .border_color(theme.glass_outer_edge)
                .shadow_xl()
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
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
                // Header / Search preview bar (macOS 27 concentric input)
                .child(
                    div()
                        .flex_shrink_0()
                        .h(px(36.0))
                        .px(px(11.0))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.stage_bg)
                        .border_1()
                        .border_color(accent_focus_border)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(14.5))
                                .text_color(theme.accent)
                                .child(IconName::Search),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(palette_input).appearance(false)),
                        )
                        .child(render_kbd("ESC".into(), theme.surface_container)),
                )
                // Scrollable Command list
                .child(
                    div()
                        .id("command-palette-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .pb(px(if is_empty { 0.0 } else { 2.0 }))
                        .flex()
                        .flex_col()
                        .gap(px(2.5))
                        .children(is_empty.then(|| {
                            empty_state_card(
                                IconName::Search,
                                t(lang, "未找到匹配指令", "No matching commands"),
                                t(
                                    lang,
                                    "尝试输入页面名、命令关键词或 :端口",
                                    "Try a page name, command keyword, or :port",
                                ),
                                theme,
                            )
                            .id("command-palette-empty")
                        }))
                        .children((!is_empty && query.trim().is_empty()).then(|| {
                            div()
                                .px(px(10.0))
                                .pt(px(2.0))
                                .pb(px(3.0))
                                .text_size(px(TYPE_MICRO))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_muted)
                                .child(t(
                                    lang,
                                    "页面导航 · 快捷深链 · 全局操作",
                                    "NAVIGATION · DEEP LINKS · ACTIONS",
                                ))
                        }))
                        .children(items.into_iter().enumerate().map(|(idx, item)| {
                            let is_primary_match = idx == 0;
                            let cmd = item.command.clone();
                            let on_select = on_select.clone();
                            let hover_bg = if theme.is_dark {
                                theme.surface_highest
                            } else {
                                theme.surface_container
                            };
                            let hover_border = theme.border_subtle;
                            let badge_hover_bg =
                                theme
                                    .accent
                                    .opacity(if theme.is_dark { 0.18 } else { 0.12 });
                            let badge_hover_fg = theme.accent;
                            let badge_hover_border = accent_focus_border;
                            let accent = theme.accent;
                            let transparent = theme.transparent;
                            let row_id = item.id.clone();
                            div()
                                .id(row_id.clone())
                                .group(row_id.clone())
                                .relative()
                                .pl(px(13.0))
                                .pr(px(10.0))
                                .py(px(7.5))
                                .rounded(px(SHAPE_SM))
                                .bg(if is_primary_match {
                                    theme.row_selected
                                } else {
                                    transparent
                                })
                                .border_1()
                                .border_color(if is_primary_match {
                                    theme.glass_outer_edge
                                } else {
                                    transparent
                                })
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(9.0))
                                .on_click(move |_ev, window, cx| {
                                    on_select(cmd.clone(), window, cx);
                                })
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(4.0))
                                        .top(px(8.0))
                                        .bottom(px(8.0))
                                        .w(px(2.5))
                                        .rounded_full()
                                        .bg(if is_primary_match {
                                            accent
                                        } else {
                                            transparent
                                        })
                                        .group_hover(row_id.clone(), move |s| s.bg(accent)),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .rounded(px(SHAPE_SM))
                                        .bg(if is_primary_match {
                                            badge_hover_bg
                                        } else {
                                            theme.surface_container
                                        })
                                        .border_1()
                                        .border_color(if is_primary_match {
                                            accent_focus_border
                                        } else {
                                            theme.border_subtle
                                        })
                                        .group_hover(row_id, move |s| {
                                            s.bg(badge_hover_bg)
                                                .border_color(badge_hover_border)
                                                .text_color(badge_hover_fg)
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(14.0))
                                        .text_color(theme.accent)
                                        .child(item.icon),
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
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_primary)
                                                .truncate()
                                                .child(item.title),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(if is_primary_match {
                                                    theme.text_secondary
                                                } else {
                                                    theme.text_muted
                                                })
                                                .truncate()
                                                .child(item.subtitle),
                                        ),
                                )
                                .child(render_kbd(item.shortcut, theme.surface_container))
                        })),
                )
                // Subtle bottom keyboard-hint footer bar
                .child(
                    div()
                        .flex_shrink_0()
                        .pt(px(9.0))
                        .border_t_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(12.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(render_icon_kbd(
                                            IconName::ChevronUp,
                                            theme.surface_container,
                                        ))
                                        .child(render_icon_kbd(
                                            IconName::ChevronDown,
                                            theme.surface_container,
                                        ))
                                        .child(
                                            div().pl(px(1.0)).child(t(lang, "切换", "Navigate")),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(render_kbd("Enter".into(), theme.surface_container))
                                        .child(t(lang, "执行", "Select")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(render_kbd("ESC".into(), theme.surface_container))
                                        .child(t(lang, "关闭", "Close")),
                                ),
                        )
                        .child(render_kbd("Ctrl K".into(), theme.surface_container)),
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
