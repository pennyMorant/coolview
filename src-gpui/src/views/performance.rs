use std::cmp::Ordering;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use coolview_core::model::SystemSnapshot;
use coolview_view_logic::{
    MetricKind, ScrubInspection, TimeRange, build_metric_series, compact_freq_ghz, format_bps,
    format_bytes, format_freq_mhz, format_pct, scrub_history_at_ratio,
};
use gpui_kit::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, MouseMoveEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task, Window, div,
    hsla, px,
};

use crate::state::TelemetryEntity;
use crate::theme::{SHAPE_LG, SHAPE_MD, SHAPE_SM, ThemePalette};
use crate::widgets::anim::{cubic_ease_out, exp_smooth, lerp_hsla, morph_series};
use crate::widgets::micro_bar::{full_width_bar, tri_segment_bar};
use crate::widgets::spline_chart::{
    ChartBoundsHandle, SplineChartConfig, new_chart_bounds_handle, pointer_x_to_ratio, spline_chart,
};

const MORPH_DURATION_MS: f32 = 180.0;
const MORPH_BUDGET_MS: f32 = 190.0;
const BAR_SETTLE_SECS: f32 = 0.240;
const BAR_TAU_SECS: f32 = 0.075;
const AUTOSCALE_TAU_SECS: f32 = 0.22;

pub struct PerformanceView {
    telemetry: TelemetryEntity,
    metric: MetricKind,
    range: TimeRange,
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

