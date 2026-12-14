use coolview_app::AppLanguage;
use coolview_core::model::{FileLockMatch, NetworkSocketEntry, PsiMetrics, SocketProtocol};
use coolview_view_logic::format_pct;
use gpui_kit::{
    Context, ExternalPaths, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    assets::IconName, div, px,
};

use crate::i18n::t;
use crate::state::TelemetryEntity;
use crate::theme::{SHAPE_MD, SHAPE_SM, SHAPE_XS, ThemePalette, UiDensity, mono_font_family};
use crate::widgets::macos_chrome::{
    content_stage_sheet, floating_glass_sidebar, glass_slider_bg, sidebar_nav_row,
    sidebar_section_title,
};
use crate::widgets::micro_bar::full_width_bar;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiagnosticsTab {
    Sockets,
    FileLocks,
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
    protocol_filter: ProtocolFilter,
    file_path_input: String,
    port_filter: String,
}

impl DiagnosticsView {
    pub fn new(telemetry: TelemetryEntity) -> Self {
        Self {
            telemetry,
            active_tab: DiagnosticsTab::Sockets,
            protocol_filter: ProtocolFilter::All,
            file_path_input: "/var/log/syslog".into(),
            port_filter: String::new(),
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
        let hover_bg = theme.row_hover;
        let text_primary = theme.text_primary;
        let transparent = theme.transparent;

        div()
            .flex()
            .flex_row()
            .items_center()
            .p(px(2.0))
            .gap(px(2.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.glass_cluster_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .children(
                proto_chips
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (pf, label))| {
                        let active = current_proto == pf;
                        let mut chip = div()
                            .id(("diag-proto-chip", idx))
                            .h(px(24.0))
                            .px(px(9.0))
                            .rounded(px(SHAPE_SM))
                            .border_1()
                            .border_color(if active {
                                theme.border_subtle
                            } else {
                                transparent
                            })
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.5))
                            .whitespace_nowrap()
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if active {
                                theme.text_primary
                            } else {
                                theme.text_secondary
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.protocol_filter = pf;
                                this.active_tab = DiagnosticsTab::Sockets;
                                cx.notify();
                            }));

                        if active {
                            chip = chip.bg(glass_slider_bg(theme));
                            if !theme.is_dark {
                                chip = chip.shadow_xs();
                            }
                        } else {
                            chip = chip.hover(move |s| s.bg(hover_bg).text_color(text_primary));
                        }

                        chip.child(label)
                    }),
            )
    }

    fn render_refresh_sockets_button(
        &self,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let refresh_hover = theme.surface_highest;
        let hover_border_strong = theme.border_strong;
        div()
            .id("diag-refresh-sockets")
            .h(px(28.0))
            .px(px(10.0))
            .rounded(px(SHAPE_SM))
            .bg(theme.secondary_container)
            .border_1()
            .border_color(theme.border_subtle)
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.on_secondary_container)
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
        let inspect_hover_bg = theme.primary_container;
        let inspect_hover_fg = theme.on_primary_container;
        let inspect_hover_border = theme
            .accent
            .opacity(if theme.is_dark { 0.28 } else { 0.22 });
        let kill_hover_bg = theme.danger.opacity(0.16);
        let kill_hover_fg = theme.danger;
        let kill_hover_border = theme
            .danger
            .opacity(if theme.is_dark { 0.32 } else { 0.26 });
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
                    .w(px(172.0))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .child(t(lang, "归属进程", "Process")),
            )
            .child(
                div()
                    .w(px(64.0))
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
                .border_color(theme.border_subtle)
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
                        .h(px(38.0))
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
                                        .w(px(46.0))
                                        .h(px(20.0))
                                        .rounded(px(SHAPE_XS))
                                        .bg(proto_bg)
                                        .border_1()
                                        .border_color(proto_border)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .font_family(mono_font)
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(proto_fg)
                                        .whitespace_nowrap()
                                        .child(Self::protocol_label(sock.protocol)),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .font_family(mono_font)
                                .text_size(px(12.5))
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_color(theme.text_secondary)
                                        .truncate()
                                        .child(SharedString::from(sock.local_addr)),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .whitespace_nowrap()
                                        .child(format!(":{}", sock.local_port)),
                                ),
                        );

                    if show_remote_col {
                        row = row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .font_family(mono_font)
                                .text_size(px(12.5))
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
                                    .h(px(20.0))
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
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(st_dot),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .font_family(mono_font)
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(st_fg)
                                            .truncate()
                                            .child(SharedString::from(sock.state)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w(px(172.0))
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
                                    .px(px(5.5))
                                    .py(px(1.0))
                                    .rounded(px(SHAPE_XS))
                                    .bg(theme.surface_container)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .font_family(mono_font)
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .whitespace_nowrap()
                                    .child(SharedString::from(pid_label)),
                            ),
                    )
                    .child(match sock.pid {
                        Some(pid) => {
                            let inspect_telemetry = telemetry.clone();
                            let kill_telemetry = telemetry.clone();
                            div()
                                .w(px(64.0))
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_end()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .id(("sock-inspect", row_idx))
                                        .w(px(24.0))
                                        .h(px(24.0))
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
                                        .w(px(24.0))
                                        .h(px(24.0))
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
        let mono_font = mono_font_family();

        let metric_row = |label: &'static str, val: f32, color: Hsla| {
            let ratio = (val / 25.0).clamp(0.0, 1.0);
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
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
                                .gap(px(5.0))
                                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(color))
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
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
                .child(full_width_bar(ratio, color, theme.pill_track_bg, 3.5))
        };

        div()
            .flex_shrink_0()
            .p(px(9.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .gap(px(6.5))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(4.0))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(6.0))
                                    .h(px(6.0))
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
                                    .child(t(lang, "PSI 压力", "Linux PSI")),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(SHAPE_XS))
                            .bg(psi_bg)
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(psi_fg)
                            .whitespace_nowrap()
                            .child(psi_status),
                    ),
            )
            .child(metric_row("CPU", psi.cpu_some_avg10, theme.cpu_blue))
            .child(metric_row("MEM", psi.mem_some_avg10, theme.mem_violet))
            .child(metric_row("I/O", psi.io_some_avg10, theme.disk_amber))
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
                                theme.primary_container,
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
                            .bg(theme.primary_container)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.on_primary_container)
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
                            .px(px(11.0))
                            .rounded(px(SHAPE_SM))
                            .bg(card_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .items_center()
                            .font_family(mono_font_family())
                            .text_size(px(12.5))
                            .text_color(theme.text_primary)
                            .truncate()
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
                            .child(SharedString::from(self.file_path_input.clone())),
                    )
                    .child(
                        div()
                            .id("diag-query-locks")
                            .h(px(34.0))
                            .px(px(14.0))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.accent)
                            .border_1()
                            .border_color(theme.accent)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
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
                            .child(t(lang, "查询", "Query")),
                    ),
            )
            // Quick-path 8px chips
            .child(div().flex().flex_row().flex_wrap().gap(px(6.0)).children(
                quick_paths.into_iter().enumerate().map(|(idx, p)| {
                    let is_active = active_input == p;
                    let mut chip = div()
                        .id(("quick-lock-path", idx))
                        .px(px(9.0))
                        .py(px(3.5))
                        .rounded(px(SHAPE_SM))
                        .bg(if is_active {
                            theme.secondary_container
                        } else {
                            card_bg
                        })
                        .border_1()
                        .border_color(if is_active {
                            theme.border_strong
                        } else {
                            theme.border_subtle
                        })
                        .cursor_pointer()
                        .font_family(mono_font_family())
                        .text_size(px(11.5))
                        .whitespace_nowrap()
                        .font_weight(if is_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_active {
                            theme.on_secondary_container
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
                .bg(card_bg)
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
                        .opacity(if theme.is_dark { 0.08 } else { 0.06 });
                    let ring_border = theme
                        .accent
                        .opacity(if theme.is_dark { 0.22 } else { 0.16 });
                    let badge_border =
                        theme
                            .accent
                            .opacity(if theme.is_dark { 0.30 } else { 0.22 });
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
                                .bg(theme.primary_container)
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
                        .p(px(density.card_pad()))
                        .rounded(px(SHAPE_MD))
                        .bg(card_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .hover(move |s| s.bg(hover_bg).border_color(hover_border_strong))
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
                                                .px(px(5.5))
                                                .py(px(1.0))
                                                .rounded(px(SHAPE_XS))
                                                .bg(theme.surface_container)
                                                .border_1()
                                                .border_color(theme.border_subtle)
                                                .font_family(mono_font_family())
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .whitespace_nowrap()
                                                .child(format!("PID {}", lock.id.pid)),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(7.0))
                                        .py(px(1.5))
                                        .rounded(px(SHAPE_XS))
                                        .bg(theme.warn_container)
                                        .border_1()
                                        .border_color(
                                            theme.status_warning.opacity(if theme.is_dark {
                                                0.22
                                            } else {
                                                0.18
                                            }),
                                        )
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.status_warning)
                                        .whitespace_nowrap()
                                        .child(SharedString::from(lock.lock_mode)),
                                ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .font_family(mono_font_family())
                                .text_size(px(11.5))
                                .text_color(theme.text_muted)
                                .truncate()
                                .child(format!("{} · {}", lock.fd_or_map, lock.matched_path)),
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

        let show_sidebar = vw >= 860.0 && !secondary_sidebar_collapsed;

        if show_sidebar {
            let show_remote = vw >= 1120.0;
            let neutral_badge = (theme.text_muted, theme.surface_high);
            let locks_badge = (locks_count > 0).then(|| {
                (
                    locks_count.to_string(),
                    theme.status_warning,
                    theme.warn_container,
                )
            });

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

            let stage_body = match active_tab {
                DiagnosticsTab::Sockets => {
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(self.render_sockets_pane(
                            sockets,
                            show_remote,
                            true,
                            true,
                            lang,
                            &theme,
                            cx,
                        ))
                }
                DiagnosticsTab::FileLocks => div().flex_1().min_h_0().flex().child(
                    self.render_file_locks_pane(locks, psi, true, true, density, lang, &theme, cx),
                ),
            };

            let stage = content_stage_sheet(&theme)
                .p(px(density.card_pad()))
                .gap(px(density.section_gap()))
                .child(stage_body);

            div()
                .size_full()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .child(sidebar)
                .child(stage)
        } else {
            // Compact or collapsed secondary sidebar: full-width content stage with macOS 27 segmented controls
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
            ];
            let hover_bg = theme.row_hover;
            let text_primary = theme.text_primary;
            let transparent = theme.transparent;

            let mut top_bar =
                div()
                    .flex_shrink_0()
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
                            .items_center()
                            .p(px(2.0))
                            .gap(px(2.0))
                            .rounded(px(SHAPE_MD))
                            .bg(theme.glass_cluster_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .children(tabs.into_iter().enumerate().map(
                                |(idx, (tab, icon, label))| {
                                    let active = active_tab == tab;
                                    let mut seg = div()
                                        .id(("diag-tab", idx))
                                        .h(px(26.0))
                                        .px(px(10.0))
                                        .rounded(px(SHAPE_SM))
                                        .border_1()
                                        .border_color(if active {
                                            theme.border_subtle
                                        } else {
                                            transparent
                                        })
                                        .cursor_pointer()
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
                                        .text_color(if active {
                                            theme.text_primary
                                        } else {
                                            theme.text_secondary
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.active_tab = tab;
                                            cx.notify();
                                        }));

                                    if active {
                                        seg = seg.bg(glass_slider_bg(&theme));
                                        if !theme.is_dark {
                                            seg = seg.shadow_xs();
                                        }
                                    } else {
                                        seg = seg.hover(move |s| {
                                            s.bg(hover_bg).text_color(text_primary)
                                        });
                                    }
                                    seg.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(12.5))
                                            .child(icon),
                                    )
                                    .child(label)
                                },
                            )),
                    );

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

            let show_remote = vw >= 980.0;
            let body = match active_tab {
                DiagnosticsTab::Sockets => {
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(self.render_sockets_pane(
                            sockets,
                            show_remote,
                            false,
                            false,
                            lang,
                            &theme,
                            cx,
                        ))
                }
                DiagnosticsTab::FileLocks => div().flex_1().min_h_0().flex().child(
                    self.render_file_locks_pane(locks, psi, false, true, density, lang, &theme, cx),
                ),
            };

            content_stage_sheet(&theme)
                .p(px(density.card_pad()))
                .gap(px(density.section_gap()))
                .child(top_bar)
                .child(body)
        }
    }
}
