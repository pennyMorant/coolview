use gpui_kit::{
    Background, Bounds, Hsla, IntoElement, PathBuilder, Point, Size, Styled, canvas, fill, hsla,
    linear_color_stop, linear_gradient, px,
};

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
            if bounds.size.width <= px(6.0) || bounds.size.height <= px(6.0) {
                return;
            }

            let left: f32 = bounds.origin.x.into();
            let top: f32 = bounds.origin.y.into();
            let width: f32 = bounds.size.width.into();
            let height: f32 = bounds.size.height.into();
            let pad_y = 4.5_f32.min((height * 0.22).max(2.0));
            let pad_right = 5.0_f32.min((width * 0.15).max(2.0));
            let usable_w = (width - pad_right).max(1.0);
            let snapped_top = (top + pad_y).round();
            let baseline_y = (top + height - pad_y).round();
            let usable_h = (baseline_y - snapped_top).max(1.0);

            // Pixel-snapped 1px hairline baseline track so idle cards still read as live instruments.
            let track_col = hsla(stroke_color.h, stroke_color.s, stroke_color.l, 0.14);
            window.paint_quad(fill(
                Bounds::new(
                    Point::new(px(left.round()), px(baseline_y)),
                    Size::new(px(usable_w.round().max(1.0)), px(1.0)),
                ),
                track_col,
            ));

            let effective_values: Vec<f32> = if values.len() >= 2 {
                values.clone()
            } else if let Some(&only) = values.first() {
                vec![only, only]
            } else {
                vec![0.0, 0.0]
            };

            let sampled = downsample_for_width(&effective_values, 48);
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
                    let y = snapped_top + (1.0 - norm) * usable_h;
                    (x, y)
                })
                .collect();

            let subdivided = monotone_cubic_subdivide(&raw_pts, 2);
            let smooth_pts = clip_polyline_x(&subdivided, left, left + usable_w);
            if smooth_pts.len() < 2 {
                return;
            }

            // Area fill anchored cleanly to the pixel-snapped baseline
            let mut fill_builder = PathBuilder::fill();
            let first = smooth_pts[0];
            let last = *smooth_pts.last().unwrap();
            fill_builder.move_to(Point::new(px(first.0), px(baseline_y)));
            for &(x, y) in &smooth_pts {
                fill_builder.line_to(Point::new(px(x), px(y)));
            }
            fill_builder.line_to(Point::new(px(last.0), px(baseline_y)));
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

            // Crisp 2.5px glowing live leading-edge beacon matching the main oscilloscope language
            let halo_color = hsla(stroke_color.h, stroke_color.s, stroke_color.l, 0.22);
            let center_highlight = hsla(
                stroke_color.h,
                (stroke_color.s * 0.32).clamp(0.0, 1.0),
                0.97,
                0.92,
            );
            paint_filled_circle(window, last.0, last.1, 4.2, 12, halo_color);
            paint_filled_circle(window, last.0, last.1, 2.5, 12, stroke_color);
            paint_filled_circle(window, last.0, last.1, 1.1, 10, center_highlight);
        },
    )
    .w_full()
    .h(px(height_px))
}

