use gpui_kit::{Hsla, IntoElement, ParentElement, Styled, div, px, relative};

/// Perceptually lifted `[0.0, 1.0]` ratio for disk/network throughput bars so
/// real low-bandwidth traffic (e.g. 20 KB/s against a 50 MB/s scale) remains
/// visibly alive instead of collapsing to `0px`.
pub fn perceptual_throughput_ratio(bps: u64, scale_bps: f32) -> f32 {
    if bps == 0 {
        return 0.0;
    }
    let linear = (bps as f32 / scale_bps.max(1.0)).clamp(0.0, 1.0);
    linear.sqrt().clamp(0.04, 1.0)
}

/// Clamp a raw ratio to `[0.0, 1.0]`, treating non-finite inputs as `0.0`.
#[inline]
fn sanitize_ratio(ratio: f32) -> f32 {
    if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Sleek rounded inline energy bar rendered beneath monospace metrics in process rows.
pub fn micro_bar(
    ratio: f32,
    fill_color: Hsla,
    track_color: Hsla,
    width_px: f32,
) -> impl IntoElement {
    let clamped = sanitize_ratio(ratio);
    let safe_width = width_px.max(0.0).round();
    let mut track = div()
        .w(px(safe_width))
        .h(px(4.0))
        .rounded_full()
        .bg(track_color)
        .overflow_hidden();
    if clamped > 0.001 {
        let min_capsule = 4.0_f32.min(safe_width);
        track = track.child(
            div()
                .h_full()
                .w(relative(clamped))
                .min_w(px(min_capsule))
                .rounded_full()
                .bg(fill_color),
        );
    }
    track
}

/// Responsive full-width rounded progress bar for hardware telemetry cards.
/// Ensures any non-zero load (`> 0.1%`) renders at least a visible capsule head
/// instead of being swallowed by `.rounded_full()` at tiny pixel widths.
pub fn full_width_bar(
    ratio: f32,
    fill_color: Hsla,
    track_color: Hsla,
    height_px: f32,
) -> impl IntoElement {
    let clamped = sanitize_ratio(ratio);
    let safe_height = height_px.max(1.0).round();
    let mut track = div()
        .w_full()
        .h(px(safe_height))
        .rounded_full()
        .bg(track_color)
        .overflow_hidden();
    if clamped > 0.001 {
        track = track.child(
            div()
                .h_full()
                .w(relative(clamped))
                .min_w(px(safe_height.max(5.0)))
                .rounded_full()
                .bg(fill_color),
        );
    }
    track
}

/// Three-segment memory breakdown bar (Private / Shared / ZRAM or Swap) for the Floating Inspector.
pub fn tri_segment_bar(
    first_ratio: f32,
    second_ratio: f32,
    third_ratio: f32,
    first_color: Hsla,
    second_color: Hsla,
    third_color: Hsla,
    track_color: Hsla,
) -> impl IntoElement {
    let a = sanitize_ratio(first_ratio);
    let b = sanitize_ratio(second_ratio).min((1.0 - a).max(0.0));
    let c = sanitize_ratio(third_ratio).min((1.0 - a - b).max(0.0));
    let mut bar = div()
        .w_full()
        .h(px(8.0))
        .rounded_full()
        .bg(track_color)
        .overflow_hidden()
        .flex()
        .flex_row()
        .gap(px(2.0));
    if a > 0.001 {
        bar = bar.child(
            div()
                .h_full()
                .w(relative(a))
                .rounded(px(2.0))
                .bg(first_color),
        );
    }
    if b > 0.001 {
        bar = bar.child(
            div()
                .h_full()
                .w(relative(b))
                .rounded(px(2.0))
                .bg(second_color),
        );
    }
    if c > 0.001 {
        bar = bar.child(
            div()
                .h_full()
                .w(relative(c))
                .rounded(px(2.0))
                .bg(third_color),
        );
    }
    bar
}
