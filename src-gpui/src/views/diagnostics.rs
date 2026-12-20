use std::collections::HashSet;
use std::path::{Path, PathBuf};

use coolview_app::{
    AppLanguage, CleanupCategory, CleanupRisk, CleanupRuleScan, CleanupRunSummary,
    DiskRadarRootOption, DiskRadarScan, find_node_by_path, list_radar_roots,
};
use coolview_core::model::{FileLockMatch, NetworkSocketEntry, PsiMetrics, SocketProtocol};
use coolview_view_logic::{format_bytes, format_pct};
use gpui_kit::{
    ClipboardItem, Context, ExternalPaths, FontWeight, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    assets::IconName,
    component::tab::{Tab, TabBar},
    div, px, relative,
};

use crate::i18n::t;
use crate::state::TelemetryEntity;
use crate::theme::{
    SHAPE_LG, SHAPE_MD, SHAPE_SM, SHAPE_XS, ThemePalette, UiDensity, mono_font_family,
};
use crate::widgets::macos_chrome::{
    animated_sidebar_slot, content_stage_sheet, floating_glass_sidebar, sidebar_nav_row,
    sidebar_section_title, subpage_transition,
};
use crate::widgets::micro_bar::full_width_bar;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiagnosticsTab {
    Sockets,
    FileLocks,
    Cleaner,
    DiskRadar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProtocolFilter {
    All,
    Tcp,
    Udp,
}

pub struct DiagnosticsView {
    telemetry: TelemetryEntity,
    active_tab: DiagnosticsTab,
    last_active_tab: DiagnosticsTab,
    subpage_epoch: u64,
    protocol_filter: ProtocolFilter,
    file_path_input: String,
    port_filter: String,
    cleaner_selected: HashSet<String>,
    cleaner_seeded: bool,
    cleaner_expanded_preview: HashSet<String>,
    radar_focus_path: Option<PathBuf>,
}

impl DiagnosticsView {
    pub fn new(telemetry: TelemetryEntity) -> Self {
        Self {
            telemetry,
            active_tab: DiagnosticsTab::Sockets,
            last_active_tab: DiagnosticsTab::Sockets,
            subpage_epoch: 0,
            protocol_filter: ProtocolFilter::All,
            file_path_input: "/var/log/syslog".into(),
            port_filter: String::new(),
            cleaner_selected: HashSet::new(),
            cleaner_seeded: false,
            cleaner_expanded_preview: HashSet::new(),
            radar_focus_path: None,
        }
    }

    pub fn set_port_filter(&mut self, filter: String, cx: &mut Context<Self>) {
        self.port_filter = filter;
        cx.notify();
    }

    fn render_header_badge(icon: IconName, fg: Hsla, bg: Hsla) -> impl IntoElement {
        div()
            .w(px(22.0))
            .h(px(22.0))
            .rounded(px(SHAPE_SM))
            .bg(bg)
            .border_1()
            .border_color(fg.opacity(0.20))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.5))
            .text_color(fg)
            .flex_shrink_0()
            .child(icon)
    }

    fn protocol_label(proto: SocketProtocol) -> &'static str {
        match proto {
            SocketProtocol::Tcp => "TCP",
            SocketProtocol::Tcp6 => "TCP6",
            SocketProtocol::Udp => "UDP",
            SocketProtocol::Udp6 => "UDP6",
        }
    }

    fn protocol_style(proto: SocketProtocol, theme: &ThemePalette) -> (Hsla, Hsla, Hsla) {
        let (fg, bg) = match proto {
            SocketProtocol::Tcp | SocketProtocol::Tcp6 => (theme.cpu_blue, theme.cpu_blue_fill),
            SocketProtocol::Udp | SocketProtocol::Udp6 => (theme.net_cyan, theme.net_cyan_fill),
        };
        let border = fg.opacity(if theme.is_dark { 0.18 } else { 0.15 });
        (fg, bg, border)
    }

    fn matches_protocol(proto: SocketProtocol, filter: ProtocolFilter) -> bool {
        match filter {
            ProtocolFilter::All => true,
            ProtocolFilter::Tcp => matches!(proto, SocketProtocol::Tcp | SocketProtocol::Tcp6),
            ProtocolFilter::Udp => matches!(proto, SocketProtocol::Udp | SocketProtocol::Udp6),
        }
    }

    fn render_protocol_segmented(
        &self,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let current_proto = self.protocol_filter;
        let proto_chips = [
            (ProtocolFilter::All, t(lang, "全部", "All")),
            (ProtocolFilter::Tcp, "TCP"),
            (ProtocolFilter::Udp, "UDP"),
        ];
        let selected_idx = proto_chips
            .iter()
            .position(|(pf, _)| *pf == current_proto)
            .unwrap_or(0);
        let weak = cx.entity().downgrade();

        let mut bar = TabBar::new("diag-protocol-tabs")
            .segmented()
            .flex_shrink_0()
            .h(px(30.0))
            .bg(theme.glass_cluster_bg)
            .rounded(px(SHAPE_MD))
            .border_1()
            .border_color(theme.glass_outer_edge)
            .selected_index(selected_idx)
            .on_click(move |ix, _window, cx| {
                if let Some(&(pf, _)) = proto_chips.get(*ix) {
                    let _ = weak.update(cx, |this, cx| {
                        this.protocol_filter = pf;
                        this.active_tab = DiagnosticsTab::Sockets;
                        cx.notify();
                    });
                }
            });
        if !theme.is_dark {
            bar = bar.shadow_xs();
        }

        for &(pf, label) in &proto_chips {
            let active = current_proto == pf;
            bar = bar.child(
                Tab::new().aria_label(label).child(
                    div()
                        .px(px(2.0))
                        .text_size(px(11.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .whitespace_nowrap()
                        .child(label),
                ),
            );
        }

        bar
    }

    fn render_refresh_sockets_button(
        &self,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let refresh_hover = theme.surface_high;
        let hover_border_strong = theme.border_strong;
        div()
            .id("diag-refresh-sockets")
            .h(px(28.0))
            .px(px(10.0))
            .rounded(px(SHAPE_SM))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text_primary)
            .whitespace_nowrap()
            .hover(move |s| s.bg(refresh_hover).border_color(hover_border_strong))
            .on_click(cx.listener(|this, _, _, cx| {
                this.telemetry.update(cx, |s, cx| {
                    s.refresh_sockets();
                    cx.notify();
                });
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.5))
                    .child(IconName::RefreshCw),
            )
            .child(t(lang, "刷新 Socket", "Refresh Sockets"))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_sockets_pane(
        &self,
        sockets: Vec<NetworkSocketEntry>,
        show_remote_col: bool,
        show_title: bool,
        show_refresh: bool,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = sockets.len();
        let row_hover = theme.row_hover;
        let hover_border = theme.border_subtle;
        let transparent = theme.transparent;
        let inspect_hover_bg = theme
            .accent
            .opacity(if theme.is_dark { 0.22 } else { 0.14 });
        let inspect_hover_fg = theme.accent;
        let inspect_hover_border = theme
            .accent
            .opacity(if theme.is_dark { 0.42 } else { 0.34 });
        let kill_hover_bg = theme
            .danger
            .opacity(if theme.is_dark { 0.22 } else { 0.14 });
        let kill_hover_fg = theme.danger;
        let kill_hover_border = theme
            .danger
            .opacity(if theme.is_dark { 0.42 } else { 0.34 });
        let telemetry = self.telemetry.clone();

        let header = if show_title || show_refresh {
            let mut hdr = div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0));

            if show_title {
                hdr = hdr.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(Self::render_header_badge(
                            IconName::Network,
                            theme.net_cyan,
                            theme.net_cyan_fill,
                        ))
                        .child(
                            div()
                                .text_size(px(14.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_primary)
                                .child(format!(
                                    "{} ({count})",
                                    t(lang, "活跃网络端口", "Active Network Ports")
                                )),
                        ),
                );
            }

            if show_refresh {
                hdr = hdr.child(self.render_refresh_sockets_button(lang, theme, cx));
            }

            Some(hdr)
        } else {
            None
        };

        let mut col_header = div()
            .h(px(30.0))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .px(px(13.0))
            .border_b_1()
            .border_color(theme.border_subtle)
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text_muted)
            .child(
                div()
                    .w(px(58.0))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .child(t(lang, "协议", "Proto")),
            )
            .child(div().flex_1().min_w_0().truncate().child(t(
                lang,
                "本地地址:端口",
                "Local Address:Port",
            )));

        if show_remote_col {
            col_header = col_header.child(div().flex_1().min_w_0().truncate().child(t(
                lang,
                "远端地址:端口",
                "Remote Address:Port",
            )));
        }

        col_header = col_header
            .child(
                div()
                    .w(px(116.0))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .child(t(lang, "状态", "State")),
            )
            .child(
                div()
                    .w(px(180.0))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .child(t(lang, "归属进程", "Process")),
            )
            .child(
                div()
                    .w(px(96.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .whitespace_nowrap()
                    .child(t(lang, "操作", "Actions")),
            );

        let list_el = if sockets.is_empty() {
            let mut empty = div()
                .id("sockets-scroll")
                .flex_1()
                .min_h_0()
                .rounded(px(SHAPE_MD))
                .bg(theme.surface_container)
                .border_1()
                .border_color(if theme.is_dark {
                    theme.border_subtle.opacity(0.62)
                } else {
                    theme.border_subtle
                })
                .p(px(24.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(
                    div()
                        .w(px(36.0))
                        .h(px(36.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_high)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(16.0))
                        .text_color(theme.text_muted)
                        .child(IconName::Network),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_muted)
                        .child(t(
                            lang,
                            "没有匹配的活跃网络套接字",
                            "No matching active network sockets",
                        )),
                );
            if !theme.is_dark {
                empty = empty.shadow_xs();
            }
            empty
        } else {
            div()
                .id("sockets-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pb(px(12.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(sockets.into_iter().enumerate().map(|(row_idx, sock)| {
                    let is_listen = sock.state.eq_ignore_ascii_case("LISTEN");
                    let is_established = sock.state.eq_ignore_ascii_case("ESTABLISHED");
                    let (st_fg, st_bg, st_dot, st_border) = if is_listen {
                        (
                            theme.status_healthy,
                            theme.status_healthy_bg,
                            theme.status_healthy,
                            theme
                                .status_healthy
                                .opacity(if theme.is_dark { 0.20 } else { 0.16 }),
                        )
                    } else if is_established {
                        (
                            theme.cpu_blue,
                            theme.cpu_blue_fill,
                            theme.cpu_blue,
                            theme
                                .cpu_blue
                                .opacity(if theme.is_dark { 0.20 } else { 0.16 }),
                        )
                    } else {
                        (
                            theme.text_secondary,
                            theme.surface_container,
                            theme.text_muted,
                            theme.border_subtle,
                        )
                    };
                    let (proto_fg, proto_bg, proto_border) =
                        Self::protocol_style(sock.protocol, theme);
                    let proc_name = sock
                        .process_name
                        .unwrap_or_else(|| t(lang, "未知进程", "unknown").into());
                    let pid_label = sock
                        .pid
                        .map(|p| format!("PID {p}"))
                        .unwrap_or_else(|| "-".into());

                    let mono_font = mono_font_family();
                    let mut row = div()
                        .h(px(39.0))
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(12.0))
                        .rounded(px(SHAPE_SM))
                        .border_1()
                        .border_color(transparent)
                        .hover(move |s| s.bg(row_hover).border_color(hover_border))
                        .child(
                            div()
                                .w(px(58.0))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .child(
                                    div()
                                        .w(px(48.0))
                                        .h(px(21.0))
                                        .rounded(px(SHAPE_XS))
                                        .bg(proto_bg)
                                        .border_1()
                                        .border_color(proto_border)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .font_family(mono_font)
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(proto_fg)
                                        .whitespace_nowrap()
                                        .child(Self::protocol_label(sock.protocol)),
                                ),
                        )
                        .child({
                            let is_lan_exposed = sock.state.eq_ignore_ascii_case("LISTEN")
                                && matches!(
                                    sock.local_addr.as_str(),
                                    "0.0.0.0" | "::" | "*" | "[::]"
                                );
                            let mut addr_row = div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .font_family(mono_font)
                                .text_size(px(12.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_color(theme.text_secondary)
                                        .truncate()
                                        .child(SharedString::from(sock.local_addr.clone())),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .whitespace_nowrap()
                                        .child(format!(":{}", sock.local_port)),
                                );
                            if is_lan_exposed {
                                addr_row = addr_row.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(SHAPE_XS))
                                        .bg(theme.status_warning.opacity(0.14))
                                        .border_1()
                                        .border_color(theme.status_warning.opacity(0.35))
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.status_warning)
                                        .child(t(lang, "对外", "LAN")),
                                );
                            }
                            addr_row
                        });

                    if show_remote_col {
                        row = row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .font_family(mono_font)
                                .text_size(px(12.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_color(theme.text_muted)
                                        .truncate()
                                        .child(SharedString::from(sock.remote_addr)),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_color(theme.text_secondary)
                                        .whitespace_nowrap()
                                        .child(format!(":{}", sock.remote_port)),
                                ),
                        );
                    }

                    row.child(
                        div()
                            .w(px(116.0))
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .child(
                                div()
                                    .min_w_0()
                                    .max_w_full()
                                    .h(px(21.0))
                                    .px(px(7.0))
                                    .rounded(px(SHAPE_XS))
                                    .bg(st_bg)
                                    .border_1()
                                    .border_color(st_border)
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .w(px(5.5))
                                            .h(px(5.5))
                                            .rounded_full()
                                            .bg(st_dot),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .font_family(mono_font)
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(st_fg)
                                            .truncate()
                                            .child(SharedString::from(sock.state.clone())),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w(px(180.0))
                            .flex_shrink_0()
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
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .truncate()
                                    .child(SharedString::from(proc_name)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .h(px(19.0))
                                    .px(px(5.5))
                                    .rounded(px(SHAPE_XS))
                                    .bg(theme.surface_container)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .flex()
                                    .items_center()
                                    .font_family(mono_font)
                                    .text_size(px(10.5))
                                    .text_color(theme.text_muted)
                                    .whitespace_nowrap()
                                    .child(SharedString::from(pid_label)),
                            ),
                    )
                    .child(match sock.pid {
                        Some(pid) => {
                            let inspect_telemetry = telemetry.clone();
                            let kill_telemetry = telemetry.clone();
                            let can_open_http = sock.state.eq_ignore_ascii_case("LISTEN")
                                && matches!(
                                    sock.protocol,
                                    SocketProtocol::Tcp | SocketProtocol::Tcp6
                                )
                                && sock.local_port > 0;
                            let open_port = sock.local_port;
                            let mut act_row = div()
                                .w(px(96.0))
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_end()
                                .gap(px(5.0));
                            if can_open_http {
                                act_row = act_row.child(
                                    div()
                                        .id(("sock-open", row_idx))
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .rounded(px(SHAPE_SM))
                                        .bg(theme.surface_container)
                                        .border_1()
                                        .border_color(theme.border_subtle)
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(12.0))
                                        .text_color(theme.text_secondary)
                                        .hover(move |s| {
                                            s.bg(inspect_hover_bg)
                                                .border_color(inspect_hover_border)
                                                .text_color(inspect_hover_fg)
                                        })
                                        .on_click(move |_, _, _| {
                                            crate::command_palette::open_local_port_in_browser(
                                                open_port,
                                            );
                                        })
                                        .child(IconName::ExternalLink),
                                );
                            }
                            act_row
                                .child(
                                    div()
                                        .id(("sock-inspect", row_idx))
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .rounded(px(SHAPE_SM))
                                        .bg(theme.surface_container)
                                        .border_1()
                                        .border_color(theme.border_subtle)
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(12.0))
                                        .text_color(theme.text_secondary)
                                        .hover(move |s| {
                                            s.bg(inspect_hover_bg)
                                                .border_color(inspect_hover_border)
                                                .text_color(inspect_hover_fg)
                                        })
                                        .on_click(move |_, _, cx| {
                                            inspect_telemetry.update(cx, |s, cx| {
                                                s.inspect_process_by_pid(pid, cx);
                                            });
                                        })
                                        .child(IconName::Search),
                                )
                                .child(
                                    div()
                                        .id(("sock-kill", row_idx))
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .rounded(px(SHAPE_SM))
                                        .bg(theme.surface_container)
                                        .border_1()
                                        .border_color(theme.border_subtle)
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(12.0))
                                        .text_color(theme.text_secondary)
                                        .hover(move |s| {
                                            s.bg(kill_hover_bg)
                                                .border_color(kill_hover_border)
                                                .text_color(kill_hover_fg)
                                        })
                                        .on_click(move |_, _, cx| {
                                            kill_telemetry.update(cx, |s, cx| {
                                                s.terminate_process_by_pid(pid, cx);
                                            });
                                        })
                                        .child(IconName::X),
                                )
                        }
                        None => div()
                            .w(px(64.0))
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child("—"),
                    })
                }))
        };

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(header)
            .child(col_header)
            .child(list_el)
    }

    fn psi_meter_row(
        label: &'static str,
        some_avg10: f32,
        full_avg10: Option<f32>,
        color: Hsla,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        let reading = match full_avg10 {
            Some(full) => format!(
                "some {} · full {}",
                format_pct(some_avg10),
                format_pct(full)
            ),
            None => format!("some {}", format_pct(some_avg10)),
        };
        let bar_ratio = (some_avg10 / 25.0).clamp(0.0, 1.0);

        div()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_size(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(color))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_secondary)
                                    .child(label),
                            ),
                    )
                    .child(
                        div()
                            .font_family(mono_font_family())
                            .text_color(theme.text_primary)
                            .whitespace_nowrap()
                            .child(reading),
                    ),
            )
            .child(full_width_bar(bar_ratio, color, theme.pill_track_bg, 6.0))
    }

    fn render_sidebar_psi_card(
        psi: PsiMetrics,
        lang: AppLanguage,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        let max_psi = psi
            .cpu_some_avg10
            .max(psi.mem_some_avg10)
            .max(psi.io_some_avg10);
        let (psi_status, psi_fg, psi_bg) = theme.psi_health(max_psi, lang);
        let psi_badge_border = psi_fg.opacity(if theme.is_dark { 0.28 } else { 0.22 });
        let mono_font = mono_font_family();

        let metric_row = |label: &'static str, val: f32, color: Hsla| {
            let ratio = (val / 25.0).clamp(0.0, 1.0);
            div()
                .flex()
                .flex_col()
                .gap(px(3.5))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .text_size(px(11.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(5.5))
                                .child(div().w(px(5.5)).h(px(5.5)).rounded_full().bg(color))
                                .child(
                                    div()
                                        .font_family(mono_font)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_secondary)
                                        .child(label),
                                ),
                        )
                        .child(
                            div()
                                .font_family(mono_font)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .whitespace_nowrap()
                                .child(format_pct(val)),
                        ),
                )
                .child(full_width_bar(ratio, color, theme.pill_track_bg, 4.0))
        };

        let mut card = div()
            .flex_shrink_0()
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
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(5.0))
                    .pb(px(5.5))
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.5))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(6.5))
                                    .h(px(6.5))
                                    .rounded_full()
                                    .bg(psi_fg),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(t(lang, "PSI 压力 · 10s", "PSI · avg10")),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .h(px(18.0))
                            .px(px(6.0))
                            .rounded(px(SHAPE_XS))
                            .bg(psi_bg)
                            .border_1()
                            .border_color(psi_badge_border)
                            .flex()
                            .items_center()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(psi_fg)
                            .whitespace_nowrap()
                            .child(psi_status),
                    ),
            )
            .child(metric_row("CPU", psi.cpu_some_avg10, theme.cpu_blue))
            .child(metric_row("MEM", psi.mem_some_avg10, theme.mem_violet))
            .child(metric_row("I/O", psi.io_some_avg10, theme.disk_amber));

        if !theme.is_dark {
            card = card.shadow_xs();
        }
        card
    }

    #[allow(clippy::too_many_arguments)]
    fn render_file_locks_pane(
        &self,
        locks: Vec<FileLockMatch>,
        psi: PsiMetrics,
        show_title: bool,
        show_psi_card: bool,
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let quick_paths = ["/var/log/syslog", "/tmp/coolview.lock", "/home"];
        let hover_bg = theme.surface_high;
        let hover_border_strong = theme.border_strong;
        let text_primary = theme.text_primary;
        let query_hover_bg = Hsla {
            l: if theme.is_dark {
                (theme.accent.l + 0.06).min(1.0)
            } else {
                (theme.accent.l - 0.06).max(0.0)
            },
            ..theme.accent
        };
        let active_input = self.file_path_input.trim().to_string();
        let card_bg = theme.surface_container;

        let studio = div()
            .id("file-locks-dropzone")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(density.section_gap()))
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                if let Some(first_path) = paths.paths().first() {
                    let path_str = first_path.to_string_lossy().into_owned();
                    this.file_path_input = path_str.clone();
                    this.telemetry.update(cx, |s, cx| {
                        s.query_file_locks(&path_str, cx);
                    });
                    cx.notify();
                }
            }));

        let mut locks_section = div().flex_1().min_h_0().flex().flex_col().gap(px(10.0));

        if show_title {
            locks_section = locks_section.child(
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
                            .min_w_0()
                            .child(Self::render_header_badge(
                                IconName::Shield,
                                theme.accent,
                                theme
                                    .accent
                                    .opacity(if theme.is_dark { 0.16 } else { 0.11 }),
                            ))
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(t(
                                        lang,
                                        "文件锁与句柄拖放台",
                                        "File Locks & Handle Dropzone",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(8.0))
                            .py(px(2.5))
                            .rounded(px(SHAPE_XS))
                            .bg(theme.cpu_blue_fill)
                            .border_1()
                            .border_color(theme.cpu_blue.opacity(0.20))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.cpu_blue)
                            .whitespace_nowrap()
                            .child(t(lang, "支持拖入", "Drop Ready")),
                    ),
            );
        }

        locks_section = locks_section
            // Path input + Query button
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(34.0))
                            .px(px(10.5))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.surface_lowest)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .hover(move |s| s.border_color(hover_border_strong))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                                if ev.keystroke.key == "backspace" {
                                    this.file_path_input.pop();
                                    cx.notify();
                                } else if ev.keystroke.key == "enter" {
                                    let path = this.file_path_input.clone();
                                    this.telemetry.update(cx, |s, cx| {
                                        s.query_file_locks(&path, cx);
                                    });
                                } else if let Some(ch) = &ev.keystroke.key_char {
                                    this.file_path_input.push_str(ch);
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(13.0))
                                    .text_color(theme.text_muted)
                                    .child(IconName::HardDrive),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(mono_font_family())
                                    .text_size(px(12.0))
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(SharedString::from(self.file_path_input.clone())),
                            ),
                    )
                    .child(
                        div()
                            .id("diag-query-locks")
                            .h(px(34.0))
                            .px(px(13.0))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.accent)
                            .border_1()
                            .border_color(theme.accent)
                            .cursor_pointer()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(5.0))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.on_accent)
                            .whitespace_nowrap()
                            .hover(move |s| s.bg(query_hover_bg).border_color(query_hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let path = this.file_path_input.clone();
                                this.telemetry.update(cx, |s, cx| {
                                    s.query_file_locks(&path, cx);
                                });
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.0))
                                    .child(IconName::Search),
                            )
                            .child(t(lang, "查询", "Query")),
                    ),
            )
            // Quick-path chips
            .child(div().flex().flex_row().flex_wrap().gap(px(6.0)).children(
                quick_paths.into_iter().enumerate().map(|(idx, p)| {
                    let is_active = active_input == p;
                    let active_chip_bg =
                        theme
                            .accent
                            .opacity(if theme.is_dark { 0.16 } else { 0.11 });
                    let active_chip_border =
                        theme
                            .accent
                            .opacity(if theme.is_dark { 0.36 } else { 0.28 });
                    let mut chip = div()
                        .id(("quick-lock-path", idx))
                        .h(px(25.0))
                        .px(px(9.0))
                        .rounded(px(SHAPE_SM))
                        .bg(if is_active { active_chip_bg } else { card_bg })
                        .border_1()
                        .border_color(if is_active {
                            active_chip_border
                        } else {
                            theme.border_subtle
                        })
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .font_family(mono_font_family())
                        .text_size(px(11.0))
                        .whitespace_nowrap()
                        .font_weight(if is_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_active {
                            theme.accent
                        } else {
                            theme.text_secondary
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.file_path_input = p.to_string();
                            this.telemetry.update(cx, |s, cx| {
                                s.query_file_locks(p, cx);
                            });
                        }));
                    if !is_active {
                        chip = chip.hover(move |s| {
                            s.bg(hover_bg)
                                .border_color(hover_border_strong)
                                .text_color(text_primary)
                        });
                    }
                    chip.child(p)
                }),
            ));

        let locks_list = if locks.is_empty() {
            let mut dropzone = div()
                .id("file-locks-scroll")
                .flex_1()
                .min_h_0()
                .rounded(px(SHAPE_MD))
                .bg(theme.surface_lowest)
                .border_1()
                .border_color(theme.border_strong)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .p(px(density.card_pad()))
                .child({
                    let ring_bg = theme
                        .accent
                        .opacity(if theme.is_dark { 0.09 } else { 0.06 });
                    let ring_border = theme
                        .accent
                        .opacity(if theme.is_dark { 0.24 } else { 0.18 });
                    let badge_border =
                        theme
                            .accent
                            .opacity(if theme.is_dark { 0.34 } else { 0.24 });
                    div()
                        .w(px(48.0))
                        .h(px(48.0))
                        .rounded(px(SHAPE_MD))
                        .bg(ring_bg)
                        .border_1()
                        .border_color(ring_border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .w(px(36.0))
                                .h(px(36.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme
                                    .accent
                                    .opacity(if theme.is_dark { 0.16 } else { 0.11 }))
                                .border_1()
                                .border_color(badge_border)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(16.0))
                                .text_color(theme.accent)
                                .child(IconName::HardDrive),
                        )
                })
                .child(
                    div()
                        .max_w(px(280.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_center()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_secondary)
                                .child(t(
                                    lang,
                                    "拖入任意文件或目录到此处",
                                    "Drop any file or directory here",
                                )),
                        )
                        .child(
                            div()
                                .text_center()
                                .text_size(px(12.0))
                                .text_color(theme.text_muted)
                                .child(t(
                                    lang,
                                    "或点击上方快捷路径反查当前占用进程",
                                    "Or click a quick path above to find locking processes",
                                )),
                        ),
                );
            if !theme.is_dark {
                dropzone = dropzone.shadow_xs();
            }
            dropzone
        } else {
            let mono_font = mono_font_family();
            div()
                .id("file-locks-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pb(px(12.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(locks.into_iter().map(|lock| {
                    let mut card = div()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(SHAPE_MD))
                        .bg(card_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .hover(move |s| s.bg(hover_bg).border_color(hover_border_strong))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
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
                                        .gap(px(6.5))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_primary)
                                                .truncate()
                                                .child(SharedString::from(lock.process_name)),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .h(px(19.0))
                                                .px(px(5.5))
                                                .rounded(px(SHAPE_XS))
                                                .bg(theme.surface_lowest)
                                                .border_1()
                                                .border_color(theme.border_subtle)
                                                .flex()
                                                .items_center()
                                                .font_family(mono_font)
                                                .text_size(px(10.5))
                                                .text_color(theme.text_muted)
                                                .whitespace_nowrap()
                                                .child(format!("PID {}", lock.id.pid)),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .h(px(20.0))
                                        .px(px(7.0))
                                        .rounded(px(SHAPE_XS))
                                        .bg(theme.warn_container)
                                        .border_1()
                                        .border_color(
                                            theme.status_warning.opacity(if theme.is_dark {
                                                0.26
                                            } else {
                                                0.20
                                            }),
                                        )
                                        .flex()
                                        .items_center()
                                        .font_family(mono_font)
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.status_warning)
                                        .whitespace_nowrap()
                                        .child(SharedString::from(lock.lock_mode)),
                                ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .h(px(18.0))
                                        .px(px(5.5))
                                        .rounded(px(SHAPE_XS))
                                        .bg(theme.surface_lowest)
                                        .border_1()
                                        .border_color(theme.border_subtle)
                                        .flex()
                                        .items_center()
                                        .font_family(mono_font)
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_secondary)
                                        .whitespace_nowrap()
                                        .child(SharedString::from(lock.fd_or_map)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family(mono_font)
                                        .text_size(px(11.5))
                                        .text_color(theme.text_muted)
                                        .truncate()
                                        .child(SharedString::from(lock.matched_path)),
                                ),
                        );
                    if !theme.is_dark {
                        card = card.shadow_xs();
                    }
                    card
                }))
        };

        locks_section = locks_section.child(locks_list);

        // Linux PSI Stall Pressure Card (CPU / MEM / I/O 10s some & full)
        let max_psi = psi
            .cpu_some_avg10
            .max(psi.mem_some_avg10)
            .max(psi.io_some_avg10);
        let (psi_status, psi_fg, psi_bg) = theme.psi_health(max_psi, lang);

        let mut psi_card = div()
            .flex_shrink_0()
            .p(px(density.card_pad()))
            .rounded(px(SHAPE_MD))
            .bg(card_bg)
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
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .min_w_0()
                            .child(Self::render_header_badge(
                                IconName::Activity,
                                psi_fg,
                                psi_bg,
                            ))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_muted)
                                    .truncate()
                                    .child(t(
                                        lang,
                                        "Linux PSI 阻塞压力 (10s)",
                                        "Linux PSI Stall Pressure (10s)",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(7.0))
                            .py(px(1.5))
                            .rounded(px(SHAPE_XS))
                            .bg(psi_bg)
                            .border_1()
                            .border_color(psi_fg.opacity(if theme.is_dark { 0.22 } else { 0.18 }))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(psi_fg)
                            .whitespace_nowrap()
                            .child(psi_status),
                    ),
            )
            .child(Self::psi_meter_row(
                "CPU",
                psi.cpu_some_avg10,
                None,
                theme.cpu_blue,
                theme,
            ))
            .child(Self::psi_meter_row(
                "MEM",
                psi.mem_some_avg10,
                Some(psi.mem_full_avg10),
                theme.mem_violet,
                theme,
            ))
            .child(Self::psi_meter_row(
                "I/O",
                psi.io_some_avg10,
                Some(psi.io_full_avg10),
                theme.disk_amber,
                theme,
            ));
        if !theme.is_dark {
            psi_card = psi_card.shadow_xs();
        }

        if show_psi_card {
            studio.child(locks_section).child(psi_card)
        } else {
            studio.child(locks_section)
        }
    }

    fn activate_cleaner_tab(&mut self, cx: &mut Context<Self>) {
        self.active_tab = DiagnosticsTab::Cleaner;
        let should_scan = {
            let state = self.telemetry.read(cx);
            state.cleaner_items.is_empty() && !state.cleaner_scanning
        };
        if should_scan {
            self.telemetry.update(cx, |s, cx| {
                s.scan_cleaner(cx);
            });
        }
        cx.notify();
    }

    fn render_cleaner_rule_card(
        &self,
        item: &CleanupRuleScan,
        card_idx: usize,
        cleaner_running: bool,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mono_font = mono_font_family();
        let rule_id = item.id;
        let whitelisted = item.whitelisted;
        let is_selected = !whitelisted && self.cleaner_selected.contains(rule_id);
        let is_expanded = self.cleaner_expanded_preview.contains(rule_id);
        let checkbox_disabled = whitelisted || cleaner_running;

        let hover_border_strong = theme.border_strong;
        let hover_btn_bg = theme.surface_high;
        let hover_text_primary = theme.text_primary;

        let card_bg = if whitelisted {
            theme.surface_low
        } else {
            theme.surface_container
        };
        let card_border = if is_selected {
            theme
                .accent
                .opacity(if theme.is_dark { 0.34 } else { 0.28 })
        } else if theme.is_dark {
            theme.border_subtle.opacity(0.62)
        } else {
            theme.border_subtle
        };

        let checkbox_bg = if is_selected {
            theme.accent
        } else if whitelisted {
            theme.surface_high
        } else {
            theme.surface_lowest
        };
        let checkbox_border = if is_selected {
            theme.accent
        } else if whitelisted {
            theme.border_subtle
        } else {
            theme.border_strong
        };

        let mut checkbox = div()
            .id(("cleaner-check", card_idx))
            .w(px(18.0))
            .h(px(18.0))
            .mt(px(2.0))
            .flex_shrink_0()
            .rounded(px(SHAPE_XS))
            .bg(checkbox_bg)
            .border_1()
            .border_color(checkbox_border)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(11.5))
            .text_color(theme.on_accent);

        if is_selected {
            checkbox = checkbox.child(IconName::Check);
        }

        if !checkbox_disabled {
            let toggle_id = rule_id.to_string();
            checkbox = checkbox
                .cursor_pointer()
                .hover(move |s| s.border_color(hover_border_strong))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.cleaner_selected.remove(&toggle_id) {
                        this.cleaner_selected.insert(toggle_id.clone());
                    }
                    cx.notify();
                }));
        }

        // Badges: No Root / pkexec, Moderate risk, Whitelisted
        let (root_label, root_fg, root_bg, root_border) = if item.requires_root {
            (
                "pkexec",
                theme.cpu_blue,
                theme.cpu_blue_fill,
                theme
                    .cpu_blue
                    .opacity(if theme.is_dark { 0.24 } else { 0.18 }),
            )
        } else {
            (
                t(lang, "零 root", "No Root"),
                theme.status_healthy,
                theme.status_healthy_bg,
                theme
                    .status_healthy
                    .opacity(if theme.is_dark { 0.24 } else { 0.18 }),
            )
        };

        let mut title_row = div()
            .min_w_0()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if whitelisted {
                        theme.text_muted
                    } else {
                        theme.text_primary
                    })
                    .child(t(lang, item.title_zh, item.title_en)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .h(px(18.0))
                    .px(px(6.0))
                    .rounded(px(SHAPE_XS))
                    .bg(root_bg)
                    .border_1()
                    .border_color(root_border)
                    .flex()
                    .items_center()
                    .font_family(mono_font)
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(root_fg)
                    .whitespace_nowrap()
                    .child(root_label),
            );

        if item.risk == CleanupRisk::Moderate {
            title_row = title_row.child(
                div()
                    .flex_shrink_0()
                    .h(px(18.0))
                    .px(px(6.0))
                    .rounded(px(SHAPE_XS))
                    .bg(theme.warn_container)
                    .border_1()
                    .border_color(theme.status_warning.opacity(if theme.is_dark {
                        0.28
                    } else {
                        0.22
                    }))
                    .flex()
                    .items_center()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.status_warning)
                    .whitespace_nowrap()
                    .child(t(lang, "中度风险", "Moderate")),
            );
        }

        let accent_fill = theme
            .accent
            .opacity(if theme.is_dark { 0.16 } else { 0.11 });

        if whitelisted {
            title_row = title_row.child(
                div()
                    .flex_shrink_0()
                    .h(px(18.0))
                    .px(px(6.0))
                    .rounded(px(SHAPE_XS))
                    .bg(accent_fill)
                    .border_1()
                    .border_color(
                        theme
                            .accent
                            .opacity(if theme.is_dark { 0.28 } else { 0.22 }),
                    )
                    .flex()
                    .items_center()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.accent)
                    .whitespace_nowrap()
                    .child(t(lang, "已加白名单", "Whitelisted")),
            );
        }

        let preview_id = rule_id.to_string();
        let preview_btn = div()
            .id(("cleaner-preview-toggle", card_idx))
            .h(px(24.0))
            .px(px(7.5))
            .rounded(px(SHAPE_XS))
            .bg(if is_expanded {
                theme.surface_high
            } else {
                theme.surface_lowest
            })
            .border_1()
            .border_color(if is_expanded {
                theme.border_strong
            } else {
                theme.border_subtle
            })
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if is_expanded {
                theme.text_primary
            } else {
                theme.text_secondary
            })
            .whitespace_nowrap()
            .hover(move |s| {
                s.bg(hover_btn_bg)
                    .border_color(hover_border_strong)
                    .text_color(hover_text_primary)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.cleaner_expanded_preview.remove(&preview_id) {
                    this.cleaner_expanded_preview.insert(preview_id.clone());
                }
                cx.notify();
            }))
            .child(t(lang, "预览", "Preview"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.5))
                    .child(if is_expanded {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    }),
            );

        let wl_id = rule_id.to_string();
        let whitelist_btn = div()
            .id(("cleaner-whitelist-toggle", card_idx))
            .h(px(24.0))
            .px(px(7.5))
            .rounded(px(SHAPE_XS))
            .bg(if whitelisted {
                accent_fill
            } else {
                theme.surface_lowest
            })
            .border_1()
            .border_color(if whitelisted {
                theme
                    .accent
                    .opacity(if theme.is_dark { 0.32 } else { 0.24 })
            } else {
                theme.border_subtle
            })
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if whitelisted {
                theme.accent
            } else {
                theme.text_secondary
            })
            .whitespace_nowrap()
            .hover(move |s| {
                s.bg(hover_btn_bg)
                    .border_color(hover_border_strong)
                    .text_color(hover_text_primary)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if !whitelisted {
                    this.cleaner_selected.remove(&wl_id);
                }
                let id_for_state = wl_id.clone();
                this.telemetry.update(cx, |s, cx| {
                    s.toggle_cleaner_whitelist(id_for_state, cx);
                });
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.0))
                    .child(IconName::Shield),
            )
            .child(if whitelisted {
                t(lang, "恢复", "Restore")
            } else {
                t(lang, "白名单", "Whitelist")
            });

        let size_str = format_bytes(item.size_bytes);
        let items_str = if item.item_count > 0 {
            format!("{} {}", item.item_count, t(lang, "项", "items"))
        } else {
            t(lang, "命令清理", "Command").to_string()
        };

        let preview_well =
            is_expanded.then(|| {
                let targets = item.preview_targets.clone();
                div()
                    .w_full()
                    .mt(px(4.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.surface_lowest)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(4.5))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.5))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_muted)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(11.5))
                                    .child(IconName::Terminal),
                            )
                            .child(t(
                                lang,
                                "Dry-Run 预览路径与执行命令",
                                "Dry-Run Preview Paths & Commands",
                            )),
                    )
                    .child(if targets.is_empty() {
                        div()
                            .font_family(mono_font)
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(t(lang, "当前无待清理目标", "No active targets found"))
                    } else {
                        div().w_full().flex().flex_col().gap(px(3.0)).children(
                            targets.into_iter().map(|line| {
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .font_family(mono_font)
                                    .text_size(px(11.0))
                                    .text_color(theme.text_secondary)
                                    .truncate()
                                    .child(SharedString::from(line))
                            }),
                        )
                    })
            });

        let mut card =
            div()
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(SHAPE_MD))
                .bg(card_bg)
                .border_1()
                .border_color(card_border)
                .hover(move |s| s.border_color(hover_border_strong))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_start()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_start()
                                .gap(px(10.0))
                                .child(checkbox)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.5))
                                        .child(title_row)
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .text_color(if whitelisted {
                                                    theme.text_muted
                                                } else {
                                                    theme.text_secondary
                                                })
                                                .child(t(lang, item.desc_zh, item.desc_en)),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.5))
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .text_size(px(11.0))
                                                        .text_color(theme.status_healthy)
                                                        .child(IconName::Shield),
                                                )
                                                .child(div().min_w_0().flex_1().truncate().child(
                                                    t(lang, item.protected_zh, item.protected_en),
                                                )),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_col()
                                .items_end()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .items_end()
                                        .gap(px(1.0))
                                        .child(
                                            div()
                                                .font_family(mono_font)
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(if whitelisted {
                                                    theme.text_muted
                                                } else if item.size_bytes > 0 {
                                                    theme.text_primary
                                                } else {
                                                    theme.text_secondary
                                                })
                                                .whitespace_nowrap()
                                                .child(size_str),
                                        )
                                        .child(
                                            div()
                                                .font_family(mono_font)
                                                .text_size(px(10.5))
                                                .text_color(theme.text_muted)
                                                .whitespace_nowrap()
                                                .child(items_str),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(preview_btn)
                                        .child(whitelist_btn),
                                ),
                        ),
                )
                .children(preview_well);

        if !theme.is_dark && !whitelisted {
            card = card.shadow_xs();
        }
        card
    }

    #[allow(clippy::too_many_arguments)]
    fn render_cleaner_pane(
        &self,
        items: &[CleanupRuleScan],
        cleaner_scanning: bool,
        cleaner_running: bool,
        last_summary: Option<&CleanupRunSummary>,
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mono_font = mono_font_family();
        let total_reclaimable: u64 = items
            .iter()
            .filter(|item| item.available && !item.whitelisted)
            .map(|item| item.size_bytes)
            .sum();

        let selected_ids: Vec<String> = items
            .iter()
            .filter(|item| {
                item.available && !item.whitelisted && self.cleaner_selected.contains(item.id)
            })
            .map(|item| item.id.to_string())
            .collect();
        let selected_count = selected_ids.len();
        let selected_bytes: u64 = items
            .iter()
            .filter(|item| {
                item.available && !item.whitelisted && self.cleaner_selected.contains(item.id)
            })
            .map(|item| item.size_bytes)
            .sum();

        let breakdown_categories = [
            (
                CleanupCategory::UserSafe,
                t(lang, "用户安全缓存", "User Safe"),
                theme.cpu_blue,
            ),
            (
                CleanupCategory::DevCaches,
                t(lang, "开发与构建缓存", "Dev Caches"),
                theme.disk_amber,
            ),
            (
                CleanupCategory::SystemPackages,
                t(lang, "系统包与日志", "System & Logs"),
                theme.mem_violet,
            ),
        ]
        .map(|(cat, label, color)| {
            let mut cat_total: u64 = 0;
            let mut cat_selected: u64 = 0;
            for item in items
                .iter()
                .filter(|item| item.available && !item.whitelisted && item.category == cat)
            {
                cat_total = cat_total.saturating_add(item.size_bytes);
                if self.cleaner_selected.contains(item.id) {
                    cat_selected = cat_selected.saturating_add(item.size_bytes);
                }
            }
            (label, color, cat_selected, cat_total)
        });

        let rescan_disabled = cleaner_scanning || cleaner_running;
        let clean_disabled = selected_count == 0 || cleaner_scanning || cleaner_running;

        let hover_refresh_bg = theme.surface_high;
        let hover_border_strong = theme.border_strong;
        let accent_hover_bg = Hsla {
            l: if theme.is_dark {
                (theme.accent.l + 0.06).min(1.0)
            } else {
                (theme.accent.l - 0.06).max(0.0)
            },
            ..theme.accent
        };

        let mut rescan_btn = div()
            .id("diag-cleaner-rescan")
            .h(px(32.0))
            .px(px(11.0))
            .rounded(px(SHAPE_SM))
            .bg(if rescan_disabled {
                theme.surface_high
            } else {
                theme.surface_container
            })
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.5))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if rescan_disabled {
                theme.text_muted
            } else {
                theme.text_primary
            })
            .whitespace_nowrap()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.5))
                    .child(IconName::RefreshCw),
            )
            .child(if cleaner_scanning {
                t(lang, "扫描中…", "Scanning…")
            } else {
                t(lang, "重新扫描", "Rescan")
            });

        if !rescan_disabled {
            rescan_btn = rescan_btn
                .cursor_pointer()
                .hover(move |s| s.bg(hover_refresh_bg).border_color(hover_border_strong))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.telemetry.update(cx, |s, cx| {
                        s.scan_cleaner(cx);
                    });
                }));
        }

        let clean_label = if cleaner_running {
            t(lang, "清理中…", "Cleaning…").to_string()
        } else if selected_count > 0 {
            format!(
                "{} ({selected_count})",
                t(lang, "清理选中项", "Clean Selected")
            )
        } else {
            t(lang, "清理选中项", "Clean Selected").to_string()
        };

        let mut clean_btn = div()
            .id("diag-cleaner-run")
            .h(px(32.0))
            .px(px(13.0))
            .rounded(px(SHAPE_SM))
            .bg(if clean_disabled {
                theme.surface_high
            } else {
                theme.accent
            })
            .border_1()
            .border_color(if clean_disabled {
                theme.border_subtle
            } else {
                theme.accent
            })
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.5))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if clean_disabled {
                theme.text_muted
            } else {
                theme.on_accent
            })
            .whitespace_nowrap()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.5))
                    .child(IconName::Trash),
            )
            .child(clean_label);

        if !clean_disabled {
            let run_ids = selected_ids.clone();
            clean_btn = clean_btn
                .cursor_pointer()
                .hover(move |s| s.bg(accent_hover_bg).border_color(accent_hover_bg))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let ids = run_ids.clone();
                    this.telemetry.update(cx, |s, cx| {
                        s.run_cleaner(ids, cx);
                    });
                }));
        }

        // Interactive macOS-style Multi-Color Storage Breakdown Bar
        let mut storage_bar = div()
            .w_full()
            .h(px(10.0))
            .rounded(px(SHAPE_XS))
            .bg(theme.surface_highest)
            .overflow_hidden()
            .flex()
            .flex_row()
            .gap(px(1.5));

        if total_reclaimable > 0 {
            for &(_, color, cat_selected, cat_total) in &breakdown_categories {
                if cat_total == 0 {
                    continue;
                }
                let cat_frac = (cat_total as f32 / total_reclaimable as f32).clamp(0.0, 1.0);
                let sel_frac = (cat_selected as f32 / cat_total as f32).clamp(0.0, 1.0);
                let unsel_frac = (1.0 - sel_frac).max(0.0);

                let mut segment = div()
                    .h_full()
                    .flex_grow(cat_frac)
                    .flex_basis(px(0.0))
                    .min_w(px(3.0))
                    .rounded(px(2.0))
                    .overflow_hidden()
                    .flex()
                    .flex_row();

                if cat_selected > 0 {
                    segment = segment.child(
                        div()
                            .h_full()
                            .flex_grow(sel_frac)
                            .flex_basis(px(0.0))
                            .bg(color.opacity(0.95)),
                    );
                }
                if cat_selected < cat_total && unsel_frac > 0.0 {
                    segment = segment.child(
                        div()
                            .h_full()
                            .flex_grow(unsel_frac)
                            .flex_basis(px(0.0))
                            .bg(color.opacity(0.26)),
                    );
                }

                storage_bar = storage_bar.child(segment);
            }
        }

        let mut legend_row = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(12.0));

        for &(label, color, cat_selected, cat_total) in &breakdown_categories {
            let swatch_color = if cat_selected > 0 {
                color.opacity(0.95)
            } else if cat_total > 0 {
                color.opacity(0.35)
            } else {
                theme.surface_highest
            };
            let ratio_text = format!(
                "{} / {}",
                format_bytes(cat_selected),
                format_bytes(cat_total)
            );
            legend_row = legend_row.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.5))
                    .child(
                        div()
                            .w(px(8.0))
                            .h(px(8.0))
                            .rounded(px(2.5))
                            .bg(swatch_color)
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if cat_total > 0 {
                                theme.text_secondary
                            } else {
                                theme.text_muted
                            })
                            .whitespace_nowrap()
                            .child(label),
                    )
                    .child(
                        div()
                            .font_family(mono_font)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if cat_selected > 0 {
                                theme.text_primary
                            } else {
                                theme.text_muted
                            })
                            .whitespace_nowrap()
                            .child(ratio_text),
                    ),
            );
        }

        // Top Hero Summary Bar
        let mut hero_bar = div()
            .flex_shrink_0()
            .px(px(14.0))
            .py(px(12.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(16.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(Self::render_header_badge(
                                                IconName::Trash,
                                                theme.accent,
                                                theme.accent.opacity(if theme.is_dark {
                                                    0.16
                                                } else {
                                                    0.11
                                                }),
                                            ))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(1.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(10.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(theme.text_muted)
                                                            .child(t(
                                                                lang,
                                                                "预计可释放空间",
                                                                "Total Reclaimable",
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .font_family(mono_font)
                                                            .text_size(px(16.0))
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(theme.text_primary)
                                                            .whitespace_nowrap()
                                                            .child(format_bytes(total_reclaimable)),
                                                    ),
                                            ),
                                    )
                                    .child(div().w(px(1.0)).h(px(26.0)).bg(theme.border_subtle))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(1.0))
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.text_muted)
                                                    .child(t(
                                                        lang,
                                                        "已选待清理",
                                                        "Selected to Clean",
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .font_family(mono_font)
                                                    .text_size(px(16.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(theme.accent)
                                                    .whitespace_nowrap()
                                                    .child(format_bytes(selected_bytes)),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_muted)
                                    .child(t(
                                        lang,
                                        "先扫描预览路径与命令，白名单保护永不误删",
                                        "Preview-first dry-run · Allow-then-Deny path guard",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(rescan_btn)
                            .child(clean_btn),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .pt(px(2.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(storage_bar)
                    .child(legend_row),
            );

        if !theme.is_dark {
            hero_bar = hero_bar.shadow_xs();
        }

        // Optional Execution Result Banner
        let result_banner = last_summary.map(|summary| {
            let ok_count = summary.results.iter().filter(|r| r.ok).count();
            let fail_count = summary.results.len().saturating_sub(ok_count);
            let all_ok = fail_count == 0;
            let (fg, bg) = if all_ok {
                (theme.status_healthy, theme.status_healthy_bg)
            } else {
                (theme.status_warning, theme.warn_container)
            };
            let banner_border = fg.opacity(if theme.is_dark { 0.28 } else { 0.22 });
            let audit_label = summary
                .audit_log_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "cleaner_audit.log".to_string());
            let counts_str = if fail_count > 0 {
                format!(
                    "{} {} · {} {}",
                    ok_count,
                    t(lang, "项成功", "succeeded"),
                    fail_count,
                    t(lang, "项失败", "failed")
                )
            } else {
                format!("{} {}", ok_count, t(lang, "项成功", "succeeded"))
            };

            div()
                .flex_shrink_0()
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(SHAPE_MD))
                .bg(bg)
                .border_1()
                .border_color(banner_border)
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.5))
                                .text_color(fg)
                                .child(if all_ok {
                                    IconName::Check
                                } else {
                                    IconName::TriangleAlert
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(t(lang, "本次共释放", "Freed")),
                        )
                        .child(
                            div()
                                .font_family(mono_font)
                                .text_size(px(12.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(fg)
                                .whitespace_nowrap()
                                .child(format_bytes(summary.total_freed_bytes)),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .whitespace_nowrap()
                                .child(counts_str),
                        ),
                )
                .child(
                    div()
                        .min_w_0()
                        .max_w(px(320.0))
                        .font_family(mono_font)
                        .text_size(px(10.5))
                        .text_color(theme.text_muted)
                        .truncate()
                        .child(SharedString::from(audit_label)),
                )
        });

        // Scrollable 3-Category Rule List
        let available_items: Vec<&CleanupRuleScan> =
            items.iter().filter(|item| item.available).collect();

        let categories = [
            (
                CleanupCategory::UserSafe,
                t(
                    lang,
                    "日常安全清理 (零 root)",
                    "Everyday Safe Cleanup (Zero Root)",
                ),
            ),
            (
                CleanupCategory::SystemPackages,
                t(lang, "系统包缓存与日志", "System Packages & Logs"),
            ),
            (
                CleanupCategory::DevCaches,
                t(
                    lang,
                    "开发者构建缓存 (按需勾选)",
                    "Developer Caches (Opt-In)",
                ),
            ),
        ];

        let mut card_counter: usize = 0;
        let mut sections = Vec::new();

        for (cat, cat_title) in categories {
            let cat_items: Vec<&CleanupRuleScan> = available_items
                .iter()
                .copied()
                .filter(|item| item.category == cat)
                .collect();
            if cat_items.is_empty() {
                continue;
            }
            let cat_bytes: u64 = cat_items
                .iter()
                .filter(|item| !item.whitelisted)
                .map(|item| item.size_bytes)
                .sum();
            let cat_count = cat_items.len();

            let cards: Vec<_> = cat_items
                .into_iter()
                .map(|item| {
                    let idx = card_counter;
                    card_counter += 1;
                    self.render_cleaner_rule_card(item, idx, cleaner_running, lang, theme, cx)
                })
                .collect();

            sections.push(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(
                        div()
                            .w_full()
                            .px(px(2.0))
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
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_secondary)
                                            .child(cat_title),
                                    )
                                    .child(
                                        div()
                                            .h(px(18.0))
                                            .px(px(6.0))
                                            .rounded(px(SHAPE_XS))
                                            .bg(theme.surface_high)
                                            .flex()
                                            .items_center()
                                            .font_family(mono_font)
                                            .text_size(px(10.5))
                                            .text_color(theme.text_muted)
                                            .child(cat_count.to_string()),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(mono_font)
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_muted)
                                    .whitespace_nowrap()
                                    .child(format_bytes(cat_bytes)),
                            ),
                    )
                    .children(cards),
            );
        }

        let list_body = if available_items.is_empty() {
            let mut empty_card = div()
                .w_full()
                .p(px(28.0))
                .rounded(px(SHAPE_MD))
                .bg(theme.surface_container)
                .border_1()
                .border_color(if theme.is_dark {
                    theme.border_subtle.opacity(0.62)
                } else {
                    theme.border_subtle
                })
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(
                    div()
                        .w(px(38.0))
                        .h(px(38.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_high)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(16.0))
                        .text_color(if cleaner_scanning {
                            theme.accent
                        } else {
                            theme.text_muted
                        })
                        .child(if cleaner_scanning {
                            IconName::RefreshCw
                        } else {
                            IconName::Trash
                        }),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child(if cleaner_scanning {
                            t(
                                lang,
                                "正在扫描可清理缓存与系统日志…",
                                "Scanning reclaimable caches and system logs…",
                            )
                        } else {
                            t(
                                lang,
                                "点击右上角「重新扫描」以检测当前系统的可清理空间",
                                "Click Rescan above to inspect reclaimable space on this system",
                            )
                        }),
                );
            if !theme.is_dark {
                empty_card = empty_card.shadow_xs();
            }
            div().w_full().pb(px(12.0)).child(empty_card)
        } else {
            div()
                .w_full()
                .pb(px(12.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .children(sections)
        };

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(density.section_gap()))
            .child(hero_bar)
            .children(result_banner)
            .child(
                div()
                    .id("diag-cleaner-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(list_body),
            )
    }
    pub fn open_disk_radar(&mut self, cx: &mut Context<Self>) {
        self.activate_disk_radar_tab(cx);
    }

    pub fn open_cleaner(&mut self, cx: &mut Context<Self>) {
        self.active_tab = DiagnosticsTab::Cleaner;
        cx.notify();
    }

    fn activate_disk_radar_tab(&mut self, cx: &mut Context<Self>) {
        self.active_tab = DiagnosticsTab::DiskRadar;
        let (needs_scan, root) = {
            let s = self.telemetry.read(cx);
            (
                s.disk_radar_scan.is_none() && !s.disk_radar_scanning,
                s.disk_radar_root.clone(),
            )
        };
        if needs_scan {
            self.telemetry
                .update(cx, |s, cx| s.scan_disk_radar(root, cx));
        }
        cx.notify();
    }

    fn open_in_file_manager(path: &Path) {
        let target = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open").arg(target).spawn();
        #[cfg(not(target_os = "macos"))]
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }

    /// Recursive binary-partitioning treemap layout returning normalized `(x, y, w, h)` rects in `[0..1]`.
    fn layout_treemap_rects(sizes: &[u64]) -> Vec<(f32, f32, f32, f32)> {
        fn split(
            items: &[(usize, u64)],
            x: f32,
            y: f32,
            w: f32,
            h: f32,
            out: &mut [(f32, f32, f32, f32)],
        ) {
            if items.is_empty() || w <= 0.0 || h <= 0.0 {
                return;
            }
            if items.len() == 1 {
                out[items[0].0] = (x, y, w, h);
                return;
            }
            let total: u64 = items.iter().map(|(_, s)| *s).sum();
            if total == 0 {
                return;
            }
            let half = total / 2;
            let mut acc = 0_u64;
            let mut split_idx = 1;
            for (i, (_, sz)) in items.iter().enumerate() {
                acc = acc.saturating_add(*sz);
                if acc >= half {
                    split_idx = (i + 1).min(items.len() - 1);
                    break;
                }
            }
            let left_sum: u64 = items[..split_idx].iter().map(|(_, s)| *s).sum();
            let ratio = (left_sum as f32 / total as f32).clamp(0.05, 0.95);
            if w >= h {
                let lw = w * ratio;
                split(&items[..split_idx], x, y, lw, h, out);
                split(&items[split_idx..], x + lw, y, w - lw, h, out);
            } else {
                let lh = h * ratio;
                split(&items[..split_idx], x, y, w, lh, out);
                split(&items[split_idx..], x, y + lh, w, h - lh, out);
            }
        }

        let mut rects = vec![(0.0, 0.0, 0.0, 0.0); sizes.len()];
        let indexed: Vec<(usize, u64)> = sizes
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, s)| *s > 0)
            .collect();
        split(&indexed, 0.0, 0.0, 1.0, 1.0, &mut rects);
        rects
    }

    #[allow(clippy::too_many_arguments)]
    fn render_disk_radar_pane(
        &self,
        scan: Option<&DiskRadarScan>,
        scanning: bool,
        active_root: &Path,
        root_options: &[DiskRadarRootOption],
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mono_font = mono_font_family();
        let accent_fill = theme
            .accent
            .opacity(if theme.is_dark { 0.16 } else { 0.11 });
        let hover_bg = theme.surface_high;
        let hover_border = theme.border_strong;

        let mut root_pills = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(5.0));
        for (idx, opt) in root_options.iter().take(6).enumerate() {
            let is_active = opt.path == active_root;
            let path_click = opt.path.clone();
            root_pills = root_pills.child(
                div()
                    .id(("radar-root-opt", idx))
                    .h(px(26.0))
                    .px(px(8.5))
                    .rounded(px(SHAPE_SM))
                    .bg(if is_active {
                        accent_fill
                    } else {
                        theme.stage_bg
                    })
                    .border_1()
                    .border_color(if is_active {
                        theme.accent.opacity(0.32)
                    } else {
                        theme.border_subtle
                    })
                    .cursor_pointer()
                    .hover(move |s| {
                        if is_active {
                            s.opacity(0.92)
                        } else {
                            s.bg(hover_bg).border_color(hover_border)
                        }
                    })
                    .flex()
                    .items_center()
                    .font_family(mono_font)
                    .text_size(px(11.0))
                    .font_weight(if is_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if is_active {
                        theme.accent
                    } else {
                        theme.text_secondary
                    })
                    .whitespace_nowrap()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let p = path_click.clone();
                        this.radar_focus_path = None;
                        this.telemetry.update(cx, |s, cx| s.scan_disk_radar(p, cx));
                    }))
                    .child(SharedString::from(opt.label.clone())),
            );
        }

        let root_for_action = active_root.to_path_buf();
        let action_btn = if scanning {
            div()
                .id("radar-cancel-btn")
                .h(px(30.0))
                .px(px(11.0))
                .rounded(px(SHAPE_SM))
                .bg(theme.err_container)
                .border_1()
                .border_color(theme.danger.opacity(0.28))
                .cursor_pointer()
                .hover(|s| s.opacity(0.88))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.danger)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.telemetry.update(cx, |s, cx| s.cancel_disk_radar(cx));
                }))
                .child(t(lang, "取消扫描", "Cancel"))
        } else {
            div()
                .id("radar-rescan-btn")
                .h(px(30.0))
                .px(px(11.0))
                .rounded(px(SHAPE_SM))
                .bg(theme.surface_container)
                .border_1()
                .border_color(theme.border_subtle)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.5))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_primary)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let p = root_for_action.clone();
                    this.radar_focus_path = None;
                    this.telemetry.update(cx, |s, cx| s.scan_disk_radar(p, cx));
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.5))
                        .child(IconName::RefreshCw),
                )
                .child(t(lang, "重新扫描", "Rescan"))
        };

        let mut header_card = div()
            .flex_shrink_0()
            .p(px(density.card_pad()))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .gap(px(9.0))
            .child(
                div()
                    .w_full()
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
                            .items_center()
                            .gap(px(8.5))
                            .child(Self::render_header_badge(
                                IconName::HardDrive,
                                theme.accent,
                                accent_fill,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.5))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(t(lang, "磁盘空间雷达", "Disk Space Radar")),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono_font)
                                            .text_size(px(11.0))
                                            .text_color(theme.text_muted)
                                            .child(match scan {
                                                Some(sc) if !scanning => format!(
                                                    "{} · {} {} · {}ms",
                                                    format_bytes(sc.root.size_bytes),
                                                    sc.scanned_files,
                                                    t(lang, "个文件", "files"),
                                                    sc.elapsed_ms
                                                ),
                                                _ if scanning => t(
                                                    lang,
                                                    "正在多线程安全扫描（不跨挂载点 / 不跟踪软链）…",
                                                    "Scanning in parallel (single-fs, symlink-safe)…",
                                                )
                                                .to_string(),
                                                _ => active_root.display().to_string(),
                                            }),
                                    ),
                            ),
                    )
                    .child(action_btn),
            )
            .child(root_pills);
        if !theme.is_dark {
            header_card = header_card.shadow_xs();
        }

        let Some(scan) = scan else {
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(header_card)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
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
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(if scanning {
                                    t(
                                        lang,
                                        "正在扫描目录空间占用…",
                                        "Scanning directory space usage…",
                                    )
                                } else {
                                    t(
                                        lang,
                                        "选择一个目录或挂载点开始空间透视",
                                        "Pick a root directory to analyze space",
                                    )
                                }),
                        ),
                )
                .into_any_element();
        };

        let focused = self
            .radar_focus_path
            .as_deref()
            .and_then(|p| find_node_by_path(&scan.root, p))
            .unwrap_or(&scan.root);

        // Breadcrumb trail from scan.root -> focused
        let mut crumbs: Vec<(String, PathBuf)> =
            vec![(scan.root.name.clone(), scan.root.path.clone())];
        if focused.path != scan.root.path
            && let Ok(rel) = focused.path.strip_prefix(&scan.root.path)
        {
            let mut acc = scan.root.path.clone();
            for comp in rel.components() {
                acc.push(comp.as_os_str());
                crumbs.push((comp.as_os_str().to_string_lossy().to_string(), acc.clone()));
            }
        }

        let mut breadcrumb_row = div()
            .flex_shrink_0()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(4.0));
        for (idx, (name, path)) in crumbs.iter().enumerate() {
            let is_last = idx + 1 == crumbs.len();
            let target_path = path.clone();
            if idx > 0 {
                breadcrumb_row = breadcrumb_row.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child("/"),
                );
            }
            breadcrumb_row = breadcrumb_row.child(
                div()
                    .id(("radar-crumb", idx))
                    .px(px(6.5))
                    .py(px(2.5))
                    .rounded(px(SHAPE_XS))
                    .bg(if is_last { accent_fill } else { theme.stage_bg })
                    .border_1()
                    .border_color(if is_last {
                        theme.accent.opacity(0.28)
                    } else {
                        theme.border_subtle
                    })
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .font_family(mono_font)
                    .text_size(px(11.0))
                    .font_weight(if is_last {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if is_last {
                        theme.accent
                    } else {
                        theme.text_secondary
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.radar_focus_path = Some(target_path.clone());
                        cx.notify();
                    }))
                    .child(SharedString::from(name.clone())),
            );
        }

        // Interactive Squarified Binary Treemap for top 14 children
        let treemap_items = &focused.children[..focused.children.len().min(14)];
        let sizes: Vec<u64> = treemap_items.iter().map(|n| n.size_bytes).collect();
        let rects = Self::layout_treemap_rects(&sizes);
        let palette = [
            theme.cpu_blue,
            theme.mem_violet,
            theme.gpu_emerald,
            theme.disk_amber,
            theme.net_cyan,
            theme.status_critical,
        ];
        let parent_bytes = focused.size_bytes.max(1);

        let mut treemap_stage = div()
            .relative()
            .flex_shrink_0()
            .w_full()
            .h(px(184.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.stage_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .overflow_hidden();

        for (idx, (node, &(rx, ry, rw, rh))) in treemap_items.iter().zip(rects.iter()).enumerate() {
            if rw <= 0.004 || rh <= 0.004 {
                continue;
            }
            let base_color = palette[idx % palette.len()];
            let tile_bg = base_color.opacity(if theme.is_dark { 0.24 } else { 0.16 });
            let tile_hover = base_color.opacity(if theme.is_dark { 0.36 } else { 0.26 });
            let tile_border = base_color.opacity(if theme.is_dark { 0.50 } else { 0.38 });
            let pct = (node.size_bytes as f32 / parent_bytes as f32) * 100.0;
            let show_label = rw >= 0.09 && rh >= 0.16;
            let show_size = rw >= 0.11 && rh >= 0.28;
            let can_drill = node.is_dir && !node.path.as_os_str().is_empty();
            let drill_path = node.path.clone();

            let mut tile = div()
                .id(("radar-treemap-tile", idx))
                .absolute()
                .left(relative(rx))
                .top(relative(ry))
                .w(relative(rw))
                .h(relative(rh))
                .p(px(2.0))
                .child(
                    div()
                        .size_full()
                        .px(px(6.0))
                        .py(px(4.0))
                        .rounded(px(SHAPE_XS))
                        .bg(tile_bg)
                        .border_1()
                        .border_color(tile_border)
                        .hover(move |s| s.bg(tile_hover))
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .children(show_label.then(|| {
                            div()
                                .w_full()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .truncate()
                                .child(SharedString::from(node.name.clone()))
                        }))
                        .children(show_size.then(|| {
                            div()
                                .w_full()
                                .font_family(mono_font)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(base_color)
                                .truncate()
                                .child(format!(
                                    "{} · {}",
                                    format_bytes(node.size_bytes),
                                    format_pct(pct)
                                ))
                        })),
                );
            if can_drill {
                tile = tile
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.radar_focus_path = Some(drill_path.clone());
                        cx.notify();
                    }));
            }
            treemap_stage = treemap_stage.child(tile);
        }

        // Top Children List
        let mut child_rows = div().w_full().flex().flex_col().gap(px(5.0));
        for (idx, node) in focused.children.iter().enumerate() {
            let ratio = (node.size_bytes as f32 / parent_bytes as f32).clamp(0.01, 1.0);
            let pct = ratio * 100.0;
            let bar_color = palette[idx % palette.len()];
            let can_drill = node.is_dir && !node.path.as_os_str().is_empty();
            let has_path = !node.path.as_os_str().is_empty();
            let drill_path = node.path.clone();
            let open_path = node.path.clone();
            let copy_path = node.path.display().to_string();
            let row_hover = theme.row_hover;

            let mut name_block = div()
                .id(("radar-row-name", idx))
                .w(px(230.0))
                .flex_shrink_0()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.5))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(13.0))
                        .text_color(if node.is_dir {
                            bar_color
                        } else {
                            theme.text_muted
                        })
                        .child(if node.is_dir {
                            IconName::FolderOpen
                        } else {
                            IconName::Box
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(mono_font)
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_primary)
                        .truncate()
                        .child(SharedString::from(node.name.clone())),
                );
            if can_drill {
                name_block =
                    name_block
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.radar_focus_path = Some(drill_path.clone());
                            cx.notify();
                        }));
            }

            child_rows = child_rows.child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.5))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .hover(move |s| s.bg(row_hover))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(name_block)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(60.0))
                            .h(px(7.0))
                            .rounded(px(SHAPE_XS))
                            .bg(theme.surface_highest)
                            .overflow_hidden()
                            .flex()
                            .flex_row()
                            .child(
                                div()
                                    .h_full()
                                    .flex_grow(ratio)
                                    .flex_basis(px(0.0))
                                    .rounded(px(SHAPE_XS))
                                    .bg(bar_color),
                            )
                            .child(
                                div()
                                    .h_full()
                                    .flex_grow((1.0 - ratio).max(0.0))
                                    .flex_basis(px(0.0)),
                            ),
                    )
                    .child(
                        div()
                            .w(px(116.0))
                            .flex_shrink_0()
                            .text_right()
                            .font_family(mono_font)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .whitespace_nowrap()
                            .child(format!(
                                "{} ({})",
                                format_bytes(node.size_bytes),
                                format_pct(pct)
                            )),
                    )
                    .children(has_path.then(|| {
                        div()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.5))
                            .child(
                                div()
                                    .id(("radar-open-btn", idx))
                                    .h(px(23.0))
                                    .px(px(7.0))
                                    .rounded(px(SHAPE_XS))
                                    .bg(theme.surface_container)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                                    .flex()
                                    .items_center()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_secondary)
                                    .on_click(move |_, _, _| {
                                        Self::open_in_file_manager(&open_path);
                                    })
                                    .child(t(lang, "打开", "Open")),
                            )
                            .child(
                                div()
                                    .id(("radar-copy-btn", idx))
                                    .h(px(23.0))
                                    .px(px(7.0))
                                    .rounded(px(SHAPE_XS))
                                    .bg(theme.surface_container)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                                    .flex()
                                    .items_center()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_secondary)
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_path.clone(),
                                        ));
                                    })
                                    .child(t(lang, "复制路径", "Copy")),
                            )
                    })),
            );
        }

        let mut explorer_card = div()
            .flex_1()
            .min_h_0()
            .p(px(density.card_pad()))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(breadcrumb_row)
            .child(treemap_stage)
            .child(
                div()
                    .id("diag-radar-list-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(child_rows),
            );
        if !theme.is_dark {
            explorer_card = explorer_card.shadow_xs();
        }

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(header_card)
            .child(explorer_card)
            .into_any_element()
    }
}

