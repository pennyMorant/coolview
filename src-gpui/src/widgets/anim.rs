use std::f32::consts::TAU;

use gpui_kit::{Hsla, PathBuilder, Point, Window, hsla, px};

/// Cubic ease-out curve mapping `t` in `[0.0, 1.0]` to `[0.0, 1.0]` with rapid start
/// and smooth deceleration.
#[inline]
pub fn cubic_ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Frame-rate independent critically damped exponential approach toward `target`.
#[inline]
pub fn exp_smooth(current: f32, target: f32, dt_secs: f32, tau_secs: f32) -> f32 {
    let dt = dt_secs.max(0.0);
    target + (current - target) * (-dt / tau_secs.max(0.001)).exp()
}

/// Linear scalar interpolation between `a` and `b`.
#[inline]
pub fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Shortest-arc HSLA interpolation with hue wrapping in `[0.0, 1.0]` and linear `s, l, a` blending.
pub fn lerp_hsla(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let clamped_t = t.clamp(0.0, 1.0);
    let ah = a.h.rem_euclid(1.0);
    let bh = b.h.rem_euclid(1.0);
    let mut dh = bh - ah;
    if dh > 0.5 {
        dh -= 1.0;
    } else if dh < -0.5 {
        dh += 1.0;
    }
    let h = (ah + dh * clamped_t).rem_euclid(1.0);
    let s = lerp_f32(a.s, b.s, clamped_t).clamp(0.0, 1.0);
    let l = lerp_f32(a.l, b.l, clamped_t).clamp(0.0, 1.0);
    let alpha = lerp_f32(a.a, b.a, clamped_t).clamp(0.0, 1.0);
    hsla(h, s, l, alpha)
}

/// Peak-preserving bucket downsampling that caps a series to at most `max_points` samples
/// while keeping the exact first and last points and preserving each bucket's local minimum
/// and maximum in chronological order so spikes and troughs are never lost.
///
/// When `values.len() <= max_points`, returns `values.to_vec()` untouched so short live
/// series (e.g. `Live60s`) retain exact 1:1 sub-frame streaming.
pub fn downsample_for_width(values: &[f32], max_points: usize) -> Vec<f32> {
    if max_points == 0 || values.is_empty() {
        return Vec::new();
    }
    if values.len() <= max_points {
        return values.to_vec();
    }
    if max_points == 1 {
        return vec![values[0]];
    }
    let n = values.len();
    if max_points == 2 {
        return vec![values[0], values[n - 1]];
    }

    let interior_len = n - 2;
    let interior_budget = max_points - 2;

    let mut out = Vec::with_capacity(max_points);
    out.push(values[0]);

    if interior_budget == 1 {
        // Single interior slot: preserve the peak sample furthest from the baseline.
        let baseline = 0.5 * (values[0] + values[n - 1]);
        let mut best_idx = 1;
        let mut best_dist = (values[1] - baseline).abs();
        for (offset, &v) in values[2..n - 1].iter().enumerate() {
            let dist = (v - baseline).abs();
            if dist > best_dist {
                best_dist = dist;
                best_idx = 2 + offset;
            }
        }
        out.push(values[best_idx]);
        out.push(values[n - 1]);
        return out;
    }

    let num_buckets = (interior_budget / 2).max(1);
    for b in 0..num_buckets {
        let start = 1 + (b * interior_len) / num_buckets;
        let end = 1 + ((b + 1) * interior_len) / num_buckets;
        if start >= end {
            continue;
        }
        let mut min_idx = start;
        let mut max_idx = start;
        let mut min_val = values[start];
        let mut max_val = values[start];

        for (idx, &v) in values.iter().enumerate().take(end).skip(start + 1) {
            if v < min_val {
                min_val = v;
                min_idx = idx;
            }
            if v > max_val {
                max_val = v;
                max_idx = idx;
            }
        }

        if min_idx == max_idx {
            out.push(values[min_idx]);
        } else if min_idx < max_idx {
            out.push(min_val);
            out.push(max_val);
        } else {
            out.push(max_val);
            out.push(min_val);
        }
    }

    out.push(values[n - 1]);
    out
}

