use coolview_app::ServiceAction;
use coolview_core::model::{ServiceScope, StartupEntry, SystemdUnit};
use coolview_view_logic::format_bytes;
use gpui_kit::{
    Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::state::TelemetryEntity;
use crate::theme::{SHAPE_LG, SHAPE_MD, SHAPE_SM, ThemePalette};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServicesTab {
    SystemdUnits,
    Autostart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServiceUnitFilter {
    All,
    Active,
    Failed,
    UserOnly,
}

pub struct ServicesView {
    telemetry: TelemetryEntity,
    active_tab: ServicesTab,
    unit_filter: ServiceUnitFilter,
    search_query: String,
}

impl ServicesView {
    pub fn new(telemetry: TelemetryEntity) -> Self {
        Self {
            telemetry,
            active_tab: ServicesTab::SystemdUnits,
            unit_filter: ServiceUnitFilter::All,
            search_query: String::new(),
        }
    }

    pub fn set_search(&mut self, query: String, cx: &mut Context<Self>) {
        self.search_query = query;
        cx.notify();
    }

    fn render_filter_chips(
        &self,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let filters = [
            (ServiceUnitFilter::All, "全部"),
            (ServiceUnitFilter::Active, "运行中"),
            (ServiceUnitFilter::Failed, "异常失败"),
            (ServiceUnitFilter::UserOnly, "用户级"),
        ];
        let current = self.unit_filter;
        let hover_bg = theme.row_hover;

        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .children(
                filters
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (filter, label))| {
                        let active = current == filter;
                        let mut chip = div()
                            .id(("svc-filter-chip", idx))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(SHAPE_SM))
                            .cursor_pointer()
                            .text_size(px(11.5))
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
                                this.unit_filter = filter;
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
            )
    }

    fn render_refresh_button(
        &self,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover_bg = theme.row_hover;
        div()
            .id("svc-refresh-btn")
            .px(px(14.0))
            .py(px(6.0))
            .rounded_full()
            .bg(theme.secondary_container)
            .cursor_pointer()
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.on_secondary_container)
            .whitespace_nowrap()
            .hover(move |s| s.bg(hover_bg))
            .on_click(cx.listener(|this, _, _, cx| {
                this.telemetry.update(cx, |s, cx| {
                    s.refresh_services();
                    cx.notify();
                });
            }))
            .child("刷新列表")
    }

    fn render_systemd_card(
        &self,
        units: Vec<SystemdUnit>,
        show_header_title: bool,
        show_refresh: bool,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let count = units.len();
        let mut top_bar = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0));

        if show_header_title {
            top_bar = top_bar.child(
                div().flex().flex_row().items_center().gap(px(8.0)).child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(format!("systemd 服务 ({count})")),
                ),
            );
        }

        let mut right_tools = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(self.render_filter_chips(theme, cx));

        if show_refresh {
            right_tools = right_tools.child(self.render_refresh_button(theme, cx));
        }
        top_bar = top_bar.child(right_tools);

        let list_body = if units.is_empty() {
            div()
                .id("services-list-scroll")
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child("没有匹配的 systemd 服务单元")
        } else {
            div()
                .id("services-list-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(units.into_iter().enumerate().map(|(idx, unit)| {
                    let is_active = unit.active_state == "active";
                    let is_failed = unit.active_state == "failed";
                    let (status_fg, status_bg) = if is_active {
                        (theme.status_healthy, theme.status_healthy_bg)
                    } else if is_failed {
                        (theme.status_critical, theme.err_container)
                    } else {
                        (theme.text_muted, theme.surface_highest)
                    };
                    let scope_label = match unit.scope {
                        ServiceScope::System => "system",
                        ServiceScope::User => "user",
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
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_high)
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .min_w_0()
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_primary)
                                                .truncate()
                                                .child(SharedString::from(unit.name.clone())),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(6.0))
                                                .py(px(1.5))
                                                .rounded(px(SHAPE_SM))
                                                .bg(theme.surface_highest)
                                                .text_size(px(10.0))
                                                .text_color(theme.text_secondary)
                                                .whitespace_nowrap()
                                                .child(scope_label),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(6.0))
                                                .py(px(1.5))
                                                .rounded(px(SHAPE_SM))
                                                .bg(status_bg)
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(status_fg)
                                                .whitespace_nowrap()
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
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .id(("svc-start", idx))
                                        .px(px(11.0))
                                        .py(px(4.5))
                                        .rounded_full()
                                        .bg(theme.status_healthy_bg)
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.status_healthy)
                                        .whitespace_nowrap()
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
                                        .px(px(11.0))
                                        .py(px(4.5))
                                        .rounded_full()
                                        .bg(theme.primary_container)
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.on_primary_container)
                                        .whitespace_nowrap()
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
                                        .px(px(11.0))
                                        .py(px(4.5))
                                        .rounded_full()
                                        .bg(theme.err_container)
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.danger)
                                        .whitespace_nowrap()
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
            .child(top_bar)
            .child(list_body)
    }

    fn render_autostart_card(
        &self,
        startups: Vec<StartupEntry>,
        show_header_title: bool,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        let count = startups.len();
        let mut card = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(10.0));

        if show_header_title {
            card = card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(format!("XDG 开机自启 ({count})")),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.5))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.surface_high)
                            .text_size(px(10.5))
                            .text_color(theme.text_muted)
                            .child("autostart"),
                    ),
            );
        }

        let list = if startups.is_empty() {
            div()
                .id("autostart-list-scroll")
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child("没有匹配的开机自启项")
        } else {
            div()
                .id("autostart-list-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(startups.into_iter().map(|entry| {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_high)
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
                                        .child(SharedString::from(entry.name)),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .truncate()
                                        .child(format!("{} · {}", entry.exec, entry.source_path)),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(SHAPE_SM))
                                .bg(if entry.enabled {
                                    theme.status_healthy_bg
                                } else {
                                    theme.surface_highest
                                })
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if entry.enabled {
                                    theme.status_healthy
                                } else {
                                    theme.text_muted
                                })
                                .whitespace_nowrap()
                                .child(if entry.enabled {
                                    "已启用"
                                } else {
                                    "已禁用"
                                }),
                        )
                }))
        };

        card.child(list)
    }
}

