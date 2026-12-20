use std::time::Duration;

use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Background, Div, FontWeight, Hsla,
    InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, assets::IconName, base::spring,
    component::ActiveTheme as _, div, linear_color_stop, linear_gradient, px,
};

use crate::theme::{SHAPE_MD, SHAPE_SHEET, SHAPE_SM, SHAPE_XS, ThemePalette, mono_font_family};
use crate::widgets::anim::cubic_ease_out;

/// macOS 27 (Golden Gate) subtle top-to-bottom optical Liquid Glass slider gradient.
pub fn glass_slider_bg(theme: &ThemePalette) -> Background {
    linear_gradient(
        180.0,
        linear_color_stop(theme.glass_slider_top, 0.0),
        linear_color_stop(theme.glass_slider_bottom, 1.0),
    )
}

/// macOS 27 Grouped Liquid Glass Toolbar Control Cluster (`10px` concentric radius, `32px` height
/// aligned dead-level with `TabBar::segmented()`).
pub fn glass_cluster(theme: &ThemePalette) -> Div {
    let mut cluster = div()
        .relative()
        .h(px(32.0))
        .p(px(3.0))
        .rounded(px(SHAPE_MD))
        .bg(theme.glass_cluster_bg)
        .border_1()
        .border_color(theme.glass_outer_edge)
        .overflow_hidden()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .child(
            div()
                .absolute()
                .top_0()
                .left(px(8.0))
                .right(px(8.0))
                .h(px(1.0))
                .bg(theme.glass_specular_rim),
        );
    cluster = cluster.shadow_xs();
    cluster
}

/// macOS 27 Floating Liquid Glass Secondary Sidebar (`13px` concentric radius inside `20px` window).
///
/// Includes a crisp 1px top specular light-refraction rim and darkened outer edge for legibility.
pub fn floating_glass_sidebar(width_px: f32, theme: &ThemePalette) -> Div {
    let mut rail = div()
        .relative()
        .w(px(width_px))
        .h_full()
        .flex_shrink_0()
        .rounded(px(SHAPE_SHEET))
        .bg(theme.glass_sidebar_bg)
        .border_1()
        .border_color(theme.glass_outer_edge)
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            // 1px top specular light-refraction rim (macOS 27 Golden Gate signature)
            div()
                .absolute()
                .top_0()
                .left(px(10.0))
                .right(px(10.0))
                .h(px(1.0))
                .bg(theme.glass_specular_rim),
        );
    if theme.is_dark {
        rail = rail.shadow_xs();
    } else {
        rail = rail.shadow_sm();
    }
    rail
}

/// macOS 27 Pure High-Contrast Content Stage (`13px` concentric radius, zero glass behind data).
pub fn content_stage_sheet(theme: &ThemePalette) -> Div {
    let mut stage = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .rounded(px(SHAPE_SHEET))
        .bg(theme.stage_bg)
        .border_1()
        .border_color(theme.border_subtle)
        .overflow_hidden()
        .flex()
        .flex_col();
    if !theme.is_dark {
        stage = stage.shadow_xs();
    }
    stage
}

