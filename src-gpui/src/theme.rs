use gpui_kit::{Hsla, hsla};

/// Semantic color palette for Coolview's translucent spatial UI (dark & light modes).
///
/// Designed for Linux modern CSD, translucent inset sidebar, borderless rounded rows,
/// and glowing telemetry spline charts.
#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub is_dark: bool,

    // Window & spatial elevation surfaces
    pub window_bg: Hsla,
    pub sidebar_bg: Hsla,
    pub surface_bg: Hsla,
    pub surface_elevated: Hsla,
    pub floating_card_bg: Hsla,
    pub pill_track_bg: Hsla,
    pub pill_active_bg: Hsla,
    pub input_bg: Hsla,

    // Borders & hairline dividers
    pub border_subtle: Hsla,
    pub border_strong: Hsla,
    pub grid_line: Hsla,

    // Row states
    pub row_hover: Hsla,
    pub row_selected: Hsla,
    pub row_selected_border: Hsla,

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
    pub accent_soft: Hsla,
    pub danger: Hsla,
    pub danger_soft: Hsla,
}

impl ThemePalette {
    pub fn dark() -> Self {
        Self {
            is_dark: true,

            window_bg: hsla(225.0 / 360.0, 0.22, 0.08, 1.0),
            sidebar_bg: hsla(224.0 / 360.0, 0.20, 0.11, 0.94),
            surface_bg: hsla(224.0 / 360.0, 0.19, 0.12, 1.0),
            surface_elevated: hsla(224.0 / 360.0, 0.18, 0.15, 1.0),
            floating_card_bg: hsla(224.0 / 360.0, 0.20, 0.14, 0.96),
            pill_track_bg: hsla(224.0 / 360.0, 0.20, 0.09, 0.90),
            pill_active_bg: hsla(224.0 / 360.0, 0.18, 0.22, 1.0),
            input_bg: hsla(224.0 / 360.0, 0.22, 0.09, 0.95),

            border_subtle: hsla(220.0 / 360.0, 0.18, 0.32, 0.28),
            border_strong: hsla(220.0 / 360.0, 0.20, 0.42, 0.45),
            grid_line: hsla(220.0 / 360.0, 0.15, 0.45, 0.14),

            row_hover: hsla(220.0 / 360.0, 0.22, 0.24, 0.42),
            row_selected: hsla(214.0 / 360.0, 0.65, 0.52, 0.18),
            row_selected_border: hsla(214.0 / 360.0, 0.78, 0.62, 0.45),

            text_primary: hsla(210.0 / 360.0, 0.20, 0.95, 1.0),
            text_secondary: hsla(215.0 / 360.0, 0.14, 0.72, 1.0),
            text_muted: hsla(218.0 / 360.0, 0.12, 0.52, 1.0),

            cpu_blue: hsla(212.0 / 360.0, 0.92, 0.62, 1.0),
            cpu_blue_fill: hsla(212.0 / 360.0, 0.92, 0.62, 0.18),
            mem_violet: hsla(265.0 / 360.0, 0.85, 0.68, 1.0),
            mem_violet_fill: hsla(265.0 / 360.0, 0.85, 0.68, 0.18),
            gpu_emerald: hsla(156.0 / 360.0, 0.78, 0.52, 1.0),
            gpu_emerald_fill: hsla(156.0 / 360.0, 0.78, 0.52, 0.18),
            disk_amber: hsla(36.0 / 360.0, 0.92, 0.58, 1.0),
            disk_amber_fill: hsla(36.0 / 360.0, 0.92, 0.58, 0.18),
            net_cyan: hsla(192.0 / 360.0, 0.88, 0.56, 1.0),
            net_cyan_fill: hsla(192.0 / 360.0, 0.88, 0.56, 0.18),
            zram_teal: hsla(175.0 / 360.0, 0.72, 0.48, 1.0),

            status_healthy: hsla(152.0 / 360.0, 0.72, 0.52, 1.0),
            status_healthy_bg: hsla(152.0 / 360.0, 0.72, 0.52, 0.14),
            status_warning: hsla(38.0 / 360.0, 0.92, 0.58, 1.0),
            status_warning_bg: hsla(38.0 / 360.0, 0.92, 0.58, 0.16),
            status_critical: hsla(355.0 / 360.0, 0.86, 0.62, 1.0),
            status_critical_bg: hsla(355.0 / 360.0, 0.86, 0.62, 0.16),

            accent: hsla(212.0 / 360.0, 0.92, 0.62, 1.0),
            accent_soft: hsla(212.0 / 360.0, 0.92, 0.62, 0.16),
            danger: hsla(355.0 / 360.0, 0.84, 0.60, 1.0),
            danger_soft: hsla(355.0 / 360.0, 0.84, 0.60, 0.16),
        }
    }

