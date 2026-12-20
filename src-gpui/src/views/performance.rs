use std::cmp::Ordering;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use coolview_app::AppLanguage;
use coolview_core::model::{CpuCoreMetric, HostStaticInfo, SystemSnapshot};
use coolview_view_logic::{
    MetricKind, TimeRange, build_dual_metric_series, build_metric_series, compact_disk_model,
    compact_freq_ghz, compact_gpu_model, format_bps, format_bytes, format_freq_mhz, format_pct,
    scrub_history_at_ratio,
};
use gpui_kit::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, MouseMoveEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task, Window,
    assets::IconName,
    component::tab::{Tab, TabBar},
    div, px,
};

use crate::i18n::t;
use crate::state::TelemetryEntity;
use crate::theme::{
    SHAPE_LG, SHAPE_MD, SHAPE_SM, SHAPE_XS, ThemePalette, UiDensity, mono_font_family,
};
use crate::widgets::anim::{cubic_ease_out, exp_smooth, lerp_hsla, morph_series};
use crate::widgets::butterfly_chart::{ButterflyChartConfig, butterfly_chart};
use crate::widgets::macos_chrome::{
    animated_sidebar_slot, content_stage_sheet, floating_glass_sidebar, glass_cluster,
    glass_slider_bg, sidebar_section_title, subpage_transition,
};
use crate::widgets::micro_bar::{full_width_bar, perceptual_throughput_ratio};
use crate::widgets::mini_sparkline::ambient_sparkline;
use crate::widgets::spline_chart::{
    ChartBoundsHandle, SecondarySeriesConfig, SplineChartConfig, new_chart_bounds_handle,
    pointer_x_to_ratio, spline_chart,
};

const MORPH_DURATION_MS: f32 = 180.0;
const MORPH_BUDGET_MS: f32 = 190.0;
const BAR_SETTLE_SECS: f32 = 0.240;
const BAR_TAU_SECS: f32 = 0.075;
const AUTOSCALE_TAU_SECS: f32 = 0.22;

