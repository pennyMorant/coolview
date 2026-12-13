//! Linux desktop application discovery, residual data scanner, and safe uninstaller.

#[cfg(target_os = "linux")]
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

/// Packaging or installation origin of an installed desktop application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppSource {
    Apt,
    Dnf,
    Pacman,
    Flatpak,
    Snap,
    AppImage,
    LocalDesktop,
}

impl AppSource {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Apt => "APT (.deb)",
            Self::Dnf => "DNF (.rpm)",
            Self::Pacman => "Pacman",
            Self::Flatpak => "Flatpak",
            Self::Snap => "Snap",
            Self::AppImage => "AppImage",
            Self::LocalDesktop => "Local Desktop",
        }
    }
}

/// User-owned configuration, cache, or data path associated with an installed application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResidualPath {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub kind: String,
}

/// Metadata describing an installed desktop application discovered on the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledApp {
    pub id: String,
    pub name: String,
    pub package_name: String,
    pub version: String,
    pub source: AppSource,
    pub size_bytes: u64,
    pub exec_path: Option<String>,
    pub desktop_file: Option<PathBuf>,
    pub icon_name: Option<String>,
    pub is_protected: bool,
    pub residuals: Vec<ResidualPath>,
}

/// Outcome of an application uninstall request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallResult {
    pub app_name: String,
    pub success: bool,
    pub command_display: String,
    pub output: String,
    pub removed_residuals: usize,
    pub removed_residual_bytes: u64,
}

const PROTECTED_EXACT: &[&str] = &[
    "systemd",
    "glibc",
    "libc6",
    "linux",
    "bash",
    "dash",
    "sh",
    "coreutils",
    "sudo",
    "polkit",
    "polkitd",
    "apt",
    "dpkg",
    "dnf",
    "rpm",
    "pacman",
    "flatpak",
    "snapd",
    "gnome-shell",
    "gnome-session",
    "plasma-desktop",
    "kwin",
    "xorg",
    "xserver-xorg",
    "wayland",
    "dbus",
    "udev",
    "init",
    "grub",
    "openssh",
    "network-manager",
    "networkmanager",
    "coolview",
    "io.coolview.coolview",
    "core",
    "core20",
    "core22",
    "core24",
    "bare",
];

const PROTECTED_PREFIXES: &[&str] = &[
    "systemd-",
    "linux-image",
    "linux-headers",
    "linux-generic",
    "linux-firmware",
    "glibc-",
    "gnome-shell-",
    "plasma-desktop-",
    "xserver-xorg-",
    "xorg-",
    "grub-",
    "libsystemd",
];

/// Returns `true` if `package_name` corresponds to a protected core OS component or Coolview itself.
pub fn is_protected_package(package_name: &str) -> bool {
    let lower = package_name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if lower.starts_with("coolview-app-") || lower.starts_with("coolview-webapp-") {
        return false;
    }
    if PROTECTED_EXACT.contains(&lower.as_str()) {
        return true;
    }
    PROTECTED_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

/// Discover installed desktop applications on the current host (returns realistic mock apps on non-Linux).
pub fn scan_installed_apps() -> Vec<InstalledApp> {
    scan_installed_apps_with_mode(false)
}

/// Discover installed desktop applications, or return deterministic mock data when `force_mock` is true.
pub fn scan_installed_apps_with_mode(force_mock: bool) -> Vec<InstalledApp> {
    if force_mock {
        return mock_installed_apps();
    }

    #[cfg(target_os = "linux")]
    {
        scan_linux_installed_apps()
    }

    #[cfg(not(target_os = "linux"))]
    {
        mock_installed_apps()
    }
}

/// Safely scan user-owned residual directories (`~/.config`, `~/.cache`, `~/.local/share`, `~/.var/app`)
/// for `app` and compute bounded directory sizes.
pub fn scan_residual_paths(app: &InstalledApp) -> Vec<ResidualPath> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    scan_residual_paths_in_home(app, &home)
}

fn scan_residual_paths_in_home(app: &InstalledApp, home: &Path) -> Vec<ResidualPath> {
    let mut keys = Vec::new();
    let mut seen_keys = HashSet::new();

    for raw in [
        app.package_name.as_str(),
        app.id.as_str(),
        app.name.as_str(),
    ] {
        for candidate in derive_residual_keys(raw) {
            if seen_keys.insert(candidate.clone()) {
                keys.push(candidate);
            }
        }
    }

    let mut candidates: Vec<(PathBuf, &'static str)> = Vec::new();
    if app.source == AppSource::Flatpak && is_safe_single_segment(&app.package_name) {
        candidates.push((
            home.join(".var").join("app").join(&app.package_name),
            "flatpak-data",
        ));
    }

    let config_root = home.join(".config");
    let cache_root = home.join(".cache");
    let data_root = home.join(".local").join("share");

    for key in &keys {
        if !is_safe_single_segment(key) {
            continue;
        }
        candidates.push((config_root.join(key), "config"));
        candidates.push((cache_root.join(key), "cache"));
        candidates.push((data_root.join(key), "data"));
    }

    let mut found = Vec::new();
    let mut seen_paths = HashSet::new();

    for (path, kind) in candidates {
        if !path.exists() || !is_safe_residual_path(&path, home) {
            continue;
        }
        let dedup_key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen_paths.insert(dedup_key) {
            continue;
        }
        let size_bytes = bounded_path_size(&path, 6, 4096);
        found.push(ResidualPath {
            path,
            size_bytes,
            kind: kind.to_string(),
        });
    }

    found
}

fn derive_residual_keys(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let lower = trimmed.to_ascii_lowercase();
    out.push(lower.clone());

    let hyphenated = lower.replace(' ', "-");
    if hyphenated != lower {
        out.push(hyphenated);
    }

    let compact = lower.replace([' ', '_'], "");
    if compact != lower {
        out.push(compact);
    }

    // For reverse-DNS IDs like `org.mozilla.firefox`, also check the trailing segment (`firefox`).
    if let Some((_, tail)) = lower.rsplit_once('.')
        && tail.len() >= 3
    {
        out.push(tail.to_string());
    }

    out.retain(|k| k.len() >= 2 && is_safe_single_segment(k));
    out
}

fn is_safe_single_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && !segment.contains('/')
        && !segment.contains('\\')
        && !segment.contains('\0')
}