/// Full-bleed ambient waveform anchored to the bottom edge of a telemetry card.
///
/// Stretches edge-to-edge across the entire card width with subtle area fill and
/// a restrained hairline stroke so foreground KPI numerals remain high-contrast.
pub fn ambient_sparkline(
    values: Vec<f32>,
    max_value: f32,
    stroke_color: Hsla,
    fill_color: Hsla,
) -> impl IntoElement {
    let max_val = max_value.max(1.0);
    canvas(
        move |bounds, _window, _cx| bounds,
        move |bounds, _prepaint, window, _cx| {
            if bounds.size.width <= px(8.0) || bounds.size.height <= px(8.0) {
                return;
            }

            let left: f32 = bounds.origin.x.into();
            let top: f32 = bounds.origin.y.into();
            let width: f32 = bounds.size.width.into();
            let height: f32 = bounds.size.height.into();
            let pad_top = 5.0_f32.min((height * 0.16).max(2.0));
            let bottom_y = top + height;
            let curve_floor_y = (bottom_y - 2.0).max(top + pad_top + 1.0);
            let usable_h = (curve_floor_y - (top + pad_top)).max(1.0);

            let effective_values: Vec<f32> = if values.len() >= 2 {
                values.clone()
            } else if let Some(&only) = values.first() {
                vec![only, only]
            } else {
                vec![0.0, 0.0]
            };

            let sampled = downsample_for_width(&effective_values, 64);
            let n = sampled.len();
            if n < 2 {
                return;
            }

            let raw_pts: Vec<(f32, f32)> = sampled
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let t = i as f32 / (n - 1) as f32;
                    let x = left + t * width;
                    let norm = (*v / max_val).clamp(0.0, 1.0);
                    let y = (top + pad_top) + (1.0 - norm) * usable_h;
                    (x, y)
                })
                .collect();

            let subdivided = monotone_cubic_subdivide(&raw_pts, 3);
            let smooth_pts = clip_polyline_x(&subdivided, left, left + width);
            if smooth_pts.len() < 2 {
                return;
            }

            // Edge-to-edge area fill anchored cleanly to the bottom edge of the card
            let mut fill_builder = PathBuilder::fill();
            let first = smooth_pts[0];
            let last = *smooth_pts.last().unwrap();
            fill_builder.move_to(Point::new(px(first.0), px(bottom_y)));
            for &(x, y) in &smooth_pts {
                fill_builder.line_to(Point::new(px(x), px(y)));
            }
            fill_builder.line_to(Point::new(px(last.0), px(bottom_y)));
            fill_builder.close();
            if let Ok(path) = fill_builder.build() {
                window.paint_path(path, area_gradient(fill_color, fill_color.a));
            }

            // Subtle crisp top contour stroke
            let mut stroke_builder = PathBuilder::stroke(px(1.5));
            stroke_builder.move_to(Point::new(px(first.0), px(first.1)));
            for &(x, y) in smooth_pts.iter().skip(1) {
                stroke_builder.line_to(Point::new(px(x), px(y)));
            }
            if let Ok(path) = stroke_builder.build() {
                window.paint_path(path, stroke_color);
            }
        },
    )
    .size_full()
}

/// Vertical area fill that starts at `top_alpha` on the curve and fades to nothing at the baseline.
pub(crate) fn area_gradient(color: Hsla, top_alpha: f32) -> Background {
    linear_gradient(
        180.0,
        linear_color_stop(color.alpha(top_alpha), 0.0),
        linear_color_stop(color.alpha(0.0), 1.0),
    )
}

