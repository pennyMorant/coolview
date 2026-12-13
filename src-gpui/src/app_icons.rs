//! Freedesktop `.desktop` & icon-theme resolver for process logos with O(1) caching.
//!
//! Scans `.desktop` metadata once in a background thread at startup and caches resolved
//! `Icon=` file paths per process/app key so multi-process apps (Chrome, Firefox, Electron)
//! incur zero repeated filesystem I/O during telemetry ticks.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use coolview_core::model::ProcessOrigin;

static REGISTRY: OnceLock<AppIconRegistry> = OnceLock::new();

/// Warms up the `.desktop` & icon-theme index in a background OS thread at startup.
pub fn warmup_async() {
    std::thread::Builder::new()
        .name("coolview-icon-index".into())
        .spawn(|| {
            let _ = REGISTRY.get_or_init(AppIconRegistry::scan_system);
        })
        .ok();
}

/// Resolves a local `.png` / `.svg` / `.webp` icon path from a `.desktop` `Icon=` value.
///
/// Direct absolute file paths are checked immediately (without requiring a registry rescan)
/// so newly installed apps display their real logo right away.
pub fn resolve_icon_name(icon_name: &str) -> Option<PathBuf> {
    let trimmed = icon_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let direct = Path::new(trimmed);
    if direct.is_absolute() && direct.is_file() {
        return Some(direct.to_path_buf());
    }
    let registry = REGISTRY.get()?;
    registry.resolve_icon_name(trimmed)
}

/// Resolves a local `.png` / `.svg` / `.webp` icon path for a process, if available.
///
/// Returns `None` immediately while the one-time background scan is still running so the
/// UI thread never blocks on disk I/O.
pub fn resolve_process_icon(
    display_name: &str,
    comm: &str,
    origin: &ProcessOrigin,
) -> Option<PathBuf> {
    let registry = REGISTRY.get()?;
    registry.resolve(display_name, comm, origin)
}

struct AppIconRegistry {
    /// Lowercase `.desktop` file stem or `StartupWMClass` -> `Icon=` value.
    by_app_id: HashMap<String, String>,
    /// Lowercase `Exec=` binary basename -> `Icon=` value.
    by_exec: HashMap<String, String>,
    /// Ordered list of icon theme directories to search (user theme first, then fallbacks).
    icon_roots: Vec<PathBuf>,
    /// Memoized `icon_name -> Option<PathBuf>` resolution cache.
    resolved_cache: RwLock<HashMap<String, Option<PathBuf>>>,
}

impl AppIconRegistry {
    fn scan_system() -> Self {
        let mut by_app_id = HashMap::new();
        let mut by_exec = HashMap::new();

        for dir in desktop_entry_dirs() {
            scan_desktop_dir(&dir, &mut by_app_id, &mut by_exec);
        }

        let icon_roots = collect_icon_theme_roots();
        Self {
            by_app_id,
            by_exec,
            icon_roots,
            resolved_cache: RwLock::new(HashMap::new()),
        }
    }

    fn resolve(&self, display_name: &str, comm: &str, origin: &ProcessOrigin) -> Option<PathBuf> {
        let mut candidates: Vec<String> = Vec::with_capacity(6);

        match origin {
            ProcessOrigin::DesktopApp { app_id } | ProcessOrigin::Flatpak { app_id } => {
                let lower = app_id.trim().to_ascii_lowercase();
                if !lower.is_empty() {
                    candidates.push(lower.clone());
                    if let Some(tail) = lower.rsplit('.').next()
                        && tail != lower
                        && !tail.is_empty()
                    {
                        candidates.push(tail.to_string());
                    }
                }
            }
            ProcessOrigin::Snap { snap_name } => {
                let lower = snap_name.trim().to_ascii_lowercase();
                if !lower.is_empty() {
                    candidates.push(lower);
                }
            }
            _ => {}
        }

        let norm_comm = normalize_exec_token(comm);
        if !norm_comm.is_empty() {
            candidates.push(norm_comm);
        }
        let norm_disp = normalize_exec_token(display_name);
        if !norm_disp.is_empty() && !candidates.contains(&norm_disp) {
            candidates.push(norm_disp);
        }

        // First try mapped `Icon=` names from `.desktop` files.
        for key in &candidates {
            if let Some(icon_name) = self.by_app_id.get(key).or_else(|| self.by_exec.get(key))
                && let Some(path) = self.resolve_icon_name(icon_name)
            {
                return Some(path);
            }
        }

        // Fallback: try candidate key directly as an icon theme name (e.g. `firefox`, `code`).
        for key in &candidates {
            if let Some(path) = self.resolve_icon_name(key) {
                return Some(path);
            }
        }

        None
    }

