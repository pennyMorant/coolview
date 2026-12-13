use std::cmp::Ordering;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use coolview_app::AppLanguage;
use coolview_core::model::{CpuCoreMetric, HostStaticInfo, SystemSnapshot};
use coolview_view_logic::{
    MetricKind, ScrubInspection, TimeRange, build_metric_series, compact_cpu_model,
    compact_disk_model, compact_freq_ghz, compact_gpu_model, compact_memory_label,
    compact_nic_model, format_bps, format_bytes, format_freq_mhz, format_pct,
    scrub_history_at_ratio,
};
use gpui_kit::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, MouseMoveEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task, Window,
    assets::IconName, div, hsla, px,
};

use crate::i18n::t;
use crate::state::TelemetryEntity;
use crate::theme::{SHAPE_LG, SHAPE_MD, SHAPE_SM, ThemePalette, UiDensity, mono_font_family};
use crate::widgets::anim::{cubic_ease_out, exp_smooth, lerp_hsla, morph_series};
use crate::widgets::micro_bar::{full_width_bar, perceptual_throughput_ratio, tri_segment_bar};
use crate::widgets::mini_sparkline::mini_sparkline;
use crate::widgets::spline_chart::{
    ChartBoundsHandle, SplineChartConfig, new_chart_bounds_handle, pointer_x_to_ratio, spline_chart,
};

const MORPH_DURATION_MS: f32 = 180.0;
const MORPH_BUDGET_MS: f32 = 190.0;
const BAR_SETTLE_SECS: f32 = 0.240;
const BAR_TAU_SECS: f32 = 0.075;
const AUTOSCALE_TAU_SECS: f32 = 0.22;