/// Verify that `candidate` is strictly inside `home` and never points at `home` itself or a top-level XDG root.
pub(crate) fn is_safe_residual_path(candidate: &Path, home: &Path) -> bool {
    if candidate
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return false;
    }

    let canonical_home = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    let resolved_candidate = if candidate.exists() {
        std::fs::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf())
    } else {
        candidate.to_path_buf()
    };

    if !resolved_candidate.starts_with(&canonical_home) || resolved_candidate == canonical_home {
        return false;
    }

    let forbidden_roots = [
        canonical_home.join(".config"),
        canonical_home.join(".cache"),
        canonical_home.join(".local"),
        canonical_home.join(".local").join("share"),
        canonical_home.join(".var"),
        canonical_home.join(".var").join("app"),
    ];

    !forbidden_roots.contains(&resolved_candidate)
}

fn bounded_path_size(path: &Path, max_depth: usize, max_entries: usize) -> u64 {
    let mut visited = 0usize;
    bounded_path_size_inner(path, max_depth, max_entries, &mut visited)
}

fn bounded_path_size_inner(
    path: &Path,
    depth_remaining: usize,
    max_entries: usize,
    visited: &mut usize,
) -> u64 {
    if *visited >= max_entries {
        return 0;
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    *visited += 1;

    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() || depth_remaining == 0 {
        return 0;
    }

    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        if *visited >= max_entries {
            break;
        }
        total = total.saturating_add(bounded_path_size_inner(
            &entry.path(),
            depth_remaining - 1,
            max_entries,
            visited,
        ));
    }
    total
}

/// Format the exact shell command that will be executed to uninstall `app`.
pub fn preview_uninstall_command(app: &InstalledApp, purge_config: bool) -> String {
    match app.source {
        AppSource::Flatpak => {
            if purge_config {
                format!("flatpak uninstall -y --delete-data {}", app.package_name)
            } else {
                format!("flatpak uninstall -y {}", app.package_name)
            }
        }
        AppSource::Apt => {
            if purge_config {
                format!("pkexec apt-get purge -y {}", app.package_name)
            } else {
                format!("pkexec apt-get remove -y {}", app.package_name)
            }
        }
        AppSource::Dnf => format!("pkexec dnf remove -y {}", app.package_name),
        AppSource::Pacman => format!("pkexec pacman -Rs --noconfirm {}", app.package_name),
        AppSource::Snap => format!("pkexec snap remove {}", app.package_name),
        AppSource::AppImage | AppSource::LocalDesktop => {
            let target = local_uninstall_targets(app)
                .into_iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(" ");
            if target.is_empty() {
                format!("gio trash {}", app.package_name)
            } else {
                format!("gio trash {target}")
            }
        }
    }
}

/// Uninstall `app` using its native package manager or trash utility, optionally removing user residuals.
pub fn uninstall_app(app: &InstalledApp, remove_residuals: bool) -> UninstallResult {
    let command_display = preview_uninstall_command(app, remove_residuals);

    if app.is_protected || is_protected_package(&app.package_name) || is_protected_package(&app.id)
    {
        return UninstallResult {
            app_name: app.name.clone(),
            success: false,
            command_display,
            output: format!(
                "Refused to uninstall protected system package '{}'.",
                app.package_name
            ),
            removed_residuals: 0,
            removed_residual_bytes: 0,
        };
    }

    let (success, mut output) = match app.source {
        AppSource::Flatpak => {
            let mut args = vec!["uninstall", "-y"];
            if remove_residuals {
                args.push("--delete-data");
            }
            args.push(&app.package_name);
            run_uninstall_command("flatpak", &args)
        }
        AppSource::Apt => {
            let subcmd = if remove_residuals { "purge" } else { "remove" };
            run_uninstall_command("pkexec", &["apt-get", subcmd, "-y", &app.package_name])
        }
        AppSource::Dnf => {
            run_uninstall_command("pkexec", &["dnf", "remove", "-y", &app.package_name])
        }
        AppSource::Pacman => run_uninstall_command(
            "pkexec",
            &["pacman", "-Rs", "--noconfirm", &app.package_name],
        ),
        AppSource::Snap => run_uninstall_command("pkexec", &["snap", "remove", &app.package_name]),
        AppSource::AppImage | AppSource::LocalDesktop => trash_local_app(app),
    };

    let mut removed_residuals = 0usize;
    let mut removed_residual_bytes = 0u64;
    if success
        && remove_residuals
        && let Some(home) = dirs::home_dir()
    {
        let (removed, freed_bytes, notes) = remove_safe_residuals(&app.residuals, &home);
        removed_residuals = removed;
        removed_residual_bytes = freed_bytes;
        if !notes.is_empty() {
            if !output.is_empty() {
                output.push('\n');
            }
            output.push_str(&notes);
        }
    }

    UninstallResult {
        app_name: app.name.clone(),
        success,
        command_display,
        output,
        removed_residuals,
        removed_residual_bytes,
    }
}

fn run_uninstall_command(program: &str, args: &[&str]) -> (bool, String) {
    match Command::new(program).args(args).output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let combined = match (stdout.is_empty(), stderr.is_empty()) {
                (true, true) => format!("{program} exited with {}", out.status),
                (false, true) => stdout,
                (true, false) => stderr,
                (false, false) => format!("{stdout}\n{stderr}"),
            };
            (out.status.success(), combined)
        }
        Err(err) => (false, format!("Failed to execute {program}: {err}")),
    }
}

fn local_uninstall_targets(app: &InstalledApp) -> Vec<PathBuf> {
    let mut targets = Vec::new();
    if app.source == AppSource::AppImage
        && let Some(ref exec) = app.exec_path
    {
        let exec_path = PathBuf::from(exec);
        if exec_path.is_absolute() {
            targets.push(exec_path);
        }
    }
    if let Some(ref desktop) = app.desktop_file {
        targets.push(desktop.clone());
    }
    targets
}

