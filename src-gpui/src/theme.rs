use std::sync::OnceLock;

use coolview_app::AppLanguage;
use gpui_kit::{Hsla, SharedString, hsla, px};

use crate::i18n::t;

static UI_FONT_FAMILY: OnceLock<String> = OnceLock::new();
static MONO_FONT_FAMILY: OnceLock<String> = OnceLock::new();

/// Probes the host OS text system once at startup to pick crisp CJK-friendly sans-serif
/// and tabular monospace fonts on Linux (instead of macOS's `.SystemUIFont` default).
pub fn init_font_families(cx: &gpui_kit::App) {
    let available = cx.text_system().all_font_names();

    let pick = |candidates: &[&str], fallback: &str| -> String {
        for wanted in candidates {
            if let Some(found) = available.iter().find(|f| f.eq_ignore_ascii_case(wanted)) {
                return found.clone();
            }
        }
        fallback.to_string()
    };

    let ui_font = pick(
        &[
            "Inter",
            "HarmonyOS Sans SC",
            "Noto Sans CJK SC",
            "Source Han Sans SC",
            "Source Han Sans CN",
            "MiSans",
            "PingFang SC",
            "IBM Plex Sans",
            "Noto Sans",
            "Cantarell",
            "Ubuntu",
            "DejaVu Sans",
        ],
        ".SystemUIFont",
    );

    let mono_font = pick(
        &[
            "JetBrains Mono",
            "IBM Plex Mono",
            "Fira Code",
            "Cascadia Mono",
            "Maple Mono",
            "Iosevka",
            "SF Mono",
            "Menlo",
            "Noto Sans Mono",
            "DejaVu Sans Mono",
            "Liberation Mono",
        ],
        "monospace",
    );

    tracing::info!(ui_font = %ui_font, mono_font = %mono_font, "initialized font families");
    let _ = UI_FONT_FAMILY.set(ui_font);
    let _ = MONO_FONT_FAMILY.set(mono_font);
}

pub fn ui_font_family() -> &'static str {
    UI_FONT_FAMILY
        .get()
        .map(String::as_str)
        .unwrap_or(".SystemUIFont")
}

pub fn mono_font_family() -> &'static str {
    MONO_FONT_FAMILY
        .get()
        .map(String::as_str)
        .unwrap_or("monospace")
}

/// macOS 27 (Golden Gate) Concentric Corner Radius Scale (in logical pixels).
///
/// Follows Apple's `R_inner = R_outer - inset` concentric geometry:
/// 20px window -> 13px floating sidebar & content stage (7px inset) -> 10px cards & glass clusters
/// -> 7.5px inner controls, buttons & sliders -> 4.5px status chips & kbd caps.
pub const SHAPE_XS: f32 = 4.5;
pub const SHAPE_SM: f32 = 7.5;
pub const SHAPE_MD: f32 = 10.0;
pub const SHAPE_LG: f32 = 11.0;
pub const SHAPE_SHEET: f32 = 13.0;
#[allow(dead_code)]
pub const SHAPE_XL: f32 = 16.0;

/// macOS 27 semantic typography scale (harmonizes ad-hoc half-pixel sizes across views).
pub const TYPE_MICRO: f32 = 10.5;
pub const TYPE_CAPTION: f32 = 11.5;
pub const TYPE_BODY: f32 = 12.5;
pub const TYPE_SUBHEAD: f32 = 13.5;
#[allow(dead_code)]
pub const TYPE_TITLE: f32 = 15.0;
#[allow(dead_code)]
pub const TYPE_HERO: f32 = 17.0;

