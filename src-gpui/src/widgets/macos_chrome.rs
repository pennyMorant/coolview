use gpui_kit::{
    Background, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, Stateful, Styled, assets::IconName, div, linear_color_stop, linear_gradient, px,
};

use crate::theme::{SHAPE_MD, SHAPE_SHEET, SHAPE_SM, SHAPE_XS, ThemePalette, mono_font_family};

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
    if !theme.is_dark {
        cluster = cluster.shadow_xs();
    }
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
    if !theme.is_dark {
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
        .h(px(30.0))
        .w_full()
        .px(px(9.0))
        .rounded(px(SHAPE_SM))
        .cursor_pointer()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(7.0))
        .border_1()
        .border_color(if active {
            theme.border_subtle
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
        row = row.bg(glass_slider_bg(theme));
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
