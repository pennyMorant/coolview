use std::sync::{Arc, Mutex};

use gpui_kit::{Hsla, IntoElement, PathBuilder, Point, Styled, canvas, px};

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
    pub height_px: f32,
    pub bounds_handle: ChartBoundsHandle,
}

/// GPU-accelerated glowing spline area chart with hairline guides, adaptive high-refresh
/// sub-frame horizontal scrolling, and interactive hover crosshair for Time-Machine scrubbing.
pub fn spline_chart(cfg: SplineChartConfig) -> impl IntoElement {
    let bounds_handle = cfg.bounds_handle.clone();
    let height_px = cfg.height_px;

    canvas(
        move |bounds, _window, _cx| {
            let origin_x: f32 = bounds.origin.x.into();
            let width: f32 = bounds.size.width.into();
            if let Ok(mut guard) = bounds_handle.lock() {
                *guard = (origin_x, width.max(1.0));
            }
            bounds
        },
        move |bounds, _prepaint, window, _cx| {
            if cfg.high_refresh {
                window.request_animation_frame();
            }

            let left: f32 = bounds.origin.x.into();
            let top: f32 = bounds.origin.y.into();
            let width: f32 = bounds.size.width.into();
            let height: f32 = bounds.size.height.into();
            if width <= 4.0 || height <= 4.0 {
                return;
            }

            let pad_top = 8.0_f32;
            let pad_bottom = 6.0_f32;
            let usable_h = (height - pad_top - pad_bottom).max(1.0);

            // 1. Hairline horizontal guides (25%, 50%, 75%)
            for step in 1..=3 {
                let frac = step as f32 / 4.0;
                let y = top + pad_top + frac * usable_h;
                let mut guide = PathBuilder::stroke(px(1.0));
                guide.move_to(Point::new(px(left), px(y)));
                guide.line_to(Point::new(px(left + width), px(y)));
                if let Ok(path) = guide.build() {
                    window.paint_path(path, cfg.grid_color);
                }
            }

            if cfg.values.len() < 2 {
                return;
            }

            let max_val = cfg.max_value.max(1.0);
            let n = cfg.values.len();
            let step_x = width / (n - 1) as f32;
            let phase_shift = if cfg.high_refresh && cfg.hover_ratio.is_none() {
                cfg.subframe_phase.clamp(0.0, 0.99) * step_x
            } else {
                0.0
            };

            let raw_pts: Vec<(f32, f32)> = cfg
                .values
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let x = (left + i as f32 * step_x - phase_shift).clamp(left, left + width);
                    let norm = (*v / max_val).clamp(0.0, 1.0);
                    let y = top + pad_top + (1.0 - norm) * usable_h;
                    (x, y)
                })
                .collect();

            let smooth_pts = catmull_rom_subdivide(&raw_pts, 6);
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

            // 5. Time-Machine vertical hover crosshair + active point highlight
            if let Some(ratio) = cfg.hover_ratio {
                let r = ratio.clamp(0.0, 1.0);
                let cx_pos = left + r * width;

                let mut crosshair = PathBuilder::stroke(px(1.2));
                crosshair.move_to(Point::new(px(cx_pos), px(top + pad_top)));
                crosshair.line_to(Point::new(px(cx_pos), px(bottom_y)));
                if let Ok(path) = crosshair.build() {
                    window.paint_path(path, cfg.crosshair_color);
                }

                // Highlight dot on the curve at the nearest sample index
                let idx = ((r * (n - 1) as f32).round() as usize).min(n - 1);
                let (dot_x, dot_y) = raw_pts[idx];
                let r_outer = 4.5_f32;
                let mut dot = PathBuilder::fill();
                dot.move_to(Point::new(px(dot_x - r_outer), px(dot_y)));
                dot.line_to(Point::new(px(dot_x), px(dot_y - r_outer)));
                dot.line_to(Point::new(px(dot_x + r_outer), px(dot_y)));
                dot.line_to(Point::new(px(dot_x), px(dot_y + r_outer)));
                dot.close();
                if let Ok(path) = dot.build() {
                    window.paint_path(path, cfg.stroke_color);
                }
            }
        },
    )
    .w_full()
    .h(px(height_px))
}