/// Convert a 24-bit RGB hex value and alpha into GPUI `Hsla`.
fn hex_rgba(hex: u32, alpha: f32) -> Hsla {
    let r = ((hex >> 16) & 0xFF) as f32 / 255.0;
    let g = ((hex >> 8) & 0xFF) as f32 / 255.0;
    let b = (hex & 0xFF) as f32 / 255.0;

    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;

    if (max - min).abs() < f32::EPSILON {
        return hsla(0.0, 0.0, l, alpha);
    }

    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };

    let mut h = if (max - r).abs() < f32::EPSILON {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() < f32::EPSILON {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h /= 6.0;

    hsla(h, s, l, alpha)
}

/// macOS 27 (Golden Gate) Surface Elevation & Semantic Telemetry Palette (dark & light modes).
///
/// Uses tonal surface hierarchy instead of heavy border-box outlines, while preserving
/// crisp Linux CSD window framing and vibrant telemetry spline charts.
#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub is_dark: bool,

    // macOS 27 5-tier Surface Hierarchy
    pub shell_bg: Hsla,
    pub stage_bg: Hsla,
    pub elevated_surface: Hsla,
    pub surface_lowest: Hsla,
    pub surface_low: Hsla,
    pub surface_container: Hsla,
    pub surface_high: Hsla,
    pub surface_highest: Hsla,

    // Overlays, focus & utility tokens
    pub transparent: Hsla,
    pub scrim: Hsla,
    pub focus_ring: Hsla,

    // Semantic Status Containers
    pub warn_container: Hsla,
    pub err_container: Hsla,
    pub outline_variant: Hsla,

    // Window background
    #[allow(dead_code)]
    pub window_bg: Hsla,
    pub pill_track_bg: Hsla,

    // Borders & hairline dividers
    pub border_subtle: Hsla,
    pub border_strong: Hsla,
    pub grid_line: Hsla,

    // Row states
    pub row_hover: Hsla,
    pub row_selected: Hsla,

    // Typography
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,

    // Telemetry series colors
    pub cpu_blue: Hsla,
    pub cpu_blue_fill: Hsla,
    pub mem_violet: Hsla,
    pub mem_violet_fill: Hsla,
    pub gpu_emerald: Hsla,
    pub gpu_emerald_fill: Hsla,
    pub disk_amber: Hsla,
    pub disk_amber_fill: Hsla,
    pub net_cyan: Hsla,
    pub net_cyan_fill: Hsla,
    pub zram_teal: Hsla,

    // Semantic status & Linux PSI health
    pub status_healthy: Hsla,
    pub status_healthy_bg: Hsla,
    pub status_warning: Hsla,
    pub status_warning_bg: Hsla,
    pub status_critical: Hsla,
    pub status_critical_bg: Hsla,

    // Accent & danger
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub on_saturated: Hsla,
    pub danger: Hsla,

    // macOS 27 (Golden Gate) Refined Liquid Glass functional layer tokens
    pub glass_sidebar_bg: Hsla,
    pub glass_cluster_bg: Hsla,
    pub glass_slider_top: Hsla,
    pub glass_slider_bottom: Hsla,
    pub glass_specular_rim: Hsla,
    pub glass_outer_edge: Hsla,
}

impl ThemePalette {
    pub fn dark() -> Self {
        // macOS 27 Golden Gate Space Gray:
        // Diffused Liquid Glass functional layers + pure, solid high-contrast content stage
        let shell_bg = hex_rgba(0x111318, 1.0);
        let stage_bg = hex_rgba(0x17191E, 1.0);
        let surface_lowest = hex_rgba(0x121419, 1.0);
        let window_bg = shell_bg;
        let surface_low = stage_bg;
        let surface_container = hex_rgba(0x1E2128, 1.0);
        let surface_high = hex_rgba(0x272B34, 1.0);
        let surface_highest = hex_rgba(0x323744, 1.0);

        let accent = hex_rgba(0x3B9BFF, 1.0);
        let warn_container = hex_rgba(0x362510, 1.0);
        let err_container = hex_rgba(0x3E1820, 1.0);
        let outline_variant = hex_rgba(0xFFFFFF, 0.095);

        Self {
            is_dark: true,

            shell_bg,
            stage_bg,
            elevated_surface: surface_high,
            surface_lowest,
            surface_low,
            surface_container,
            surface_high,
            surface_highest,

            transparent: hsla(0.0, 0.0, 0.0, 0.0),
            scrim: hex_rgba(0x05070B, 0.62),
            focus_ring: hex_rgba(0x3B9BFF, 0.68),

            warn_container,
            err_container,
            outline_variant,

            window_bg,
            pill_track_bg: hex_rgba(0x14171D, 1.0),

            border_subtle: hex_rgba(0xFFFFFF, 0.08),
            border_strong: hex_rgba(0xFFFFFF, 0.16),
            grid_line: hex_rgba(0xFFFFFF, 0.05),

            row_hover: hex_rgba(0xFFFFFF, 0.052),
            row_selected: hex_rgba(0x0A84FF, 0.16),

            text_primary: hex_rgba(0xF4F6FA, 1.0),
            text_secondary: hex_rgba(0xB8C0CE, 1.0),
            text_muted: hex_rgba(0x8D96A6, 1.0),

            cpu_blue: hex_rgba(0x58A6FF, 1.0),
            cpu_blue_fill: hex_rgba(0x58A6FF, 0.16),
            mem_violet: hex_rgba(0xB48EFF, 1.0),
            mem_violet_fill: hex_rgba(0xB48EFF, 0.16),
            gpu_emerald: hex_rgba(0x32D583, 1.0),
            gpu_emerald_fill: hex_rgba(0x32D583, 0.16),
            disk_amber: hex_rgba(0xF5B731, 1.0),
            disk_amber_fill: hex_rgba(0xF5B731, 0.16),
            net_cyan: hex_rgba(0x38BDF8, 1.0),
            net_cyan_fill: hex_rgba(0x38BDF8, 0.16),
            zram_teal: hex_rgba(0x2DD4BF, 1.0),

            status_healthy: hex_rgba(0x32D583, 1.0),
            status_healthy_bg: hex_rgba(0x103224, 0.96),
            status_warning: hex_rgba(0xF5B731, 1.0),
            status_warning_bg: warn_container,
            status_critical: hex_rgba(0xF97066, 1.0),
            status_critical_bg: err_container,

            accent,
            on_accent: hex_rgba(0x090E18, 1.0),
            on_saturated: hsla(0.0, 0.0, 1.0, 0.96),
            danger: hex_rgba(0xF97066, 1.0),

            glass_sidebar_bg: hex_rgba(0x1B1E25, 0.96),
            glass_cluster_bg: hex_rgba(0x161920, 0.96),
            glass_slider_top: hex_rgba(0x3A4150, 1.0),
            glass_slider_bottom: hex_rgba(0x2B303C, 1.0),
            glass_specular_rim: hsla(0.0, 0.0, 0.0, 0.0),
            glass_outer_edge: hex_rgba(0xFFFFFF, 0.105),
        }
    }