fn trash_local_app(app: &InstalledApp) -> (bool, String) {
    let targets = local_uninstall_targets(app);
    if targets.is_empty() {
        return (
            false,
            format!("No local files found to remove for '{}'.", app.name),
        );
    }

    let mut logs = Vec::new();
    let mut all_ok = true;

    for target in targets {
        if !target.exists() {
            continue;
        }
        let gio_attempt = Command::new("gio").arg("trash").arg(&target).output();
        match gio_attempt {
            Ok(out) if out.status.success() => {
                logs.push(format!("Moved {} to Trash via gio.", target.display()));
            }
            _ => match move_to_xdg_trash(&target) {
                Ok(dest) => {
                    logs.push(format!("Moved {} to {}.", target.display(), dest.display()));
                }
                Err(err) => {
                    all_ok = false;
                    logs.push(format!("Failed to trash {}: {err}", target.display()));
                }
            },
        }
    }

    if all_ok {
        remove_from_managed_apps_manifest(app);
        // Clean up user-local launcher icon if it lives under ~/.local/share/icons/hicolor or coolview/icons.
        if let Some(icon_str) = app.icon_name.as_deref() {
            let icon_path = Path::new(icon_str);
            if icon_path.is_file()
                && let Some(data_dir) = dirs::data_local_dir()
                    .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
            {
                let hicolor = data_dir.join("icons").join("hicolor");
                let cv_icons = data_dir.join("coolview").join("icons");
                if icon_path.starts_with(&hicolor) || icon_path.starts_with(&cv_icons) {
                    let _ = std::fs::remove_file(icon_path);
                }
            }
        }
    }

    (all_ok, logs.join("\n"))
}

fn managed_apps_manifest_path() -> Option<PathBuf> {
    dirs::data_local_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".local").join("share")))
        .map(|d| d.join("coolview").join("managed_apps.json"))
}

#[allow(dead_code)]
fn strip_coolview_desktop_prefix(stem: &str) -> String {
    stem.strip_prefix("coolview-app-")
        .or_else(|| stem.strip_prefix("coolview-webapp-"))
        .unwrap_or(stem)
        .to_string()
}

#[allow(dead_code)]
fn is_helper_desktop_stem(stem: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
    lower.ends_with("-url-handler") || lower.ends_with("-handler")
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize)]
struct ManagedManifestRecord {
    #[serde(default)]
    app_id: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    install_path: PathBuf,
    #[serde(default)]
    desktop_file: PathBuf,
}

#[allow(dead_code)]
fn load_managed_manifest_records() -> Vec<ManagedManifestRecord> {
    let Some(path) = managed_apps_manifest_path() else {
        return Vec::new();
    };
    load_managed_manifest_records_from(&path)
}

#[allow(dead_code)]
fn load_managed_manifest_records_from(path: &Path) -> Vec<ManagedManifestRecord> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<ManagedManifestRecord>>(&raw).unwrap_or_default()
}

#[allow(dead_code)]
fn lookup_managed_version(
    records: &[ManagedManifestRecord],
    desktop_path: &Path,
    exec_path: Option<&str>,
    stripped_pkg: &str,
) -> Option<String> {
    records
        .iter()
        .find(|rec| {
            rec.desktop_file == desktop_path
                || exec_path.is_some_and(|exec| rec.install_path == Path::new(exec))
                || (!rec.app_id.is_empty() && rec.app_id.eq_ignore_ascii_case(stripped_pkg))
        })
        .map(|rec| rec.version.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn remove_from_managed_apps_manifest(app: &InstalledApp) {
    let Some(path) = managed_apps_manifest_path() else {
        return;
    };
    remove_from_managed_apps_manifest_at(&path, app);
}

fn remove_from_managed_apps_manifest_at(manifest_path: &Path, app: &InstalledApp) {
    let Ok(raw) = std::fs::read_to_string(manifest_path) else {
        return;
    };
    let Ok(mut entries) = serde_json::from_str::<Vec<serde_json::Value>>(&raw) else {
        return;
    };

    let desktop_stem_stripped = app
        .desktop_file
        .as_deref()
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .map(strip_coolview_desktop_prefix);

    let before = entries.len();
    entries.retain(|entry| {
        let rec_desktop = entry
            .get("desktop_file")
            .and_then(|v| v.as_str())
            .map(Path::new);
        let rec_install = entry
            .get("install_path")
            .and_then(|v| v.as_str())
            .map(Path::new);
        let rec_app_id = entry.get("app_id").and_then(|v| v.as_str());

        let matches_desktop = app
            .desktop_file
            .as_deref()
            .zip(rec_desktop)
            .is_some_and(|(a, b)| a == b);
        let matches_exec = app
            .exec_path
            .as_deref()
            .zip(rec_install)
            .is_some_and(|(a, b)| Path::new(a) == b);
        let matches_app_id = rec_app_id.is_some_and(|id| {
            !id.is_empty()
                && (id.eq_ignore_ascii_case(&app.package_name)
                    || desktop_stem_stripped
                        .as_deref()
                        .is_some_and(|s| id.eq_ignore_ascii_case(s)))
        });

        !(matches_desktop || matches_exec || matches_app_id)
    });

    if entries.len() != before
        && let Ok(updated) = serde_json::to_string_pretty(&entries)
    {
        let _ = std::fs::write(manifest_path, updated);
    }
}

fn move_to_xdg_trash(target: &Path) -> std::io::Result<PathBuf> {
    let home = dirs::home_dir().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "unable to resolve user home directory for Trash",
        )
    })?;
    let trash_files = home
        .join(".local")
        .join("share")
        .join("Trash")
        .join("files");
    std::fs::create_dir_all(&trash_files)?;

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("coolview-trashed-app");
    let mut dest = trash_files.join(file_name);
    if dest.exists() {
        dest = trash_files.join(format!("{file_name}.{}", std::process::id()));
    }

    if std::fs::rename(target, &dest).is_err() {
        std::fs::copy(target, &dest)?;
        std::fs::remove_file(target)?;
    }
    Ok(dest)
}

