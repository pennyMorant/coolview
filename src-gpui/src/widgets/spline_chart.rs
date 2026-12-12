use std::f32::consts::TAU;
use std::sync::{Arc, Mutex};

use gpui_kit::{
    Bounds, Hsla, IntoElement, PathBuilder, Point, Size, Styled, canvas, fill, hsla, px,
};

use crate::widgets::anim::{
    clip_polyline_x, downsample_for_width, paint_filled_circle, paint_stroked_circle,
    sample_polyline_y_at_x,
};
use crate::widgets::mini_sparkline::catmull_rom_subdivide;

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

            let pad_top = 10.0_f32;
            let pad_bottom = 8.0_f32;
            let usable_h = (height - pad_top - pad_bottom).max(1.0);

            // 1. Hairline horizontal guides (25%, 50%, 75%) batched as zero-cost instanced quads
            for step in 1..=3 {
                let frac = step as f32 / 4.0;
                let y = top + pad_top + frac * usable_h;
                window.paint_quad(fill(
                    Bounds::new(Point::new(px(left), px(y)), Size::new(px(width), px(1.0))),
                    cfg.grid_color,
                ));
            }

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
                        let y = top + pad_top + (1.0 - norm) * usable_h;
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
                        let y = top + pad_top + (1.0 - norm) * usable_h;
                        (x, y)
                    })
                    .collect()
            };

            let subdivided = catmull_rom_subdivide(&raw_pts, 3);
            let smooth_pts = clip_polyline_x(&subdivided, left, left + width);
            if smooth_pts.len() < 2 {
                return;
            }

            // 2. Translucent area fill underneath curve
            let first = smooth_pts[0];
            let last = *smooth_pts.last().unwrap();
            let bottom_y = top + height - pad_bottom;

            let mut fill_builder = PathBuilder::fill();
            fill_builder.move_to(Point::new(px(first.0), px(bottom_y)));
            for &(x, y) in &smooth_pts {
                fill_builder.line_to(Point::new(px(x), px(y)));
            }
            fill_builder.line_to(Point::new(px(last.0), px(bottom_y)));
            fill_builder.close();
            if let Ok(path) = fill_builder.build() {
                window.paint_path(path, cfg.fill_color);
            }

            // 3. Soft outer glow stroke
            let mut glow_builder = PathBuilder::stroke(px(4.5));
            glow_builder.move_to(Point::new(px(first.0), px(first.1)));
            for &(x, y) in smooth_pts.iter().skip(1) {
                glow_builder.line_to(Point::new(px(x), px(y)));
            }
            if let Ok(path) = glow_builder.build() {
                window.paint_path(path, cfg.fill_color);
            }

            // 4. Crisp primary spline stroke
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

                let mut crosshair = PathBuilder::stroke(px(1.2));
                crosshair.move_to(Point::new(px(cx_pos), px(top + pad_top)));
                crosshair.line_to(Point::new(px(cx_pos), px(bottom_y)));
                if let Ok(path) = crosshair.build() {
                    window.paint_path(path, cfg.crosshair_color);
                }

                let dot_y = sample_polyline_y_at_x(&smooth_pts, cx_pos).unwrap_or_else(|| {
                    let idx = ((r * (n - 1) as f32).round() as usize).min(n - 1);
                    raw_pts[idx].1
                });

                let halo_color = hsla(
                    cfg.stroke_color.h,
                    cfg.stroke_color.s,
                    cfg.stroke_color.l,
                    0.22,
                );
                let ring_fill = hsla(0.0, 0.0, 1.0, 0.94);

                paint_filled_circle(window, cx_pos, dot_y, 6.8, 12, halo_color);
                paint_filled_circle(window, cx_pos, dot_y, 4.6, 12, ring_fill);
                paint_stroked_circle(window, cx_pos, dot_y, 4.6, 1.8, 12, cfg.stroke_color);
                paint_filled_circle(window, cx_pos, dot_y, 2.4, 12, cfg.stroke_color);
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