struct LensCardData {
    metric: MetricKind,
    title: &'static str,
    model_sub: String,
    primary_value: String,
    top_right_badge: String,
    stroke: Hsla,
    fill: Hsla,
    spark_values: Vec<f32>,
    spark_max: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CpuMatrixMode {
    PhysicalCores,
    AllThreads,
}

/// Hardware Perspective ("硬件透视") — Horizontal Lens Deck + Asymmetric Dual-Canvas Cockpit.
pub struct PerformanceView {
    telemetry: TelemetryEntity,
    metric: MetricKind,
    range: TimeRange,
    cpu_matrix_mode: CpuMatrixMode,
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
    last_anim_frame: Instant,
    damped_bars: HashMap<String, f32>,
    last_snapshot_ts: u64,
    snapshot_changed_at: Option<Instant>,
    cached_series_key: Option<(u64, MetricKind, TimeRange)>,
    cached_raw_values: Vec<f32>,
    frame_pace_task: Option<Task<()>>,
}

impl PerformanceView {
    pub fn new(telemetry: TelemetryEntity) -> Self {
        Self {
            telemetry,
            metric: MetricKind::Cpu,
            range: TimeRange::Live60s,
            cpu_matrix_mode: CpuMatrixMode::PhysicalCores,
            hover_ratio: None,
            chart_bounds: new_chart_bounds_handle(),
            last_rendered_normalized: Vec::new(),
            last_rendered_colors: None,
            prev_normalized_series: Vec::new(),
            prev_colors: None,
            morph_started_at: None,
            smoothed_max_value: None,
            last_anim_frame: Instant::now(),
            damped_bars: HashMap::new(),
            last_snapshot_ts: 0,
            snapshot_changed_at: None,
            cached_series_key: None,
            cached_raw_values: Vec::new(),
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
            self.cached_series_key = None;
            self.damped_bars.clear();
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
            .px(px(8.0))
            .py(px(2.5))
            .rounded(px(SHAPE_SM))
            .bg(bg)
            .text_size(px(11.5))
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
            .px(px(8.0))
            .py(px(2.5))
            .rounded(px(SHAPE_SM))
            .bg(bg)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.5))
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .flex_shrink_0()
            .whitespace_nowrap()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .child(icon),
            )
            .child(label.into())
    }

    fn render_legend_dot_item(color: Hsla, text: String, theme: &ThemePalette) -> impl IntoElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(color))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child(text),
            )
    }

    fn render_kv_row(
        label: &'static str,
        value: String,
        value_color: Hsla,
        theme: &ThemePalette,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .text_size(px(12.5))
            .child(
                div()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.text_muted)
                    .flex_shrink_0()
                    .child(label),
            )
            .child(
                div()
                    .min_w_0()
                    .font_family(mono_font_family())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(value_color)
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
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .child(
                        div()
                            .min_w_0()
                            .text_color(theme.text_secondary)
                            .truncate()
                            .child(label.into()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family(mono_font_family())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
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

    fn render_kpi_block(
        label: &'static str,
        value: String,
        sub: String,
        value_color: Hsla,
        density: UiDensity,
        theme: &ThemePalette,
    ) -> AnyElement {
        let value_size = match density {
            UiDensity::Compact => 18.5,
            UiDensity::Standard => 19.5,
            UiDensity::Spacious => 21.0,
        };
        div()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .rounded(px(SHAPE_MD))
            .bg(theme.stage_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .hover(|s| s.bg(theme.surface_high).border_color(theme.border_strong))
            .p(px(density.card_pad()))
            .flex()
            .flex_col()
            .gap(px(3.5))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(label),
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
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(SharedString::from(sub)),
            )
            .into_any_element()
    }

    fn render_lens_card(
        &self,
        idx: usize,
        card: LensCardData,
        theme: &ThemePalette,
        density: UiDensity,
        fixed_height: Option<f32>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.metric == card.metric;
        let metric = card.metric;
        let is_wide = fixed_height.is_none();
        let (pad_x, pad_y) = if is_wide && density != UiDensity::Compact {
            (14.0, 9.0)
        } else {
            (12.0, 7.5)
        };
        let value_size = if is_wide {
            density.top_card_value_size()
        } else {
            17.0
        };
        let spark_h = if is_wide {
            density.top_spark_height()
        } else {
            24.0
        };

        let is_placeholder_badge = card.top_right_badge == "—";
        let mono_font = mono_font_family();

        let mut el = div()
            .id(("hw-lens-card", idx))
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .rounded(px(14.0))
            .bg(if active {
                theme.secondary_container
            } else {
                theme.surface_container
            })
            .border_1()
            .border_color(if active {
                hsla(card.stroke.h, card.stroke.s, card.stroke.l, 0.35)
            } else {
                theme.border_subtle
            })
            .px(px(pad_x))
            .py(px(pad_y))
            .cursor_pointer()
            .overflow_hidden()
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(if is_wide { 4.0 } else { 3.0 }))
            .hover(|s| {
                if active {
                    s.border_color(hsla(card.stroke.h, card.stroke.s, card.stroke.l, 0.55))
                } else {
                    s.bg(theme.surface_high).border_color(theme.border_strong)
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.telemetry
                    .update(cx, |s, cx| s.set_performance_metric(metric, cx));
                this.set_metric(metric, cx);
            }));

        el = match fixed_height {
            Some(h) => el.h(px(h)),
            None => el.h_full(),
        };

        el.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .min_w_0()
                        .children(active.then(|| {
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .flex_shrink_0()
                                .bg(card.stroke)
                        }))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if active {
                                    theme.on_secondary_container
                                } else {
                                    theme.text_secondary
                                })
                                .truncate()
                                .child(card.title),
                        ),
                )
                .child(
                    div()
                        .px(px(if is_placeholder_badge { 0.0 } else { 6.0 }))
                        .py(px(if is_placeholder_badge { 0.0 } else { 1.5 }))
                        .rounded_full()
                        .bg(if is_placeholder_badge {
                            hsla(0.0, 0.0, 0.0, 0.0)
                        } else {
                            card.fill
                        })
                        .font_family(mono_font)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if is_placeholder_badge {
                            theme.text_muted
                        } else {
                            card.stroke
                        })
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .child(SharedString::from(card.top_right_badge)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_baseline()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .font_family(mono_font)
                        .text_size(px(value_size))
                        .font_weight(FontWeight::BOLD)
                        .text_color(card.stroke)
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .child(SharedString::from(card.primary_value)),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(theme.text_muted)
                        .truncate()
                        .child(SharedString::from(card.model_sub)),
                ),
        )
        .child(mini_sparkline(
            card.spark_values,
            card.spark_max,
            card.stroke,
            card.fill,
            spark_h,
        ))
        .children(active.then(|| {
            div()
                .absolute()
                .left(px(14.0))
                .right(px(14.0))
                .bottom(px(0.0))
                .h(px(2.5))
                .rounded_t_full()
                .bg(card.stroke)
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

        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded_full()
            .bg(theme.surface_lowest)
            .border_1()
            .border_color(theme.border_subtle)
            .flex_shrink_0()
            .children(ranges.into_iter().enumerate().map(|(idx, (r, label))| {
                let active = active_range == r;
                div()
                    .id(("perf-range-pill", idx))
                    .px(px(10.0))
                    .py(px(4.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .cursor_pointer()
                    .font_family(mono_font_family())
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
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .text_color(if active {
                        theme.on_secondary_container
                    } else {
                        theme.text_secondary
                    })
                    .hover(|s| {
                        if active {
                            s.opacity(0.92)
                        } else {
                            s.bg(theme.surface_high).text_color(theme.text_primary)
                        }
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.range != r {
                            this.begin_morph();
                            this.range = r;
                            this.hover_ratio = None;
                            this.cached_series_key = None;
                            cx.notify();
                        }
                    }))
                    .child(label)
            }))
    }

    fn render_time_machine_popover(
        &self,
        inspection: &ScrubInspection,
        stroke_color: Hsla,
        theme: &ThemePalette,
        lang: AppLanguage,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .p(px(10.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.surface_high)
            .border_1()
            .border_color(theme.border_strong)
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
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(stroke_color)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(13.0))
                                            .child(IconName::Clock),
                                    )
                                    .child(t(
                                        lang,
                                        "时间机器回溯 · Top-3 进程",
                                        "Time-Machine Scrub · Top-3 Processes",
                                    )),
                            )
                            .child(
                                div()
                                    .font_family(mono_font_family())
                                    .text_size(px(11.5))
                                    .text_color(theme.text_muted)
                                    .child(if lang.is_zh() {
                                        format!(
                                            "{} ({}s 前)",
                                            inspection.formatted_value, inspection.seconds_ago
                                        )
                                    } else {
                                        format!(
                                            "{} ({}s ago)",
                                            inspection.formatted_value, inspection.seconds_ago
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("clear-scrub-btn")
                            .px(px(9.0))
                            .py(px(2.5))
                            .flex_shrink_0()
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme.surface_highest)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .whitespace_nowrap()
                            .hover(|s| {
                                s.bg(theme.row_hover)
                                    .border_color(theme.border_strong)
                                    .text_color(theme.text_primary)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.hover_ratio = None;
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
                            .child(t(lang, "退出回溯", "Exit Scrub")),
                    ),
            )
            .child(
                div().flex().flex_row().gap(px(8.0)).children(
                    inspection.top_processes.iter().take(3).enumerate().map(
                        |(rank, proc_digest)| {
                            let mono_font = mono_font_family();
                            div()
                                .flex_1()
                                .min_w_0()
                                .p(px(8.5))
                                .rounded(px(SHAPE_SM))
                                .bg(theme.stage_bg)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .hover(|s| {
                                    s.bg(theme.surface_container)
                                        .border_color(theme.border_strong)
                                })
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .min_w_0()
                                        .child(
                                            div()
                                                .w(px(18.0))
                                                .h(px(18.0))
                                                .rounded(px(4.0))
                                                .bg(theme.surface_high)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .font_family(mono_font)
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if rank == 0 {
                                                    stroke_color
                                                } else {
                                                    theme.text_muted
                                                })
                                                .flex_shrink_0()
                                                .child(format!("{}", rank + 1)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_primary)
                                                .truncate()
                                                .child(SharedString::from(
                                                    proc_digest.name.clone(),
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(
                                            div()
                                                .px(px(6.5))
                                                .py(px(1.5))
                                                .flex_shrink_0()
                                                .rounded(px(SHAPE_SM))
                                                .bg(theme.cpu_blue_fill)
                                                .font_family(mono_font)
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.cpu_blue)
                                                .whitespace_nowrap()
                                                .child(format!(
                                                    "CPU {}",
                                                    format_pct(proc_digest.cpu_pct)
                                                )),
                                        )
                                        .child(
                                            div()
                                                .px(px(6.5))
                                                .py(px(1.5))
                                                .flex_shrink_0()
                                                .rounded(px(SHAPE_SM))
                                                .bg(theme.mem_violet_fill)
                                                .font_family(mono_font)
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.mem_violet)
                                                .whitespace_nowrap()
                                                .child(format!(
                                                    "{} {}",
                                                    t(lang, "内存", "Mem"),
                                                    format_bytes(proc_digest.mem_private_bytes)
                                                )),
                                        ),
                                )
                        },
                    ),
                ),
            )
    }

    fn core_thermal_bg(usage_pct: f32, theme: &ThemePalette) -> Hsla {
        if usage_pct >= 90.0 {
            theme.err_container
        } else if usage_pct >= 75.0 {
            theme.warn_container
        } else if usage_pct >= 40.0 {
            hsla(
                theme.cpu_blue.h,
                theme.cpu_blue.s,
                theme.cpu_blue.l,
                if theme.is_dark { 0.22 } else { 0.16 },
            )
        } else if usage_pct >= 5.0 {
            hsla(
                theme.cpu_blue.h,
                theme.cpu_blue.s,
                theme.cpu_blue.l,
                if theme.is_dark { 0.10 } else { 0.08 },
            )
        } else {
            theme.stage_bg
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

        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .p(px(2.5))
            .rounded_full()
            .bg(theme.stage_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .flex_shrink_0()
            .children(modes.into_iter().enumerate().map(|(idx, (mode, label))| {
                let active = active_mode == mode;
                div()
                    .id(("cpu-matrix-mode-pill", idx))
                    .px(px(9.0))
                    .py(px(3.0))
                    .flex_shrink_0()
                    .rounded_full()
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
                    .bg(if active {
                        theme.secondary_container
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .text_color(if active {
                        theme.on_secondary_container
                    } else {
                        theme.text_secondary
                    })
                    .hover(|s| {
                        if active {
                            s.opacity(0.92)
                        } else {
                            s.bg(theme.surface_high).text_color(theme.text_primary)
                        }
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.cpu_matrix_mode != mode {
                            this.cpu_matrix_mode = mode;
                            cx.notify();
                        }
                    }))
                    .child(label)
            }))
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

    #[allow(clippy::too_many_arguments)]
    fn render_physical_core_card(
        &mut self,
        phys_index: usize,
        t0_index: usize,
        t0_usage: f32,
        t1: Option<(usize, f32)>,
        peak_freq_mhz: u32,
        theme: &ThemePalette,
        dt: f32,
        animate_bars: bool,
    ) -> AnyElement {
        let combined_pct = match t1 {
            Some((_, t1_usage)) => ((t0_usage + t1_usage) * 0.5).clamp(0.0, 100.0),
            None => t0_usage.clamp(0.0, 100.0),
        };
        let damped_t0 = self.damp_bar(
            &format!("cpu:core:{t0_index}"),
            t0_usage / 100.0,
            dt,
            animate_bars,
        );
        let bar_color_t0 = theme.core_load_color(t0_usage);
        let t1_bar_data = t1.map(|(t1_index, t1_usage)| {
            let damped_t1 = self.damp_bar(
                &format!("cpu:core:{t1_index}"),
                t1_usage / 100.0,
                dt,
                animate_bars,
            );
            (damped_t1, theme.core_load_color(t1_usage))
        });
        let cell_bg = Self::core_thermal_bg(combined_pct, theme);
        let cell_border = if combined_pct >= 75.0 {
            let hot = theme.core_load_color(combined_pct);
            hsla(hot.h, hot.s, hot.l, 0.35)
        } else {
            theme.border_subtle
        };
        let hover_bg = if combined_pct >= 75.0 {
            cell_bg
        } else {
            theme.surface_high
        };
        let hover_border = if combined_pct >= 75.0 {
            theme.core_load_color(combined_pct)
        } else {
            theme.border_strong
        };
        let usage_color = if combined_pct >= 75.0 {
            theme.core_load_color(combined_pct)
        } else {
            theme.text_primary
        };
        let mono_font = mono_font_family();

        let mut bars_col = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.5))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .child(
                        div()
                            .font_family(mono_font)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.text_muted)
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .child("T0"),
                    )
                    .child(div().flex_1().min_w_0().child(full_width_bar(
                        damped_t0,
                        bar_color_t0,
                        theme.surface_highest,
                        4.0,
                    ))),
            );

        if let Some((damped_t1, bar_color_t1)) = t1_bar_data {
            bars_col = bars_col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .child(
                        div()
                            .font_family(mono_font)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.text_muted)
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .child("T1"),
                    )
                    .child(div().flex_1().min_w_0().child(full_width_bar(
                        damped_t1,
                        bar_color_t1,
                        theme.surface_highest,
                        4.0,
                    ))),
            );
        }

        div()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .px(px(7.5))
            .py(px(6.0))
            .rounded(px(SHAPE_SM))
            .bg(cell_bg)
            .border_1()
            .border_color(cell_border)
            .hover(move |s| s.bg(hover_bg).border_color(hover_border))
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_baseline()
                    .justify_between()
                    .gap(px(3.0))
                    .min_w_0()
                    .child(
                        div()
                            .font_family(mono_font)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .child(format!("C{phys_index:02}")),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .font_family(mono_font)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.text_muted)
                            .truncate()
                            .child(compact_freq_ghz(peak_freq_mhz)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(5.0))
                    .min_w_0()
                    .child(
                        div()
                            .font_family(mono_font)
                            .text_size(px(13.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(usage_color)
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .child(format!("{combined_pct:.0}%")),
                    )
                    .child(bars_col),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_core_tile(
        &mut self,
        core_index: usize,
        usage_pct: f32,
        freq_mhz: u32,
        compact_matrix: bool,
        theme: &ThemePalette,
        dt: f32,
        animate_bars: bool,
    ) -> AnyElement {
        let key = format!("cpu:core:{core_index}");
        let damped = self.damp_bar(&key, usage_pct / 100.0, dt, animate_bars);
        let bar_color = theme.core_load_color(usage_pct);
        let cell_bg = Self::core_thermal_bg(usage_pct, theme);
        let cell_border = if usage_pct >= 75.0 {
            hsla(bar_color.h, bar_color.s, bar_color.l, 0.35)
        } else {
            theme.border_subtle
        };
        let hover_bg = if usage_pct >= 75.0 {
            cell_bg
        } else {
            theme.surface_high
        };
        let hover_border = if usage_pct >= 75.0 {
            bar_color
        } else {
            theme.border_strong
        };
        let mono_font = mono_font_family();

        div()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .px(px(7.5))
            .py(px(if compact_matrix { 5.0 } else { 6.0 }))
            .rounded(px(SHAPE_SM))
            .bg(cell_bg)
            .border_1()
            .border_color(cell_border)
            .hover(move |s| s.bg(hover_bg).border_color(hover_border))
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(3.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_baseline()
                    .justify_between()
                    .gap(px(3.0))
                    .min_w_0()
                    .child(
                        div()
                            .font_family(mono_font)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .child(format!("#{core_index:02}")),
                    )
                    .child(
                        div()
                            .font_family(mono_font)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .child(format!("{usage_pct:.0}%")),
                    ),
            )
            .children((!compact_matrix).then(|| {
                div()
                    .min_w_0()
                    .font_family(mono_font)
                    .text_size(px(11.0))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(compact_freq_ghz(freq_mhz))
            }))
            .child(full_width_bar(
                damped,
                bar_color,
                theme.surface_highest,
                if compact_matrix { 4.0 } else { 5.0 },
            ))
            .into_any_element()
    }

    /// Embedded CPU Core Thermal Matrix inside `#performance-spline-surface` (`osc_well`).
    #[allow(clippy::too_many_arguments)]
    fn render_embedded_cpu_matrix(
        &mut self,
        snapshot: &SystemSnapshot,
        static_info: &HostStaticInfo,
        vw: f32,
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
        let show_physical_cards = is_smt && self.cpu_matrix_mode == CpuMatrixMode::PhysicalCores;

        let mut left_header = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child(t(lang, "核心热力矩阵", "Core Thermal Matrix")),
            )
            .child(Self::render_chip(
                format!("{physical_cores}C / {logical_cores}T"),
                theme.on_primary_container,
                theme.primary_container,
            ));

        if static_info.cpu_ccd_labels.len() >= 2 {
            for (ccd_idx, ccd_label) in static_info.cpu_ccd_labels.iter().enumerate() {
                let (fg, bg) = if ccd_idx == 0 {
                    (theme.cpu_blue, theme.cpu_blue_fill)
                } else {
                    (theme.text_secondary, theme.surface_high)
                };
                left_header = left_header.child(Self::render_chip(ccd_label.clone(), fg, bg));
            }
        }

        let header = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(left_header)
            .children(is_smt.then(|| self.render_cpu_mode_toggle(theme, lang, cx)));

        let base_cols: usize = if vw >= 1220.0 { 8 } else { 4 };
        let mut grid = div().flex().flex_col().gap(px(5.0));

        if show_physical_cards {
            let entries: Vec<(usize, Vec<usize>)> = if !static_info.cpu_physical_core_map.is_empty()
            {
                static_info
                    .cpu_physical_core_map
                    .iter()
                    .map(|m| (m.core_index, m.threads.clone()))
                    .collect()
            } else {
                (0..physical_cores)
                    .map(|i| {
                        let threads = if core_count == physical_cores * 2 {
                            vec![i, i + physical_cores]
                        } else {
                            vec![i]
                        };
                        (i, threads)
                    })
                    .collect()
            };

            let cols = base_cols.min(entries.len().max(1));
            for chunk in entries.chunks(cols) {
                let mut row = div().flex().flex_row().gap(px(5.0));
                for (phys_idx, threads) in chunk {
                    let t0_tid = threads.first().copied().unwrap_or(*phys_idx);
                    let t0_metric = Self::find_core_metric(cores, t0_tid);
                    let t0_usage = t0_metric.map(|c| c.usage_pct).unwrap_or(0.0);
                    let mut peak_freq = t0_metric.map(|c| c.freq_mhz).unwrap_or(0);

                    let t1_data = threads.get(1).copied().and_then(|t1_tid| {
                        let m = Self::find_core_metric(cores, t1_tid)?;
                        peak_freq = peak_freq.max(m.freq_mhz);
                        Some((m.index, m.usage_pct))
                    });

                    row = row.child(self.render_physical_core_card(
                        *phys_idx,
                        t0_metric.map(|c| c.index).unwrap_or(t0_tid),
                        t0_usage,
                        t1_data,
                        peak_freq,
                        theme,
                        dt,
                        animate_bars,
                    ));
                }
                let pad = cols.saturating_sub(chunk.len());
                for _ in 0..pad {
                    row = row.child(div().flex_1().min_w(px(0.0)));
                }
                grid = grid.child(row);
            }
        } else {
            let cols = base_cols.min(core_count.max(1));
            for chunk in cores.chunks(cols) {
                let mut row = div().flex().flex_row().gap(px(5.0));
                for core in chunk {
                    row = row.child(self.render_core_tile(
                        core.index,
                        core.usage_pct,
                        core.freq_mhz,
                        true,
                        theme,
                        dt,
                        animate_bars,
                    ));
                }
                let pad = cols.saturating_sub(chunk.len());
                for _ in 0..pad {
                    row = row.child(div().flex_1().min_w(px(0.0)));
                }
                grid = grid.child(row);
            }
        }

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
            .child(grid)
            .into_any_element()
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

        // Compute per-CCD average load if multi-CCD topology is present
        let mut ccd_loads: Vec<(String, f32)> = Vec::new();
        if !static_info.cpu_physical_core_map.is_empty() {
            let max_ccd = static_info
                .cpu_physical_core_map
                .iter()
                .map(|m| m.ccd_index)
                .max()
                .unwrap_or(0);
            let ccd_count = (max_ccd + 1).max(static_info.cpu_ccd_labels.len());
            if ccd_count >= 2 {
                for ccd_idx in 0..ccd_count {
                    let mut sum = 0.0_f32;
                    let mut count = 0usize;
                    for core_map in static_info
                        .cpu_physical_core_map
                        .iter()
                        .filter(|m| m.ccd_index == ccd_idx)
                    {
                        for &tid in &core_map.threads {
                            if let Some(c) = Self::find_core_metric(&snapshot.cpu.cores, tid) {
                                sum += c.usage_pct;
                                count += 1;
                            }
                        }
                    }
                    if count > 0 {
                        let label = static_info
                            .cpu_ccd_labels
                            .get(ccd_idx)
                            .cloned()
                            .unwrap_or_else(|| format!("CCD {ccd_idx}"));
                        ccd_loads.push((label, (sum / count as f32).clamp(0.0, 100.0)));
                    }
                }
            }
        } else if static_info.cpu_ccd_labels.len() >= 2 && !snapshot.cpu.cores.is_empty() {
            let ccd_count = static_info.cpu_ccd_labels.len();
            let chunk_size = snapshot.cpu.cores.len().div_ceil(ccd_count);
            for (ccd_idx, label) in static_info.cpu_ccd_labels.iter().enumerate() {
                let start = ccd_idx * chunk_size;
                let end = (start + chunk_size).min(snapshot.cpu.cores.len());
                if start < end {
                    let slice = &snapshot.cpu.cores[start..end];
                    let avg = slice.iter().map(|c| c.usage_pct).sum::<f32>() / slice.len() as f32;
                    ccd_loads.push((label.clone(), avg.clamp(0.0, 100.0)));
                }
            }
        }

        // Card 1 — Processor Hardware Dossier & CCD Load Comparison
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
            ))
            .child(Self::render_kv_row(
                t(lang, "系统进程 / 线程", "Processes / Threads"),
                format!("{} / {total_threads}", snapshot.processes.len()),
                theme.text_primary,
                theme,
            ));

        if ccd_loads.len() >= 2 {
            let mut ccd_section = div()
                .pt(px(6.0))
                .border_t_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_col()
                .gap(px(6.0));
            for (ccd_idx, (label, avg_pct)) in ccd_loads.into_iter().enumerate() {
                let ratio = self.damp_bar(
                    &format!("cpu:ccd:{ccd_idx}"),
                    avg_pct / 100.0,
                    dt,
                    animate_bars,
                );
                let bar_color = if ccd_idx == 0 {
                    theme.cpu_blue
                } else {
                    theme.net_cyan
                };
                ccd_section = ccd_section.child(Self::render_labeled_bar_row(
                    label,
                    format_pct(avg_pct),
                    ratio,
                    bar_color,
                    density,
                    theme,
                ));
            }
            dossier_card = dossier_card.child(ccd_section);
        }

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
                            .gap(px(10.0))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .font_family(mono_font)
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.cpu_blue)
                                    .child(format_pct(p.cpu_pct)),
                            )
                            .child(
                                div()
                                    .w(px(66.0))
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
                        theme.on_primary_container,
                        theme.primary_container,
                    )),
            )
            .child(dossier_card)
            .child(pressure_card)
            .child(top_list)
            .into_any_element()
    }

    /// Right Companion Pane — Memory: Visual Composition Map + Physical DIMM Slots + Top-8 Consumers.
    #[allow(clippy::too_many_arguments)]
    fn render_memory_companion(
        &mut self,
        snapshot: &SystemSnapshot,
        static_info: &HostStaticInfo,
        density: UiDensity,
        theme: &ThemePalette,
        lang: AppLanguage,
        dt: f32,
        animate_bars: bool,
    ) -> AnyElement {
        let mem = &snapshot.memory;
        let total_f = mem.total_bytes.max(1) as f32;
        let cache_buf = mem.cached_bytes.saturating_add(mem.buffers_bytes);
        let zram_used = mem
            .zram
            .as_ref()
            .map(|z| z.mem_used_total_bytes)
            .unwrap_or(0);

        let used_r = self.damp_bar(
            "mem:used",
            (mem.used_bytes as f32 / total_f).clamp(0.0, 1.0),
            dt,
            animate_bars,
        );
        let cache_r = self.damp_bar(
            "mem:cache",
            (cache_buf as f32 / total_f).clamp(0.0, (1.0 - used_r).max(0.0)),
            dt,
            animate_bars,
        );
        let zram_r = self.damp_bar(
            "mem:zram",
            (zram_used as f32 / total_f).clamp(0.0, (1.0 - used_r - cache_r).max(0.0)),
            dt,
            animate_bars,
        );

        let (psi_label, psi_fg, psi_bg) = theme.psi_health(snapshot.psi.mem_some_avg10, lang);

        let zram_str = mem
            .zram
            .as_ref()
            .filter(|z| z.orig_data_bytes > 0 || z.mem_used_total_bytes > 0)
            .map(|z| {
                format!(
                    "{} → {} ({:.2}x)",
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
                                    .rounded_full()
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
                                            .rounded_full()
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
            .child(
                div()
                    .p(px(density.card_pad()))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.stage_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(tri_segment_bar(
                        used_r,
                        cache_r,
                        zram_r,
                        theme.mem_violet,
                        theme.cpu_blue,
                        theme.zram_teal,
                        theme.surface_highest,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(px(10.0))
                            .child(Self::render_legend_dot_item(
                                theme.mem_violet,
                                if lang.is_zh() {
                                    format!("应用已用 {}", format_bytes(mem.used_bytes))
                                } else {
                                    format!("App Used {}", format_bytes(mem.used_bytes))
                                },
                                theme,
                            ))
                            .child(Self::render_legend_dot_item(
                                theme.cpu_blue,
                                if lang.is_zh() {
                                    format!("缓存 {}", format_bytes(cache_buf))
                                } else {
                                    format!("Cache {}", format_bytes(cache_buf))
                                },
                                theme,
                            ))
                            .child(Self::render_legend_dot_item(
                                theme.zram_teal,
                                format!("ZRAM {}", format_bytes(zram_used)),
                                theme,
                            )),
                    )
                    .child(Self::render_kv_row(
                        "Page Cache / Buffers",
                        format!(
                            "{} / {}",
                            format_bytes(mem.cached_bytes),
                            format_bytes(mem.buffers_bytes)
                        ),
                        theme.text_secondary,
                        theme,
                    ))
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
                    )),
            )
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
                                    .gap(px(8.0))
                                    .flex_shrink_0()
                                    .child(
                                        div()
                                            .font_family(mono_font)
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.mem_violet)
                                            .child(format_bytes(p.mem_private_bytes)),
                                    )
                                    .child(
                                        div()
                                            .w(px(86.0))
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

    /// Right Companion Pane — GPU: Per-GPU VRAM/Temp/Power + DRM fdinfo Top-8 Consumers.
    #[allow(clippy::too_many_arguments)]
    fn render_gpu_companion(
        &mut self,
        snapshot: &SystemSnapshot,
        density: UiDensity,
        theme: &ThemePalette,
        lang: AppLanguage,
        dt: f32,
        animate_bars: bool,
    ) -> AnyElement {
        let sys_mem_total = snapshot.memory.total_bytes.max(1) as f32;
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
                let busy_r = self.damp_bar(
                    &format!("gpu:{}:busy", gpu.id),
                    gpu.busy_pct / 100.0,
                    dt,
                    animate_bars,
                );
                let (vram_label, vram_target) = if gpu.vram_total_bytes > 0 {
                    let ratio =
                        (gpu.vram_used_bytes as f32 / gpu.vram_total_bytes as f32).clamp(0.0, 1.0);
                    (
                        format!(
                            "{} / {}",
                            format_bytes(gpu.vram_used_bytes),
                            format_bytes(gpu.vram_total_bytes)
                        ),
                        ratio,
                    )
                } else {
                    (
                        if lang.is_zh() {
                            format!("{} (共享显存)", format_bytes(gpu.vram_used_bytes))
                        } else {
                            format!("{} (Shared)", format_bytes(gpu.vram_used_bytes))
                        },
                        (gpu.vram_used_bytes as f32 / sys_mem_total).clamp(0.0, 1.0),
                    )
                };
                let vram_r = self.damp_bar(
                    &format!("gpu:{}:vram", gpu.id),
                    vram_target,
                    dt,
                    animate_bars,
                );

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
                if let Some(temp) = gpu.temp_celsius {
                    badges = badges.child(Self::render_chip(
                        format!("{temp:.0}°C"),
                        theme.text_secondary,
                        theme.surface_high,
                    ));
                }
                if let Some(watts) = gpu.power_watts {
                    badges = badges.child(Self::render_chip(
                        format!("{watts:.1}W"),
                        theme.disk_amber,
                        theme.warn_container,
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
                        .child(badges)
                        .child(Self::render_labeled_bar_row(
                            t(lang, "GFX 核心负载", "GFX Core Load"),
                            format_pct(gpu.busy_pct),
                            busy_r,
                            theme.gpu_emerald,
                            density,
                            theme,
                        ))
                        .child(Self::render_labeled_bar_row(
                            t(lang, "显存分配 (VRAM)", "VRAM Allocation"),
                            vram_label,
                            vram_r,
                            theme.net_cyan,
                            density,
                            theme,
                        )),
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
                                    .gap(px(8.0))
                                    .flex_shrink_0()
                                    .child(
                                        div()
                                            .font_family(mono_font)
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.gpu_emerald)
                                            .child(format_pct(p.gpu_pct)),
                                    )
                                    .child(
                                        div()
                                            .w(px(66.0))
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
    #[allow(clippy::too_many_arguments)]
    fn render_disk_companion(
        &mut self,
        snapshot: &SystemSnapshot,
        density: UiDensity,
        theme: &ThemePalette,
        lang: AppLanguage,
        dt: f32,
        animate_bars: bool,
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

        let live_peak = snapshot
            .disks
            .iter()
            .map(|d| d.read_bps.max(d.write_bps))
            .max()
            .unwrap_or(0) as f32;
        let live_scale = live_peak.max(512.0 * 1024.0);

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
                let read_r = self.damp_bar(
                    &format!("disk:{}:r", disk.name),
                    perceptual_throughput_ratio(disk.read_bps, live_scale),
                    dt,
                    animate_bars,
                );
                let write_r = self.damp_bar(
                    &format!("disk:{}:w", disk.name),
                    perceptual_throughput_ratio(disk.write_bps, live_scale),
                    dt,
                    animate_bars,
                );
                let busy_r = self.damp_bar(
                    &format!("disk:{}:busy", disk.name),
                    disk.busy_pct / 100.0,
                    dt,
                    animate_bars,
                );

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
                        theme.on_primary_container,
                        theme.primary_container,
                    ));
                } else if !disk.kind.is_empty() {
                    pills = pills.child(Self::render_chip(
                        disk.kind.clone(),
                        theme.on_primary_container,
                        theme.primary_container,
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
                    .child(Self::render_labeled_bar_row(
                        t(lang, "读取 Read", "Read"),
                        format_bps(disk.read_bps),
                        read_r,
                        theme.net_cyan,
                        density,
                        theme,
                    ))
                    .child(Self::render_labeled_bar_row(
                        t(lang, "写入 Write", "Write"),
                        format_bps(disk.write_bps),
                        write_r,
                        theme.cpu_blue,
                        density,
                        theme,
                    ))
                    .child(Self::render_labeled_bar_row(
                        t(lang, "繁忙度 Busy", "Busy"),
                        format_pct(disk.busy_pct),
                        busy_r,
                        theme.disk_amber,
                        density,
                        theme,
                    ))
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
                    "Top-6 Active Disk I/O Processes",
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
                                .gap(px(8.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .font_family(mono_font)
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.net_cyan)
                                        .child(format!("R {}", format_bps(p.disk_read_bps))),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font)
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(theme.disk_amber)
                                        .child(format!("W {}", format_bps(p.disk_write_bps))),
                                ),
                        )
                }));
        }

        root.child(proc_section).into_any_element()
    }

    /// Right Companion Pane — Network: Physical NIC cards + active throughput summary.
    #[allow(clippy::too_many_arguments)]
    fn render_network_companion(
        &mut self,
        snapshot: &SystemSnapshot,
        density: UiDensity,
        theme: &ThemePalette,
        lang: AppLanguage,
        dt: f32,
        animate_bars: bool,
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
                    theme.on_primary_container,
                    theme.primary_container,
                )),
        );

        let live_peak = snapshot
            .networks
            .iter()
            .map(|n| n.rx_bps.max(n.tx_bps))
            .max()
            .unwrap_or(0) as f32;
        let live_scale = live_peak.max(128.0 * 1024.0);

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
            for net in ordered_nics {
                let rx_r = self.damp_bar(
                    &format!("net:{}:rx", net.interface),
                    perceptual_throughput_ratio(net.rx_bps, live_scale),
                    dt,
                    animate_bars,
                );
                let tx_r = self.damp_bar(
                    &format!("net:{}:tx", net.interface),
                    perceptual_throughput_ratio(net.tx_bps, live_scale),
                    dt,
                    animate_bars,
                );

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
                            theme.on_primary_container
                        },
                        if net.is_virtual {
                            theme.surface_high
                        } else {
                            theme.primary_container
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
                pills = pills.child(Self::render_chip(state_label, state_fg, state_bg));

                let primary_title = net
                    .model
                    .as_deref()
                    .filter(|m| !m.trim().is_empty())
                    .unwrap_or(&net.interface)
                    .to_string();
                let show_sub_iface = net.model.as_deref().is_some_and(|m| !m.trim().is_empty());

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
                        .child(pills)
                        .child(Self::render_labeled_bar_row(
                            t(lang, "下行 RX", "Download RX"),
                            format_bps(net.rx_bps),
                            rx_r,
                            theme.net_cyan,
                            density,
                            theme,
                        ))
                        .child(Self::render_labeled_bar_row(
                            t(lang, "上行 TX", "Upload TX"),
                            format_bps(net.tx_bps),
                            tx_r,
                            theme.cpu_blue,
                            density,
                            theme,
                        )),
                );
            }
        }

        let summary_box = div()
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
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_secondary)
                    .child(t(lang, "实时网络汇总", "Live Network Summary")),
            )
            .child(Self::render_kv_row(
                t(lang, "聚合下行 RX", "Aggregate RX"),
                format_bps(snapshot.total_net_rx_bps()),
                theme.net_cyan,
                theme,
            ))
            .child(Self::render_kv_row(
                t(lang, "聚合上行 TX", "Aggregate TX"),
                format_bps(snapshot.total_net_tx_bps()),
                theme.cpu_blue,
                theme,
            ))
            .child(Self::render_kv_row(
                t(lang, "在线 / 总接口", "Up / Total NICs"),
                format!("{up_count} / {}", snapshot.networks.len()),
                theme.status_healthy,
                theme,
            ));

        root.child(summary_box).into_any_element()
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
        let density = UiDensity::from_viewport(vw);
        let is_desktop_dual = vw >= 1180.0 && vh >= 620.0;
        let is_wide_lens = vw >= 1100.0;
        let stack_kpis = vw < 720.0;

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

        let (
            theme,
            lang,
            snapshot,
            static_info,
            is_frozen,
            native_vsync,
            target_fps,
            subframe_phase,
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
            let snapshot = state.latest.clone();
            let static_info = state.hub.static_info().clone();
            let is_frozen = state.effective_frozen();
            let native_vsync = state.chart_uses_native_vsync(window_active);
            let target_fps = state.chart_target_fps(window_active);
            let subframe_phase = state.subframe_phase();
            let now_ms = snapshot.timestamp_ms;
            let series_key = (now_ms, self.metric, self.range);
            if self.cached_series_key != Some(series_key) {
                let series =
                    build_metric_series(&state.history_cache, self.metric, self.range, now_ms);
                self.cached_raw_values = series.iter().map(|s| s.raw_value).collect();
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
                snapshot,
                static_info,
                is_frozen,
                native_vsync,
                target_fps,
                subframe_phase,
                scrub_inspection,
                cpu_spark,
                mem_spark,
                gpu_spark,
                disk_spark,
                net_spark,
            )
        };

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
        let target_max_value = match self.metric {
            MetricKind::Cpu | MetricKind::Memory | MetricKind::Gpu => 100.0,
            MetricKind::Disk | MetricKind::Network => {
                raw_values
                    .iter()
                    .copied()
                    .fold(1024.0_f32 * 1024.0, f32::max)
                    * 1.15
            }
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

        let denom = max_value.max(1.0);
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

        let lens_items = vec![
            LensCardData {
                metric: MetricKind::Cpu,
                title: t(lang, "处理器", "CPU"),
                model_sub: compact_cpu_model(&static_info.cpu_model),
                primary_value: format_pct(snapshot.cpu.total_pct),
                top_right_badge: snapshot
                    .cpu
                    .temp_celsius
                    .map(|t| format!("{t:.0}°C"))
                    .unwrap_or_else(|| "—".to_string()),
                stroke: theme.cpu_blue,
                fill: theme.cpu_blue_fill,
                spark_values: cpu_spark,
                spark_max: cpu_spark_max,
            },
            LensCardData {
                metric: MetricKind::Memory,
                title: t(lang, "物理内存", "Memory"),
                model_sub: compact_memory_label(static_info.memory_spec.as_deref()),
                primary_value: format_bytes(snapshot.memory.used_bytes),
                top_right_badge: format!("{mem_pct:.0}%"),
                stroke: theme.mem_violet,
                fill: theme.mem_violet_fill,
                spark_values: mem_spark,
                spark_max: 100.0,
            },
            LensCardData {
                metric: MetricKind::Gpu,
                title: t(lang, "独立显卡", "GPU"),
                model_sub: primary_gpu
                    .map(|g| compact_gpu_model(&g.name))
                    .unwrap_or_else(|| t(lang, "无活跃 GPU", "No active GPU").to_string()),
                primary_value: primary_gpu
                    .map(|g| format_pct(g.busy_pct))
                    .unwrap_or_else(|| "N/A".to_string()),
                top_right_badge: primary_gpu
                    .and_then(|g| g.temp_celsius)
                    .map(|t| format!("{t:.0}°C"))
                    .unwrap_or_else(|| "—".to_string()),
                stroke: theme.gpu_emerald,
                fill: theme.gpu_emerald_fill,
                spark_values: gpu_spark,
                spark_max: gpu_spark_max,
            },
            LensCardData {
                metric: MetricKind::Disk,
                title: t(lang, "存储设备", "Storage"),
                model_sub: primary_disk
                    .map(|d| compact_disk_model(&d.model, &d.name))
                    .unwrap_or_else(|| t(lang, "块设备", "Block Device").to_string()),
                primary_value: format_bps(snapshot.total_disk_bps()),
                top_right_badge: snapshot
                    .disks
                    .iter()
                    .find_map(|d| d.temp_celsius)
                    .map(|t| format!("{t:.0}°C"))
                    .unwrap_or_else(|| "—".to_string()),
                stroke: theme.disk_amber,
                fill: theme.disk_amber_fill,
                spark_values: disk_spark_lifted,
                spark_max: disk_spark_max,
            },
            LensCardData {
                metric: MetricKind::Network,
                title: t(lang, "网络接口", "Network"),
                model_sub: primary_nic
                    .map(|n| compact_nic_model(n.model.as_deref(), &n.interface))
                    .unwrap_or_else(|| t(lang, "网卡", "NIC").to_string()),
                primary_value: format_bps(
                    snapshot
                        .total_net_rx_bps()
                        .saturating_add(snapshot.total_net_tx_bps()),
                ),
                top_right_badge: primary_nic
                    .and_then(|n| n.link_speed_mbps)
                    .filter(|&m| m > 0)
                    .map(Self::format_compact_link_speed)
                    .unwrap_or_else(|| "—".to_string()),
                stroke: theme.net_cyan,
                fill: theme.net_cyan_fill,
                spark_values: net_spark_lifted,
                spark_max: net_spark_max,
            },
        ];

        let lens_deck = if is_wide_lens {
            div()
                .h(px(density.top_card_height()))
                .flex_shrink_0()
                .flex()
                .flex_row()
                .gap(px(density.section_gap()))
                .children(
                    lens_items
                        .into_iter()
                        .enumerate()
                        .map(|(i, c)| self.render_lens_card(i, c, &theme, density, None, cx)),
                )
                .into_any_element()
        } else {
            let stack_gap = density.section_gap();
            let mut iter = lens_items.into_iter().enumerate();
            let row1: Vec<AnyElement> = iter
                .by_ref()
                .take(3)
                .map(|(i, c)| self.render_lens_card(i, c, &theme, density, Some(84.0), cx))
                .collect();
            let row2: Vec<AnyElement> = iter
                .map(|(i, c)| self.render_lens_card(i, c, &theme, density, Some(84.0), cx))
                .collect();
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(stack_gap))
                .child(div().flex().flex_row().gap(px(stack_gap)).children(row1))
                .child(div().flex().flex_row().gap(px(stack_gap)).children(row2))
                .into_any_element()
        };

        // Left Pane Header Title & 4 Sculpted KPI Blocks per Metric
        let (pane_title, pane_subtitle, kpi_blocks): (String, String, Vec<AnyElement>) = match self
            .metric
        {
            MetricKind::Cpu => {
                let peak_freq = snapshot
                    .cpu
                    .cores
                    .iter()
                    .map(|c| c.freq_mhz)
                    .max()
                    .unwrap_or(snapshot.cpu.avg_freq_mhz);
                let temp_val = snapshot
                    .cpu
                    .temp_celsius
                    .map(|t| format!("{t:.1} °C"))
                    .unwrap_or_else(|| "—".to_string());
                let power_sub = snapshot
                    .cpu
                    .power_watts
                    .map(|w| {
                        if lang.is_zh() {
                            format!("{w:.1} W 封装功耗")
                        } else {
                            format!("{w:.1} W Package")
                        }
                    })
                    .unwrap_or_else(|| format!("IOWait {}", format_pct(snapshot.cpu.iowait_pct)));
                let l3_sub = static_info
                    .cpu_l3_cache_bytes
                    .filter(|&b| b > 0)
                    .map(|b| {
                        if lang.is_zh() {
                            format!("L3 {} 缓存", format_bytes(b))
                        } else {
                            format!("L3 {} Cache", format_bytes(b))
                        }
                    })
                    .unwrap_or_else(|| {
                        format!(
                            "5m {:.2} · 15m {:.2}",
                            snapshot.cpu.load_avg[1], snapshot.cpu.load_avg[2]
                        )
                    });
                (
                    format!(
                        "{} ({}C/{}T)",
                        static_info.cpu_model,
                        static_info.physical_cores,
                        static_info.logical_cores
                    ),
                    t(
                        lang,
                        "原地时间机器：悬停波形任意位置即可回溯历史尖峰进程",
                        "In-Place Time Machine: hover anywhere on the chart to inspect historical spike processes",
                    )
                    .to_string(),
                    vec![
                        Self::render_kpi_block(
                            t(lang, "总利用率", "Total Usage"),
                            format_pct(snapshot.cpu.total_pct),
                            format!(
                                "Usr {:.1}% · Sys {:.1}%",
                                snapshot.cpu.user_pct, snapshot.cpu.system_pct
                            ),
                            theme.cpu_blue,
                            density,
                            &theme,
                        ),
                        Self::render_kpi_block(
                            t(lang, "实时均频 / 峰值", "Avg / Peak Clock"),
                            format_freq_mhz(snapshot.cpu.avg_freq_mhz),
                            if lang.is_zh() {
                                format!("峰值 {}", format_freq_mhz(peak_freq))
                            } else {
                                format!("Peak {}", format_freq_mhz(peak_freq))
                            },
                            theme.text_primary,
                            density,
                            &theme,
                        ),
                        Self::render_kpi_block(
                            t(lang, "封装温度 / 功耗", "Package Temp / Power"),
                            temp_val,
                            power_sub,
                            theme.disk_amber,
                            density,
                            &theme,
                        ),
                        Self::render_kpi_block(
                            t(lang, "系统负载 / L3", "Load Avg / L3"),
                            format!("{:.2}", snapshot.cpu.load_avg[0]),
                            l3_sub,
                            theme.text_primary,
                            density,
                            &theme,
                        ),
                    ],
                )
            }
            MetricKind::Memory => {
                let mem = &snapshot.memory;
                let cache_buf = mem.cached_bytes.saturating_add(mem.buffers_bytes);
                let spec = static_info
                    .memory_spec
                    .as_deref()
                    .map(|s| format!(" · {s}"))
                    .unwrap_or_default();
                let (zram_val, zram_sub) = if let Some(z) = mem
                    .zram
                    .as_ref()
                    .filter(|z| z.orig_data_bytes > 0 || z.mem_used_total_bytes > 0)
                {
                    let saved = z.orig_data_bytes.saturating_sub(z.mem_used_total_bytes);
                    (
                        format!("{:.2}x", z.compression_ratio()),
                        if lang.is_zh() {
                            format!("ZRAM 净省 {}", format_bytes(saved))
                        } else {
                            format!("ZRAM Saved {}", format_bytes(saved))
                        },
                    )
                } else if mem.swap_total_bytes > 0 {
                    (
                        format_bytes(mem.swap_used_bytes),
                        if lang.is_zh() {
                            format!("Swap 总计 {}", format_bytes(mem.swap_total_bytes))
                        } else {
                            format!("Swap Total {}", format_bytes(mem.swap_total_bytes))
                        },
                    )
                } else {
                    (
                        t(lang, "未启用", "Disabled").to_string(),
                        t(lang, "无活跃 ZRAM / Swap", "No active ZRAM / Swap").to_string(),
                    )
                };
                (
                    if lang.is_zh() {
                        format!(
                            "{} 物理内存与 ZRAM 压缩流{spec}",
                            format_bytes(mem.total_bytes)
                        )
                    } else {
                        format!(
                            "{} Physical Memory & ZRAM Stream{spec}",
                            format_bytes(mem.total_bytes)
                        )
                    },
                    t(
                        lang,
                        "原地时间机器：悬停波形回溯历史内存占用尖峰",
                        "In-Place Time Machine: hover chart to inspect historical memory spikes",
                    )
                    .to_string(),
                    vec![
                        Self::render_kpi_block(
                            t(lang, "已用 / 总容量", "Used / Total"),
                            format_bytes(mem.used_bytes),
                            if lang.is_zh() {
                                format!("总计 {} ({mem_pct:.1}%)", format_bytes(mem.total_bytes))
                            } else {
                                format!("Total {} ({mem_pct:.1}%)", format_bytes(mem.total_bytes))
                            },
                            theme.mem_violet,
                            density,
                            &theme,
                        ),
                        Self::render_kpi_block(
                            t(lang, "立即可用", "Available"),
                            format_bytes(mem.available_bytes),
                            t(lang, "含可回收页缓存", "Includes reclaimable cache").to_string(),
                            theme.status_healthy,
                            density,
                            &theme,
                        ),
                        Self::render_kpi_block(
                            t(lang, "页缓存 + 缓冲", "Cache + Buffers"),
                            format_bytes(cache_buf),
                            format!(
                                "Cache {} · Buf {}",
                                format_bytes(mem.cached_bytes),
                                format_bytes(mem.buffers_bytes)
                            ),
                            theme.cpu_blue,
                            density,
                            &theme,
                        ),
                        Self::render_kpi_block(
                            "ZRAM / Swap",
                            zram_val,
                            zram_sub,
                            theme.zram_teal,
                            density,
                            &theme,
                        ),
                    ],
                )
            }
            MetricKind::Gpu => {
                if let Some(gpu) = primary_gpu {
                    let vram_sub = if gpu.vram_total_bytes > 0 {
                        if lang.is_zh() {
                            format!("总显存 {}", format_bytes(gpu.vram_total_bytes))
                        } else {
                            format!("Total VRAM {}", format_bytes(gpu.vram_total_bytes))
                        }
                    } else {
                        t(lang, "统一共享显存", "Unified Shared Memory").to_string()
                    };
                    (
                        if lang.is_zh() {
                            format!("{} · GFX 引擎与显存", gpu.name)
                        } else {
                            format!("{} · GFX Engine & VRAM", gpu.name)
                        },
                        if lang.is_zh() {
                            format!(
                                "{} ({}) · 悬停波形回溯历史 GPU 负载",
                                gpu.vendor, gpu.driver
                            )
                        } else {
                            format!(
                                "{} ({}) · Hover chart to inspect historical GPU load",
                                gpu.vendor, gpu.driver
                            )
                        },
                        vec![
                            Self::render_kpi_block(
                                t(lang, "GFX 利用率", "GFX Usage"),
                                format_pct(gpu.busy_pct),
                                format!("{} · {}", gpu.vendor, gpu.driver),
                                theme.gpu_emerald,
                                density,
                                &theme,
                            ),
                            Self::render_kpi_block(
                                t(lang, "VRAM 已用", "VRAM Used"),
                                format_bytes(gpu.vram_used_bytes),
                                vram_sub,
                                theme.net_cyan,
                                density,
                                &theme,
                            ),
                            Self::render_kpi_block(
                                t(lang, "核心温度", "Core Temp"),
                                gpu.temp_celsius
                                    .map(|t| format!("{t:.0} °C"))
                                    .unwrap_or_else(|| "—".to_string()),
                                if lang.is_zh() {
                                    format!("共 {} 块 GPU", snapshot.gpus.len())
                                } else {
                                    format!("{} GPU(s) Total", snapshot.gpus.len())
                                },
                                theme.text_primary,
                                density,
                                &theme,
                            ),
                            Self::render_kpi_block(
                                t(lang, "实时功耗", "Live Power"),
                                gpu.power_watts
                                    .map(|w| format!("{w:.1} W"))
                                    .unwrap_or_else(|| "—".to_string()),
                                t(lang, "DRM / hwmon 遥测", "DRM / hwmon telemetry").to_string(),
                                theme.disk_amber,
                                density,
                                &theme,
                            ),
                        ],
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
                        vec![
                            Self::render_kpi_block(
                                t(lang, "GFX 利用率", "GFX Usage"),
                                "N/A".to_string(),
                                t(lang, "无设备", "No device").to_string(),
                                theme.gpu_emerald,
                                density,
                                &theme,
                            ),
                            Self::render_kpi_block(
                                t(lang, "VRAM 已用", "VRAM Used"),
                                "—".to_string(),
                                "—".to_string(),
                                theme.net_cyan,
                                density,
                                &theme,
                            ),
                            Self::render_kpi_block(
                                t(lang, "核心温度", "Core Temp"),
                                "—".to_string(),
                                "—".to_string(),
                                theme.text_primary,
                                density,
                                &theme,
                            ),
                            Self::render_kpi_block(
                                t(lang, "实时功耗", "Live Power"),
                                "—".to_string(),
                                "—".to_string(),
                                theme.disk_amber,
                                density,
                                &theme,
                            ),
                        ],
                    )
                }
            }
            MetricKind::Disk => {
                let total_read: u64 = snapshot.disks.iter().map(|d| d.read_bps).sum();
                let total_write: u64 = snapshot.disks.iter().map(|d| d.write_bps).sum();
                let max_busy = snapshot
                    .disks
                    .iter()
                    .map(|d| d.busy_pct)
                    .fold(0.0_f32, f32::max);
                let disk_temp_sub = snapshot
                    .disks
                    .iter()
                    .find_map(|d| d.temp_celsius)
                    .map(|t| {
                        if lang.is_zh() {
                            format!("主盘温度 {t:.0}°C")
                        } else {
                            format!("Primary Temp {t:.0}°C")
                        }
                    })
                    .unwrap_or_else(|| format!("I/O PSI {:.2}%", snapshot.psi.io_some_avg10));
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
                (
                    disk_title,
                    t(
                        lang,
                        "原地时间机器：悬停波形回溯历史磁盘读写尖峰",
                        "In-Place Time Machine: hover chart to inspect historical disk I/O spikes",
                    )
                    .to_string(),
                    vec![
                        Self::render_kpi_block(
                            t(lang, "总吞吐速率", "Total Throughput"),
                            format_bps(snapshot.total_disk_bps()),
                            if lang.is_zh() {
                                format!("{} 个活跃块设备", snapshot.disks.len())
                            } else {
                                format!("{} active block devices", snapshot.disks.len())
                            },
                            theme.disk_amber,
                            density,
                            &theme,
                        ),
                        Self::render_kpi_block(
                            t(lang, "实时读取 (R)", "Live Read (R)"),
                            format_bps(total_read),
                            t(lang, "全盘聚合读取", "Aggregate read across drives").to_string(),
                            theme.net_cyan,
                            density,
                            &theme,
                        ),
                        Self::render_kpi_block(
                            t(lang, "实时写入 (W)", "Live Write (W)"),
                            format_bps(total_write),
                            t(lang, "全盘聚合写入", "Aggregate write across drives").to_string(),
                            theme.cpu_blue,
                            density,
                            &theme,
                        ),
                        Self::render_kpi_block(
                            t(lang, "峰值繁忙度 / 温度", "Peak Busy / Temp"),
                            format_pct(max_busy),
                            disk_temp_sub,
                            theme.text_primary,
                            density,
                            &theme,
                        ),
                    ],
                )
            }
            MetricKind::Network => {
                let rx = snapshot.total_net_rx_bps();
                let tx = snapshot.total_net_tx_bps();
                let up_count = snapshot.networks.iter().filter(|n| n.is_up).count();
                let phys_count = snapshot.networks.iter().filter(|n| !n.is_virtual).count();
                let link_val = primary_nic
                    .and_then(|n| n.link_speed_mbps)
                    .filter(|&m| m > 0)
                    .map(Self::format_link_speed)
                    .unwrap_or_else(|| "—".to_string());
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
                (
                    nic_title,
                    t(
                        lang,
                        "原地时间机器：悬停波形回溯历史网络流量尖峰",
                        "In-Place Time Machine: hover chart to inspect historical network spikes",
                    )
                    .to_string(),
                    vec![
                        Self::render_kpi_block(
                            t(lang, "总吞吐速率", "Total Throughput"),
                            format_bps(rx.saturating_add(tx)),
                            if lang.is_zh() {
                                format!("{up_count} / {} 接口在线", snapshot.networks.len())
                            } else {
                                format!("{up_count} / {} NICs up", snapshot.networks.len())
                            },
                            theme.net_cyan,
                            density,
                            &theme,
                        ),
                        Self::render_kpi_block(
                            t(lang, "下行速率 (RX)", "Download (RX)"),
                            format_bps(rx),
                            t(lang, "全网卡聚合接收", "Aggregate receive").to_string(),
                            theme.net_cyan,
                            density,
                            &theme,
                        ),
                        Self::render_kpi_block(
                            t(lang, "上行速率 (TX)", "Upload (TX)"),
                            format_bps(tx),
                            t(lang, "全网卡聚合发送", "Aggregate transmit").to_string(),
                            theme.cpu_blue,
                            density,
                            &theme,
                        ),
                        Self::render_kpi_block(
                            t(lang, "物理链路速率", "Physical Link"),
                            link_val,
                            if lang.is_zh() {
                                format!("{phys_count} 个物理网卡")
                            } else {
                                format!("{phys_count} physical NICs")
                            },
                            theme.text_primary,
                            density,
                            &theme,
                        ),
                    ],
                )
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

        let (y_top_label, y_mid_label, y_bot_label, y_axis_w) = match self.metric {
            MetricKind::Cpu | MetricKind::Memory | MetricKind::Gpu => (
                "100%".to_string(),
                "50%".to_string(),
                "0%".to_string(),
                38.0_f32,
            ),
            MetricKind::Disk | MetricKind::Network => (
                format_bps(denom.max(0.0) as u64),
                format_bps((denom * 0.5).max(0.0) as u64),
                "0 B/s".to_string(),
                68.0_f32,
            ),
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
            .text_size(px(11.5))
            .text_color(theme.text_muted)
            .child(div().truncate().child(SharedString::from(y_top_label)))
            .child(div().truncate().child(SharedString::from(y_mid_label)))
            .child(div().truncate().child(SharedString::from(y_bot_label)));

        let mut chart_row = div()
            .w_full()
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(6.0))
            .child(y_axis_col)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(spline_chart(SplineChartConfig {
                        values: chart_values,
                        max_value: denom,
                        stroke_color,
                        fill_color,
                        grid_color: theme.grid_line,
                        crosshair_color: theme.border_strong,
                        hover_ratio: self.hover_ratio,
                        subframe_phase,
                        high_refresh,
                        height_px: if is_desktop_dual { None } else { Some(210.0) },
                        bounds_handle: self.chart_bounds.clone(),
                    })),
            );
        if is_desktop_dual {
            chart_row = chart_row.flex_1().min_h(px(170.0));
        } else {
            chart_row = chart_row.h(px(210.0));
        }

        let x_axis_row = div()
            .flex_shrink_0()
            .w_full()
            .pl(px(y_axis_w + 6.0))
            .pr(px(2.0))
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

        let embedded_cpu_matrix =
            (self.metric == MetricKind::Cpu && !snapshot.cpu.cores.is_empty()).then(|| {
                self.render_embedded_cpu_matrix(
                    &snapshot,
                    &static_info,
                    vw,
                    &theme,
                    lang,
                    dt,
                    animate_bars,
                    cx,
                )
            });

        let mut osc_well = div()
            .id("performance-spline-surface")
            .w_full()
            .flex()
            .flex_col()
            .rounded(px(SHAPE_MD))
            .bg(theme.surface_lowest)
            .border_1()
            .border_color(theme.border_subtle)
            .px(px(10.0))
            .py(px(8.0))
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _window, cx| {
                let x_px: f32 = ev.position.x.into();
                let next = pointer_x_to_ratio(&bounds_for_move, x_px);
                if this.hover_ratio != next {
                    this.hover_ratio = next;
                    cx.notify();
                }
            }))
            .child(chart_row)
            .child(x_axis_row)
            .children(embedded_cpu_matrix);

        if is_desktop_dual {
            osc_well = osc_well.flex_1().min_h(px(180.0));
        }

        let kpi_row = if stack_kpis {
            let mut it = kpi_blocks.into_iter();
            let top2: Vec<AnyElement> = it.by_ref().take(2).collect();
            let bot2: Vec<AnyElement> = it.collect();
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(div().flex().flex_row().gap(px(8.0)).children(top2))
                .child(div().flex().flex_row().gap(px(8.0)).children(bot2))
                .into_any_element()
        } else {
            div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .gap(px(10.0))
                .children(kpi_blocks)
                .into_any_element()
        };

        let mut left_pane = div()
            .bg(theme.surface_container)
            .rounded(px(SHAPE_LG))
            .p(px(16.0))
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
                                    .h(px(30.0))
                                    .rounded_full()
                                    .bg(stroke_color)
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.5))
                                    .child(
                                        div()
                                            .text_size(px(15.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.text_primary)
                                            .truncate()
                                            .child(SharedString::from(pane_title)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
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

        if let Some(inspection) = scrub_inspection {
            left_pane = left_pane.child(self.render_time_machine_popover(
                &inspection,
                stroke_color,
                &theme,
                lang,
                cx,
            ));
        }
        left_pane = left_pane.child(kpi_row);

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
            MetricKind::Memory => self.render_memory_companion(
                &snapshot,
                &static_info,
                density,
                &theme,
                lang,
                dt,
                animate_bars,
            ),
            MetricKind::Gpu => {
                self.render_gpu_companion(&snapshot, density, &theme, lang, dt, animate_bars)
            }
            MetricKind::Disk => {
                self.render_disk_companion(&snapshot, density, &theme, lang, dt, animate_bars)
            }
            MetricKind::Network => {
                self.render_network_companion(&snapshot, density, &theme, lang, dt, animate_bars)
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

        if is_desktop_dual {
            let right_w = (vw * 0.36).clamp(420.0, 680.0);
            div()
                .size_full()
                .pt(px(14.0))
                .pb(px(16.0))
                .px(px(18.0))
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(lens_deck)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_row()
                        .gap(px(14.0))
                        .child(left_pane.flex_1().min_w_0().h_full())
                        .child(
                            div()
                                .id("perf-right-companion")
                                .w(px(right_w))
                                .flex_shrink_0()
                                .h_full()
                                .overflow_y_scroll()
                                .bg(theme.surface_container)
                                .rounded(px(SHAPE_LG))
                                .p(px(16.0))
                                .flex()
                                .flex_col()
                                .gap(px(12.0))
                                .child(div().pb(px(14.0)).child(companion_body)),
                        ),
                )
                .into_any_element()
        } else {
            div()
                .id("perf-scroll")
                .size_full()
                .overflow_y_scroll()
                .pt(px(14.0))
                .pb(px(16.0))
                .px(px(16.0))
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(lens_deck)
                .child(left_pane)
                .child(
                    div().pb(px(14.0)).child(
                        div()
                            .bg(theme.surface_container)
                            .rounded(px(SHAPE_LG))
                            .p(px(16.0))
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .child(companion_body),
                    ),
                )
                .into_any_element()
        }
    }
}