pub(crate) fn remove_safe_residuals(
    residuals: &[ResidualPath],
    home: &Path,
) -> (usize, u64, String) {
    let mut removed = 0usize;
    let mut removed_bytes = 0u64;
    let mut errors = Vec::new();

    for residual in residuals {
        if !is_safe_residual_path(&residual.path, home) {
            errors.push(format!(
                "Skipped unsafe residual path outside home: {}",
                residual.path.display()
            ));
            continue;
        }
        if !residual.path.exists() {
            continue;
        }
        let res = if residual.path.is_dir() {
            std::fs::remove_dir_all(&residual.path)
        } else {
            std::fs::remove_file(&residual.path)
        };
        match res {
            Ok(()) => {
                removed += 1;
                removed_bytes = removed_bytes.saturating_add(residual.size_bytes);
            }
            Err(err) => errors.push(format!(
                "Failed to remove residual {}: {err}",
                residual.path.display()
            )),
        }
    }

    (removed, removed_bytes, errors.join("\n"))
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
struct DesktopEntryInfo {
    desktop_path: PathBuf,
    desktop_stem: String,
    name: String,
    exec_raw: String,
    exec_bin: Option<String>,
    icon: Option<String>,
    flatpak_id: Option<String>,
    coolview_managed: bool,
}

#[allow(dead_code)]
fn parse_desktop_file(path: &Path) -> Option<DesktopEntryInfo> {
    let raw = std::fs::read_to_string(path).ok()?;
    let mut in_desktop_entry = false;
    let mut entry_type: Option<String> = None;
    let mut name: Option<String> = None;
    let mut exec_raw: Option<String> = None;
    let mut icon: Option<String> = None;
    let mut flatpak_id: Option<String> = None;
    let mut coolview_managed = false;
    let mut no_display = false;
    let mut hidden = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_desktop_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();

        match key {
            "Type" => entry_type = Some(val.to_string()),
            "Name" if name.is_none() => name = Some(val.to_string()),
            "Exec" => exec_raw = Some(val.to_string()),
            "Icon" => icon = Some(val.to_string()),
            "X-Flatpak" => flatpak_id = Some(val.to_string()),
            "X-Coolview-Managed" => coolview_managed = val.eq_ignore_ascii_case("true"),
            "NoDisplay" => no_display = val.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = val.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    if no_display || hidden {
        return None;
    }
    if let Some(ref t) = entry_type
        && t != "Application"
    {
        return None;
    }

    let name = name?.trim().to_string();
    let exec_raw = exec_raw.unwrap_or_default();
    let exec_bin = extract_exec_binary(&exec_raw);
    let desktop_stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();

    Some(DesktopEntryInfo {
        desktop_path: path.to_path_buf(),
        desktop_stem,
        name,
        exec_raw,
        exec_bin,
        icon,
        flatpak_id,
        coolview_managed,
    })
}

#[allow(dead_code)]
fn extract_exec_binary(exec_raw: &str) -> Option<String> {
    let trimmed = exec_raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Handle quoted first argument like `"/home/user/Apps/My App.AppImage" %U`.
    if let Some(rest) = trimmed.strip_prefix('"')
        && let Some((quoted, _)) = rest.split_once('"')
        && !quoted.is_empty()
    {
        return Some(quoted.to_string());
    }

    let mut tokens = trimmed.split_whitespace().peekable();
    // Skip leading `env` and `KEY=VAL` assignments.
    if tokens
        .peek()
        .is_some_and(|t| *t == "env" || t.ends_with("/env"))
    {
        tokens.next();
        while tokens.peek().is_some_and(|t| t.contains('=')) {
            tokens.next();
        }
    }

    tokens
        .next()
        .map(|t| t.trim_matches('"').trim_matches('\'').to_string())
        .filter(|s| !s.is_empty() && !s.starts_with('%'))
}

#[allow(dead_code)]
fn parse_human_size_bytes(raw: &str) -> u64 {
    let cleaned = raw.trim().replace('\u{a0}', " ");
    let mut parts = cleaned.split_whitespace();
    let Some(num_str) = parts.next() else {
        return 0;
    };
    let Ok(value) = num_str.replace(',', ".").parse::<f64>() else {
        return 0;
    };
    let unit = parts.next().unwrap_or("B").to_ascii_lowercase();
    let multiplier = match unit.as_str() {
        "b" | "bytes" => 1.0,
        "kb" | "kib" | "k" => 1024.0,
        "mb" | "mib" | "m" => 1024.0 * 1024.0,
        "gb" | "gib" | "g" => 1024.0 * 1024.0 * 1024.0,
        _ => 1.0,
    };
    (value.max(0.0) * multiplier) as u64
}

#[cfg(target_os = "linux")]
fn scan_linux_installed_apps() -> Vec<InstalledApp> {
    let mut desktop_dirs = vec![
        PathBuf::from("/usr/share/applications"),
        PathBuf::from("/usr/local/share/applications"),
        PathBuf::from("/var/lib/flatpak/exports/share/applications"),
        PathBuf::from("/var/lib/snapd/desktop/applications"),
    ];
    if let Some(home) = dirs::home_dir() {
        desktop_dirs.push(home.join(".local/share/applications"));
        desktop_dirs.push(home.join(".local/share/flatpak/exports/share/applications"));
    }

    let mut desktop_entries = Vec::new();
    for dir in desktop_dirs {
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("desktop")
                && let Some(parsed) = parse_desktop_file(&path)
            {
                desktop_entries.push(parsed);
            }
        }
    }

    let mut apps = Vec::new();
    let mut seen_keys: HashSet<(AppSource, String)> = HashSet::new();
    let mut claimed_desktops: HashSet<PathBuf> = HashSet::new();

    // 1. Flatpak apps
    let flatpak_desktops: HashMap<String, &DesktopEntryInfo> = desktop_entries
        .iter()
        .filter_map(|e| {
            let key = e.flatpak_id.clone().or_else(|| {
                e.desktop_path
                    .to_string_lossy()
                    .contains("flatpak")
                    .then(|| e.desktop_stem.clone())
            })?;
            Some((key, e))
        })
        .collect();

    for (app_id, name, version, size_bytes) in query_flatpak_apps() {
        let desktop = flatpak_desktops.get(&app_id).copied();
        if let Some(d) = desktop {
            claimed_desktops.insert(d.desktop_path.clone());
        }
        if !seen_keys.insert((AppSource::Flatpak, app_id.clone())) {
            continue;
        }
        let mut app = InstalledApp {
            id: format!("flatpak:{app_id}"),
            name: if name.is_empty() {
                desktop
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| app_id.clone())
            } else {
                name
            },
            package_name: app_id.clone(),
            version,
            source: AppSource::Flatpak,
            size_bytes,
            exec_path: desktop.and_then(|d| d.exec_bin.clone()),
            desktop_file: desktop.map(|d| d.desktop_path.clone()),
            icon_name: desktop.and_then(|d| d.icon.clone()),
            is_protected: is_protected_package(&app_id),
            residuals: Vec::new(),
        };
        app.residuals = scan_residual_paths(&app);
        apps.push(app);
    }

    // 2. Snap apps
    let snap_desktops: HashMap<String, &DesktopEntryInfo> = desktop_entries
        .iter()
        .filter(|e| {
            e.desktop_path
                .starts_with("/var/lib/snapd/desktop/applications")
        })
        .map(|e| {
            let snap_name = e
                .desktop_stem
                .split_once('_')
                .map(|(prefix, _)| prefix)
                .unwrap_or(&e.desktop_stem);
            (snap_name.to_string(), e)
        })
        .collect();

    for (snap_name, version) in query_snap_apps() {
        let desktop = snap_desktops.get(&snap_name).copied();
        // Only surface user-facing desktop snaps (or snaps with a desktop entry) to avoid cluttering with base snaps.
        if desktop.is_none() && is_protected_package(&snap_name) {
            continue;
        }
        if let Some(d) = desktop {
            claimed_desktops.insert(d.desktop_path.clone());
        }
        if !seen_keys.insert((AppSource::Snap, snap_name.clone())) {
            continue;
        }
        let mut app = InstalledApp {
            id: format!("snap:{snap_name}"),
            name: desktop
                .map(|d| d.name.clone())
                .unwrap_or_else(|| snap_name.clone()),
            package_name: snap_name.clone(),
            version,
            source: AppSource::Snap,
            size_bytes: 0,
            exec_path: desktop.and_then(|d| d.exec_bin.clone()),
            desktop_file: desktop.map(|d| d.desktop_path.clone()),
            icon_name: desktop.and_then(|d| d.icon.clone()),
            is_protected: is_protected_package(&snap_name),
            residuals: Vec::new(),
        };
        app.residuals = scan_residual_paths(&app);
        apps.push(app);
    }

    // 3. Local AppImages & system-packaged desktop apps
    let mut unclaimed_system_desktops = Vec::new();
    let user_apps_dir = dirs::home_dir().map(|h| h.join(".local/share/applications"));
    let managed_records = load_managed_manifest_records();

    for entry in &desktop_entries {
        if claimed_desktops.contains(&entry.desktop_path) {
            continue;
        }
        if entry
            .exec_bin
            .as_deref()
            .is_some_and(|bin| bin.to_ascii_lowercase().ends_with(".appimage"))
        {
            let exec_bin = entry.exec_bin.clone().unwrap_or_default();
            let size_bytes = std::fs::metadata(&exec_bin).map(|m| m.len()).unwrap_or(0);
            let pkg_key = strip_coolview_desktop_prefix(&entry.desktop_stem);
            let version = lookup_managed_version(
                &managed_records,
                &entry.desktop_path,
                Some(exec_bin.as_str()),
                &pkg_key,
            )
            .unwrap_or_else(|| "AppImage".to_string());
            if seen_keys.insert((AppSource::AppImage, pkg_key.clone())) {
                let mut app = InstalledApp {
                    id: format!("appimage:{pkg_key}"),
                    name: entry.name.clone(),
                    package_name: pkg_key.clone(),
                    version,
                    source: AppSource::AppImage,
                    size_bytes,
                    exec_path: Some(exec_bin),
                    desktop_file: Some(entry.desktop_path.clone()),
                    icon_name: entry.icon.clone(),
                    is_protected: !entry.coolview_managed
                        && (is_protected_package(&entry.desktop_stem)
                            || is_protected_package(&pkg_key)
                            || is_protected_package(&entry.name)),
                    residuals: Vec::new(),
                };
                app.residuals = scan_residual_paths(&app);
                apps.push(app);
            }
            continue;
        }

        if user_apps_dir
            .as_deref()
            .is_some_and(|dir| entry.desktop_path.starts_with(dir))
        {
            let pkg_key = strip_coolview_desktop_prefix(&entry.desktop_stem);
            let version = lookup_managed_version(
                &managed_records,
                &entry.desktop_path,
                entry.exec_bin.as_deref(),
                &pkg_key,
            )
            .unwrap_or_else(|| {
                if entry.desktop_stem.starts_with("coolview-webapp-") {
                    "WebApp".to_string()
                } else {
                    "Local".to_string()
                }
            });
            if seen_keys.insert((AppSource::LocalDesktop, pkg_key.clone())) {
                let mut app = InstalledApp {
                    id: format!("local:{pkg_key}"),
                    name: entry.name.clone(),
                    package_name: pkg_key.clone(),
                    version,
                    source: AppSource::LocalDesktop,
                    size_bytes: 0,
                    exec_path: entry.exec_bin.clone(),
                    desktop_file: Some(entry.desktop_path.clone()),
                    icon_name: entry.icon.clone(),
                    is_protected: !entry.coolview_managed
                        && (is_protected_package(&entry.desktop_stem)
                            || is_protected_package(&pkg_key)
                            || is_protected_package(&entry.name)),
                    residuals: Vec::new(),
                };
                app.residuals = scan_residual_paths(&app);
                apps.push(app);
            }
            continue;
        }

        unclaimed_system_desktops.push(entry);
    }

    // 4. Batch-resolve system desktop files via dpkg / rpm / pacman
    if !unclaimed_system_desktops.is_empty() {
        unclaimed_system_desktops.sort_by(|a, b| {
            is_helper_desktop_stem(&a.desktop_stem)
                .cmp(&is_helper_desktop_stem(&b.desktop_stem))
                .then_with(|| a.desktop_stem.len().cmp(&b.desktop_stem.len()))
                .then_with(|| a.desktop_stem.cmp(&b.desktop_stem))
        });
        let system_apps = resolve_system_desktop_packages(&unclaimed_system_desktops);
        for mut app in system_apps {
            if seen_keys.insert((app.source, app.package_name.clone())) {
                app.residuals = scan_residual_paths(&app);
                apps.push(app);
            }
        }
    }

    apps.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.package_name.cmp(&b.package_name))
    });

    apps
}