    pub fn light() -> Self {
        // macOS 27 Golden Gate Silver Daylight:
        // Diffused silver-white Liquid Glass chrome + crisp pure white content stage
        let shell_bg = hex_rgba(0xEAECEF, 1.0);
        let stage_bg = hex_rgba(0xFFFFFF, 1.0);
        let surface_lowest = hex_rgba(0xFFFFFF, 1.0);
        let window_bg = shell_bg;
        let surface_low = hex_rgba(0xF7F8FB, 1.0);
        let surface_container = hex_rgba(0xF4F6F9, 1.0);
        let surface_high = hex_rgba(0xEAEDF3, 1.0);
        let surface_highest = hex_rgba(0xDCE1EA, 1.0);

        let accent = hex_rgba(0x0066DC, 1.0);
        let warn_container = hex_rgba(0xFEF3C7, 1.0);
        let err_container = hex_rgba(0xFEE2E2, 1.0);
        let outline_variant = hex_rgba(0x0F172A, 0.11);

        Self {
            is_dark: false,

            shell_bg,
            stage_bg,
            elevated_surface: surface_lowest,
            surface_lowest,
            surface_low,
            surface_container,
            surface_high,
            surface_highest,

            transparent: hsla(0.0, 0.0, 0.0, 0.0),
            scrim: hex_rgba(0x0F172A, 0.26),
            focus_ring: hex_rgba(0x0066DC, 0.52),

            warn_container,
            err_container,
            outline_variant,

            window_bg,
            pill_track_bg: hex_rgba(0xE3E6EC, 1.0),

            border_subtle: hex_rgba(0x0F172A, 0.085),
            border_strong: hex_rgba(0x0F172A, 0.16),
            grid_line: hex_rgba(0x0F172A, 0.055),

            row_hover: hex_rgba(0x0F172A, 0.045),
            row_selected: hex_rgba(0x007AFF, 0.11),

            text_primary: hex_rgba(0x0F172A, 1.0),
            text_secondary: hex_rgba(0x475467, 1.0),
            text_muted: hex_rgba(0x5B6472, 1.0),

            cpu_blue: hex_rgba(0x0066DC, 1.0),
            cpu_blue_fill: hex_rgba(0x0066DC, 0.13),
            mem_violet: hex_rgba(0x7C3AED, 1.0),
            mem_violet_fill: hex_rgba(0x7C3AED, 0.13),
            gpu_emerald: hex_rgba(0x047857, 1.0),
            gpu_emerald_fill: hex_rgba(0x047857, 0.13),
            disk_amber: hex_rgba(0xB45309, 1.0),
            disk_amber_fill: hex_rgba(0xB45309, 0.13),
            net_cyan: hex_rgba(0x0369A1, 1.0),
            net_cyan_fill: hex_rgba(0x0369A1, 0.13),
            zram_teal: hex_rgba(0x0F766E, 1.0),

            status_healthy: hex_rgba(0x047857, 1.0),
            status_healthy_bg: hex_rgba(0xDCFCE7, 0.94),
            status_warning: hex_rgba(0xB45309, 1.0),
            status_warning_bg: warn_container,
            status_critical: hex_rgba(0xB91C1C, 1.0),
            status_critical_bg: err_container,

            accent,
            on_accent: hex_rgba(0xFFFFFF, 1.0),
            on_saturated: hsla(0.0, 0.0, 1.0, 0.96),
            danger: hex_rgba(0xDC2626, 1.0),

            glass_sidebar_bg: hex_rgba(0xF6F7FA, 0.97),
            glass_cluster_bg: hex_rgba(0xE1E5EC, 0.95),
            glass_slider_top: hex_rgba(0xFFFFFF, 1.0),
            glass_slider_bottom: hex_rgba(0xF7F9FC, 1.0),
            glass_specular_rim: hsla(0.0, 0.0, 0.0, 0.0),
            glass_outer_edge: hex_rgba(0x0F172A, 0.115),
        }
    }

