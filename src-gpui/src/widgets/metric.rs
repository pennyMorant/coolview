use std::sync::LazyLock;

use gpui_kit::prelude::*;
use gpui_kit::{Div, FontFeatures, FontWeight, Hsla, SharedString, div, px, relative};

/// Tabular figures for the UI font: digits keep a fixed advance so live values do not jitter,
/// without switching to a monospace face.
pub fn tabular_nums() -> FontFeatures {
    static TNUM: LazyLock<FontFeatures> =
        LazyLock::new(|| FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])));
    TNUM.clone()
}

/// Splits a formatted readout into its figure and unit: `"15.1 GiB"` -> `("15.1", "GiB")`,
/// `"9.1%"` -> `("9.1", "%")`. Text that does not start with a digit is returned whole.
fn split_unit(value: &str) -> (&str, &str) {
    if !value.starts_with(|c: char| c.is_ascii_digit()) {
        return (value, "");
    }
    if let Some(figure) = value.strip_suffix('%') {
        return (figure, "%");
    }
    value.split_once(' ').unwrap_or((value, ""))
}

/// Primary readout: a medium-weight figure with its unit set smaller and quieter on the baseline.
pub fn metric_value(value: &str, size: f32, color: Hsla, unit_color: Hsla) -> Div {
    let (figure, unit) = split_unit(value);
    div()
        .min_w_0()
        .flex()
        .flex_row()
        .items_end()
        .gap(px(size * 0.12))
        .line_height(relative(1.15))
        .font_features(tabular_nums())
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .child(
            div()
                .text_size(px(size))
                .text_color(color)
                .child(SharedString::from(figure.to_string())),
        )
        .when(!unit.is_empty(), |s| {
            s.child(
                div()
                    // Lift the smaller line box so both runs share a baseline.
                    .pb(px(size * 0.10))
                    .text_size(px(size * 0.52))
                    .text_color(unit_color)
                    .child(SharedString::from(unit.to_string())),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::split_unit;

    #[test]
    fn splits_figure_from_unit() {
        assert_eq!(split_unit("9.1%"), ("9.1", "%"));
        assert_eq!(split_unit("15.10 GiB"), ("15.10", "GiB"));
        assert_eq!(split_unit("89.5 MB/s"), ("89.5", "MB/s"));
        assert_eq!(split_unit("N/A"), ("N/A", ""));
        assert_eq!(split_unit("—"), ("—", ""));
    }
}