#[derive(Clone)]
struct ChannelCardData {
    metric: MetricKind,
    title: &'static str,
    subtitle: String,
    primary_value: String,
    stroke: Hsla,
    spark_values: Vec<f32>,
    spark_max: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CpuMatrixMode {
    PhysicalCores,
    AllThreads,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CpuMatrixStyle {
    SpectrumEq,
    WaferDie,
}

/// Hardware Perspective ("硬件透视") — Horizontal Lens Deck + Asymmetric Dual-Canvas Cockpit.
pub struct PerformanceView {
    telemetry: TelemetryEntity,
    metric: MetricKind,
    last_rendered_metric: MetricKind,
    subpage_epoch: u64,
    range: TimeRange,
    cpu_matrix_mode: CpuMatrixMode,
    cpu_matrix_style: CpuMatrixStyle,
    cpu_cores_expanded: bool,
    hovered_core_key: Option<usize>,
    hover_ratio: Option<f32>,
    chart_bounds: ChartBoundsHandle,

    // 180ms metric / time-range spline & color morphing state
    last_rendered_normalized: Vec<f32>,
    last_rendered_colors: Option<(Hsla, Hsla)>,
    prev_normalized_series: Vec<f32>,
    prev_colors: Option<(Hsla, Hsla)>,
    morph_started_at: Option<Instant>,

    // Damped auto-scale, memoized series & frame-paced streaming state
    smoothed_max_value: Option<f32>,
    smoothed_secondary_max: Option<f32>,
    last_anim_frame: Instant,
    damped_bars: HashMap<String, f32>,
    peak_hold_bars: HashMap<String, f32>,
    last_snapshot_ts: u64,
    snapshot_changed_at: Option<Instant>,
    cached_series_key: Option<(u64, MetricKind, TimeRange)>,
    cached_raw_values: Vec<f32>,
    cached_primary_series: Vec<f32>,
    cached_secondary_series: Vec<f32>,
    frame_pace_task: Option<Task<()>>,
}

impl PerformanceView {
    pub fn new(telemetry: TelemetryEntity) -> Self {
        Self {
            telemetry,
            metric: MetricKind::Cpu,
            last_rendered_metric: MetricKind::Cpu,
            subpage_epoch: 0,
            range: TimeRange::Live60s,
            cpu_matrix_mode: CpuMatrixMode::PhysicalCores,
            cpu_matrix_style: CpuMatrixStyle::SpectrumEq,
            cpu_cores_expanded: false,
            hovered_core_key: None,
            hover_ratio: None,
            chart_bounds: new_chart_bounds_handle(),
            last_rendered_normalized: Vec::new(),
            last_rendered_colors: None,
            prev_normalized_series: Vec::new(),
            prev_colors: None,
            morph_started_at: None,
            smoothed_max_value: None,
            smoothed_secondary_max: None,
            last_anim_frame: Instant::now(),
            damped_bars: HashMap::new(),
            peak_hold_bars: HashMap::new(),
            last_snapshot_ts: 0,
            snapshot_changed_at: None,
            cached_series_key: None,
            cached_raw_values: Vec::new(),
            cached_primary_series: Vec::new(),
            cached_secondary_series: Vec::new(),
            frame_pace_task: None,
        }
    }

    /// Switch the active telemetry metric (used by Lens Deck clicks and cross-view jumps).
    pub fn set_metric(&mut self, metric: MetricKind, cx: &mut Context<Self>) {
        if self.metric != metric {
            self.begin_morph();
            self.metric = metric;
            self.smoothed_max_value = None;
            self.hover_ratio = None;
            self.hovered_core_key = None;
            self.cached_series_key = None;
            self.damped_bars.clear();
            self.peak_hold_bars.clear();
            cx.notify();
        } else if self.hover_ratio.is_some() {
            self.hover_ratio = None;
            cx.notify();
        }
    }

    fn schedule_paced_frame(&mut self, interval_ms: u64, cx: &mut Context<Self>) {
        self.frame_pace_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(interval_ms))
                .await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
    }

    fn metric_colors(metric: MetricKind, theme: &ThemePalette) -> (Hsla, Hsla) {
        match metric {
            MetricKind::Cpu => (theme.cpu_blue, theme.cpu_blue_fill),
            MetricKind::Memory => (theme.mem_violet, theme.mem_violet_fill),
            MetricKind::Gpu => (theme.gpu_emerald, theme.gpu_emerald_fill),
            MetricKind::Disk => (theme.disk_amber, theme.disk_amber_fill),
            MetricKind::Network => (theme.net_cyan, theme.net_cyan_fill),
        }
    }

    fn begin_morph(&mut self) {
        self.smoothed_max_value = None;
        self.smoothed_secondary_max = None;
        if !self.last_rendered_normalized.is_empty() {
            self.prev_normalized_series = self.last_rendered_normalized.clone();
            self.prev_colors = self.last_rendered_colors;
            self.morph_started_at = Some(Instant::now());
            self.last_anim_frame = Instant::now();
        }
    }

    fn damp_bar(&mut self, key: &str, target_ratio: f32, dt: f32, animate: bool) -> f32 {
        let target = target_ratio.clamp(0.0, 1.0);
        let next = if !animate {
            target
        } else {
            match self.damped_bars.get(key).copied() {
                Some(cur) => exp_smooth(cur, target, dt, BAR_TAU_SECS),
                None => target,
            }
        };
        self.damped_bars.insert(key.to_string(), next);
        next
    }

    fn format_link_speed(mbps: u32) -> String {
        if mbps >= 1_000 {
            let gbps = mbps as f32 / 1000.0;
            if (gbps - gbps.round()).abs() < 0.05 {
                format!("{gbps:.0} Gbps")
            } else {
                format!("{gbps:.1} Gbps")
            }
        } else {
            format!("{mbps} Mbps")
        }
    }

    fn format_compact_link_speed(mbps: u32) -> String {
        if mbps >= 1_000 {
            let gbps = mbps as f32 / 1000.0;
            if (gbps - gbps.round()).abs() < 0.05 {
                format!("{gbps:.0}G")
            } else {
                format!("{gbps:.1}G")
            }
        } else {
            format!("{mbps}M")
        }
    }

    fn render_chip(label: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> impl IntoElement {
        div()
            .h(px(20.0))
            .px(px(6.5))
            .rounded(px(SHAPE_XS))
            .bg(bg)
            .border_1()
            .border_color(fg.opacity(0.18))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(10.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .flex_shrink_0()
            .whitespace_nowrap()
            .child(label.into())
    }

    fn render_icon_chip(
        icon: IconName,
        label: impl Into<SharedString>,
        fg: Hsla,
        bg: Hsla,
    ) -> impl IntoElement {
        div()
            .h(px(24.0))
            .px(px(7.5))
            .rounded(px(SHAPE_SM))
            .bg(bg)
            .border_1()
            .border_color(fg.opacity(0.22))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.5))
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .flex_shrink_0()
            .whitespace_nowrap()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.5))
                    .child(icon),
            )
            .child(label.into())
    }

    fn format_rate_per_sec(rate: u64) -> String {
        if rate >= 1_000_000 {
            format!("{:.1}M/s", rate as f64 / 1_000_000.0)
        } else if rate >= 1_000 {
            format!("{}k/s", (rate as f64 / 1_000.0).round() as u64)
        } else {
            format!("{rate}/s")
        }
    }

    fn render_kv_row(
        label: &'static str,
        value: String,
        value_color: Hsla,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        div()
            .min_h(px(21.0))
            .py(px(0.5))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.text_muted)
                    .flex_shrink_0()
                    .child(label),
            )
            .child(
                div()
                    .min_w_0()
                    .font_family(mono_font_family())
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(value_color)
                    .text_right()
                    .truncate()
                    .child(SharedString::from(value)),
            )
    }

    fn render_labeled_bar_row(
        label: impl Into<SharedString>,
        value_text: String,
        ratio: f32,
        bar_color: Hsla,
        density: UiDensity,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .text_size(px(12.0))
                    .child(
                        div()
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .truncate()
                            .child(label.into()),
                    )
                    .child(
                        div()
                            .min_w(px(44.0))
                            .flex_shrink_0()
                            .font_family(mono_font_family())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .text_right()
                            .child(SharedString::from(value_text)),
                    ),
            )
            .child(full_width_bar(
                ratio,
                bar_color,
                theme.surface_highest,
                density.bar_height(),
            ))
    }

    fn render_companion_header_badge(icon: IconName, fg: Hsla, bg: Hsla) -> impl IntoElement {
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

    fn render_empty_state(
        icon: IconName,
        message: &'static str,
        density: UiDensity,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        div()
            .p(px(density.card_pad()))
            .rounded(px(SHAPE_MD))
            .bg(theme.stage_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.surface_high)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.0))
                    .text_color(theme.text_muted)
                    .flex_shrink_0()
                    .child(icon),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.5))
                    .text_color(theme.text_muted)
                    .child(message),
            )
    }

    fn render_sidebar_channel_card(
        &self,
        idx: usize,
        card: ChannelCardData,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.metric == card.metric;
        let metric = card.metric;
        let is_placeholder_val = card.primary_value == "—" || card.primary_value == "N/A";
        let mono_font = mono_font_family();
        let hover_bg = theme.row_hover;
        let hover_border = theme.border_subtle;
        let active_border = card.stroke.opacity(if theme.is_dark { 0.34 } else { 0.28 });

        let mut el = div()
            .id(("hw-sidebar-channel", idx))
            .relative()
            .w_full()
            .min_h(px(64.0))
            .pl(px(12.0))
            .pr(px(10.0))
            .pt(px(8.0))
            .pb(px(10.0))
            .rounded(px(SHAPE_SM))
            .border_1()
            .border_color(if active {
                active_border
            } else {
                theme.transparent
            })
            .cursor_pointer()
            .overflow_hidden()
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(4.5))
            .hover(move |s| {
                if active {
                    s
                } else {
                    s.bg(hover_bg).border_color(hover_border)
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.telemetry
                    .update(cx, |s, cx| s.set_performance_metric(metric, cx));
                this.set_metric(metric, cx);
            }));

        if active {
            el = el.bg(glass_slider_bg(theme));
            if !theme.is_dark {
                el = el.shadow_xs();
            }
        }

        if !is_placeholder_val {
            let spark_stroke = card.stroke.opacity(if active {
                if theme.is_dark { 0.44 } else { 0.40 }
            } else if theme.is_dark {
                0.28
            } else {
                0.24
            });
            let spark_fill = card.stroke.opacity(if active {
                if theme.is_dark { 0.13 } else { 0.085 }
            } else if theme.is_dark {
                0.075
            } else {
                0.045
            });
            el = el.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(25.0))
                    .overflow_hidden()
                    .child(ambient_sparkline(
                        card.spark_values,
                        card.spark_max,
                        spark_stroke,
                        spark_fill,
                    )),
            );
        }

        if active {
            el = el.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(7.0))
                    .bottom(px(7.0))
                    .w(px(2.5))
                    .rounded_r(px(2.0))
                    .bg(card.stroke),
            );
        }

        el.child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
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
                                .w(px(6.0))
                                .h(px(6.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(card.stroke),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .line_height(gpui_kit::relative(1.25))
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
                                .truncate()
                                .child(card.title),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family(mono_font)
                        .text_size(px(12.5))
                        .line_height(gpui_kit::relative(1.2))
                        .font_weight(FontWeight::BOLD)
                        .text_color(if active {
                            card.stroke
                        } else {
                            theme.text_primary
                        })
                        .whitespace_nowrap()
                        .child(SharedString::from(card.primary_value)),
                ),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .font_family(mono_font)
                .text_size(px(10.5))
                .line_height(gpui_kit::relative(1.25))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    theme.text_secondary
                } else {
                    theme.text_muted
                })
                .truncate()
                .child(SharedString::from(card.subtitle)),
        )
        .into_any_element()
    }

    fn render_compact_channel_switcher(
        &self,
        cards: Vec<ChannelCardData>,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active_metric = self.metric;
        let mono_font = mono_font_family();
        let hover_bg = theme.row_hover;

        glass_cluster(theme)
            .w_full()
            .h(px(34.0))
            .flex_shrink_0()
            .children(cards.into_iter().enumerate().map(|(idx, card)| {
                let active = active_metric == card.metric;
                let metric = card.metric;
                let mut item = div()
                    .id(("hw-compact-channel", idx))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(px(8.0))
                    .rounded(px(SHAPE_SM))
                    .border_1()
                    .border_color(if active {
                        theme.border_subtle
                    } else {
                        theme.transparent
                    })
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(5.0))
                    .hover(move |s| if active { s } else { s.bg(hover_bg) })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.telemetry
                            .update(cx, |s, cx| s.set_performance_metric(metric, cx));
                        this.set_metric(metric, cx);
                    }));

                if active {
                    item = item.bg(glass_slider_bg(theme));
                    if !theme.is_dark {
                        item = item.shadow_xs();
                    }
                }

                item.child(
                    div()
                        .w(px(6.0))
                        .h(px(6.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(card.stroke),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(12.0))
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
                        .truncate()
                        .child(card.title),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family(mono_font)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(if active {
                            card.stroke
                        } else {
                            theme.text_muted
                        })
                        .whitespace_nowrap()
                        .child(SharedString::from(card.primary_value)),
                )
            }))
            .into_any_element()
    }

    fn render_range_segmented(
        &self,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let ranges = [
            (TimeRange::Live60s, "60s"),
            (TimeRange::Min15, "15m"),
            (TimeRange::Hour1, "1h"),
            (TimeRange::Hour24, "24h"),
        ];
        let active_range = self.range;
        let selected_idx = ranges
            .iter()
            .position(|(r, _)| *r == active_range)
            .unwrap_or(0);
        let weak = cx.entity().downgrade();

        let mut bar = TabBar::new("perf-time-range-tabs")
            .segmented()
            .flex_shrink_0()
            .h(px(30.0))
            .bg(theme.glass_cluster_bg)
            .rounded(px(SHAPE_MD))
            .border_1()
            .border_color(theme.glass_outer_edge)
            .selected_index(selected_idx)
            .on_click(move |ix, _window, cx| {
                if let Some(&(r, _)) = ranges.get(*ix) {
                    let _ = weak.update(cx, |this, cx| {
                        if this.range != r {
                            this.begin_morph();
                            this.range = r;
                            this.hover_ratio = None;
                            this.cached_series_key = None;
                            cx.notify();
                        }
                    });
                }
            });
        if !theme.is_dark {
            bar = bar.shadow_xs();
        }

        for &(r, label) in &ranges {
            let active = active_range == r;
            bar = bar.child(
                Tab::new().aria_label(label).child(
                    div()
                        .px(px(2.0))
                        .font_family(mono_font_family())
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

    /// Calibrated 5-tier thermal load ramp returning `(background, border, usage_text_fg)`
    /// with guaranteed contrast in both Light and Dark themes.
    fn core_thermal_style(usage_pct: f32, theme: &ThemePalette) -> (Hsla, Hsla, Hsla) {
        if usage_pct >= 90.0 {
            let c = theme.status_critical;
            (
                c.opacity(if theme.is_dark { 0.22 } else { 0.13 }),
                c.opacity(if theme.is_dark { 0.46 } else { 0.36 }),
                c,
            )
        } else if usage_pct >= 75.0 {
            let c = theme.status_warning;
            (
                c.opacity(if theme.is_dark { 0.20 } else { 0.13 }),
                c.opacity(if theme.is_dark { 0.42 } else { 0.34 }),
                c,
            )
        } else if usage_pct >= 40.0 {
            let c = theme.cpu_blue;
            (
                c.opacity(if theme.is_dark { 0.20 } else { 0.13 }),
                c.opacity(if theme.is_dark { 0.34 } else { 0.26 }),
                c,
            )
        } else if usage_pct >= 5.0 {
            let c = theme.cpu_blue;
            (
                c.opacity(if theme.is_dark { 0.09 } else { 0.06 }),
                theme.border_subtle,
                theme.text_primary,
            )
        } else {
            (theme.stage_bg, theme.border_subtle, theme.text_secondary)
        }
    }

    fn render_cpu_mode_toggle(
        &self,
        theme: &ThemePalette,
        lang: AppLanguage,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let modes = [
            (CpuMatrixMode::PhysicalCores, t(lang, "物理核", "Cores")),
            (CpuMatrixMode::AllThreads, t(lang, "全线程", "Threads")),
        ];
        let active_mode = self.cpu_matrix_mode;
        let selected_idx = modes
            .iter()
            .position(|(m, _)| *m == active_mode)
            .unwrap_or(0);
        let weak = cx.entity().downgrade();

        let mut bar = TabBar::new("cpu-matrix-mode-tabs")
            .segmented()
            .flex_shrink_0()
            .h(px(30.0))
            .bg(theme.glass_cluster_bg)
            .rounded(px(SHAPE_MD))
            .border_1()
            .border_color(theme.glass_outer_edge)
            .selected_index(selected_idx)
            .on_click(move |ix, _window, cx| {
                if let Some(&(mode, _)) = modes.get(*ix) {
                    let _ = weak.update(cx, |this, cx| {
                        if this.cpu_matrix_mode != mode {
                            this.cpu_matrix_mode = mode;
                            cx.notify();
                        }
                    });
                }
            });

        for (mode, label) in modes {
            let active = active_mode == mode;
            bar = bar.child(
                Tab::new().child(
                    div()
                        .text_size(px(11.0))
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
                        .whitespace_nowrap()
                        .child(label),
                ),
            );
        }
        if !theme.is_dark {
            bar = bar.shadow_xs();
        }
        bar
    }

    fn find_core_metric(cores: &[CpuCoreMetric], tid: usize) -> Option<&CpuCoreMetric> {
        cores
            .iter()
            .find(|c| c.index == tid)
            .or_else(|| cores.get(tid))
    }

    fn format_cache_summary(l1: Option<u64>, l2: Option<u64>, l3: Option<u64>) -> String {
        let mut parts = Vec::with_capacity(3);
        if let Some(b) = l1.filter(|&b| b > 0) {
            parts.push(format!("L1 {}", format_bytes(b)));
        }
        if let Some(b) = l2.filter(|&b| b > 0) {
            parts.push(format!("L2 {}", format_bytes(b)));
        }
        if let Some(b) = l3.filter(|&b| b > 0) {
            parts.push(format!("L3 {}", format_bytes(b)));
        }
        if parts.is_empty() {
            "—".to_string()
        } else {
            parts.join(" / ")
        }
    }

    fn update_peak_hold(&mut self, key: &str, current: f32, dt: f32) -> f32 {
        let clamped = current.clamp(0.0, 1.0);
        let entry = self
            .peak_hold_bars
            .entry(key.to_string())
            .or_insert(clamped);
        if clamped >= *entry {
            *entry = clamped;
        } else {
            let decay = 0.28 * dt.clamp(0.0, 0.25);
            *entry = (*entry - decay).max(clamped);
        }
        *entry
    }

    fn render_cpu_style_toggle(
        &self,
        theme: &ThemePalette,
        lang: AppLanguage,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let styles = [
            (CpuMatrixStyle::SpectrumEq, t(lang, "频谱", "EQ")),
            (CpuMatrixStyle::WaferDie, t(lang, "晶格", "Die")),
        ];
        let active_style = self.cpu_matrix_style;
        let selected_idx = styles
            .iter()
            .position(|(s, _)| *s == active_style)
            .unwrap_or(0);
        let weak = cx.entity().downgrade();

        let mut bar = TabBar::new("cpu-matrix-style-tabs")
            .segmented()
            .flex_shrink_0()
            .h(px(30.0))
            .bg(theme.glass_cluster_bg)
            .rounded(px(SHAPE_MD))
            .border_1()
            .border_color(theme.glass_outer_edge)
            .selected_index(selected_idx)
            .on_click(move |ix, _window, cx| {
                if let Some(&(style, _)) = styles.get(*ix) {
                    let _ = weak.update(cx, |this, cx| {
                        if this.cpu_matrix_style != style {
                            this.cpu_matrix_style = style;
                            this.hovered_core_key = None;
                            cx.notify();
                        }
                    });
                }
            });

        for (style, label) in styles {
            let active = active_style == style;
            bar = bar.child(
                Tab::new().child(
                    div()
                        .text_size(px(11.0))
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
                        .whitespace_nowrap()
                        .child(label),
                ),
            );
        }
        if !theme.is_dark {
            bar = bar.shadow_xs();
        }
        bar
    }

    fn spectrum_bar_color(usage_pct: f32, ccd_accent: Hsla, theme: &ThemePalette) -> Hsla {
        if usage_pct >= 88.0 {
            theme.status_critical
        } else if usage_pct >= 65.0 {
            theme.status_warning
        } else if usage_pct >= 8.0 {
            ccd_accent
        } else {
            ccd_accent.opacity(if theme.is_dark { 0.42 } else { 0.36 })
        }
    }

    /// Renders a single vertical track (height `bar_h` px) with responsive width, gentle low-load
    /// perceptual lift, ultra-subtle idle rail, and Peak-Hold cap.
    fn render_vertical_eq_track(
        ratio: f32,
        peak_ratio: f32,
        bar_color: Hsla,
        max_bar_w: f32,
        bar_h: f32,
        theme: &ThemePalette,
    ) -> AnyElement {
        let clamped = ratio.clamp(0.0, 1.0);
        let visual = clamped.powf(0.72);
        let fill_px = (visual * bar_h).round().max(3.0);
        let peak_clamped = peak_ratio.clamp(0.0, 1.0);
        let peak_visual = peak_clamped.powf(0.72);
        let show_peak = peak_clamped > clamped + 0.04 && peak_clamped > 0.08;
        let peak_bottom_px = ((peak_visual * bar_h).round() - 2.0).clamp(4.0, bar_h - 2.0);
        let track_bg = if theme.is_dark {
            theme.surface_highest.opacity(0.18)
        } else {
            theme.pill_track_bg.opacity(0.32)
        };

        let mut rail = div()
            .relative()
            .flex_1()
            .min_w(px(3.0))
            .max_w(px(max_bar_w))
            .h(px(bar_h))
            .rounded(px(3.0))
            .bg(track_bg)
            .overflow_hidden()
            .flex()
            .flex_col()
            .justify_end()
            .child(div().w_full().h(px(fill_px)).rounded(px(3.0)).bg(bar_color));

        if show_peak {
            let cap_color = if theme.is_dark {
                bar_color.opacity(0.95)
            } else {
                bar_color
            };
            rail = rail.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .right(px(0.0))
                    .bottom(px(peak_bottom_px))
                    .h(px(2.0))
                    .rounded(px(1.0))
                    .bg(cap_color),
            );
        }

        rail.into_any_element()
    }

    /// Core Spectrum EQ column — dual-track (`T0`/`T1`) in Physical Core mode, or single-track in Thread mode.
    #[allow(clippy::too_many_arguments)]
    fn render_spectrum_column(
        &mut self,
        id_prefix: &'static str,
        hover_key: usize,
        label_idx: usize,
        t0_tid: usize,
        t0_usage: f32,
        t1: Option<(usize, f32)>,
        ccd_accent: Hsla,
        bar_h: f32,
        show_label: bool,
        theme: &ThemePalette,
        dt: f32,
        animate_bars: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let k0 = format!("cpu:core:{t0_tid}");
        let r0 = self.damp_bar(&k0, t0_usage / 100.0, dt, animate_bars);
        let p0 = self.update_peak_hold(&k0, r0, dt);
        let c0 = Self::spectrum_bar_color(t0_usage, ccd_accent, theme);

        let t1_track = t1.map(|(t1_tid, t1_usage)| {
            let k1 = format!("cpu:core:{t1_tid}");
            let r1 = self.damp_bar(&k1, t1_usage / 100.0, dt, animate_bars);
            let p1 = self.update_peak_hold(&k1, r1, dt);
            let c1 = Self::spectrum_bar_color(t1_usage, ccd_accent, theme);
            (r1, p1, c1)
        });

        let is_hovered = self.hovered_core_key == Some(hover_key);
        let max_bar_w = if t1_track.is_some() { 11.0 } else { 14.0 };
        let track_group_max_w = if t1_track.is_some() { 24.0 } else { 14.0 };

        let mut tracks = div()
            .w_full()
            .max_w(px(track_group_max_w))
            .flex()
            .flex_row()
            .items_end()
            .justify_center()
            .gap(px(2.0))
            .child(Self::render_vertical_eq_track(
                r0, p0, c0, max_bar_w, bar_h, theme,
            ));

        if let Some((r1, p1, c1)) = t1_track {
            tracks = tracks.child(Self::render_vertical_eq_track(
                r1, p1, c1, max_bar_w, bar_h, theme,
            ));
        }

        let hover_bg = if theme.is_dark {
            ccd_accent.opacity(0.10)
        } else {
            ccd_accent.opacity(0.08)
        };

        div()
            .id((id_prefix, hover_key))
            .flex_1()
            .min_w(px(0.0))
            .py(px(3.0))
            .px(px(1.5))
            .rounded(px(SHAPE_XS))
            .bg(if is_hovered {
                hover_bg
            } else {
                theme.transparent
            })
            .cursor_pointer()
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    if this.hovered_core_key != Some(hover_key) {
                        this.hovered_core_key = Some(hover_key);
                        cx.notify();
                    }
                } else if this.hovered_core_key == Some(hover_key) {
                    this.hovered_core_key = None;
                    cx.notify();
                }
            }))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.0))
            .child(tracks)
            .children(show_label.then(|| {
                div()
                    .font_family(mono_font_family())
                    .text_size(px(10.5))
                    .font_weight(if is_hovered {
                        FontWeight::BOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if is_hovered {
                        ccd_accent
                    } else {
                        theme.text_muted
                    })
                    .whitespace_nowrap()
                    .child(format!("{label_idx:02}"))
            }))
            .into_any_element()
    }

    /// Wafer Die Heatmap cell — compact borderless luminescent silicon tile.
    #[allow(clippy::too_many_arguments)]
    fn render_wafer_die_cell(
        &mut self,
        id_prefix: &'static str,
        hover_key: usize,
        tid: usize,
        usage_pct: f32,
        ccd_accent: Hsla,
        cell_h: f32,
        theme: &ThemePalette,
        dt: f32,
        animate_bars: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = format!("cpu:core:{tid}");
        let _damped = self.damp_bar(&key, usage_pct / 100.0, dt, animate_bars);
        let (cell_bg, cell_border, usage_fg) = Self::core_thermal_style(usage_pct, theme);
        let is_hovered = self.hovered_core_key == Some(hover_key);
        let active_bg = if usage_pct < 12.0 {
            if theme.is_dark {
                theme.surface_high.opacity(0.65)
            } else {
                theme.pill_track_bg.opacity(0.65)
            }
        } else if usage_pct < 40.0 {
            ccd_accent.opacity(if theme.is_dark { 0.24 } else { 0.16 })
        } else {
            cell_bg
        };
        let border_col = if is_hovered {
            ccd_accent
        } else if usage_pct >= 40.0 {
            cell_border
        } else {
            theme.transparent
        };

        div()
            .id((id_prefix, tid))
            .flex_1()
            .min_w(px(0.0))
            .h(px(cell_h))
            .rounded(px(SHAPE_XS))
            .bg(active_bg)
            .border_1()
            .border_color(border_col)
            .cursor_pointer()
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    if this.hovered_core_key != Some(hover_key) {
                        this.hovered_core_key = Some(hover_key);
                        cx.notify();
                    }
                } else if this.hovered_core_key == Some(hover_key) {
                    this.hovered_core_key = None;
                    cx.notify();
                }
            }))
            .flex()
            .items_center()
            .justify_center()
            .children((usage_pct >= 18.0 || is_hovered).then(|| {
                div()
                    .font_family(mono_font_family())
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if is_hovered { ccd_accent } else { usage_fg })
                    .whitespace_nowrap()
                    .child(format!("{usage_pct:.0}"))
            }))
            .into_any_element()
    }

    /// Embedded CPU Core Spectrum EQ / Wafer Die Heatmap inside `#performance-spline-surface` (`osc_well`).
    #[allow(clippy::too_many_arguments)]
    fn render_embedded_cpu_matrix(
        &mut self,
        snapshot: &SystemSnapshot,
        static_info: &HostStaticInfo,
        vw: f32,
        vh: f32,
        density: UiDensity,
        theme: &ThemePalette,
        lang: AppLanguage,
        dt: f32,
        animate_bars: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cores = &snapshot.cpu.cores;
        let core_count = cores.len();
        let physical_cores = if static_info.physical_cores > 0 {
            static_info.physical_cores
        } else {
            core_count
        };
        let logical_cores = if static_info.logical_cores > 0 {
            static_info.logical_cores
        } else {
            core_count
        };
        let is_smt = static_info.physical_cores > 0 && core_count > static_info.physical_cores;
        let show_physical = is_smt && self.cpu_matrix_mode == CpuMatrixMode::PhysicalCores;
        let style = self.cpu_matrix_style;

        // Build unified physical-core entries `(core_index, ccd_index, threads)`
        let physical_entries: Vec<(usize, usize, Vec<usize>)> =
            if !static_info.cpu_physical_core_map.is_empty() {
                static_info
                    .cpu_physical_core_map
                    .iter()
                    .map(|m| (m.core_index, m.ccd_index, m.threads.clone()))
                    .collect()
            } else {
                (0..physical_cores)
                    .map(|i| {
                        let threads = if core_count == physical_cores * 2 {
                            vec![i, i + physical_cores]
                        } else {
                            vec![i]
                        };
                        (i, 0, threads)
                    })
                    .collect()
            };

        let max_ccd = physical_entries
            .iter()
            .map(|(_, ccd, _)| *ccd)
            .max()
            .unwrap_or(0);
        let ccd_count = (max_ccd + 1).max(static_info.cpu_ccd_labels.len()).max(1);
        let has_multi_ccd = ccd_count >= 2 && !physical_entries.is_empty();

        // Group clusters (1 cluster for single-CCD, 2+ clusters for multi-CCD AMD CPUs)
        let cluster_indices: Vec<usize> = if has_multi_ccd {
            (0..ccd_count)
                .filter(|&c| physical_entries.iter().any(|(_, ccd, _)| *ccd == c))
                .collect()
        } else {
            vec![0]
        };

        if !self.cpu_cores_expanded {
            let mono_font = mono_font_family();
            let mut left_strip = div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(14.0));

            if has_multi_ccd {
                for (idx, &ccd_idx) in cluster_indices.iter().enumerate() {
                    if idx > 0 {
                        left_strip = left_strip.child(
                            div()
                                .w(px(1.0))
                                .h(px(14.0))
                                .bg(theme.border_subtle)
                                .flex_shrink_0(),
                        );
                    }
                    let mut load_sum = 0.0_f32;
                    let mut load_cnt = 0_usize;
                    for (_, c, threads) in &physical_entries {
                        if *c != ccd_idx {
                            continue;
                        }
                        for &tid in threads {
                            if let Some(m) = Self::find_core_metric(cores, tid) {
                                load_sum += m.usage_pct;
                                load_cnt += 1;
                            }
                        }
                    }
                    let ccd_avg = if load_cnt > 0 {
                        (load_sum / load_cnt as f32).clamp(0.0, 100.0)
                    } else {
                        0.0
                    };
                    let ccd_ratio = self.damp_bar(
                        &format!("cpu:ccd:{ccd_idx}"),
                        ccd_avg / 100.0,
                        dt,
                        animate_bars,
                    );
                    let ccd_accent = if ccd_idx == 0 {
                        theme.cpu_blue
                    } else {
                        theme.mem_violet
                    };
                    let ccd_label = static_info
                        .cpu_ccd_labels
                        .get(ccd_idx)
                        .cloned()
                        .unwrap_or_else(|| format!("CCD {ccd_idx}"));

                    left_strip = left_strip.child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(ccd_accent)
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_secondary)
                                    .whitespace_nowrap()
                                    .truncate()
                                    .child(SharedString::from(ccd_label)),
                            )
                            .child(div().w(px(60.0)).flex_shrink_0().child(full_width_bar(
                                ccd_ratio,
                                ccd_accent,
                                theme.pill_track_bg,
                                4.5,
                            )))
                            .child(
                                div()
                                    .min_w(px(40.0))
                                    .text_right()
                                    .font_family(mono_font)
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(ccd_accent)
                                    .whitespace_nowrap()
                                    .flex_shrink_0()
                                    .child(format_pct(ccd_avg)),
                            ),
                    );
                }
            } else {
                left_strip = left_strip
                    .child(Self::render_chip(
                        format!("{physical_cores}C / {logical_cores}T"),
                        theme.cpu_blue,
                        theme.cpu_blue_fill,
                    ))
                    .child(
                        div()
                            .font_family(mono_font)
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .whitespace_nowrap()
                            .child(format!(
                                "{} {:.1}% / {} {:.1}%",
                                t(lang, "用户", "User"),
                                snapshot.cpu.user_pct,
                                t(lang, "内核", "Sys"),
                                snapshot.cpu.system_pct
                            )),
                    )
                    .child(
                        div()
                            .w(px(1.0))
                            .h(px(14.0))
                            .bg(theme.border_subtle)
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .font_family(mono_font)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.cpu_blue)
                            .whitespace_nowrap()
                            .child(format!(
                                "{} {}",
                                t(lang, "均频", "Avg Clock"),
                                compact_freq_ghz(snapshot.cpu.avg_freq_mhz)
                            )),
                    );
            }

            let expand_hover_bg = theme.surface_high;
            let expand_hover_border = theme.border_strong;
            let expand_hover_fg = theme.text_primary;
            let expand_btn = div()
                .id("cpu-cores-expand-toggle")
                .h(px(26.0))
                .px(px(9.0))
                .rounded(px(SHAPE_SM))
                .bg(theme.surface_container)
                .border_1()
                .border_color(theme.border_subtle)
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.5))
                .flex_shrink_0()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_secondary)
                .hover(move |s| {
                    s.bg(expand_hover_bg)
                        .border_color(expand_hover_border)
                        .text_color(expand_hover_fg)
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cpu_cores_expanded = true;
                    cx.notify();
                }))
                .child(t(lang, "逐核详情", "Cores"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.0))
                        .child(IconName::ChevronDown),
                );

            return div()
                .flex_shrink_0()
                .border_t_1()
                .border_color(theme.border_subtle)
                .pt(px(8.0))
                .mt(px(6.0))
                .min_h(px(34.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(left_strip)
                .child(expand_btn)
                .into_any_element();
        }

        // Build live hover precision readout pill when user sweeps over any EQ bar or Die cell
        let hover_readout: Option<(String, Hsla)> = self.hovered_core_key.and_then(|key| {
            if show_physical {
                let (phys_idx, ccd_idx, threads) =
                    physical_entries.iter().find(|(p, _, _)| *p == key)?;
                let t0_tid = threads.first().copied().unwrap_or(*phys_idx);
                let t0 = Self::find_core_metric(cores, t0_tid);
                let t0_pct = t0.map(|c| c.usage_pct).unwrap_or(0.0);
                let mut peak_freq = t0.map(|c| c.freq_mhz).unwrap_or(0);
                let t1_pct = threads.get(1).copied().and_then(|t1_tid| {
                    let m = Self::find_core_metric(cores, t1_tid)?;
                    peak_freq = peak_freq.max(m.freq_mhz);
                    Some(m.usage_pct)
                });
                let ccd_tag = if has_multi_ccd {
                    let lbl = static_info
                        .cpu_ccd_labels
                        .get(*ccd_idx)
                        .cloned()
                        .unwrap_or_else(|| format!("CCD {ccd_idx}"));
                    format!(" · {lbl}")
                } else {
                    String::new()
                };
                let accent = if *ccd_idx == 0 {
                    theme.cpu_blue
                } else {
                    theme.mem_violet
                };
                let text = match t1_pct {
                    Some(p1) => format!(
                        "C{phys_idx:02}{ccd_tag} · T0 {t0_pct:.0}% / T1 {p1:.0}% · {}",
                        compact_freq_ghz(peak_freq)
                    ),
                    None => format!(
                        "C{phys_idx:02}{ccd_tag} · {t0_pct:.0}% · {}",
                        compact_freq_ghz(peak_freq)
                    ),
                };
                Some((text, accent))
            } else {
                let m = Self::find_core_metric(cores, key)?;
                let ccd_idx = physical_entries
                    .iter()
                    .find(|(_, _, ts)| ts.contains(&m.index))
                    .map(|(_, c, _)| *c)
                    .unwrap_or(0);
                let accent = if ccd_idx == 0 {
                    theme.cpu_blue
                } else {
                    theme.mem_violet
                };
                Some((
                    format!(
                        "#{:02} · {:.0}% · {}",
                        m.index,
                        m.usage_pct,
                        compact_freq_ghz(m.freq_mhz)
                    ),
                    accent,
                ))
            }
        });

        let title_str = match style {
            CpuMatrixStyle::SpectrumEq => t(lang, "核心频谱", "Core Spectrum"),
            CpuMatrixStyle::WaferDie => t(lang, "硅片晶格", "Wafer Die"),
        };

        let mut left_header = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(7.0))
            .min_w_0()
            .child(
                div()
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded_full()
                    .bg(theme.cpu_blue)
                    .flex_shrink_0(),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child(title_str),
            )
            .child(Self::render_chip(
                format!("{physical_cores}C / {logical_cores}T"),
                theme.cpu_blue,
                theme.cpu_blue_fill,
            ));

        if let Some((readout, accent)) = hover_readout {
            left_header = left_header.child(
                div()
                    .h(px(21.0))
                    .px(px(8.0))
                    .rounded(px(SHAPE_XS))
                    .bg(accent.opacity(if theme.is_dark { 0.16 } else { 0.12 }))
                    .border_1()
                    .border_color(accent.opacity(0.32))
                    .flex()
                    .items_center()
                    .font_family(mono_font_family())
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent)
                    .whitespace_nowrap()
                    .child(readout),
            );
        } else {
            left_header = left_header.child(
                div()
                    .h(px(21.0))
                    .flex()
                    .items_center()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .whitespace_nowrap()
                    .child(t(
                        lang,
                        "悬停查看单核频率与占比",
                        "Hover for per-core frequency & load",
                    )),
            );
        }

        let collapse_hover_bg = theme.surface_high;
        let collapse_hover_border = theme.border_strong;
        let collapse_hover_fg = theme.text_primary;
        let collapse_btn = div()
            .id("cpu-cores-collapse-toggle")
            .h(px(26.0))
            .px(px(9.0))
            .rounded(px(SHAPE_SM))
            .bg(theme.surface_container)
            .border_1()
            .border_color(theme.border_subtle)
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.5))
            .flex_shrink_0()
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_secondary)
            .hover(move |s| {
                s.bg(collapse_hover_bg)
                    .border_color(collapse_hover_border)
                    .text_color(collapse_hover_fg)
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.cpu_cores_expanded = false;
                this.hovered_core_key = None;
                cx.notify();
            }))
            .child(t(lang, "收起", "Hide"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .child(IconName::ChevronUp),
            );

        let right_controls = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .flex_shrink_0()
            .child(self.render_cpu_style_toggle(theme, lang, cx))
            .children(is_smt.then(|| self.render_cpu_mode_toggle(theme, lang, cx)))
            .child(collapse_btn);

        let header = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(left_header)
            .child(right_controls);

        let side_by_side_ccds = has_multi_ccd && cluster_indices.len() == 2 && vw >= 880.0;
        let mut stage_clusters = div().w_full().flex().gap(px(12.0));
        stage_clusters = if side_by_side_ccds {
            stage_clusters.flex_row().items_stretch()
        } else {
            stage_clusters.flex_col()
        };

        let mut rendered_clusters = 0_usize;
        for &ccd_idx in &cluster_indices {
            let ccd_cores: Vec<(usize, Vec<usize>)> = if has_multi_ccd {
                physical_entries
                    .iter()
                    .filter(|(_, c, _)| *c == ccd_idx)
                    .map(|(p, _, ts)| (*p, ts.clone()))
                    .collect()
            } else {
                physical_entries
                    .iter()
                    .map(|(p, _, ts)| (*p, ts.clone()))
                    .collect()
            };
            if ccd_cores.is_empty() {
                continue;
            }

            if side_by_side_ccds && rendered_clusters > 0 {
                stage_clusters = stage_clusters.child(
                    div()
                        .w(px(1.0))
                        .bg(theme.border_subtle)
                        .my(px(2.0))
                        .flex_shrink_0(),
                );
            }
            rendered_clusters += 1;

            let ccd_accent = if ccd_idx == 0 {
                theme.cpu_blue
            } else {
                theme.mem_violet
            };

            let mut load_sum = 0.0_f32;
            let mut load_cnt = 0_usize;
            for (_, threads) in &ccd_cores {
                for &tid in threads {
                    if let Some(m) = Self::find_core_metric(cores, tid) {
                        load_sum += m.usage_pct;
                        load_cnt += 1;
                    }
                }
            }
            let ccd_avg = if load_cnt > 0 {
                (load_sum / load_cnt as f32).clamp(0.0, 100.0)
            } else {
                0.0
            };

            let mut cluster_box = div().flex_1().min_w_0().flex().flex_col().gap(px(6.0));

            if has_multi_ccd {
                let ccd_label = static_info
                    .cpu_ccd_labels
                    .get(ccd_idx)
                    .cloned()
                    .unwrap_or_else(|| format!("CCD {ccd_idx}"));
                cluster_box = cluster_box.child(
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
                                .gap(px(6.0))
                                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(ccd_accent))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_secondary)
                                        .child(ccd_label),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font_family())
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child(format!("{}C", ccd_cores.len())),
                                ),
                        )
                        .child(
                            div()
                                .font_family(mono_font_family())
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ccd_accent)
                                .child(format_pct(ccd_avg)),
                        ),
                );
            }

            match style {
                CpuMatrixStyle::SpectrumEq => {
                    let vh_bonus = if vh >= 980.0 {
                        12.0
                    } else if vh >= 840.0 {
                        6.0
                    } else {
                        0.0
                    };
                    let eq_phys_h = match density {
                        UiDensity::Compact => 52.0,
                        UiDensity::Standard => 64.0,
                        UiDensity::Spacious => 78.0,
                    } + vh_bonus;
                    let eq_thread_h = match density {
                        UiDensity::Compact => 48.0,
                        UiDensity::Standard => 58.0,
                        UiDensity::Spacious => 70.0,
                    } + vh_bonus;
                    if show_physical {
                        let bar_h = eq_phys_h;
                        let show_labels = ccd_cores.len() <= 16;
                        let mut eq_row = div().w_full().flex().flex_row().items_end().gap(px(2.0));
                        for (phys_idx, threads) in &ccd_cores {
                            let t0_tid = threads.first().copied().unwrap_or(*phys_idx);
                            let t0_usage = Self::find_core_metric(cores, t0_tid)
                                .map(|c| c.usage_pct)
                                .unwrap_or(0.0);
                            let t1 = threads.get(1).copied().map(|t1_tid| {
                                let u = Self::find_core_metric(cores, t1_tid)
                                    .map(|c| c.usage_pct)
                                    .unwrap_or(0.0);
                                (t1_tid, u)
                            });
                            eq_row = eq_row.child(self.render_spectrum_column(
                                "eq-phys-core",
                                *phys_idx,
                                *phys_idx,
                                t0_tid,
                                t0_usage,
                                t1,
                                ccd_accent,
                                bar_h,
                                show_labels,
                                theme,
                                dt,
                                animate_bars,
                                cx,
                            ));
                        }
                        cluster_box = cluster_box.child(eq_row);
                    } else {
                        let mut thread_ids: Vec<usize> = ccd_cores
                            .iter()
                            .flat_map(|(_, ts)| ts.iter().copied())
                            .collect();
                        thread_ids.sort_unstable();
                        thread_ids.dedup();
                        if !has_multi_ccd && thread_ids.len() < core_count {
                            thread_ids = cores.iter().map(|c| c.index).collect();
                        }
                        let bar_h = eq_thread_h;
                        let show_labels = thread_ids.len() <= 16;
                        let mut eq_row = div().w_full().flex().flex_row().items_end().gap(px(1.5));
                        for tid in thread_ids {
                            let usage = Self::find_core_metric(cores, tid)
                                .map(|c| c.usage_pct)
                                .unwrap_or(0.0);
                            eq_row = eq_row.child(self.render_spectrum_column(
                                "eq-thread-core",
                                tid,
                                tid,
                                tid,
                                usage,
                                None,
                                ccd_accent,
                                bar_h,
                                show_labels,
                                theme,
                                dt,
                                animate_bars,
                                cx,
                            ));
                        }
                        cluster_box = cluster_box.child(eq_row);
                    }
                }
                CpuMatrixStyle::WaferDie => {
                    let die_cell_h = match density {
                        UiDensity::Compact => 20.0,
                        UiDensity::Standard => 24.0,
                        UiDensity::Spacious => 28.0,
                    };
                    if show_physical {
                        let mut t0_row = div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .w(px(18.0))
                                    .flex_shrink_0()
                                    .font_family(mono_font_family())
                                    .text_size(px(10.5))
                                    .text_color(theme.text_muted)
                                    .child("T0"),
                            );
                        let has_any_t1 = ccd_cores.iter().any(|(_, ts)| ts.len() > 1);
                        let mut t1_row = div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .w(px(18.0))
                                    .flex_shrink_0()
                                    .font_family(mono_font_family())
                                    .text_size(px(10.5))
                                    .text_color(theme.text_muted)
                                    .child("T1"),
                            );

                        for (phys_idx, threads) in &ccd_cores {
                            let t0_tid = threads.first().copied().unwrap_or(*phys_idx);
                            let t0_usage = Self::find_core_metric(cores, t0_tid)
                                .map(|c| c.usage_pct)
                                .unwrap_or(0.0);
                            t0_row = t0_row.child(self.render_wafer_die_cell(
                                "die-t0",
                                *phys_idx,
                                t0_tid,
                                t0_usage,
                                ccd_accent,
                                die_cell_h,
                                theme,
                                dt,
                                animate_bars,
                                cx,
                            ));
                            if has_any_t1 {
                                if let Some(&t1_tid) = threads.get(1) {
                                    let t1_usage = Self::find_core_metric(cores, t1_tid)
                                        .map(|c| c.usage_pct)
                                        .unwrap_or(0.0);
                                    t1_row = t1_row.child(self.render_wafer_die_cell(
                                        "die-t1",
                                        *phys_idx,
                                        t1_tid,
                                        t1_usage,
                                        ccd_accent,
                                        die_cell_h,
                                        theme,
                                        dt,
                                        animate_bars,
                                        cx,
                                    ));
                                } else {
                                    t1_row = t1_row.child(div().flex_1().min_w_0());
                                }
                            }
                        }

                        cluster_box = cluster_box
                            .child(t0_row)
                            .children(has_any_t1.then_some(t1_row));
                    } else {
                        let mut thread_ids: Vec<usize> = ccd_cores
                            .iter()
                            .flat_map(|(_, ts)| ts.iter().copied())
                            .collect();
                        thread_ids.sort_unstable();
                        thread_ids.dedup();
                        if !has_multi_ccd && thread_ids.len() < core_count {
                            thread_ids = cores.iter().map(|c| c.index).collect();
                        }
                        let cols = if thread_ids.len() <= 8 {
                            thread_ids.len().max(1)
                        } else if thread_ids.len() <= 16 {
                            8
                        } else {
                            thread_ids.len().div_ceil(2)
                        };
                        for chunk in thread_ids.chunks(cols) {
                            let mut row = div().w_full().flex().flex_row().gap(px(4.0));
                            for &tid in chunk {
                                let usage = Self::find_core_metric(cores, tid)
                                    .map(|c| c.usage_pct)
                                    .unwrap_or(0.0);
                                row = row.child(self.render_wafer_die_cell(
                                    "die-thread",
                                    tid,
                                    tid,
                                    usage,
                                    ccd_accent,
                                    die_cell_h,
                                    theme,
                                    dt,
                                    animate_bars,
                                    cx,
                                ));
                            }
                            let pad = cols.saturating_sub(chunk.len());
                            for _ in 0..pad {
                                row = row.child(div().flex_1().min_w_0());
                            }
                            cluster_box = cluster_box.child(row);
                        }
                    }
                }
            }

            stage_clusters = stage_clusters.child(cluster_box);
        }

        let spectrum_stage = div()
            .w_full()
            .p(px(density.card_pad()))
            .rounded(px(SHAPE_SM))
            .bg(theme.stage_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .child(stage_clusters);

        div()
            .flex_shrink_0()
            .border_t_1()
            .border_color(theme.border_subtle)
            .pt(px(10.0))
            .mt(px(8.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(header)
            .child(spectrum_stage)
            .into_any_element()
    }

    /// Embedded Memory Instrument — Segmented Memory Ribbon (Active / Cache / ZRAM / Free) + Physical DIMM Slots.
    fn render_embedded_memory_instrument(
        &self,
        snapshot: &SystemSnapshot,
        static_info: &HostStaticInfo,
        density: UiDensity,
        theme: &ThemePalette,
        lang: AppLanguage,
    ) -> AnyElement {
        let mem = &snapshot.memory;
        let total = mem.total_bytes.max(1) as f64;
        let zram_used = mem
            .zram
            .as_ref()
            .map(|z| z.mem_used_total_bytes)
            .unwrap_or(0);
        let zram_ratio = mem
            .zram
            .as_ref()
            .filter(|z| z.compr_data_bytes > 0)
            .map(|z| z.compression_ratio());
        let cache_bytes = mem.cached_bytes.saturating_add(mem.buffers_bytes);
        let slab_bytes = mem.slab_bytes;
        let active_bytes = mem
            .used_bytes
            .saturating_sub(zram_used)
            .saturating_sub(slab_bytes.min(mem.used_bytes.saturating_sub(zram_used)));
        let avail_bytes = mem.available_bytes;

        let active_pct = ((active_bytes as f64 / total) * 100.0).clamp(0.0, 100.0) as f32;
        let slab_pct = ((slab_bytes as f64 / total) * 100.0).clamp(0.0, 100.0) as f32;
        let cache_pct = ((cache_bytes as f64 / total) * 100.0).clamp(0.0, 100.0) as f32;
        let zram_pct = ((zram_used as f64 / total) * 100.0).clamp(0.0, 100.0) as f32;
        let free_pct = (100.0 - active_pct - slab_pct - cache_pct - zram_pct).max(0.0);

        let mono_font = mono_font_family();
        let mut segments: Vec<(String, u64, f32, Hsla, bool)> = vec![(
            t(lang, "活跃应用", "Active").to_string(),
            active_bytes,
            active_pct,
            theme.mem_violet,
            false,
        )];
        if slab_bytes > 0 {
            segments.push((
                t(lang, "内核 Slab", "Kernel Slab").to_string(),
                slab_bytes,
                slab_pct,
                theme.disk_amber,
                false,
            ));
        }
        segments.push((
            t(lang, "页面缓存", "Page Cache").to_string(),
            cache_bytes,
            cache_pct,
            theme.cpu_blue,
            false,
        ));
        if zram_used > 0 {
            let zram_lbl = match zram_ratio {
                Some(r) => format!("ZRAM ({r:.1}x)"),
                None => "ZRAM".to_string(),
            };
            segments.push((zram_lbl, zram_used, zram_pct, theme.net_cyan, false));
        }
        segments.push((
            t(lang, "可用内存", "Available").to_string(),
            avail_bytes,
            free_pct,
            theme.pill_track_bg,
            true,
        ));

        let ribbon_h = match density {
            UiDensity::Compact => 24.0,
            UiDensity::Standard => 28.0,
            UiDensity::Spacious => 34.0,
        };
        let mut ribbon = div()
            .w_full()
            .h(px(ribbon_h))
            .flex()
            .flex_row()
            .gap(px(2.5))
            .rounded(px(SHAPE_SM))
            .overflow_hidden();

        for (_, bytes, pct, color, is_free) in &segments {
            if *pct < 0.8 {
                continue;
            }
            let flex_weight = (*pct).max(2.0);
            ribbon = ribbon.child(
                div()
                    .h_full()
                    .rounded(px(SHAPE_XS))
                    .bg(*color)
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .flex_grow(flex_weight)
                    .flex_basis(px(0.0))
                    .children((*pct >= 12.0).then(|| {
                        div()
                            .font_family(mono_font)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if *is_free {
                                theme.text_secondary
                            } else {
                                theme.on_accent
                            })
                            .whitespace_nowrap()
                            .child(format_bytes(*bytes))
                    })),
            );
        }

        let mut legend = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(12.0));
        for (name, bytes, _, color, is_free) in &segments {
            legend = legend.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(if *is_free {
                        theme.border_strong
                    } else {
                        *color
                    }))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_secondary)
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .font_family(mono_font)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(format_bytes(*bytes)),
                    ),
            );
        }

        let zram_funnel = mem
            .zram
            .as_ref()
            .filter(|z| z.orig_data_bytes > 0 && z.compr_data_bytes > 0)
            .map(|z| {
                let compr_ratio =
                    (z.compr_data_bytes as f64 / z.orig_data_bytes as f64).clamp(0.05, 1.0) as f32;
                let saved_bytes = z.orig_data_bytes.saturating_sub(z.compr_data_bytes);
                let ratio_x = z.compression_ratio();
                div()
                    .w_full()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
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
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.net_cyan)
                                            .child(t(
                                                lang,
                                                "ZRAM 压缩漏斗",
                                                "ZRAM Compression Funnel",
                                            )),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono_font)
                                            .text_size(px(10.5))
                                            .text_color(theme.text_muted)
                                            .child(format!(
                                                "{} / {}",
                                                format_bytes(z.orig_data_bytes),
                                                format_bytes(z.compr_data_bytes)
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(mono_font)
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.status_healthy)
                                    .child(if lang.is_zh() {
                                        format!(
                                            "省出 {} ({ratio_x:.2}x)",
                                            format_bytes(saved_bytes)
                                        )
                                    } else {
                                        format!(
                                            "Saved {} ({ratio_x:.2}x)",
                                            format_bytes(saved_bytes)
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(7.0))
                            .rounded(px(SHAPE_XS))
                            .bg(theme.net_cyan.opacity(0.18))
                            .overflow_hidden()
                            .flex()
                            .flex_row()
                            .child(
                                div()
                                    .h_full()
                                    .rounded(px(SHAPE_XS))
                                    .bg(theme.net_cyan)
                                    .flex_grow(compr_ratio)
                                    .flex_basis(px(0.0)),
                            )
                            .child(
                                div()
                                    .h_full()
                                    .flex_grow((1.0 - compr_ratio).max(0.0))
                                    .flex_basis(px(0.0)),
                            ),
                    )
            });

        let stage = div()
            .w_full()
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(SHAPE_SM))
            .bg(theme.stage_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .gap(px(9.0))
            .child(ribbon)
            .child(legend)
            .children(zram_funnel);

        let header = div()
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
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(t(lang, "物理内存分布切片", "Memory Composition Ribbon")),
                    )
                    .child(Self::render_chip(
                        format_bytes(mem.total_bytes),
                        theme.mem_violet,
                        theme.mem_violet_fill,
                    )),
            )
            .children(static_info.memory_spec.as_ref().map(|spec| {
                div()
                    .font_family(mono_font)
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(spec.clone())
            }));

        div()
            .flex_shrink_0()
            .border_t_1()
            .border_color(theme.border_subtle)
            .pt(px(10.0))
            .mt(px(8.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(header)
            .child(stage)
            .into_any_element()
    }

    /// Precision 16-segment LED gauge card used by the embedded GPU Telemetry instrument.
    #[allow(clippy::too_many_arguments)]
    fn render_led_segment_gauge(
        label: String,
        value: String,
        ratio: f32,
        sub_left: String,
        sub_right: String,
        accent: Hsla,
        density: UiDensity,
        theme: &ThemePalette,
    ) -> AnyElement {
        let mono_font = mono_font_family();
        let lit = (ratio.clamp(0.0, 1.0) * 16.0).round() as usize;
        let track_off = if theme.is_dark {
            theme.surface_highest.opacity(0.45)
        } else {
            theme.pill_track_bg.opacity(0.75)
        };
        let led_h = match density {
            UiDensity::Compact => 12.0,
            UiDensity::Standard => 15.0,
            UiDensity::Spacious => 18.0,
        };
        let val_sz = match density {
            UiDensity::Compact => 12.0,
            UiDensity::Standard => 13.5,
            UiDensity::Spacious => 15.0,
        };

        let mut bar = div().w_full().h(px(led_h)).flex().flex_row().gap(px(2.5));
        for i in 0..16_usize {
            let seg_color = if i >= lit {
                track_off
            } else if i >= 14 {
                theme.status_critical
            } else if i >= 11 {
                theme.status_warning
            } else {
                accent
            };
            bar = bar.child(div().flex_1().h_full().rounded(px(2.0)).bg(seg_color));
        }

        div()
            .flex_1()
            .min_w_0()
            .p(px(density.card_pad() - 2.0))
            .rounded(px(SHAPE_SM))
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
                    .items_baseline()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .truncate()
                            .child(label),
                    )
                    .child(
                        div()
                            .font_family(mono_font)
                            .text_size(px(val_sz))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .whitespace_nowrap()
                            .child(value),
                    ),
            )
            .child(bar)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(4.0))
                    .font_family(mono_font)
                    .text_size(px(10.5))
                    .text_color(theme.text_muted)
                    .child(div().truncate().child(sub_left))
                    .child(div().flex_shrink_0().whitespace_nowrap().child(sub_right)),
            )
            .into_any_element()
    }

    /// Embedded GPU Instrument — 4-Unit Segmented LED Telemetry Gauges.
    fn render_embedded_gpu_instrument(
        &self,
        snapshot: &SystemSnapshot,
        vw: f32,
        density: UiDensity,
        theme: &ThemePalette,
        lang: AppLanguage,
    ) -> Option<AnyElement> {
        let gpu = snapshot
            .gpus
            .iter()
            .find(|g| g.is_discrete == Some(true))
            .or_else(|| snapshot.gpus.first())?;
        let mono_font = mono_font_family();

        let vram_ratio = if gpu.vram_total_bytes > 0 {
            (gpu.vram_used_bytes as f64 / gpu.vram_total_bytes as f64) as f32
        } else {
            0.0
        };
        let vram_card = Self::render_led_segment_gauge(
            t(lang, "VRAM 显存栈", "VRAM Stack").to_string(),
            if gpu.vram_total_bytes > 0 {
                format_bytes(gpu.vram_used_bytes)
            } else {
                "—".to_string()
            },
            vram_ratio,
            if gpu.vram_total_bytes > 0 {
                format!("/ {}", format_bytes(gpu.vram_total_bytes))
            } else {
                t(lang, "共享显存", "Shared").to_string()
            },
            format!("{:.0}%", vram_ratio * 100.0),
            theme.gpu_emerald,
            density,
            theme,
        );

        let power_w = gpu.power_watts.unwrap_or(0.0);
        let power_ceiling = if power_w > 350.0 {
            450.0
        } else if power_w > 220.0 {
            350.0
        } else {
            250.0
        };
        let power_card = Self::render_led_segment_gauge(
            t(lang, "功耗包络", "Power Draw").to_string(),
            gpu.power_watts
                .map(|w| format!("{w:.0} W"))
                .unwrap_or_else(|| "—".to_string()),
            (power_w / power_ceiling).clamp(0.0, 1.0),
            gpu.pcie_link.clone().unwrap_or_else(|| gpu.driver.clone()),
            format!("~{power_ceiling:.0}W"),
            theme.disk_amber,
            density,
            theme,
        );

        let temp_c = gpu.temp_celsius.unwrap_or(0.0);
        let temp_card = Self::render_led_segment_gauge(
            t(lang, "核心温控", "Thermal").to_string(),
            gpu.temp_celsius
                .map(|c| format!("{c:.0}°C"))
                .unwrap_or_else(|| "—".to_string()),
            (temp_c / 95.0).clamp(0.0, 1.0),
            gpu.fan_rpm
                .map(|r| format!("{r} RPM"))
                .unwrap_or_else(|| t(lang, "温控正常", "Nominal").to_string()),
            "95°C".to_string(),
            theme.cpu_blue,
            density,
            theme,
        );

        let load_card = Self::render_led_segment_gauge(
            t(lang, "渲染引擎", "Render Load").to_string(),
            format_pct(gpu.busy_pct),
            (gpu.busy_pct / 100.0).clamp(0.0, 1.0),
            gpu.vendor.clone(),
            gpu.driver.clone(),
            theme.mem_violet,
            density,
            theme,
        );

        let gauges = if vw >= 980.0 {
            div()
                .w_full()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .child(vram_card)
                .child(power_card)
                .child(temp_card)
                .child(load_card)
                .into_any_element()
        } else {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(vram_card)
                        .child(power_card),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(temp_card)
                        .child(load_card),
                )
                .into_any_element()
        };

        let header = div()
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
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(t(lang, "显卡精密刻度仪", "GPU LED Telemetry Gauges")),
                    )
                    .child(Self::render_chip(
                        compact_gpu_model(&gpu.name),
                        theme.gpu_emerald,
                        theme.gpu_emerald_fill,
                    )),
            )
            .children(gpu.pcie_link.as_ref().map(|link| {
                div()
                    .font_family(mono_font)
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child(link.clone())
            }));

        let stage = div()
            .w_full()
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(SHAPE_SM))
            .bg(theme.stage_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .child(gauges);

        Some(
            div()
                .flex_shrink_0()
                .border_t_1()
                .border_color(theme.border_subtle)
                .pt(px(10.0))
                .mt(px(8.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(header)
                .child(stage)
                .into_any_element(),
        )
    }

    /// Embedded Disk Instrument — Bidirectional Read (left, amber) / Write (right, cyan) Mirror Bars.
    fn render_embedded_disk_instrument(
        &mut self,
        snapshot: &SystemSnapshot,
        density: UiDensity,
        theme: &ThemePalette,
        lang: AppLanguage,
        dt: f32,
        animate_bars: bool,
    ) -> Option<AnyElement> {
        if snapshot.disks.is_empty() {
            return None;
        }
        let mono_font = mono_font_family();
        let track_bg = if theme.is_dark {
            theme.surface_highest.opacity(0.45)
        } else {
            theme.pill_track_bg.opacity(0.75)
        };

        let mut rows = div().w_full().flex().flex_col().gap(px(8.0));
        for disk in snapshot.disks.iter().take(4) {
            let r_ratio = self.damp_bar(
                &format!("disk:mirror:r:{}", disk.name),
                perceptual_throughput_ratio(disk.read_bps, 512.0 * 1024.0 * 1024.0),
                dt,
                animate_bars,
            );
            let w_ratio = self.damp_bar(
                &format!("disk:mirror:w:{}", disk.name),
                perceptual_throughput_ratio(disk.write_bps, 512.0 * 1024.0 * 1024.0),
                dt,
                animate_bars,
            );
            let model_short = if disk.model.trim().is_empty() {
                disk.kind.clone()
            } else {
                compact_disk_model(&disk.model, &disk.name)
            };

            rows = rows.child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.5))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.surface_container)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .w(px(138.0))
                            .flex_shrink_0()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .font_family(mono_font)
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(disk.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme.text_muted)
                                    .truncate()
                                    .child(model_short),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .w(px(68.0))
                                    .flex_shrink_0()
                                    .text_right()
                                    .font_family(mono_font)
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.disk_amber)
                                    .whitespace_nowrap()
                                    .child(format_bps(disk.read_bps)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(density.bar_height() + 5.0))
                                    .rounded(px(SHAPE_XS))
                                    .bg(track_bg)
                                    .overflow_hidden()
                                    .flex()
                                    .flex_row()
                                    .justify_end()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui_kit::relative(r_ratio.clamp(0.0, 1.0)))
                                            .rounded(px(SHAPE_XS))
                                            .bg(theme.disk_amber),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(2.0))
                                    .h(px(16.0))
                                    .rounded(px(1.0))
                                    .bg(theme.border_strong)
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(density.bar_height() + 5.0))
                                    .rounded(px(SHAPE_XS))
                                    .bg(track_bg)
                                    .overflow_hidden()
                                    .flex()
                                    .flex_row()
                                    .justify_start()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui_kit::relative(w_ratio.clamp(0.0, 1.0)))
                                            .rounded(px(SHAPE_XS))
                                            .bg(theme.net_cyan),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(68.0))
                                    .flex_shrink_0()
                                    .font_family(mono_font)
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.net_cyan)
                                    .whitespace_nowrap()
                                    .child(format_bps(disk.write_bps)),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .children(disk.temp_celsius.map(|c| {
                                div()
                                    .font_family(mono_font)
                                    .text_size(px(11.0))
                                    .text_color(theme.text_secondary)
                                    .whitespace_nowrap()
                                    .child(format!("{c:.0}°C"))
                            }))
                            .child(Self::render_chip(
                                format!("{:.0}%", disk.busy_pct),
                                theme.text_secondary,
                                theme.stage_bg,
                            )),
                    ),
            );
        }

        let header = div()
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
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(t(
                                lang,
                                "双向读写镜像仪",
                                "Bidirectional Read / Write Mirror",
                            )),
                    )
                    .child(Self::render_chip(
                        t(lang, "左 · 读取", "Left · READ").to_string(),
                        theme.disk_amber,
                        theme.disk_amber_fill,
                    ))
                    .child(Self::render_chip(
                        t(lang, "右 · 写入", "Right · WRITE").to_string(),
                        theme.net_cyan,
                        theme.net_cyan_fill,
                    )),
            );

        let stage = div()
            .w_full()
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(SHAPE_SM))
            .bg(theme.stage_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .child(rows);

        Some(
            div()
                .flex_shrink_0()
                .border_t_1()
                .border_color(theme.border_subtle)
                .pt(px(10.0))
                .mt(px(8.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(header)
                .child(stage)
                .into_any_element(),
        )
    }

    /// Embedded Network Instrument — Full-Duplex RX / TX Spectrum with Peak Hold + Active NIC Capsules.
    fn render_embedded_network_instrument(
        &mut self,
        snapshot: &SystemSnapshot,
        density: UiDensity,
        theme: &ThemePalette,
        lang: AppLanguage,
        dt: f32,
        animate_bars: bool,
    ) -> Option<AnyElement> {
        if snapshot.networks.is_empty() {
            return None;
        }
        let mono_font = mono_font_family();
        let total_rx: u64 = snapshot
            .networks
            .iter()
            .filter(|n| !n.is_virtual)
            .map(|n| n.rx_bps)
            .sum();
        let total_tx: u64 = snapshot
            .networks
            .iter()
            .filter(|n| !n.is_virtual)
            .map(|n| n.tx_bps)
            .sum();

        let rx_ratio = self.damp_bar(
            "net:duplex:rx",
            perceptual_throughput_ratio(total_rx, 125.0 * 1024.0 * 1024.0),
            dt,
            animate_bars,
        );
        let tx_ratio = self.damp_bar(
            "net:duplex:tx",
            perceptual_throughput_ratio(total_tx, 125.0 * 1024.0 * 1024.0),
            dt,
            animate_bars,
        );
        let rx_peak = self.update_peak_hold("net:duplex:rx", rx_ratio, dt);
        let tx_peak = self.update_peak_hold("net:duplex:tx", tx_ratio, dt);

        let track_bg = if theme.is_dark {
            theme.surface_highest.opacity(0.45)
        } else {
            theme.pill_track_bg.opacity(0.75)
        };

        let make_duplex_row =
            |label: &'static str, val_bps: u64, ratio: f32, peak: f32, color: Hsla| {
                let show_peak = peak > ratio + 0.03 && peak > 0.06;
                let duplex_h = match density {
                    UiDensity::Compact => 12.0,
                    UiDensity::Standard => 14.0,
                    UiDensity::Spacious => 17.0,
                };
                let mut bar = div()
                    .relative()
                    .flex_1()
                    .h(px(duplex_h))
                    .rounded(px(SHAPE_SM))
                    .bg(track_bg)
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(gpui_kit::relative(ratio.clamp(0.0, 1.0)))
                            .rounded(px(SHAPE_SM))
                            .bg(color),
                    );
                if show_peak {
                    bar = bar.child(
                        div()
                            .absolute()
                            .top(px(1.0))
                            .bottom(px(1.0))
                            .left(gpui_kit::relative(peak.clamp(0.02, 0.98)))
                            .w(px(2.5))
                            .rounded(px(1.5))
                            .bg(color),
                    );
                }

                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(72.0))
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(color))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(color)
                                    .whitespace_nowrap()
                                    .child(label),
                            ),
                    )
                    .child(bar)
                    .child(
                        div()
                            .w(px(82.0))
                            .flex_shrink_0()
                            .text_right()
                            .font_family(mono_font)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(color)
                            .whitespace_nowrap()
                            .child(format_bps(val_bps)),
                    )
            };

        let header = div()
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
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(t(lang, "全双工上下行频谱", "Full-Duplex RX / TX Spectrum")),
                    )
                    .child(Self::render_chip(
                        t(lang, "含峰值保持", "Peak Hold").to_string(),
                        theme.net_cyan,
                        theme.net_cyan_fill,
                    )),
            );

        let stage = div()
            .w_full()
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(SHAPE_SM))
            .bg(theme.stage_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .gap(px(9.0))
            .child(make_duplex_row(
                t(lang, "下行 RX", "RX Down"),
                total_rx,
                rx_ratio,
                rx_peak,
                theme.net_cyan,
            ))
            .child(make_duplex_row(
                t(lang, "上行 TX", "TX Up"),
                total_tx,
                tx_ratio,
                tx_peak,
                theme.mem_violet,
            ));

        Some(
            div()
                .flex_shrink_0()
                .border_t_1()
                .border_color(theme.border_subtle)
                .pt(px(10.0))
                .mt(px(8.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(header)
                .child(stage)
                .into_any_element(),
        )
    }

    /// Right Companion Pane — CPU: Hardware Dossier + CCD Load + Scheduler Pressure + Top-6 Active Processes.
    #[allow(clippy::too_many_arguments)]
    fn render_cpu_companion(
        &mut self,
        snapshot: &SystemSnapshot,
        static_info: &HostStaticInfo,
        density: UiDensity,
        theme: &ThemePalette,
        lang: AppLanguage,
        dt: f32,
        animate_bars: bool,
    ) -> AnyElement {
        let physical_cores = if static_info.physical_cores > 0 {
            static_info.physical_cores
        } else {
            snapshot.cpu.cores.len()
        };
        let logical_cores = if static_info.logical_cores > 0 {
            static_info.logical_cores
        } else {
            snapshot.cpu.cores.len()
        };
        let total_threads: usize = snapshot.processes.iter().map(|p| p.threads as usize).sum();
        let cache_str = Self::format_cache_summary(
            static_info.cpu_l1_cache_bytes,
            static_info.cpu_l2_cache_bytes,
            static_info.cpu_l3_cache_bytes,
        );
        let max_boost_str = static_info
            .cpu_max_freq_mhz
            .filter(|&m| m > 0)
            .map(format_freq_mhz)
            .unwrap_or_else(|| "—".to_string());
        let governor_str = static_info
            .cpu_governor
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("—")
            .to_string();

        // Card 1 — Processor Hardware Dossier
        let mut pstate_parts: Vec<String> = Vec::with_capacity(3);
        if let Some(driver) = static_info
            .cpu_scaling_driver
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            pstate_parts.push(driver.to_string());
        }
        if let Some(epp) = static_info
            .cpu_epp
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            pstate_parts.push(epp.to_string());
        }
        if let Some(boost) = static_info.cpu_boost_enabled {
            pstate_parts.push(if boost {
                "Boost ON".to_string()
            } else {
                "Boost OFF".to_string()
            });
        }

        let mut dossier_card = div()
            .p(px(density.card_pad()))
            .rounded(px(SHAPE_MD))
            .bg(theme.stage_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .gap(px(7.0))
            .child(Self::render_kv_row(
                t(lang, "架构拓扑", "Topology"),
                format!("{physical_cores}C / {logical_cores}T"),
                theme.text_primary,
                theme,
            ))
            .child(Self::render_kv_row(
                t(lang, "缓存容量", "Cache"),
                cache_str,
                theme.text_secondary,
                theme,
            ))
            .child(Self::render_kv_row(
                t(lang, "最高睿频", "Max Boost"),
                max_boost_str,
                theme.cpu_blue,
                theme,
            ))
            .child(Self::render_kv_row(
                t(lang, "调频策略", "Governor"),
                governor_str,
                theme.text_secondary,
                theme,
            ));

        if !pstate_parts.is_empty() {
            dossier_card = dossier_card.child(Self::render_kv_row(
                t(lang, "调频驱动", "P-State / EPP"),
                pstate_parts.join(" · "),
                theme.text_secondary,
                theme,
            ));
        }
        if let Some(ucode) = static_info
            .cpu_microcode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            dossier_card = dossier_card.child(Self::render_kv_row(
                t(lang, "微码版本", "Microcode"),
                ucode.to_string(),
                theme.text_secondary,
                theme,
            ));
        }

        dossier_card = dossier_card.child(Self::render_kv_row(
            t(lang, "系统进程 / 线程", "Processes / Threads"),
            format!("{} / {total_threads}", snapshot.processes.len()),
            theme.text_primary,
            theme,
        ));

        if !static_info.cpu_features.is_empty() {
            let mut feat_row = div()
                .pt(px(4.0))
                .border_t_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0));
            for feat in &static_info.cpu_features {
                feat_row = feat_row.child(Self::render_chip(
                    feat.clone(),
                    theme.text_secondary,
                    theme.surface_high,
                ));
            }
            dossier_card = dossier_card.child(feat_row);
        }

        // Card 2 — Scheduler Pressure & Load Breakdown
        let (psi_label, psi_fg, psi_bg) = theme.psi_health(snapshot.psi.cpu_some_avg10, lang);
        let user_r = self.damp_bar("cpu:user", snapshot.cpu.user_pct / 100.0, dt, animate_bars);
        let sys_r = self.damp_bar("cpu:sys", snapshot.cpu.system_pct / 100.0, dt, animate_bars);
        let iowait_r = self.damp_bar(
            "cpu:iowait",
            snapshot.cpu.iowait_pct / 100.0,
            dt,
            animate_bars,
        );

        let mut sched_parts = vec![
            Self::format_rate_per_sec(snapshot.cpu.ctxt_per_sec),
            Self::format_rate_per_sec(snapshot.cpu.intr_per_sec),
            format!(
                "R{}/B{}",
                snapshot.cpu.procs_running, snapshot.cpu.procs_blocked
            ),
        ];
        if snapshot.cpu.softirq_pct >= 0.2 {
            sched_parts.push(format!("SoftIRQ {:.1}%", snapshot.cpu.softirq_pct));
        }
        if snapshot.cpu.steal_pct >= 0.2 {
            sched_parts.push(format!("Steal {:.1}%", snapshot.cpu.steal_pct));
        }

        let pressure_card = div()
            .p(px(density.card_pad()))
            .rounded(px(SHAPE_MD))
            .bg(theme.stage_bg)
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
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child(t(lang, "调度压力与负载分布", "Scheduler Pressure & Load")),
                    )
                    .child(Self::render_chip(
                        format!("PSI {:.2}% · {psi_label}", snapshot.psi.cpu_some_avg10),
                        psi_fg,
                        psi_bg,
                    )),
            )
            .child(Self::render_labeled_bar_row(
                t(lang, "用户态 User", "User"),
                format_pct(snapshot.cpu.user_pct),
                user_r,
                theme.cpu_blue,
                density,
                theme,
            ))
            .child(Self::render_labeled_bar_row(
                t(lang, "内核态 System", "System"),
                format_pct(snapshot.cpu.system_pct),
                sys_r,
                theme.mem_violet,
                density,
                theme,
            ))
            .child(Self::render_labeled_bar_row(
                t(lang, "I/O 等待 IOWait", "IOWait"),
                format_pct(snapshot.cpu.iowait_pct),
                iowait_r,
                theme.disk_amber,
                density,
                theme,
            ))
            .child(
                div()
                    .pt(px(2.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(Self::render_kv_row(
                        t(lang, "平均负载 1m / 5m / 15m", "Load Avg 1m / 5m / 15m"),
                        format!(
                            "{:.2} / {:.2} / {:.2}",
                            snapshot.cpu.load_avg[0],
                            snapshot.cpu.load_avg[1],
                            snapshot.cpu.load_avg[2]
                        ),
                        theme.text_primary,
                        theme,
                    ))
                    .child(Self::render_kv_row(
                        t(lang, "调度 / 中断 / 队列", "Ctx / Intr / RunQ"),
                        sched_parts.join(" · "),
                        theme.text_secondary,
                        theme,
                    )),
            );

        // Card 3 — Top-6 Active CPU Processes (always shown for all core counts)
        let mut procs: Vec<_> = snapshot.processes.iter().collect();
        procs.sort_by(|a, b| {
            b.cpu_pct
                .partial_cmp(&a.cpu_pct)
                .unwrap_or(Ordering::Equal)
                .then_with(|| b.mem_private_bytes.cmp(&a.mem_private_bytes))
        });

        let top_list = div()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_secondary)
                    .child(t(lang, "CPU 活跃进程 Top-6", "Top-6 Active CPU Processes")),
            )
            .children(procs.into_iter().take(6).enumerate().map(|(rank, p)| {
                let mono_font = mono_font_family();
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(SHAPE_SM))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .hover(|s| s.bg(theme.surface_high))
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
                            .items_baseline()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .w(px(14.0))
                                    .font_family(mono_font)
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .flex_shrink_0()
                                    .child(format!("{}", rank + 1)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(SharedString::from(p.display_name.clone())),
                            )
                            .child(
                                div()
                                    .font_family(mono_font)
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .flex_shrink_0()
                                    .child(format!("#{}", p.id.pid)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .w(px(48.0))
                                    .text_right()
                                    .font_family(mono_font)
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.cpu_blue)
                                    .child(format_pct(p.cpu_pct)),
                            )
                            .child(
                                div()
                                    .w(px(64.0))
                                    .flex()
                                    .justify_end()
                                    .font_family(mono_font)
                                    .text_size(px(11.5))
                                    .text_color(theme.text_muted)
                                    .child(format_bytes(p.mem_private_bytes)),
                            ),
                    )
            }));

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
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
                            .gap(px(8.0))
                            .min_w_0()
                            .child(Self::render_companion_header_badge(
                                IconName::Cpu,
                                theme.cpu_blue,
                                theme.cpu_blue_fill,
                            ))
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(t(lang, "处理器硬件档案", "CPU Hardware Dossier")),
                            ),
                    )
                    .child(Self::render_chip(
                        format!("{physical_cores}C / {logical_cores}T"),
                        theme.cpu_blue,
                        theme.cpu_blue_fill,
                    )),
            )
            .child(dossier_card)
            .child(pressure_card)
            .child(top_list)
            .into_any_element()
    }

    /// Right Companion Pane — Memory: Kernel Telemetry + Physical DIMM Slots + Top-8 Consumers.
    fn render_memory_companion(
        &mut self,
        snapshot: &SystemSnapshot,
        static_info: &HostStaticInfo,
        density: UiDensity,
        theme: &ThemePalette,
        lang: AppLanguage,
    ) -> AnyElement {
        let mem = &snapshot.memory;
        let (psi_label, psi_fg, psi_bg) = theme.psi_health(snapshot.psi.mem_some_avg10, lang);

        let zram_str = mem
            .zram
            .as_ref()
            .filter(|z| z.orig_data_bytes > 0 || z.mem_used_total_bytes > 0)
            .map(|z| {
                format!(
                    "{} / {} ({:.2}x)",
                    format_bytes(z.orig_data_bytes),
                    format_bytes(z.compr_data_bytes),
                    z.compression_ratio()
                )
            })
            .unwrap_or_else(|| t(lang, "未启用", "Disabled").to_string());

        let swap_str = if mem.swap_total_bytes > 0 {
            format!(
                "{} / {}",
                format_bytes(mem.swap_used_bytes),
                format_bytes(mem.swap_total_bytes)
            )
        } else {
            t(lang, "未配置", "Not configured").to_string()
        };

        let dimm_str = static_info
            .memory_spec
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("—")
            .to_string();

        let mut vm_policy_parts: Vec<String> = Vec::with_capacity(2);
        if let Some(swappiness) = static_info.vm_swappiness {
            vm_policy_parts.push(format!("swappiness {swappiness}"));
        }
        if let Some(thp) = static_info
            .thp_mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            vm_policy_parts.push(format!("THP {thp}"));
        }

        let dimms_card: Option<AnyElement> = if !static_info.memory_dimms.is_empty() {
            let populated = static_info
                .memory_dimms
                .iter()
                .filter(|d| d.size_bytes > 0)
                .count();
            let total_slots = static_info
                .memory_slots_total
                .unwrap_or(static_info.memory_dimms.len());
            let mono_font = mono_font_family();

            let mut card = div()
                .p(px(density.card_pad()))
                .rounded(px(SHAPE_MD))
                .bg(theme.stage_bg)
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
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_secondary)
                                .child(t(lang, "物理内存插槽", "Physical Memory Slots")),
                        )
                        .child(Self::render_chip(
                            format!("{populated} / {total_slots}"),
                            theme.mem_violet,
                            theme.mem_violet_fill,
                        )),
                );

            for dimm in &static_info.memory_dimms {
                let slot_label = if dimm.slot.trim().is_empty() {
                    "DIMM".to_string()
                } else {
                    dimm.slot.trim().to_string()
                };

                if dimm.size_bytes > 0 {
                    let mut chips = div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.0))
                        .child(Self::render_chip(
                            format_bytes(dimm.size_bytes),
                            theme.mem_violet,
                            theme.mem_violet_fill,
                        ));
                    if let Some(ref mem_type) = dimm.mem_type
                        && !mem_type.trim().is_empty()
                    {
                        chips = chips.child(Self::render_chip(
                            mem_type.trim().to_string(),
                            theme.text_secondary,
                            theme.surface_high,
                        ));
                    }
                    if let Some(speed) = dimm.speed_mts
                        && speed > 0
                    {
                        chips = chips.child(Self::render_chip(
                            format!("{speed} MT/s"),
                            theme.text_secondary,
                            theme.surface_high,
                        ));
                    }

                    let mut sub_parts = Vec::with_capacity(2);
                    if let Some(ref mfr) = dimm.manufacturer
                        && !mfr.trim().is_empty()
                    {
                        sub_parts.push(mfr.trim());
                    }
                    if let Some(ref pn) = dimm.part_number
                        && !pn.trim().is_empty()
                    {
                        sub_parts.push(pn.trim());
                    }
                    let subtitle = (!sub_parts.is_empty()).then(|| sub_parts.join(" · "));

                    let mut info_col = div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.5))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .font_family(mono_font)
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .truncate()
                                        .child(SharedString::from(slot_label)),
                                )
                                .child(chips),
                        );
                    if let Some(sub) = subtitle {
                        info_col = info_col.child(
                            div()
                                .font_family(mono_font)
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .truncate()
                                .child(SharedString::from(sub)),
                        );
                    }

                    card = card.child(
                        div()
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.surface_lowest)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .hover(|s| s.bg(theme.surface_high))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .w(px(3.5))
                                    .h(px(22.0))
                                    .rounded(px(2.0))
                                    .bg(theme.mem_violet)
                                    .flex_shrink_0(),
                            )
                            .child(info_col),
                    );
                } else {
                    card = card.child(
                        div()
                            .px(px(8.0))
                            .py(px(5.5))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.surface_lowest)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .hover(|s| s.bg(theme.surface_high))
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
                                    .child(
                                        div()
                                            .w(px(3.5))
                                            .h(px(18.0))
                                            .rounded(px(2.0))
                                            .bg(theme.surface_highest)
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono_font)
                                            .text_size(px(12.0))
                                            .text_color(theme.text_muted)
                                            .truncate()
                                            .child(SharedString::from(slot_label)),
                                    ),
                            )
                            .child(Self::render_chip(
                                t(lang, "空槽", "Empty"),
                                theme.text_muted,
                                theme.surface_high,
                            )),
                    );
                }
            }

            Some(card.into_any_element())
        } else {
            None
        };

        let mut mem_procs: Vec<_> = snapshot.processes.iter().collect();
        mem_procs.sort_by(|a, b| {
            b.mem_private_bytes
                .cmp(&a.mem_private_bytes)
                .then_with(|| b.mem_rss_bytes.cmp(&a.mem_rss_bytes))
        });

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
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
                            .gap(px(8.0))
                            .min_w_0()
                            .child(Self::render_companion_header_badge(
                                IconName::Layers,
                                theme.mem_violet,
                                theme.mem_violet_fill,
                            ))
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(t(
                                        lang,
                                        "物理内存构成与活跃进程",
                                        "Memory Composition & Active Processes",
                                    )),
                            ),
                    )
                    .child(Self::render_chip(
                        format!("PSI {:.2}% · {psi_label}", snapshot.psi.mem_some_avg10),
                        psi_fg,
                        psi_bg,
                    )),
            )
            .child({
                let mut mem_card = div()
                    .p(px(density.card_pad()))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(Self::render_kv_row(
                        t(lang, "ZRAM 压缩池", "ZRAM Pool"),
                        zram_str,
                        theme.zram_teal,
                        theme,
                    ))
                    .child(Self::render_kv_row(
                        t(lang, "Swap 交换空间", "Swap Space"),
                        swap_str,
                        theme.text_secondary,
                        theme,
                    ))
                    .child(Self::render_kv_row(
                        t(lang, "DIMM 规格", "DIMM Spec"),
                        dimm_str,
                        theme.text_primary,
                        theme,
                    ))
                    .child(Self::render_kv_row(
                        t(lang, "脏页 / 回写", "Dirty / Writeback"),
                        format!(
                            "{} / {}",
                            format_bytes(mem.dirty_bytes),
                            format_bytes(mem.writeback_bytes)
                        ),
                        theme.text_secondary,
                        theme,
                    ))
                    .child(Self::render_kv_row(
                        t(lang, "内核 Slab / 大页", "Kernel Slab / THP"),
                        format!(
                            "{} / {}",
                            format_bytes(mem.slab_bytes),
                            format_bytes(mem.anon_huge_pages_bytes)
                        ),
                        theme.text_secondary,
                        theme,
                    ));
                if !vm_policy_parts.is_empty() {
                    mem_card = mem_card.child(Self::render_kv_row(
                        t(lang, "内核内存策略", "VM Policy"),
                        vm_policy_parts.join(" · "),
                        theme.text_secondary,
                        theme,
                    ));
                }
                mem_card
            })
            .children(dimms_card)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child(t(lang, "内存占用 Top-8 进程", "Top-8 Memory Consumers")),
                    )
                    .children(mem_procs.into_iter().take(8).enumerate().map(|(rank, p)| {
                        let mono_font = mono_font_family();
                        div()
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.stage_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .hover(|s| s.bg(theme.surface_high))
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
                                    .items_baseline()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .w(px(14.0))
                                            .font_family(mono_font)
                                            .text_size(px(11.0))
                                            .text_color(theme.text_muted)
                                            .flex_shrink_0()
                                            .child(format!("{}", rank + 1)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .truncate()
                                            .child(SharedString::from(p.display_name.clone())),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono_font)
                                            .text_size(px(11.0))
                                            .text_color(theme.text_muted)
                                            .flex_shrink_0()
                                            .child(format!("#{}", p.id.pid)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .flex_shrink_0()
                                    .child(
                                        div()
                                            .w(px(62.0))
                                            .text_right()
                                            .font_family(mono_font)
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.mem_violet)
                                            .child(format_bytes(p.mem_private_bytes)),
                                    )
                                    .child(
                                        div()
                                            .w(px(84.0))
                                            .flex()
                                            .justify_end()
                                            .font_family(mono_font)
                                            .text_size(px(11.5))
                                            .text_color(theme.text_muted)
                                            .child(format!(
                                                "RSS {}",
                                                format_bytes(p.mem_rss_bytes)
                                            )),
                                    ),
                            )
                    })),
            )
            .into_any_element()
    }

    /// Right Companion Pane — GPU: Hardware Identity Dossier + DRM fdinfo Top-8 Consumers.
    fn render_gpu_companion(
        &mut self,
        snapshot: &SystemSnapshot,
        density: UiDensity,
        theme: &ThemePalette,
        lang: AppLanguage,
    ) -> AnyElement {
        let mut root = div().flex().flex_col().gap(px(10.0)).child(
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
                        .child(Self::render_companion_header_badge(
                            IconName::Monitor,
                            theme.gpu_emerald,
                            theme.gpu_emerald_fill,
                        ))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .truncate()
                                .child(if lang.is_zh() {
                                    format!("多显卡与 DRM 进程 ({} 块 GPU)", snapshot.gpus.len())
                                } else {
                                    format!("GPUs & DRM Processes ({})", snapshot.gpus.len())
                                }),
                        ),
                )
                .child(Self::render_chip(
                    "DRM fdinfo",
                    theme.gpu_emerald,
                    theme.status_healthy_bg,
                )),
        );

        if snapshot.gpus.is_empty() {
            root = root.child(Self::render_empty_state(
                IconName::Monitor,
                t(
                    lang,
                    "当前系统未检测到活跃 DRM / sysfs GPU 设备",
                    "No active DRM / sysfs GPU devices detected",
                ),
                density,
                theme,
            ));
        } else {
            for gpu in &snapshot.gpus {
                let mut badges = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0))
                    .child(Self::render_chip(
                        format!("{} · {}", gpu.vendor, gpu.driver),
                        theme.text_secondary,
                        theme.surface_high,
                    ));
                if gpu.vram_total_bytes > 0 {
                    badges = badges.child(Self::render_chip(
                        format!("VRAM {}", format_bytes(gpu.vram_total_bytes)),
                        theme.gpu_emerald,
                        theme.gpu_emerald_fill,
                    ));
                }
                if let Some(curr) = gpu
                    .pcie_link
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let pcie_label = match gpu
                        .pcie_max_link
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && *s != curr)
                    {
                        Some(max) => format!("{curr} (Max {max})"),
                        None => curr.to_string(),
                    };
                    badges = badges.child(Self::render_chip(
                        pcie_label,
                        theme.text_secondary,
                        theme.surface_high,
                    ));
                }
                if let Some(rebar) = gpu.rebar_enabled {
                    let (label, fg, bg) = if rebar {
                        ("ReBAR: ON", theme.gpu_emerald, theme.gpu_emerald_fill)
                    } else {
                        ("ReBAR: OFF", theme.text_muted, theme.surface_high)
                    };
                    badges = badges.child(Self::render_chip(label, fg, bg));
                }
                if let Some(rpm) = gpu.fan_rpm {
                    badges = badges.child(Self::render_chip(
                        format!("{rpm} RPM"),
                        theme.text_secondary,
                        theme.surface_high,
                    ));
                }

                root = root.child(
                    div()
                        .p(px(density.card_pad()))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.stage_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .hover(|s| s.bg(theme.surface_high))
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .truncate()
                                .child(SharedString::from(gpu.name.clone())),
                        )
                        .child(badges),
                );
            }
        }

        let mut active_gpu_procs: Vec<_> = snapshot
            .processes
            .iter()
            .filter(|p| p.gpu_pct > 0.05 || p.gpu_mem_bytes > 0)
            .collect();
        active_gpu_procs.sort_by(|a, b| {
            b.gpu_pct
                .partial_cmp(&a.gpu_pct)
                .unwrap_or(Ordering::Equal)
                .then_with(|| b.gpu_mem_bytes.cmp(&a.gpu_mem_bytes))
        });

        let mut proc_section = div().flex().flex_col().gap(px(5.0)).child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_secondary)
                .child(t(
                    lang,
                    "DRM fdinfo 活跃进程 Top-8",
                    "Top-8 DRM fdinfo Active Processes",
                )),
        );

        if active_gpu_procs.is_empty() {
            proc_section = proc_section.child(Self::render_empty_state(
                IconName::Monitor,
                t(
                    lang,
                    "当前无活跃进程级 GPU 引擎或显存占用",
                    "No active per-process GPU engine or VRAM usage",
                ),
                density,
                theme,
            ));
        } else {
            proc_section =
                proc_section.children(active_gpu_procs.into_iter().take(8).enumerate().map(
                    |(rank, p)| {
                        let mono_font = mono_font_family();
                        div()
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(SHAPE_SM))
                            .bg(theme.stage_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .hover(|s| s.bg(theme.surface_high))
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
                                    .items_baseline()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .w(px(14.0))
                                            .font_family(mono_font)
                                            .text_size(px(11.0))
                                            .text_color(theme.text_muted)
                                            .flex_shrink_0()
                                            .child(format!("{}", rank + 1)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .truncate()
                                            .child(SharedString::from(p.display_name.clone())),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono_font)
                                            .text_size(px(11.0))
                                            .text_color(theme.text_muted)
                                            .flex_shrink_0()
                                            .child(format!("#{}", p.id.pid)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .flex_shrink_0()
                                    .child(
                                        div()
                                            .w(px(48.0))
                                            .text_right()
                                            .font_family(mono_font)
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.gpu_emerald)
                                            .child(format_pct(p.gpu_pct)),
                                    )
                                    .child(
                                        div()
                                            .w(px(64.0))
                                            .flex()
                                            .justify_end()
                                            .font_family(mono_font)
                                            .text_size(px(11.5))
                                            .text_color(theme.net_cyan)
                                            .child(format_bytes(p.gpu_mem_bytes)),
                                    ),
                            )
                    },
                ));
        }

        root.child(proc_section).into_any_element()
    }

    /// Right Companion Pane — Disk: Per-Disk NVMe/SSD cards + Top-6 Disk I/O Consumers.
    fn render_disk_companion(
        &mut self,
        snapshot: &SystemSnapshot,
        density: UiDensity,
        theme: &ThemePalette,
        lang: AppLanguage,
    ) -> AnyElement {
        let max_io_psi = snapshot.psi.io_some_avg10.max(snapshot.psi.io_full_avg10);
        let (psi_label, psi_fg, psi_bg) = theme.psi_health(max_io_psi, lang);

        let mut root = div().flex().flex_col().gap(px(10.0)).child(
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
                        .child(Self::render_companion_header_badge(
                            IconName::HardDrive,
                            theme.disk_amber,
                            theme.disk_amber_fill,
                        ))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .truncate()
                                .child(if lang.is_zh() {
                                    format!("块设备与读写进程 ({} 个)", snapshot.disks.len())
                                } else {
                                    format!("Block Devices & I/O ({})", snapshot.disks.len())
                                }),
                        ),
                )
                .child(Self::render_chip(
                    format!("I/O PSI {:.2}% · {psi_label}", max_io_psi),
                    psi_fg,
                    psi_bg,
                )),
        );

        if snapshot.disks.is_empty() {
            root = root.child(Self::render_empty_state(
                IconName::HardDrive,
                t(
                    lang,
                    "未检测到活跃物理块设备",
                    "No active physical block devices detected",
                ),
                density,
                theme,
            ));
        } else {
            for disk in &snapshot.disks {
                let mut pills = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0));
                if let Some(ref iface) = disk.interface
                    && !iface.trim().is_empty()
                {
                    pills = pills.child(Self::render_chip(
                        iface.trim().to_string(),
                        theme.disk_amber,
                        theme.disk_amber_fill,
                    ));
                } else if !disk.kind.is_empty() {
                    pills = pills.child(Self::render_chip(
                        disk.kind.clone(),
                        theme.disk_amber,
                        theme.disk_amber_fill,
                    ));
                }
                if let Some(ref link) = disk.pcie_link
                    && !link.trim().is_empty()
                {
                    pills = pills.child(Self::render_chip(
                        link.trim().to_string(),
                        theme.disk_amber,
                        theme.disk_amber_fill,
                    ));
                }
                if disk.total_bytes > 0 {
                    pills = pills.child(Self::render_chip(
                        format_bytes(disk.total_bytes),
                        theme.text_secondary,
                        theme.surface_high,
                    ));
                }
                if let Some(ref fw) = disk.firmware_rev
                    && !fw.trim().is_empty()
                {
                    pills = pills.child(Self::render_chip(
                        format!("FW {}", fw.trim()),
                        theme.text_muted,
                        theme.surface_high,
                    ));
                }
                if disk.trim_supported == Some(true) {
                    pills = pills.child(Self::render_chip(
                        "TRIM",
                        theme.gpu_emerald,
                        theme.gpu_emerald_fill,
                    ));
                }
                if let Some(temp) = disk.temp_celsius {
                    pills = pills.child(Self::render_chip(
                        format!("{temp:.0}°C"),
                        theme.disk_amber,
                        theme.warn_container,
                    ));
                }
                if let Some(smart) = disk.smart_health_pct {
                    let (fg, bg) = if smart < 85 {
                        (theme.status_warning, theme.warn_container)
                    } else {
                        (theme.status_healthy, theme.status_healthy_bg)
                    };
                    pills = pills.child(Self::render_chip(format!("SMART {smart}%"), fg, bg));
                }

                let title = if disk.model.trim().is_empty() {
                    disk.name.clone()
                } else {
                    format!("{} · {}", disk.name, disk.model.trim())
                };

                // Hardware spec metadata line (Serial / Sector / I/O Scheduler / Queue Depth)
                let mut hw_specs: Vec<String> = Vec::new();
                if let Some(ref serial) = disk.serial
                    && !serial.trim().is_empty()
                {
                    hw_specs.push(format!("S/N {}", serial.trim()));
                }
                if let (Some(lbs), Some(pbs)) = (disk.logical_block_size, disk.physical_block_size)
                {
                    if lbs == pbs {
                        hw_specs.push(format!("{} {}B", t(lang, "扇区", "Sector"), lbs));
                    } else {
                        hw_specs.push(format!("{} {}B/{}B", t(lang, "扇区", "Sector"), lbs, pbs));
                    }
                }
                if let Some(ref sched) = disk.io_scheduler
                    && !sched.trim().is_empty()
                {
                    hw_specs.push(format!("{} {}", t(lang, "调度", "Sched"), sched.trim()));
                }
                if let Some(qd) = disk.queue_depth {
                    hw_specs.push(format!("QD {qd}"));
                }

                // Live IOPS & Latency telemetry line
                let mut io_meta_parts = vec![
                    format!("R {} IOPS", disk.read_iops),
                    format!("W {} IOPS", disk.write_iops),
                ];
                if let Some(lat) = disk.avg_latency_ms {
                    io_meta_parts.push(format!("{} {lat:.2}ms", t(lang, "延迟", "Lat")));
                }
                if disk.in_flight > 0 {
                    io_meta_parts.push(format!(
                        "{} {}",
                        t(lang, "队列", "In-Flight"),
                        disk.in_flight
                    ));
                }

                let mut disk_card = div()
                    .p(px(density.card_pad()))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .hover(|s| s.bg(theme.surface_high))
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .truncate()
                            .child(SharedString::from(title)),
                    )
                    .child(pills)
                    .child(
                        div()
                            .pt(px(2.0))
                            .font_family(mono_font_family())
                            .text_size(px(11.5))
                            .text_color(theme.text_muted)
                            .truncate()
                            .child(SharedString::from(io_meta_parts.join(" · "))),
                    );

                if !hw_specs.is_empty() {
                    disk_card = disk_card.child(
                        div()
                            .font_family(mono_font_family())
                            .text_size(px(11.5))
                            .text_color(theme.text_muted)
                            .truncate()
                            .child(SharedString::from(hw_specs.join(" · "))),
                    );
                }

                if !disk.mount_points.is_empty() {
                    let mut mounts_col = div()
                        .pt(px(4.0))
                        .border_t_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_col()
                        .gap(px(4.0));
                    for m in disk.mount_points.iter().take(4) {
                        let used_ratio = if m.total_bytes > 0 {
                            (m.used_bytes as f32 / m.total_bytes as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let pct = (used_ratio * 100.0).round() as u32;
                        let bar_color = if used_ratio >= 0.90 {
                            theme.status_critical
                        } else if used_ratio >= 0.78 {
                            theme.status_warning
                        } else {
                            theme.disk_amber
                        };
                        mounts_col = mounts_col.child(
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
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .font_family(mono_font_family())
                                                .text_size(px(11.5))
                                                .text_color(theme.text_secondary)
                                                .truncate()
                                                .child(SharedString::from(format!(
                                                    "{} ({})",
                                                    m.mount_point, m.filesystem
                                                ))),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .font_family(mono_font_family())
                                                .text_size(px(11.5))
                                                .text_color(theme.text_muted)
                                                .child(SharedString::from(format!(
                                                    "{} / {} ({pct}%)",
                                                    format_bytes(m.used_bytes),
                                                    format_bytes(m.total_bytes)
                                                ))),
                                        ),
                                )
                                .child(full_width_bar(
                                    used_ratio,
                                    bar_color,
                                    theme.surface_high,
                                    4.5,
                                )),
                        );
                    }
                    disk_card = disk_card.child(mounts_col);
                }

                root = root.child(disk_card);
            }
        }

        let mut io_procs: Vec<_> = snapshot
            .processes
            .iter()
            .filter(|p| p.disk_read_bps > 0 || p.disk_write_bps > 0)
            .collect();
        io_procs.sort_by(|a, b| {
            let tb = b.disk_read_bps.saturating_add(b.disk_write_bps);
            let ta = a.disk_read_bps.saturating_add(a.disk_write_bps);
            tb.cmp(&ta)
        });

        let mut proc_section = div().flex().flex_col().gap(px(5.0)).child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_secondary)
                .child(t(
                    lang,
                    "磁盘 I/O 活跃进程 Top-6",
                    "Top-6 Disk I/O Processes",
                )),
        );

        if io_procs.is_empty() {
            proc_section = proc_section.child(Self::render_empty_state(
                IconName::HardDrive,
                t(
                    lang,
                    "当前无活跃进程级磁盘读写吞吐",
                    "No active per-process disk I/O throughput",
                ),
                density,
                theme,
            ));
        } else {
            proc_section =
                proc_section.children(io_procs.into_iter().take(6).enumerate().map(|(rank, p)| {
                    let mono_font = mono_font_family();
                    div()
                        .px(px(10.0))
                        .py(px(6.5))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.stage_bg)
                        .hover(|s| s.bg(theme.surface_high))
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
                                .items_baseline()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .w(px(14.0))
                                        .font_family(mono_font)
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .flex_shrink_0()
                                        .child(format!("{}", rank + 1)),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .truncate()
                                        .child(SharedString::from(p.display_name.clone())),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font)
                                        .text_size(px(11.5))
                                        .text_color(theme.text_muted)
                                        .flex_shrink_0()
                                        .child(format!("#{}", p.id.pid)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .flex_shrink_0()
                                .font_family(mono_font)
                                .text_size(px(11.5))
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.disk_amber)
                                        .child(format!("R {}", format_bps(p.disk_read_bps))),
                                )
                                .child(div().text_color(theme.text_muted).child("·"))
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.net_cyan)
                                        .child(format!("W {}", format_bps(p.disk_write_bps))),
                                ),
                        )
                }));
        }

        root.child(proc_section).into_any_element()
    }

    /// Right Companion Pane — Network: Network Stack Dossier + Physical NIC cards with clickable IP pills.
    #[allow(clippy::too_many_arguments)]
    fn render_network_companion(
        &mut self,
        snapshot: &SystemSnapshot,
        static_info: &HostStaticInfo,
        density: UiDensity,
        theme: &ThemePalette,
        lang: AppLanguage,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let up_count = snapshot.networks.iter().filter(|n| n.is_up).count();
        let phys_count = snapshot.networks.iter().filter(|n| !n.is_virtual).count();

        let mut root = div().flex().flex_col().gap(px(10.0)).child(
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
                        .child(Self::render_companion_header_badge(
                            IconName::Network,
                            theme.net_cyan,
                            theme.net_cyan_fill,
                        ))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .truncate()
                                .child(if lang.is_zh() {
                                    format!(
                                        "网络适配器 ({up_count} / {} 在线)",
                                        snapshot.networks.len()
                                    )
                                } else {
                                    format!(
                                        "Network Adapters ({up_count} / {} Up)",
                                        snapshot.networks.len()
                                    )
                                }),
                        ),
                )
                .child(Self::render_chip(
                    if lang.is_zh() {
                        format!("{phys_count} 个物理网卡")
                    } else {
                        format!("{phys_count} Physical NICs")
                    },
                    theme.net_cyan,
                    theme.net_cyan_fill,
                )),
        );

        let tcp_cc = static_info
            .tcp_congestion_control
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let gateway = static_info
            .default_gateway
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let has_dns = !static_info.dns_servers.is_empty();

        if tcp_cc.is_some() || gateway.is_some() || has_dns {
            let mut stack_card = div()
                .p(px(density.card_pad()))
                .rounded(px(SHAPE_MD))
                .bg(theme.stage_bg)
                .border_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_col()
                .gap(px(6.5))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_secondary)
                        .child(t(lang, "网络协议栈", "Network Stack")),
                );
            if let Some(cc) = tcp_cc {
                let cc_color = if cc.eq_ignore_ascii_case("bbr") {
                    theme.gpu_emerald
                } else {
                    theme.text_primary
                };
                stack_card =
                    stack_card.child(Self::render_kv_row("TCP", cc.to_string(), cc_color, theme));
            }
            if let Some(gw) = gateway {
                stack_card = stack_card.child(Self::render_kv_row(
                    t(lang, "默认网关", "Gateway"),
                    gw.to_string(),
                    theme.text_primary,
                    theme,
                ));
            }
            if has_dns {
                stack_card = stack_card.child(Self::render_kv_row(
                    "DNS",
                    static_info.dns_servers.join(", "),
                    theme.text_secondary,
                    theme,
                ));
            }
            root = root.child(stack_card);
        }

        let mut ordered_nics: Vec<_> = snapshot.networks.iter().collect();
        ordered_nics.sort_by_key(|n| (n.is_virtual, !n.is_up));

        if ordered_nics.is_empty() {
            root = root.child(Self::render_empty_state(
                IconName::Network,
                t(lang, "未检测到网络接口", "No network interfaces detected"),
                density,
                theme,
            ));
        } else {
            let mono_font = mono_font_family();
            for (nic_idx, net) in ordered_nics.into_iter().enumerate() {
                let (state_label, state_fg, state_bg) = if net.is_up {
                    ("UP", theme.status_healthy, theme.status_healthy_bg)
                } else {
                    ("DOWN", theme.text_muted, theme.surface_high)
                };

                let mut pills = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0))
                    .child(Self::render_chip(
                        if net.is_virtual {
                            t(lang, "虚拟接口", "Virtual")
                        } else {
                            t(lang, "物理网卡", "Physical")
                        },
                        if net.is_virtual {
                            theme.text_muted
                        } else {
                            theme.net_cyan
                        },
                        if net.is_virtual {
                            theme.surface_high
                        } else {
                            theme.net_cyan_fill
                        },
                    ));

                if let Some(mbps) = net.link_speed_mbps
                    && mbps > 0
                {
                    pills = pills.child(Self::render_chip(
                        Self::format_link_speed(mbps),
                        theme.text_secondary,
                        theme.surface_high,
                    ));
                }
                if let Some(mtu) = net.mtu
                    && mtu > 0
                {
                    pills = pills.child(Self::render_chip(
                        format!("MTU {mtu}"),
                        theme.text_secondary,
                        theme.surface_high,
                    ));
                }
                if let Some(dbm) = net.wifi_signal_dbm {
                    pills = pills.child(Self::render_chip(
                        format!("Wi-Fi {dbm} dBm"),
                        theme.net_cyan,
                        theme.net_cyan_fill,
                    ));
                }
                pills = pills.child(Self::render_chip(state_label, state_fg, state_bg));

                let primary_title = net
                    .model
                    .as_deref()
                    .filter(|m| !m.trim().is_empty())
                    .unwrap_or(&net.interface)
                    .to_string();
                let show_sub_iface = net.model.as_deref().is_some_and(|m| !m.trim().is_empty());

                let ipv4_disp = net
                    .ipv4_cidr
                    .as_deref()
                    .or(net.ipv4.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let ipv4_copy = net
                    .ipv4
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        ipv4_disp
                            .as_deref()
                            .map(|s| s.split('/').next().unwrap_or(s).to_string())
                    });
                let ipv6_disp = net
                    .ipv6
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);

                let total_pps = net.rx_pps.saturating_add(net.tx_pps);
                let total_drop_err = net
                    .rx_drops
                    .saturating_add(net.tx_drops)
                    .saturating_add(net.rx_errors)
                    .saturating_add(net.tx_errors);

                let mut nic_card = div()
                    .p(px(density.card_pad()))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .hover(|s| s.bg(theme.surface_high))
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(SharedString::from(primary_title)),
                            )
                            .children(show_sub_iface.then(|| {
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_muted)
                                    .flex_shrink_0()
                                    .child(SharedString::from(net.interface.clone()))
                            })),
                    )
                    .child(pills);

                if ipv4_disp.is_some() || ipv6_disp.is_some() {
                    let mut ip_row = div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0));
                    if let (Some(disp), Some(ip_to_copy)) = (ipv4_disp, ipv4_copy) {
                        ip_row = ip_row.child(
                            div()
                                .id(("net-copy-ipv4", nic_idx))
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_lowest)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .cursor_pointer()
                                .hover(|s| {
                                    s.bg(theme.surface_high)
                                        .border_color(theme.net_cyan.opacity(0.45))
                                })
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .font_family(mono_font)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.net_cyan)
                                .on_click(cx.listener(move |_this, _, _, cx| {
                                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                        ip_to_copy.clone(),
                                    ));
                                }))
                                .child(SharedString::from(disp))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child(IconName::Copy),
                                ),
                        );
                    }
                    if let Some(v6) = ipv6_disp {
                        let v6_copy = v6.split('/').next().unwrap_or(&v6).to_string();
                        ip_row = ip_row.child(
                            div()
                                .id(("net-copy-ipv6", nic_idx))
                                .max_w_full()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.surface_lowest)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .cursor_pointer()
                                .hover(|s| {
                                    s.bg(theme.surface_high).border_color(theme.border_strong)
                                })
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .font_family(mono_font)
                                .text_size(px(11.0))
                                .text_color(theme.text_secondary)
                                .on_click(cx.listener(move |_this, _, _, cx| {
                                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                        v6_copy.clone(),
                                    ));
                                }))
                                .child(div().min_w_0().truncate().child(SharedString::from(v6)))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .flex_shrink_0()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child(IconName::Copy),
                                ),
                        );
                    }
                    nic_card = nic_card.child(ip_row);
                }

                nic_card = nic_card.child(
                    div()
                        .pt(px(2.0))
                        .border_t_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .font_family(mono_font)
                        .text_size(px(11.5))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.net_cyan)
                                        .child(format!("RX {}", format_bps(net.rx_bps))),
                                )
                                .child(div().text_color(theme.text_muted).child("·"))
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.cpu_blue)
                                        .child(format!("TX {}", format_bps(net.tx_bps))),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_color(theme.text_muted)
                                        .child(format!("{total_pps} pkt/s")),
                                )
                                .child(div().text_color(theme.text_muted).child("·"))
                                .child(
                                    div()
                                        .text_color(if total_drop_err > 0 {
                                            theme.status_warning
                                        } else {
                                            theme.text_muted
                                        })
                                        .child(format!("Drop/Err {total_drop_err}")),
                                ),
                        ),
                );

                root = root.child(nic_card);
            }
        }

        root.into_any_element()
    }
}