    pub fn from_dark(is_dark: bool) -> Self {
        if is_dark { Self::dark() } else { Self::light() }
    }

    /// Deterministic pleasant studio avatar color derived from a process/app name.
    /// Uses a curated 12-tone palette tuned for WCAG AA (>= 4.5:1) legibility with white initials.
    /// Semantic border stroke for filled destructive (`theme.danger`) buttons.
    pub fn danger_border(&self) -> Hsla {
        hsla(
            self.danger.h,
            self.danger.s,
            if self.is_dark {
                (self.danger.l + 0.08).min(0.95)
            } else {
                (self.danger.l - 0.08).max(0.10)
            },
            0.65,
        )
    }

    /// Semantic hover background for filled destructive (`theme.danger`) buttons.
    pub fn danger_hover(&self) -> Hsla {
        hsla(
            self.danger.h,
            self.danger.s,
            if self.is_dark {
                (self.danger.l + 0.06).min(0.95)
            } else {
                (self.danger.l - 0.07).max(0.10)
            },
            self.danger.a,
        )
    }

    pub fn avatar_color(&self, seed: &str) -> Hsla {
        const DARK_TONES: [u32; 12] = [
            0x3B6FD8, // cobalt
            0x5B5BD6, // indigo
            0x7C4DFF, // violet
            0x9D4EDD, // plum
            0xC23B75, // rose
            0xC94A4A, // coral
            0xB8621B, // ochre
            0x2E7D5B, // emerald
            0x1E7E78, // teal
            0x1F73A8, // cerulean
            0x4368A6, // slate-blue
            0x6D5B97, // muted amethyst
        ];
        const LIGHT_TONES: [u32; 12] = [
            0x2557C7, // cobalt
            0x4C4CB8, // indigo
            0x6D3EE0, // violet
            0x8838C7, // plum
            0xB42B68, // rose
            0xB83B3B, // coral
            0xA85410, // ochre
            0x1F6E4D, // emerald
            0x146E68, // teal
            0x166496, // cerulean
            0x375A94, // slate-blue
            0x5E4C86, // muted amethyst
        ];
        let mut hash: u32 = 2166136261;
        for b in seed.as_bytes() {
            hash ^= *b as u32;
            hash = hash.wrapping_mul(16777619);
        }
        let idx = (hash as usize) % DARK_TONES.len();
        let hex = if self.is_dark {
            DARK_TONES[idx]
        } else {
            LIGHT_TONES[idx]
        };
        hex_rgba(hex, 0.94)
    }

    /// PSI stall health status (label, foreground color, chip background color).
    pub fn psi_health(
        &self,
        max_stall_avg10: f32,
        lang: AppLanguage,
    ) -> (&'static str, Hsla, Hsla) {
        if max_stall_avg10 >= 15.0 {
            (
                t(lang, "严重阻塞", "Stalled"),
                self.status_critical,
                self.status_critical_bg,
            )
        } else if max_stall_avg10 >= 3.0 {
            (
                t(lang, "轻度压力", "Pressure"),
                self.status_warning,
                self.status_warning_bg,
            )
        } else {
            (
                t(lang, "健康流畅", "Healthy"),
                self.status_healthy,
                self.status_healthy_bg,
            )
        }
    }
}

