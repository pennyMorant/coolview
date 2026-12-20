//! Persistent application settings stored in the user's XDG config directory.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{AppError, AppResult};

/// Release track followed by the built-in auto-updater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    Stable,
    Preview,
}

impl UpdateChannel {
    /// Returns the default update channel matching the compile-time `COOLVIEW_BUILD_CHANNEL`.
    pub const fn default_for_build() -> Self {
        if const_eq_bytes(env!("COOLVIEW_BUILD_CHANNEL").as_bytes(), b"stable") {
            Self::Stable
        } else {
            Self::Preview
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Preview => "preview",
        }
    }
}

const fn const_eq_bytes(lhs: &[u8], rhs: &[u8]) -> bool {
    if lhs.len() != rhs.len() {
        return false;
    }
    let mut i = 0;
    while i < lhs.len() {
        if lhs[i] != rhs[i] {
            return false;
        }
        i += 1;
    }
    true
}

impl Default for UpdateChannel {
    fn default() -> Self {
        Self::default_for_build()
    }
}

impl fmt::Display for UpdateChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Chart rendering frame-rate governance mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChartRefreshMode {
    /// 1 Hz steady-state updates matching telemetry ticks (near-0% idle GPU).
    #[default]
    Eco1Hz,
    /// Smooth 30 FPS oscilloscope streaming with ~5x lower GPU cost than 144Hz.
    Balanced30Hz,
    /// Native display VSync streaming matching the host monitor's refresh rate.
    #[serde(alias = "smooth60hz")]
    NativeDisplay,
}

impl ChartRefreshMode {
    /// Target animation frame rate, or `None` when charts redraw on telemetry ticks or native VSync.
    pub const fn target_fps(self) -> Option<u32> {
        match self {
            Self::Eco1Hz | Self::NativeDisplay => None,
            Self::Balanced30Hz => Some(30),
        }
    }

    /// Returns `true` when charts should animate at the monitor's native VSync cadence.
    pub const fn is_native_vsync(self) -> bool {
        matches!(self, Self::NativeDisplay)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Eco1Hz => "eco1hz",
            Self::Balanced30Hz => "balanced30hz",
            Self::NativeDisplay => "nativedisplay",
        }
    }
}

impl fmt::Display for ChartRefreshMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// UI display language preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppLanguage {
    /// Follow the host OS locale (`LC_ALL` / `LC_MESSAGES` / `LANG`).
    #[default]
    System,
    /// Simplified Chinese (`zh-CN`).
    ZhCn,
    /// English (`en-US`).
    EnUs,
}

impl AppLanguage {
    /// Resolves `System` into a concrete `ZhCn` or `EnUs` locale using standard POSIX env vars.
    pub fn resolve(self) -> Self {
        match self {
            Self::System => detect_system_language(),
            other => other,
        }
    }

    pub const fn is_zh(self) -> bool {
        matches!(self, Self::ZhCn)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::ZhCn => "zhcn",
            Self::EnUs => "enus",
        }
    }
}

fn detect_system_language() -> AppLanguage {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                let lower = trimmed.to_ascii_lowercase();
                if lower.starts_with("zh") {
                    return AppLanguage::ZhCn;
                }
                if lower.starts_with("en") || lower == "c" || lower == "posix" {
                    return AppLanguage::EnUs;
                }
            }
        }
    }
    // Default to Simplified Chinese when locale is unspecified.
    AppLanguage::ZhCn
}

impl fmt::Display for AppLanguage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub sample_interval_ms: u64,
    pub dark_mode: bool,
    #[serde(default)]
    pub language: AppLanguage,
    pub adaptive_high_refresh: bool,
    #[serde(default)]
    pub chart_refresh_mode: ChartRefreshMode,
    pub close_to_tray: bool,
    pub history_capacity: usize,
    pub mcp_enabled: bool,
    pub auto_check_updates: bool,
    pub update_channel: UpdateChannel,
    #[serde(default)]
    pub github_token: Option<String>,
    #[serde(default)]
    pub skipped_update_version: Option<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            sample_interval_ms: 1000,
            dark_mode: true,
            language: AppLanguage::System,
            adaptive_high_refresh: true,
            chart_refresh_mode: ChartRefreshMode::default(),
            close_to_tray: false,
            history_capacity: 3600,
            mcp_enabled: true,
            auto_check_updates: true,
            update_channel: UpdateChannel::default_for_build(),
            github_token: None,
            skipped_update_version: None,
        }
    }
}