#[cfg(target_os = "linux")]
fn query_flatpak_apps() -> Vec<(String, String, String, u64)> {
    let Ok(out) = Command::new("flatpak")
        .args(["list", "--app", "--columns=application,name,version,size"])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut results = Vec::new();
    for line in stdout.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.is_empty() {
            continue;
        }
        let app_id = cols[0].trim();
        if app_id.is_empty() {
            continue;
        }
        let name = cols.get(1).map(|s| s.trim()).unwrap_or("").to_string();
        let version = cols
            .get(2)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("—")
            .to_string();
        let size_bytes = cols.get(3).map(|s| parse_human_size_bytes(s)).unwrap_or(0);
        results.push((app_id.to_string(), name, version, size_bytes));
    }
    results
}

#[cfg(target_os = "linux")]
fn query_snap_apps() -> Vec<(String, String)> {
    let Ok(out) = Command::new("snap").arg("list").output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut results = Vec::new();
    for line in stdout.lines().skip(1) {
        let mut cols = line.split_whitespace();
        let Some(name) = cols.next() else {
            continue;
        };
        let version = cols.next().unwrap_or("—").to_string();
        results.push((name.to_string(), version));
    }
    results
}

#[cfg(target_os = "linux")]
fn resolve_system_desktop_packages(entries: &[&DesktopEntryInfo]) -> Vec<InstalledApp> {
    if Path::new("/usr/bin/dpkg").is_file() {
        return resolve_via_dpkg(entries);
    }
    if Path::new("/usr/bin/rpm").is_file() || Path::new("/bin/rpm").is_file() {
        return resolve_via_rpm(entries);
    }
    if Path::new("/usr/bin/pacman").is_file() {
        return resolve_via_pacman(entries);
    }
    Vec::new()
}

