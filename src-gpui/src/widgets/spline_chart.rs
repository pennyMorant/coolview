use std::f32::consts::TAU;
use std::sync::{Arc, Mutex};

use gpui_kit::{
    Bounds, Hsla, IntoElement, PathBuilder, Point, Size, Styled, canvas, fill, hsla, px,
};

use crate::widgets::anim::{
    clip_polyline_x, downsample_for_width, paint_filled_circle, paint_stroked_circle,
    sample_polyline_y_at_x,
};
use crate::widgets::mini_sparkline::monotone_cubic_subdivide;

/// Shared horizontal chart bounds `(origin_x_px, width_px)` used to map pointer X coordinates
/// to a `[0.0, 1.0]` hover ratio for Time-Machine scrubbing.
pub type ChartBoundsHandle = Arc<Mutex<(f32, f32)>>;

pub fn new_chart_bounds_handle() -> ChartBoundsHandle {
    Arc::new(Mutex::new((0.0, 1.0)))
}

pub fn pointer_x_to_ratio(bounds: &ChartBoundsHandle, pointer_x_px: f32) -> Option<f32> {
    let guard = bounds.lock().ok()?;
    let (origin_x, width) = *guard;
    if width <= 1.0 {
        return None;
    }
    let ratio = (pointer_x_px - origin_x) / width;
    if (0.0..=1.0).contains(&ratio) {
        Some(ratio)
    } else {
        None
    }
}

pub struct SplineChartConfig {
    pub values: Vec<f32>,
    pub max_value: f32,
    pub stroke_color: Hsla,
    pub fill_color: Hsla,
    pub grid_color: Hsla,
    pub crosshair_color: Hsla,
    /// Optional `[0.0, 1.0]` normalized cursor position for Time-Machine hover scrubbing.
    pub hover_ratio: Option<f32>,
    /// Sub-frame horizontal interpolation phase `[0.0, 1.0)` when adaptive high-refresh is active.
    pub subframe_phase: f32,
    /// Only true when PerformanceView is active, window focused, not frozen, and on AC power.
    pub high_refresh: bool,
    /// Fixed pixel height when `Some(h)`, or elastic `size_full()` filling parent when `None`.
    pub height_px: Option<f32>,
    pub bounds_handle: ChartBoundsHandle,
}