impl Render for PerformanceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let dt = now
            .duration_since(self.last_anim_frame)
            .as_secs_f32()
            .clamp(0.001, 0.033);
        self.last_anim_frame = now;

        let viewport = window.viewport_size();
        let vw: f32 = viewport.width.into();
        let vh: f32 = viewport.height.into();

        let window_active = window.is_window_active();

        // Sync with TelemetryState::performance_metric first so cross-view jumps morph smoothly
        let desired_metric = self.telemetry.read(cx).performance_metric;
        if desired_metric != self.metric {
            self.begin_morph();
            self.metric = desired_metric;
            self.smoothed_max_value = None;
            self.hover_ratio = None;
            self.cached_series_key = None;
            self.damped_bars.clear();
        }

        let active_metric = self.metric;
        if active_metric != self.last_rendered_metric {
            self.last_rendered_metric = active_metric;
            self.subpage_epoch = self.subpage_epoch.wrapping_add(1);
        }

        let (
            theme,
            lang,
            secondary_sidebar_collapsed,
            snapshot,
            static_info,
            is_frozen,
            native_vsync,
            target_fps,
            subframe_phase,
            sample_interval_ms,
            scrub_inspection,
            cpu_spark,
            mem_spark,
            gpu_spark,
            disk_spark,
            net_spark,
        ) = {
            let state = self.telemetry.read(cx);
            let theme = ThemePalette::from_dark(state.dark_mode);
            let lang = state.resolved_language;
            let secondary_sidebar_collapsed = state.secondary_sidebar_collapsed;
            let snapshot = state.latest.clone();
            let static_info = state.hub.static_info().clone();
            let is_frozen = state.effective_frozen();
            let native_vsync = state.chart_uses_native_vsync(window_active);
            let target_fps = state.chart_target_fps(window_active);
            let subframe_phase = state.subframe_phase();
            let sample_interval_ms = state.sample_interval_ms.max(250);
            let now_ms = snapshot.timestamp_ms;
            let series_key = (now_ms, self.metric, self.range);
            if self.cached_series_key != Some(series_key) {
                let series =
                    build_metric_series(&state.history_cache, self.metric, self.range, now_ms);
                let (prim, sec) =
                    build_dual_metric_series(&state.history_cache, self.metric, self.range, now_ms);
                self.cached_raw_values = series.iter().map(|s| s.raw_value).collect();
                self.cached_primary_series = prim;
                self.cached_secondary_series = sec;
                self.cached_series_key = Some(series_key);
            }
            let scrub_inspection = self.hover_ratio.and_then(|ratio| {
                scrub_history_at_ratio(&state.history_cache, self.metric, self.range, now_ms, ratio)
            });
            let cpu_spark = state.recent_metric_sparkline(MetricKind::Cpu, 30);
            let mem_spark = state.recent_metric_sparkline(MetricKind::Memory, 30);
            let gpu_spark = state.recent_metric_sparkline(MetricKind::Gpu, 30);
            let disk_spark = state.recent_metric_sparkline(MetricKind::Disk, 30);
            let net_spark = state.recent_metric_sparkline(MetricKind::Network, 30);
            (
                theme,
                lang,
                secondary_sidebar_collapsed,
                snapshot,
                static_info,
                is_frozen,
                native_vsync,
                target_fps,
                subframe_phase,
                sample_interval_ms,
                scrub_inspection,
                cpu_spark,
                mem_spark,
                gpu_spark,
                disk_spark,
                net_spark,
            )
        };

        let show_sidebar = vw >= 860.0 && !secondary_sidebar_collapsed;
        let stage_vw = if show_sidebar {
            (vw - 220.0).max(320.0)
        } else {
            vw
        };
        let density = UiDensity::from_viewport(stage_vw);
        let is_desktop_dual = stage_vw >= 960.0 && vh >= 620.0;

        let high_refresh = native_vsync || target_fps.is_some();
        let can_animate = window_active && !is_frozen;

        if snapshot.timestamp_ms != self.last_snapshot_ts {
            if self.last_snapshot_ts != 0 && can_animate && high_refresh {
                self.snapshot_changed_at = Some(now);
            }
            self.last_snapshot_ts = snapshot.timestamp_ms;
        }

        let bars_settling = can_animate
            && high_refresh
            && self
                .snapshot_changed_at
                .is_some_and(|t| now.duration_since(t).as_secs_f32() < BAR_SETTLE_SECS);
        if !bars_settling {
            self.snapshot_changed_at = None;
        }

        let raw_values = &self.cached_raw_values;
        let is_butterfly = matches!(self.metric, MetricKind::Disk | MetricKind::Network);
        let wing_floor_bps = match self.metric {
            MetricKind::Network => 16.0_f32 * 1024.0,
            _ => 64.0_f32 * 1024.0,
        };
        let target_max_value = match self.metric {
            MetricKind::Cpu | MetricKind::Memory | MetricKind::Gpu => 100.0,
            MetricKind::Disk | MetricKind::Network => {
                self.cached_primary_series
                    .iter()
                    .copied()
                    .fold(wing_floor_bps, f32::max)
                    * 1.15
            }
        };
        let target_secondary_max = match self.metric {
            MetricKind::Disk | MetricKind::Network => {
                self.cached_secondary_series
                    .iter()
                    .copied()
                    .fold(wing_floor_bps, f32::max)
                    * 1.15
            }
            _ => 100.0,
        };

        let max_value = match self.metric {
            MetricKind::Cpu | MetricKind::Memory | MetricKind::Gpu => {
                self.smoothed_max_value = Some(100.0);
                100.0
            }
            MetricKind::Disk | MetricKind::Network => {
                let next = match self.smoothed_max_value {
                    Some(cur) if can_animate && (high_refresh || bars_settling) => {
                        exp_smooth(cur, target_max_value, dt, AUTOSCALE_TAU_SECS)
                    }
                    _ => target_max_value,
                };
                self.smoothed_max_value = Some(next);
                next
            }
        };
        let secondary_max_value = match self.metric {
            MetricKind::Disk | MetricKind::Network => {
                let next = match self.smoothed_secondary_max {
                    Some(cur) if can_animate && (high_refresh || bars_settling) => {
                        exp_smooth(cur, target_secondary_max, dt, AUTOSCALE_TAU_SECS)
                    }
                    _ => target_secondary_max,
                };
                self.smoothed_secondary_max = Some(next);
                next
            }
            _ => {
                self.smoothed_secondary_max = None;
                100.0
            }
        };

        let denom = max_value.max(1.0);
        let bottom_denom = secondary_max_value.max(1.0);
        let target_norm: Vec<f32> = raw_values
            .iter()
            .map(|v| (*v / denom).clamp(0.0, 1.0))
            .collect();
        let (target_stroke, target_fill) = Self::metric_colors(self.metric, &theme);

        if !can_animate {
            self.morph_started_at = None;
        }

        let mut morph_in_progress = false;
        let (display_norm, stroke_color, fill_color) = if let Some(started) = self.morph_started_at
        {
            let elapsed_ms = now.duration_since(started).as_secs_f32() * 1000.0;
            if elapsed_ms < MORPH_BUDGET_MS && !self.prev_normalized_series.is_empty() {
                morph_in_progress = true;
                let eased = cubic_ease_out(elapsed_ms / MORPH_DURATION_MS);
                let morphed = morph_series(&self.prev_normalized_series, &target_norm, eased);
                let (sc, fc) = if let Some((ps, pf)) = self.prev_colors {
                    (
                        lerp_hsla(ps, target_stroke, eased),
                        lerp_hsla(pf, target_fill, eased),
                    )
                } else {
                    (target_stroke, target_fill)
                };
                (morphed, sc, fc)
            } else {
                self.morph_started_at = None;
                (target_norm, target_stroke, target_fill)
            }
        } else {
            (target_norm, target_stroke, target_fill)
        };

        self.last_rendered_normalized = display_norm.clone();
        self.last_rendered_colors = Some((stroke_color, fill_color));

        let chart_values: Vec<f32> = display_norm.iter().map(|n| *n * denom).collect();

        // Build 5 Horizontal Hardware Lens Deck cards
        let mem_pct = if snapshot.memory.total_bytes > 0 {
            (snapshot.memory.used_bytes as f32 / snapshot.memory.total_bytes as f32) * 100.0
        } else {
            0.0
        };
        let primary_gpu = snapshot.gpus.first();
        let primary_disk = snapshot.disks.first();
        let primary_nic = snapshot
            .networks
            .iter()
            .find(|n| !n.is_virtual && n.is_up)
            .or_else(|| snapshot.networks.iter().find(|n| !n.is_virtual))
            .or_else(|| snapshot.networks.first());

        let cpu_spark_max =
            (cpu_spark.iter().copied().fold(0.0_f32, f32::max) * 1.5).clamp(15.0, 100.0);
        let gpu_spark_max =
            (gpu_spark.iter().copied().fold(0.0_f32, f32::max) * 1.5).clamp(15.0, 100.0);

        let disk_spark_max_raw =
            disk_spark.iter().copied().fold(32.0_f32 * 1024.0, f32::max) * 1.15;
        let disk_spark_lifted: Vec<f32> =
            disk_spark.into_iter().map(|v| v.max(0.0).sqrt()).collect();
        let disk_spark_max = disk_spark_max_raw.sqrt();

        let net_spark_max_raw = net_spark.iter().copied().fold(8.0_f32 * 1024.0, f32::max) * 1.15;
        let net_spark_lifted: Vec<f32> = net_spark.into_iter().map(|v| v.max(0.0).sqrt()).collect();
        let net_spark_max = net_spark_max_raw.sqrt();

        let physical_cores = if static_info.physical_cores > 0 {
            static_info.physical_cores
        } else {
            snapshot.cpu.cores.len()
        };
        let logical_cores = if static_info.logical_cores > 0 {
            static_info.logical_cores
        } else {
            snapshot.cpu.cores.len()
        };
        let cpu_sub = if snapshot.cpu.avg_freq_mhz > 0 {
            format!(
                "{physical_cores}C/{logical_cores}T · {}",
                compact_freq_ghz(snapshot.cpu.avg_freq_mhz)
            )
        } else if let Some(temp) = snapshot.cpu.temp_celsius {
            format!("{physical_cores}C/{logical_cores}T · {temp:.0}°C")
        } else {
            format!("{physical_cores}C/{logical_cores}T")
        };

        let mem_sub = format!(
            "{} / {}",
            format_bytes(snapshot.memory.used_bytes),
            format_bytes(snapshot.memory.total_bytes)
        );

        let gpu_sub = if let Some(g) = primary_gpu {
            if g.vram_total_bytes > 0 {
                if let Some(temp) = g.temp_celsius {
                    format!(
                        "{temp:.0}°C · {}/{}",
                        format_bytes(g.vram_used_bytes),
                        format_bytes(g.vram_total_bytes)
                    )
                } else {
                    format!(
                        "VRAM {}/{}",
                        format_bytes(g.vram_used_bytes),
                        format_bytes(g.vram_total_bytes)
                    )
                }
            } else if let Some(temp) = g.temp_celsius {
                format!("{temp:.0}°C · {}", compact_gpu_model(&g.name))
            } else {
                compact_gpu_model(&g.name)
            }
        } else {
            t(lang, "无活跃 GPU", "No active GPU").to_string()
        };

        let total_disk_read: u64 = snapshot.disks.iter().map(|d| d.read_bps).sum();
        let total_disk_write: u64 = snapshot.disks.iter().map(|d| d.write_bps).sum();
        let disk_sub = format!(
            "R {} · W {}",
            format_bps(total_disk_read),
            format_bps(total_disk_write)
        );

        let net_sub = match (
            primary_nic
                .and_then(|n| n.ipv4.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            primary_nic
                .and_then(|n| n.link_speed_mbps)
                .filter(|&m| m > 0)
                .map(Self::format_compact_link_speed),
        ) {
            (Some(ip), Some(spd)) => format!("{ip} · {spd}"),
            (Some(ip), None) => ip.to_string(),
            (None, Some(spd)) => format!("{spd} · ↓{}", format_bps(snapshot.total_net_rx_bps())),
            (None, None) => format!(
                "↓{} · ↑{}",
                format_bps(snapshot.total_net_rx_bps()),
                format_bps(snapshot.total_net_tx_bps())
            ),
        };

        let channel_items = vec![
            ChannelCardData {
                metric: MetricKind::Cpu,
                title: t(lang, "处理器", "CPU"),
                subtitle: cpu_sub,
                primary_value: format_pct(snapshot.cpu.total_pct),
                stroke: theme.cpu_blue,
                spark_values: cpu_spark,
                spark_max: cpu_spark_max,
            },
            ChannelCardData {
                metric: MetricKind::Memory,
                title: t(lang, "物理内存", "Memory"),
                subtitle: mem_sub,
                primary_value: format_pct(mem_pct),
                stroke: theme.mem_violet,
                spark_values: mem_spark,
                spark_max: 100.0,
            },
            ChannelCardData {
                metric: MetricKind::Gpu,
                title: t(lang, "独立显卡", "GPU"),
                subtitle: gpu_sub,
                primary_value: primary_gpu
                    .map(|g| format_pct(g.busy_pct))
                    .unwrap_or_else(|| "N/A".to_string()),
                stroke: theme.gpu_emerald,
                spark_values: gpu_spark,
                spark_max: gpu_spark_max,
            },
            ChannelCardData {
                metric: MetricKind::Disk,
                title: t(lang, "存储设备", "Disk"),
                subtitle: disk_sub,
                primary_value: format_bps(snapshot.total_disk_bps()),
                stroke: theme.disk_amber,
                spark_values: disk_spark_lifted,
                spark_max: disk_spark_max,
            },
            ChannelCardData {
                metric: MetricKind::Network,
                title: t(lang, "网络接口", "Network"),
                subtitle: net_sub,
                primary_value: format_bps(
                    snapshot
                        .total_net_rx_bps()
                        .saturating_add(snapshot.total_net_tx_bps()),
                ),
                stroke: theme.net_cyan,
                spark_values: net_spark_lifted,
                spark_max: net_spark_max,
            },
        ];

        // Left Pane Header Title & Crisp Hardware Subtitle per Metric
        let (pane_title, pane_subtitle): (String, String) = match self.metric {
            MetricKind::Cpu => {
                let physical_cores = if static_info.physical_cores > 0 {
                    static_info.physical_cores
                } else {
                    snapshot.cpu.cores.len()
                };
                let logical_cores = if static_info.logical_cores > 0 {
                    static_info.logical_cores
                } else {
                    snapshot.cpu.cores.len()
                };
                let subtitle = if let Some(l3) = static_info.cpu_l3_cache_bytes.filter(|&b| b > 0) {
                    format!(
                        "{physical_cores}C / {logical_cores}T · L3 {}",
                        format_bytes(l3)
                    )
                } else if let Some(gov) = static_info
                    .cpu_governor
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    format!("{physical_cores}C / {logical_cores}T · {gov}")
                } else {
                    format!("{physical_cores}C / {logical_cores}T")
                };
                (
                    format!(
                        "{} ({}C/{}T)",
                        static_info.cpu_model, physical_cores, logical_cores
                    ),
                    subtitle,
                )
            }
            MetricKind::Memory => {
                let mem = &snapshot.memory;
                let total_str = format_bytes(mem.total_bytes);
                let subtitle = match static_info
                    .memory_spec
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(spec) => format!("{total_str} · {spec}"),
                    None => total_str.clone(),
                };
                (
                    if lang.is_zh() {
                        format!("{total_str} 物理内存与 ZRAM 压缩流")
                    } else {
                        format!("{total_str} Physical Memory & ZRAM Stream")
                    },
                    subtitle,
                )
            }
            MetricKind::Gpu => {
                if let Some(gpu) = primary_gpu {
                    let subtitle = match gpu
                        .pcie_link
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        Some(pcie) => format!("{} · {pcie}", gpu.driver),
                        None => format!("{} · {}", gpu.vendor, gpu.driver),
                    };
                    (
                        if lang.is_zh() {
                            format!("{} · GFX 引擎与显存", gpu.name)
                        } else {
                            format!("{} · GFX Engine & VRAM", gpu.name)
                        },
                        subtitle,
                    )
                } else {
                    (
                        t(lang, "图形处理器 (GPU)", "Graphics Processor (GPU)").to_string(),
                        t(
                            lang,
                            "未检测到活跃 DRM / sysfs GPU 设备",
                            "No active DRM / sysfs GPU devices detected",
                        )
                        .to_string(),
                    )
                }
            }
            MetricKind::Disk => {
                let disk_title = primary_disk
                    .map(|d| {
                        if d.model.trim().is_empty() {
                            if lang.is_zh() {
                                format!("块设备吞吐 · {}", d.name)
                            } else {
                                format!("Block I/O Throughput · {}", d.name)
                            }
                        } else if lang.is_zh() {
                            format!("{} ({}) · 块设备吞吐", d.model.trim(), d.name)
                        } else {
                            format!("{} ({}) · Block I/O", d.model.trim(), d.name)
                        }
                    })
                    .unwrap_or_else(|| {
                        t(
                            lang,
                            "存储块设备吞吐 (Disk I/O)",
                            "Storage Throughput (Disk I/O)",
                        )
                        .to_string()
                    });
                let subtitle = if lang.is_zh() {
                    format!("{} 个块设备", snapshot.disks.len())
                } else {
                    format!("{} Block Devices", snapshot.disks.len())
                };
                (disk_title, subtitle)
            }
            MetricKind::Network => {
                let up_count = snapshot.networks.iter().filter(|n| n.is_up).count();
                let nic_title = primary_nic
                    .map(|n| match n.model.as_deref() {
                        Some(m) if !m.trim().is_empty() => {
                            if lang.is_zh() {
                                format!("{} ({}) · 网络流", m.trim(), n.interface)
                            } else {
                                format!("{} ({}) · Network Stream", m.trim(), n.interface)
                            }
                        }
                        _ => {
                            if lang.is_zh() {
                                format!("{} · 网络流", n.interface)
                            } else {
                                format!("{} · Network Stream", n.interface)
                            }
                        }
                    })
                    .unwrap_or_else(|| {
                        t(
                            lang,
                            "网络总吞吐 (RX + TX)",
                            "Total Network Throughput (RX + TX)",
                        )
                        .to_string()
                    });
                let subtitle = if lang.is_zh() {
                    format!("{up_count} 个活跃接口")
                } else {
                    format!("{up_count} Active Interfaces")
                };
                (nic_title, subtitle)
            }
        };

        let animate_bars = can_animate && (high_refresh || bars_settling);
        let bounds_for_move = self.chart_bounds.clone();

        let (refresh_icon, refresh_label) = if native_vsync {
            (IconName::Monitor, "VSync")
        } else {
            match target_fps {
                Some(30) => (IconName::Zap, "30Hz"),
                _ => (IconName::Leaf, t(lang, "1Hz 零唤醒", "1Hz Eco")),
            }
        };
        let refresh_chip = Self::render_icon_chip(
            refresh_icon,
            refresh_label,
            if high_refresh {
                theme.status_healthy
            } else {
                theme.text_muted
            },
            if high_refresh {
                theme.status_healthy_bg
            } else {
                theme.stage_bg
            },
        );

        let range_seg = self.render_range_segmented(&theme, cx);

        let has_gpu_temp =
            self.metric == MetricKind::Gpu && self.cached_secondary_series.iter().any(|&v| v > 1.0);

        let (y_top_label, y_mid_label, y_bot_label, y_axis_w) = match self.metric {
            MetricKind::Cpu | MetricKind::Memory | MetricKind::Gpu => (
                "100%".to_string(),
                "50%".to_string(),
                "0%".to_string(),
                38.0_f32,
            ),
            MetricKind::Disk => {
                let top_peak = format_bps(denom.max(0.0) as u64);
                let bot_peak = format_bps(bottom_denom.max(0.0) as u64);
                (
                    format!("{} {top_peak}", t(lang, "读", "R")),
                    "0".to_string(),
                    format!("{} {bot_peak}", t(lang, "写", "W")),
                    82.0_f32,
                )
            }
            MetricKind::Network => {
                let top_peak = format_bps(denom.max(0.0) as u64);
                let bot_peak = format_bps(bottom_denom.max(0.0) as u64);
                (
                    format!("{} {top_peak}", t(lang, "下行", "RX")),
                    "0".to_string(),
                    format!("{} {bot_peak}", t(lang, "上行", "TX")),
                    90.0_f32,
                )
            }
        };
        let (x_start_label, x_mid_label, x_end_label) = match self.range {
            TimeRange::Live60s => ("-60s", "-30s", t(lang, "实时", "Live")),
            TimeRange::Min15 => ("-15m", "-7.5m", t(lang, "实时", "Live")),
            TimeRange::Hour1 => ("-1h", "-30m", t(lang, "实时", "Live")),
            TimeRange::Hour24 => ("-24h", "-12h", t(lang, "实时", "Live")),
        };
        let mono_font = mono_font_family();

        let y_axis_col = div()
            .w(px(y_axis_w))
            .flex_shrink_0()
            .py(px(6.0))
            .flex()
            .flex_col()
            .justify_between()
            .items_end()
            .font_family(mono_font)
            .text_size(px(11.0))
            .text_color(theme.text_muted)
            .child(div().truncate().child(SharedString::from(y_top_label)))
            .child(div().truncate().child(SharedString::from(y_mid_label)))
            .child(div().truncate().child(SharedString::from(y_bot_label)));

        let gpu_temp_axis_col = has_gpu_temp.then(|| {
            div()
                .w(px(40.0))
                .flex_shrink_0()
                .py(px(6.0))
                .flex()
                .flex_col()
                .justify_between()
                .items_start()
                .font_family(mono_font)
                .text_size(px(10.5))
                .text_color(theme.disk_amber.opacity(0.85))
                .child("105°C")
                .child("52°C")
                .child("0°C")
        });

        let fixed_slots = match self.range {
            TimeRange::Live60s => {
                let slots = (self.range.duration_ms() / sample_interval_ms.max(250))
                    .saturating_sub(2)
                    .clamp(12, 180) as usize;
                Some(slots)
            }
            _ => None,
        };

        let main_chart_el: AnyElement = if is_butterfly {
            let (top_stroke, top_fill, bot_stroke, bot_fill) = match self.metric {
                MetricKind::Disk => (
                    theme.disk_amber,
                    theme.disk_amber_fill,
                    theme.mem_violet,
                    theme.mem_violet_fill,
                ),
                _ => (
                    theme.net_cyan,
                    theme.net_cyan_fill,
                    theme.cpu_blue,
                    theme.cpu_blue_fill,
                ),
            };
            butterfly_chart(ButterflyChartConfig {
                top_values: self.cached_primary_series.clone(),
                bottom_values: self.cached_secondary_series.clone(),
                top_max_value: denom,
                bottom_max_value: bottom_denom,
                top_stroke,
                top_fill,
                bottom_stroke: bot_stroke,
                bottom_fill: bot_fill,
                grid_color: theme.grid_line,
                crosshair_color: theme.border_strong,
                hover_ratio: self.hover_ratio,
                subframe_phase,
                high_refresh,
                fixed_slots,
                height_px: if is_desktop_dual { None } else { Some(210.0) },
                bounds_handle: self.chart_bounds.clone(),
            })
            .into_any_element()
        } else {
            let secondary = if morph_in_progress {
                None
            } else {
                match self.metric {
                    MetricKind::Cpu if self.cached_secondary_series.len() >= 2 => {
                        Some(SecondarySeriesConfig {
                            values: self.cached_secondary_series.clone(),
                            max_value: 100.0,
                            stroke_color: theme.status_critical,
                            fill_color: Some(theme.status_critical.opacity(0.22)),
                            dashed: false,
                        })
                    }
                    MetricKind::Gpu if has_gpu_temp => Some(SecondarySeriesConfig {
                        values: self.cached_secondary_series.clone(),
                        max_value: 105.0,
                        stroke_color: theme.disk_amber,
                        fill_color: None,
                        dashed: true,
                    }),
                    _ => None,
                }
            };
            spline_chart(SplineChartConfig {
                values: chart_values,
                max_value: denom,
                stroke_color,
                fill_color,
                grid_color: theme.grid_line,
                crosshair_color: theme.border_strong,
                secondary,
                hover_ratio: self.hover_ratio,
                subframe_phase,
                high_refresh,
                fixed_slots,
                height_px: if is_desktop_dual { None } else { Some(210.0) },
                bounds_handle: self.chart_bounds.clone(),
            })
            .into_any_element()
        };

        let mut chart_row = div()
            .w_full()
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(6.0))
            .child(y_axis_col)
            .child(div().flex_1().min_w_0().child(main_chart_el))
            .children(gpu_temp_axis_col);
        if is_desktop_dual {
            chart_row = chart_row.flex_1().min_h(px(170.0));
        } else {
            chart_row = chart_row.h(px(210.0));
        }

        let x_axis_row = div()
            .flex_shrink_0()
            .w_full()
            .pl(px(y_axis_w + 6.0))
            .pr(px(if has_gpu_temp { 46.0 } else { 2.0 }))
            .pt(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .font_family(mono_font)
            .text_size(px(11.5))
            .text_color(theme.text_muted)
            .child(x_start_label)
            .child(x_mid_label)
            .child(x_end_label);

        let embedded_instrument: Option<AnyElement> = match self.metric {
            MetricKind::Cpu => (!snapshot.cpu.cores.is_empty()).then(|| {
                self.render_embedded_cpu_matrix(
                    &snapshot,
                    &static_info,
                    vw,
                    vh,
                    density,
                    &theme,
                    lang,
                    dt,
                    animate_bars,
                    cx,
                )
            }),
            MetricKind::Memory => Some(self.render_embedded_memory_instrument(
                &snapshot,
                &static_info,
                density,
                &theme,
                lang,
            )),
            MetricKind::Gpu => {
                self.render_embedded_gpu_instrument(&snapshot, vw, density, &theme, lang)
            }
            MetricKind::Disk => self.render_embedded_disk_instrument(
                &snapshot,
                density,
                &theme,
                lang,
                dt,
                animate_bars,
            ),
            MetricKind::Network => self.render_embedded_network_instrument(
                &snapshot,
                density,
                &theme,
                lang,
                dt,
                animate_bars,
            ),
        };

        let window_tag = match self.range {
            TimeRange::Live60s => "60s",
            TimeRange::Min15 => "15m",
            TimeRange::Hour1 => "1h",
            TimeRange::Hour24 => "24h",
        };
        let win_samples = &self.cached_raw_values;
        let win_current = win_samples.last().copied();
        let win_peak = win_samples.iter().copied().reduce(f32::max);
        let win_avg = if win_samples.is_empty() {
            None
        } else {
            Some(win_samples.iter().copied().sum::<f32>() / win_samples.len() as f32)
        };
        let format_window_stat = |val: Option<f32>| -> String {
            match val {
                Some(v) => match self.metric {
                    MetricKind::Cpu | MetricKind::Memory | MetricKind::Gpu => {
                        format_pct(v.max(0.0))
                    }
                    MetricKind::Disk | MetricKind::Network => format_bps(v.max(0.0) as u64),
                },
                None => "—".to_string(),
            }
        };
        let cur_str = format_window_stat(win_current);
        let peak_str = format_window_stat(win_peak);
        let avg_str = format_window_stat(win_avg);

        let stat_val_w = match self.metric {
            MetricKind::Cpu | MetricKind::Memory | MetricKind::Gpu => 48.0_f32,
            MetricKind::Disk | MetricKind::Network => 76.0_f32,
        };

        let live_stats_strip = if let Some(inspection) = &scrub_inspection {
            let mut top_summary_parts = Vec::new();
            for p in inspection.top_processes.iter().take(2) {
                if self.metric == MetricKind::Memory {
                    top_summary_parts.push(format!(
                        "{} {}",
                        p.name,
                        format_bytes(p.mem_private_bytes)
                    ));
                } else {
                    top_summary_parts.push(format!("{} {:.1}%", p.name, p.cpu_pct));
                }
            }
            let top_summary = if top_summary_parts.is_empty() {
                t(lang, "无活跃进程样本", "No active process samples").to_string()
            } else {
                top_summary_parts.join(" · ")
            };

            div()
                .flex_shrink_0()
                .w_full()
                .h(px(28.0))
                .px(px(4.0))
                .pb(px(6.0))
                .mb(px(6.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(SHAPE_SM))
                        .bg(stroke_color.opacity(if theme.is_dark { 0.16 } else { 0.12 }))
                        .border_1()
                        .border_color(stroke_color.opacity(0.32))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(11.5))
                                .text_color(stroke_color)
                                .child(IconName::Clock),
                        )
                        .child(
                            div()
                                .font_family(mono_font)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(stroke_color)
                                .whitespace_nowrap()
                                .child({
                                    let sec_suffix = inspection
                                        .secondary_summary
                                        .as_deref()
                                        .map(|s| format!(" · {s}"))
                                        .unwrap_or_default();
                                    if lang.is_zh() {
                                        format!(
                                            "回溯 -{}s · {}{sec_suffix}",
                                            inspection.seconds_ago, inspection.formatted_value
                                        )
                                    } else {
                                        format!(
                                            "SCRUB -{}s · {}{sec_suffix}",
                                            inspection.seconds_ago, inspection.formatted_value
                                        )
                                    }
                                }),
                        ),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_right()
                        .font_family(mono_font)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .truncate()
                        .child(SharedString::from(top_summary)),
                )
        } else {
            let dual_legend: Option<AnyElement> = match self.metric {
                MetricKind::Cpu => Some(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.5))
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(theme.cpu_blue),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font)
                                        .text_size(px(10.5))
                                        .text_color(theme.text_secondary)
                                        .child(t(lang, "总负载", "Total")),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.5))
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(theme.status_critical),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font)
                                        .text_size(px(10.5))
                                        .text_color(theme.text_secondary)
                                        .child(if lang.is_zh() {
                                            format!("内核 {:.1}%", snapshot.cpu.system_pct)
                                        } else {
                                            format!("Kernel {:.1}%", snapshot.cpu.system_pct)
                                        }),
                                ),
                        )
                        .into_any_element(),
                ),
                MetricKind::Gpu if has_gpu_temp => {
                    let temp_lbl = primary_gpu
                        .and_then(|g| g.temp_celsius)
                        .map(|c| format!("{c:.0}°C"))
                        .unwrap_or_else(|| "—".to_string());
                    Some(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.5))
                                    .child(
                                        div()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(theme.gpu_emerald),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono_font)
                                            .text_size(px(10.5))
                                            .text_color(theme.text_secondary)
                                            .child(t(lang, "负载", "Load")),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.5))
                                    .child(
                                        div()
                                            .w(px(8.0))
                                            .h(px(2.0))
                                            .rounded_full()
                                            .bg(theme.disk_amber),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono_font)
                                            .text_size(px(10.5))
                                            .text_color(theme.disk_amber)
                                            .child(if lang.is_zh() {
                                                format!("温度 {temp_lbl}")
                                            } else {
                                                format!("Temp {temp_lbl}")
                                            }),
                                    ),
                            )
                            .into_any_element(),
                    )
                }
                MetricKind::Disk => Some(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.5))
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(theme.disk_amber),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font)
                                        .text_size(px(10.5))
                                        .text_color(theme.text_secondary)
                                        .child(format!(
                                            "{} {}",
                                            t(lang, "读", "R"),
                                            format_bps(snapshot.total_disk_read_bps())
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.5))
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(theme.mem_violet),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font)
                                        .text_size(px(10.5))
                                        .text_color(theme.text_secondary)
                                        .child(format!(
                                            "{} {}",
                                            t(lang, "写", "W"),
                                            format_bps(snapshot.total_disk_write_bps())
                                        )),
                                ),
                        )
                        .into_any_element(),
                ),
                MetricKind::Network => Some(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.5))
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(theme.net_cyan),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font)
                                        .text_size(px(10.5))
                                        .text_color(theme.text_secondary)
                                        .child(format!(
                                            "{} {}",
                                            t(lang, "下行", "RX"),
                                            format_bps(snapshot.total_net_rx_bps())
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.5))
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(theme.cpu_blue),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font)
                                        .text_size(px(10.5))
                                        .text_color(theme.text_secondary)
                                        .child(format!(
                                            "{} {}",
                                            t(lang, "上行", "TX"),
                                            format_bps(snapshot.total_net_tx_bps())
                                        )),
                                ),
                        )
                        .into_any_element(),
                ),
                _ => None,
            };

            div()
                .flex_shrink_0()
                .w_full()
                .h(px(28.0))
                .px(px(4.0))
                .pb(px(6.0))
                .mb(px(6.0))
                .border_b_1()
                .border_color(theme.border_subtle)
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
                        .gap(px(10.0))
                        .min_w_0()
                        .child(
                            div()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.stage_bg)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(stroke_color)
                                        .flex_shrink_0(),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font)
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_secondary)
                                        .whitespace_nowrap()
                                        .child(if lang.is_zh() {
                                            format!("窗口 · {window_tag}")
                                        } else {
                                            format!("WINDOW · {window_tag}")
                                        }),
                                ),
                        )
                        .children(dual_legend),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .min_w_0()
                        .overflow_hidden()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_baseline()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_muted)
                                        .child(t(lang, "当前", "Current")),
                                )
                                .child(
                                    div()
                                        .min_w(px(stat_val_w))
                                        .text_right()
                                        .font_family(mono_font)
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(stroke_color)
                                        .whitespace_nowrap()
                                        .child(SharedString::from(cur_str)),
                                ),
                        )
                        .child(
                            div()
                                .w(px(1.0))
                                .h(px(12.0))
                                .bg(theme.border_subtle)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_baseline()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_muted)
                                        .child(t(lang, "峰值", "Peak")),
                                )
                                .child(
                                    div()
                                        .min_w(px(stat_val_w))
                                        .text_right()
                                        .font_family(mono_font)
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .whitespace_nowrap()
                                        .child(SharedString::from(peak_str)),
                                ),
                        )
                        .child(
                            div()
                                .w(px(1.0))
                                .h(px(12.0))
                                .bg(theme.border_subtle)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_baseline()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_muted)
                                        .child(t(lang, "均值", "Avg")),
                                )
                                .child(
                                    div()
                                        .min_w(px(stat_val_w))
                                        .text_right()
                                        .font_family(mono_font)
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_secondary)
                                        .whitespace_nowrap()
                                        .child(SharedString::from(avg_str)),
                                ),
                        ),
                )
        };

        let mut osc_well = div()
            .id("performance-spline-surface")
            .w_full()
            .flex()
            .flex_col()
            .rounded(px(SHAPE_MD))
            .bg(theme.surface_lowest)
            .border_1()
            .border_color(theme.border_subtle)
            .px(px(12.0))
            .py(px(10.0))
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _window, cx| {
                let x_px: f32 = ev.position.x.into();
                let next = pointer_x_to_ratio(&bounds_for_move, x_px);
                if this.hover_ratio != next {
                    this.hover_ratio = next;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered && this.hover_ratio.is_some() {
                    this.hover_ratio = None;
                    cx.notify();
                }
            }))
            .child(live_stats_strip)
            .child(chart_row)
            .child(x_axis_row)
            .children(embedded_instrument);

        if is_desktop_dual {
            osc_well = osc_well.flex_1().min_h(px(180.0));
        }

        let mut left_pane = div()
            .bg(theme.surface_container)
            .border_1()
            .border_color(if theme.is_dark {
                theme.border_subtle.opacity(0.62)
            } else {
                theme.border_subtle
            })
            .rounded(px(SHAPE_LG))
            .p(px(density.card_pad()))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(180.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .w(px(3.0))
                                    .h(px(32.0))
                                    .rounded(px(2.0))
                                    .bg(stroke_color)
                                    .flex_shrink_0(),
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
                                            .text_size(px(15.0))
                                            .line_height(gpui_kit::relative(1.2))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.text_primary)
                                            .truncate()
                                            .child(SharedString::from(pane_title)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .line_height(gpui_kit::relative(1.25))
                                            .text_color(theme.text_muted)
                                            .truncate()
                                            .child(SharedString::from(pane_subtitle)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .flex_shrink_0()
                            .child(refresh_chip)
                            .child(range_seg),
                    ),
            )
            .child(osc_well);

        if !theme.is_dark {
            left_pane = left_pane.shadow_xs();
        }

        // Right Companion Pane content per active metric
        let companion_body = match self.metric {
            MetricKind::Cpu => self.render_cpu_companion(
                &snapshot,
                &static_info,
                density,
                &theme,
                lang,
                dt,
                animate_bars,
            ),
            MetricKind::Memory => {
                self.render_memory_companion(&snapshot, &static_info, density, &theme, lang)
            }
            MetricKind::Gpu => self.render_gpu_companion(&snapshot, density, &theme, lang),
            MetricKind::Disk => self.render_disk_companion(&snapshot, density, &theme, lang),
            MetricKind::Network => {
                self.render_network_companion(&snapshot, &static_info, density, &theme, lang, cx)
            }
        };

        // Strict Frame-Paced / Native Display VSync Zero-Idle Budget
        if can_animate {
            if native_vsync {
                self.frame_pace_task = None;
                window.request_animation_frame();
            } else if let Some(fps) = target_fps {
                let frame_ms = (1000 / u64::from(fps.max(1))).clamp(16, 33);
                self.schedule_paced_frame(frame_ms, cx);
            } else if morph_in_progress {
                self.frame_pace_task = None;
                window.request_animation_frame();
            } else {
                self.frame_pace_task = None;
            }
        } else {
            self.frame_pace_task = None;
        }

        let compact_switcher = if !show_sidebar {
            Some(self.render_compact_channel_switcher(channel_items.clone(), &theme, cx))
        } else {
            None
        };

        let sidebar = floating_glass_sidebar(212.0, &theme).child(
            div()
                .id("perf-channel-sidebar-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(7.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(sidebar_section_title(
                            t(lang, "硬件遥测通道", "Hardware Channels"),
                            &theme,
                        ))
                        .children(
                            channel_items
                                .into_iter()
                                .enumerate()
                                .map(|(i, c)| self.render_sidebar_channel_card(i, c, &theme, cx)),
                        ),
                ),
        );

        let stage_inner: AnyElement = if is_desktop_dual {
            let right_w = (stage_vw * 0.37).clamp(360.0, 640.0);
            let mut right_companion = div()
                .id("perf-right-companion")
                .w(px(right_w))
                .flex_shrink_0()
                .h_full()
                .overflow_y_scroll()
                .bg(theme.surface_container)
                .border_1()
                .border_color(if theme.is_dark {
                    theme.border_subtle.opacity(0.62)
                } else {
                    theme.border_subtle
                })
                .rounded(px(SHAPE_LG))
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(div().pb(px(14.0)).child(companion_body));
            if !theme.is_dark {
                right_companion = right_companion.shadow_xs();
            }
            div()
                .size_full()
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .children(compact_switcher)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_row()
                        .gap(px(12.0))
                        .child(left_pane.flex_1().min_w_0().h_full())
                        .child(right_companion),
                )
                .into_any_element()
        } else {
            let mut stacked_companion = div()
                .bg(theme.surface_container)
                .border_1()
                .border_color(if theme.is_dark {
                    theme.border_subtle.opacity(0.62)
                } else {
                    theme.border_subtle
                })
                .rounded(px(SHAPE_LG))
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(companion_body);
            if !theme.is_dark {
                stacked_companion = stacked_companion.shadow_xs();
            }
            div()
                .id("perf-scroll")
                .size_full()
                .min_h_0()
                .overflow_y_scroll()
                .child(
                    div()
                        .w_full()
                        .p(px(14.0))
                        .pb(px(20.0))
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .children(compact_switcher)
                        .child(div().w_full().flex_shrink_0().child(left_pane))
                        .child(div().w_full().flex_shrink_0().child(stacked_companion)),
                )
                .into_any_element()
        };

        let stage = content_stage_sheet(&theme).child(subpage_transition(
            "perf-subpage",
            self.subpage_epoch,
            stage_inner,
        ));

        let sidebar_slot =
            animated_sidebar_slot("perf-sidebar", 212.0, show_sidebar, window, cx, sidebar);

        div()
            .size_full()
            .flex()
            .flex_row()
            .child(sidebar_slot)
            .child(stage)
            .into_any_element()
    }
}
