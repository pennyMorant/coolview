use std::sync::OnceLock;

use gpui_kit::{Hsla, SharedString, hsla, px};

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

    let _ = UI_FONT_FAMILY.set(pick(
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
    ));

    let _ = MONO_FONT_FAMILY.set(pick(
        &[
            "JetBrains Mono",
            "IBM Plex Mono",
            "Fira Code",
            "Cascadia Mono",
            "Maple Mono",
            "Iosevka",
            "SF Mono",
            "Noto Sans Mono",
            "DejaVu Sans Mono",
            "Liberation Mono",
        ],
        "monospace",
    ));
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

/// Official Material Design 3 Shape Scale tokens (in logical pixels).
///
/// Strictly separates Chips (`SHAPE_SM = 8.0`) from Action Buttons / Segmented Buttons /
/// Navigation Active Pills / Search Bar (`rounded_full()`), and Containers (`12`/`16`/`28`).
pub const SHAPE_XS: f32 = 4.0;
pub const SHAPE_SM: f32 = 8.0;
pub const SHAPE_MD: f32 = 12.0;
pub const SHAPE_LG: f32 = 16.0;
pub const SHAPE_SHEET: f32 = 18.0;
pub const SHAPE_XL: f32 = 28.0;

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

/// Material Design 3 5-tier Tonal Surface Elevation & Semantic Palette (dark & light modes).
///
/// Uses tonal surface hierarchy instead of heavy border-box outlines, while preserving
/// crisp Linux CSD window framing and vibrant telemetry spline charts.
#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub is_dark: bool,

    // Lumen Deck MD3 5-tier Tonal Surface Hierarchy
    pub shell_bg: Hsla,
    pub stage_bg: Hsla,
    pub surface_lowest: Hsla,
    pub surface_low: Hsla,
    pub surface_container: Hsla,
    pub surface_high: Hsla,
    pub surface_highest: Hsla,

    // MD3 Semantic Containers
    pub primary_container: Hsla,
    pub on_primary_container: Hsla,
    pub secondary_container: Hsla,
    pub on_secondary_container: Hsla,
    pub warn_container: Hsla,
    pub err_container: Hsla,
    pub outline_variant: Hsla,

    // Window background (MD3 surface_dim)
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
    pub danger: Hsla,
}

impl ThemePalette {
    pub fn dark() -> Self {
        let shell_bg = hex_rgba(0x0E1015, 1.0);
        let stage_bg = hex_rgba(0x151821, 1.0);
        let surface_lowest = hex_rgba(0x10131A, 1.0);
        let window_bg = shell_bg;
        let surface_low = stage_bg;
        let surface_container = hex_rgba(0x1B1F2B, 1.0);
        let surface_high = hex_rgba(0x232837, 1.0);
        let surface_highest = hex_rgba(0x2C3244, 1.0);

        let accent = hex_rgba(0x94C5FF, 1.0);
        let primary_container = hex_rgba(0x153763, 1.0);
        let on_primary_container = hex_rgba(0xD8E9FF, 1.0);
        let secondary_container = hex_rgba(0x26354D, 1.0);
        let on_secondary_container = hex_rgba(0xD4E4FF, 1.0);
        let warn_container = hex_rgba(0x3F2D15, 1.0);
        let err_container = hex_rgba(0x491D23, 1.0);
        let outline_variant = hex_rgba(0xFFFFFF, 0.08);

        Self {
            is_dark: true,

            shell_bg,
            stage_bg,
            surface_lowest,
            surface_low,
            surface_container,
            surface_high,
            surface_highest,

            primary_container,
            on_primary_container,
            secondary_container,
            on_secondary_container,
            warn_container,
            err_container,
            outline_variant,

            window_bg,
            pill_track_bg: surface_lowest,

            border_subtle: hex_rgba(0xFFFFFF, 0.065),
            border_strong: hex_rgba(0x94C5FF, 0.28),
            grid_line: hex_rgba(0xFFFFFF, 0.055),

            row_hover: hex_rgba(0xFFFFFF, 0.045),
            row_selected: hex_rgba(0x94C5FF, 0.13),

            text_primary: hex_rgba(0xEDF0F7, 1.0),
            text_secondary: hex_rgba(0xABB3C6, 1.0),
            text_muted: hex_rgba(0x70788C, 1.0),

            cpu_blue: hex_rgba(0x7AB8FF, 1.0),
            cpu_blue_fill: hex_rgba(0x7AB8FF, 0.20),
            mem_violet: hex_rgba(0xC49BFF, 1.0),
            mem_violet_fill: hex_rgba(0xC49BFF, 0.20),
            gpu_emerald: hex_rgba(0x5CE0A8, 1.0),
            gpu_emerald_fill: hex_rgba(0x5CE0A8, 0.20),
            disk_amber: hex_rgba(0xFFB865, 1.0),
            disk_amber_fill: hex_rgba(0xFFB865, 0.20),
            net_cyan: hex_rgba(0x5CD8F0, 1.0),
            net_cyan_fill: hex_rgba(0x5CD8F0, 0.20),
            zram_teal: hex_rgba(0x5CD8F0, 1.0),

            status_healthy: hex_rgba(0x5CE0A8, 1.0),
            status_healthy_bg: hex_rgba(0x133828, 0.95),
            status_warning: hex_rgba(0xFFB865, 1.0),
            status_warning_bg: warn_container,
            status_critical: hex_rgba(0xFF8A8A, 1.0),
            status_critical_bg: err_container,

            accent,
            danger: hex_rgba(0xFF8A8A, 1.0),
        }
    }