/// Resamples `from` to `to.len()` via linear index interpolation and blends each point
/// toward `to[i]` by `eased_t`, enabling smooth curve morphing across differing buffer lengths.
pub fn morph_series(from: &[f32], to: &[f32], eased_t: f32) -> Vec<f32> {
    if to.is_empty() {
        return Vec::new();
    }
    if from.is_empty() {
        return to.to_vec();
    }

    let t = eased_t.clamp(0.0, 1.0);
    if t >= 1.0 {
        return to.to_vec();
    }

    let to_len = to.len();
    let from_len = from.len();
    if to_len == 1 {
        let from_val = from[from_len - 1];
        return vec![lerp_f32(from_val, to[0], t)];
    }

    let mut out = Vec::with_capacity(to_len);
    for (i, &target_val) in to.iter().enumerate() {
        let from_val = if from_len == 1 {
            from[0]
        } else {
            let u = (i as f32 / (to_len - 1) as f32) * (from_len - 1) as f32;
            let idx0 = (u.floor() as usize).min(from_len - 1);
            let idx1 = (idx0 + 1).min(from_len - 1);
            let frac = u - idx0 as f32;
            lerp_f32(from[idx0], from[idx1], frac)
        };
        out.push(lerp_f32(from_val, target_val, t));
    }
    out
}

/// Geometrically clips a polyline against the vertical slab `[min_x, max_x]`,
/// linearly interpolating exact `y` intersections where segments cross `min_x` or `max_x`
/// so leading and trailing edges glide seamlessly without horizontal clamping or bunching.
pub fn clip_polyline_x(pts: &[(f32, f32)], min_x: f32, max_x: f32) -> Vec<(f32, f32)> {
    if pts.is_empty() || max_x < min_x {
        return Vec::new();
    }
    if pts.len() == 1 {
        let p = pts[0];
        return if (min_x..=max_x).contains(&p.0) {
            vec![p]
        } else {
            Vec::new()
        };
    }

    let mut out: Vec<(f32, f32)> = Vec::with_capacity(pts.len());
    let push_dedup = |buf: &mut Vec<(f32, f32)>, pt: (f32, f32)| {
        if let Some(&(lx, ly)) = buf.last()
            && (lx - pt.0).abs() <= 1e-5
            && (ly - pt.1).abs() <= 1e-5
        {
            return;
        }
        buf.push(pt);
    };

    for seg in pts.windows(2) {
        let (x0, y0) = seg[0];
        let (x1, y1) = seg[1];

        let seg_min = x0.min(x1);
        let seg_max = x0.max(x1);
        if seg_max < min_x || seg_min > max_x {
            continue;
        }

        let dx = x1 - x0;
        let (c0, c1) = if dx.abs() <= 1e-6 {
            ((x0.clamp(min_x, max_x), y0), (x1.clamp(min_x, max_x), y1))
        } else if dx > 0.0 {
            let t0 = ((min_x - x0) / dx).clamp(0.0, 1.0);
            let t1 = ((max_x - x0) / dx).clamp(0.0, 1.0);
            let cx0 = if t0 > 0.0 {
                min_x
            } else {
                x0.clamp(min_x, max_x)
            };
            let cx1 = if t1 < 1.0 {
                max_x
            } else {
                x1.clamp(min_x, max_x)
            };
            ((cx0, lerp_f32(y0, y1, t0)), (cx1, lerp_f32(y0, y1, t1)))
        } else {
            let t0 = ((max_x - x0) / dx).clamp(0.0, 1.0);
            let t1 = ((min_x - x0) / dx).clamp(0.0, 1.0);
            let cx0 = if t0 > 0.0 {
                max_x
            } else {
                x0.clamp(min_x, max_x)
            };
            let cx1 = if t1 < 1.0 {
                min_x
            } else {
                x1.clamp(min_x, max_x)
            };
            ((cx0, lerp_f32(y0, y1, t0)), (cx1, lerp_f32(y0, y1, t1)))
        };

        push_dedup(&mut out, c0);
        push_dedup(&mut out, c1);
    }

    out
}

/// Linearly interpolates `y` along a left-to-right polyline at horizontal coordinate `target_x`.
pub(crate) fn sample_polyline_y_at_x(pts: &[(f32, f32)], target_x: f32) -> Option<f32> {
    let first = *pts.first()?;
    if target_x <= first.0 {
        return Some(first.1);
    }
    for seg in pts.windows(2) {
        let (x0, y0) = seg[0];
        let (x1, y1) = seg[1];
        if target_x >= x0 && target_x <= x1 {
            let dx = x1 - x0;
            if dx.abs() <= 1e-6 {
                return Some(y1);
            }
            let t = ((target_x - x0) / dx).clamp(0.0, 1.0);
            return Some(lerp_f32(y0, y1, t));
        }
    }
    pts.last().map(|p| p.1)
}