    fn resolve_icon_name(&self, icon_name: &str) -> Option<PathBuf> {
        let key = icon_name.trim();
        if key.is_empty() {
            return None;
        }

        if let Ok(cache) = self.resolved_cache.read()
            && let Some(cached) = cache.get(key)
        {
            return cached.clone();
        }

        let found = find_icon_file(key, &self.icon_roots);
        if let Ok(mut cache) = self.resolved_cache.write() {
            cache.insert(key.to_string(), found.clone());
        }
        found
    }
}

fn desktop_entry_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(data_home) = dirs::data_dir() {
        dirs.push(data_home.join("applications"));
        dirs.push(data_home.join("flatpak/exports/share/applications"));
    }
    dirs.push(PathBuf::from("/usr/local/share/applications"));
    dirs.push(PathBuf::from("/usr/share/applications"));
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
    dirs.push(PathBuf::from("/var/lib/snapd/desktop/applications"));
    dirs
}

fn scan_desktop_dir(
    dir: &Path,
    by_app_id: &mut HashMap<String, String>,
    by_exec: &mut HashMap<String, String>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        let Some(parsed) = parse_desktop_icon_entry(&content) else {
            continue;
        };
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            let lower_stem = stem.to_ascii_lowercase();
            by_app_id
                .entry(lower_stem.clone())
                .or_insert_with(|| parsed.icon.clone());
            if let Some(tail) = lower_stem.rsplit('.').next()
                && tail != lower_stem
                && !tail.is_empty()
            {
                by_app_id
                    .entry(tail.to_string())
                    .or_insert_with(|| parsed.icon.clone());
            }
        }
        if let Some(wm_class) = parsed.startup_wm_class {
            by_app_id
                .entry(wm_class.to_ascii_lowercase())
                .or_insert_with(|| parsed.icon.clone());
        }
        if let Some(exec_bin) = parsed.exec_bin {
            by_exec
                .entry(exec_bin)
                .or_insert_with(|| parsed.icon.clone());
        }
    }
}

struct ParsedDesktopIcon {
    icon: String,
    exec_bin: Option<String>,
    startup_wm_class: Option<String>,
}

fn parse_desktop_icon_entry(content: &str) -> Option<ParsedDesktopIcon> {
    let mut in_main = false;
    let mut icon: Option<String> = None;
    let mut exec_bin: Option<String> = None;
    let mut startup_wm_class: Option<String> = None;

    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_main = line == "[Desktop Entry]";
            continue;
        }
        if !in_main {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if val.is_empty() {
            continue;
        }
        match key {
            "Icon" => icon = Some(val.to_string()),
            "Exec" => exec_bin = extract_exec_basename(val),
            "StartupWMClass" => startup_wm_class = Some(val.to_string()),
            _ => {}
        }
    }

    Some(ParsedDesktopIcon {
        icon: icon?,
        exec_bin,
        startup_wm_class,
    })
}

fn extract_exec_basename(exec_line: &str) -> Option<String> {
    for token in exec_line.split_whitespace() {
        let clean = token.trim_matches('"').trim_matches('\'');
        if clean.is_empty() || clean.contains('=') {
            continue;
        }
        // Skip wrapper commands like `env` or `flatpak run ...`.
        if matches!(clean, "env" | "/usr/bin/env" | "sh" | "bash") {
            continue;
        }
        let base = Path::new(clean)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(clean);
        let norm = normalize_exec_token(base);
        if !norm.is_empty() {
            return Some(norm);
        }
    }
    None
}

fn normalize_exec_token(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    let stripped = lower
        .strip_suffix("-bin")
        .or_else(|| lower.strip_suffix(".bin"))
        .or_else(|| lower.strip_suffix("-wrapped"))
        .or_else(|| lower.strip_suffix(".exe"))
        .unwrap_or(&lower);
    stripped.trim().to_string()
}