#[cfg(target_os = "linux")]
fn resolve_via_dpkg(entries: &[&DesktopEntryInfo]) -> Vec<InstalledApp> {
    let mut path_to_pkg: HashMap<PathBuf, String> = HashMap::new();
    for chunk in entries.chunks(64) {
        let mut cmd = Command::new("dpkg");
        cmd.arg("-S");
        for e in chunk {
            cmd.arg(&e.desktop_path);
        }
        let Ok(out) = cmd.output() else {
            continue;
        };
        let stdout = String::from_utf8_lossy(&out.stdout);
        for line in stdout.lines() {
            if let Some((pkg_part, path_part)) = line.split_once(": ") {
                let pkg = pkg_part
                    .split(',')
                    .next()
                    .unwrap_or(pkg_part)
                    .split(':')
                    .next()
                    .unwrap_or(pkg_part)
                    .trim();
                if !pkg.is_empty() {
                    path_to_pkg.insert(PathBuf::from(path_part.trim()), pkg.to_string());
                }
            }
        }
    }

    let unique_pkgs: Vec<String> = {
        let set: HashSet<&String> = path_to_pkg.values().collect();
        set.into_iter().cloned().collect()
    };

    let mut pkg_meta: HashMap<String, (String, u64)> = HashMap::new();
    for chunk in unique_pkgs.chunks(64) {
        let mut cmd = Command::new("dpkg-query");
        cmd.args(["-W", "-f=${Package}\t${Version}\t${Installed-Size}\n"]);
        for pkg in chunk {
            cmd.arg(pkg);
        }
        if let Ok(out) = cmd.output() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            for line in stdout.lines() {
                let cols: Vec<&str> = line.split('\t').collect();
                if cols.len() >= 3 {
                    let pkg = cols[0].trim().to_string();
                    let ver = cols[1].trim().to_string();
                    let kib = cols[2].trim().parse::<u64>().unwrap_or(0);
                    pkg_meta.insert(pkg, (ver, kib.saturating_mul(1024)));
                }
            }
        }
    }

    let mut apps = Vec::new();
    for entry in entries {
        let Some(pkg) = path_to_pkg.get(&entry.desktop_path) else {
            continue;
        };
        let (version, size_bytes) = pkg_meta
            .get(pkg)
            .cloned()
            .unwrap_or_else(|| ("—".to_string(), 0));
        apps.push(InstalledApp {
            id: format!("apt:{pkg}"),
            name: entry.name.clone(),
            package_name: pkg.clone(),
            version,
            source: AppSource::Apt,
            size_bytes,
            exec_path: entry.exec_bin.clone(),
            desktop_file: Some(entry.desktop_path.clone()),
            icon_name: entry.icon.clone(),
            is_protected: is_protected_package(pkg),
            residuals: Vec::new(),
        });
    }
    apps
}

#[cfg(target_os = "linux")]
fn resolve_via_rpm(entries: &[&DesktopEntryInfo]) -> Vec<InstalledApp> {
    let mut apps = Vec::new();
    for entry in entries {
        let Ok(out) = Command::new("rpm")
            .args(["-qf", "--qf", "%{NAME}\t%{VERSION}-%{RELEASE}\t%{SIZE}\n"])
            .arg(&entry.desktop_path)
            .output()
        else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        let Some(first_line) = stdout.lines().next() else {
            continue;
        };
        let cols: Vec<&str> = first_line.split('\t').collect();
        if cols.len() < 3 {
            continue;
        }
        let pkg = cols[0].trim().to_string();
        let version = cols[1].trim().to_string();
        let size_bytes = cols[2].trim().parse::<u64>().unwrap_or(0);
        apps.push(InstalledApp {
            id: format!("dnf:{pkg}"),
            name: entry.name.clone(),
            package_name: pkg.clone(),
            version,
            source: AppSource::Dnf,
            size_bytes,
            exec_path: entry.exec_bin.clone(),
            desktop_file: Some(entry.desktop_path.clone()),
            icon_name: entry.icon.clone(),
            is_protected: is_protected_package(&pkg),
            residuals: Vec::new(),
        });
    }
    apps
}

#[cfg(target_os = "linux")]
fn resolve_via_pacman(entries: &[&DesktopEntryInfo]) -> Vec<InstalledApp> {
    let mut path_to_pkg: HashMap<PathBuf, (String, String)> = HashMap::new();
    for chunk in entries.chunks(64) {
        let mut cmd = Command::new("pacman");
        cmd.arg("-Qo");
        for e in chunk {
            cmd.arg(&e.desktop_path);
        }
        let Ok(out) = cmd.output() else {
            continue;
        };
        let stdout = String::from_utf8_lossy(&out.stdout);
        // Format: `/usr/share/applications/foo.desktop is owned by foo 1.2.3-1`
        for line in stdout.lines() {
            if let Some((path_part, rest)) = line.split_once(" is owned by ") {
                let mut parts = rest.split_whitespace();
                if let Some(pkg) = parts.next() {
                    let ver = parts.next().unwrap_or("—").to_string();
                    path_to_pkg.insert(PathBuf::from(path_part.trim()), (pkg.to_string(), ver));
                }
            }
        }
    }

    let mut apps = Vec::new();
    for entry in entries {
        let Some((pkg, version)) = path_to_pkg.get(&entry.desktop_path) else {
            continue;
        };
        apps.push(InstalledApp {
            id: format!("pacman:{pkg}"),
            name: entry.name.clone(),
            package_name: pkg.clone(),
            version: version.clone(),
            source: AppSource::Pacman,
            size_bytes: 0,
            exec_path: entry.exec_bin.clone(),
            desktop_file: Some(entry.desktop_path.clone()),
            icon_name: entry.icon.clone(),
            is_protected: is_protected_package(pkg),
            residuals: Vec::new(),
        });
    }
    apps
}