/// Unified 3-tier responsive desktop scale driven by viewport width.
/// Keeps base typography crisp and stable while expanding card geometry,
/// sparkline heights, side panels, and breathing room on large monitors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiDensity {
    Compact,
    Standard,
    Spacious,
}

impl UiDensity {
    pub fn from_viewport(vw: f32) -> Self {
        if vw >= 1760.0 {
            Self::Spacious
        } else if vw >= 1360.0 {
            Self::Standard
        } else {
            Self::Compact
        }
    }

    /// Standard card inner padding.
    pub fn card_pad(self) -> f32 {
        match self {
            Self::Compact => 12.0,
            Self::Standard => 15.0,
            Self::Spacious => 18.0,
        }
    }

    /// Standard gap between cards / sections.
    pub fn section_gap(self) -> f32 {
        match self {
            Self::Compact => 10.0,
            Self::Standard => 12.0,
            Self::Spacious => 14.0,
        }
    }

    /// Inspector / detail side panel width for Processes, App Center, Diagnostics.
    pub fn side_panel_w(self) -> f32 {
        match self {
            Self::Compact => 360.0,
            Self::Standard => 400.0,
            Self::Spacious => 440.0,
        }
    }

    /// Progress bar thickness for hardware companion cards.
    pub fn bar_height(self) -> f32 {
        match self {
            Self::Compact => 4.0,
            Self::Standard => 5.0,
            Self::Spacious => 6.0,
        }
    }
}

