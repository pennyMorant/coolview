use coolview_app::ServiceAction;
use coolview_core::model::ServiceScope;
use coolview_view_logic::format_bytes;
use gpui_kit::{
    Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::state::TelemetryEntity;
use crate::theme::ThemePalette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServicesTab {
    SystemdUnits,
    Autostart,
}

pub struct ServicesView {
    telemetry: TelemetryEntity,
    active_tab: ServicesTab,
}

impl ServicesView {
    pub fn new(telemetry: TelemetryEntity) -> Self {
        Self {
            telemetry,
            active_tab: ServicesTab::SystemdUnits,
        }
    }
}

impl Render for ServicesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.telemetry.read(cx);
        let theme = ThemePalette::from_dark(state.dark_mode);
        let units = state.services_cache.clone();
        let startups = state.startup_cache.clone();

        let tabs = [
            (
                ServicesTab::SystemdUnits,
                format!("systemd 服务 ({})", units.len()),
            ),
            (
                ServicesTab::Autostart,
                format!("XDG 开机自启 ({})", startups.len()),
            ),
        ];

        let active_tab = self.active_tab;

        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(2.0))
                    .p(px(3.0))
                    .rounded(px(10.0))
                    .bg(theme.pill_track_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .children(tabs.into_iter().enumerate().map(|(idx, (tab, label))| {
                        let active = active_tab == tab;
                        div()
                            .id(("svc-tab", idx))
                            .px(px(12.0))
                            .py(px(5.0))
                            .rounded(px(7.0))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .bg(if active {
                                theme.pill_active_bg
                            } else {
                                gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
                            })
                            .text_color(if active {
                                theme.text_primary
                            } else {
                                theme.text_secondary
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.active_tab = tab;
                                cx.notify();
                            }))
                            .child(label)
                    })),
            )
            .child(
                div()
                    .id("svc-refresh-btn")
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .bg(theme.surface_elevated)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(theme.text_primary)
                    .hover(|s| s.bg(theme.row_hover))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.telemetry.update(cx, |s, cx| {
                            s.refresh_services();
                            cx.notify();
                        });
                    }))
                    .child("刷新列表"),
            );

        let body = match active_tab {
            ServicesTab::SystemdUnits => div()
                .id("services-list-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .rounded(px(14.0))
                .bg(theme.surface_bg)
                .border_1()
                .border_color(theme.border_subtle)
                .p(px(10.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(units.into_iter().enumerate().map(|(idx, unit)| {
                    let is_active = unit.active_state == "active";
                    let status_color = if is_active {
                        theme.status_healthy
                    } else if unit.active_state == "failed" {
                        theme.status_critical
                    } else {
                        theme.text_muted
                    };
                    let scope_label = match unit.scope {
                        ServiceScope::System => "System",
                        ServiceScope::User => "User",
                    };
                    let unit_name_start = unit.name.clone();
                    let unit_name_stop = unit.name.clone();
                    let unit_name_restart = unit.name.clone();
                    let scope = unit.scope;

                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_elevated)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .gap(px(12.0))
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
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_primary)
                                                .child(SharedString::from(unit.name.clone())),
                                        )
                                        .child(
                                            div()
                                                .px(px(6.0))
                                                .py(px(1.0))
                                                .rounded(px(5.0))
                                                .bg(theme.pill_track_bg)
                                                .text_size(px(10.0))
                                                .text_color(theme.text_muted)
                                                .child(scope_label),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(status_color)
                                                .child(format!(
                                                    "{} ({})",
                                                    unit.active_state, unit.sub_state
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .truncate()
                                        .child(format!(
                                            "{}{}",
                                            unit.description,
                                            unit.memory_bytes
                                                .map(|m| format!(" · 内存 {}", format_bytes(m)))
                                                .unwrap_or_default()
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .id(("svc-start", idx))
                                        .px(px(9.0))
                                        .py(px(4.0))
                                        .rounded(px(6.0))
                                        .bg(theme.status_healthy_bg)
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .text_color(theme.status_healthy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.telemetry.update(cx, |s, cx| {
                                                s.control_service(
                                                    &unit_name_start,
                                                    scope,
                                                    ServiceAction::Start,
                                                    cx,
                                                );
                                            });
                                        }))
                                        .child("启动"),
                                )
                                .child(
                                    div()
                                        .id(("svc-restart", idx))
                                        .px(px(9.0))
                                        .py(px(4.0))
                                        .rounded(px(6.0))
                                        .bg(theme.accent_soft)
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .text_color(theme.accent)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.telemetry.update(cx, |s, cx| {
                                                s.control_service(
                                                    &unit_name_restart,
                                                    scope,
                                                    ServiceAction::Restart,
                                                    cx,
                                                );
                                            });
                                        }))
                                        .child("重启"),
                                )
                                .child(
                                    div()
                                        .id(("svc-stop", idx))
                                        .px(px(9.0))
                                        .py(px(4.0))
                                        .rounded(px(6.0))
                                        .bg(theme.danger_soft)
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .text_color(theme.danger)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.telemetry.update(cx, |s, cx| {
                                                s.control_service(
                                                    &unit_name_stop,
                                                    scope,
                                                    ServiceAction::Stop,
                                                    cx,
                                                );
                                            });
                                        }))
                                        .child("停止"),
                                ),
                        )
                })),
            ServicesTab::Autostart => div()
                .id("autostart-list-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .rounded(px(14.0))
                .bg(theme.surface_bg)
                .border_1()
                .border_color(theme.border_subtle)
                .p(px(10.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(startups.into_iter().map(|entry| {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_elevated)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child(SharedString::from(entry.name)),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child(format!("{} · {}", entry.exec, entry.source_path)),
                                ),
                        )
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded_full()
                                .bg(if entry.enabled {
                                    theme.status_healthy_bg
                                } else {
                                    theme.pill_track_bg
                                })
                                .text_size(px(11.0))
                                .text_color(if entry.enabled {
                                    theme.status_healthy
                                } else {
                                    theme.text_muted
                                })
                                .child(if entry.enabled {
                                    "已启用"
                                } else {
                                    "已禁用"
                                }),
                        )
                })),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(header)
            .child(body)
    }
}