    pub fn light() -> Self {
        Self {
            is_dark: false,

            window_bg: hsla(220.0 / 360.0, 0.22, 0.96, 1.0),
            sidebar_bg: hsla(220.0 / 360.0, 0.20, 0.93, 0.94),
            surface_bg: hsla(0.0, 0.0, 1.0, 1.0),
            surface_elevated: hsla(220.0 / 360.0, 0.18, 0.97, 1.0),
            floating_card_bg: hsla(0.0, 0.0, 1.0, 0.96),
            pill_track_bg: hsla(220.0 / 360.0, 0.16, 0.90, 0.95),
            pill_active_bg: hsla(0.0, 0.0, 1.0, 1.0),
            input_bg: hsla(220.0 / 360.0, 0.16, 0.94, 1.0),

            border_subtle: hsla(220.0 / 360.0, 0.16, 0.72, 0.42),
            border_strong: hsla(220.0 / 360.0, 0.18, 0.62, 0.58),
            grid_line: hsla(220.0 / 360.0, 0.14, 0.55, 0.16),

            row_hover: hsla(220.0 / 360.0, 0.22, 0.88, 0.55),
            row_selected: hsla(214.0 / 360.0, 0.82, 0.52, 0.12),
            row_selected_border: hsla(214.0 / 360.0, 0.78, 0.48, 0.42),

            text_primary: hsla(222.0 / 360.0, 0.25, 0.14, 1.0),
            text_secondary: hsla(220.0 / 360.0, 0.14, 0.36, 1.0),
            text_muted: hsla(220.0 / 360.0, 0.10, 0.52, 1.0),

            cpu_blue: hsla(214.0 / 360.0, 0.86, 0.48, 1.0),
            cpu_blue_fill: hsla(214.0 / 360.0, 0.86, 0.48, 0.15),
            mem_violet: hsla(265.0 / 360.0, 0.72, 0.54, 1.0),
            mem_violet_fill: hsla(265.0 / 360.0, 0.72, 0.54, 0.15),
            gpu_emerald: hsla(156.0 / 360.0, 0.72, 0.38, 1.0),
            gpu_emerald_fill: hsla(156.0 / 360.0, 0.72, 0.38, 0.15),
            disk_amber: hsla(34.0 / 360.0, 0.90, 0.45, 1.0),
            disk_amber_fill: hsla(34.0 / 360.0, 0.90, 0.45, 0.15),
            net_cyan: hsla(194.0 / 360.0, 0.84, 0.40, 1.0),
            net_cyan_fill: hsla(194.0 / 360.0, 0.84, 0.40, 0.15),
            zram_teal: hsla(175.0 / 360.0, 0.68, 0.38, 1.0),

            status_healthy: hsla(152.0 / 360.0, 0.68, 0.36, 1.0),
            status_healthy_bg: hsla(152.0 / 360.0, 0.68, 0.36, 0.12),
            status_warning: hsla(36.0 / 360.0, 0.88, 0.44, 1.0),
            status_warning_bg: hsla(36.0 / 360.0, 0.88, 0.44, 0.14),
            status_critical: hsla(355.0 / 360.0, 0.78, 0.48, 1.0),
            status_critical_bg: hsla(355.0 / 360.0, 0.78, 0.48, 0.14),

            accent: hsla(214.0 / 360.0, 0.86, 0.48, 1.0),
            accent_soft: hsla(214.0 / 360.0, 0.86, 0.48, 0.12),
            danger: hsla(355.0 / 360.0, 0.78, 0.48, 1.0),
            danger_soft: hsla(355.0 / 360.0, 0.78, 0.48, 0.12),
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
            hsla(hue, 0.62, 0.54, 0.88)
        } else {
            hsla(hue, 0.64, 0.46, 0.90)
        }
    }

    /// Color for a core utilization pill based on load percentage.
    pub fn core_load_color(&self, pct: f32) -> Hsla {
        if pct >= 85.0 {
            self.status_critical
        } else if pct >= 55.0 {
            self.disk_amber
        } else {
            self.cpu_blue
        }
    }

    /// PSI stall health status (label, foreground color, pill background color).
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
///
/// Without this, `gpui_kit::init(cx)` defaults to `ThemeMode::Light`, causing `WindowBorder`
/// and `Root` to paint a 1px light/white border and white surface behind the dark workspace.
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
            hsla(224.0 / 360.0, 0.22, 0.13, 0.95)
        } else {
            palette.border_strong
        };
    });
}
