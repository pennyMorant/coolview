use coolview_core::model::{FileLockMatch, NetworkSocketEntry, SocketProtocol};
use gpui_kit::{
    Context, ExternalPaths, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::state::TelemetryEntity;
use crate::theme::{SHAPE_LG, SHAPE_MD, SHAPE_SM, ThemePalette};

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

    fn protocol_label(proto: SocketProtocol) -> &'static str {
        match proto {
            SocketProtocol::Tcp => "TCP",
            SocketProtocol::Tcp6 => "TCP6",
            SocketProtocol::Udp => "UDP",
            SocketProtocol::Udp6 => "UDP6",
        }
    }

    fn matches_protocol(proto: SocketProtocol, filter: ProtocolFilter) -> bool {
        match filter {
            ProtocolFilter::All => true,
            ProtocolFilter::Tcp => matches!(proto, SocketProtocol::Tcp | SocketProtocol::Tcp6),
            ProtocolFilter::Udp => matches!(proto, SocketProtocol::Udp | SocketProtocol::Udp6),
        }
    }

    fn render_sockets_card(
        &self,
        sockets: Vec<NetworkSocketEntry>,
        show_remote_col: bool,
        show_title: bool,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = sockets.len();
        let hover_bg = theme.row_hover;
        let current_proto = self.protocol_filter;
        let proto_chips = [
            (ProtocolFilter::All, "全部"),
            (ProtocolFilter::Tcp, "TCP"),
            (ProtocolFilter::Udp, "UDP"),
        ];

        let mut header = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0));

        let mut left_header = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0));

        if show_title {
            left_header = left_header.child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child(format!("活跃端口 ({count})")),
            );
        }

        left_header = left_header.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .children(
                    proto_chips
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (pf, label))| {
                            let active = current_proto == pf;
                            let mut chip = div()
                                .id(("diag-proto-chip", idx))
                                .px(px(9.0))
                                .py(px(3.5))
                                .rounded(px(SHAPE_SM))
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .whitespace_nowrap()
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .bg(if active {
                                    theme.secondary_container
                                } else {
                                    theme.surface_high
                                })
                                .text_color(if active {
                                    theme.on_secondary_container
                                } else {
                                    theme.text_secondary
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.protocol_filter = pf;
                                    cx.notify();
                                }));

                            if !active {
                                chip = chip
                                    .border_1()
                                    .border_color(theme.outline_variant)
                                    .hover(move |s| s.bg(hover_bg));
                            }

                            chip.child(if active {
                                format!("✓ {label}")
                            } else {
                                label.to_string()
                            })
                        }),
                ),
        );

        header = header.child(left_header).child(
            div()
                .id("diag-refresh-sockets")
                .px(px(12.0))
                .py(px(5.0))
                .rounded_full()
                .bg(theme.secondary_container)
                .cursor_pointer()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.on_secondary_container)
                .whitespace_nowrap()
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.telemetry.update(cx, |s, cx| {
                        s.refresh_sockets();
                        cx.notify();
                    });
                }))
                .child("刷新 Socket"),
        );

        let mut col_header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(6.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.surface_highest)
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text_secondary)
            .child(div().w(px(52.0)).flex_shrink_0().child("协议"))
            .child(div().flex_1().min_w_0().child("本地地址:端口"));

        if show_remote_col {
            col_header = col_header.child(div().flex_1().min_w_0().child("远端地址:端口"));
        }

        col_header = col_header
            .child(div().w(px(76.0)).flex_shrink_0().child("状态"))
            .child(div().w(px(140.0)).flex_shrink_0().child("归属进程"));

        let list_el = if sockets.is_empty() {
            div()
                .id("sockets-scroll")
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child("没有匹配的活跃网络套接字")
        } else {
            div()
                .id("sockets-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .children(sockets.into_iter().map(|sock| {
                    let is_listen = sock.state.eq_ignore_ascii_case("LISTEN");
                    let (st_fg, st_bg) = if is_listen {
                        (theme.status_healthy, theme.status_healthy_bg)
                    } else {
                        (theme.text_secondary, theme.surface_highest)
                    };
                    let proc_label = format!(
                        "{} ({})",
                        sock.process_name.unwrap_or_else(|| "unknown".into()),
                        sock.pid
                            .map(|p| format!("PID {p}"))
                            .unwrap_or_else(|| "-".into())
                    );

                    let mut row = div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_high)
                        .child(
                            div().w(px(52.0)).flex_shrink_0().child(
                                div()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.primary_container)
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.on_primary_container)
                                    .whitespace_nowrap()
                                    .child(Self::protocol_label(sock.protocol)),
                            ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.0))
                                .text_color(theme.text_primary)
                                .truncate()
                                .child(format!("{}:{}", sock.local_addr, sock.local_port)),
                        );

                    if show_remote_col {
                        row = row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.0))
                                .text_color(theme.text_secondary)
                                .truncate()
                                .child(format!("{}:{}", sock.remote_addr, sock.remote_port)),
                        );
                    }

                    row.child(
                        div().w(px(76.0)).flex_shrink_0().child(
                            div()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(SHAPE_SM))
                                .bg(st_bg)
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(st_fg)
                                .truncate()
                                .child(SharedString::from(sock.state)),
                        ),
                    )
                    .child(
                        div()
                            .w(px(140.0))
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .truncate()
                            .child(proc_label),
                    )
                }))
        };

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(header)
            .child(col_header)
            .child(list_el)
    }

    fn render_file_locks_card(
        &self,
        locks: Vec<FileLockMatch>,
        show_title: bool,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let quick_paths = ["/var/log/syslog", "/tmp/coolview.lock", "/home"];
        let hover_bg = theme.row_hover;

        let mut card = div()
            .id("file-locks-dropzone")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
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

        if show_title {
            card = card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("文件锁与句柄定位"),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.5))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.primary_container)
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.on_primary_container)
                            .whitespace_nowrap()
                            .child("支持拖入文件或目录"),
                    ),
            );
        }

        card = card
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child("拖入任意文件/目录，或输入路径后点击查询，反查当前占用进程。"),
            )
            // MD3 Full-Stadium Search Input & Filled Action Pill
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
                            .px(px(14.0))
                            .py(px(7.0))
                            .rounded_full()
                            .bg(theme.surface_high)
                            .border_1()
                            .border_color(theme.outline_variant)
                            .text_size(px(12.0))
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
                            .px(px(16.0))
                            .py(px(7.0))
                            .rounded_full()
                            .bg(theme.accent)
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if theme.is_dark {
                                theme.surface_lowest
                            } else {
                                gpui_kit::hsla(0.0, 0.0, 1.0, 1.0)
                            })
                            .whitespace_nowrap()
                            .on_click(cx.listener(|this, _, _, cx| {
                                let path = this.file_path_input.clone();
                                this.telemetry.update(cx, |s, cx| {
                                    s.query_file_locks(&path, cx);
                                });
                            }))
                            .child("查询"),
                    ),
            )
            // MD3 8px Suggestion Chips
            .child(div().flex().flex_row().flex_wrap().gap(px(6.0)).children(
                quick_paths.into_iter().enumerate().map(|(idx, p)| {
                    div()
                        .id(("quick-lock-path", idx))
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_high)
                        .border_1()
                        .border_color(theme.outline_variant)
                        .cursor_pointer()
                        .text_size(px(10.5))
                        .text_color(theme.text_secondary)
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.file_path_input = p.to_string();
                            this.telemetry.update(cx, |s, cx| {
                                s.query_file_locks(p, cx);
                            });
                        }))
                        .child(p)
                }),
            ));

        let locks_list = if locks.is_empty() {
            div()
                .id("file-locks-scroll")
                .flex_1()
                .min_h_0()
                .rounded(px(SHAPE_MD))
                .bg(theme.surface_lowest)
                .border_1()
                .border_color(theme.outline_variant)
                .flex()
                .items_center()
                .justify_center()
                .p(px(16.0))
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child("拖入文件到此处或点击上方查询按钮定位占用进程")
        } else {
            div()
                .id("file-locks-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(locks.into_iter().map(|lock| {
                    div()
                        .p(px(10.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_high)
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
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .truncate()
                                        .child(format!(
                                            "{} (PID {})",
                                            lock.process_name, lock.id.pid
                                        )),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(7.0))
                                        .py(px(2.0))
                                        .rounded(px(SHAPE_SM))
                                        .bg(theme.warn_container)
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.status_warning)
                                        .child(SharedString::from(lock.lock_mode)),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .truncate()
                                .child(format!("{} · {}", lock.fd_or_map, lock.matched_path)),
                        )
                }))
        };

        card.child(locks_list)
    }
}