    /// Switch the active telemetry metric (used by sidebar Hardware Pulse Card clicks).
    pub fn set_metric(&mut self, metric: MetricKind, cx: &mut Context<Self>) {
        if self.metric != metric {
            self.begin_morph();
            self.metric = metric;
            self.smoothed_max_value = None;
            self.hover_ratio = None;
            self.cached_series_key = None;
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

    fn render_chip(label: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> impl IntoElement {
        div()
            .px(px(8.0))
            .py(px(2.5))
            .rounded(px(SHAPE_SM))
            .bg(bg)
            .text_size(px(10.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .flex_shrink_0()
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
                    .text_size(px(11.0))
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
            .text_size(px(11.0))
            .child(
                div()
                    .text_color(theme.text_muted)
                    .flex_shrink_0()
                    .child(label),
            )
            .child(
                div()
                    .min_w_0()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(value_color)
                    .truncate()
                    .child(SharedString::from(value)),
            )
    }

    fn render_labeled_bar_row(
        label: &'static str,
        value_text: String,
        ratio: f32,
        bar_color: Hsla,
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
                    .text_size(px(11.0))
                    .child(
                        div()
                            .text_color(theme.text_secondary)
                            .flex_shrink_0()
                            .child(label),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .truncate()
                            .child(SharedString::from(value_text)),
                    ),
            )
            .child(full_width_bar(ratio, bar_color, theme.surface_highest, 5.0))
    }

    /// Official MD3 Segmented Buttons for metric tabs and time-range pills.
    fn render_controls(
        &self,
        theme: &ThemePalette,
        stack_rows: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let metrics = [
            (MetricKind::Cpu, "CPU"),
            (MetricKind::Memory, "内存"),
            (MetricKind::Gpu, "GPU"),
            (MetricKind::Disk, "磁盘 I/O"),
            (MetricKind::Network, "网络"),
        ];

        let ranges = [
            (TimeRange::Live60s, "60s"),
            (TimeRange::Min15, "15m"),
            (TimeRange::Hour1, "1h"),
            (TimeRange::Hour24, "24h"),
        ];

        let active_metric = self.metric;
        let active_range = self.range;

        let metric_group = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded_full()
            .bg(theme.surface_low)
            .border_1()
            .border_color(theme.outline_variant)
            .overflow_hidden()
            .children(metrics.into_iter().enumerate().map(|(idx, (m, label))| {
                let active = active_metric == m;
                let text = if active {
                    format!("✓ {label}")
                } else {
                    label.to_string()
                };
                div()
                    .id(("perf-metric-pill", idx))
                    .px(px(12.0))
                    .py(px(5.0))
                    .rounded_full()
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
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
                    .hover(|s| if active { s } else { s.bg(theme.row_hover) })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_metric(m, cx);
                    }))
                    .child(SharedString::from(text))
            }));

        let range_group = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded_full()
            .bg(theme.surface_low)
            .border_1()
            .border_color(theme.outline_variant)
            .overflow_hidden()
            .children(ranges.into_iter().enumerate().map(|(idx, (r, label))| {
                let active = active_range == r;
                let text = if active {
                    format!("✓ {label}")
                } else {
                    label.to_string()
                };
                div()
                    .id(("perf-range-pill", idx))
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded_full()
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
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
                    .hover(|s| if active { s } else { s.bg(theme.row_hover) })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.range != r {
                            this.begin_morph();
                            this.range = r;
                            this.hover_ratio = None;
                            this.cached_series_key = None;
                            cx.notify();
                        }
                    }))
                    .child(SharedString::from(text))
            }));

        if stack_rows {
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(8.0))
                .child(metric_group)
                .child(range_group)
        } else {
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(metric_group)
                .child(range_group)
        }
    }

    fn render_time_machine_popover(
        &self,
        inspection: &ScrubInspection,
        stroke_color: Hsla,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .p(px(12.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.surface_high)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(stroke_color)
                                    .child("时间机器回溯 · Top-3 进程"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .child(format!(
                                        "{} ({}s 前)",
                                        inspection.formatted_value, inspection.seconds_ago
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .id("clear-scrub-btn")
                            .px(px(10.0))
                            .py(px(3.0))
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme.surface_highest)
                            .text_size(px(10.5))
                            .text_color(theme.text_secondary)
                            .hover(|s| s.bg(theme.row_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.hover_ratio = None;
                                cx.notify();
                            }))
                            .child("退出回溯"),
                    ),
            )
            .child(div().flex().flex_row().gap(px(8.0)).children(
                inspection.top_processes.iter().take(3).map(|proc_digest| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .p(px(8.0))
                        .rounded(px(SHAPE_SM))
                        .bg(theme.surface_container)
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .truncate()
                                .child(SharedString::from(proc_digest.name.clone())),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme.text_muted)
                                .child(format!(
                                    "CPU {} · 内存 {}",
                                    format_pct(proc_digest.cpu_pct),
                                    format_bytes(proc_digest.mem_private_bytes)
                                )),
                        )
                }),
            ))
    }

    /// Helper: render a symmetrical N-column grid from pre-built `AnyElement` tiles.
    fn render_equal_grid(tiles: Vec<AnyElement>, cols: usize, gap_px: f32) -> impl IntoElement {
        let cols = cols.max(1);
        let mut container = div().flex().flex_col().gap(px(gap_px));
        let mut iter = tiles.into_iter();
        loop {
            let mut row_items: Vec<AnyElement> = Vec::with_capacity(cols);
            for _ in 0..cols {
                if let Some(item) = iter.next() {
                    row_items.push(item);
                } else {
                    break;
                }
            }
            if row_items.is_empty() {
                break;
            }
            let missing = cols.saturating_sub(row_items.len());
            let mut row = div().flex().flex_row().gap(px(gap_px)).children(row_items);
            for _ in 0..missing {
                row = row.child(div().flex_1().min_w(px(0.0)));
            }
            container = container.child(row);
        }
        container
    }

    /// Symmetrical Equal-Width CPU Core Matrix (explicit row chunking, zero trailing whitespace).
    fn render_cpu_detail_deck(
        &mut self,
        snapshot: &SystemSnapshot,
        theme: &ThemePalette,
        dt: f32,
        animate_bars: bool,
        vw: f32,
    ) -> impl IntoElement {
        let is_xl = vw >= 1440.0;
        let core_count = snapshot.cpu.cores.len();
        let is_ultra_wide = vw >= 1720.0;
        let core_cols: usize = if is_xl {
            if is_ultra_wide && core_count >= 16 {
                8
            } else if core_count <= 8 {
                2
            } else {
                4
            }
        } else if vw >= 1080.0 {
            if core_count >= 16 { 8 } else { 4 }
        } else {
            4
        };
        let show_freq = vw >= 920.0;

        let (psi_label, psi_fg, psi_bg) = theme.psi_health(snapshot.psi.cpu_some_avg10);

        let mut rows_container = div().flex().flex_col().gap(px(6.0));
        for chunk in snapshot.cpu.cores.chunks(core_cols) {
            let mut row = div().flex().flex_row().gap(px(6.0));
            for core in chunk {
                let key = format!("cpu:core:{}", core.index);
                let damped = self.damp_bar(&key, core.usage_pct / 100.0, dt, animate_bars);
                let bar_color = theme.core_load_color(core.usage_pct);
                let cell_bg = if core.usage_pct >= 90.0 {
                    theme.err_container
                } else if core.usage_pct >= 75.0 {
                    theme.warn_container
                } else {
                    theme.surface_high
                };

                let mut top_row = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .child(format!("#{:02}", core.index)),
                    );

                if show_freq {
                    top_row = top_row.child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme.text_muted)
                            .child(compact_freq_ghz(core.freq_mhz)),
                    );
                }

                top_row = top_row.child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(format!("{:.0}%", core.usage_pct)),
                );

                row = row.child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .px(px(8.0))
                        .py(px(7.0))
                        .rounded(px(SHAPE_SM))
                        .bg(cell_bg)
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(top_row)
                        .child(full_width_bar(damped, bar_color, theme.surface_lowest, 4.0)),
                );
            }

            let pad = core_cols.saturating_sub(chunk.len());
            for _ in 0..pad {
                row = row.child(div().flex_1().min_w(px(0.0)));
            }
            rows_container = rows_container.child(row);
        }

        div()
            .p(px(16.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(format!("逻辑核心矩阵 ({core_count} 线程)")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(Self::render_chip(
                                format!("均频 {}", format_freq_mhz(snapshot.cpu.avg_freq_mhz)),
                                theme.text_secondary,
                                theme.surface_high,
                            ))
                            .child(Self::render_chip(
                                format!(
                                    "CPU PSI {:.2}% · {psi_label}",
                                    snapshot.psi.cpu_some_avg10
                                ),
                                psi_fg,
                                psi_bg,
                            )),
                    ),
            )
            .child(rows_container)
    }

    /// CPU Top-6 active processes card (placed in Left Column on XL, below deck on L/M/S).
    fn render_cpu_top_consumers(
        snapshot: &SystemSnapshot,
        theme: &ThemePalette,
        vw: f32,
        is_xl: bool,
    ) -> impl IntoElement {
        let mut procs: Vec<_> = snapshot.processes.iter().collect();
        procs.sort_by(|a, b| {
            b.cpu_pct
                .partial_cmp(&a.cpu_pct)
                .unwrap_or(Ordering::Equal)
                .then_with(|| b.mem_private_bytes.cmp(&a.mem_private_bytes))
        });

        let cols = if is_xl || vw >= 920.0 { 3 } else { 2 };

        let tiles: Vec<AnyElement> = procs
            .into_iter()
            .take(6)
            .map(|p| {
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .p(px(10.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_high)
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(SharedString::from(p.display_name.clone())),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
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
                            .justify_between()
                            .text_size(px(10.5))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.cpu_blue)
                                    .child(format!("CPU {}", format_pct(p.cpu_pct))),
                            )
                            .child(
                                div()
                                    .text_color(theme.text_muted)
                                    .child(format_bytes(p.mem_private_bytes)),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .p(px(14.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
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
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("CPU 活跃进程 Top-6"),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.text_muted)
                            .child("悬停上方曲线可回溯历史 Top-3"),
                    ),
            )
            .child(Self::render_equal_grid(tiles, cols, 8.0))
    }

    /// 2. `MetricKind::Memory` — 物理内存分层、ZRAM 压缩池与 Swap/PSI 卡
    fn render_memory_detail_deck(
        &mut self,
        snapshot: &SystemSnapshot,
        theme: &ThemePalette,
        dt: f32,
        animate_bars: bool,
        vw: f32,
    ) -> impl IntoElement {
        let is_xl = vw >= 1440.0;
        let mem = &snapshot.memory;
        let cache_buf_bytes = mem.cached_bytes.saturating_add(mem.buffers_bytes);

        let swap_target = if mem.swap_total_bytes > 0 {
            (mem.swap_used_bytes as f32 / mem.swap_total_bytes as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let swap_r = self.damp_bar("mem:swap", swap_target, dt, animate_bars);

        let (_, psi_some_fg, psi_some_bg) = theme.psi_health(snapshot.psi.mem_some_avg10);
        let (_, psi_full_fg, psi_full_bg) = theme.psi_health(snapshot.psi.mem_full_avg10);

        let phys_card = div()
            .flex_1()
            .min_w(px(0.0))
            .p(px(12.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.surface_high)
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child("物理内存分层明细"),
            )
            .child(Self::render_kv_row(
                "总物理容量 (Total)",
                format_bytes(mem.total_bytes),
                theme.text_primary,
                theme,
            ))
            .child(Self::render_kv_row(
                "活跃已用 (Used)",
                format_bytes(mem.used_bytes),
                theme.mem_violet,
                theme,
            ))
            .child(Self::render_kv_row(
                "立即可用 (Available)",
                format_bytes(mem.available_bytes),
                theme.status_healthy,
                theme,
            ))
            .child(Self::render_kv_row(
                "页缓存 + 缓冲",
                format_bytes(cache_buf_bytes),
                theme.cpu_blue,
                theme,
            ))
            .into_any_element();

        let zram_active = mem
            .zram
            .as_ref()
            .filter(|z| z.orig_data_bytes > 0 || z.mem_used_total_bytes > 0);

        let zram_card = if let Some(z) = zram_active {
            let saved = z.orig_data_bytes.saturating_sub(z.mem_used_total_bytes);
            let compr_ratio = if z.orig_data_bytes > 0 {
                (z.compr_data_bytes as f32 / z.orig_data_bytes as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            div()
                .flex_1()
                .min_w(px(0.0))
                .p(px(12.0))
                .rounded(px(SHAPE_MD))
                .bg(theme.surface_high)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child("ZRAM 内存压缩池"),
                        )
                        .child(Self::render_chip(
                            format!("{:.2}x", z.compression_ratio()),
                            theme.zram_teal,
                            theme.surface_highest,
                        )),
                )
                .child(Self::render_kv_row(
                    "原始 → 压缩后",
                    format!(
                        "{} → {}",
                        format_bytes(z.orig_data_bytes),
                        format_bytes(z.compr_data_bytes)
                    ),
                    theme.text_primary,
                    theme,
                ))
                .child(Self::render_kv_row(
                    "内存池实际占用",
                    format_bytes(z.mem_used_total_bytes),
                    theme.text_secondary,
                    theme,
                ))
                .child(Self::render_kv_row(
                    "净节省物理内存",
                    format_bytes(saved),
                    theme.zram_teal,
                    theme,
                ))
                .child(full_width_bar(
                    compr_ratio,
                    theme.zram_teal,
                    theme.surface_highest,
                    4.0,
                ))
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_w(px(0.0))
                .p(px(12.0))
                .rounded(px(SHAPE_MD))
                .bg(theme.surface_high)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child("ZRAM 内存压缩池"),
                )
                .child(
                    div()
                        .py(px(10.0))
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child("当前内核未启用活跃 ZRAM 设备"),
                )
                .into_any_element()
        };

        let swap_text = if mem.swap_total_bytes > 0 {
            format!(
                "{} / {}",
                format_bytes(mem.swap_used_bytes),
                format_bytes(mem.swap_total_bytes)
            )
        } else {
            "未配置磁盘 Swap".to_string()
        };

        let swap_psi_card = div()
            .flex_1()
            .min_w(px(0.0))
            .p(px(12.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.surface_high)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child("Swap & 内存 PSI 阻塞压力"),
            )
            .child(Self::render_labeled_bar_row(
                "Swap 交换区",
                swap_text,
                swap_r,
                theme.zram_teal,
                theme,
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(SHAPE_SM))
                            .bg(psi_some_bg)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(psi_some_fg)
                            .child(format!("PSI some {:.2}%", snapshot.psi.mem_some_avg10)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(SHAPE_SM))
                            .bg(psi_full_bg)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(psi_full_fg)
                            .child(format!("PSI full {:.2}%", snapshot.psi.mem_full_avg10)),
                    ),
            )
            .into_any_element();

        let cards_layout = if is_xl || vw < 1080.0 {
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(phys_card)
                .child(zram_card)
                .child(swap_psi_card)
        } else {
            div()
                .flex()
                .flex_row()
                .gap(px(10.0))
                .child(phys_card)
                .child(zram_card)
                .child(swap_psi_card)
        };

        div()
            .p(px(16.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child("内存分层、ZRAM 与压力指标"),
            )
            .child(cards_layout)
    }

    /// Memory Top-8 processes card (2x4 grid on XL, responsive on narrower tiers).
    fn render_memory_top_consumers(
        snapshot: &SystemSnapshot,
        theme: &ThemePalette,
        vw: f32,
        is_xl: bool,
    ) -> impl IntoElement {
        let mut mem_procs: Vec<_> = snapshot.processes.iter().collect();
        mem_procs.sort_by(|a, b| {
            b.mem_private_bytes
                .cmp(&a.mem_private_bytes)
                .then_with(|| b.mem_rss_bytes.cmp(&a.mem_rss_bytes))
        });

        let (take_n, cols) = if is_xl {
            (8, 4)
        } else if vw >= 1080.0 {
            (6, 3)
        } else {
            (6, 2)
        };

        let tiles: Vec<AnyElement> = mem_procs
            .into_iter()
            .take(take_n)
            .map(|p| {
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .p(px(9.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_high)
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(SharedString::from(p.display_name.clone())),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme.text_muted)
                                    .flex_shrink_0()
                                    .child(format!("#{}", p.id.pid)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.mem_violet)
                            .child(format!("独占 {}", format_bytes(p.mem_private_bytes))),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.text_muted)
                            .child(format!("RSS {}", format_bytes(p.mem_rss_bytes))),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .p(px(14.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child(format!("内存占用 Top-{take_n} 进程")),
            )
            .child(Self::render_equal_grid(tiles, cols, 8.0))
    }

    /// 3. `MetricKind::Gpu` — 多显卡硬件状态栈
    fn render_gpu_detail_deck(
        &mut self,
        snapshot: &SystemSnapshot,
        theme: &ThemePalette,
        dt: f32,
        animate_bars: bool,
        vw: f32,
    ) -> impl IntoElement {
        let is_xl = vw >= 1440.0;
        let mut root = div()
            .p(px(16.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(format!("多显卡硬件状态 ({} 块 GPU)", snapshot.gpus.len())),
                    )
                    .child(Self::render_chip(
                        "独立 VRAM / 统一内存",
                        theme.text_secondary,
                        theme.surface_high,
                    )),
            );

        if snapshot.gpus.is_empty() {
            root = root.child(
                div()
                    .p(px(14.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_high)
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child("当前系统未检测到活跃 DRM / sysfs GPU 设备"),
            );
            return root;
        }

        let sys_mem_total = snapshot.memory.total_bytes.max(1) as f32;
        let mut gpu_cards: Vec<AnyElement> = Vec::with_capacity(snapshot.gpus.len());

        for gpu in &snapshot.gpus {
            let busy_key = format!("gpu:{}:busy", gpu.id);
            let vram_key = format!("gpu:{}:vram", gpu.id);
            let busy_r = self.damp_bar(&busy_key, gpu.busy_pct / 100.0, dt, animate_bars);

            let (vram_label, vram_target) = if gpu.vram_total_bytes > 0 {
                let ratio =
                    (gpu.vram_used_bytes as f32 / gpu.vram_total_bytes as f32).clamp(0.0, 1.0);
                (
                    format!(
                        "{} / {} ({})",
                        format_bytes(gpu.vram_used_bytes),
                        format_bytes(gpu.vram_total_bytes),
                        format_pct(ratio * 100.0)
                    ),
                    ratio,
                )
            } else {
                let shared_ratio = (gpu.vram_used_bytes as f32 / sys_mem_total).clamp(0.0, 1.0);
                (
                    format!("{} (统一共享显存)", format_bytes(gpu.vram_used_bytes)),
                    shared_ratio,
                )
            };
            let vram_r = self.damp_bar(&vram_key, vram_target, dt, animate_bars);

            let mut badges = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(Self::render_chip(
                    format!("{} · {}", gpu.vendor, gpu.driver),
                    theme.text_secondary,
                    theme.surface_highest,
                ));

            if let Some(temp) = gpu.temp_celsius {
                badges = badges.child(Self::render_chip(
                    format!("{temp:.0}°C"),
                    theme.text_secondary,
                    theme.surface_highest,
                ));
            }
            if let Some(watts) = gpu.power_watts {
                badges = badges.child(Self::render_chip(
                    format!("{watts:.1}W"),
                    theme.disk_amber,
                    theme.warn_container,
                ));
            }

            gpu_cards.push(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_high)
                    .flex()
                    .flex_col()
                    .gap(px(9.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(SharedString::from(gpu.name.clone())),
                            )
                            .child(badges),
                    )
                    .child(Self::render_labeled_bar_row(
                        "核心引擎负载",
                        format_pct(gpu.busy_pct),
                        busy_r,
                        theme.gpu_emerald,
                        theme,
                    ))
                    .child(Self::render_labeled_bar_row(
                        "显存占用 (VRAM)",
                        vram_label,
                        vram_r,
                        theme.net_cyan,
                        theme,
                    ))
                    .into_any_element(),
            );
        }

        let cols = if !is_xl && vw >= 1080.0 && gpu_cards.len() > 1 {
            2
        } else {
            1
        };
        root.child(Self::render_equal_grid(gpu_cards, cols, 10.0))
    }

    /// GPU / VRAM active processes card.
    fn render_gpu_top_consumers(
        snapshot: &SystemSnapshot,
        theme: &ThemePalette,
        vw: f32,
        is_xl: bool,
    ) -> impl IntoElement {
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

        let (take_n, cols) = if is_xl || vw >= 920.0 { (6, 3) } else { (4, 2) };

        let body = if active_gpu_procs.is_empty() {
            div()
                .p(px(10.0))
                .rounded(px(SHAPE_MD))
                .bg(theme.surface_high)
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .child("当前无活跃进程级 GPU 引擎或显存占用")
                .into_any_element()
        } else {
            let tiles: Vec<AnyElement> = active_gpu_procs
                .into_iter()
                .take(take_n)
                .map(|p| {
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .p(px(9.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_high)
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .truncate()
                                        .child(SharedString::from(p.display_name.clone())),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme.text_muted)
                                        .flex_shrink_0()
                                        .child(format!("#{}", p.id.pid)),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.gpu_emerald)
                                .child(format!("GPU {}", format_pct(p.gpu_pct))),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme.net_cyan)
                                .child(format!("VRAM {}", format_bytes(p.gpu_mem_bytes))),
                        )
                        .into_any_element()
                })
                .collect();
            Self::render_equal_grid(tiles, cols, 8.0).into_any_element()
        };

        div()
            .p(px(14.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child(format!("GPU / 显存活跃进程 Top-{take_n}")),
            )
            .child(body)
    }

    /// 4. `MetricKind::Disk` — 物理块设备吞吐、繁忙度与 SMART 健康栈
    fn render_disk_detail_deck(
        &mut self,
        snapshot: &SystemSnapshot,
        dynamic_scale_bps: f32,
        theme: &ThemePalette,
        dt: f32,
        animate_bars: bool,
        vw: f32,
    ) -> impl IntoElement {
        let is_xl = vw >= 1440.0;
        let max_io_psi = snapshot.psi.io_some_avg10.max(snapshot.psi.io_full_avg10);
        let (psi_label, psi_fg, psi_bg) = theme.psi_health(max_io_psi);

        let root = div()
            .p(px(16.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(format!("块设备吞吐与健康 ({} 个)", snapshot.disks.len())),
                    )
                    .child(Self::render_chip(
                        format!(
                            "I/O PSI {:.2}% / {:.2}% · {psi_label}",
                            snapshot.psi.io_some_avg10, snapshot.psi.io_full_avg10
                        ),
                        psi_fg,
                        psi_bg,
                    )),
            );

        if snapshot.disks.is_empty() {
            return root.child(
                div()
                    .p(px(14.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_high)
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child("未检测到活跃块设备"),
            );
        }

        let live_peak = snapshot
            .disks
            .iter()
            .map(|d| d.read_bps.max(d.write_bps))
            .max()
            .unwrap_or(0) as f32;
        let peak_bps = dynamic_scale_bps.max(live_peak).max(1024.0 * 1024.0);

        let mut disk_cards: Vec<AnyElement> = Vec::with_capacity(snapshot.disks.len());
        for disk in &snapshot.disks {
            let r_key = format!("disk:{}:r", disk.name);
            let w_key = format!("disk:{}:w", disk.name);
            let b_key = format!("disk:{}:busy", disk.name);

            let read_r = self.damp_bar(&r_key, disk.read_bps as f32 / peak_bps, dt, animate_bars);
            let write_r = self.damp_bar(&w_key, disk.write_bps as f32 / peak_bps, dt, animate_bars);
            let busy_r = self.damp_bar(&b_key, disk.busy_pct / 100.0, dt, animate_bars);

            let mut pills = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0));
            if !disk.kind.is_empty() {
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
                    theme.surface_highest,
                ));
            }
            if let Some(temp) = disk.temp_celsius {
                pills = pills.child(Self::render_chip(
                    format!("{temp:.0}°C"),
                    theme.text_secondary,
                    theme.surface_highest,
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

            disk_cards.push(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_high)
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(SharedString::from(title)),
                            )
                            .child(pills),
                    )
                    .child(Self::render_labeled_bar_row(
                        "读取 (Read)",
                        format_bps(disk.read_bps),
                        read_r,
                        theme.net_cyan,
                        theme,
                    ))
                    .child(Self::render_labeled_bar_row(
                        "写入 (Write)",
                        format_bps(disk.write_bps),
                        write_r,
                        theme.cpu_blue,
                        theme,
                    ))
                    .child(Self::render_labeled_bar_row(
                        "I/O 繁忙度",
                        format_pct(disk.busy_pct),
                        busy_r,
                        theme.disk_amber,
                        theme,
                    ))
                    .into_any_element(),
            );
        }

        let cols = if !is_xl && vw >= 1080.0 && disk_cards.len() > 1 {
            2
        } else {
            1
        };
        root.child(Self::render_equal_grid(disk_cards, cols, 10.0))
    }

    /// Disk I/O Top-6 active processes card.
    fn render_disk_top_consumers(
        snapshot: &SystemSnapshot,
        theme: &ThemePalette,
        vw: f32,
        is_xl: bool,
    ) -> impl IntoElement {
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

        let cols = if is_xl || vw >= 920.0 { 3 } else { 2 };

        let body = if io_procs.is_empty() {
            div()
                .p(px(10.0))
                .rounded(px(SHAPE_MD))
                .bg(theme.surface_high)
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .child("当前无活跃进程级磁盘读写吞吐")
                .into_any_element()
        } else {
            let tiles: Vec<AnyElement> = io_procs
                .into_iter()
                .take(6)
                .map(|p| {
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .p(px(9.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_high)
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .truncate()
                                        .child(SharedString::from(p.display_name.clone())),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme.text_muted)
                                        .flex_shrink_0()
                                        .child(format!("#{}", p.id.pid)),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.net_cyan)
                                .child(format!("读 {}", format_bps(p.disk_read_bps))),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme.disk_amber)
                                .child(format!("写 {}", format_bps(p.disk_write_bps))),
                        )
                        .into_any_element()
                })
                .collect();
            Self::render_equal_grid(tiles, cols, 8.0).into_any_element()
        };

        div()
            .p(px(14.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child("磁盘读写活跃进程 Top-6"),
            )
            .child(body)
    }

    /// 5. `MetricKind::Network` — 网络适配器矩阵 (物理网卡优先置顶)
    fn render_network_detail_deck(
        &mut self,
        snapshot: &SystemSnapshot,
        dynamic_scale_bps: f32,
        theme: &ThemePalette,
        dt: f32,
        animate_bars: bool,
        vw: f32,
    ) -> impl IntoElement {
        let is_xl = vw >= 1440.0;
        let up_count = snapshot.networks.iter().filter(|n| n.is_up).count();

        let root = div()
            .p(px(16.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(12.0))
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
                            .text_color(theme.text_primary)
                            .child(format!(
                                "网络适配器 ({up_count} / {} 在线)",
                                snapshot.networks.len()
                            )),
                    )
                    .child(Self::render_chip(
                        "物理网卡优先",
                        theme.text_secondary,
                        theme.surface_high,
                    )),
            );

        if snapshot.networks.is_empty() {
            return root.child(
                div()
                    .p(px(14.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_high)
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child("未检测到网络接口"),
            );
        }

        let live_peak = snapshot
            .networks
            .iter()
            .map(|n| n.rx_bps.max(n.tx_bps))
            .max()
            .unwrap_or(0) as f32;
        let peak_bps = dynamic_scale_bps.max(live_peak).max(256.0 * 1024.0);

        let mut ordered_nics: Vec<_> = snapshot.networks.iter().collect();
        ordered_nics.sort_by_key(|n| (n.is_virtual, !n.is_up));

        let mut net_cards: Vec<AnyElement> = Vec::with_capacity(ordered_nics.len());
        for net in ordered_nics {
            let rx_key = format!("net:{}:rx", net.interface);
            let tx_key = format!("net:{}:tx", net.interface);
            let rx_r = self.damp_bar(&rx_key, net.rx_bps as f32 / peak_bps, dt, animate_bars);
            let tx_r = self.damp_bar(&tx_key, net.tx_bps as f32 / peak_bps, dt, animate_bars);

            let (state_label, state_fg, state_bg) = if net.is_up {
                ("UP", theme.status_healthy, theme.status_healthy_bg)
            } else {
                ("DOWN", theme.text_muted, theme.surface_highest)
            };

            let mut pills = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(Self::render_chip(
                    if net.is_virtual {
                        "虚拟接口"
                    } else {
                        "物理网卡"
                    },
                    if net.is_virtual {
                        theme.text_muted
                    } else {
                        theme.on_primary_container
                    },
                    if net.is_virtual {
                        theme.surface_highest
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
                    theme.surface_highest,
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

            net_cards.push(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .p(px(12.0))
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_high)
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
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
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .truncate()
                                            .child(SharedString::from(primary_title)),
                                    )
                                    .children(show_sub_iface.then(|| {
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme.text_muted)
                                            .flex_shrink_0()
                                            .child(SharedString::from(net.interface.clone()))
                                    })),
                            )
                            .child(pills),
                    )
                    .child(Self::render_labeled_bar_row(
                        "下行 RX",
                        format_bps(net.rx_bps),
                        rx_r,
                        theme.net_cyan,
                        theme,
                    ))
                    .child(Self::render_labeled_bar_row(
                        "上行 TX",
                        format_bps(net.tx_bps),
                        tx_r,
                        theme.cpu_blue,
                        theme,
                    ))
                    .into_any_element(),
            );
        }

        let cols = if !is_xl && vw >= 1080.0 && net_cards.len() > 1 {
            2
        } else {
            1
        };
        root.child(Self::render_equal_grid(net_cards, cols, 10.0))
    }

    /// Network throughput KPI summary strip (placed under main chart on XL and below deck on L/M/S).
    fn render_network_kpi_card(
        snapshot: &SystemSnapshot,
        theme: &ThemePalette,
        vw: f32,
        is_xl: bool,
    ) -> impl IntoElement {
        let total_rx = snapshot.total_net_rx_bps();
        let total_tx = snapshot.total_net_tx_bps();
        let up_count = snapshot.networks.iter().filter(|n| n.is_up).count();
        let phys_count = snapshot.networks.iter().filter(|n| !n.is_virtual).count();

        let tiles = vec![
            Self::render_kpi_tile("总下行 RX", format_bps(total_rx), theme.net_cyan, theme),
            Self::render_kpi_tile("总上行 TX", format_bps(total_tx), theme.cpu_blue, theme),
            Self::render_kpi_tile(
                "在线接口",
                format!("{up_count} / {}", snapshot.networks.len()),
                theme.status_healthy,
                theme,
            ),
            Self::render_kpi_tile(
                "物理网卡",
                format!("{phys_count} 个"),
                theme.text_primary,
                theme,
            ),
        ];

        let cols = if is_xl || vw >= 920.0 { 4 } else { 2 };

        div()
            .p(px(14.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child("实时网络吞吐概览"),
            )
            .child(Self::render_equal_grid(tiles, cols, 8.0))
    }

    fn render_kpi_tile(
        label: &'static str,
        value: String,
        value_color: Hsla,
        theme: &ThemePalette,
    ) -> AnyElement {
        div()
            .flex_1()
            .min_w(px(0.0))
            .p(px(10.0))
            .rounded(px(SHAPE_MD))
            .bg(theme.surface_high)
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme.text_muted)
                    .child(label),
            )
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(value_color)
                    .truncate()
                    .child(SharedString::from(value)),
            )
            .into_any_element()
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
        let is_xl = vw >= 1440.0;
        let is_ultra_wide = vw >= 1720.0;
        let is_narrow = vw < 860.0;

        let chart_height_px = if vh >= 820.0 {
            if is_xl { 280.0 } else { 250.0 }
        } else if vh >= 660.0 {
            220.0
        } else {
            164.0
        };

        let window_active = window.is_window_active();
        let (theme, snapshot, static_info, is_frozen, target_fps, subframe_phase, scrub_inspection) = {
            let state = self.telemetry.read(cx);
            let theme = ThemePalette::from_dark(state.dark_mode);
            let snapshot = state.latest.clone();
            let static_info = state.hub.static_info().clone();
            let is_frozen = state.effective_frozen();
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
            (
                theme,
                snapshot,
                static_info,
                is_frozen,
                target_fps,
                subframe_phase,
                scrub_inspection,
            )
        };

        let high_refresh = target_fps.is_some();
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

        // Hero metric headline & subtitle
        let (hero_title, hero_value, hero_meta) = match self.metric {
            MetricKind::Cpu => {
                let temp = snapshot
                    .cpu
                    .temp_celsius
                    .map(|t| format!(" · {t:.0}°C"))
                    .unwrap_or_default();
                let power = snapshot
                    .cpu
                    .power_watts
                    .map(|w| format!(" · {w:.1}W"))
                    .unwrap_or_default();
                let l3_str = static_info
                    .cpu_l3_cache_bytes
                    .filter(|&b| b > 0)
                    .map(|b| format!(" · L3 {}", format_bytes(b)))
                    .unwrap_or_default();
                (
                    format!(
                        "{} · {}C/{}T{l3_str}",
                        static_info.cpu_model,
                        static_info.physical_cores,
                        static_info.logical_cores
                    ),
                    format_pct(snapshot.cpu.total_pct),
                    format!(
                        "{}{temp}{power} · Load {:.2} / {:.2} / {:.2}",
                        format_freq_mhz(snapshot.cpu.avg_freq_mhz),
                        snapshot.cpu.load_avg[0],
                        snapshot.cpu.load_avg[1],
                        snapshot.cpu.load_avg[2]
                    ),
                )
            }
            MetricKind::Memory => {
                let zram_str = snapshot
                    .memory
                    .zram
                    .as_ref()
                    .filter(|z| z.orig_data_bytes > 0 || z.mem_used_total_bytes > 0)
                    .map(|z| {
                        format!(
                            " · ZRAM {} ({:.1}x)",
                            format_bytes(z.compr_data_bytes),
                            z.compression_ratio()
                        )
                    })
                    .unwrap_or_default();
                let spec_str = static_info
                    .memory_spec
                    .as_deref()
                    .map(|s| format!(" · {s}"))
                    .unwrap_or_default();
                let pct = if snapshot.memory.total_bytes > 0 {
                    (snapshot.memory.used_bytes as f32 / snapshot.memory.total_bytes as f32) * 100.0
                } else {
                    0.0
                };
                (
                    format!("内存与 ZRAM 压缩池{spec_str}"),
                    format_pct(pct),
                    format!(
                        "{} / {} · 缓存 {}{zram_str}",
                        format_bytes(snapshot.memory.used_bytes),
                        format_bytes(snapshot.memory.total_bytes),
                        format_bytes(snapshot.memory.cached_bytes)
                    ),
                )
            }
            MetricKind::Gpu => {
                if let Some(gpu) = snapshot.gpus.first() {
                    let vram_meta = if gpu.vram_total_bytes > 0 {
                        format!(
                            "{} / {}",
                            format_bytes(gpu.vram_used_bytes),
                            format_bytes(gpu.vram_total_bytes)
                        )
                    } else {
                        format!("{} (共享)", format_bytes(gpu.vram_used_bytes))
                    };
                    let temp = gpu
                        .temp_celsius
                        .map(|t| format!(" · {t:.0}°C"))
                        .unwrap_or_default();
                    let power = gpu
                        .power_watts
                        .map(|w| format!(" · {w:.0}W"))
                        .unwrap_or_default();
                    (
                        gpu.name.clone(),
                        format_pct(gpu.busy_pct),
                        format!(
                            "{} ({}) · VRAM {vram_meta}{temp}{power}",
                            gpu.vendor, gpu.driver
                        ),
                    )
                } else {
                    (
                        "图形处理器 (GPU)".to_string(),
                        "N/A".into(),
                        "未检测到活跃 GPU".into(),
                    )
                }
            }
            MetricKind::Disk => {
                let primary_disk = snapshot
                    .disks
                    .first()
                    .map(|d| format!(" · {}", d.model))
                    .unwrap_or_default();
                (
                    format!("磁盘吞吐速率 (Disk I/O){primary_disk}"),
                    format_bps(snapshot.total_disk_bps()),
                    format!("活跃块设备数: {}", snapshot.disks.len()),
                )
            }
            MetricKind::Network => {
                let primary_nic = snapshot
                    .networks
                    .iter()
                    .find(|n| !n.is_virtual && n.is_up)
                    .and_then(|n| n.model.as_deref())
                    .map(|m| format!(" · {m}"))
                    .unwrap_or_default();
                (
                    format!("网络总吞吐 (RX + TX){primary_nic}"),
                    format_bps(snapshot.total_net_rx_bps() + snapshot.total_net_tx_bps()),
                    format!(
                        "下行 {} · 上行 {}",
                        format_bps(snapshot.total_net_rx_bps()),
                        format_bps(snapshot.total_net_tx_bps())
                    ),
                )
            }
        };

        let animate_bars = can_animate && (high_refresh || bars_settling);
        let bounds_for_move = self.chart_bounds.clone();

        let refresh_chip = Self::render_chip(
            match target_fps {
                Some(60) => "🚀 60Hz 高刷",
                Some(30) => "⚡ 30Hz 丝滑",
                _ => "🍃 1Hz 零唤醒",
            },
            if high_refresh {
                theme.status_healthy
            } else {
                theme.text_muted
            },
            if high_refresh {
                theme.status_healthy_bg
            } else {
                theme.surface_high
            },
        );

        let mut hero_card = div()
            .p(px(16.0))
            .rounded(px(SHAPE_LG))
            .bg(theme.surface_container)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_secondary)
                                    .truncate()
                                    .child(SharedString::from(hero_title)),
                            )
                            .child(
                                div()
                                    .text_size(px(30.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .child(SharedString::from(hero_value)),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .truncate()
                                    .child(SharedString::from(hero_meta)),
                            ),
                    )
                    .child(refresh_chip),
            )
            // Interactive GPU Spline Chart inner trough (`surface_lowest`, `SHAPE_MD`)
            .child(
                div()
                    .id("performance-spline-surface")
                    .w_full()
                    .rounded(px(SHAPE_MD))
                    .bg(theme.surface_lowest)
                    .p(px(6.0))
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _window, cx| {
                        let x_px: f32 = ev.position.x.into();
                        let next = pointer_x_to_ratio(&bounds_for_move, x_px);
                        if this.hover_ratio != next {
                            this.hover_ratio = next;
                            cx.notify();
                        }
                    }))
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
                        height_px: chart_height_px,
                        bounds_handle: self.chart_bounds.clone(),
                    })),
            );

        // Metric-specific tri-segment composition footer inside Hero Card (CPU / Memory)
        match self.metric {
            MetricKind::Cpu => {
                let user_r =
                    self.damp_bar("cpu:user", snapshot.cpu.user_pct / 100.0, dt, animate_bars);
                let sys_r =
                    self.damp_bar("cpu:sys", snapshot.cpu.system_pct / 100.0, dt, animate_bars);
                let iow_r = self.damp_bar(
                    "cpu:iowait",
                    snapshot.cpu.iowait_pct / 100.0,
                    dt,
                    animate_bars,
                );
                hero_card = hero_card.child(
                    div()
                        .p(px(10.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_high)
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(tri_segment_bar(
                            user_r,
                            sys_r,
                            iow_r,
                            theme.cpu_blue,
                            theme.net_cyan,
                            theme.disk_amber,
                            theme.surface_highest,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(px(14.0))
                                .child(Self::render_legend_dot_item(
                                    theme.cpu_blue,
                                    format!("User {}", format_pct(snapshot.cpu.user_pct)),
                                    &theme,
                                ))
                                .child(Self::render_legend_dot_item(
                                    theme.net_cyan,
                                    format!("System {}", format_pct(snapshot.cpu.system_pct)),
                                    &theme,
                                ))
                                .child(Self::render_legend_dot_item(
                                    theme.disk_amber,
                                    format!("IOWait {}", format_pct(snapshot.cpu.iowait_pct)),
                                    &theme,
                                )),
                        ),
                );
            }
            MetricKind::Memory => {
                let mem = &snapshot.memory;
                let total_f = mem.total_bytes.max(1) as f32;
                let cache_buf = mem.cached_bytes.saturating_add(mem.buffers_bytes);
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
                hero_card = hero_card.child(
                    div()
                        .p(px(10.0))
                        .rounded(px(SHAPE_MD))
                        .bg(theme.surface_high)
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(tri_segment_bar(
                            used_r,
                            cache_r,
                            0.0,
                            theme.mem_violet,
                            theme.cpu_blue,
                            theme.surface_highest,
                            theme.surface_highest,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(px(14.0))
                                .child(Self::render_legend_dot_item(
                                    theme.mem_violet,
                                    format!("已用 {}", format_bytes(mem.used_bytes)),
                                    &theme,
                                ))
                                .child(Self::render_legend_dot_item(
                                    theme.cpu_blue,
                                    format!("缓存+缓冲 {}", format_bytes(cache_buf)),
                                    &theme,
                                ))
                                .child(Self::render_legend_dot_item(
                                    theme.status_healthy,
                                    format!("可用 {}", format_bytes(mem.available_bytes)),
                                    &theme,
                                )),
                        ),
                );
            }
            _ => {}
        }

        if let Some(inspection) = scrub_inspection {
            hero_card = hero_card.child(self.render_time_machine_popover(
                &inspection,
                stroke_color,
                &theme,
                cx,
            ));
        }

        // Build per-metric Hardware Detail Deck and Top Consumers / KPI Card
        let (detail_deck, secondary_card): (AnyElement, AnyElement) = match self.metric {
            MetricKind::Cpu => (
                self.render_cpu_detail_deck(&snapshot, &theme, dt, animate_bars, vw)
                    .into_any_element(),
                Self::render_cpu_top_consumers(&snapshot, &theme, vw, is_xl).into_any_element(),
            ),
            MetricKind::Memory => (
                self.render_memory_detail_deck(&snapshot, &theme, dt, animate_bars, vw)
                    .into_any_element(),
                Self::render_memory_top_consumers(&snapshot, &theme, vw, is_xl).into_any_element(),
            ),
            MetricKind::Gpu => (
                self.render_gpu_detail_deck(&snapshot, &theme, dt, animate_bars, vw)
                    .into_any_element(),
                Self::render_gpu_top_consumers(&snapshot, &theme, vw, is_xl).into_any_element(),
            ),
            MetricKind::Disk => (
                self.render_disk_detail_deck(&snapshot, denom, &theme, dt, animate_bars, vw)
                    .into_any_element(),
                Self::render_disk_top_consumers(&snapshot, &theme, vw, is_xl).into_any_element(),
            ),
            MetricKind::Network => (
                self.render_network_detail_deck(&snapshot, denom, &theme, dt, animate_bars, vw)
                    .into_any_element(),
                Self::render_network_kpi_card(&snapshot, &theme, vw, is_xl).into_any_element(),
            ),
        };

        // Strict Frame-Paced Zero-Idle Budget:
        // Never spin uncapped at 144Hz/240Hz Mailbox; pace streaming strictly to 30Hz/60Hz
        // (or 30Hz for the 180ms metric morph only), and request ZERO frames in Eco1Hz steady state!
        if can_animate {
            if let Some(fps) = target_fps {
                let frame_ms = (1000 / u64::from(fps.max(1))).clamp(16, 33);
                self.schedule_paced_frame(frame_ms, cx);
            } else if morph_in_progress {
                self.schedule_paced_frame(33, cx);
            } else {
                self.frame_pace_task = None;
            }
        } else {
            self.frame_pace_task = None;
        }

        // 2D Responsive Bento Cockpit (XL 2-column vs L/M/S single-column scroll)
        let controls = self.render_controls(&theme, is_narrow, cx);

        if is_xl {
            let right_col_w = if is_ultra_wide { 520.0 } else { 460.0 };
            div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(controls)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_row()
                        .gap(px(14.0))
                        .child(
                            div()
                                .id("perf-xl-left-scroll")
                                .flex_1()
                                .min_w(px(520.0))
                                .h_full()
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(px(12.0))
                                .child(hero_card)
                                .child(secondary_card),
                        )
                        .child(
                            div()
                                .id("perf-xl-right-scroll")
                                .w(px(right_col_w))
                                .flex_shrink_0()
                                .h_full()
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(px(12.0))
                                .child(detail_deck),
                        ),
                )
                .into_any_element()
        } else {
            div()
                .id("perf-scroll")
                .size_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(controls)
                .child(hero_card)
                .child(detail_deck)
                .child(secondary_card)
                .into_any_element()
        }
    }
}