    pub fn light() -> Self {
        let shell_bg = hex_rgba(0xEAEFF8, 1.0);
        let stage_bg = hex_rgba(0xF9FAFE, 1.0);
        let surface_lowest = hex_rgba(0xFFFFFF, 1.0);
        let window_bg = shell_bg;
        let surface_low = stage_bg;
        let surface_container = hex_rgba(0xEFF3FB, 1.0);
        let surface_high = hex_rgba(0xE4EAF6, 1.0);
        let surface_highest = hex_rgba(0xD7E0F0, 1.0);

        let accent = hex_rgba(0x175CD3, 1.0);
        let primary_container = hex_rgba(0xD5E5FF, 1.0);
        let on_primary_container = hex_rgba(0x062152, 1.0);
        let secondary_container = hex_rgba(0xD8E4F8, 1.0);
        let on_secondary_container = hex_rgba(0x102342, 1.0);
        let warn_container = hex_rgba(0xFEF3C7, 1.0);
        let err_container = hex_rgba(0xFEE2E2, 1.0);
        let outline_variant = hex_rgba(0x0F172A, 0.10);

        Self {
            is_dark: false,

            shell_bg,
            stage_bg,
            surface_lowest,
            surface_low,
            surface_container,
            surface_high,
            surface_highest,

            primary_container,
            on_primary_container,
            secondary_container,
            on_secondary_container,
            warn_container,
            err_container,
            outline_variant,

            window_bg,
            pill_track_bg: surface_high,

            border_subtle: hex_rgba(0x0F172A, 0.075),
            border_strong: hex_rgba(0x175CD3, 0.28),
            grid_line: hex_rgba(0x0F172A, 0.055),

            row_hover: hex_rgba(0x0F172A, 0.04),
            row_selected: hex_rgba(0x175CD3, 0.10),

            text_primary: hex_rgba(0x151924, 1.0),
            text_secondary: hex_rgba(0x4B5366, 1.0),
            text_muted: hex_rgba(0x7A8396, 1.0),

            cpu_blue: hex_rgba(0x175CD3, 1.0),
            cpu_blue_fill: hex_rgba(0x175CD3, 0.15),
            mem_violet: hex_rgba(0x7C3AED, 1.0),
            mem_violet_fill: hex_rgba(0x7C3AED, 0.15),
            gpu_emerald: hex_rgba(0x059669, 1.0),
            gpu_emerald_fill: hex_rgba(0x059669, 0.15),
            disk_amber: hex_rgba(0xD97706, 1.0),
            disk_amber_fill: hex_rgba(0xD97706, 0.15),
            net_cyan: hex_rgba(0x0284C7, 1.0),
            net_cyan_fill: hex_rgba(0x0284C7, 0.15),
            zram_teal: hex_rgba(0x0284C7, 1.0),

            status_healthy: hex_rgba(0x059669, 1.0),
            status_healthy_bg: hex_rgba(0xD1FAE5, 0.95),
            status_warning: hex_rgba(0xD97706, 1.0),
            status_warning_bg: warn_container,
            status_critical: hex_rgba(0xDC2626, 1.0),
            status_critical_bg: err_container,

            accent,
            danger: hex_rgba(0xDC2626, 1.0),
        }
    }

    pub fn from_dark(is_dark: bool) -> Self {
        if is_dark { Self::dark() } else { Self::light() }
    }

    /// Deterministic pleasant avatar color derived from a process/app name.
    pub fn avatar_color(&self, seed: &str) -> Hsla {
        let mut hash: u32 = 2166136261;
        for b in seed.as_bytes() {
            hash ^= *b as u32;
            hash = hash.wrapping_mul(16777619);
        }
        let hue = (hash % 360) as f32 / 360.0;
        if self.is_dark {
            hsla(hue, 0.56, 0.56, 0.88)
        } else {
            hsla(hue, 0.60, 0.44, 0.90)
        }
    }

    /// Color for a core utilization bar based on load percentage.
    pub fn core_load_color(&self, pct: f32) -> Hsla {
        if pct >= 85.0 {
            self.status_critical
        } else if pct >= 55.0 {
            self.disk_amber
        } else {
            self.cpu_blue
        }
    }

    /// PSI stall health status (label, foreground color, chip background color).
    pub fn psi_health(&self, max_stall_avg10: f32) -> (&'static str, Hsla, Hsla) {
        if max_stall_avg10 >= 15.0 {
            ("严重阻塞", self.status_critical, self.status_critical_bg)
        } else if max_stall_avg10 >= 3.0 {
            ("轻度压力", self.status_warning, self.status_warning_bg)
        } else {
            ("健康流畅", self.status_healthy, self.status_healthy_bg)
        }
    }
}

/// Synchronize `gpui-kit`'s global `Theme` (which powers `Root` background, Linux CSD
/// `WindowBorder`, and scrollbars) with Coolview's active dark/light palette.
pub fn sync_gpui_theme(dark: bool, cx: &mut gpui_kit::App) {
    use gpui_kit::component::{Theme, ThemeMode};

    let palette = ThemePalette::from_dark(dark);
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        theme.background = palette.window_bg;
        theme.font_family = SharedString::from(ui_font_family());
        theme.mono_font_family = SharedString::from(mono_font_family());
        theme.font_size = px(13.0);
        theme.mono_font_size = px(12.5);
        theme.window_border = if dark {
            hex_rgba(0x272B34, 0.95)
        } else {
            palette.border_strong
        };
    });
}
