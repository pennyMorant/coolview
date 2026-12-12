use gpui_kit::{Hsla, IntoElement, ParentElement, Styled, div, px, relative};

/// Sleek 4px rounded inline energy bar rendered beneath monospace metrics in process rows.
pub fn micro_bar(
    ratio: f32,
    fill_color: Hsla,
    track_color: Hsla,
    width_px: f32,
) -> impl IntoElement {
    let clamped = ratio.clamp(0.0, 1.0);
    div()
        .w(px(width_px))
        .h(px(4.0))
        .rounded_full()
        .bg(track_color)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative(clamped))
                .rounded_full()
                .bg(fill_color),
        )
}

/// Dual-segment bar for Memory + ZRAM visualization in the sidebar pulse card.
pub fn dual_micro_bar(
    primary_ratio: f32,
    secondary_ratio: f32,
    primary_color: Hsla,
    secondary_color: Hsla,
    track_color: Hsla,
    height_px: f32,
) -> impl IntoElement {
    let p = primary_ratio.clamp(0.0, 1.0);
    let s = secondary_ratio.clamp(0.0, (1.0 - p).max(0.0));
    div()
        .w_full()
        .h(px(height_px))
        .rounded_full()
        .bg(track_color)
        .overflow_hidden()
        .flex()
        .flex_row()
        .child(div().h_full().w(relative(p)).bg(primary_color))
        .child(div().h_full().w(relative(s)).bg(secondary_color))
}

/// Responsive full-width rounded progress bar for hardware telemetry cards.
pub fn full_width_bar(
    ratio: f32,
    fill_color: Hsla,
    track_color: Hsla,
    height_px: f32,
) -> impl IntoElement {
    let clamped = ratio.clamp(0.0, 1.0);
    div()
        .w_full()
        .h(px(height_px))
        .rounded_full()
        .bg(track_color)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative(clamped))
                .rounded_full()
                .bg(fill_color),
        )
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