/// Compact macOS 27 section header inside a floating left secondary sidebar.
pub fn sidebar_section_title(label: &'static str, theme: &ThemePalette) -> impl IntoElement {
    div()
        .px(px(9.0))
        .pt(px(6.0))
        .pb(px(3.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_muted)
        .child(label)
}

/// Concentric `7.5px`-radius, `30px`-tall macOS 27 sidebar navigation row with optional badge.
pub fn sidebar_nav_row(
    id: impl Into<gpui_kit::ElementId>,
    icon: IconName,
    label: impl Into<SharedString>,
    badge: Option<(String, Hsla, Hsla)>,
    active: bool,
    theme: &ThemePalette,
) -> Stateful<Div> {
    let hover_bg = theme.row_hover;
    let text_primary = theme.text_primary;
    let mut row = div()
        .id(id)
        .relative()
        .overflow_hidden()
        .h(px(30.0))
        .w_full()
        .pl(px(10.0))
        .pr(px(9.0))
        .rounded(px(SHAPE_SM))
        .cursor_pointer()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(7.0))
        .border_1()
        .border_color(if active {
            theme.glass_outer_edge
        } else {
            theme.transparent
        })
        .text_color(if active {
            theme.text_primary
        } else {
            theme.text_secondary
        })
        .hover(move |s| {
            if active {
                s
            } else {
                s.bg(hover_bg).text_color(text_primary)
            }
        });

    if active {
        row = row
            .bg(glass_slider_bg(theme))
            .child(
                // Subtle 1px top specular highlight on active glass row
                div()
                    .absolute()
                    .top_0()
                    .left(px(8.0))
                    .right(px(8.0))
                    .h(px(1.0))
                    .bg(if theme.is_dark {
                        theme.glass_specular_rim
                    } else {
                        theme.glass_specular_rim.opacity(0.85)
                    }),
            )
            .child(
                // Crisp 2.5px × 14px leading accent indicator pill
                div()
                    .absolute()
                    .left(px(3.0))
                    .top(px(7.0))
                    .w(px(2.5))
                    .h(px(14.0))
                    .rounded_full()
                    .bg(theme.accent),
            );
        if !theme.is_dark {
            row = row.shadow_xs();
        }
    }

    let left = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(7.5))
        .child(
            div()
                .w(px(15.0))
                .h(px(15.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.5))
                .text_color(if active {
                    theme.accent
                } else {
                    theme.text_muted
                })
                .child(icon),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.5))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .truncate()
                .child(label.into()),
        );

    row = row.child(left);

    if let Some((text, fg, bg)) = badge {
        row = row.child(
            div()
                .flex_shrink_0()
                .px(px(5.5))
                .py(px(1.0))
                .rounded(px(SHAPE_XS))
                .bg(bg)
                .font_family(mono_font_family())
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg)
                .child(SharedString::from(text)),
        );
    }

    row
}

/// Subtle `130ms` macOS-style vertical micro-glide (`5px -> 0px`) + high-floor fade (`0.80 -> 1.0`)
/// for secondary sub-tab content switches. Keyed by `epoch` so it plays once per tab switch
/// and incurs zero redraw cost during idle or 1Hz/60Hz telemetry updates.
pub fn subpage_transition(
    id_prefix: &'static str,
    epoch: u64,
    content: impl IntoElement,
) -> AnyElement {
    let wrapper = div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .child(content);
    if epoch == 0 {
        wrapper.into_any_element()
    } else {
        wrapper
            .with_animation(
                (id_prefix, epoch),
                Animation::new(Duration::from_millis(130)),
                |el, delta| {
                    let ease = cubic_ease_out(delta);
                    let offset_y = (1.0 - ease) * 5.0;
                    el.top(px(offset_y)).opacity(0.80 + 0.20 * ease)
                },
            )
            .into_any_element()
    }
}

/// Smooth GPUI spring-animated wrapper for the floating Liquid Glass left secondary sidebar.
///
/// Animates container width (`expanded_width <-> 0px`), right gap (`8px <-> 0px`), and opacity
/// when toggling sidebar collapse/expand, while keeping the inner rail fixed at `expanded_width`
/// so labels never reflow or wrap mid-flight.
pub fn animated_sidebar_slot(
    id: &'static str,
    expanded_width: f32,
    visible: bool,
    window: &mut Window,
    cx: &mut App,
    sidebar: impl IntoElement,
) -> AnyElement {
    let target_w = if visible { px(expanded_width) } else { px(0.0) };
    let current_w = spring(
        (id, "w"),
        target_w,
        cx.theme().motion.spring_move,
        window,
        cx,
    );
    let w_f32: f32 = current_w.into();

    if w_f32 <= 0.8 && !visible {
        return div().w(px(0.0)).h_full().flex_shrink_0().into_any_element();
    }

    let ratio = (w_f32 / expanded_width.max(1.0)).clamp(0.0, 1.0);
    let gap_px = 8.0 * ratio;

    div()
        .w(px(w_f32.max(0.0)))
        .h_full()
        .mr(px(gap_px))
        .flex_shrink_0()
        .overflow_hidden()
        .opacity(0.35 + 0.65 * ratio)
        .child(sidebar)
        .into_any_element()
}

