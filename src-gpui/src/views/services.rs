use coolview_app::{AppLanguage, ServiceAction};
use coolview_core::model::{ServiceScope, StartupEntry, SystemdUnit};
use coolview_view_logic::format_bytes;
use gpui_kit::{
    Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, assets::IconName, div, px,
};

use crate::i18n::t;
use crate::state::TelemetryEntity;
use crate::theme::{SHAPE_LG, SHAPE_MD, SHAPE_SM, ThemePalette, UiDensity, mono_font_family};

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

    #[allow(clippy::too_many_arguments)]
    fn render_kpi_card(
        label: &'static str,
        value: String,
        value_color: Hsla,
        icon: IconName,
        icon_fg: Hsla,
        icon_bg: Hsla,
        density: UiDensity,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        let value_size = match density {
            UiDensity::Compact => 19.0,
            UiDensity::Standard => 20.5,
            UiDensity::Spacious => 22.0,
        };
        let hover_border = theme.border_strong;
        div()
            .flex_1()
            .min_w_0()
            .p(px(density.card_pad()))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .hover(move |s| s.border_color(hover_border))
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
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .truncate()
                            .child(label),
                    )
                    .child(
                        div()
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(SHAPE_SM))
                            .bg(icon_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.5))
                            .text_color(icon_fg)
                            .flex_shrink_0()
                            .child(icon),
                    ),
            )
            .child(
                div()
                    .font_family(mono_font_family())
                    .text_size(px(value_size))
                    .font_weight(FontWeight::BOLD)
                    .text_color(value_color)
                    .truncate()
                    .child(SharedString::from(value)),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_kpi_summary_row(
        total_units: usize,
        active_units: usize,
        failed_units: usize,
        enabled_startups: usize,
        total_startups: usize,
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        let (failed_color, failed_icon_fg, failed_icon_bg) = if failed_units > 0 {
            (
                theme.status_critical,
                theme.status_critical,
                theme.err_container,
            )
        } else {
            (theme.text_primary, theme.text_muted, theme.surface_high)
        };
        div()
            .flex_shrink_0()
            .flex()
            .flex_row()
            .gap(px(density.section_gap()))
            .child(Self::render_kpi_card(
                t(lang, "服务单元总数", "Total Units"),
                total_units.to_string(),
                theme.text_primary,
                IconName::ServerCog,
                theme.accent,
                theme.primary_container,
                density,
                theme,
            ))
            .child(Self::render_kpi_card(
                t(lang, "运行中", "Active"),
                active_units.to_string(),
                theme.status_healthy,
                IconName::Play,
                theme.status_healthy,
                theme.status_healthy_bg,
                density,
                theme,
            ))
            .child(Self::render_kpi_card(
                t(lang, "异常失败", "Failed"),
                failed_units.to_string(),
                failed_color,
                IconName::TriangleAlert,
                failed_icon_fg,
                failed_icon_bg,
                density,
                theme,
            ))
            .child(Self::render_kpi_card(
                t(lang, "开机自启", "Autostart"),
                format!("{enabled_startups} / {total_startups}"),
                theme.accent,
                IconName::Zap,
                theme.accent,
                theme.primary_container,
                density,
                theme,
            ))
    }

    fn render_empty_state(
        id: &'static str,
        icon: IconName,
        message: &'static str,
        bg: Hsla,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex_1()
            .min_h_0()
            .rounded(px(SHAPE_MD))
            .bg(bg)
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
                    .rounded_full()
                    .bg(theme.surface_high)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(16.0))
                    .text_color(theme.text_muted)
                    .child(icon),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .child(message),
            )
    }

    fn render_filter_chips(
        &self,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let filters = [
            (ServiceUnitFilter::All, t(lang, "全部", "All")),
            (ServiceUnitFilter::Active, t(lang, "运行中", "Active")),
            (ServiceUnitFilter::Failed, t(lang, "异常失败", "Failed")),
            (ServiceUnitFilter::UserOnly, t(lang, "用户级", "User")),
        ];
        let current = self.unit_filter;
        let hover_bg = theme.surface_high;
        let hover_border = theme.border_strong;
        let text_primary = theme.text_primary;
        let transparent = gpui_kit::hsla(0.0, 0.0, 0.0, 0.0);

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
                            .py(px(4.5))
                            .rounded(px(SHAPE_SM))
                            .border_1()
                            .border_color(if active {
                                transparent
                            } else {
                                theme.border_subtle
                            })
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
                                theme.surface_container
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
                            chip = chip.hover(move |s| {
                                s.bg(hover_bg)
                                    .border_color(hover_border)
                                    .text_color(text_primary)
                            });
                        }

                        chip.child(label)
                    }),
            )
    }

    fn render_refresh_button(
        &self,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let hover_bg = theme.surface_highest;
        let hover_border = theme.border_strong;
        div()
            .id("svc-refresh-btn")
            .px(px(12.0))
            .py(px(5.0))
            .rounded_full()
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
            .hover(move |s| s.bg(hover_bg).border_color(hover_border))
            .on_click(cx.listener(|this, _, _, cx| {
                this.telemetry.update(cx, |s, cx| {
                    s.refresh_services();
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
            .child(t(lang, "刷新列表", "Refresh"))
    }

    fn render_systemd_pane(
        &self,
        units: Vec<SystemdUnit>,
        show_header_title: bool,
        show_refresh: bool,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = units.len();
        let hover_bg = theme.row_hover;
        let hover_border = theme.border_subtle;
        let transparent = gpui_kit::hsla(0.0, 0.0, 0.0, 0.0);
        let mono_font = mono_font_family();

        let start_border = gpui_kit::hsla(
            theme.status_healthy.h,
            theme.status_healthy.s,
            theme.status_healthy.l,
            if theme.is_dark { 0.22 } else { 0.18 },
        );
        let start_hover_bg = gpui_kit::hsla(
            theme.status_healthy.h,
            theme.status_healthy.s,
            theme.status_healthy.l,
            if theme.is_dark { 0.28 } else { 0.16 },
        );
        let start_hover_border = gpui_kit::hsla(
            theme.status_healthy.h,
            theme.status_healthy.s,
            theme.status_healthy.l,
            if theme.is_dark { 0.45 } else { 0.35 },
        );

        let restart_border = gpui_kit::hsla(
            theme.accent.h,
            theme.accent.s,
            theme.accent.l,
            if theme.is_dark { 0.22 } else { 0.18 },
        );
        let restart_hover_bg = gpui_kit::hsla(
            theme.accent.h,
            theme.accent.s,
            theme.accent.l,
            if theme.is_dark { 0.28 } else { 0.16 },
        );
        let restart_hover_border = gpui_kit::hsla(
            theme.accent.h,
            theme.accent.s,
            theme.accent.l,
            if theme.is_dark { 0.45 } else { 0.35 },
        );

        let stop_border = gpui_kit::hsla(
            theme.danger.h,
            theme.danger.s,
            theme.danger.l,
            if theme.is_dark { 0.22 } else { 0.18 },
        );
        let stop_hover_bg = gpui_kit::hsla(
            theme.danger.h,
            theme.danger.s,
            theme.danger.l,
            if theme.is_dark { 0.28 } else { 0.16 },
        );
        let stop_hover_border = gpui_kit::hsla(
            theme.danger.h,
            theme.danger.s,
            theme.danger.l,
            if theme.is_dark { 0.45 } else { 0.35 },
        );

        let mut top_bar = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0));

        if show_header_title {
            top_bar = top_bar.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(Self::render_header_badge(
                        IconName::ServerCog,
                        theme.accent,
                        theme.primary_container,
                    ))
                    .child(
                        div()
                            .text_size(px(14.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child(format!(
                                "{} ({count})",
                                t(lang, "systemd 服务", "systemd Services")
                            )),
                    ),
            );
        }

        let mut right_tools = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(self.render_filter_chips(lang, theme, cx));

        if show_refresh {
            right_tools = right_tools.child(self.render_refresh_button(lang, theme, cx));
        }
        top_bar = top_bar.child(right_tools);

        let actions_col_w = if lang.is_zh() { 178.0 } else { 214.0 };
        let table_header =
            div()
                .h(px(30.0))
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .px(px(13.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child(div().flex_1().min_w_0().truncate().child(t(
                    lang,
                    "服务单元",
                    "Service Unit",
                )))
                .child(
                    div()
                        .w(px(128.0))
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .whitespace_nowrap()
                        .child(t(lang, "状态", "Status")),
                )
                .child(
                    div()
                        .w(px(actions_col_w))
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .whitespace_nowrap()
                        .child(t(lang, "快捷操作", "Actions")),
                );

        let list_body = if units.is_empty() {
            Self::render_empty_state(
                "services-list-scroll",
                IconName::ServerCog,
                t(
                    lang,
                    "没有匹配的 systemd 服务单元",
                    "No matching systemd units",
                ),
                theme.surface_container,
                theme,
            )
            .into_any_element()
        } else {
            div()
                .id("services-list-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pb(px(12.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(units.into_iter().enumerate().map(|(idx, unit)| {
                    let is_active = unit.active_state == "active";
                    let is_failed = unit.active_state == "failed";
                    let (status_fg, status_bg) = if is_active {
                        (theme.status_healthy, theme.status_healthy_bg)
                    } else if is_failed {
                        (theme.status_critical, theme.err_container)
                    } else {
                        (theme.text_muted, theme.surface_high)
                    };
                    let scope_label = match unit.scope {
                        ServiceScope::System => "system",
                        ServiceScope::User => "user",
                    };
                    let unit_name_start = unit.name.clone();
                    let unit_name_stop = unit.name.clone();
                    let unit_name_restart = unit.name.clone();
                    let scope = unit.scope;

                    let mut title_row = div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .min_w_0()
                        .child(
                            div()
                                .min_w_0()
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
                                .bg(theme.surface_container)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .font_family(mono_font)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_muted)
                                .whitespace_nowrap()
                                .child(scope_label),
                        );

                    if let Some(pid) = unit.main_pid {
                        title_row = title_row.child(
                            div()
                                .flex_shrink_0()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_container)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .font_family(mono_font)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_secondary)
                                .whitespace_nowrap()
                                .child(format!("PID {pid}")),
                        );
                    }

                    if let Some(mem) = unit.memory_bytes {
                        title_row = title_row.child(
                            div()
                                .flex_shrink_0()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_container)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .font_family(mono_font)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_secondary)
                                .whitespace_nowrap()
                                .child(format!("{} {}", t(lang, "内存", "Mem"), format_bytes(mem))),
                        );
                    }

                    div()
                        .min_h(px(36.0))
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(12.0))
                        .py(px(6.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(transparent)
                        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(title_row)
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_size(px(12.0))
                                        .text_color(theme.text_muted)
                                        .truncate()
                                        .child(SharedString::from(unit.description)),
                                ),
                        )
                        .child(
                            div()
                                .w(px(128.0))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .child(
                                    div()
                                        .min_w_0()
                                        .max_w_full()
                                        .px(px(7.0))
                                        .py(px(2.0))
                                        .rounded(px(SHAPE_SM))
                                        .bg(status_bg)
                                        .font_family(mono_font)
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(status_fg)
                                        .truncate()
                                        .child(format!(
                                            "{} ({})",
                                            unit.active_state, unit.sub_state
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .w(px(actions_col_w))
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_end()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .id(("svc-start", idx))
                                        .px(px(9.0))
                                        .py(px(4.0))
                                        .rounded_full()
                                        .bg(theme.status_healthy_bg)
                                        .border_1()
                                        .border_color(start_border)
                                        .cursor_pointer()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.status_healthy)
                                        .whitespace_nowrap()
                                        .hover(move |s| {
                                            s.bg(start_hover_bg).border_color(start_hover_border)
                                        })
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
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(px(11.0))
                                                .child(IconName::Play),
                                        )
                                        .child(t(lang, "启动", "Start")),
                                )
                                .child(
                                    div()
                                        .id(("svc-restart", idx))
                                        .px(px(9.0))
                                        .py(px(4.0))
                                        .rounded_full()
                                        .bg(theme.primary_container)
                                        .border_1()
                                        .border_color(restart_border)
                                        .cursor_pointer()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.on_primary_container)
                                        .whitespace_nowrap()
                                        .hover(move |s| {
                                            s.bg(restart_hover_bg)
                                                .border_color(restart_hover_border)
                                        })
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
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(px(11.0))
                                                .child(IconName::RefreshCw),
                                        )
                                        .child(t(lang, "重启", "Restart")),
                                )
                                .child(
                                    div()
                                        .id(("svc-stop", idx))
                                        .px(px(9.0))
                                        .py(px(4.0))
                                        .rounded_full()
                                        .bg(theme.err_container)
                                        .border_1()
                                        .border_color(stop_border)
                                        .cursor_pointer()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.danger)
                                        .whitespace_nowrap()
                                        .hover(move |s| {
                                            s.bg(stop_hover_bg).border_color(stop_hover_border)
                                        })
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
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(px(11.0))
                                                .child(IconName::Pause),
                                        )
                                        .child(t(lang, "停止", "Stop")),
                                ),
                        )
                }))
                .into_any_element()
        };

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(top_bar)
            .child(table_header)
            .child(list_body)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_autostart_studio(
        &self,
        startups: Vec<StartupEntry>,
        failed_units: Vec<String>,
        show_header_title: bool,
        in_right_studio: bool,
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = startups.len();
        let failed_count = failed_units.len();
        let card_bg = if in_right_studio {
            theme.stage_bg
        } else {
            theme.surface_container
        };

        let mut container = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(density.section_gap()));

        if in_right_studio {
            container = container
                .bg(theme.surface_container)
                .border_l_1()
                .border_color(theme.border_subtle)
                .p(px(density.card_pad()));
        }

        if failed_count > 0 {
            let preview = failed_units
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(" · ");
            let failed_border = gpui_kit::hsla(
                theme.status_critical.h,
                theme.status_critical.s,
                theme.status_critical.l,
                if theme.is_dark { 0.34 } else { 0.28 },
            );
            let failed_hover_bg = gpui_kit::hsla(
                theme.status_critical.h,
                theme.status_critical.s,
                theme.status_critical.l,
                if theme.is_dark { 0.22 } else { 0.14 },
            );
            let failed_hover_border = gpui_kit::hsla(
                theme.status_critical.h,
                theme.status_critical.s,
                theme.status_critical.l,
                if theme.is_dark { 0.55 } else { 0.48 },
            );
            container = container.child(
                div()
                    .id("svc-failed-callout")
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.err_container)
                    .border_1()
                    .border_color(failed_border)
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .hover(move |s| s.bg(failed_hover_bg).border_color(failed_hover_border))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.unit_filter = ServiceUnitFilter::Failed;
                        this.active_tab = ServicesTab::SystemdUnits;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.5))
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.status_critical)
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(13.5))
                                            .child(IconName::TriangleAlert),
                                    )
                                    .child(div().min_w_0().truncate().child(if lang.is_zh() {
                                        format!("{failed_count} 个异常失败单元")
                                    } else {
                                        format!("{failed_count} failed unit(s)")
                                    })),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.status_critical)
                                    .whitespace_nowrap()
                                    .child(t(lang, "点击筛选 →", "Filter →")),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(12.0))
                            .text_color(theme.text_secondary)
                            .truncate()
                            .child(SharedString::from(preview)),
                    ),
            );
        }

        if show_header_title {
            container = container.child(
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
                                IconName::Play,
                                theme.status_healthy,
                                theme.status_healthy_bg,
                            ))
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(format!(
                                        "{} ({count})",
                                        t(lang, "XDG 桌面开机自启", "XDG Desktop Autostart")
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(8.0))
                            .py(px(2.5))
                            .rounded(px(SHAPE_SM))
                            .bg(card_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .font_family(mono_font_family())
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child("autostart"),
                    ),
            );
        }

        let hover_bg = theme.surface_high;
        let hover_border = theme.border_strong;
        let list = if startups.is_empty() {
            Self::render_empty_state(
                "autostart-list-scroll",
                IconName::Play,
                t(
                    lang,
                    "没有匹配的开机自启项",
                    "No matching autostart entries",
                ),
                card_bg,
                theme,
            )
            .into_any_element()
        } else {
            div()
                .id("autostart-list-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pb(px(12.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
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
                        .bg(card_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.5))
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .truncate()
                                        .child(SharedString::from(entry.name)),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .font_family(mono_font_family())
                                        .text_size(px(11.5))
                                        .text_color(theme.text_muted)
                                        .truncate()
                                        .child(format!("{} · {}", entry.exec, entry.source_path)),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(8.0))
                                .py(px(2.5))
                                .rounded(px(SHAPE_SM))
                                .bg(if entry.enabled {
                                    theme.status_healthy_bg
                                } else {
                                    theme.surface_high
                                })
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if entry.enabled {
                                    theme.status_healthy
                                } else {
                                    theme.text_muted
                                })
                                .whitespace_nowrap()
                                .child(if entry.enabled {
                                    t(lang, "已启用", "Enabled")
                                } else {
                                    t(lang, "已禁用", "Disabled")
                                }),
                        )
                }))
                .into_any_element()
        };

        container.child(list)
    }
}

