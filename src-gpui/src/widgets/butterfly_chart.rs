use std::f32::consts::TAU;

use gpui_kit::{
    Bounds, Hsla, IntoElement, PathBuilder, Point, Size, Styled, canvas, fill, hsla, px,
};

use crate::widgets::anim::{
    clip_polyline_x, downsample_for_width, paint_filled_circle, paint_stroked_circle,
    sample_polyline_y_at_x,
};
use crate::widgets::mini_sparkline::monotone_cubic_subdivide;
use crate::widgets::spline_chart::ChartBoundsHandle;

pub struct ButterflyChartConfig {
    /// Upward series (e.g. Disk Read bps or Network RX bps).
    pub top_values: Vec<f32>,
    /// Downward series (e.g. Disk Write bps or Network TX bps).
    pub bottom_values: Vec<f32>,
    /// Independent vertical peak for the upward wing.
    pub top_max_value: f32,
    /// Independent vertical peak for the downward wing.
    pub bottom_max_value: f32,
    pub top_stroke: Hsla,
    pub top_fill: Hsla,
    pub bottom_stroke: Hsla,
    pub bottom_fill: Hsla,
    pub grid_color: Hsla,
    pub crosshair_color: Hsla,
    pub hover_ratio: Option<f32>,
    pub subframe_phase: f32,
    pub high_refresh: bool,
    pub fixed_slots: Option<usize>,
    pub height_px: Option<f32>,
    pub bounds_handle: ChartBoundsHandle,
}