/// macOS 27 (Golden Gate) tonal surface card with hairline subtle edge instead of heavy borders.
pub fn tonal_card(theme: &ThemePalette) -> Div {
    let border = if theme.is_dark {
        theme.border_subtle.opacity(0.62)
    } else {
        theme.border_subtle
    };
    div()
        .w_full()
        .rounded(px(SHAPE_MD))
        .bg(theme.surface_container)
        .border_1()
        .border_color(border)
}

/// macOS 27 Inset Grouped List container (`SHAPE_MD` concentric radius, hairline outer stroke).
pub fn inset_grouped_list(theme: &ThemePalette) -> Div {
    tonal_card(theme).overflow_hidden().flex().flex_col()
}

/// Compact macOS 27 KPI pill with tabular monospace numeric value.
pub fn kpi_stat_pill(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    label_fg: Hsla,
    value_fg: Hsla,
    bg: Hsla,
    border: Hsla,
) -> Div {
    div()
        .px(px(9.0))
        .py(px(3.5))
        .rounded(px(SHAPE_SM))
        .bg(bg)
        .border_1()
        .border_color(border)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .text_size(px(11.5))
        .child(div().text_color(label_fg).child(label.into()))
        .child(
            div()
                .font_family(mono_font_family())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(value_fg)
                .child(value.into()),
        )
}

/// macOS 27 section header row with crisp title and optional muted subtitle/metadata.
pub fn section_header_row(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    theme: &ThemePalette,
) -> Div {
    let mut header = div().flex().flex_col().gap(px(2.0)).child(
        div()
            .text_size(px(crate::theme::TYPE_SUBHEAD))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text_primary)
            .child(title.into()),
    );
    if let Some(sub) = subtitle {
        header = header.child(
            div()
                .text_size(px(crate::theme::TYPE_CAPTION))
                .text_color(theme.text_muted)
                .child(sub),
        );
    }
    header
}

/// Unified macOS 27 empty-state card with concentric icon tile, title, and guidance subtitle.
pub fn empty_state_card(
    icon: IconName,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    theme: &ThemePalette,
) -> Div {
    div()
        .w_full()
        .py(px(30.0))
        .px(px(20.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .child(
            div()
                .w(px(38.0))
                .h(px(38.0))
                .rounded(px(SHAPE_MD))
                .bg(theme.surface_container)
                .border_1()
                .border_color(theme.border_subtle)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(17.0))
                .text_color(theme.text_muted)
                .child(icon),
        )
        .child(
            div()
                .text_size(px(crate::theme::TYPE_SUBHEAD))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_primary)
                .child(title.into()),
        )
        .child(
            div()
                .text_size(px(crate::theme::TYPE_CAPTION))
                .text_color(theme.text_muted)
                .child(subtitle.into()),
        )
}

/// Recessed macOS 27 segmented pill track for filter bars and compact mode switches.
pub fn segmented_pill_track(theme: &ThemePalette) -> Div {
    div()
        .p(px(3.0))
        .rounded(px(SHAPE_MD))
        .bg(if theme.is_dark {
            theme.stage_bg.opacity(0.85)
        } else {
            theme.surface_lowest
        })
        .border_1()
        .border_color(
            theme
                .border_subtle
                .opacity(if theme.is_dark { 0.72 } else { 0.90 }),
        )
        .flex()
        .flex_row()
        .items_center()
        .gap(px(3.0))
}

/// Floating macOS 27 Liquid Glass modal shell (`SHAPE_SHEET`, outer edge + 1px top specular rim).
pub fn glass_modal_shell(
    id: &'static str,
    width_px: f32,
    max_height_px: f32,
    theme: &ThemePalette,
) -> gpui_kit::Stateful<Div> {
    div()
        .id(id)
        .relative()
        .w(px(width_px))
        .max_h(px(max_height_px))
        .rounded(px(crate::theme::SHAPE_SHEET))
        .bg(theme.elevated_surface)
        .border_1()
        .border_color(theme.glass_outer_edge)
        .overflow_hidden()
        .shadow_xl()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .on_click(|_ev, _window, cx| {
            cx.stop_propagation();
        })
        .child(
            div()
                .absolute()
                .top_0()
                .left(px(12.0))
                .right(px(12.0))
                .h(px(1.0))
                .bg(theme.glass_specular_rim),
        )
}
