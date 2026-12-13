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

/// Sleek rounded inline energy bar rendered beneath monospace metrics in process rows.
pub fn micro_bar(
    ratio: f32,
    fill_color: Hsla,
    track_color: Hsla,
    width_px: f32,
) -> impl IntoElement {
    let clamped = ratio.clamp(0.0, 1.0);
    let mut fill = div()
        .h_full()
        .w(relative(clamped))
        .rounded_full()
        .bg(fill_color);
    if clamped > 0.001 {
        fill = fill.min_w(px(4.0));
    }
    div()
        .w(px(width_px))
        .h(px(4.5))
        .rounded_full()
        .bg(track_color)
        .overflow_hidden()
        .child(fill)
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
    let clamped = ratio.clamp(0.0, 1.0);
    let mut fill = div()
        .h_full()
        .w(relative(clamped))
        .rounded_full()
        .bg(fill_color);
    if clamped > 0.001 {
        fill = fill.min_w(px(height_px.max(5.0)));
    }
    div()
        .w_full()
        .h(px(height_px))
        .rounded_full()
        .bg(track_color)
        .overflow_hidden()
        .child(fill)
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
    let a = first_ratio.clamp(0.0, 1.0);
    let b = second_ratio.clamp(0.0, (1.0 - a).max(0.0));
    let c = third_ratio.clamp(0.0, (1.0 - a - b).max(0.0));
    div()
        .w_full()
        .h(px(8.0))
        .rounded_full()
        .bg(track_color)
        .overflow_hidden()
        .flex()
        .flex_row()
        .child(div().h_full().w(relative(a)).bg(first_color))
        .child(div().h_full().w(relative(b)).bg(second_color))
        .child(div().h_full().w(relative(c)).bg(third_color))
}