/// GPU-accelerated Mirrored Butterfly / Diverging Area Chart with center `0` baseline:
/// - Upward wing: Disk Read / Network Download (RX)
/// - Downward wing: Disk Write / Network Upload (TX)
///
/// Supports seamless `N + 1` sub-frame streaming, dual leading-edge beacons, and
/// synchronized Time-Machine hover crosshair dots on both wings.
pub fn butterfly_chart(cfg: ButterflyChartConfig) -> impl IntoElement {
    let bounds_handle = cfg.bounds_handle.clone();
    let height_px = cfg.height_px;

    let el = canvas(
        move |bounds, _window, _cx| {
            let origin_x: f32 = bounds.origin.x.into();
            let width: f32 = bounds.size.width.into();
            if let Ok(mut guard) = bounds_handle.lock() {
                *guard = (origin_x, width.max(1.0));
            }
            bounds
        },
        move |bounds, _prepaint, window, _cx| {
            let left: f32 = bounds.origin.x.into();
            let top: f32 = bounds.origin.y.into();
            let width: f32 = bounds.size.width.into();
            let height: f32 = bounds.size.height.into();
            if width <= 4.0 || height <= 8.0 {
                return;
            }

            let pad_y = 10.0_f32.min((height * 0.16).max(4.0));
            let snapped_left = left.round();
            let snapped_width = width.round().max(1.0);
            let snapped_top = (top + pad_y).round();
            let snapped_bottom = (top + height - pad_y).round();
            let total_h = (snapped_bottom - snapped_top).max(2.0);
            let mid_y = (snapped_top + total_h * 0.5).round();
            let half_h = ((mid_y - snapped_top).min(snapped_bottom - mid_y)).max(1.0);

            // 1. Subtle symmetric guides (50% top & bottom + faint vertical quarters) + crisp center 0 baseline
            let v_grid_color = hsla(
                cfg.grid_color.h,
                cfg.grid_color.s,
                cfg.grid_color.l,
                cfg.grid_color.a * 0.48,
            );
            for step in 1..=3 {
                let frac = step as f32 / 4.0;
                let x = (left + frac * width).round();
                window.paint_quad(fill(
                    Bounds::new(
                        Point::new(px(x), px(snapped_top)),
                        Size::new(px(1.0), px(total_h.round().max(1.0))),
                    ),
                    v_grid_color,
                ));
            }
            for guide_y in [
                (mid_y - half_h * 0.5).round(),
                (mid_y + half_h * 0.5).round(),
            ] {
                window.paint_quad(fill(
                    Bounds::new(
                        Point::new(px(snapped_left), px(guide_y)),
                        Size::new(px(snapped_width), px(1.0)),
                    ),
                    cfg.grid_color,
                ));
            }
            // Crisp center 0 baseline
            window.paint_quad(fill(
                Bounds::new(
                    Point::new(px(snapped_left), px(mid_y)),
                    Size::new(px(snapped_width), px(1.0)),
                ),
                hsla(
                    cfg.grid_color.h,
                    cfg.grid_color.s,
                    cfg.grid_color.l,
                    (cfg.grid_color.a * 1.85).clamp(0.14, 0.36),
                ),
            ));

            let max_points = ((width / 4.5).round() as usize).clamp(48, 180);

            let build_wing = |values: &[f32], wing_max: f32, upward: bool| -> Vec<(f32, f32)> {
                if values.len() < 2 {
                    return Vec::new();
                }
                let sampled = downsample_for_width(values, max_points);
                let n = sampled.len();
                if n < 2 {
                    return Vec::new();
                }
                let max_val = wing_max.max(1e-3);
                // Offset 1px from center 0 divider so top (RX/Read) and bottom (TX/Write)
                // strokes never overlap or obscure each other even at 0 B/s idle.
                let wing_base_y = if upward { mid_y - 1.0 } else { mid_y + 1.0 };
                let wing_h = (half_h - 1.0).max(1.0);
                let raw_pts: Vec<(f32, f32)> = if let Some(slots) = cfg.fixed_slots
                    && values.len() <= max_points
                {
                    let step_x = width / slots.max(2) as f32;
                    let phase = if cfg.high_refresh && cfg.hover_ratio.is_none() && n >= 3 {
                        cfg.subframe_phase.clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    sampled
                        .iter()
                        .enumerate()
                        .map(|(i, v)| {
                            let k = (n - 1 - i) as f32;
                            let x = left + width - (k - 1.0 + phase) * step_x;
                            let norm = (*v / max_val).clamp(0.0, 1.0);
                            let y = if upward {
                                wing_base_y - norm * wing_h
                            } else {
                                wing_base_y + norm * wing_h
                            };
                            (x, y)
                        })
                        .collect()
                } else {
                    let step_x = width / (n - 1) as f32;
                    sampled
                        .iter()
                        .enumerate()
                        .map(|(i, v)| {
                            let x = left + i as f32 * step_x;
                            let norm = (*v / max_val).clamp(0.0, 1.0);
                            let y = if upward {
                                wing_base_y - norm * wing_h
                            } else {
                                wing_base_y + norm * wing_h
                            };
                            (x, y)
                        })
                        .collect()
                };
                let subdivided = monotone_cubic_subdivide(&raw_pts, 3);
                clip_polyline_x(&subdivided, left, left + width)
            };

            let paint_wing = |window: &mut gpui_kit::Window,
                              pts: &[(f32, f32)],
                              wing_base_y: f32,
                              stroke_color: Hsla,
                              fill_color: Hsla| {
                if pts.len() < 2 {
                    return;
                }
                let first = pts[0];
                let last = *pts.last().unwrap();

                // Base depth fill toward wing baseline
                let mut base_builder = PathBuilder::fill();
                base_builder.move_to(Point::new(px(first.0), px(wing_base_y)));
                for &(x, y) in pts {
                    base_builder.line_to(Point::new(px(x), px(y)));
                }
                base_builder.line_to(Point::new(px(last.0), px(wing_base_y)));
                base_builder.close();
                if let Ok(path) = base_builder.build() {
                    window.paint_path(path, hsla(fill_color.h, fill_color.s, fill_color.l, 0.06));
                }

                // Bright crest band near the curve
                let mut band_builder = PathBuilder::fill();
                band_builder.move_to(Point::new(px(first.0), px(first.1)));
                for &(x, y) in pts.iter().skip(1) {
                    band_builder.line_to(Point::new(px(x), px(y)));
                }
                for &(x, y) in pts.iter().rev() {
                    let band_y = y + (wing_base_y - y) * 0.42;
                    band_builder.line_to(Point::new(px(x), px(band_y)));
                }
                band_builder.close();
                if let Ok(path) = band_builder.build() {
                    window.paint_path(path, hsla(fill_color.h, fill_color.s, fill_color.l, 0.13));
                }

                // Subtle outer halo
                let mut glow_builder = PathBuilder::stroke(px(2.8));
                glow_builder.move_to(Point::new(px(first.0), px(first.1)));
                for &(x, y) in pts.iter().skip(1) {
                    glow_builder.line_to(Point::new(px(x), px(y)));
                }
                if let Ok(path) = glow_builder.build() {
                    window.paint_path(
                        path,
                        hsla(stroke_color.h, stroke_color.s, stroke_color.l, 0.11),
                    );
                }

                // Crisp primary stroke
                let mut stroke_builder = PathBuilder::stroke(px(1.85));
                stroke_builder.move_to(Point::new(px(first.0), px(first.1)));
                for &(x, y) in pts.iter().skip(1) {
                    stroke_builder.line_to(Point::new(px(x), px(y)));
                }
                if let Ok(path) = stroke_builder.build() {
                    window.paint_path(path, stroke_color);
                }
            };

            let top_pts = build_wing(&cfg.top_values, cfg.top_max_value, true);
            let bottom_pts = build_wing(&cfg.bottom_values, cfg.bottom_max_value, false);
            paint_wing(window, &top_pts, mid_y - 1.0, cfg.top_stroke, cfg.top_fill);
            paint_wing(
                window,
                &bottom_pts,
                mid_y + 1.0,
                cfg.bottom_stroke,
                cfg.bottom_fill,
            );

            // Hover crosshair or dual live leading-edge beacons
            if let Some(ratio) = cfg.hover_ratio {
                let r = ratio.clamp(0.0, 1.0);
                let cx_pos = left + r * width;
                let snapped_cx = cx_pos.round().clamp(
                    snapped_left,
                    (snapped_left + snapped_width - 1.0).max(snapped_left),
                );
                let v_guide_color = hsla(
                    cfg.crosshair_color.h,
                    cfg.crosshair_color.s,
                    cfg.crosshair_color.l,
                    (cfg.crosshair_color.a * 1.45).clamp(0.42, 0.72),
                );
                window.paint_quad(fill(
                    Bounds::new(
                        Point::new(px(snapped_cx), px(snapped_top)),
                        Size::new(px(1.0), px(total_h.round().max(1.0))),
                    ),
                    v_guide_color,
                ));

                let ring_fill = hsla(0.0, 0.0, 1.0, 0.96);
                for (pts, color) in [(&top_pts, cfg.top_stroke), (&bottom_pts, cfg.bottom_stroke)] {
                    if let Some(dot_y) = sample_polyline_y_at_x(pts, cx_pos) {
                        paint_filled_circle(
                            window,
                            cx_pos,
                            dot_y,
                            6.4,
                            14,
                            hsla(color.h, color.s, color.l, 0.20),
                        );
                        paint_filled_circle(window, cx_pos, dot_y, 4.2, 14, ring_fill);
                        paint_stroked_circle(window, cx_pos, dot_y, 4.2, 1.6, 14, color);
                        paint_filled_circle(window, cx_pos, dot_y, 2.0, 12, color);
                    }
                }
            } else {
                let halo_radius = if cfg.high_refresh {
                    let pulse = (cfg.subframe_phase.clamp(0.0, 1.0) * TAU).sin() * 0.5 + 0.5;
                    4.6 + pulse * 3.0
                } else {
                    5.0
                };
                for (pts, color) in [(&top_pts, cfg.top_stroke), (&bottom_pts, cfg.bottom_stroke)] {
                    if let Some(&(rx, ry)) = pts.last() {
                        paint_filled_circle(
                            window,
                            rx,
                            ry,
                            halo_radius,
                            12,
                            hsla(color.h, color.s, color.l, 0.22),
                        );
                        paint_filled_circle(window, rx, ry, 2.9, 12, color);
                        paint_filled_circle(
                            window,
                            rx,
                            ry,
                            1.3,
                            10,
                            hsla(color.h, (color.s * 0.32).clamp(0.0, 1.0), 0.97, 0.95),
                        );
                    }
                }
            }
        },
    );

    match height_px {
        Some(h) => el.w_full().h(px(h)),
        None => el.size_full(),
    }
}