impl AppSettings {
    /// Default XDG configuration path (`~/.config/coolview/settings.toml` on Linux).
    pub fn config_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("coolview")
            .join("settings.toml")
    }

    /// Load settings from the default config path, falling back to `Default` if missing or invalid.
    pub fn load() -> Self {
        Self::load_from(&Self::config_path())
    }

    /// Load settings from an explicit path, falling back to `Default` if missing or invalid.
    pub fn load_from(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(raw) => match toml::from_str::<Self>(&raw) {
                Ok(mut parsed) => {
                    parsed.sanitize();
                    parsed
                }
                Err(err) => {
                    tracing::warn!(
                        path = %path.display(),
                        "failed to parse coolview settings, using defaults: {err}"
                    );
                    Self::default()
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(err) => {
                tracing::warn!(
                    path = %path.display(),
                    "failed to read coolview settings, using defaults: {err}"
                );
                Self::default()
            }
        }
    }

    /// Persist settings to the default XDG config path.
    pub fn save(&self) -> AppResult<()> {
        self.save_to(&Self::config_path())
    }

    /// Persist settings to an explicit file path, creating parent directories if needed.
    pub fn save_to(&self, path: &Path) -> AppResult<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut copy = self.clone();
        copy.sanitize();
        let serialized = toml::to_string_pretty(&copy)
            .map_err(|err| AppError::Config(format!("failed to serialize settings: {err}")))?;
        std::fs::write(path, serialized)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    /// Clamp numeric settings to safe operational ranges.
    pub fn sanitize(&mut self) {
        self.sample_interval_ms = self.sample_interval_ms.clamp(250, 10_000);
        self.history_capacity = self.history_capacity.clamp(60, 86_400);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_settings_via_toml() {
        let dir =
            std::env::temp_dir().join(format!("coolview-settings-test-{}", std::process::id()));
        let file = dir.join("settings.toml");

        for (channel, refresh_mode) in [
            (UpdateChannel::Stable, ChartRefreshMode::Eco1Hz),
            (UpdateChannel::Preview, ChartRefreshMode::Balanced30Hz),
            (UpdateChannel::Stable, ChartRefreshMode::NativeDisplay),
        ] {
            let original = AppSettings {
                sample_interval_ms: 500,
                dark_mode: false,
                language: AppLanguage::EnUs,
                adaptive_high_refresh: true,
                chart_refresh_mode: refresh_mode,
                close_to_tray: true,
                history_capacity: 7200,
                mcp_enabled: false,
                auto_check_updates: false,
                update_channel: channel,
                github_token: None,
                skipped_update_version: Some("v0.9.9".to_string()),
            };

            original.save_to(&file).expect("save should succeed");
            let raw = std::fs::read_to_string(&file).expect("settings file should exist");
            assert!(raw.contains(&format!("update_channel = \"{}\"", channel.as_str())));
            assert!(raw.contains(&format!(
                "chart_refresh_mode = \"{}\"",
                refresh_mode.as_str()
            )));

            let loaded = AppSettings::load_from(&file);
            assert_eq!(loaded, original);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backward_compatible_with_legacy_toml_without_updater_fields() {
        let legacy_toml = r#"
sample_interval_ms = 2000
dark_mode = true
adaptive_high_refresh = false
close_to_tray = true
history_capacity = 1800
mcp_enabled = true
"#;

        let parsed: AppSettings =
            toml::from_str(legacy_toml).expect("legacy settings.toml must deserialize cleanly");

        assert_eq!(parsed.sample_interval_ms, 2000);
        assert!(parsed.dark_mode);
        assert!(!parsed.adaptive_high_refresh);
        assert!(parsed.close_to_tray);
        assert_eq!(parsed.history_capacity, 1800);
        assert!(parsed.mcp_enabled);
        assert!(parsed.auto_check_updates);
        assert_eq!(parsed.update_channel, UpdateChannel::default_for_build());
        assert_eq!(parsed.chart_refresh_mode, ChartRefreshMode::Eco1Hz);
        assert_eq!(parsed.github_token, None);
        assert_eq!(parsed.skipped_update_version, None);
    }

    #[test]
    fn chart_refresh_mode_target_fps_and_default() {
        assert_eq!(ChartRefreshMode::default(), ChartRefreshMode::Eco1Hz);
        assert_eq!(ChartRefreshMode::Eco1Hz.target_fps(), None);
        assert!(!ChartRefreshMode::Eco1Hz.is_native_vsync());
        assert_eq!(ChartRefreshMode::Balanced30Hz.target_fps(), Some(30));
        assert!(!ChartRefreshMode::Balanced30Hz.is_native_vsync());
        assert_eq!(ChartRefreshMode::NativeDisplay.target_fps(), None);
        assert!(ChartRefreshMode::NativeDisplay.is_native_vsync());

        // Legacy `smooth60hz` config value must deserialize seamlessly to `NativeDisplay`.
        let legacy: AppSettings =
            toml::from_str("chart_refresh_mode = \"smooth60hz\"\n").expect("legacy alias parses");
        assert_eq!(legacy.chart_refresh_mode, ChartRefreshMode::NativeDisplay);
    }

    #[test]
    fn missing_file_returns_defaults() {
        let missing = std::env::temp_dir().join("coolview-nonexistent-settings-xyz.toml");
        assert_eq!(AppSettings::load_from(&missing), AppSettings::default());
    }
}