/// Paints a smooth regular polygon circle fill on a GPUI `Window`.
pub(crate) fn paint_filled_circle(
    window: &mut Window,
    cx_px: f32,
    cy_px: f32,
    radius: f32,
    segments: usize,
    color: Hsla,
) {
    if radius <= 0.05 {
        return;
    }
    let n = segments.max(8);
    let mut builder = PathBuilder::fill();
    for i in 0..n {
        let angle = (i as f32 / n as f32) * TAU;
        let x = cx_px + radius * angle.cos();
        let y = cy_px + radius * angle.sin();
        if i == 0 {
            builder.move_to(Point::new(px(x), px(y)));
        } else {
            builder.line_to(Point::new(px(x), px(y)));
        }
    }
    builder.close();
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// Paints a smooth regular polygon circle stroke ring on a GPUI `Window`.
pub(crate) fn paint_stroked_circle(
    window: &mut Window,
    cx_px: f32,
    cy_px: f32,
    radius: f32,
    stroke_width: f32,
    segments: usize,
    color: Hsla,
) {
    if radius <= 0.05 || stroke_width <= 0.05 {
        return;
    }
    let n = segments.max(8);
    let mut builder = PathBuilder::stroke(px(stroke_width));
    for i in 0..=n {
        let angle = ((i % n) as f32 / n as f32) * TAU;
        let x = cx_px + radius * angle.cos();
        let y = cy_px + radius * angle.sin();
        if i == 0 {
            builder.move_to(Point::new(px(x), px(y)));
        } else {
            builder.line_to(Point::new(px(x), px(y)));
        }
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cubic_ease_out_bounds_and_monotonicity() {
        assert!((cubic_ease_out(-0.5) - 0.0).abs() < 1e-6);
        assert!((cubic_ease_out(0.0) - 0.0).abs() < 1e-6);
        assert!((cubic_ease_out(0.5) - 0.875).abs() < 1e-6);
        assert!((cubic_ease_out(1.0) - 1.0).abs() < 1e-6);
        assert!((cubic_ease_out(1.5) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn test_exp_smooth_convergence_and_frame_independence() {
        let start = 10.0;
        let target = 90.0;
        let tau = 0.22;

        // Zero dt preserves current value
        assert!((exp_smooth(start, target, 0.0, tau) - start).abs() < 1e-6);

        // Two half-steps equal one full step identically
        let one_step = exp_smooth(start, target, 0.10, tau);
        let half_1 = exp_smooth(start, target, 0.05, tau);
        let two_half_steps = exp_smooth(half_1, target, 0.05, tau);
        assert!((one_step - two_half_steps).abs() < 1e-4);

        // After 1 time constant tau, distance decays to 1/e of initial delta
        let after_tau = exp_smooth(0.0, 100.0, tau, tau);
        let expected = 100.0 * (1.0 - (-1.0_f32).exp());
        assert!((after_tau - expected).abs() < 1e-4);
    }

    #[test]
    fn test_lerp_hsla_shortest_arc_hue_wrap() {
        // 0.95 -> 0.05 across 0/1 boundary should pass through 0.0 (or 1.0), NOT 0.5!
        let a = hsla(0.95, 0.8, 0.5, 1.0);
        let b = hsla(0.05, 0.4, 0.7, 0.5);
        let mid = lerp_hsla(a, b, 0.5);
        let hue_dist_to_zero = mid.h.min(1.0 - mid.h);
        assert!(
            hue_dist_to_zero < 1e-5,
            "expected hue near 0.0 across wrap, got {}",
            mid.h
        );
        assert!((mid.s - 0.6).abs() < 1e-5);
        assert!((mid.l - 0.6).abs() < 1e-5);
        assert!((mid.a - 0.75).abs() < 1e-5);

        // Reverse direction 0.05 -> 0.95 also takes shortest arc through 0.0
        let mid_rev = lerp_hsla(b, a, 0.5);
        let rev_dist_to_zero = mid_rev.h.min(1.0 - mid_rev.h);
        assert!(rev_dist_to_zero < 1e-5);
    }

    #[test]
    fn test_morph_series_resamples_different_lengths() {
        let from = vec![0.0, 1.0];
        let to = vec![0.2, 0.2, 0.2, 0.2, 0.2];

        // At t = 0.0, resampled `from` across 5 points is [0.0, 0.25, 0.5, 0.75, 1.0]
        let at_start = morph_series(&from, &to, 0.0);
        assert_eq!(at_start.len(), 5);
        assert!((at_start[0] - 0.0).abs() < 1e-5);
        assert!((at_start[2] - 0.5).abs() < 1e-5);
        assert!((at_start[4] - 1.0).abs() < 1e-5);

        // At t = 0.5, halfway toward `to`
        let mid = morph_series(&from, &to, 0.5);
        assert!((mid[0] - 0.1).abs() < 1e-5);
        assert!((mid[2] - 0.35).abs() < 1e-5);
        assert!((mid[4] - 0.6).abs() < 1e-5);

        // At t = 1.0, equals `to`
        let at_end = morph_series(&from, &to, 1.0);
        assert_eq!(at_end, to);
    }

    #[test]
    fn test_clip_polyline_x_exact_boundary_interpolation() {
        let pts = vec![(0.0, 10.0), (10.0, 30.0), (20.0, 10.0)];
        let clipped = clip_polyline_x(&pts, 5.0, 15.0);

        assert_eq!(clipped.len(), 3);
        // Crossing min_x = 5.0 midway on (0,10)->(10,30) yields y = 20.0
        assert!((clipped[0].0 - 5.0).abs() < 1e-5);
        assert!((clipped[0].1 - 20.0).abs() < 1e-5);
        // Interior vertex preserved
        assert!((clipped[1].0 - 10.0).abs() < 1e-5);
        assert!((clipped[1].1 - 30.0).abs() < 1e-5);
        // Crossing max_x = 15.0 midway on (10,30)->(20,10) yields y = 20.0
        assert!((clipped[2].0 - 15.0).abs() < 1e-5);
        assert!((clipped[2].1 - 20.0).abs() < 1e-5);

        // Segment spanning across entire [min_x, max_x] in one hop
        let spanning = clip_polyline_x(&[(-10.0, 0.0), (30.0, 40.0)], 0.0, 20.0);
        assert_eq!(spanning.len(), 2);
        assert!((spanning[0].0 - 0.0).abs() < 1e-5);
        assert!((spanning[0].1 - 10.0).abs() < 1e-5);
        assert!((spanning[1].0 - 20.0).abs() < 1e-5);
        assert!((spanning[1].1 - 30.0).abs() < 1e-5);

        // Completely outside returns empty
        assert!(clip_polyline_x(&[(0.0, 1.0), (4.0, 2.0)], 5.0, 10.0).is_empty());
    }

    #[test]
    fn test_downsample_for_width_passthrough_when_within_budget() {
        let live_60s: Vec<f32> = (0..61).map(|i| i as f32 * 1.5).collect();
        let out = downsample_for_width(&live_60s, 61);
        assert_eq!(out, live_60s);

        let out_larger = downsample_for_width(&live_60s, 180);
        assert_eq!(out_larger, live_60s);

        assert!(downsample_for_width(&[], 64).is_empty());
        assert!(downsample_for_width(&live_60s, 0).is_empty());
    }

    #[test]
    fn test_downsample_for_width_preserves_endpoints_and_spikes() {
        // 3600 points (1h history) with a sharp isolated spike and trough
        let mut series = vec![20.0_f32; 3600];
        series[0] = 5.0;
        series[777] = 99.5; // isolated peak
        series[2100] = 1.25; // isolated trough
        series[3599] = 42.0;

        let out = downsample_for_width(&series, 180);
        assert!(
            out.len() <= 180,
            "expected <= 180 points, got {}",
            out.len()
        );
        assert!((out[0] - 5.0).abs() < 1e-6, "first endpoint must be exact");
        assert!(
            (*out.last().unwrap() - 42.0).abs() < 1e-6,
            "last endpoint must be exact"
        );
        assert!(
            out.iter().any(|&v| (v - 99.5).abs() < 1e-6),
            "isolated 99.5 peak must be preserved"
        );
        assert!(
            out.iter().any(|&v| (v - 1.25).abs() < 1e-6),
            "isolated 1.25 trough must be preserved"
        );

        // Peak must appear before trough (chronological order preserved)
        let peak_pos = out.iter().position(|&v| (v - 99.5).abs() < 1e-6).unwrap();
        let trough_pos = out.iter().position(|&v| (v - 1.25).abs() < 1e-6).unwrap();
        assert!(peak_pos < trough_pos);
    }

    #[test]
    fn test_downsample_for_width_preserves_chronological_min_max_in_bucket() {
        // Bucket 1: max before min; Bucket 2: min before max
        let series = vec![10.0, 50.0, 90.0, 5.0, 40.0, 2.0, 88.0, 30.0, 15.0];
        let out = downsample_for_width(&series, 6);
        assert!(out.len() <= 6);
        assert_eq!(out[0], 10.0);
        assert_eq!(*out.last().unwrap(), 15.0);
        // Inside first interior bucket [50, 90, 5], 90 occurs before 5
        let p90 = out.iter().position(|&v| v == 90.0).unwrap();
        let p5 = out.iter().position(|&v| v == 5.0).unwrap();
        assert!(p90 < p5);
        // Inside second interior bucket [40, 2, 88, 30], 2 occurs before 88
        let p2 = out.iter().position(|&v| v == 2.0).unwrap();
        let p88 = out.iter().position(|&v| v == 88.0).unwrap();
        assert!(p2 < p88);
    }
}
