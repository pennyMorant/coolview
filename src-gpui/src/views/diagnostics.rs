use coolview_core::model::SocketProtocol;
use gpui_kit::{
    Context, ExternalPaths, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::state::TelemetryEntity;
use crate::theme::ThemePalette;

pub struct DiagnosticsView {
    telemetry: TelemetryEntity,
    file_path_input: String,
    port_filter: String,
}

impl DiagnosticsView {
    pub fn new(telemetry: TelemetryEntity) -> Self {
        Self {
            telemetry,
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
}

impl Render for DiagnosticsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.telemetry.read(cx);
        let theme = ThemePalette::from_dark(state.dark_mode);
        let locks = state.file_locks_cache.clone();

        let filter_lower = self
            .port_filter
            .trim()
            .trim_start_matches(':')
            .to_lowercase();
        let sockets: Vec<_> = state
            .sockets_cache
            .iter()
            .filter(|s| {
                if filter_lower.is_empty() {
                    return true;
                }
                s.local_port.to_string().contains(&filter_lower)
                    || s.remote_port.to_string().contains(&filter_lower)
                    || s.process_name
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&filter_lower)
            })
            .cloned()
            .collect();

        let quick_paths = ["/var/log/syslog", "/tmp/coolview.lock", "/home"];

        div()
            .size_full()
            .flex()
            .flex_row()
            .gap(px(12.0))
            // Left: Active TCP/UDP Sockets (Netlink sock_diag)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .rounded(px(14.0))
                    .bg(theme.surface_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(format!("活跃 TCP/UDP 端口与连接 ({})", sockets.len())),
                            )
                            .child(
                                div()
                                    .id("diag-refresh-sockets")
                                    .px(px(10.0))
                                    .py(px(4.0))
                                    .rounded(px(7.0))
                                    .bg(theme.surface_elevated)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_secondary)
                                    .hover(|s| s.bg(theme.row_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.telemetry.update(cx, |s, cx| {
                                            s.refresh_sockets();
                                            cx.notify();
                                        });
                                    }))
                                    .child("刷新 Socket"),
                            ),
                    )
                    .child(
                        div()
                            .id("sockets-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .children(sockets.into_iter().map(|sock| {
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .px(px(10.0))
                                    .py(px(7.0))
                                    .rounded(px(8.0))
                                    .bg(theme.surface_elevated)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(2.0))
                                            .rounded(px(5.0))
                                            .bg(theme.accent_soft)
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.accent)
                                            .child(Self::protocol_label(sock.protocol)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(12.0))
                                            .text_color(theme.text_primary)
                                            .truncate()
                                            .child(format!(
                                                "{}:{} → {}:{}",
                                                sock.local_addr,
                                                sock.local_port,
                                                sock.remote_addr,
                                                sock.remote_port
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(theme.text_muted)
                                            .child(format!(
                                                "{} · {} ({})",
                                                sock.state,
                                                sock.process_name
                                                    .unwrap_or_else(|| "unknown".into()),
                                                sock.pid
                                                    .map(|p| format!("PID {p}"))
                                                    .unwrap_or_else(|| "-".into())
                                            )),
                                    )
                            })),
                    ),
            )
            // Right: File Lock & Open Handle Lookup (with native external drag-and-drop)
            .child(
                div()
                    .id("file-locks-dropzone")
                    .w(px(360.0))
                    .h_full()
                    .rounded(px(14.0))
                    .bg(theme.surface_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .on_drop::<ExternalPaths>(cx.listener(
                        |this, paths: &ExternalPaths, _window, cx| {
                            if let Some(first_path) = paths.paths().first() {
                                let path_str = first_path.to_string_lossy().into_owned();
                                this.file_path_input = path_str.clone();
                                this.telemetry.update(cx, |s, cx| {
                                    s.query_file_locks(&path_str, cx);
                                });
                                cx.notify();
                            }
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child("文件占用与文件锁反查"),
                            )
                            .child(
                                div()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded_full()
                                    .bg(theme.accent_soft)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.accent)
                                    .child("支持直接拖入文件或目录"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child("拖入任意文件/目录，或输入路径后点击查询，反查当前占用进程。"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(10.0))
                                    .py(px(7.0))
                                    .rounded(px(8.0))
                                    .bg(theme.input_bg)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .text_size(px(12.0))
                                    .text_color(theme.text_primary)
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
                                    .px(px(12.0))
                                    .py(px(7.0))
                                    .rounded(px(8.0))
                                    .bg(theme.accent)
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(gpui_kit::hsla(0.0, 0.0, 1.0, 1.0))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let path = this.file_path_input.clone();
                                        this.telemetry.update(cx, |s, cx| {
                                            s.query_file_locks(&path, cx);
                                        });
                                    }))
                                    .child("查询"),
                            ),
                    )
                    .child(div().flex().flex_row().flex_wrap().gap(px(6.0)).children(
                        quick_paths.into_iter().enumerate().map(|(idx, p)| {
                            div()
                                .id(("quick-lock-path", idx))
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded_full()
                                .bg(theme.pill_track_bg)
                                .cursor_pointer()
                                .text_size(px(10.0))
                                .text_color(theme.text_secondary)
                                .hover(|s| s.bg(theme.row_hover))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.file_path_input = p.to_string();
                                    this.telemetry.update(cx, |s, cx| {
                                        s.query_file_locks(p, cx);
                                    });
                                }))
                                .child(p)
                        }),
                    ))
                    .child(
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
                                    .rounded(px(9.0))
                                    .bg(theme.surface_elevated)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.text_primary)
                                                    .child(format!(
                                                        "{} (PID {})",
                                                        lock.process_name, lock.id.pid
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.0))
                                                    .text_color(theme.disk_amber)
                                                    .child(SharedString::from(lock.lock_mode)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(theme.text_muted)
                                            .child(format!(
                                                "{} · {}",
                                                lock.fd_or_map, lock.matched_path
                                            )),
                                    )
                            })),
                    ),
            )
    }
}