impl Render for DiagnosticsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vw = f32::from(window.viewport_size().width);
        let density = UiDensity::from_viewport(vw);
        let state = self.telemetry.read(cx);
        let theme = ThemePalette::from_dark(state.dark_mode);
        let lang = state.resolved_language;
        let secondary_sidebar_collapsed = state.secondary_sidebar_collapsed;
        let locks = state.file_locks_cache.clone();
        let locks_count = locks.len();
        let psi = state.latest.psi;
        let cleaner_items = state.cleaner_items.clone();
        let cleaner_scanning = state.cleaner_scanning;
        let cleaner_running = state.cleaner_running;
        let cleaner_last_summary = state.cleaner_last_summary.clone();
        let disk_radar_scan = state.disk_radar_scan.clone();
        let disk_radar_scanning = state.disk_radar_scanning;
        let disk_radar_root = state.disk_radar_root.clone();
        let radar_root_options = list_radar_roots(&state.latest.disks);
        let active_tab = self.active_tab;

        let total_sockets = state.sockets_cache.len();
        let tcp_sockets = state
            .sockets_cache
            .iter()
            .filter(|s| Self::matches_protocol(s.protocol, ProtocolFilter::Tcp))
            .count();
        let udp_sockets = state
            .sockets_cache
            .iter()
            .filter(|s| Self::matches_protocol(s.protocol, ProtocolFilter::Udp))
            .count();

        let filter_lower = self
            .port_filter
            .trim()
            .trim_start_matches(':')
            .to_lowercase();
        let proto_filter = self.protocol_filter;
        let sockets: Vec<NetworkSocketEntry> = state
            .sockets_cache
            .iter()
            .filter(|s| Self::matches_protocol(s.protocol, proto_filter))
            .filter(|s| {
                if filter_lower.is_empty() {
                    return true;
                }
                s.local_port.to_string().contains(&filter_lower)
                    || s.remote_port.to_string().contains(&filter_lower)
                    || s.local_addr.to_lowercase().contains(&filter_lower)
                    || s.remote_addr.to_lowercase().contains(&filter_lower)
                    || s.process_name
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&filter_lower)
            })
            .cloned()
            .collect();

        if !self.cleaner_seeded && !cleaner_scanning && !cleaner_items.is_empty() {
            self.cleaner_selected = cleaner_items
                .iter()
                .filter(|item| item.available && !item.whitelisted && item.default_selected)
                .map(|item| item.id.to_string())
                .collect();
            self.cleaner_seeded = true;
        }

        let cleaner_total_reclaimable: u64 = cleaner_items
            .iter()
            .filter(|item| item.available && !item.whitelisted)
            .map(|item| item.size_bytes)
            .sum();

        if self.active_tab != self.last_active_tab {
            self.last_active_tab = self.active_tab;
            self.subpage_epoch = self.subpage_epoch.wrapping_add(1);
        }

        let show_sidebar = vw >= 860.0 && !secondary_sidebar_collapsed;

        let neutral_badge = (theme.text_muted, theme.surface_high);
        let locks_badge = (locks_count > 0).then(|| {
            (
                locks_count.to_string(),
                theme.status_warning,
                theme.warn_container,
            )
        });
        let accent_fill = theme
            .accent
            .opacity(if theme.is_dark { 0.16 } else { 0.11 });
        let cleaner_badge = if cleaner_total_reclaimable > 0 {
            Some((
                format_bytes(cleaner_total_reclaimable),
                theme.accent,
                accent_fill,
            ))
        } else if cleaner_scanning {
            Some((
                t(lang, "扫描中", "Scanning").to_string(),
                theme.accent,
                accent_fill,
            ))
        } else {
            Some((
                t(lang, "扫描", "Scan").to_string(),
                neutral_badge.0,
                neutral_badge.1,
            ))
        };

        let sidebar = floating_glass_sidebar(200.0, &theme)
            .p(px(8.0))
            .gap(px(8.0))
            .child(
                div()
                    .id("diag-sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(sidebar_section_title(
                                t(lang, "诊断工具", "Diagnostics"),
                                &theme,
                            ))
                            .child(
                                sidebar_nav_row(
                                    "diag-nav-sockets",
                                    IconName::Network,
                                    t(lang, "活跃端口", "Sockets"),
                                    Some((
                                        total_sockets.to_string(),
                                        neutral_badge.0,
                                        neutral_badge.1,
                                    )),
                                    active_tab == DiagnosticsTab::Sockets,
                                    &theme,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.active_tab = DiagnosticsTab::Sockets;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                sidebar_nav_row(
                                    "diag-nav-locks",
                                    IconName::Shield,
                                    t(lang, "文件锁 (lsof)", "File Locks (lsof)"),
                                    locks_badge,
                                    active_tab == DiagnosticsTab::FileLocks,
                                    &theme,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.active_tab = DiagnosticsTab::FileLocks;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                sidebar_nav_row(
                                    "diag-nav-cleaner",
                                    IconName::Trash,
                                    t(lang, "空间清理", "Cleaner"),
                                    cleaner_badge,
                                    active_tab == DiagnosticsTab::Cleaner,
                                    &theme,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.activate_cleaner_tab(cx);
                                    },
                                )),
                            )
                            .child(
                                sidebar_nav_row(
                                    "diag-nav-disk-radar",
                                    IconName::HardDrive,
                                    t(lang, "空间透视", "Disk Radar"),
                                    disk_radar_scan.as_ref().map(|sc| {
                                        (
                                            format_bytes(sc.root.size_bytes),
                                            neutral_badge.0,
                                            neutral_badge.1,
                                        )
                                    }),
                                    active_tab == DiagnosticsTab::DiskRadar,
                                    &theme,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.activate_disk_radar_tab(cx);
                                    },
                                )),
                            )
                            .child(div().h(px(6.0)))
                            .child(sidebar_section_title(
                                t(lang, "传输协议", "Protocol"),
                                &theme,
                            ))
                            .child(
                                sidebar_nav_row(
                                    "diag-proto-all",
                                    IconName::Layers,
                                    t(lang, "全部", "All"),
                                    Some((
                                        total_sockets.to_string(),
                                        neutral_badge.0,
                                        neutral_badge.1,
                                    )),
                                    active_tab == DiagnosticsTab::Sockets
                                        && proto_filter == ProtocolFilter::All,
                                    &theme,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.protocol_filter = ProtocolFilter::All;
                                        this.active_tab = DiagnosticsTab::Sockets;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                sidebar_nav_row(
                                    "diag-proto-tcp",
                                    IconName::Activity,
                                    "TCP",
                                    Some((
                                        tcp_sockets.to_string(),
                                        theme.cpu_blue,
                                        theme.cpu_blue_fill,
                                    )),
                                    active_tab == DiagnosticsTab::Sockets
                                        && proto_filter == ProtocolFilter::Tcp,
                                    &theme,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.protocol_filter = ProtocolFilter::Tcp;
                                        this.active_tab = DiagnosticsTab::Sockets;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                sidebar_nav_row(
                                    "diag-proto-udp",
                                    IconName::Zap,
                                    "UDP",
                                    Some((
                                        udp_sockets.to_string(),
                                        theme.net_cyan,
                                        theme.net_cyan_fill,
                                    )),
                                    active_tab == DiagnosticsTab::Sockets
                                        && proto_filter == ProtocolFilter::Udp,
                                    &theme,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.protocol_filter = ProtocolFilter::Udp;
                                        this.active_tab = DiagnosticsTab::Sockets;
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .child(Self::render_sidebar_psi_card(psi, lang, &theme)),
            );

        let compact_top_bar = (!show_sidebar).then(|| {
            let cleaner_tab_label = if cleaner_total_reclaimable > 0 {
                format!(
                    "{} ({})",
                    t(lang, "空间清理", "Cleaner"),
                    format_bytes(cleaner_total_reclaimable)
                )
            } else {
                t(lang, "空间清理", "Cleaner").to_string()
            };
            let tabs = [
                (
                    DiagnosticsTab::Sockets,
                    IconName::Network,
                    format!(
                        "{} ({})",
                        t(lang, "活跃端口", "Active Ports"),
                        sockets.len()
                    ),
                ),
                (
                    DiagnosticsTab::FileLocks,
                    IconName::Shield,
                    format!("{} ({})", t(lang, "文件锁定位", "File Locks"), locks_count),
                ),
                (DiagnosticsTab::Cleaner, IconName::Trash, cleaner_tab_label),
                (
                    DiagnosticsTab::DiskRadar,
                    IconName::HardDrive,
                    t(lang, "空间透视", "Disk Radar").to_string(),
                ),
            ];
            let tab_ids = [
                DiagnosticsTab::Sockets,
                DiagnosticsTab::FileLocks,
                DiagnosticsTab::Cleaner,
                DiagnosticsTab::DiskRadar,
            ];
            let selected_tab_idx = tab_ids
                .iter()
                .position(|&tab| tab == active_tab)
                .unwrap_or(0);
            let weak_tab = cx.entity().downgrade();

            let mut tab_bar = TabBar::new("diag-compact-tabs")
                .segmented()
                .flex_shrink_0()
                .h(px(30.0))
                .bg(theme.glass_cluster_bg)
                .rounded(px(SHAPE_MD))
                .border_1()
                .border_color(theme.glass_outer_edge)
                .selected_index(selected_tab_idx)
                .on_click(move |ix, _window, cx| {
                    if let Some(&tab) = tab_ids.get(*ix) {
                        let _ = weak_tab.update(cx, |this, cx| {
                            if tab == DiagnosticsTab::Cleaner {
                                this.activate_cleaner_tab(cx);
                            } else if tab == DiagnosticsTab::DiskRadar {
                                this.activate_disk_radar_tab(cx);
                            } else {
                                this.active_tab = tab;
                                cx.notify();
                            }
                        });
                    }
                });
            if !theme.is_dark {
                tab_bar = tab_bar.shadow_xs();
            }

            for (tab, icon, label) in tabs {
                let active = active_tab == tab;
                tab_bar = tab_bar.child(
                    Tab::new().aria_label(label.clone()).child(
                        div()
                            .px(px(2.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.5))
                            .text_size(px(12.0))
                            .whitespace_nowrap()
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.5))
                                    .child(icon),
                            )
                            .child(label),
                    ),
                );
            }

            let mut top_bar = div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(tab_bar);

            if active_tab == DiagnosticsTab::Sockets {
                top_bar = top_bar.child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(self.render_protocol_segmented(lang, &theme, cx))
                        .child(self.render_refresh_sockets_button(lang, &theme, cx)),
                );
            }
            top_bar
        });

        let show_remote = if show_sidebar {
            vw >= 1120.0
        } else {
            vw >= 980.0
        };
        let stage_body = match active_tab {
            DiagnosticsTab::Sockets => {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_sockets_pane(
                        sockets,
                        show_remote,
                        show_sidebar,
                        show_sidebar,
                        lang,
                        &theme,
                        cx,
                    ))
            }
            DiagnosticsTab::FileLocks => {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_file_locks_pane(
                        locks,
                        psi,
                        show_sidebar,
                        true,
                        density,
                        lang,
                        &theme,
                        cx,
                    ))
            }
            DiagnosticsTab::Cleaner => {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_cleaner_pane(
                        &cleaner_items,
                        cleaner_scanning,
                        cleaner_running,
                        cleaner_last_summary.as_ref(),
                        density,
                        lang,
                        &theme,
                        cx,
                    ))
            }
            DiagnosticsTab::DiskRadar => {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_disk_radar_pane(
                        disk_radar_scan.as_ref(),
                        disk_radar_scanning,
                        &disk_radar_root,
                        &radar_root_options,
                        density,
                        lang,
                        &theme,
                        cx,
                    ))
            }
        };
        let stage_body = subpage_transition("diagnostics-subpage", self.subpage_epoch, stage_body);

        let stage = content_stage_sheet(&theme)
            .p(px(density.card_pad()))
            .gap(px(density.section_gap()))
            .children(compact_top_bar)
            .child(stage_body);

        let sidebar_slot = animated_sidebar_slot(
            "diagnostics-sidebar",
            200.0,
            show_sidebar,
            window,
            cx,
            sidebar,
        );

        div()
            .size_full()
            .flex()
            .flex_row()
            .child(sidebar_slot)
            .child(stage)
    }
}