fn mock_installed_apps() -> Vec<InstalledApp> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/home/demo"));
    vec![
        InstalledApp {
            id: "apt:firefox".to_string(),
            name: "Firefox Web Browser".to_string(),
            package_name: "firefox".to_string(),
            version: "136.0.1-1".to_string(),
            source: AppSource::Apt,
            size_bytes: 268_435_456,
            exec_path: Some("/usr/bin/firefox".to_string()),
            desktop_file: Some(PathBuf::from("/usr/share/applications/firefox.desktop")),
            icon_name: Some("firefox".to_string()),
            is_protected: false,
            residuals: vec![
                ResidualPath {
                    path: home.join(".cache/mozilla"),
                    size_bytes: 184_549_376,
                    kind: "cache".to_string(),
                },
                ResidualPath {
                    path: home.join(".config/firefox"),
                    size_bytes: 12_582_912,
                    kind: "config".to_string(),
                },
            ],
        },
        InstalledApp {
            id: "flatpak:com.spotify.Client".to_string(),
            name: "Spotify".to_string(),
            package_name: "com.spotify.Client".to_string(),
            version: "1.2.56.502".to_string(),
            source: AppSource::Flatpak,
            size_bytes: 412_090_368,
            exec_path: Some("/usr/bin/flatpak".to_string()),
            desktop_file: Some(PathBuf::from(
                "/var/lib/flatpak/exports/share/applications/com.spotify.Client.desktop",
            )),
            icon_name: Some("com.spotify.Client".to_string()),
            is_protected: false,
            residuals: vec![ResidualPath {
                path: home.join(".var/app/com.spotify.Client"),
                size_bytes: 536_870_912,
                kind: "flatpak-data".to_string(),
            }],
        },
        InstalledApp {
            id: "snap:code".to_string(),
            name: "Visual Studio Code".to_string(),
            package_name: "code".to_string(),
            version: "1.98.2".to_string(),
            source: AppSource::Snap,
            size_bytes: 348_127_232,
            exec_path: Some("/snap/bin/code".to_string()),
            desktop_file: Some(PathBuf::from(
                "/var/lib/snapd/desktop/applications/code_code.desktop",
            )),
            icon_name: Some("vscode".to_string()),
            is_protected: false,
            residuals: vec![ResidualPath {
                path: home.join(".config/Code"),
                size_bytes: 94_371_840,
                kind: "config".to_string(),
            }],
        },
        InstalledApp {
            id: "appimage:obsidian".to_string(),
            name: "Obsidian".to_string(),
            package_name: "obsidian".to_string(),
            version: "1.8.4".to_string(),
            source: AppSource::AppImage,
            size_bytes: 118_489_088,
            exec_path: Some(
                home.join("Applications/Obsidian-1.8.4.AppImage")
                    .display()
                    .to_string(),
            ),
            desktop_file: Some(home.join(".local/share/applications/obsidian.desktop")),
            icon_name: Some("obsidian".to_string()),
            is_protected: false,
            residuals: vec![ResidualPath {
                path: home.join(".config/obsidian"),
                size_bytes: 42_991_616,
                kind: "config".to_string(),
            }],
        },
        InstalledApp {
            id: "apt:coolview".to_string(),
            name: "Coolview".to_string(),
            package_name: "coolview".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            source: AppSource::Apt,
            size_bytes: 18_874_368,
            exec_path: Some("/usr/bin/coolview".to_string()),
            desktop_file: Some(PathBuf::from("/usr/share/applications/coolview.desktop")),
            icon_name: Some("coolview".to_string()),
            is_protected: true,
            residuals: vec![ResidualPath {
                path: home.join(".config/coolview"),
                size_bytes: 65_536,
                kind: "config".to_string(),
            }],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_app(source: AppSource, pkg: &str, protected: bool) -> InstalledApp {
        InstalledApp {
            id: format!("{source:?}:{pkg}"),
            name: pkg.to_string(),
            package_name: pkg.to_string(),
            version: "1.0.0".to_string(),
            source,
            size_bytes: 1024,
            exec_path: Some("/home/user/Apps/Demo.AppImage".to_string()),
            desktop_file: Some(PathBuf::from(
                "/home/user/.local/share/applications/demo.desktop",
            )),
            icon_name: None,
            is_protected: protected,
            residuals: Vec::new(),
        }
    }

    #[test]
    fn protected_package_guard_blocks_core_os_and_coolview() {
        assert!(is_protected_package("systemd"));
        assert!(is_protected_package("systemd-resolved"));
        assert!(is_protected_package("glibc"));
        assert!(is_protected_package("linux-image-6.8.0-generic"));
        assert!(is_protected_package("apt"));
        assert!(is_protected_package("dpkg"));
        assert!(is_protected_package("gnome-shell"));
        assert!(is_protected_package("coolview"));
        assert!(is_protected_package("io.coolview.Coolview"));
        assert!(!is_protected_package("coolview-app-cherry-studio"));
        assert!(!is_protected_package("coolview-webapp-chatgpt"));
        assert!(!is_protected_package("firefox"));
        assert!(!is_protected_package("com.spotify.Client"));

        let protected = sample_app(AppSource::Apt, "systemd", false);
        let result = uninstall_app(&protected, true);
        assert!(!result.success);
        assert!(result.output.contains("Refused to uninstall protected"));
        assert_eq!(result.removed_residuals, 0);

        let flagged = sample_app(AppSource::Apt, "custom-critical", true);
        let result2 = uninstall_app(&flagged, false);
        assert!(!result2.success);
        assert!(result2.output.contains("Refused to uninstall protected"));
    }

    #[test]
    fn residual_path_safety_rejects_paths_outside_home_and_top_level_xdg_roots() {
        let fake_home =
            std::env::temp_dir().join(format!("coolview-apps-home-{}", std::process::id()));
        let app_cfg = fake_home.join(".config").join("demo-app");
        std::fs::create_dir_all(&app_cfg).expect("create demo app config");
        std::fs::write(app_cfg.join("prefs.toml"), b"theme = 'dark'").expect("write prefs");

        // Safe nested path inside ~/.config/demo-app
        assert!(is_safe_residual_path(&app_cfg, &fake_home));

        // Forbidden: home itself, top-level XDG roots, system paths, parent traversal
        assert!(!is_safe_residual_path(&fake_home, &fake_home));
        assert!(!is_safe_residual_path(
            &fake_home.join(".config"),
            &fake_home
        ));
        assert!(!is_safe_residual_path(
            &fake_home.join(".cache"),
            &fake_home
        ));
        assert!(!is_safe_residual_path(
            &fake_home.join(".local/share"),
            &fake_home
        ));
        assert!(!is_safe_residual_path(Path::new("/etc/passwd"), &fake_home));
        assert!(!is_safe_residual_path(
            &fake_home.join(".config/../.ssh"),
            &fake_home
        ));

        // Verify scanner finds the nested config dir and computes its byte size
        let app = sample_app(AppSource::Apt, "demo-app", false);
        let residuals = scan_residual_paths_in_home(&app, &fake_home);
        assert_eq!(residuals.len(), 1);
        assert_eq!(residuals[0].kind, "config");
        assert!(residuals[0].size_bytes >= 14);

        // Verify safe removal removes only the verified nested path
        let unsafe_list = vec![
            ResidualPath {
                path: PathBuf::from("/etc"),
                size_bytes: 0,
                kind: "system".to_string(),
            },
            residuals[0].clone(),
        ];
        let (removed, removed_bytes, notes) = remove_safe_residuals(&unsafe_list, &fake_home);
        assert_eq!(removed, 1);
        assert!(removed_bytes > 0);
        assert!(notes.contains("Skipped unsafe residual path"));
        assert!(!app_cfg.exists());

        let _ = std::fs::remove_dir_all(&fake_home);
    }

    #[test]
    fn command_preview_formats_all_package_sources() {
        let apt_app = sample_app(AppSource::Apt, "firefox", false);
        assert_eq!(
            preview_uninstall_command(&apt_app, false),
            "pkexec apt-get remove -y firefox"
        );
        assert_eq!(
            preview_uninstall_command(&apt_app, true),
            "pkexec apt-get purge -y firefox"
        );

        let flatpak_app = sample_app(AppSource::Flatpak, "com.spotify.Client", false);
        assert_eq!(
            preview_uninstall_command(&flatpak_app, false),
            "flatpak uninstall -y com.spotify.Client"
        );
        assert_eq!(
            preview_uninstall_command(&flatpak_app, true),
            "flatpak uninstall -y --delete-data com.spotify.Client"
        );

        let dnf_app = sample_app(AppSource::Dnf, "vlc", false);
        assert_eq!(
            preview_uninstall_command(&dnf_app, false),
            "pkexec dnf remove -y vlc"
        );

        let pacman_app = sample_app(AppSource::Pacman, "alacritty", false);
        assert_eq!(
            preview_uninstall_command(&pacman_app, false),
            "pkexec pacman -Rs --noconfirm alacritty"
        );

        let snap_app = sample_app(AppSource::Snap, "code", false);
        assert_eq!(
            preview_uninstall_command(&snap_app, false),
            "pkexec snap remove code"
        );

        let appimage_app = sample_app(AppSource::AppImage, "demo", false);
        assert_eq!(
            preview_uninstall_command(&appimage_app, false),
            "gio trash /home/user/Apps/Demo.AppImage /home/user/.local/share/applications/demo.desktop"
        );
    }

    #[test]
    fn mock_apps_list_is_deterministic_and_non_empty() {
        let apps = scan_installed_apps_with_mode(true);
        assert!(!apps.is_empty());
        assert!(apps.iter().any(|a| a.source == AppSource::Flatpak));
        assert!(apps.iter().any(|a| a.source == AppSource::AppImage));
        assert!(
            apps.iter()
                .any(|a| a.is_protected && a.package_name == "coolview")
        );
    }

    #[test]
    fn coolview_managed_desktop_prefix_and_manifest_cleanup_work() {
        assert_eq!(
            strip_coolview_desktop_prefix("coolview-app-cherry-studio"),
            "cherry-studio"
        );
        assert_eq!(
            strip_coolview_desktop_prefix("coolview-webapp-chatgpt"),
            "chatgpt"
        );
        assert_eq!(strip_coolview_desktop_prefix("obsidian"), "obsidian");

        assert!(is_helper_desktop_stem("code-url-handler"));
        assert!(is_helper_desktop_stem("slack-handler"));
        assert!(!is_helper_desktop_stem("code"));

        let manifest_path = std::env::temp_dir().join(format!(
            "coolview-managed-manifest-test-{}.json",
            std::process::id()
        ));
        let json = r#"[
            {
                "app_id": "cherry-studio",
                "name": "Cherry Studio",
                "version": "v1.2.3",
                "github_repo": "CherryHQ/cherry-studio",
                "asset_name": "Cherry-Studio-1.2.3.AppImage",
                "install_path": "/home/user/.local/share/coolview/apps/cherry-studio/Cherry-Studio-1.2.3.AppImage",
                "desktop_file": "/home/user/.local/share/applications/coolview-app-cherry-studio.desktop",
                "installed_at_unix": 1700000000
            },
            {
                "app_id": "obsidian",
                "name": "Obsidian",
                "version": "v1.8.4",
                "github_repo": "obsidianmd/obsidian-releases",
                "asset_name": "Obsidian-1.8.4.AppImage",
                "install_path": "/home/user/.local/share/coolview/apps/obsidian/Obsidian-1.8.4.AppImage",
                "desktop_file": "/home/user/.local/share/applications/coolview-app-obsidian.desktop",
                "installed_at_unix": 1700000001
            }
        ]"#;
        std::fs::write(&manifest_path, json).expect("write manifest");

        let records = load_managed_manifest_records_from(&manifest_path);
        assert_eq!(
            lookup_managed_version(
                &records,
                Path::new(
                    "/home/user/.local/share/applications/coolview-app-cherry-studio.desktop"
                ),
                None,
                "cherry-studio"
            )
            .as_deref(),
            Some("v1.2.3")
        );

        let app = InstalledApp {
            id: "appimage:cherry-studio".to_string(),
            name: "Cherry Studio".to_string(),
            package_name: "cherry-studio".to_string(),
            version: "v1.2.3".to_string(),
            source: AppSource::AppImage,
            size_bytes: 100,
            exec_path: Some(
                "/home/user/.local/share/coolview/apps/cherry-studio/Cherry-Studio-1.2.3.AppImage"
                    .to_string(),
            ),
            desktop_file: Some(PathBuf::from(
                "/home/user/.local/share/applications/coolview-app-cherry-studio.desktop",
            )),
            icon_name: None,
            is_protected: false,
            residuals: Vec::new(),
        };
        remove_from_managed_apps_manifest_at(&manifest_path, &app);

        let remaining = load_managed_manifest_records_from(&manifest_path);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].app_id, "obsidian");

        let _ = std::fs::remove_file(&manifest_path);
    }
}