impl Render for ServicesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vw = f32::from(window.viewport_size().width);
        let density = UiDensity::from_viewport(vw);
        let state = self.telemetry.read(cx);
        let theme = ThemePalette::from_dark(state.dark_mode);
        let lang = state.resolved_language;
        let search_lower = self.search_query.trim().to_lowercase();
        let unit_filter = self.unit_filter;

        let total_units = state.services_cache.len();
        let active_units = state
            .services_cache
            .iter()
            .filter(|u| u.active_state == "active")
            .count();
        let total_startups = state.startup_cache.len();
        let enabled_startups = state.startup_cache.iter().filter(|e| e.enabled).count();

        let failed_units: Vec<String> = state
            .services_cache
            .iter()
            .filter(|u| u.active_state == "failed")
            .map(|u| u.name.clone())
            .collect();
        let failed_count = failed_units.len();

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

        let kpi_row = Self::render_kpi_summary_row(
            total_units,
            active_units,
            failed_count,
            enabled_startups,
            total_startups,
            density,
            lang,
            &theme,
        );

        if vw >= 1120.0 {
            // Lumen Deck flush split: Left KPI + list pane + Right responsive tonal Studio
            div()
                .size_full()
                .flex()
                .flex_row()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .min_h_0()
                        .px(px(density.card_pad()))
                        .py(px(density.section_gap()))
                        .flex()
                        .flex_col()
                        .gap(px(density.section_gap()))
                        .child(kpi_row)
                        .child(self.render_systemd_pane(
                            filtered_units,
                            true,
                            true,
                            lang,
                            &theme,
                            cx,
                        )),
                )
                .child(
                    div()
                        .w(px(density.side_panel_w()))
                        .flex_shrink_0()
                        .h_full()
                        .min_h_0()
                        .flex()
                        .child(self.render_autostart_studio(
                            filtered_startups,
                            failed_units,
                            true,
                            true,
                            density,
                            lang,
                            &theme,
                            cx,
                        )),
                )
        } else {
            // Below 1120px: Automatic MD3 Segmented Pill merge
            let tabs = [
                (
                    ServicesTab::SystemdUnits,
                    format!(
                        "{} ({})",
                        t(lang, "系统服务", "System Services"),
                        filtered_units.len()
                    ),
                ),
                (
                    ServicesTab::Autostart,
                    format!(
                        "{} ({})",
                        t(lang, "开机自启", "Autostart"),
                        filtered_startups.len()
                    ),
                ),
            ];
            let active_tab = self.active_tab;
            let hover_bg = theme.row_hover;
            let text_primary = theme.text_primary;

            let top_bar = div()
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
                        .rounded_full()
                        .bg(theme.surface_lowest)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .children(tabs.into_iter().enumerate().map(|(idx, (tab, label))| {
                            let active = active_tab == tab;
                            let mut seg = div()
                                .id(("svc-tab", idx))
                                .px(px(13.0))
                                .py(px(4.5))
                                .rounded_full()
                                .cursor_pointer()
                                .text_size(px(12.5))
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
                                seg = seg.hover(move |s| s.bg(hover_bg).text_color(text_primary));
                            }
                            seg.child(label)
                        })),
                )
                .child(self.render_refresh_button(lang, &theme, cx));

            let body = match active_tab {
                ServicesTab::SystemdUnits => {
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(self.render_systemd_pane(
                            filtered_units,
                            false,
                            false,
                            lang,
                            &theme,
                            cx,
                        ))
                }
                ServicesTab::Autostart => {
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(self.render_autostart_studio(
                            filtered_startups,
                            failed_units,
                            false,
                            false,
                            density,
                            lang,
                            &theme,
                            cx,
                        ))
                }
            };

            div()
                .size_full()
                .px(px(density.card_pad()))
                .py(px(density.section_gap()))
                .flex()
                .flex_col()
                .gap(px(density.section_gap()))
                .child(kpi_row)
                .child(top_bar)
                .child(body)
        }
    }
}
