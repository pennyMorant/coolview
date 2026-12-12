use gpui_kit::{Hsla, hsla};

/// Official Material Design 3 Shape Scale tokens (in logical pixels).
///
/// Strictly separates Chips (`SHAPE_SM = 8.0`) from Action Buttons / Segmented Buttons /
/// Navigation Active Pills / Search Bar (`rounded_full()`), and Containers (`12`/`16`/`28`).
pub const SHAPE_XS: f32 = 4.0;
pub const SHAPE_SM: f32 = 8.0;
pub const SHAPE_MD: f32 = 12.0;
pub const SHAPE_LG: f32 = 16.0;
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

    // MD3 5-tier Tonal Surface Hierarchy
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
        let surface_lowest = hex_rgba(0x0C0E13, 1.0);
        let window_bg = hex_rgba(0x111318, 1.0);
        let surface_low = hex_rgba(0x191C22, 1.0);
        let surface_container = hex_rgba(0x1D2027, 1.0);
        let surface_high = hex_rgba(0x272B34, 1.0);
        let surface_highest = hex_rgba(0x323641, 1.0);

        let accent = hex_rgba(0xA8C7FA, 1.0);
        let primary_container = hex_rgba(0x062E6F, 1.0);
        let on_primary_container = hex_rgba(0xD3E3FD, 1.0);
        let secondary_container = hex_rgba(0x33445E, 1.0);
        let on_secondary_container = hex_rgba(0xD3E3FD, 1.0);
        let warn_container = hex_rgba(0x3D2E16, 1.0);
        let err_container = hex_rgba(0x4A1D22, 1.0);
        let outline_variant = hex_rgba(0x424752, 0.58);

        Self {
            is_dark: true,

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

            border_subtle: hex_rgba(0x424752, 0.34),
            border_strong: hex_rgba(0x525866, 0.52),
            grid_line: hex_rgba(0x8C919E, 0.14),

            row_hover: hex_rgba(0xE2E2E9, 0.06),
            row_selected: hex_rgba(0xA8C7FA, 0.14),

            text_primary: hex_rgba(0xE2E2E9, 1.0),
            text_secondary: hex_rgba(0xC2C6D2, 1.0),
            text_muted: hex_rgba(0x8C919E, 1.0),

            cpu_blue: hex_rgba(0xA8C7FA, 1.0),
            cpu_blue_fill: hex_rgba(0xA8C7FA, 0.18),
            mem_violet: hex_rgba(0xD0BCFF, 1.0),
            mem_violet_fill: hex_rgba(0xD0BCFF, 0.18),
            gpu_emerald: hex_rgba(0x7CDA9F, 1.0),
            gpu_emerald_fill: hex_rgba(0x7CDA9F, 0.18),
            disk_amber: hex_rgba(0xF6C36B, 1.0),
            disk_amber_fill: hex_rgba(0xF6C36B, 0.18),
            net_cyan: hex_rgba(0x76D8E8, 1.0),
            net_cyan_fill: hex_rgba(0x76D8E8, 0.18),
            zram_teal: hex_rgba(0x64D8CB, 1.0),

            status_healthy: hex_rgba(0x7CDA9F, 1.0),
            status_healthy_bg: hex_rgba(0x163826, 0.92),
            status_warning: hex_rgba(0xF6C36B, 1.0),
            status_warning_bg: warn_container,
            status_critical: hex_rgba(0xFFB4AB, 1.0),
            status_critical_bg: err_container,

            accent,
            danger: hex_rgba(0xFFB4AB, 1.0),
        }
    }

    pub fn light() -> Self {
        let surface_lowest = hex_rgba(0xFFFFFF, 1.0);
        let window_bg = hex_rgba(0xF8F9FF, 1.0);
        let surface_low = hex_rgba(0xF1F4FC, 1.0);
        let surface_container = hex_rgba(0xEBEEF7, 1.0);
        let surface_high = hex_rgba(0xE4E8F2, 1.0);
        let surface_highest = hex_rgba(0xDCE1EC, 1.0);

        let accent = hex_rgba(0x1A56B0, 1.0);
        let primary_container = hex_rgba(0xD3E3FD, 1.0);
        let on_primary_container = hex_rgba(0x041E49, 1.0);
        let secondary_container = hex_rgba(0xD6E3F8, 1.0);
        let on_secondary_container = hex_rgba(0x0E1D35, 1.0);
        let warn_container = hex_rgba(0xFCECD0, 1.0);
        let err_container = hex_rgba(0xFCDAD7, 1.0);
        let outline_variant = hex_rgba(0xC2C6D2, 0.80);

        Self {
            is_dark: false,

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

            border_subtle: hex_rgba(0xC2C6D2, 0.50),
            border_strong: hex_rgba(0x9EA4B3, 0.65),
            grid_line: hex_rgba(0x737782, 0.16),

            row_hover: hex_rgba(0x1A1C22, 0.05),
            row_selected: hex_rgba(0x1A56B0, 0.12),

            text_primary: hex_rgba(0x1A1C22, 1.0),
            text_secondary: hex_rgba(0x454852, 1.0),
            text_muted: hex_rgba(0x6D717D, 1.0),

            cpu_blue: hex_rgba(0x1A56B0, 1.0),
            cpu_blue_fill: hex_rgba(0x1A56B0, 0.14),
            mem_violet: hex_rgba(0x6750A4, 1.0),
            mem_violet_fill: hex_rgba(0x6750A4, 0.14),
            gpu_emerald: hex_rgba(0x1B7A47, 1.0),
            gpu_emerald_fill: hex_rgba(0x1B7A47, 0.14),
            disk_amber: hex_rgba(0xA66500, 1.0),
            disk_amber_fill: hex_rgba(0xA66500, 0.14),
            net_cyan: hex_rgba(0x006A7B, 1.0),
            net_cyan_fill: hex_rgba(0x006A7B, 0.14),
            zram_teal: hex_rgba(0x006B63, 1.0),

            status_healthy: hex_rgba(0x1B7A47, 1.0),
            status_healthy_bg: hex_rgba(0xD3F3DF, 0.92),
            status_warning: hex_rgba(0x9A5B00, 1.0),
            status_warning_bg: warn_container,
            status_critical: hex_rgba(0xB3261E, 1.0),
            status_critical_bg: err_container,

            accent,
            danger: hex_rgba(0xB3261E, 1.0),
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
        theme.window_border = if dark {
            hex_rgba(0x272B34, 0.95)
        } else {
            palette.border_strong
        };
    });
}
