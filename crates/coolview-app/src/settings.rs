//! Persistent application settings stored in the user's XDG config directory.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{AppError, AppResult};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub sample_interval_ms: u64,
    pub dark_mode: bool,
    pub adaptive_high_refresh: bool,
    pub close_to_tray: bool,
    pub history_capacity: usize,
    pub mcp_enabled: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            sample_interval_ms: 1000,
            dark_mode: true,
            adaptive_high_refresh: true,
            close_to_tray: false,
            history_capacity: 3600,
            mcp_enabled: true,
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

        let original = AppSettings {
            sample_interval_ms: 500,
            dark_mode: false,
            adaptive_high_refresh: true,
            close_to_tray: true,
            history_capacity: 7200,
            mcp_enabled: false,
        };

        original.save_to(&file).expect("save should succeed");
        let loaded = AppSettings::load_from(&file);
        assert_eq!(loaded, original);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_returns_defaults() {
        let missing = std::env::temp_dir().join("coolview-nonexistent-settings-xyz.toml");
        assert_eq!(AppSettings::load_from(&missing), AppSettings::default());
    }
}