impl Render for ServicesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vw = f32::from(window.viewport_size().width);
        let state = self.telemetry.read(cx);
        let theme = ThemePalette::from_dark(state.dark_mode);
        let search_lower = self.search_query.trim().to_lowercase();
        let unit_filter = self.unit_filter;

        let filtered_units: Vec<SystemdUnit> = state
            .services_cache
            .iter()
            .filter(|u| match unit_filter {
                ServiceUnitFilter::All => true,
                ServiceUnitFilter::Active => u.active_state == "active",
                ServiceUnitFilter::Failed => u.active_state == "failed",
                ServiceUnitFilter::UserOnly => u.scope == ServiceScope::User,
            })
            .filter(|u| {
                if search_lower.is_empty() {
                    return true;
                }
                u.name.to_lowercase().contains(&search_lower)
                    || u.description.to_lowercase().contains(&search_lower)
                    || u.active_state.to_lowercase().contains(&search_lower)
                    || u.sub_state.to_lowercase().contains(&search_lower)
            })
            .cloned()
            .collect();

        let filtered_startups: Vec<StartupEntry> = state
            .startup_cache
            .iter()
            .filter(|e| {
                if search_lower.is_empty() {
                    return true;
                }
                e.name.to_lowercase().contains(&search_lower)
                    || e.exec.to_lowercase().contains(&search_lower)
                    || e.source_path.to_lowercase().contains(&search_lower)
            })
            .cloned()
            .collect();

        if vw >= 1160.0 {
            // XL / L: Dual-column side-by-side workbench
            let right_w = if vw >= 1440.0 { 420.0 } else { 380.0 };
            div()
                .size_full()
                .flex()
                .flex_row()
                .gap(px(14.0))
                .child(self.render_systemd_card(filtered_units, true, true, &theme, cx))
                .child(
                    div()
                        .w(px(right_w))
                        .flex_shrink_0()
                        .h_full()
                        .min_h_0()
                        .flex()
                        .child(self.render_autostart_card(filtered_startups, true, &theme)),
                )
        } else {
            // M / S: Merged single-column card with official MD3 Segmented Button
            let tabs = [
                (
                    ServicesTab::SystemdUnits,
                    format!("系统服务 ({})", filtered_units.len()),
                ),
                (
                    ServicesTab::Autostart,
                    format!("开机自启 ({})", filtered_startups.len()),
                ),
            ];
            let active_tab = self.active_tab;
            let hover_bg = theme.row_hover;
            let last_idx = tabs.len().saturating_sub(1);

            let top_bar = div()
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
                        .rounded_full()
                        .overflow_hidden()
                        .bg(theme.surface_container)
                        .border_1()
                        .border_color(theme.outline_variant)
                        .children(tabs.into_iter().enumerate().map(|(idx, (tab, label))| {
                            let active = active_tab == tab;
                            let mut seg = div()
                                .id(("svc-tab", idx))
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
                )
                .child(self.render_refresh_button(&theme, cx));

            let body = match active_tab {
                ServicesTab::SystemdUnits => div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_systemd_card(filtered_units, false, false, &theme, cx)),
                ServicesTab::Autostart => div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_autostart_card(filtered_startups, false, &theme)),
            };

            div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(top_bar)
                .child(body)
        }
    }
}