/// Synchronize `gpui-kit`'s global `Theme` (which powers `TabBar::segmented()`, `Switch`,
/// `Input`, `Button`, Linux CSD `WindowBorder`, and scrollbars) with Coolview's macOS 27
/// Golden Gate dark/light palette.
pub fn sync_gpui_theme(dark: bool, cx: &mut gpui_kit::App) {
    use gpui_kit::base::Spring;
    use gpui_kit::component::{Theme, ThemeMode, ThemeToken};
    use std::time::Duration;

    let palette = ThemePalette::from_dark(dark);
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    let slider_solid = if dark {
        palette.surface_high
    } else {
        palette.stage_bg
    };
    let slider_token = ThemeToken::new(
        slider_solid,
        crate::widgets::macos_chrome::glass_slider_bg(&palette),
    );
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        theme.tokens.background = slider_token;
        theme.foreground = palette.text_primary;
        theme.primary = palette.accent;
        theme.primary_foreground = palette.on_accent;
        theme.secondary = palette.surface_container;
        theme.secondary_foreground = palette.text_primary;
        theme.muted = palette.glass_cluster_bg;
        theme.muted_foreground = palette.text_muted;
        theme.border = palette.border_subtle;
        theme.ring = palette.focus_ring;
        theme.tab_bar = palette.glass_cluster_bg;
        theme.tab_bar_segmented = palette.glass_cluster_bg;
        theme.tab_foreground = palette.text_secondary;
        theme.tab_active = palette.glass_slider_top;
        theme.tab_active_foreground = palette.text_primary;
        theme.sidebar = palette.glass_sidebar_bg;
        theme.sidebar_foreground = palette.text_primary;
        theme.sidebar_border = palette.glass_outer_edge;
        theme.radius = px(SHAPE_SM);
        theme.radius_lg = px(SHAPE_MD);
        theme.window_radius = px(20.0);
        // macOS 27 Golden Gate crisp desktop spring physics:
        // Fast attack + near-critical damping (zero sluggishness or bouncy overshoot)
        theme.motion.spring_move = Spring::new(Duration::from_millis(200))
            .with_damping(0.94)
            .with_epsilon(0.1);
        theme.motion.spring_control = Spring::new(Duration::from_millis(150))
            .with_damping(0.92)
            .with_epsilon(0.005);
        theme.font_family = SharedString::from(ui_font_family());
        theme.mono_font_family = SharedString::from(mono_font_family());
        theme.font_size = px(13.5);
        theme.mono_font_size = px(13.0);
        theme.window_border = if dark {
            hex_rgba(0x2E333E, 0.95)
        } else {
            hex_rgba(0xC2CAD6, 0.95)
        };
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hsla_to_rgb(c: Hsla) -> (f32, f32, f32) {
        let h = c.h.rem_euclid(1.0);
        let s = c.s.clamp(0.0, 1.0);
        let l = c.l.clamp(0.0, 1.0);
        if s <= f32::EPSILON {
            return (l, l, l);
        }
        let q = if l < 0.5 {
            l * (1.0 + s)
        } else {
            l + s - l * s
        };
        let p = 2.0 * l - q;
        let hue2rgb = |mut t: f32| {
            if t < 0.0 {
                t += 1.0;
            }
            if t > 1.0 {
                t -= 1.0;
            }
            if t < 1.0 / 6.0 {
                p + (q - p) * 6.0 * t
            } else if t < 0.5 {
                q
            } else if t < 2.0 / 3.0 {
                p + (q - p) * (2.0 / 3.0 - t) * 6.0
            } else {
                p
            }
        };
        (hue2rgb(h + 1.0 / 3.0), hue2rgb(h), hue2rgb(h - 1.0 / 3.0))
    }

    fn relative_luminance(c: Hsla) -> f32 {
        let (r, g, b) = hsla_to_rgb(c);
        let lin = |v: f32| {
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
    }

    fn contrast_ratio(fg: Hsla, bg: Hsla) -> f32 {
        let l1 = relative_luminance(fg);
        let l2 = relative_luminance(bg);
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn dark_and_light_palettes_meet_wcag_aa_text_and_telemetry_contrast() {
        for (name, p) in [
            ("dark", ThemePalette::dark()),
            ("light", ThemePalette::light()),
        ] {
            for (bg_name, bg) in [
                ("stage_bg", p.stage_bg),
                ("surface_container", p.surface_container),
            ] {
                assert!(
                    contrast_ratio(p.text_primary, bg) >= 10.0,
                    "{name} text_primary on {bg_name} contrast too low"
                );
                assert!(
                    contrast_ratio(p.text_secondary, bg) >= 6.0,
                    "{name} text_secondary on {bg_name} contrast too low"
                );
                assert!(
                    contrast_ratio(p.text_muted, bg) >= 4.5,
                    "{name} text_muted on {bg_name} contrast too low: {:.2}",
                    contrast_ratio(p.text_muted, bg)
                );
                for (ch_name, ch_color) in [
                    ("cpu_blue", p.cpu_blue),
                    ("mem_violet", p.mem_violet),
                    ("gpu_emerald", p.gpu_emerald),
                    ("disk_amber", p.disk_amber),
                    ("net_cyan", p.net_cyan),
                    ("zram_teal", p.zram_teal),
                ] {
                    let ratio = contrast_ratio(ch_color, bg);
                    assert!(
                        ratio >= 4.5,
                        "{name} {ch_name} on {bg_name} fails WCAG AA: {ratio:.2}"
                    );
                }
            }
            assert!(
                contrast_ratio(p.status_healthy, p.status_healthy_bg) >= 4.5,
                "{name} status_healthy contrast too low"
            );
            assert!(
                contrast_ratio(p.status_warning, p.status_warning_bg) >= 4.5,
                "{name} status_warning contrast too low"
            );
            assert!(
                contrast_ratio(p.status_critical, p.status_critical_bg) >= 4.5,
                "{name} status_critical contrast too low"
            );
            assert!(
                contrast_ratio(p.on_accent, p.accent) >= 4.5,
                "{name} on_accent on accent contrast too low: {:.2}",
                contrast_ratio(p.on_accent, p.accent)
            );
            assert!(
                contrast_ratio(p.on_accent, p.status_healthy) >= 4.5,
                "{name} on_accent on status_healthy contrast too low: {:.2}",
                contrast_ratio(p.on_accent, p.status_healthy)
            );
            assert!(
                contrast_ratio(p.on_accent, p.danger) >= 4.5,
                "{name} on_accent on danger contrast too low: {:.2}",
                contrast_ratio(p.on_accent, p.danger)
            );
            assert!(
                contrast_ratio(p.on_accent, p.danger_hover()) >= 4.5,
                "{name} on_accent on danger_hover contrast too low: {:.2}",
                contrast_ratio(p.on_accent, p.danger_hover())
            );
            for sample in [
                "firefox",
                "code",
                "docker",
                "systemd",
                "postgres",
                "redis",
                "alacritty",
                "obsidian",
                "blender",
                "steam",
                "discord",
                "chrome",
            ] {
                let av = p.avatar_color(sample);
                let ratio = contrast_ratio(p.on_saturated, av);
                assert!(
                    ratio >= 4.5,
                    "{name} avatar_color({sample}) on_saturated contrast too low: {ratio:.2}"
                );
            }
        }
    }
}
