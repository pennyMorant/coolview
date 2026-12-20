use coolview_app::{AppLanguage, ServiceAction};
use coolview_core::model::{BootTimingReport, ServiceScope, StartupEntry, SystemdUnit};
use coolview_view_logic::format_bytes;
use gpui_kit::{
    Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window,
    assets::IconName,
    component::tab::{Tab, TabBar},
    div,
    prelude::FluentBuilder,
    px,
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

#[path = "services_containers.rs"]
mod containers;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServicesTab {
    SystemdUnits,
    Autostart,
    BootTime,
    Containers,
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
    last_active_tab: ServicesTab,
    subpage_epoch: u64,
    unit_filter: ServiceUnitFilter,
    search_query: String,
    selected_log_unit: Option<(String, ServiceScope)>,
    service_log_text: String,
    confirm_container_prune: bool,
}

impl ServicesView {
    pub fn new(telemetry: TelemetryEntity) -> Self {
        Self {
            telemetry,
            active_tab: ServicesTab::SystemdUnits,
            last_active_tab: ServicesTab::SystemdUnits,
            subpage_epoch: 0,
            unit_filter: ServiceUnitFilter::All,
            search_query: String::new(),
            selected_log_unit: None,
            service_log_text: String::new(),
            confirm_container_prune: false,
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

    #[allow(clippy::too_many_arguments)]
    fn render_kpi_card(
        label: &'static str,
        value: String,
        value_color: Hsla,
        icon: IconName,
        icon_fg: Hsla,
        icon_bg: Hsla,
        accent_color: Hsla,
        density: UiDensity,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        let value_size = match density {
            UiDensity::Compact => 19.0,
            UiDensity::Standard => 20.5,
            UiDensity::Spacious => 22.0,
        };
        let hover_border = theme.border_strong;
        let icon_border = icon_fg.opacity(if theme.is_dark { 0.24 } else { 0.18 });
        let card_border = if theme.is_dark {
            theme.border_subtle.opacity(0.62)
        } else {
            theme.border_subtle
        };
        let card = div()
            .relative()
            .overflow_hidden()
            .flex_1()
            .min_w_0()
            .p(px(density.card_pad()))
            .pb(px(density.card_pad() + 3.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(card_border)
            .when(!theme.is_dark, |s| s.shadow_xs())
            .hover(move |s| s.border_color(hover_border))
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(6.5))
            .child(
                div()
                    .h(px(22.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .truncate()
                            .child(label),
                    )
                    .child(
                        div()
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(SHAPE_SM))
                            .bg(icon_bg)
                            .border_1()
                            .border_color(icon_border)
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
                    .line_height(px(value_size * 1.05))
                    .font_weight(FontWeight::BOLD)
                    .text_color(value_color)
                    .truncate()
                    .child(SharedString::from(value)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(12.0))
                    .right(px(12.0))
                    .bottom(px(0.0))
                    .h(px(2.5))
                    .rounded_t(px(2.0))
                    .bg(accent_color.opacity(0.85)),
            );
        if theme.is_dark {
            card
        } else {
            card.shadow_xs()
        }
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
        let (failed_color, failed_icon_fg, failed_icon_bg, failed_accent) = if failed_units > 0 {
            (
                theme.status_critical,
                theme.status_critical,
                theme.err_container,
                theme.status_critical,
            )
        } else {
            (
                theme.text_primary,
                theme.text_muted,
                theme.surface_high,
                theme.border_subtle,
            )
        };
        let accent_fill = theme
            .accent
            .opacity(if theme.is_dark { 0.16 } else { 0.11 });
        div()
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(density.section_gap()))
            .child(Self::render_kpi_card(
                t(lang, "服务单元总数", "Total Units"),
                total_units.to_string(),
                theme.text_primary,
                IconName::ServerCog,
                theme.cpu_blue,
                theme.cpu_blue_fill,
                theme.border_strong,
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
                theme.status_healthy,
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
                failed_accent,
                density,
                theme,
            ))
            .child(Self::render_kpi_card(
                t(lang, "开机自启", "Autostart"),
                format!("{enabled_startups} / {total_startups}"),
                theme.accent,
                IconName::Zap,
                theme.accent,
                accent_fill,
                theme.accent,
                density,
                theme,
            ))
    }

    fn render_empty_state(
        id: &'static str,
        icon: IconName,
        title: &'static str,
        subtitle: Option<&'static str>,
        bg: Hsla,
        theme: &ThemePalette,
    ) -> impl IntoElement + ParentElement {
        let mut box_el = div()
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
                    .rounded(px(SHAPE_MD))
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
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .child(title),
                    )
                    .children(subtitle.map(|sub| {
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(sub)
                    })),
            );
        if !theme.is_dark {
            box_el = box_el.shadow_xs();
        }
        box_el
    }

    fn render_filter_segmented(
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
        let selected_idx = filters.iter().position(|(f, _)| *f == current).unwrap_or(0);
        let weak = cx.entity().downgrade();

        let mut bar = TabBar::new("svc-unit-filter-tabs")
            .segmented()
            .flex_shrink_0()
            .h(px(30.0))
            .bg(theme.glass_cluster_bg)
            .rounded(px(SHAPE_MD))
            .border_1()
            .border_color(theme.glass_outer_edge)
            .selected_index(selected_idx)
            .on_click(move |ix, _window, cx| {
                if let Some(&(filter, _)) = filters.get(*ix) {
                    let _ = weak.update(cx, |this, cx| {
                        this.unit_filter = filter;
                        this.active_tab = ServicesTab::SystemdUnits;
                        cx.notify();
                    });
                }
            });
        if !theme.is_dark {
            bar = bar.shadow_xs();
        }

        for &(filter, label) in &filters {
            let active = current == filter;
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

    fn render_refresh_button(
        &self,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let hover_bg = theme.surface_high;
        let hover_border = theme.border_strong;
        div()
            .id("svc-refresh-btn")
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

    fn render_service_logs_drawer(
        &self,
        unit_name: &str,
        scope: ServiceScope,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mono_font = mono_font_family();
        let scope_label = match scope {
            ServiceScope::System => "system",
            ServiceScope::User => "user",
        };
        let refresh_unit = unit_name.to_string();
        let log_copy = self.service_log_text.clone();
        let has_logs = !self.service_log_text.trim().is_empty();
        let btn_hover_bg = theme.surface_high;
        let btn_hover_border = theme.border_strong;
        let btn_hover_fg = theme.text_primary;
        let close_hover_bg = theme
            .danger
            .opacity(if theme.is_dark { 0.20 } else { 0.12 });
        let close_hover_border = theme
            .danger
            .opacity(if theme.is_dark { 0.38 } else { 0.30 });
        let close_hover_fg = theme.danger;

        let mut drawer = div()
            .flex_shrink_0()
            .max_h(px(240.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.surface_lowest)
            .border_1()
            .border_color(theme.border_strong)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(12.0))
                    .py(px(7.5))
                    .bg(theme.surface_container)
                    .border_b_1()
                    .border_color(theme.border_subtle)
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
                            .gap(px(7.0))
                            .child(Self::render_header_badge(
                                IconName::Terminal,
                                theme.accent,
                                theme
                                    .accent
                                    .opacity(if theme.is_dark { 0.16 } else { 0.11 }),
                            ))
                            .child(
                                div()
                                    .min_w_0()
                                    .font_family(mono_font)
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(SharedString::from(unit_name.to_string())),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .h(px(19.0))
                                    .px(px(6.0))
                                    .rounded(px(SHAPE_XS))
                                    .bg(theme.surface_lowest)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .flex()
                                    .items_center()
                                    .font_family(mono_font)
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_muted)
                                    .whitespace_nowrap()
                                    .child(scope_label),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .h(px(19.0))
                                    .px(px(6.0))
                                    .rounded(px(SHAPE_XS))
                                    .bg(theme.cpu_blue_fill)
                                    .border_1()
                                    .border_color(theme.cpu_blue.opacity(0.20))
                                    .flex()
                                    .items_center()
                                    .font_family(mono_font)
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.cpu_blue)
                                    .whitespace_nowrap()
                                    .child("journalctl"),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .id("svc-log-refresh")
                                    .h(px(24.0))
                                    .px(px(8.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_lowest)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.5))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .whitespace_nowrap()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg)
                                            .border_color(btn_hover_border)
                                            .text_color(btn_hover_fg)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let text = match this.telemetry.read(cx).read_service_logs(
                                            &refresh_unit,
                                            scope,
                                            80,
                                        ) {
                                            Ok(logs) => logs,
                                            Err(err) => err,
                                        };
                                        this.service_log_text = text;
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(11.5))
                                            .child(IconName::RefreshCw),
                                    )
                                    .child(t(lang, "刷新", "Refresh")),
                            )
                            .child(
                                div()
                                    .id("svc-log-copy")
                                    .h(px(24.0))
                                    .px(px(8.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_lowest)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.5))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .whitespace_nowrap()
                                    .hover(move |s| {
                                        s.bg(btn_hover_bg)
                                            .border_color(btn_hover_border)
                                            .text_color(btn_hover_fg)
                                    })
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                            log_copy.clone(),
                                        ));
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(11.5))
                                            .child(IconName::Copy),
                                    )
                                    .child(t(lang, "复制", "Copy")),
                            )
                            .child(
                                div()
                                    .id("svc-log-close")
                                    .h(px(24.0))
                                    .px(px(8.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(theme.surface_lowest)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .cursor_pointer()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .whitespace_nowrap()
                                    .hover(move |s| {
                                        s.bg(close_hover_bg)
                                            .border_color(close_hover_border)
                                            .text_color(close_hover_fg)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.selected_log_unit = None;
                                        this.service_log_text.clear();
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(11.5))
                                            .child(IconName::X),
                                    )
                                    .child(t(lang, "关闭", "Close")),
                            ),
                    ),
            )
            .child(
                div()
                    .id("svc-log-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(14.0))
                    .py(px(10.0))
                    .font_family(mono_font)
                    .text_size(px(11.5))
                    .line_height(gpui_kit::relative(1.55))
                    .text_color(if has_logs {
                        theme.text_secondary
                    } else {
                        theme.text_muted
                    })
                    .child(if has_logs {
                        SharedString::from(self.service_log_text.clone())
                    } else {
                        SharedString::from(t(
                            lang,
                            "暂无该服务的 journalctl 日志输出",
                            "No journalctl log output for this service",
                        ))
                    }),
            );

        if !theme.is_dark {
            drawer = drawer.shadow_xs();
        }
        drawer
    }

    fn format_boot_ms(ms: u64) -> String {
        if ms >= 60_000 {
            let mins = ms / 60_000;
            let secs = (ms % 60_000) as f64 / 1000.0;
            format!("{mins}m {secs:.1}s")
        } else if ms >= 1_000 {
            format!("{:.2}s", ms as f64 / 1000.0)
        } else {
            format!("{ms}ms")
        }
    }

    pub fn open_boot_timing(&mut self, cx: &mut Context<Self>) {
        self.active_tab = ServicesTab::BootTime;
        let needs_load = self.telemetry.read(cx).boot_timing_cache.is_none();
        if needs_load {
            self.telemetry.update(cx, |s, cx| s.refresh_boot_timing(cx));
        }
        cx.notify();
    }

    fn render_boot_timing_pane(
        &self,
        report: Option<&BootTimingReport>,
        loading: bool,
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

        let refresh_btn = div()
            .id("svc-boot-refresh-btn")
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
            .whitespace_nowrap()
            .on_click(cx.listener(|this, _, _, cx| {
                this.telemetry.update(cx, |s, cx| s.refresh_boot_timing(cx));
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.5))
                    .child(IconName::RefreshCw),
            )
            .child(if loading {
                t(lang, "分析中…", "Analyzing…")
            } else {
                t(lang, "重新分析", "Analyze")
            });

        let Some(report) = report else {
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(
                    div()
                        .w(px(40.0))
                        .h(px(40.0))
                        .rounded(px(SHAPE_MD))
                        .bg(accent_fill)
                        .border_1()
                        .border_color(theme.accent.opacity(0.24))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(18.0))
                        .text_color(theme.accent)
                        .child(IconName::Clock),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(if loading {
                            t(
                                lang,
                                "正在读取 systemd-analyze 启动耗时…",
                                "Reading systemd-analyze boot timing…",
                            )
                        } else {
                            t(
                                lang,
                                "点击下方按钮分析本次开机耗时",
                                "Analyze system boot timing",
                            )
                        }),
                )
                .child(refresh_btn)
                .into_any_element();
        };

        if !report.available {
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(t(
                            lang,
                            "当前环境不支持 systemd-analyze 开机耗时分析",
                            "systemd-analyze boot timing is unavailable on this host",
                        )),
                )
                .children(report.note.as_ref().map(|n| {
                    div()
                        .max_w(px(460.0))
                        .text_center()
                        .font_family(mono_font)
                        .text_size(px(11.5))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(n.clone()))
                }))
                .child(refresh_btn)
                .into_any_element();
        }

        let phases: [(&str, Option<u64>, Hsla); 5] = [
            (
                t(lang, "固件 Firmware", "Firmware"),
                report.firmware_ms,
                theme.mem_violet,
            ),
            (
                t(lang, "引导 Loader", "Loader"),
                report.loader_ms,
                theme.net_cyan,
            ),
            (
                t(lang, "内核 Kernel", "Kernel"),
                report.kernel_ms,
                theme.cpu_blue,
            ),
            (
                t(lang, "initrd", "initrd"),
                report.initrd_ms,
                theme.disk_amber,
            ),
            (
                t(lang, "用户空间 Userspace", "Userspace"),
                report.userspace_ms,
                theme.gpu_emerald,
            ),
        ];
        let phase_sum_ms: u64 = phases.iter().filter_map(|(_, ms, _)| *ms).sum();
        let total_ms = report.total_ms.unwrap_or(phase_sum_ms).max(1);

        let mut phase_bar = div()
            .w_full()
            .h(px(12.0))
            .rounded(px(SHAPE_XS))
            .bg(theme.surface_highest)
            .overflow_hidden()
            .flex()
            .flex_row()
            .gap(px(1.5));
        let mut phase_legend = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(12.0));

        for (label, ms_opt, color) in phases {
            if let Some(ms) = ms_opt.filter(|&v| v > 0) {
                let frac = (ms as f32 / phase_sum_ms.max(1) as f32).clamp(0.02, 1.0);
                phase_bar = phase_bar.child(
                    div()
                        .h_full()
                        .flex_grow(frac)
                        .flex_basis(px(0.0))
                        .min_w(px(3.0))
                        .rounded(px(2.0))
                        .bg(color),
                );
                phase_legend = phase_legend.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(div().w(px(8.0)).h(px(8.0)).rounded(px(2.5)).bg(color))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme.text_secondary)
                                .child(label),
                        )
                        .child(
                            div()
                                .font_family(mono_font)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(Self::format_boot_ms(ms)),
                        ),
                );
            }
        }

        let mut hero_card = div()
            .flex_shrink_0()
            .p(px(density.card_pad()))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(if theme.is_dark {
                theme.border_subtle.opacity(0.62)
            } else {
                theme.border_subtle
            })
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(9.0))
                            .child(Self::render_header_badge(
                                IconName::Clock,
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
                                            .text_size(px(11.0))
                                            .text_color(theme.text_muted)
                                            .child(t(
                                                lang,
                                                "本次系统开机总耗时",
                                                "Total Boot Duration",
                                            )),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono_font)
                                            .text_size(px(17.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.text_primary)
                                            .child(Self::format_boot_ms(total_ms)),
                                    ),
                            ),
                    )
                    .child(refresh_btn),
            )
            .child(phase_bar)
            .child(phase_legend);
        if !theme.is_dark {
            hero_card = hero_card.shadow_xs();
        }

        let max_unit_ms = report
            .top_units
            .iter()
            .map(|u| u.duration_ms)
            .max()
            .unwrap_or(1)
            .max(1);

        let mut rows = div().w_full().flex().flex_col().gap(px(5.0));
        for (idx, item) in report.top_units.iter().enumerate() {
            let ratio = (item.duration_ms as f32 / max_unit_ms as f32).clamp(0.02, 1.0);
            let bar_color = if item.duration_ms >= 3_000 {
                theme.status_critical
            } else if item.duration_ms >= 1_000 {
                theme.disk_amber
            } else {
                theme.cpu_blue
            };
            let unit_for_logs = item.unit.clone();
            let unit_for_disable = item.unit.clone();
            let row_hover = theme.row_hover;

            rows = rows.child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .hover(move |s| s.bg(row_hover))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(22.0))
                            .flex_shrink_0()
                            .font_family(mono_font)
                            .text_size(px(10.5))
                            .text_color(theme.text_muted)
                            .child(format!("{:02}", idx + 1)),
                    )
                    .child(
                        div()
                            .w(px(230.0))
                            .flex_shrink_0()
                            .min_w_0()
                            .font_family(mono_font)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .truncate()
                            .child(SharedString::from(item.unit.clone())),
                    )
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
                            .w(px(66.0))
                            .flex_shrink_0()
                            .text_right()
                            .font_family(mono_font)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bar_color)
                            .whitespace_nowrap()
                            .child(Self::format_boot_ms(item.duration_ms)),
                    )
                    .child(
                        div()
                            .id(("boot-unit-logs", idx))
                            .h(px(24.0))
                            .px(px(7.5))
                            .rounded(px(SHAPE_XS))
                            .bg(theme.surface_container)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                            .flex()
                            .items_center()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .whitespace_nowrap()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let name = unit_for_logs.clone();
                                this.active_tab = ServicesTab::SystemdUnits;
                                this.selected_log_unit = Some((name.clone(), ServiceScope::System));
                                this.service_log_text = this
                                    .telemetry
                                    .read(cx)
                                    .hub
                                    .read_service_logs(&name, ServiceScope::System, 120)
                                    .unwrap_or_else(|e| format!("Failed to read logs: {e}"));
                                cx.notify();
                            }))
                            .child(t(lang, "日志", "Logs")),
                    )
                    .child(
                        div()
                            .id(("boot-unit-disable", idx))
                            .h(px(24.0))
                            .px(px(7.5))
                            .rounded(px(SHAPE_XS))
                            .bg(theme.err_container)
                            .border_1()
                            .border_color(theme.danger.opacity(0.24))
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.88))
                            .flex()
                            .items_center()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.danger)
                            .whitespace_nowrap()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let name = unit_for_disable.clone();
                                this.telemetry.update(cx, |s, cx| {
                                    s.disable_service(name, ServiceScope::System, cx);
                                });
                            }))
                            .child(t(lang, "禁用自启", "Disable")),
                    ),
            );
        }

        let mut list_card = div()
            .flex_1()
            .min_h_0()
            .p(px(density.card_pad()))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .border_1()
            .border_color(if theme.is_dark {
                theme.border_subtle.opacity(0.62)
            } else {
                theme.border_subtle
            })
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(t(
                                lang,
                                "启动耗时瀑布排行 (systemd-analyze blame)",
                                "Boot Waterfall Ranking (systemd-analyze blame)",
                            )),
                    )
                    .child(
                        div()
                            .font_family(mono_font)
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(format!("Top {}", report.top_units.len())),
                    ),
            )
            .child(
                div()
                    .id("svc-boot-waterfall-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(rows),
            );
        if !theme.is_dark {
            list_card = list_card.shadow_xs();
        }

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(hero_card)
            .child(list_card)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_systemd_pane(
        &self,
        units: Vec<SystemdUnit>,
        show_header_title: bool,
        show_filters: bool,
        show_refresh: bool,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = units.len();
        let hover_bg = theme.row_hover;
        let hover_border = theme.border_subtle;
        let transparent = theme.transparent;
        let mono_font = mono_font_family();

        let start_border = theme
            .status_healthy
            .opacity(if theme.is_dark { 0.22 } else { 0.18 });
        let start_hover_bg = theme
            .status_healthy
            .opacity(if theme.is_dark { 0.28 } else { 0.16 });
        let start_hover_border =
            theme
                .status_healthy
                .opacity(if theme.is_dark { 0.45 } else { 0.35 });

        let restart_border = theme
            .accent
            .opacity(if theme.is_dark { 0.22 } else { 0.18 });
        let restart_hover_bg = theme
            .accent
            .opacity(if theme.is_dark { 0.28 } else { 0.16 });
        let restart_hover_border = theme
            .accent
            .opacity(if theme.is_dark { 0.45 } else { 0.35 });

        let stop_border = theme
            .danger
            .opacity(if theme.is_dark { 0.22 } else { 0.18 });
        let stop_hover_bg = theme
            .danger
            .opacity(if theme.is_dark { 0.28 } else { 0.16 });
        let stop_hover_border = theme
            .danger
            .opacity(if theme.is_dark { 0.45 } else { 0.35 });

        let accent_fill = theme
            .accent
            .opacity(if theme.is_dark { 0.16 } else { 0.11 });

        let top_bar = if show_header_title || show_filters || show_refresh {
            let mut bar = div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0));

            if show_header_title {
                bar = bar.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(Self::render_header_badge(
                            IconName::ServerCog,
                            theme.accent,
                            accent_fill,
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

            if show_filters || show_refresh {
                let mut right_tools = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0));

                if show_filters {
                    right_tools = right_tools.child(self.render_filter_segmented(lang, theme, cx));
                }
                if show_refresh {
                    right_tools = right_tools.child(self.render_refresh_button(lang, theme, cx));
                }
                bar = bar.child(right_tools);
            }

            Some(bar)
        } else {
            None
        };

        let actions_col_w = if lang.is_zh() { 242.0 } else { 276.0 };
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

        let selected_log = self.selected_log_unit.clone();
        let list_body = if units.is_empty() {
            let is_filtered =
                self.unit_filter != ServiceUnitFilter::All || !self.search_query.trim().is_empty();
            let mut empty = Self::render_empty_state(
                "services-list-scroll",
                if is_filtered {
                    IconName::Search
                } else {
                    IconName::ServerCog
                },
                if is_filtered {
                    t(
                        lang,
                        "没有符合当前筛选条件的服务单元",
                        "No systemd units match the current filter",
                    )
                } else {
                    t(
                        lang,
                        "当前未检测到 systemd 服务单元",
                        "No systemd service units found",
                    )
                },
                if is_filtered {
                    Some(t(
                        lang,
                        "请尝试切换上方状态筛选或清空搜索关键词",
                        "Try switching the status filter above or clearing the search query",
                    ))
                } else {
                    None
                },
                theme.surface_container,
                theme,
            );
            if self.unit_filter != ServiceUnitFilter::All {
                let reset_hover_bg = theme.surface_high;
                let reset_hover_border = theme.border_strong;
                empty = empty.child(
                    div()
                        .id("svc-reset-filter-btn")
                        .mt(px(4.0))
                        .h(px(28.0))
                        .px(px(12.0))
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
                        .hover(move |s| s.bg(reset_hover_bg).border_color(reset_hover_border))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.unit_filter = ServiceUnitFilter::All;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(12.0))
                                .child(IconName::X),
                        )
                        .child(t(lang, "重置筛选", "Reset Filter")),
                );
            }
            empty.into_any_element()
        } else {
            let neutral_btn_bg = theme.surface_container;
            let neutral_btn_border = theme.border_subtle;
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
                    let (status_fg, status_bg, status_border) = if is_active {
                        (theme.status_healthy, theme.status_healthy_bg, start_border)
                    } else if is_failed {
                        (theme.status_critical, theme.err_container, stop_border)
                    } else {
                        (theme.text_muted, theme.surface_high, theme.border_subtle)
                    };
                    let unit_name_color = if is_failed {
                        theme.status_critical
                    } else if is_active {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    };
                    let scope_label = match unit.scope {
                        ServiceScope::System => "system",
                        ServiceScope::User => "user",
                    };
                    let unit_name_start = unit.name.clone();
                    let unit_name_stop = unit.name.clone();
                    let unit_name_restart = unit.name.clone();
                    let unit_name_logs = unit.name.clone();
                    let scope = unit.scope;
                    let is_log_selected = selected_log
                        .as_ref()
                        .is_some_and(|(name, s)| name == &unit.name && *s == scope);
                    let (logs_bg, logs_bd, logs_fg) = if is_log_selected {
                        (accent_fill, theme.accent.opacity(0.20), theme.accent)
                    } else {
                        (neutral_btn_bg, neutral_btn_border, theme.text_primary)
                    };
                    let logs_hover_bg = theme.surface_high;
                    let logs_hover_border = theme.border_strong;
                    let logs_hover_fg = theme.text_primary;

                    // Contextual action button hierarchy: emphasize the primary next action
                    // while keeping secondary actions calm until hovered.
                    let (start_bg, start_bd, start_fg) = if !is_active {
                        (theme.status_healthy_bg, start_border, theme.status_healthy)
                    } else {
                        (neutral_btn_bg, neutral_btn_border, theme.text_muted)
                    };
                    let (restart_bg, restart_bd, restart_fg) = if is_active {
                        (accent_fill, restart_border, theme.accent)
                    } else {
                        (neutral_btn_bg, neutral_btn_border, theme.text_secondary)
                    };
                    let (stop_bg, stop_bd, stop_fg) = if is_active {
                        (neutral_btn_bg, neutral_btn_border, theme.danger)
                    } else {
                        (neutral_btn_bg, neutral_btn_border, theme.text_muted)
                    };
                    let start_hover_fg = theme.status_healthy;
                    let restart_hover_fg = theme.accent;
                    let stop_hover_fg = theme.danger;

                    let mut title_row = div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.5))
                        .min_w_0()
                        .child(
                            div()
                                .flex_shrink_0()
                                .w(px(8.0))
                                .h(px(16.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(div().w(px(6.5)).h(px(6.5)).rounded_full().bg(status_fg)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .font_family(mono_font)
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(unit_name_color)
                                .truncate()
                                .child(SharedString::from(unit.name.clone())),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .h(px(18.0))
                                .px(px(5.5))
                                .rounded(px(SHAPE_XS))
                                .bg(theme.surface_container)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .items_center()
                                .font_family(mono_font)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_muted)
                                .whitespace_nowrap()
                                .child(scope_label),
                        );

                    if let Some(pid) = unit.main_pid {
                        title_row = title_row.child(
                            div()
                                .flex_shrink_0()
                                .h(px(18.0))
                                .px(px(5.5))
                                .rounded(px(SHAPE_XS))
                                .bg(theme.surface_container)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .items_center()
                                .font_family(mono_font)
                                .text_size(px(10.5))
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
                                .h(px(18.0))
                                .px(px(5.5))
                                .rounded(px(SHAPE_XS))
                                .bg(theme.surface_container)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .items_center()
                                .font_family(mono_font)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_secondary)
                                .whitespace_nowrap()
                                .child(format!("{} {}", t(lang, "内存", "Mem"), format_bytes(mem))),
                        );
                    }

                    let selected_row_bg =
                        theme
                            .accent
                            .opacity(if theme.is_dark { 0.10 } else { 0.065 });
                    let selected_row_border =
                        theme
                            .accent
                            .opacity(if theme.is_dark { 0.34 } else { 0.26 });

                    let mut row = div()
                        .relative()
                        .overflow_hidden()
                        .min_h(px(48.0))
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(12.0))
                        .py(px(7.0))
                        .rounded(px(SHAPE_SM))
                        .border_1()
                        .border_color(if is_log_selected {
                            selected_row_border
                        } else {
                            transparent
                        })
                        .gap(px(10.0));

                    if is_log_selected {
                        row = row.bg(selected_row_bg).child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(6.0))
                                .bottom(px(6.0))
                                .w(px(2.5))
                                .rounded_r(px(2.0))
                                .bg(theme.accent),
                        );
                    } else {
                        row = row.hover(move |s| s.bg(hover_bg).border_color(hover_border));
                    }

                    row.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.5))
                            .child(title_row)
                            .child(
                                div()
                                    .min_w_0()
                                    .pl(px(14.5))
                                    .text_size(px(11.5))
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
                                    .h(px(21.0))
                                    .px(px(7.0))
                                    .rounded(px(SHAPE_XS))
                                    .bg(status_bg)
                                    .border_1()
                                    .border_color(status_border)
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
                                            .bg(status_fg),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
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
                                    .h(px(26.0))
                                    .px(px(9.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(start_bg)
                                    .border_1()
                                    .border_color(start_bd)
                                    .cursor_pointer()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(11.5))
                                    .font_weight(if !is_active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(start_fg)
                                    .whitespace_nowrap()
                                    .hover(move |s| {
                                        s.bg(start_hover_bg)
                                            .border_color(start_hover_border)
                                            .text_color(start_hover_fg)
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
                                    .h(px(26.0))
                                    .px(px(9.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(restart_bg)
                                    .border_1()
                                    .border_color(restart_bd)
                                    .cursor_pointer()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(11.5))
                                    .font_weight(if is_active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(restart_fg)
                                    .whitespace_nowrap()
                                    .hover(move |s| {
                                        s.bg(restart_hover_bg)
                                            .border_color(restart_hover_border)
                                            .text_color(restart_hover_fg)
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
                                    .h(px(26.0))
                                    .px(px(9.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(stop_bg)
                                    .border_1()
                                    .border_color(stop_bd)
                                    .cursor_pointer()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(stop_fg)
                                    .whitespace_nowrap()
                                    .hover(move |s| {
                                        s.bg(stop_hover_bg)
                                            .border_color(stop_hover_border)
                                            .text_color(stop_hover_fg)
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
                            )
                            .child(
                                div()
                                    .id(("svc-logs", idx))
                                    .h(px(26.0))
                                    .px(px(9.0))
                                    .rounded(px(SHAPE_SM))
                                    .bg(logs_bg)
                                    .border_1()
                                    .border_color(logs_bd)
                                    .cursor_pointer()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(11.5))
                                    .font_weight(if is_log_selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(logs_fg)
                                    .whitespace_nowrap()
                                    .hover(move |s| {
                                        s.bg(logs_hover_bg)
                                            .border_color(logs_hover_border)
                                            .text_color(logs_hover_fg)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let text = match this.telemetry.read(cx).read_service_logs(
                                            &unit_name_logs,
                                            scope,
                                            80,
                                        ) {
                                            Ok(logs) => logs,
                                            Err(err) => err,
                                        };
                                        this.selected_log_unit =
                                            Some((unit_name_logs.clone(), scope));
                                        this.service_log_text = text;
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(11.0))
                                            .child(IconName::Terminal),
                                    )
                                    .child(t(lang, "日志", "Logs")),
                            ),
                    )
                }))
                .into_any_element()
        };

        let log_drawer = selected_log.map(|(unit_name, scope)| {
            self.render_service_logs_drawer(&unit_name, scope, lang, theme, cx)
        });

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(top_bar)
            .child(table_header)
            .child(list_body)
            .children(log_drawer)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_autostart_studio(
        &self,
        startups: Vec<StartupEntry>,
        failed_units: Vec<String>,
        show_header_title: bool,
        show_refresh: bool,
        density: UiDensity,
        lang: AppLanguage,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = startups.len();
        let failed_count = failed_units.len();
        let card_bg = theme.surface_container;

        let mut container = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(density.section_gap()));

        if failed_count > 0 {
            let preview = failed_units
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(" · ");
            let failed_border =
                theme
                    .status_critical
                    .opacity(if theme.is_dark { 0.34 } else { 0.28 });
            let failed_hover_bg =
                theme
                    .status_critical
                    .opacity(if theme.is_dark { 0.22 } else { 0.14 });
            let failed_hover_border =
                theme
                    .status_critical
                    .opacity(if theme.is_dark { 0.55 } else { 0.48 });
            let mut failed_callout = div()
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
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(2.5))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.status_critical)
                                .whitespace_nowrap()
                                .child(t(lang, "点击筛选", "Filter"))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(12.0))
                                        .child(IconName::ChevronRight),
                                ),
                        ),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(12.0))
                        .text_color(theme.text_secondary)
                        .truncate()
                        .child(SharedString::from(preview)),
                );
            if !theme.is_dark {
                failed_callout = failed_callout.shadow_xs();
            }
            container = container.child(failed_callout);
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
                    .child({
                        let mut right = div()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(8.0))
                                    .py(px(2.5))
                                    .rounded(px(SHAPE_XS))
                                    .bg(card_bg)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .font_family(mono_font_family())
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .child("autostart"),
                            );
                        if show_refresh {
                            right = right.child(self.render_refresh_button(lang, theme, cx));
                        }
                        right
                    }),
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
                Some(t(
                    lang,
                    "扫描自 XDG autostart 目录（~/.config/autostart）",
                    "Scanned from XDG autostart directories (~/.config/autostart)",
                )),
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
                .children(startups.into_iter().enumerate().map(|(idx, entry)| {
                    let entry_clone = entry.clone();
                    let enabled = entry.enabled;
                    let toggle_border = if enabled {
                        theme
                            .status_healthy
                            .opacity(if theme.is_dark { 0.36 } else { 0.28 })
                    } else {
                        theme.border_subtle
                    };
                    let toggle_hover_bg = if enabled {
                        theme
                            .status_healthy
                            .opacity(if theme.is_dark { 0.26 } else { 0.16 })
                    } else {
                        theme.surface_highest
                    };
                    let toggle_hover_border = if enabled {
                        theme
                            .status_healthy
                            .opacity(if theme.is_dark { 0.56 } else { 0.44 })
                    } else {
                        theme.border_strong
                    };
                    let toggle_hover_fg = if enabled {
                        theme.status_healthy
                    } else {
                        theme.text_primary
                    };
                    let mut card = div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .px(px(13.0))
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
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(7.0))
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .w(px(6.5))
                                                .h(px(6.5))
                                                .rounded_full()
                                                .bg(if enabled {
                                                    theme.status_healthy
                                                } else {
                                                    theme.border_strong
                                                }),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if enabled {
                                                    theme.text_primary
                                                } else {
                                                    theme.text_secondary
                                                })
                                                .truncate()
                                                .child(SharedString::from(entry.name)),
                                        ),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .pl(px(13.5))
                                        .font_family(mono_font_family())
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .truncate()
                                        .child(format!("{} · {}", entry.exec, entry.source_path)),
                                ),
                        )
                        .child(
                            div()
                                .id(("autostart-toggle", idx))
                                .flex_shrink_0()
                                .h(px(27.0))
                                .px(px(10.0))
                                .rounded(px(SHAPE_SM))
                                .bg(if enabled {
                                    theme.status_healthy_bg
                                } else {
                                    theme.surface_high
                                })
                                .border_1()
                                .border_color(toggle_border)
                                .cursor_pointer()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(11.5))
                                .font_weight(if enabled {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if enabled {
                                    theme.status_healthy
                                } else {
                                    theme.text_secondary
                                })
                                .whitespace_nowrap()
                                .hover(move |s| {
                                    s.bg(toggle_hover_bg)
                                        .border_color(toggle_hover_border)
                                        .text_color(toggle_hover_fg)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.telemetry.update(cx, |s, cx| {
                                        s.toggle_startup_entry(&entry_clone, !enabled, cx);
                                    });
                                }))
                                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(if enabled {
                                    theme.status_healthy
                                } else {
                                    theme.text_muted
                                }))
                                .child(if enabled {
                                    t(lang, "已启用", "Enabled")
                                } else {
                                    t(lang, "已禁用", "Disabled")
                                }),
                        );
                    if !theme.is_dark {
                        card = card.shadow_xs();
                    }
                    card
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
        let secondary_sidebar_collapsed = state.secondary_sidebar_collapsed;
        let search_lower = self.search_query.trim().to_lowercase();
        let unit_filter = self.unit_filter;
        let active_tab = self.active_tab;

        let total_units = state.services_cache.len();
        let active_units = state
            .services_cache
            .iter()
            .filter(|u| u.active_state == "active")
            .count();
        let user_units = state
            .services_cache
            .iter()
            .filter(|u| u.scope == ServiceScope::User)
            .count();
        let total_startups = state.startup_cache.len();
        let enabled_startups = state.startup_cache.iter().filter(|e| e.enabled).count();
        let boot_timing_report = state.boot_timing_cache.clone();
        let boot_timing_loading = state.boot_timing_loading;
        let containers_inventory = state.containers_inventory.clone();
        let containers_loading = state.containers_loading;
        let container_action_busy = state.container_action_busy.clone();
        let container_log_target = state.container_log_target.clone();
        let container_log_text = state.container_log_text.clone();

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

        if self.active_tab != self.last_active_tab {
            self.last_active_tab = self.active_tab;
            self.subpage_epoch = self.subpage_epoch.wrapping_add(1);
        }

        let show_sidebar = vw >= 860.0 && !secondary_sidebar_collapsed;

        let neutral_badge = (theme.text_muted, theme.surface_high);
        let active_badge = if active_units > 0 {
            (theme.status_healthy, theme.status_healthy_bg)
        } else {
            neutral_badge
        };
        let failed_badge = if failed_count > 0 {
            (theme.status_critical, theme.err_container)
        } else {
            neutral_badge
        };

        let sidebar_nav = div()
            .id("svc-sidebar-scroll")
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
                        t(lang, "服务与自启", "Services & Startup"),
                        &theme,
                    ))
                    .child(
                        sidebar_nav_row(
                            "svc-nav-systemd",
                            IconName::ServerCog,
                            t(lang, "系统服务", "Systemd Units"),
                            Some((total_units.to_string(), neutral_badge.0, neutral_badge.1)),
                            active_tab == ServicesTab::SystemdUnits,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_tab = ServicesTab::SystemdUnits;
                            cx.notify();
                        })),
                    )
                    .child(
                        sidebar_nav_row(
                            "svc-nav-autostart",
                            IconName::Zap,
                            t(lang, "开机自启", "Autostart"),
                            Some((
                                format!("{enabled_startups}/{total_startups}"),
                                neutral_badge.0,
                                neutral_badge.1,
                            )),
                            active_tab == ServicesTab::Autostart,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_tab = ServicesTab::Autostart;
                            cx.notify();
                        })),
                    )
                    .child(
                        sidebar_nav_row(
                            "svc-nav-boot-time",
                            IconName::Clock,
                            t(lang, "启动耗时", "Boot Time"),
                            boot_timing_report
                                .as_ref()
                                .and_then(|r| r.total_ms)
                                .map(|ms| {
                                    (
                                        Self::format_boot_ms(ms),
                                        theme.accent,
                                        theme.accent.opacity(if theme.is_dark {
                                            0.16
                                        } else {
                                            0.11
                                        }),
                                    )
                                }),
                            active_tab == ServicesTab::BootTime,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_tab = ServicesTab::BootTime;
                            let needs_load = this.telemetry.read(cx).boot_timing_cache.is_none();
                            if needs_load {
                                this.telemetry.update(cx, |s, cx| s.refresh_boot_timing(cx));
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        sidebar_nav_row(
                            "svc-nav-containers",
                            IconName::Layers,
                            t(lang, "容器与开发盒", "Containers"),
                            containers_inventory.as_ref().map(|inv| {
                                let running = inv.containers.iter().filter(|c| c.running).count();
                                (
                                    format!("{running}/{}", inv.containers.len()),
                                    neutral_badge.0,
                                    neutral_badge.1,
                                )
                            }),
                            active_tab == ServicesTab::Containers,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_containers(cx);
                        })),
                    )
                    .child(div().h(px(6.0)))
                    .child(sidebar_section_title(
                        t(lang, "单元状态筛选", "Unit Filter"),
                        &theme,
                    ))
                    .child(
                        sidebar_nav_row(
                            "svc-filter-all",
                            IconName::Layers,
                            t(lang, "全部", "All"),
                            Some((total_units.to_string(), neutral_badge.0, neutral_badge.1)),
                            active_tab == ServicesTab::SystemdUnits
                                && unit_filter == ServiceUnitFilter::All,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.unit_filter = ServiceUnitFilter::All;
                            this.active_tab = ServicesTab::SystemdUnits;
                            cx.notify();
                        })),
                    )
                    .child(
                        sidebar_nav_row(
                            "svc-filter-active",
                            IconName::Play,
                            t(lang, "运行中", "Active"),
                            Some((active_units.to_string(), active_badge.0, active_badge.1)),
                            active_tab == ServicesTab::SystemdUnits
                                && unit_filter == ServiceUnitFilter::Active,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.unit_filter = ServiceUnitFilter::Active;
                            this.active_tab = ServicesTab::SystemdUnits;
                            cx.notify();
                        })),
                    )
                    .child(
                        sidebar_nav_row(
                            "svc-filter-failed",
                            IconName::TriangleAlert,
                            t(lang, "异常失败", "Failed"),
                            Some((failed_count.to_string(), failed_badge.0, failed_badge.1)),
                            active_tab == ServicesTab::SystemdUnits
                                && unit_filter == ServiceUnitFilter::Failed,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.unit_filter = ServiceUnitFilter::Failed;
                            this.active_tab = ServicesTab::SystemdUnits;
                            cx.notify();
                        })),
                    )
                    .child(
                        sidebar_nav_row(
                            "svc-filter-user",
                            IconName::Box,
                            t(lang, "用户级", "User Only"),
                            Some((user_units.to_string(), neutral_badge.0, neutral_badge.1)),
                            active_tab == ServicesTab::SystemdUnits
                                && unit_filter == ServiceUnitFilter::UserOnly,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.unit_filter = ServiceUnitFilter::UserOnly;
                            this.active_tab = ServicesTab::SystemdUnits;
                            cx.notify();
                        })),
                    ),
            );

        let sidebar = floating_glass_sidebar(200.0, &theme)
            .p(px(8.0))
            .gap(px(8.0))
            .child(sidebar_nav)
            .child(
                div()
                    .flex_shrink_0()
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .child(self.render_refresh_button(lang, &theme, cx)),
            );

        let compact_top_bar = (!show_sidebar).then(|| {
            let tabs = [
                (
                    ServicesTab::SystemdUnits,
                    IconName::ServerCog,
                    format!(
                        "{} ({})",
                        t(lang, "系统服务", "System Services"),
                        filtered_units.len()
                    ),
                ),
                (
                    ServicesTab::Autostart,
                    IconName::Zap,
                    format!(
                        "{} ({})",
                        t(lang, "开机自启", "Autostart"),
                        filtered_startups.len()
                    ),
                ),
                (
                    ServicesTab::BootTime,
                    IconName::Clock,
                    t(lang, "启动耗时", "Boot Time").to_string(),
                ),
                (
                    ServicesTab::Containers,
                    IconName::Layers,
                    t(lang, "容器", "Containers").to_string(),
                ),
            ];
            let tab_ids = [
                ServicesTab::SystemdUnits,
                ServicesTab::Autostart,
                ServicesTab::BootTime,
                ServicesTab::Containers,
            ];
            let selected_tab_idx = tab_ids
                .iter()
                .position(|&tab| tab == active_tab)
                .unwrap_or(0);
            let weak_tab = cx.entity().downgrade();

            let mut tab_bar = TabBar::new("svc-compact-tabs")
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
                            this.active_tab = tab;
                            if tab == ServicesTab::BootTime
                                && this.telemetry.read(cx).boot_timing_cache.is_none()
                            {
                                this.telemetry.update(cx, |s, cx| s.refresh_boot_timing(cx));
                            }
                            if tab == ServicesTab::Containers
                                && this.telemetry.read(cx).containers_inventory.is_none()
                            {
                                this.telemetry.update(cx, |s, cx| s.refresh_containers(cx));
                            }
                            cx.notify();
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

            let mut right_controls = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0));
            if active_tab == ServicesTab::SystemdUnits {
                right_controls =
                    right_controls.child(self.render_filter_segmented(lang, &theme, cx));
            }
            right_controls = right_controls.child(self.render_refresh_button(lang, &theme, cx));
            top_bar = top_bar.child(right_controls);
            top_bar
        });

        let stage_body = match active_tab {
            ServicesTab::SystemdUnits => {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_systemd_pane(
                        filtered_units,
                        show_sidebar,
                        false,
                        show_sidebar,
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
                        show_sidebar,
                        show_sidebar,
                        density,
                        lang,
                        &theme,
                        cx,
                    ))
            }
            ServicesTab::BootTime => {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_boot_timing_pane(
                        boot_timing_report.as_ref(),
                        boot_timing_loading,
                        density,
                        lang,
                        &theme,
                        cx,
                    ))
            }
            ServicesTab::Containers => {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_containers_pane(
                        containers_inventory.as_ref(),
                        containers_loading,
                        container_action_busy.as_deref(),
                        container_log_target.as_deref(),
                        &container_log_text,
                        lang,
                        &theme,
                        cx,
                    ))
            }
        };
        let stage_body = subpage_transition("services-subpage", self.subpage_epoch, stage_body);

        let stage = content_stage_sheet(&theme)
            .p(px(density.card_pad()))
            .gap(px(density.section_gap()))
            .child(kpi_row)
            .children(compact_top_bar)
            .child(stage_body);

        let sidebar_slot =
            animated_sidebar_slot("services-sidebar", 200.0, show_sidebar, window, cx, sidebar);

        div()
            .size_full()
            .flex()
            .flex_row()
            .child(sidebar_slot)
            .child(stage)
    }
}