/// Fritsch-Carlson Monotone Cubic Hermite spline subdivision.
///
/// Produces smooth `C¹` polyline curves with zero overshoot at flat-to-spike
/// transitions, strictly bounded between each segment's endpoint Y values so
/// curves never dip below `0%` or spike above `100%`.
pub(crate) fn monotone_cubic_subdivide(
    pts: &[(f32, f32)],
    steps_per_segment: usize,
) -> Vec<(f32, f32)> {
    let n = pts.len();
    if n < 2 {
        return pts.to_vec();
    }
    let steps = steps_per_segment.max(1);
    let mut out = Vec::with_capacity((n - 1) * steps + 1);
    out.push(pts[0]);

    if n == 2 {
        let (x0, y0) = pts[0];
        let (x1, y1) = pts[1];
        for s in 1..=steps {
            let t = s as f32 / steps as f32;
            out.push((x0 + (x1 - x0) * t, y0 + (y1 - y0) * t));
        }
        return out;
    }

    // 1. Segment widths `h[i]` and secant slopes `d[i]`
    let segs = n - 1;
    let mut h = Vec::with_capacity(segs);
    let mut d = Vec::with_capacity(segs);
    for i in 0..segs {
        let dx = pts[i + 1].0 - pts[i].0;
        let dy = pts[i + 1].1 - pts[i].1;
        h.push(dx);
        if dx.abs() <= 1e-6 {
            d.push(0.0);
        } else {
            d.push(dy / dx);
        }
    }

    // 2. Initial tangents using Fritsch-Butland weighted harmonic mean for interior nodes
    let mut m = vec![0.0_f32; n];
    m[0] = d[0];
    m[n - 1] = d[segs - 1];
    for i in 1..(n - 1) {
        let d_prev = d[i - 1];
        let d_next = d[i];
        if d_prev * d_next <= 0.0 || d_prev.abs() <= 1e-12 || d_next.abs() <= 1e-12 {
            m[i] = 0.0;
        } else {
            let w1 = 2.0 * h[i] + h[i - 1];
            let w2 = h[i] + 2.0 * h[i - 1];
            let denom = w1 / d_prev + w2 / d_next;
            m[i] = if denom.abs() <= 1e-12 {
                0.0
            } else {
                (w1 + w2) / denom
            };
        }
    }

    // 3. Fritsch-Carlson monotonicity clamp (`alpha^2 + beta^2 <= 9`) on every interval
    for i in 0..segs {
        let di = d[i];
        if di.abs() <= 1e-12 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
        } else {
            let alpha = m[i] / di;
            let beta = m[i + 1] / di;
            let r2 = alpha * alpha + beta * beta;
            if r2 > 9.0 {
                let tau = 3.0 / r2.sqrt();
                m[i] = tau * alpha * di;
                m[i + 1] = tau * beta * di;
            }
        }
    }

    // 4. Evaluate Cubic Hermite basis per segment with strict endpoint Y clamp
    for i in 0..segs {
        let (x0, y0) = pts[i];
        let (_, y1) = pts[i + 1];
        let hi = h[i];
        let mi = m[i];
        let mi1 = m[i + 1];
        let y_min = y0.min(y1);
        let y_max = y0.max(y1);

        for s in 1..=steps {
            let t = s as f32 / steps as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;

            let x = x0 + t * hi;
            let y = (h00 * y0 + h10 * hi * mi + h01 * y1 + h11 * hi * mi1).clamp(y_min, y_max);
            out.push((x, y));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_monotone_cubic_zero_overshoot_on_flat_spike() {
        // Flat baseline at 100.0 (0% in screen Y), sharp spike to 0.0 (100% in screen Y), flat again
        let pts = vec![
            (0.0, 100.0),
            (10.0, 100.0),
            (20.0, 0.0),
            (30.0, 100.0),
            (40.0, 100.0),
        ];
        let out = monotone_cubic_subdivide(&pts, 4);
        assert_eq!(out.len(), 17);
        for &(x, y) in &out {
            assert!(
                (0.0..=100.0).contains(&y),
                "overshoot detected at x={x}: y={y}"
            );
        }
        // Flat segments [0..=10] and [30..=40] must remain strictly at 100.0
        for &(x, y) in &out {
            if x <= 10.0 || x >= 30.0 {
                assert!(
                    (y - 100.0).abs() < 1e-5,
                    "flat segment deviated at x={x}: y={y}"
                );
            }
        }
    }

    #[test]
    fn test_monotone_cubic_strictly_bounded_per_segment() {
        let pts = vec![
            (0.0, 0.0),
            (10.0, 0.0),
            (20.0, 80.0),
            (30.0, 80.0),
            (40.0, 20.0),
            (50.0, 95.0),
        ];
        let steps = 4;
        let out = monotone_cubic_subdivide(&pts, steps);
        for seg in 0..(pts.len() - 1) {
            let y_min = pts[seg].1.min(pts[seg + 1].1);
            let y_max = pts[seg].1.max(pts[seg + 1].1);
            for k in 0..=steps {
                let (_, y) = out[seg * steps + k];
                assert!(
                    y >= y_min - 1e-5 && y <= y_max + 1e-5,
                    "segment {seg} step {k} out of [{y_min}, {y_max}]: {y}"
                );
            }
        }
    }
}
