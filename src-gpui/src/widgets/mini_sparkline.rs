use gpui_kit::{Hsla, IntoElement, PathBuilder, Point, Styled, canvas, hsla, px};

use crate::widgets::anim::{clip_polyline_x, downsample_for_width, paint_filled_circle};

/// Compact GPU-accelerated smooth curve with a crisp live leading-edge endpoint dot,
/// used in sidebar Hardware Pulse Cards and the Floating Inspector's 30s per-process trend.
pub fn mini_sparkline(
    values: Vec<f32>,
    max_value: f32,
    stroke_color: Hsla,
    fill_color: Hsla,
    height_px: f32,
) -> impl IntoElement {
    let max_val = max_value.max(1.0);
    canvas(
        move |bounds, _window, _cx| bounds,
        move |bounds, _prepaint, window, _cx| {
            if values.len() < 2 || bounds.size.width <= px(6.0) || bounds.size.height <= px(6.0) {
                return;
            }

            let left: f32 = bounds.origin.x.into();
            let top: f32 = bounds.origin.y.into();
            let width: f32 = bounds.size.width.into();
            let height: f32 = bounds.size.height.into();
            let pad_y = 3.0_f32;
            let pad_right = 3.0_f32;
            let usable_w = (width - pad_right).max(1.0);
            let usable_h = (height - pad_y * 2.0).max(1.0);

            let sampled = downsample_for_width(&values, 48);
            let n = sampled.len();
            if n < 2 {
                return;
            }
            let raw_pts: Vec<(f32, f32)> = sampled
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let t = i as f32 / (n - 1) as f32;
                    let x = left + t * usable_w;
                    let norm = (*v / max_val).clamp(0.0, 1.0);
                    let y = top + pad_y + (1.0 - norm) * usable_h;
                    (x, y)
                })
                .collect();

            let subdivided = catmull_rom_subdivide(&raw_pts, 2);
            let smooth_pts = clip_polyline_x(&subdivided, left, left + usable_w);
            if smooth_pts.len() < 2 {
                return;
            }

            // Area fill
            let mut fill_builder = PathBuilder::fill();
            let first = smooth_pts[0];
            let last = *smooth_pts.last().unwrap();
            let bottom_y = top + height;
            fill_builder.move_to(Point::new(px(first.0), px(bottom_y)));
            for &(x, y) in &smooth_pts {
                fill_builder.line_to(Point::new(px(x), px(y)));
            }
            fill_builder.line_to(Point::new(px(last.0), px(bottom_y)));
            fill_builder.close();
            if let Ok(path) = fill_builder.build() {
                window.paint_path(path, fill_color);
            }

            // Stroke curve
            let mut stroke_builder = PathBuilder::stroke(px(1.6));
            stroke_builder.move_to(Point::new(px(first.0), px(first.1)));
            for &(x, y) in smooth_pts.iter().skip(1) {
                stroke_builder.line_to(Point::new(px(x), px(y)));
            }
            if let Ok(path) = stroke_builder.build() {
                window.paint_path(path, stroke_color);
            }

            // Crisp 2.4px live right-edge endpoint dot + subtle soft halo
            let halo_color = hsla(stroke_color.h, stroke_color.s, stroke_color.l, 0.20);
            paint_filled_circle(window, last.0, last.1, 4.0, 10, halo_color);
            paint_filled_circle(window, last.0, last.1, 2.4, 12, stroke_color);
        },
    )
    .w_full()
    .h(px(height_px))
}

/// Catmull-Rom spline subdivision producing smooth polyline points without
/// depending on specific Bezier control-point argument ordering.
pub(crate) fn catmull_rom_subdivide(
    pts: &[(f32, f32)],
    steps_per_segment: usize,
) -> Vec<(f32, f32)> {
    if pts.len() < 2 {
        return pts.to_vec();
    }
    let steps = steps_per_segment.max(1);
    let mut out = Vec::with_capacity((pts.len() - 1) * steps + 1);
    out.push(pts[0]);

    for i in 0..(pts.len() - 1) {
        let p0 = if i == 0 { pts[0] } else { pts[i - 1] };
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = if i + 2 < pts.len() {
            pts[i + 2]
        } else {
            pts[pts.len() - 1]
        };

        for s in 1..=steps {
            let t = s as f32 / steps as f32;
            let t2 = t * t;
            let t3 = t2 * t;

            let x = 0.5
                * ((2.0 * p1.0)
                    + (-p0.0 + p2.0) * t
                    + (2.0 * p0.0 - 5.0 * p1.0 + 4.0 * p2.0 - p3.0) * t2
                    + (-p0.0 + 3.0 * p1.0 - 3.0 * p2.0 + p3.0) * t3);
            let y = 0.5
                * ((2.0 * p1.1)
                    + (-p0.1 + p2.1) * t
                    + (2.0 * p0.1 - 5.0 * p1.1 + 4.0 * p2.1 - p3.1) * t2
                    + (-p0.1 + 3.0 * p1.1 - 3.0 * p2.1 + p3.1) * t3);
            out.push((x, y));
        }
    }
    out
}
