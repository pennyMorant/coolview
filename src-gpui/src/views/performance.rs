use coolview_view_logic::{
    MetricKind, ScrubInspection, TimeRange, build_metric_series, format_bps, format_bytes,
    format_freq_mhz, format_pct, scrub_history_at_ratio,
};
use gpui_kit::{
    Context, FontWeight, Hsla, InteractiveElement, IntoElement, MouseMoveEvent, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::state::TelemetryEntity;
use crate::theme::ThemePalette;
use crate::widgets::micro_bar::micro_bar;
use crate::widgets::spline_chart::{
    ChartBoundsHandle, SplineChartConfig, new_chart_bounds_handle, pointer_x_to_ratio, spline_chart,
};

pub struct PerformanceView {
    telemetry: TelemetryEntity,
    metric: MetricKind,
    range: TimeRange,
    hover_ratio: Option<f32>,
    chart_bounds: ChartBoundsHandle,
}

impl PerformanceView {
    pub fn new(telemetry: TelemetryEntity) -> Self {
        Self {
            telemetry,
            metric: MetricKind::Cpu,
            range: TimeRange::Live60s,
            hover_ratio: None,
            chart_bounds: new_chart_bounds_handle(),
        }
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

    fn render_controls(&self, theme: &ThemePalette, cx: &mut Context<Self>) -> impl IntoElement {
        let metrics = [
            (MetricKind::Cpu, "CPU"),
            (MetricKind::Memory, "内存"),
            (MetricKind::Gpu, "GPU"),
            (MetricKind::Disk, "磁盘 I/O"),
            (MetricKind::Network, "网络"),
        ];

        let ranges = [
            (TimeRange::Live60s, "实时 60s"),
            (TimeRange::Min15, "15m"),
            (TimeRange::Hour1, "1h"),
            (TimeRange::Hour24, "24h"),
        ];

        let active_metric = self.metric;
        let active_range = self.range;

        div()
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
                    .gap(px(2.0))
                    .p(px(3.0))
                    .rounded(px(10.0))
                    .bg(theme.pill_track_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .children(metrics.into_iter().enumerate().map(|(idx, (m, label))| {
                        let active = active_metric == m;
                        div()
                            .id(("perf-metric-pill", idx))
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
                                this.metric = m;
                                this.hover_ratio = None;
                                cx.notify();
                            }))
                            .child(label)
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .p(px(3.0))
                    .rounded(px(10.0))
                    .bg(theme.pill_track_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .children(ranges.into_iter().enumerate().map(|(idx, (r, label))| {
                        let active = active_range == r;
                        div()
                            .id(("perf-range-pill", idx))
                            .px(px(11.0))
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
                                this.range = r;
                                this.hover_ratio = None;
                                cx.notify();
                            }))
                            .child(label)
                    })),
            )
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
            .rounded(px(12.0))
            .bg(theme.floating_card_bg)
            .border_1()
            .border_color(theme.border_strong)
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
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .text_size(px(10.0))
                            .text_color(theme.text_muted)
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
                        .rounded(px(8.0))
                        .bg(theme.surface_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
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
}

impl Render for PerformanceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.telemetry.read(cx);
        let theme = ThemePalette::from_dark(state.dark_mode);
        let snapshot = state.latest.clone();
        let high_refresh = state.should_use_high_refresh(window.is_window_active());
        let subframe_phase = state.subframe_phase();

        let (stroke_color, fill_color) = Self::metric_colors(self.metric, &theme);

        let now_ms = snapshot.timestamp_ms;
        let series = build_metric_series(&state.history_cache, self.metric, self.range, now_ms);
        let values: Vec<f32> = series.iter().map(|s| s.raw_value).collect();
        let max_value = match self.metric {
            MetricKind::Cpu | MetricKind::Memory | MetricKind::Gpu => 100.0,
            MetricKind::Disk | MetricKind::Network => {
                values.iter().copied().fold(1024.0_f32 * 1024.0, f32::max) * 1.15
            }
        };

        let scrub_inspection = self.hover_ratio.and_then(|ratio| {
            scrub_history_at_ratio(&state.history_cache, self.metric, self.range, now_ms, ratio)
        });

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
                (
                    "处理器总负载 (CPU)",
                    format_pct(snapshot.cpu.total_pct),
                    format!(
                        "{}{temp}{power} · Load {:.2} {:.2} {:.2}",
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
                    .map(|z| {
                        format!(
                            " · ZRAM {} ({:.1}x)",
                            format_bytes(z.compr_data_bytes),
                            z.compression_ratio()
                        )
                    })
                    .unwrap_or_default();
                let pct = if snapshot.memory.total_bytes > 0 {
                    (snapshot.memory.used_bytes as f32 / snapshot.memory.total_bytes as f32) * 100.0
                } else {
                    0.0
                };
                (
                    "内存与 ZRAM 压缩池",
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
                    (
                        "图形处理器 (GPU)",
                        format_pct(gpu.busy_pct),
                        format!(
                            "{} · VRAM {} / {}",
                            gpu.name,
                            format_bytes(gpu.vram_used_bytes),
                            format_bytes(gpu.vram_total_bytes)
                        ),
                    )
                } else {
                    ("图形处理器 (GPU)", "N/A".into(), "未检测到活跃 GPU".into())
                }
            }
            MetricKind::Disk => (
                "磁盘吞吐速率 (Disk I/O)",
                format_bps(snapshot.total_disk_bps()),
                format!("活跃块设备数: {}", snapshot.disks.len()),
            ),
            MetricKind::Network => (
                "网络总吞吐 (RX + TX)",
                format_bps(snapshot.total_net_rx_bps() + snapshot.total_net_tx_bps()),
                format!(
                    "下行 {} · 上行 {}",
                    format_bps(snapshot.total_net_rx_bps()),
                    format_bps(snapshot.total_net_tx_bps())
                ),
            ),
        };

        let bounds_for_move = self.chart_bounds.clone();

        let mut hero_card = div()
            .p(px(16.0))
            .rounded(px(14.0))
            .bg(theme.surface_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .gap(px(12.0))
            // Hero metric header
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_secondary)
                                    .child(hero_title),
                            )
                            .child(
                                div()
                                    .text_size(px(30.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .child(hero_value),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .child(hero_meta),
                            ),
                    )
                    .child(
                        div()
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded_full()
                            .bg(if high_refresh {
                                theme.status_healthy_bg
                            } else {
                                theme.pill_track_bg
                            })
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if high_refresh {
                                theme.status_healthy
                            } else {
                                theme.text_muted
                            })
                            .child(if high_refresh {
                                "⚡ 自适应高刷 (AC)"
                            } else {
                                "🍃 1Hz 省电驱动"
                            }),
                    ),
            )
            // Interactive GPU Spline Chart with hover tracking
            .child(
                div()
                    .id("performance-spline-surface")
                    .w_full()
                    .rounded(px(10.0))
                    .bg(theme.pill_track_bg)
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
                        values,
                        max_value,
                        stroke_color,
                        fill_color,
                        grid_color: theme.grid_line,
                        crosshair_color: theme.border_strong,
                        hover_ratio: self.hover_ratio,
                        subframe_phase,
                        high_refresh,
                        height_px: 210.0,
                        bounds_handle: self.chart_bounds.clone(),
                    })),
            );

        if let Some(inspection) = scrub_inspection {
            hero_card = hero_card.child(self.render_time_machine_popover(
                &inspection,
                stroke_color,
                &theme,
                cx,
            ));
        }

        // Multi-core load pill grid
        let core_grid = div()
            .p(px(14.0))
            .rounded(px(14.0))
            .bg(theme.surface_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child(format!(
                                "逻辑核心负载均衡 ({} 核)",
                                snapshot.cpu.cores.len()
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child("悬停上方曲线可原地回看历史 Top-3 进程"),
                    ),
            )
            .child(div().flex().flex_row().flex_wrap().gap(px(8.0)).children(
                snapshot.cpu.cores.iter().map(|core| {
                    let color = theme.core_load_color(core.usage_pct);
                    div()
                        .w(px(106.0))
                        .p(px(8.0))
                        .rounded(px(9.0))
                        .bg(theme.surface_elevated)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .justify_between()
                                .text_size(px(11.0))
                                .child(
                                    div()
                                        .text_color(theme.text_muted)
                                        .child(format!("C{:02}", core.index)),
                                )
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child(format!("{:.0}%", core.usage_pct)),
                                ),
                        )
                        .child(micro_bar(
                            (core.usage_pct / 100.0).clamp(0.0, 1.0),
                            color,
                            theme.pill_track_bg,
                            88.0,
                        ))
                }),
            ));

        div()
            .id("performance-view-scroll")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(self.render_controls(&theme, cx))
            .child(hero_card)
            .child(core_grid)
    }
}