impl Render for DiagnosticsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vw = f32::from(window.viewport_size().width);
        let state = self.telemetry.read(cx);
        let theme = ThemePalette::from_dark(state.dark_mode);
        let locks = state.file_locks_cache.clone();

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

        if vw >= 1020.0 {
            // XL / L: Dual-column side-by-side layout
            let is_xl = vw >= 1440.0;
            let sockets_card = self.render_sockets_card(sockets, is_xl, true, &theme, cx);
            let locks_card = self.render_file_locks_card(locks, true, &theme, cx);

            if is_xl {
                div()
                    .size_full()
                    .flex()
                    .flex_row()
                    .gap(px(14.0))
                    .child(sockets_card)
                    .child(locks_card)
            } else {
                div()
                    .size_full()
                    .flex()
                    .flex_row()
                    .gap(px(14.0))
                    .child(sockets_card)
                    .child(
                        div()
                            .w(px(420.0))
                            .flex_shrink_0()
                            .h_full()
                            .min_h_0()
                            .flex()
                            .child(locks_card),
                    )
            }
        } else {
            // M / S: Single-column view with official MD3 Segmented Button at top
            let tabs = [
                (
                    DiagnosticsTab::Sockets,
                    format!("活跃端口 ({})", sockets.len()),
                ),
                (DiagnosticsTab::FileLocks, "文件锁定位".to_string()),
            ];
            let active_tab = self.active_tab;
            let hover_bg = theme.row_hover;
            let last_idx = tabs.len().saturating_sub(1);

            let top_segmented = div().flex().flex_row().items_center().child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .rounded_full()
                    .overflow_hidden()
                    .bg(theme.surface_container)
                    .border_1()
                    .border_color(theme.outline_variant)
                    .children(tabs.into_iter().enumerate().map(|(idx, (tab, label))| {
                        let active = active_tab == tab;
                        let mut seg = div()
                            .id(("diag-tab", idx))
                            .px(px(14.0))
                            .py(px(6.0))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .whitespace_nowrap()
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .bg(if active {
                                theme.secondary_container
                            } else {
                                gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
                            })
                            .text_color(if active {
                                theme.on_secondary_container
                            } else {
                                theme.text_secondary
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.active_tab = tab;
                                cx.notify();
                            }));

                        if !active {
                            seg = seg.hover(move |s| s.bg(hover_bg));
                        }
                        if idx < last_idx {
                            seg = seg.border_r_1().border_color(theme.outline_variant);
                        }
                        seg.child(if active {
                            format!("✓ {label}")
                        } else {
                            label
                        })
                    })),
            );

            let body = match active_tab {
                DiagnosticsTab::Sockets => div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_sockets_card(sockets, false, false, &theme, cx)),
                DiagnosticsTab::FileLocks => div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_file_locks_card(locks, false, &theme, cx)),
            };

            div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(top_segmented)
                .child(body)
        }
    }
}