/// GPU-accelerated glowing spline area chart with hairline guides, seamless `N + 1`
/// high-refresh sub-frame oscilloscope streaming, live leading-edge beacon, and
/// interactive Time-Machine hover crosshair.
pub fn spline_chart(cfg: SplineChartConfig) -> impl IntoElement {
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
            if width <= 4.0 || height <= 4.0 {
                return;
            }

            // Symmetric 10px vertical padding ensures neither the 2.0px stroke, 3.0px glow,
            // 7.2px hover beacon, nor 8.5px pulsing live halo clip at 0% or 100%.
            let pad_top = 10.0_f32.min((height * 0.25).max(4.0));
            let pad_bottom = 10.0_f32.min((height * 0.25).max(4.0));
            let snapped_left = left.round();
            let snapped_width = width.round().max(1.0);
            let snapped_top = (top + pad_top).round();
            let bottom_y = (top + height - pad_bottom).round();
            let usable_h = (bottom_y - snapped_top).max(1.0);
            let snapped_usable_h = usable_h.round().max(1.0);

            // 1. Hairline horizontal guides (25%, 50%, 75%) + subtle 0% baseline + faint vertical quarter guides
            let v_grid_color = hsla(
                cfg.grid_color.h,
                cfg.grid_color.s,
                cfg.grid_color.l,
                cfg.grid_color.a * 0.5,
            );
            for step in 1..=3 {
                let frac = step as f32 / 4.0;
                let y = (snapped_top + frac * usable_h).round();
                window.paint_quad(fill(
                    Bounds::new(
                        Point::new(px(snapped_left), px(y)),
                        Size::new(px(snapped_width), px(1.0)),
                    ),
                    cfg.grid_color,
                ));

                let x = (left + frac * width).round();
                window.paint_quad(fill(
                    Bounds::new(
                        Point::new(px(x), px(snapped_top)),
                        Size::new(px(1.0), px(snapped_usable_h)),
                    ),
                    v_grid_color,
                ));
            }
            // Subtle 0% baseline quad at bottom_y
            window.paint_quad(fill(
                Bounds::new(
                    Point::new(px(snapped_left), px(bottom_y)),
                    Size::new(px(snapped_width), px(1.0)),
                ),
                hsla(
                    cfg.grid_color.h,
                    cfg.grid_color.s,
                    cfg.grid_color.l,
                    (cfg.grid_color.a * 1.35).min(1.0),
                ),
            ));

            if cfg.values.len() < 2 {
                return;
            }

            let max_val = cfg.max_value.max(1e-3);
            let max_points = ((width / 4.5).round() as usize).clamp(48, 180);
            let sampled = downsample_for_width(&cfg.values, max_points);
            let n = sampled.len();
            if n < 2 {
                return;
            }
            let streaming_n_plus_1 = cfg.high_refresh
                && cfg.hover_ratio.is_none()
                && n >= 3
                && cfg.values.len() <= max_points;

            let raw_pts: Vec<(f32, f32)> = if streaming_n_plus_1 {
                // Seamless N + 1 sliding window:
                // Map (n - 2) intervals across width so sample n - 1 enters smoothly from
                // left + width + step_x -> left + width as phase advances 0.0 -> 1.0,
                // while sample 0 glides off left -> left - step_x without edge bunching.
                let step_x = width / (n - 2) as f32;
                let phase = cfg.subframe_phase.clamp(0.0, 1.0);
                sampled
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let x = left + (i as f32 - phase) * step_x;
                        let norm = (*v / max_val).clamp(0.0, 1.0);
                        let y = snapped_top + (1.0 - norm) * usable_h;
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
                        let y = snapped_top + (1.0 - norm) * usable_h;
                        (x, y)
                    })
                    .collect()
            };

            let subdivided = monotone_cubic_subdivide(&raw_pts, 3);
            let smooth_pts = clip_polyline_x(&subdivided, left, left + width);
            if smooth_pts.len() < 2 {
                return;
            }

            // 2. 3-layer vertical depth gradient under the curve (base 0.04 -> mid ~0.10 -> top ~0.20)
            let first = smooth_pts[0];
            let last = *smooth_pts.last().unwrap();

            let base_fill_color = hsla(cfg.fill_color.h, cfg.fill_color.s, cfg.fill_color.l, 0.04);
            let mut base_builder = PathBuilder::fill();
            base_builder.move_to(Point::new(px(first.0), px(bottom_y)));
            for &(x, y) in &smooth_pts {
                base_builder.line_to(Point::new(px(x), px(y)));
            }
            base_builder.line_to(Point::new(px(last.0), px(bottom_y)));
            base_builder.close();
            if let Ok(path) = base_builder.build() {
                window.paint_path(path, base_fill_color);
            }

            for (depth_frac, band_alpha) in [(0.56_f32, 0.06_f32), (0.24_f32, 0.11_f32)] {
                let band_color = hsla(
                    cfg.fill_color.h,
                    cfg.fill_color.s,
                    cfg.fill_color.l,
                    band_alpha,
                );
                let mut band_builder = PathBuilder::fill();
                band_builder.move_to(Point::new(px(first.0), px(first.1)));
                for &(x, y) in smooth_pts.iter().skip(1) {
                    band_builder.line_to(Point::new(px(x), px(y)));
                }
                for &(x, y) in smooth_pts.iter().rev() {
                    let band_y = y + (bottom_y - y) * depth_frac;
                    band_builder.line_to(Point::new(px(x), px(band_y)));
                }
                band_builder.close();
                if let Ok(path) = band_builder.build() {
                    window.paint_path(path, band_color);
                }
            }

            // 3. Subtle 3.0px outer halo at 0.10 alpha
            let halo_stroke_color = hsla(
                cfg.stroke_color.h,
                cfg.stroke_color.s,
                cfg.stroke_color.l,
                0.10,
            );
            let mut glow_builder = PathBuilder::stroke(px(3.0));
            glow_builder.move_to(Point::new(px(first.0), px(first.1)));
            for &(x, y) in smooth_pts.iter().skip(1) {
                glow_builder.line_to(Point::new(px(x), px(y)));
            }
            if let Ok(path) = glow_builder.build() {
                window.paint_path(path, halo_stroke_color);
            }

            // 4. Crisp 2.0px primary spline stroke
            let mut stroke_builder = PathBuilder::stroke(px(2.0));
            stroke_builder.move_to(Point::new(px(first.0), px(first.1)));
            for &(x, y) in smooth_pts.iter().skip(1) {
                stroke_builder.line_to(Point::new(px(x), px(y)));
            }
            if let Ok(path) = stroke_builder.build() {
                window.paint_path(path, cfg.stroke_color);
            }

            // 5. Live Leading-Edge Beacon OR Time-Machine Hover Crosshair Pill Dot
            if let Some(ratio) = cfg.hover_ratio {
                let r = ratio.clamp(0.0, 1.0);
                let cx_pos = left + r * width;

                // Crisp 1.0px pixel-aligned vertical crosshair line (balanced contrast in Light & Dark)
                let v_guide_color = hsla(
                    cfg.crosshair_color.h,
                    cfg.crosshair_color.s,
                    cfg.crosshair_color.l,
                    (cfg.crosshair_color.a * 1.45).clamp(0.42, 0.72),
                );
                let snapped_cx = cx_pos.round().clamp(
                    snapped_left,
                    (snapped_left + snapped_width - 1.0).max(snapped_left),
                );
                window.paint_quad(fill(
                    Bounds::new(
                        Point::new(px(snapped_cx), px(snapped_top)),
                        Size::new(px(1.0), px(snapped_usable_h)),
                    ),
                    v_guide_color,
                ));

                let dot_y = sample_polyline_y_at_x(&smooth_pts, cx_pos).unwrap_or_else(|| {
                    let idx = ((r * (n - 1) as f32).round() as usize).min(n - 1);
                    raw_pts[idx].1
                });

                // Subtle 1.0px pixel-aligned horizontal tracking guide at hovered Y
                let h_guide_color = hsla(
                    cfg.crosshair_color.h,
                    cfg.crosshair_color.s,
                    cfg.crosshair_color.l,
                    (cfg.crosshair_color.a * 0.85).clamp(0.24, 0.48),
                );
                let snapped_dot_y = dot_y.round().clamp(snapped_top, bottom_y);
                window.paint_quad(fill(
                    Bounds::new(
                        Point::new(px(snapped_left), px(snapped_dot_y)),
                        Size::new(px(snapped_width), px(1.0)),
                    ),
                    h_guide_color,
                ));

                // High-contrast dual-ring tracking dot
                let halo_color = hsla(
                    cfg.stroke_color.h,
                    cfg.stroke_color.s,
                    cfg.stroke_color.l,
                    0.18,
                );
                let ring_fill = hsla(0.0, 0.0, 1.0, 0.96);

                paint_filled_circle(window, cx_pos, dot_y, 7.2, 16, halo_color);
                paint_filled_circle(window, cx_pos, dot_y, 4.8, 16, ring_fill);
                paint_stroked_circle(window, cx_pos, dot_y, 4.8, 1.8, 16, cfg.stroke_color);
                paint_filled_circle(window, cx_pos, dot_y, 2.3, 14, cfg.stroke_color);
            } else {
                let (rx, ry) = last;
                let halo_radius = if cfg.high_refresh {
                    let pulse = (cfg.subframe_phase.clamp(0.0, 1.0) * TAU).sin() * 0.5 + 0.5;
                    5.0 + pulse * 3.5
                } else {
                    5.5
                };
                let halo_color = hsla(
                    cfg.stroke_color.h,
                    cfg.stroke_color.s,
                    cfg.stroke_color.l,
                    0.22,
                );
                let center_highlight = hsla(
                    cfg.stroke_color.h,
                    (cfg.stroke_color.s * 0.32).clamp(0.0, 1.0),
                    0.97,
                    0.95,
                );

                paint_filled_circle(window, rx, ry, halo_radius, 12, halo_color);
                paint_filled_circle(window, rx, ry, 3.2, 12, cfg.stroke_color);
                paint_filled_circle(window, rx, ry, 1.5, 10, center_highlight);
            }
        },
    );
    match height_px {
        Some(h) => el.w_full().h(px(h)),
        None => el.size_full(),
    }
}