fn detect_preferred_icon_themes() -> Vec<String> {
    let mut themes = Vec::new();
    if let Some(cfg) = dirs::config_dir() {
        // GTK 3 / GTK 4 settings.ini
        for rel in ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"] {
            if let Ok(content) = fs::read_to_string(cfg.join(rel)) {
                for line in content.lines() {
                    if let Some((k, v)) = line.split_once('=')
                        && k.trim() == "gtk-icon-theme-name"
                    {
                        let t = v.trim().to_string();
                        if !t.is_empty() && !themes.contains(&t) {
                            themes.push(t);
                        }
                    }
                }
            }
        }
        // KDE Plasma kdeglobals
        if let Ok(content) = fs::read_to_string(cfg.join("kdeglobals")) {
            let mut in_icons = false;
            for line in content.lines() {
                let line = line.trim();
                if line.starts_with('[') && line.ends_with(']') {
                    in_icons = line == "[Icons]";
                    continue;
                }
                if in_icons
                    && let Some((k, v)) = line.split_once('=')
                    && k.trim() == "Theme"
                {
                    let t = v.trim().to_string();
                    if !t.is_empty() && !themes.contains(&t) {
                        themes.push(t);
                    }
                }
            }
        }
    }

    for fallback in [
        "Papirus-Dark",
        "Papirus",
        "breeze-dark",
        "breeze",
        "Adwaita",
        "hicolor",
    ] {
        if !themes.iter().any(|t| t == fallback) {
            themes.push(fallback.to_string());
        }
    }
    themes
}

fn collect_icon_theme_roots() -> Vec<PathBuf> {
    let themes = detect_preferred_icon_themes();
    let mut base_dirs = Vec::new();
    if let Some(data_home) = dirs::data_dir() {
        base_dirs.push(data_home.join("icons"));
        base_dirs.push(data_home.join("flatpak/exports/share/icons"));
    }
    if let Some(home) = dirs::home_dir() {
        base_dirs.push(home.join(".icons"));
    }
    base_dirs.push(PathBuf::from("/usr/local/share/icons"));
    base_dirs.push(PathBuf::from("/usr/share/icons"));
    base_dirs.push(PathBuf::from("/var/lib/flatpak/exports/share/icons"));

    let mut roots = Vec::new();
    for theme in &themes {
        for base in &base_dirs {
            let candidate = base.join(theme);
            if candidate.is_dir() {
                roots.push(candidate);
            }
        }
    }
    let pixmaps = PathBuf::from("/usr/share/pixmaps");
    if pixmaps.is_dir() {
        roots.push(pixmaps);
    }
    roots
}

fn is_supported_icon_ext(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "svg" | "webp")
    )
}

fn find_icon_file(icon_name: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let direct = Path::new(icon_name);
    if direct.is_absolute() && direct.is_file() && is_supported_icon_ext(direct) {
        return Some(direct.to_path_buf());
    }

    const SIZES: &[&str] = &[
        "48x48/apps",
        "64x64/apps",
        "32x32/apps",
        "128x128/apps",
        "256x256/apps",
        "scalable/apps",
        "apps/48",
        "apps/64",
        "apps/32",
        "apps/scalable",
    ];
    const EXTS: &[&str] = &["png", "svg", "webp"];

    for root in roots {
        if root.ends_with("pixmaps") {
            for ext in EXTS {
                let p = root.join(format!("{icon_name}.{ext}"));
                if p.is_file() {
                    return Some(p);
                }
            }
            continue;
        }
        for sub in SIZES {
            let dir = root.join(sub);
            if !dir.is_dir() {
                continue;
            }
            for ext in EXTS {
                let p = dir.join(format!("{icon_name}.{ext}"));
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_desktop_icon_and_exec_basename() {
        let desktop = "\
[Desktop Entry]
Name=Firefox
Exec=/usr/lib/firefox/firefox-bin %u
Icon=firefox
StartupWMClass=firefox
";
        let parsed = parse_desktop_icon_entry(desktop).expect("parsed");
        assert_eq!(parsed.icon, "firefox");
        assert_eq!(parsed.exec_bin.as_deref(), Some("firefox"));
        assert_eq!(parsed.startup_wm_class.as_deref(), Some("firefox"));
    }

    #[test]
    fn normalizes_exec_suffixes() {
        assert_eq!(normalize_exec_token("Code-bin"), "code");
        assert_eq!(normalize_exec_token("firefox-wrapped"), "firefox");
        assert_eq!(normalize_exec_token("Zed"), "zed");
    }
}
