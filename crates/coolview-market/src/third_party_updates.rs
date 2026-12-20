//! Third-Party & GitHub Software Tracking and Update Center (Phase 1 + Phase 2).
//!
//! Scans ONLY non-official third-party software across 3 tiers (zero official system-repo noise):
//! - Tier 1: Coolview-managed AppImages (`~/.local/share/coolview/managed_apps.json`)
//! - Tier 2: Auto-discovered local AppImages (`~/Applications`, `~/.local/bin`, `/opt`, `.desktop`),
//!   sideloaded `.deb` / `.rpm` / Arch foreign packages, and optional user toolchains (`cargo`, `~/.local/bin` CLIs)
//! - Tier 3: Manually tracked GitHub repositories (`~/.local/share/coolview/tracked_apps.json`)

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::catalog::curated_catalog;
use crate::distro::host_command;
use crate::installer::{
    CancelHandle, download_file_streaming, extract_appimage_icon, load_managed_apps,
    local_share_dir, refresh_desktop_icon_caches, run_command_streaming, sanitize_id,
    save_managed_apps, set_file_mode, temp_nonce, unix_timestamp_secs,
};
use crate::model::{GitHubRateLimit, HostCapabilities, InstallMethod, PkgManager};
use crate::providers::{
    GitHubReleaseDetails, cached_http_get, fetch_github_release_with_options,
    parse_github_repo_input,
};

// ---------------------------------------------------------------------------
// Public Data Models
// ---------------------------------------------------------------------------

/// Origin category for a tracked or discovered third-party software item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThirdPartySource {
    ManagedAppImage,
    LocalAppImage,
    SideloadedDeb,
    SideloadedRpm,
    ArchForeign,
    LocalCliBinary,
    CargoTool,
    ManualTracked,
    OfficialDirectory,
    VendorPackage,
}

impl ThirdPartySource {
    pub const fn badge(self, is_zh: bool) -> &'static str {
        match (self, is_zh) {
            (Self::ManagedAppImage, true) => "GitHub AppImage",
            (Self::ManagedAppImage, false) => "GitHub AppImage",
            (Self::LocalAppImage, true) => "本地 AppImage",
            (Self::LocalAppImage, false) => "Local AppImage",
            (Self::SideloadedDeb, true) => "侧载 DEB",
            (Self::SideloadedDeb, false) => "Sideloaded DEB",
            (Self::SideloadedRpm, true) => "侧载 RPM",
            (Self::SideloadedRpm, false) => "Sideloaded RPM",
            (Self::ArchForeign, true) => "外部包 (Arch)",
            (Self::ArchForeign, false) => "Foreign (Arch)",
            (Self::LocalCliBinary, true) => "CLI 二进制",
            (Self::LocalCliBinary, false) => "CLI Binary",
            (Self::CargoTool, true) => "Cargo",
            (Self::CargoTool, false) => "Cargo",
            (Self::ManualTracked, true) => "手动追踪",
            (Self::ManualTracked, false) => "Manual Tracked",
            (Self::OfficialDirectory, true) => "官方目录包",
            (Self::OfficialDirectory, false) => "Official Dir",
            (Self::VendorPackage, true) => "官方安装包",
            (Self::VendorPackage, false) => "Vendor Pkg",
        }
    }
}

/// Target installation kind for safe in-place updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackedTargetKind {
    AppImage,
    Binary,
    DebPackage,
    RpmPackage,
    Directory,
    CargoCrate,
}

/// Persisted manual or bound tracking entry (`~/.local/share/coolview/tracked_apps.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedAppRecord {
    pub id: String,
    pub name: String,
    pub github_repo: String,
    #[serde(default)]
    pub current_version: Option<String>,
    #[serde(default)]
    pub local_path: Option<PathBuf>,
    #[serde(default)]
    pub package_name: Option<String>,
    #[serde(default)]
    pub desktop_file: Option<PathBuf>,
    pub target_kind: TrackedTargetKind,
    #[serde(default)]
    pub preferred_format: Option<String>,
    #[serde(default)]
    pub ignored_version: Option<String>,
    #[serde(default)]
    pub include_prerelease: bool,
    #[serde(default)]
    pub asset_pattern: Option<String>,
    #[serde(default)]
    pub added_at_unix: u64,
}

/// Update check status for a third-party software item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum ThirdPartyUpdateStatus {
    UpdateAvailable,
    UpToDate,
    Unbound,
    NoCompatibleAsset,
    CheckFailed(String),
}

/// Unified representation of a tracked or discovered third-party software item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThirdPartySoftwareItem {
    pub id: String,
    pub name: String,
    pub source: ThirdPartySource,
    pub target_kind: TrackedTargetKind,
    pub github_repo: Option<String>,
    pub current_version: Option<String>,
    pub latest_version: Option<String>,
    pub local_path: Option<PathBuf>,
    pub package_name: Option<String>,
    pub desktop_file: Option<PathBuf>,
    pub status: ThirdPartyUpdateStatus,
    pub asset_name: Option<String>,
    pub asset_format: Option<String>,
    pub asset_size_bytes: Option<u64>,
    pub download_url: Option<String>,
    pub sha256_url: Option<String>,
    pub release_url: Option<String>,
    pub release_notes_summary: Option<String>,
    pub from_cache: bool,
    pub can_auto_update: bool,
    pub managed_app_id: Option<String>,
    pub tracked_id: Option<String>,
    #[serde(default)]
    pub has_rollback_backup: bool,
    #[serde(default)]
    pub ignored_version: Option<String>,
    #[serde(default)]
    pub include_prerelease: bool,
    #[serde(default)]
    pub asset_pattern: Option<String>,
    #[serde(default)]
    pub rule_id: Option<String>,
    #[serde(default)]
    pub provider_badge: Option<String>,
}

/// Full report returned by [`scan_and_check_third_party_updates`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ThirdPartyUpdateReport {
    pub items: Vec<ThirdPartySoftwareItem>,
    pub rate_limit: Option<GitHubRateLimit>,
    pub scanned_at_unix: u64,
    pub include_toolchains: bool,
}

impl ThirdPartyUpdateReport {
    pub fn tracked_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| !matches!(i.status, ThirdPartyUpdateStatus::Unbound))
            .count()
    }

    pub fn updatable_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| {
                matches!(
                    i.status,
                    ThirdPartyUpdateStatus::UpdateAvailable
                        | ThirdPartyUpdateStatus::NoCompatibleAsset
                )
            })
            .count()
    }

    pub fn auto_updatable_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.status == ThirdPartyUpdateStatus::UpdateAvailable && i.can_auto_update)
            .count()
    }

    pub fn unbound_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.status == ThirdPartyUpdateStatus::Unbound)
            .count()
    }

    pub fn up_to_date_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.status == ThirdPartyUpdateStatus::UpToDate)
            .count()
    }
}

// ---------------------------------------------------------------------------
// Semver parsing, comparison & formatting helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

/// Parses a version string like `v1.8.2`, `1.9.0-beta.1`, `release-2.0.1`,
/// or Debian package version `1:1.7.7-1ubuntu1` into [`SemVer`].
pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Strip Debian epoch prefix like `1:` or `2:`.
    let no_epoch = match trimmed.split_once(':') {
        Some((epoch, rest)) if !epoch.is_empty() && epoch.bytes().all(|b| b.is_ascii_digit()) => {
            rest
        }
        _ => trimmed,
    };

    // Find first digit sequence representing the version core.
    let start_idx = no_epoch.find(|c: char| c.is_ascii_digit())?;
    let candidate = &no_epoch[start_idx..];

    // Strip build metadata (`+...`) or whitespace suffix.
    let core_and_pre = candidate
        .split(['+', ' ', '\t'])
        .next()
        .unwrap_or(candidate);

    let (core_part, pre_part) = match core_and_pre.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (core_and_pre, None),
    };

    let nums: Vec<u64> = core_part
        .split('.')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;

    if nums.len() < 2 || nums.len() > 4 {
        return None;
    }

    // Ignore Debian/RPM packaging revisions (e.g. `-1`, `-1ubuntu1`, `-2.fc40`) as prerelease.
    let pre = pre_part.and_then(|p| {
        let lower = p.to_ascii_lowercase();
        let is_pkg_rev = lower.bytes().all(|b| b.is_ascii_digit())
            || lower.contains("ubuntu")
            || lower.contains("debian")
            || lower.contains("deb")
            || lower.contains(".fc")
            || lower.contains(".el");
        if is_pkg_rev || lower.is_empty() {
            None
        } else {
            Some(lower)
        }
    });

    Some(SemVer {
        major: nums[0],
        minor: nums[1],
        patch: nums.get(2).copied().unwrap_or(0),
        pre,
    })
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let mut a_parts = a.split(['.', '-']);
    let mut b_parts = b.split(['.', '-']);
    loop {
        match (a_parts.next(), b_parts.next()) {
            (Some(ap), Some(bp)) => {
                let ord = match (ap.parse::<u64>(), bp.parse::<u64>()) {
                    (Ok(an), Ok(bn)) => an.cmp(&bn),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => ap.cmp(bp),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(_), None) => return Ordering::Greater,
            (None, Some(_)) => return Ordering::Less,
            (None, None) => return Ordering::Equal,
        }
    }
}

pub fn compare_semver(a: &SemVer, b: &SemVer) -> Ordering {
    a.major
        .cmp(&b.major)
        .then_with(|| a.minor.cmp(&b.minor))
        .then_with(|| a.patch.cmp(&b.patch))
        .then_with(|| match (&a.pre, &b.pre) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater, // stable > prerelease
            (Some(_), None) => Ordering::Less,
            (Some(ap), Some(bp)) => compare_prerelease(ap, bp),
        })
}

/// Returns `true` when `latest` is strictly newer than `current`.
/// When `current` is `None` or unparseable `"official"`/`"unknown"`, returns `true`.
pub fn is_newer_version(current: Option<&str>, latest: &str) -> bool {
    let latest_trimmed = latest.trim();
    if latest_trimmed.is_empty() {
        return false;
    }
    let Some(cur_raw) = current.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    if matches!(
        cur_raw.to_ascii_lowercase().as_str(),
        "unknown" | "official" | "latest"
    ) {
        return true;
    }

    if let (Some(cur_v), Some(lat_v)) = (parse_semver(cur_raw), parse_semver(latest_trimmed)) {
        return compare_semver(&lat_v, &cur_v) == Ordering::Greater;
    }

    let norm_cur = cur_raw.trim_start_matches(['v', 'V']);
    let norm_lat = latest_trimmed.trim_start_matches(['v', 'V']);
    norm_cur != norm_lat
}

/// Extracts a version token (e.g. `1.7.7`, `2.0.1-beta.2`) from an AppImage or archive filename.
pub fn extract_version_from_filename(filename: &str) -> Option<String> {
    let stem = filename
        .strip_suffix(".AppImage")
        .or_else(|| filename.strip_suffix(".appimage"))
        .or_else(|| filename.strip_suffix(".tar.gz"))
        .or_else(|| filename.strip_suffix(".tar.xz"))
        .or_else(|| filename.strip_suffix(".deb"))
        .or_else(|| filename.strip_suffix(".rpm"))
        .unwrap_or(filename);

    for token in stem.split(['-', '_', ' ']) {
        let cleaned = token.trim_start_matches(['v', 'V']);
        if cleaned.is_empty() || !cleaned.as_bytes()[0].is_ascii_digit() {
            continue;
        }
        if !cleaned.contains('.') {
            continue;
        }
        if parse_semver(cleaned).is_some() {
            return Some(cleaned.to_string());
        }
    }
    None
}

/// Extracts a version string from `--version` stdout/stderr output.
pub fn extract_version_from_text(output: &str) -> Option<String> {
    for line in output.lines().take(3) {
        for word in line.split_whitespace() {
            let trimmed =
                word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '-');
            let cleaned = trimmed.trim_start_matches(['v', 'V']);
            if cleaned.contains('.')
                && cleaned.as_bytes().first().is_some_and(u8::is_ascii_digit)
                && parse_semver(cleaned).is_some()
            {
                return Some(cleaned.to_string());
            }
        }
    }
    None
}

/// Summarizes GitHub Release Markdown body into a compact 4-line preview.
pub fn summarize_release_notes(body: Option<&str>) -> Option<String> {
    let raw = body?.trim();
    if raw.is_empty() {
        return None;
    }
    let mut lines = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("<!--") || trimmed.starts_with("---") {
            continue;
        }
        let cleaned = trimmed.trim_start_matches('#').trim();
        if !cleaned.is_empty() {
            lines.push(cleaned);
            if lines.len() >= 4 {
                break;
            }
        }
    }
    if lines.is_empty() {
        return None;
    }
    let joined = lines.join("\n");
    if joined.chars().count() > 360 {
        let truncated: String = joined.chars().take(357).collect();
        Some(format!("{truncated}…"))
    } else {
        Some(joined)
    }
}

/// Formats byte sizes cleanly (`42 MB`, `9.4 MB`, `820 KB`).
pub fn format_size_human(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        let mb = b / MB;
        if mb >= 10.0 {
            format!("{mb:.0} MB")
        } else {
            format!("{mb:.1} MB")
        }
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

// ---------------------------------------------------------------------------
// Tier 3: Manual Tracking Manifest (~/.local/share/coolview/tracked_apps.json)
// ---------------------------------------------------------------------------

/// Path to `~/.local/share/coolview/tracked_apps.json`.
pub fn tracked_manifest_path() -> PathBuf {
    local_share_dir().join("coolview").join("tracked_apps.json")
}

pub fn load_tracked_apps() -> Vec<TrackedAppRecord> {
    load_tracked_apps_from(&tracked_manifest_path())
}

fn load_tracked_apps_from(path: &Path) -> Vec<TrackedAppRecord> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<TrackedAppRecord>>(&raw).unwrap_or_default()
}

pub fn save_tracked_apps(records: &[TrackedAppRecord]) -> Result<(), String> {
    save_tracked_apps_to(&tracked_manifest_path(), records)
}

fn save_tracked_apps_to(path: &Path, records: &[TrackedAppRecord]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(records)
        .map_err(|e| format!("Failed to serialize tracked_apps.json: {e}"))?;
    fs::write(path, json).map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

pub fn upsert_tracked_app(record: TrackedAppRecord) -> Result<(), String> {
    let mut records = load_tracked_apps();
    records.retain(|r| r.id != record.id);
    records.push(record);
    save_tracked_apps(&records)
}

pub fn remove_tracked_app(id: &str) -> Result<(), String> {
    let mut records = load_tracked_apps();
    records.retain(|r| r.id != id);
    save_tracked_apps(&records)
}

/// Expands a leading `~` or `~/` to the user's home directory.
pub(crate) fn expand_user_path(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(home) = dirs::home_dir() {
        if s == "~" {
            return home;
        }
        if let Some(rest) = s.strip_prefix("~/") {
            return home.join(rest);
        }
    }
    path
}

/// Extracts a safe single-component filename from an upstream release asset name,
/// stripping any directory traversal components.
pub(crate) fn safe_asset_filename(asset_name: &str) -> String {
    let base = Path::new(asset_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("update-asset")
        .trim();
    if base.is_empty() || base == "." || base == ".." || base.starts_with('-') {
        "update-asset".to_string()
    } else {
        base.to_string()
    }
}

/// Validates a crates.io package name before passing it to `cargo install`.
pub(crate) fn is_valid_crate_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Adds a manually tracked GitHub repository (Obtainium-style) to `tracked_apps.json`.
pub fn add_manual_tracked_repo(
    repo_input: &str,
    local_path: Option<PathBuf>,
    target_kind: Option<TrackedTargetKind>,
) -> Result<TrackedAppRecord, String> {
    add_manual_tracked_repo_with_options(repo_input, local_path, target_kind, false, None)
}

pub fn add_manual_tracked_repo_with_options(
    repo_input: &str,
    local_path: Option<PathBuf>,
    target_kind: Option<TrackedTargetKind>,
    include_prerelease: bool,
    asset_pattern: Option<String>,
) -> Result<TrackedAppRecord, String> {
    let (owner, repo) = parse_github_repo_input(repo_input).ok_or_else(|| {
        "Invalid GitHub repository. Use `owner/repo` or a GitHub URL.".to_string()
    })?;
    let slug = format!("{owner}/{repo}");
    let local_path = local_path.map(expand_user_path);

    let inferred_kind = target_kind.unwrap_or_else(|| {
        if let Some(ref p) = local_path {
            let lower = p.to_string_lossy().to_ascii_lowercase();
            if lower.ends_with(".appimage") {
                TrackedTargetKind::AppImage
            } else if p.is_dir() {
                TrackedTargetKind::Directory
            } else {
                TrackedTargetKind::Binary
            }
        } else {
            TrackedTargetKind::AppImage
        }
    });

    let current_version = local_path.as_ref().and_then(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .and_then(extract_version_from_filename)
    });

    let id = format!("tracked-{}-{}", sanitize_id(&owner), sanitize_id(&repo));
    let record = TrackedAppRecord {
        id,
        name: repo.clone(),
        github_repo: slug,
        current_version,
        local_path,
        package_name: None,
        desktop_file: None,
        target_kind: inferred_kind,
        preferred_format: match inferred_kind {
            TrackedTargetKind::AppImage => Some("AppImage".to_string()),
            TrackedTargetKind::DebPackage => Some("deb".to_string()),
            TrackedTargetKind::RpmPackage => Some("rpm".to_string()),
            _ => None,
        },
        added_at_unix: unix_timestamp_secs(),
        ignored_version: None,
        include_prerelease,
        asset_pattern: asset_pattern
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
    };
    upsert_tracked_app(record.clone())?;
    Ok(record)
}

/// Binds a GitHub `owner/repo` (or URL) to an auto-discovered unbound third-party item,
/// persisting it in `tracked_apps.json` so future scans check updates automatically.
pub fn bind_repo_to_item(
    item: &ThirdPartySoftwareItem,
    repo_input: &str,
) -> Result<TrackedAppRecord, String> {
    let (owner, repo) = parse_github_repo_input(repo_input).ok_or_else(|| {
        "Invalid GitHub repository. Use `owner/repo` or a GitHub URL.".to_string()
    })?;
    let slug = format!("{owner}/{repo}");
    let id = if let Some(ref tid) = item.tracked_id {
        tid.clone()
    } else {
        format!("bound-{}", sanitize_id(&item.id))
    };

    let preferred_format = match item.target_kind {
        TrackedTargetKind::AppImage => Some("AppImage".to_string()),
        TrackedTargetKind::DebPackage => Some("deb".to_string()),
        TrackedTargetKind::RpmPackage => Some("rpm".to_string()),
        _ => None,
    };

    let record = TrackedAppRecord {
        id,
        name: item.name.clone(),
        github_repo: slug,
        current_version: item.current_version.clone(),
        local_path: item.local_path.clone(),
        package_name: item.package_name.clone(),
        desktop_file: item.desktop_file.clone(),
        target_kind: item.target_kind,
        preferred_format,
        added_at_unix: unix_timestamp_secs(),
        ignored_version: None,
        include_prerelease: false,
        asset_pattern: None,
    };
    upsert_tracked_app(record.clone())?;
    Ok(record)
}

// ---------------------------------------------------------------------------
// Exclusion filter & Known GitHub Catalog / CLI Matcher
// ---------------------------------------------------------------------------

/// Strictly excludes official system libraries, fonts, kernels, drivers, and
/// Flatpak/Snap base runtimes so third-party scans remain zero-noise.
pub fn is_excluded_system_package(pkg_name: &str) -> bool {
    let lower = pkg_name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    const EXCLUDED_PREFIXES: &[&str] = &[
        "lib",
        "fonts-",
        "font-",
        "ttf-",
        "otf-",
        "noto-fonts",
        "linux-image",
        "linux-headers",
        "linux-modules",
        "linux-firmware",
        "linux-generic",
        "linux-tools",
        "kernel",
        "xserver-",
        "x11-",
        "xorg-",
        "gir1.2-",
        "python3-",
        "python-",
        "perl-",
        "ruby-",
        "php-",
        "node-",
        "gstreamer",
        "mesa",
        "vulkan-",
        "nvidia-",
        "amdgpu",
        "intel-media",
        "flatpak",
        "snapd",
        "xdg-desktop-portal",
        "systemd",
        "udev",
        "dbus",
        "gcc",
        "g++",
        "cpp",
        "clang",
        "llvm",
        "glibc",
        "libc6",
        "initramfs",
        "grub",
        "shim-",
        "ca-certificates",
        "locales",
        "tzdata",
        "language-pack",
        "hunspell-",
        "aspell-",
        "myspell-",
        "hyphen-",
        "mythes-",
        "gnome-",
        "kde-",
        "plasma-",
        "kf5-",
        "kf6-",
        "qt5-",
        "qt6-",
        "gtk-",
        "apt",
        "dpkg",
        "dnf",
        "rpm",
        "pacman",
        "zypper",
        "openssh-",
        "openssl",
        "ubuntu-",
        "debian-",
        "fedora-",
        "archlinux-",
        "base-",
        "coreutils",
        "util-linux",
        "iproute",
        "iptables",
        "nftables",
        "network-manager",
        "bluez",
        "pulseaudio",
        "pipewire",
        "wireplumber",
        "alsa-",
        "cups",
        "polkit",
        "sudo",
        "bash",
        "dash",
        "zsh",
        "fish",
        "curl",
        "wget",
        "git",
        "tar",
        "gzip",
        "xz-utils",
        "bzip2",
        "unzip",
        "zip",
    ];
    EXCLUDED_PREFIXES.iter().any(|p| lower.starts_with(p))
}

/// Well-known open-source GitHub CLI binaries commonly installed into `~/.local/bin`.
const KNOWN_GITHUB_CLIS: &[(&str, &str, &str)] = &[
    ("rg", "ripgrep", "BurntSushi/ripgrep"),
    ("fd", "fd", "sharkdp/fd"),
    ("bat", "bat", "sharkdp/bat"),
    ("eza", "eza", "eza-community/eza"),
    ("fzf", "fzf", "junegunn/fzf"),
    ("lazygit", "lazygit", "jesseduffield/lazygit"),
    ("nvim", "Neovim", "neovim/neovim"),
    ("neovim", "Neovim", "neovim/neovim"),
    ("zoxide", "zoxide", "ajeetdsouza/zoxide"),
    ("uv", "uv", "astral-sh/uv"),
    ("starship", "Starship", "starship/starship"),
    ("delta", "git-delta", "dandavison/delta"),
    ("dust", "dust", "bootandy/dust"),
    ("procs", "procs", "dalance/procs"),
    ("btm", "bottom", "ClementTsang/bottom"),
    ("hyperfine", "hyperfine", "sharkdp/hyperfine"),
    ("tokei", "tokei", "XAMPPRocky/tokei"),
    ("atuin", "Atuin", "atuinsh/atuin"),
    ("zellij", "Zellij", "zellij-org/zellij"),
    ("hx", "Helix", "helix-editor/helix"),
    ("helix", "Helix", "helix-editor/helix"),
    ("yazi", "Yazi", "sxyazi/yazi"),
    ("gh", "GitHub CLI", "cli/cli"),
    ("jq", "jq", "jqlang/jq"),
    ("yq", "yq", "mikefarah/yq"),
    ("just", "just", "casey/just"),
];

/// Common sideloaded desktop apps whose package names or AppImage names map directly to GitHub.
const KNOWN_DESKTOP_REPOS: &[(&str, &str, &str)] = &[
    ("obsidian", "Obsidian", "obsidianmd/obsidian-releases"),
    (
        "clash-verge",
        "Clash Verge Rev",
        "clash-verge-rev/clash-verge-rev",
    ),
    (
        "clash-verge-rev",
        "Clash Verge Rev",
        "clash-verge-rev/clash-verge-rev",
    ),
    ("cherry-studio", "Cherry Studio", "CherryHQ/cherry-studio"),
    ("cherrystudio", "Cherry Studio", "CherryHQ/cherry-studio"),
    ("localsend", "LocalSend", "localsend/localsend"),
    ("rustdesk", "RustDesk", "rustdesk/rustdesk"),
    ("logseq", "Logseq", "logseq/logseq"),
    ("bruno", "Bruno", "usebruno/bruno"),
    ("vesktop", "Vesktop", "Vencord/Vesktop"),
    ("nekoray", "NekoRay", "MatsuriDayo/nekoray"),
    ("v2rayn", "v2rayN", "2dust/v2rayN"),
    ("zen-browser", "Zen Browser", "zen-browser/desktop"),
    ("wezterm", "WezTerm", "wezterm/wezterm"),
    ("alacritty", "Alacritty", "alacritty/alacritty"),
    ("zed", "Zed", "zed-industries/zed"),
];

#[derive(Debug, Clone)]
struct CatalogMatch {
    display_name: String,
    github_repo: String,
}

fn normalize_match_key(raw: &str) -> String {
    raw.trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

fn build_catalog_repo_index() -> HashMap<String, CatalogMatch> {
    let mut map = HashMap::new();

    for app in curated_catalog() {
        let gh = app.methods.iter().find_map(|m| match m {
            InstallMethod::GitHubRelease { owner, repo, .. } => Some(format!("{owner}/{repo}")),
            _ => None,
        });
        let Some(github_repo) = gh else {
            continue;
        };
        let entry = CatalogMatch {
            display_name: app.name.clone(),
            github_repo,
        };
        map.insert(normalize_match_key(&app.id), entry.clone());
        map.insert(normalize_match_key(&app.name), entry.clone());
        if let Some(ref bin) = app.detect_bin {
            map.insert(normalize_match_key(bin), entry.clone());
        }
    }

    for &(key, display, repo) in KNOWN_DESKTOP_REPOS {
        map.entry(normalize_match_key(key))
            .or_insert_with(|| CatalogMatch {
                display_name: display.to_string(),
                github_repo: repo.to_string(),
            });
    }

    for &(bin, display, repo) in KNOWN_GITHUB_CLIS {
        map.entry(normalize_match_key(bin))
            .or_insert_with(|| CatalogMatch {
                display_name: display.to_string(),
                github_repo: repo.to_string(),
            });
    }

    map
}

fn match_candidate_to_repo(
    candidate_name: &str,
    index: &HashMap<String, CatalogMatch>,
) -> Option<CatalogMatch> {
    let lower = candidate_name.to_ascii_lowercase();
    let stripped = lower.strip_suffix(".appimage").unwrap_or(&lower);

    let full_key = normalize_match_key(stripped);
    if let Some(m) = index.get(&full_key) {
        return Some(m.clone());
    }

    let tokens: Vec<&str> = stripped
        .split(['-', '_', ' ', '.'])
        .take_while(|tok| {
            let t = tok.trim_start_matches('v');
            !(t.as_bytes().first().is_some_and(u8::is_ascii_digit)
                || matches!(
                    *tok,
                    "x86" | "x86_64" | "amd64" | "arm64" | "aarch64" | "linux" | "x64"
                ))
        })
        .collect();

    for len in (1..=tokens.len()).rev() {
        let joined = normalize_match_key(&tokens[..len].join(""));
        if !joined.is_empty()
            && let Some(m) = index.get(&joined)
        {
            return Some(m.clone());
        }
    }

    None
}

// ---------------------------------------------------------------------------
// Tier 2 Scanners: AppImages, Sideloaded DEB/RPM/Arch, Cargo & ~/.local/bin
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct DiscoveredCandidate {
    id: String,
    name: String,
    source: ThirdPartySource,
    target_kind: TrackedTargetKind,
    github_repo: Option<String>,
    preferred_format: Option<String>,
    current_version: Option<String>,
    local_path: Option<PathBuf>,
    package_name: Option<String>,
    desktop_file: Option<PathBuf>,
    managed_app_id: Option<String>,
    tracked_id: Option<String>,
    ignored_version: Option<String>,
    include_prerelease: bool,
    asset_pattern: Option<String>,
}

fn collect_appimages_in_dir(dir: &Path, max_depth: usize, out: &mut Vec<PathBuf>) {
    if max_depth == 0 || !dir.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if max_depth > 1 {
                collect_appimages_in_dir(&path, max_depth - 1, out);
            }
        } else if path.is_file() {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if name.to_ascii_lowercase().ends_with(".appimage") && !name.ends_with(".bak") {
                out.push(path);
            }
        }
    }
}

/// Parses `Exec=` from a `.desktop` file to find referenced `.AppImage` paths.
fn parse_desktop_appimage_exec(content: &str) -> Option<(Option<String>, PathBuf)> {
    let mut name: Option<String> = None;
    let mut exec_path: Option<PathBuf> = None;

    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix("Name=") {
            if name.is_none() && !val.trim().is_empty() {
                name = Some(val.trim().to_string());
            }
        } else if let Some(val) = trimmed.strip_prefix("Exec=") {
            let val = val.trim();
            let candidate = if let Some(rest) = val.strip_prefix('"') {
                rest.split('"').next().unwrap_or("")
            } else {
                val.split_whitespace().next().unwrap_or("")
            };
            if candidate.to_ascii_lowercase().ends_with(".appimage") {
                exec_path = Some(PathBuf::from(candidate));
            }
        }
    }

    exec_path.map(|p| (name, p))
}

fn scan_local_appimages(
    index: &HashMap<String, CatalogMatch>,
    known_paths: &HashSet<PathBuf>,
) -> Vec<DiscoveredCandidate> {
    let mut found_paths: Vec<(PathBuf, Option<PathBuf>, Option<String>)> = Vec::new();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();

    // 1. Scan ~/.local/share/applications/*.desktop for AppImage launchers first.
    let desktop_dir = local_share_dir().join("applications");
    if let Ok(entries) = fs::read_dir(&desktop_dir) {
        for entry in entries.flatten() {
            let desktop_path = entry.path();
            if desktop_path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            if let Ok(content) = fs::read_to_string(&desktop_path)
                && let Some((name_opt, appimage_path)) = parse_desktop_appimage_exec(&content)
                && appimage_path.is_file()
            {
                let canon = fs::canonicalize(&appimage_path).unwrap_or(appimage_path.clone());
                if !known_paths.contains(&canon) && seen_paths.insert(canon) {
                    found_paths.push((appimage_path, Some(desktop_path), name_opt));
                }
            }
        }
    }

    // 2. Scan ~/Applications (depth 2), ~/.local/bin (depth 1), and /opt (depth 2).
    let mut raw_paths = Vec::new();
    if let Some(home) = dirs::home_dir() {
        collect_appimages_in_dir(&home.join("Applications"), 2, &mut raw_paths);
        collect_appimages_in_dir(&home.join(".local").join("bin"), 1, &mut raw_paths);
    }
    collect_appimages_in_dir(Path::new("/opt"), 2, &mut raw_paths);

    for path in raw_paths {
        let canon = fs::canonicalize(&path).unwrap_or(path.clone());
        if !known_paths.contains(&canon) && seen_paths.insert(canon) {
            found_paths.push((path, None, None));
        }
    }

    found_paths
        .into_iter()
        .map(|(path, desktop_file, desktop_name)| {
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("AppImage");
            let current_version = extract_version_from_filename(file_name);
            let matched = match_candidate_to_repo(file_name, index).or_else(|| {
                desktop_name
                    .as_deref()
                    .and_then(|n| match_candidate_to_repo(n, index))
            });

            let display_name = matched
                .as_ref()
                .map(|m| m.display_name.clone())
                .or(desktop_name)
                .unwrap_or_else(|| {
                    file_name
                        .strip_suffix(".AppImage")
                        .or_else(|| file_name.strip_suffix(".appimage"))
                        .unwrap_or(file_name)
                        .to_string()
                });

            DiscoveredCandidate {
                id: format!("appimage-{}", sanitize_id(&path.to_string_lossy())),
                name: display_name,
                source: ThirdPartySource::LocalAppImage,
                target_kind: TrackedTargetKind::AppImage,
                github_repo: matched.as_ref().map(|m| m.github_repo.clone()),
                preferred_format: Some("AppImage".to_string()),
                current_version,
                local_path: Some(path),
                package_name: None,
                desktop_file,
                managed_app_id: None,
                tracked_id: None,
                ignored_version: None,
                include_prerelease: false,
                asset_pattern: None,
            }
        })
        .collect()
}

/// Parses `apt-cache policy <pkg1> <pkg2> ...` output and returns the set of
/// packages whose installed version has NO remote `http://` or `https://` source
/// (meaning it was sideloaded locally via `.deb`).
pub(crate) fn parse_apt_policy_sideloaded(policy_output: &str) -> HashSet<String> {
    let mut sideloaded = HashSet::new();
    let mut current_pkg: Option<String> = None;
    let mut in_installed_block = false;
    let mut has_installed_block = false;
    let mut installed_has_http = false;

    let flush = |pkg: &mut Option<String>,
                 has_inst: &mut bool,
                 has_http: &mut bool,
                 out: &mut HashSet<String>| {
        if let Some(p) = pkg.take()
            && *has_inst
            && !*has_http
        {
            out.insert(p);
        }
        *has_inst = false;
        *has_http = false;
    };

    for line in policy_output.lines() {
        if !line.starts_with(' ') && !line.starts_with('\t') && line.ends_with(':') {
            flush(
                &mut current_pkg,
                &mut has_installed_block,
                &mut installed_has_http,
                &mut sideloaded,
            );
            let pkg = line.trim_end_matches(':').trim();
            if !pkg.is_empty() {
                current_pkg = Some(pkg.to_string());
            }
            in_installed_block = false;
            continue;
        }

        let trimmed = line.trim();
        if trimmed.starts_with("***") {
            in_installed_block = true;
            has_installed_block = true;
            installed_has_http = false;
        } else if in_installed_block {
            if trimmed.starts_with("http://")
                || trimmed.starts_with("https://")
                || trimmed.contains(" http://")
                || trimmed.contains(" https://")
            {
                installed_has_http = true;
            } else if !trimmed.starts_with("100 ")
                && !trimmed.starts_with("500 ")
                && !trimmed.starts_with("990 ")
                && !trimmed.starts_with("1000 ")
                && !trimmed.contains("/var/lib/dpkg/status")
                && trimmed.chars().next().is_some_and(|c| c.is_ascii_digit())
                && !trimmed.contains(" /")
            {
                in_installed_block = false;
            }
        }
    }

    flush(
        &mut current_pkg,
        &mut has_installed_block,
        &mut installed_has_http,
        &mut sideloaded,
    );
    sideloaded
}

fn scan_sideloaded_deb_packages(index: &HashMap<String, CatalogMatch>) -> Vec<DiscoveredCandidate> {
    let manual_out = host_command("apt-mark")
        .arg("showmanual")
        .stdin(Stdio::null())
        .output();
    let Ok(manual_out) = manual_out else {
        return Vec::new();
    };
    if !manual_out.status.success() {
        return Vec::new();
    }

    let manual_pkgs: Vec<String> = String::from_utf8_lossy(&manual_out.stdout)
        .lines()
        .map(str::trim)
        .filter(|p| !p.is_empty() && !is_excluded_system_package(p))
        .map(ToString::to_string)
        .collect();

    if manual_pkgs.is_empty() {
        return Vec::new();
    }

    let dpkg_out = host_command("dpkg-query")
        .args(["-W", "-f=${Package}\t${Version}\t${Status}\n"])
        .stdin(Stdio::null())
        .output();
    let mut versions: HashMap<String, String> = HashMap::new();
    if let Ok(out) = dpkg_out
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let mut parts = line.split('\t');
            let Some(pkg) = parts.next() else { continue };
            let Some(ver) = parts.next() else { continue };
            let status = parts.next().unwrap_or("");
            if status.contains("install ok installed") {
                versions.insert(pkg.to_string(), ver.to_string());
            }
        }
    }

    let mut sideloaded = HashSet::new();
    for chunk in manual_pkgs.chunks(80) {
        let mut cmd = host_command("apt-cache");
        cmd.arg("policy");
        for pkg in chunk {
            cmd.arg(pkg);
        }
        if let Ok(out) = cmd.stdin(Stdio::null()).output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            sideloaded.extend(parse_apt_policy_sideloaded(&text));
        }
    }

    let mut candidates = Vec::new();
    for pkg in sideloaded {
        if is_excluded_system_package(&pkg) {
            continue;
        }
        let ver = versions.get(&pkg).cloned();
        let matched = match_candidate_to_repo(&pkg, index);
        let display_name = matched
            .as_ref()
            .map(|m| m.display_name.clone())
            .unwrap_or_else(|| pkg.clone());
        candidates.push(DiscoveredCandidate {
            id: format!("deb-{}", sanitize_id(&pkg)),
            name: display_name,
            source: ThirdPartySource::SideloadedDeb,
            target_kind: TrackedTargetKind::DebPackage,
            github_repo: matched.as_ref().map(|m| m.github_repo.clone()),
            preferred_format: Some("deb".to_string()),
            current_version: ver,
            local_path: None,
            package_name: Some(pkg),
            desktop_file: None,
            managed_app_id: None,
            tracked_id: None,
            ignored_version: None,
            include_prerelease: false,
            asset_pattern: None,
        });
    }
    candidates
}

/// Parses `pacman -Qm` output (`<pkg> <version>` per line).
pub(crate) fn parse_pacman_foreign_list(output: &str) -> Vec<(String, String)> {
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let pkg = parts.next()?;
            let ver = parts.next()?;
            if is_excluded_system_package(pkg) {
                return None;
            }
            Some((pkg.to_string(), ver.to_string()))
        })
        .collect()
}

fn scan_arch_foreign_packages(index: &HashMap<String, CatalogMatch>) -> Vec<DiscoveredCandidate> {
    let Ok(out) = host_command("pacman")
        .arg("-Qm")
        .stdin(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let text = String::from_utf8_lossy(&out.stdout);
    parse_pacman_foreign_list(&text)
        .into_iter()
        .map(|(pkg, ver)| {
            let matched = match_candidate_to_repo(&pkg, index);
            let display_name = matched
                .as_ref()
                .map(|m| m.display_name.clone())
                .unwrap_or_else(|| pkg.clone());
            DiscoveredCandidate {
                id: format!("arch-{}", sanitize_id(&pkg)),
                name: display_name,
                source: ThirdPartySource::ArchForeign,
                target_kind: TrackedTargetKind::Directory,
                github_repo: matched.as_ref().map(|m| m.github_repo.clone()),
                preferred_format: Some("AppImage".to_string()),
                current_version: Some(ver),
                local_path: None,
                package_name: Some(pkg),
                desktop_file: None,
                managed_app_id: None,
                tracked_id: None,
                ignored_version: None,
                include_prerelease: false,
                asset_pattern: None,
            }
        })
        .collect()
}

/// Parses `dnf repoquery --installed --qf '%{name}\t%{version}\t%{from_repo}\n'`
/// keeping only `@commandline` local RPM installs.
pub(crate) fn parse_dnf_commandline_rpms(output: &str) -> Vec<(String, String)> {
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let pkg = parts.next()?.trim();
            let ver = parts.next()?.trim();
            let repo = parts.next()?.trim();
            if repo != "@commandline" || is_excluded_system_package(pkg) {
                return None;
            }
            Some((pkg.to_string(), ver.to_string()))
        })
        .collect()
}

fn scan_sideloaded_rpm_packages(index: &HashMap<String, CatalogMatch>) -> Vec<DiscoveredCandidate> {
    let Ok(out) = host_command("dnf")
        .args([
            "repoquery",
            "--installed",
            "--qf",
            "%{name}\t%{version}\t%{from_repo}\n",
        ])
        .stdin(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let text = String::from_utf8_lossy(&out.stdout);
    parse_dnf_commandline_rpms(&text)
        .into_iter()
        .map(|(pkg, ver)| {
            let matched = match_candidate_to_repo(&pkg, index);
            let display_name = matched
                .as_ref()
                .map(|m| m.display_name.clone())
                .unwrap_or_else(|| pkg.clone());
            DiscoveredCandidate {
                id: format!("rpm-{}", sanitize_id(&pkg)),
                name: display_name,
                source: ThirdPartySource::SideloadedRpm,
                target_kind: TrackedTargetKind::RpmPackage,
                github_repo: matched.as_ref().map(|m| m.github_repo.clone()),
                preferred_format: Some("rpm".to_string()),
                current_version: Some(ver),
                local_path: None,
                package_name: Some(pkg),
                desktop_file: None,
                managed_app_id: None,
                tracked_id: None,
                ignored_version: None,
                include_prerelease: false,
                asset_pattern: None,
            }
        })
        .collect()
}

/// Parses `cargo install --list` output, returning `(crate_name, version)` for
/// crates.io-installed user tools (skipping local path installs like `(/path/to/repo)`).
pub(crate) fn parse_cargo_install_list(output: &str) -> Vec<(String, String)> {
    output
        .lines()
        .filter(|line| !line.starts_with(' ') && !line.starts_with('\t'))
        .filter_map(|line| {
            let trimmed = line.trim();
            if !trimmed.ends_with(':') || trimmed.contains(" (/") {
                return None;
            }
            let head = trimmed.trim_end_matches(':');
            let mut parts = head.split_whitespace();
            let crate_name = parts.next()?;
            let version = parts.next()?.trim_start_matches('v');
            if crate_name.is_empty() || version.is_empty() {
                return None;
            }
            Some((crate_name.to_string(), version.to_string()))
        })
        .collect()
}

fn scan_cargo_tools() -> Vec<DiscoveredCandidate> {
    let Ok(out) = host_command("cargo")
        .args(["install", "--list"])
        .stdin(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let text = String::from_utf8_lossy(&out.stdout);
    parse_cargo_install_list(&text)
        .into_iter()
        .map(|(crate_name, ver)| DiscoveredCandidate {
            id: format!("cargo-{}", sanitize_id(&crate_name)),
            name: crate_name.clone(),
            source: ThirdPartySource::CargoTool,
            target_kind: TrackedTargetKind::CargoCrate,
            github_repo: None,
            preferred_format: None,
            current_version: Some(ver),
            local_path: None,
            package_name: Some(crate_name),
            desktop_file: None,
            managed_app_id: None,
            tracked_id: None,
            ignored_version: None,
            include_prerelease: false,
            asset_pattern: None,
        })
        .collect()
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

fn probe_cli_version(bin_path: &Path) -> Option<String> {
    let out = host_command(&bin_path.to_string_lossy())
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    extract_version_from_text(&stdout).or_else(|| {
        let stderr = String::from_utf8_lossy(&out.stderr);
        extract_version_from_text(&stderr)
    })
}

fn scan_local_bin_clis(
    index: &HashMap<String, CatalogMatch>,
    known_paths: &HashSet<PathBuf>,
) -> Vec<DiscoveredCandidate> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let bin_dir = home.join(".local").join("bin");
    let Ok(entries) = fs::read_dir(&bin_dir) else {
        return Vec::new();
    };

    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_executable_file(&path) {
            continue;
        }
        let Some(file_name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        let lower = file_name.to_ascii_lowercase();
        if lower.ends_with(".appimage") || lower.ends_with(".bak") {
            continue;
        }
        let canon = fs::canonicalize(&path).unwrap_or(path.clone());
        if known_paths.contains(&canon) {
            continue;
        }

        let Some(matched) = match_candidate_to_repo(&file_name, index) else {
            continue;
        };

        let current_version = probe_cli_version(&path);
        candidates.push(DiscoveredCandidate {
            id: format!("cli-{}", sanitize_id(&file_name)),
            name: matched.display_name,
            source: ThirdPartySource::LocalCliBinary,
            target_kind: TrackedTargetKind::Binary,
            github_repo: Some(matched.github_repo),
            preferred_format: Some("tar.gz".to_string()),
            current_version,
            local_path: Some(path),
            package_name: Some(file_name),
            desktop_file: None,
            managed_app_id: None,
            tracked_id: None,
            ignored_version: None,
            include_prerelease: false,
            asset_pattern: None,
        });
    }
    candidates
}

// ---------------------------------------------------------------------------
// Crates.io Version Checker (for Cargo tools)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct CratesIoResponse {
    #[serde(rename = "crate")]
    krate: CratesIoCrate,
}

#[derive(Debug, Deserialize)]
struct CratesIoCrate {
    max_stable_version: Option<String>,
    max_version: Option<String>,
    repository: Option<String>,
}

fn check_crates_io_latest(
    crate_name: &str,
    force_refresh: bool,
) -> Result<(String, Option<String>, bool), String> {
    let cache_key = format!("crates_io:{}", crate_name.to_ascii_lowercase());
    let url = format!("https://crates.io/api/v1/crates/{crate_name}");
    let (body, from_cache) = cached_http_get(&cache_key, &url, force_refresh)?;
    let parsed: CratesIoResponse = serde_json::from_str(&body)
        .map_err(|e| format!("Failed to parse crates.io response for {crate_name}: {e}"))?;
    let latest = parsed
        .krate
        .max_stable_version
        .or(parsed.krate.max_version)
        .ok_or_else(|| format!("No version found on crates.io for {crate_name}"))?;
    Ok((latest, parsed.krate.repository, from_cache))
}

// ---------------------------------------------------------------------------
// Scan & Check Orchestrator
// ---------------------------------------------------------------------------

fn determine_can_auto_update(
    candidate: &DiscoveredCandidate,
    asset_format: Option<&str>,
    caps: &HostCapabilities,
) -> bool {
    if candidate.target_kind == TrackedTargetKind::CargoCrate {
        return true;
    }
    let Some(fmt) = asset_format else {
        return false;
    };
    match (candidate.target_kind, fmt) {
        (TrackedTargetKind::AppImage, "AppImage") => true,
        (TrackedTargetKind::DebPackage, "deb") => caps.pkg_manager == PkgManager::Apt,
        (TrackedTargetKind::RpmPackage, "rpm") => {
            matches!(caps.pkg_manager, PkgManager::Dnf | PkgManager::Zypper)
        }
        (TrackedTargetKind::Binary, "tar.gz" | "tar.xz" | "tar.zst" | "zip") => true,
        (TrackedTargetKind::Directory, "AppImage" | "tar.gz" | "tar.xz" | "tar.zst" | "zip") => {
            true
        }
        _ => false,
    }
}

fn append_rule_discovered_items(
    items: &mut Vec<ThirdPartySoftwareItem>,
    known_paths: &mut HashSet<PathBuf>,
    known_pkgs: &mut HashSet<String>,
    caps: &HostCapabilities,
) {
    let registry = coolview_rules::RuleRegistry::load_default();
    for rule in registry.all() {
        // GitHub Release and crates.io rules are already covered by the 3-tier scanner above.
        if matches!(
            rule.provider.kind,
            coolview_rules::ProviderKind::GitHubRelease | coolview_rules::ProviderKind::CratesIo
        ) {
            continue;
        }
        let Some(detected) = coolview_rules::probe_rule_local_install(rule) else {
            continue;
        };
        let canon = fs::canonicalize(&detected.install_path)
            .unwrap_or_else(|_| detected.install_path.clone());
        if known_paths.contains(&canon) {
            continue;
        }
        let pkg_hit = rule
            .detect
            .package_names
            .iter()
            .any(|p| known_pkgs.contains(&p.to_ascii_lowercase()));
        if pkg_hit {
            continue;
        }
        known_paths.insert(canon);
        for p in &rule.detect.package_names {
            known_pkgs.insert(p.to_ascii_lowercase());
        }

        let (source, target_kind) = match rule.target_kind {
            coolview_rules::RuleTargetKind::Directory => (
                ThirdPartySource::OfficialDirectory,
                TrackedTargetKind::Directory,
            ),
            coolview_rules::RuleTargetKind::AppImage => {
                (ThirdPartySource::VendorPackage, TrackedTargetKind::AppImage)
            }
            coolview_rules::RuleTargetKind::Binary => (
                ThirdPartySource::OfficialDirectory,
                TrackedTargetKind::Binary,
            ),
            coolview_rules::RuleTargetKind::Deb => (
                ThirdPartySource::VendorPackage,
                TrackedTargetKind::DebPackage,
            ),
            coolview_rules::RuleTargetKind::Rpm => (
                ThirdPartySource::VendorPackage,
                TrackedTargetKind::RpmPackage,
            ),
            coolview_rules::RuleTargetKind::Cargo => {
                (ThirdPartySource::CargoTool, TrackedTargetKind::CargoCrate)
            }
        };

        let provider_badge = Some(rule.provider.kind.badge(false).to_string());
        let current_ver = detected.detected_version.clone();
        let has_bak = has_rollback_backup(Some(&detected.install_path));
        let pkg_name = rule.detect.package_names.first().cloned();

        match crate::rule_providers::resolve_rule_update(rule, caps.arch) {
            Ok(resolved) => {
                let is_newer = if resolved.version.is_empty() {
                    false
                } else if let Some(ref cur) = current_ver {
                    coolview_rules::is_newer_version(cur, &resolved.version)
                } else {
                    !resolved.is_manual_only
                };

                let fmt = resolved.asset_format.as_deref();
                let can_auto = if resolved.is_manual_only || resolved.download_url.is_none() {
                    false
                } else {
                    match (target_kind, fmt) {
                        (TrackedTargetKind::AppImage, Some("AppImage")) => true,
                        (TrackedTargetKind::DebPackage, Some("deb")) => {
                            caps.pkg_manager == PkgManager::Apt
                        }
                        (TrackedTargetKind::RpmPackage, Some("rpm")) => {
                            matches!(caps.pkg_manager, PkgManager::Dnf | PkgManager::Zypper)
                        }
                        (
                            TrackedTargetKind::Binary | TrackedTargetKind::Directory,
                            Some("tar.gz" | "tar.xz" | "tar.zst" | "zip"),
                        ) => true,
                        _ => false,
                    }
                };

                let status = if resolved.is_manual_only {
                    ThirdPartyUpdateStatus::NoCompatibleAsset
                } else if is_newer {
                    ThirdPartyUpdateStatus::UpdateAvailable
                } else {
                    ThirdPartyUpdateStatus::UpToDate
                };

                items.push(ThirdPartySoftwareItem {
                    id: format!("rule-{}", sanitize_id(&rule.id)),
                    name: rule.name.clone(),
                    source,
                    target_kind,
                    github_repo: None,
                    current_version: current_ver,
                    latest_version: if resolved.version.is_empty() {
                        None
                    } else {
                        Some(resolved.version)
                    },
                    has_rollback_backup: has_bak,
                    local_path: Some(detected.install_path),
                    package_name: pkg_name,
                    desktop_file: None,
                    status,
                    asset_name: resolved.asset_name,
                    asset_format: resolved.asset_format,
                    asset_size_bytes: None,
                    download_url: resolved.download_url,
                    sha256_url: resolved.sha256,
                    release_url: resolved.release_url,
                    release_notes_summary: resolved.notes.or_else(|| rule.notes.clone()),
                    from_cache: false,
                    can_auto_update: can_auto,
                    managed_app_id: None,
                    tracked_id: None,
                    ignored_version: None,
                    include_prerelease: false,
                    asset_pattern: None,
                    rule_id: Some(rule.id.clone()),
                    provider_badge,
                });
            }
            Err(err) => {
                items.push(ThirdPartySoftwareItem {
                    id: format!("rule-{}", sanitize_id(&rule.id)),
                    name: rule.name.clone(),
                    source,
                    target_kind,
                    github_repo: None,
                    current_version: current_ver,
                    latest_version: None,
                    has_rollback_backup: has_bak,
                    local_path: Some(detected.install_path),
                    package_name: pkg_name,
                    desktop_file: None,
                    status: ThirdPartyUpdateStatus::CheckFailed(err),
                    asset_name: None,
                    asset_format: None,
                    asset_size_bytes: None,
                    download_url: None,
                    sha256_url: None,
                    release_url: rule.provider.resolved_url(),
                    release_notes_summary: rule.notes.clone(),
                    from_cache: false,
                    can_auto_update: false,
                    managed_app_id: None,
                    tracked_id: None,
                    ignored_version: None,
                    include_prerelease: false,
                    asset_pattern: None,
                    rule_id: Some(rule.id.clone()),
                    provider_badge,
                });
            }
        }
    }
}

/// Runs the full 3-tier third-party software scan (zero official system-repo noise)
/// and checks GitHub Releases (with 30-min TTL + ETag 304 caching) and crates.io
/// for available updates.
pub fn scan_and_check_third_party_updates(
    caps: &HostCapabilities,
    github_token: Option<&str>,
    include_toolchains: bool,
    force_refresh: bool,
) -> ThirdPartyUpdateReport {
    let index = build_catalog_repo_index();
    let mut candidates: Vec<DiscoveredCandidate> = Vec::new();
    let mut known_paths: HashSet<PathBuf> = HashSet::new();
    let mut known_repos: HashSet<String> = HashSet::new();
    let mut known_pkgs: HashSet<String> = HashSet::new();

    // --- Tier 1: Coolview-managed AppImages (managed_apps.json) ---
    for m in load_managed_apps() {
        let canon = fs::canonicalize(&m.install_path).unwrap_or(m.install_path.clone());
        known_paths.insert(canon);
        if let Some(ref repo) = m.github_repo {
            known_repos.insert(repo.to_ascii_lowercase());
        }
        candidates.push(DiscoveredCandidate {
            id: format!("managed-{}", sanitize_id(&m.app_id)),
            name: m.name,
            source: ThirdPartySource::ManagedAppImage,
            target_kind: TrackedTargetKind::AppImage,
            github_repo: m.github_repo,
            preferred_format: Some("AppImage".to_string()),
            current_version: Some(m.version),
            local_path: Some(m.install_path),
            package_name: None,
            desktop_file: Some(m.desktop_file),
            managed_app_id: Some(m.app_id),
            tracked_id: None,
            ignored_version: None,
            include_prerelease: false,
            asset_pattern: None,
        });
    }

    // --- Tier 3: Manually tracked / bound apps (tracked_apps.json) ---
    for t in load_tracked_apps() {
        if let Some(ref p) = t.local_path {
            let canon = fs::canonicalize(p).unwrap_or(p.clone());
            known_paths.insert(canon);
        }
        if let Some(ref pkg) = t.package_name {
            known_pkgs.insert(pkg.to_ascii_lowercase());
        }
        known_repos.insert(t.github_repo.to_ascii_lowercase());

        let source = match t.target_kind {
            TrackedTargetKind::DebPackage => ThirdPartySource::SideloadedDeb,
            TrackedTargetKind::RpmPackage => ThirdPartySource::SideloadedRpm,
            TrackedTargetKind::CargoCrate => ThirdPartySource::CargoTool,
            _ => ThirdPartySource::ManualTracked,
        };
        candidates.push(DiscoveredCandidate {
            id: t.id.clone(),
            name: t.name,
            source,
            target_kind: t.target_kind,
            github_repo: Some(t.github_repo),
            preferred_format: t.preferred_format,
            current_version: t.current_version,
            local_path: t.local_path,
            package_name: t.package_name,
            desktop_file: t.desktop_file,
            managed_app_id: None,
            tracked_id: Some(t.id),
            ignored_version: t.ignored_version,
            include_prerelease: t.include_prerelease,
            asset_pattern: t.asset_pattern,
        });
    }

    // --- Tier 2a: Auto-discovered local AppImages ---
    for c in scan_local_appimages(&index, &known_paths) {
        if let Some(ref p) = c.local_path {
            let canon = fs::canonicalize(p).unwrap_or(p.clone());
            known_paths.insert(canon);
        }
        candidates.push(c);
    }

    // --- Tier 2b: Non-official sideloaded .deb / .rpm / Arch foreign packages ---
    let pkg_candidates = match caps.pkg_manager {
        PkgManager::Apt => scan_sideloaded_deb_packages(&index),
        PkgManager::Pacman => scan_arch_foreign_packages(&index),
        PkgManager::Dnf | PkgManager::Zypper => scan_sideloaded_rpm_packages(&index),
        PkgManager::Unknown => Vec::new(),
    };
    for c in pkg_candidates {
        if let Some(ref pkg) = c.package_name
            && known_pkgs.contains(&pkg.to_ascii_lowercase())
        {
            continue;
        }
        if let Some(ref repo) = c.github_repo
            && known_repos.contains(&repo.to_ascii_lowercase())
        {
            continue;
        }
        candidates.push(c);
    }

    // --- Tier 2c: Optional user toolchains (cargo + ~/.local/bin CLIs) ---
    if include_toolchains {
        for c in scan_local_bin_clis(&index, &known_paths) {
            if let Some(ref repo) = c.github_repo
                && known_repos.contains(&repo.to_ascii_lowercase())
            {
                continue;
            }
            candidates.push(c);
        }
        for c in scan_cargo_tools() {
            candidates.push(c);
        }
    }

    // --- Check latest versions ---
    type GhMemoKey = (String, Option<String>, Option<String>, bool);
    let mut gh_memo: HashMap<GhMemoKey, Result<GitHubReleaseDetails, String>> = HashMap::new();

    // Bounded 4-worker parallel pre-fetch of all distinct GitHub repos to cut multi-app scan latency 3-4x.
    {
        type GhFetchJob = (String, String, Option<String>, Option<String>, bool);
        let mut unique_jobs: Vec<GhFetchJob> = Vec::new();
        let mut seen_keys: HashSet<GhMemoKey> = HashSet::new();
        for cand in &candidates {
            if cand.source == ThirdPartySource::CargoTool {
                continue;
            }
            if let Some((owner, repo)) = cand
                .github_repo
                .as_deref()
                .and_then(parse_github_repo_input)
            {
                let key: GhMemoKey = (
                    format!(
                        "{}/{}",
                        owner.to_ascii_lowercase(),
                        repo.to_ascii_lowercase()
                    ),
                    cand.preferred_format.clone(),
                    cand.asset_pattern.clone(),
                    cand.include_prerelease,
                );
                if seen_keys.insert(key) {
                    unique_jobs.push((
                        owner,
                        repo,
                        cand.preferred_format.clone(),
                        cand.asset_pattern.clone(),
                        cand.include_prerelease,
                    ));
                }
            }
        }

        if !unique_jobs.is_empty() {
            let worker_count = unique_jobs.len().min(4);
            let queue = Mutex::new(VecDeque::from(unique_jobs));
            let results =
                Mutex::new(HashMap::<GhMemoKey, Result<GitHubReleaseDetails, String>>::new());
            let rate_limited = AtomicBool::new(false);

            std::thread::scope(|scope| {
                for _ in 0..worker_count {
                    scope.spawn(|| {
                        loop {
                            let job = {
                                let Ok(mut q) = queue.lock() else { break };
                                q.pop_front()
                            };
                            let Some((owner, repo, pref_fmt, asset_pat, inc_pre)) = job else {
                                break;
                            };
                            let key: GhMemoKey = (
                                format!("{}/{}", owner.to_ascii_lowercase(), repo.to_ascii_lowercase()),
                                pref_fmt.clone(),
                                asset_pat.clone(),
                                inc_pre,
                            );
                            if rate_limited.load(AtomicOrdering::Relaxed) {
                                if let Ok(mut map) = results.lock() {
                                    map.insert(
                                        key,
                                        Err("Skipped after GitHub API rate limit (HTTP 403). Configure a GitHub token in Settings.".to_string()),
                                    );
                                }
                                continue;
                            }
                            let res = fetch_github_release_with_options(
                                &owner,
                                &repo,
                                caps.arch,
                                caps.pkg_manager,
                                pref_fmt.as_deref(),
                                asset_pat.as_deref(),
                                inc_pre,
                                github_token,
                                force_refresh,
                            );
                            if let Err(ref err) = res
                                && err.contains("403")
                            {
                                rate_limited.store(true, AtomicOrdering::Relaxed);
                            }
                            if let Ok(mut map) = results.lock() {
                                map.insert(key, res);
                            }
                        }
                    });
                }
            });

            if let Ok(map) = results.into_inner() {
                gh_memo = map;
            }
        }
    }
    let mut latest_rate_limit: Option<GitHubRateLimit> = None;
    let mut items = Vec::with_capacity(candidates.len());

    for cand in candidates {
        if cand.target_kind == TrackedTargetKind::CargoCrate {
            let crate_name = cand
                .package_name
                .clone()
                .unwrap_or_else(|| cand.name.clone());
            match check_crates_io_latest(&crate_name, force_refresh) {
                Ok((latest_ver, repo_url, from_cache)) => {
                    let has_update = is_newer_version(cand.current_version.as_deref(), &latest_ver);
                    items.push(ThirdPartySoftwareItem {
                        id: cand.id,
                        name: cand.name,
                        source: cand.source,
                        target_kind: cand.target_kind,
                        github_repo: repo_url
                            .as_deref()
                            .and_then(parse_github_repo_input)
                            .map(|(o, r)| format!("{o}/{r}")),
                        current_version: cand.current_version,
                        latest_version: Some(latest_ver),
                        has_rollback_backup: has_rollback_backup(cand.local_path.as_deref()),
                        local_path: cand.local_path,
                        package_name: cand.package_name,
                        desktop_file: cand.desktop_file,
                        status: if has_update {
                            ThirdPartyUpdateStatus::UpdateAvailable
                        } else {
                            ThirdPartyUpdateStatus::UpToDate
                        },
                        asset_name: Some(format!("cargo install {crate_name}")),
                        asset_format: Some("cargo".to_string()),
                        asset_size_bytes: None,
                        download_url: None,
                        sha256_url: None,
                        release_url: repo_url
                            .or_else(|| Some(format!("https://crates.io/crates/{crate_name}"))),
                        release_notes_summary: None,
                        from_cache,
                        can_auto_update: has_update,
                        managed_app_id: cand.managed_app_id,
                        tracked_id: cand.tracked_id,
                        ignored_version: cand.ignored_version,
                        include_prerelease: cand.include_prerelease,
                        asset_pattern: cand.asset_pattern,
                        rule_id: None,
                        provider_badge: None,
                    });
                }
                Err(err) => {
                    items.push(ThirdPartySoftwareItem {
                        id: cand.id,
                        name: cand.name,
                        source: cand.source,
                        target_kind: cand.target_kind,
                        github_repo: None,
                        current_version: cand.current_version,
                        latest_version: None,
                        has_rollback_backup: has_rollback_backup(cand.local_path.as_deref()),
                        local_path: cand.local_path,
                        package_name: cand.package_name,
                        desktop_file: cand.desktop_file,
                        status: ThirdPartyUpdateStatus::CheckFailed(err),
                        asset_name: None,
                        asset_format: Some("cargo".to_string()),
                        asset_size_bytes: None,
                        download_url: None,
                        sha256_url: None,
                        release_url: Some(format!("https://crates.io/crates/{crate_name}")),
                        release_notes_summary: None,
                        from_cache: false,
                        can_auto_update: false,
                        managed_app_id: cand.managed_app_id,
                        tracked_id: cand.tracked_id,
                        ignored_version: cand.ignored_version,
                        include_prerelease: cand.include_prerelease,
                        asset_pattern: cand.asset_pattern,
                        rule_id: None,
                        provider_badge: None,
                    });
                }
            }
            continue;
        }

        let Some(ref repo_slug) = cand.github_repo else {
            items.push(ThirdPartySoftwareItem {
                id: cand.id,
                name: cand.name,
                source: cand.source,
                target_kind: cand.target_kind,
                github_repo: None,
                current_version: cand.current_version,
                latest_version: None,
                has_rollback_backup: has_rollback_backup(cand.local_path.as_deref()),
                local_path: cand.local_path,
                package_name: cand.package_name,
                desktop_file: cand.desktop_file,
                status: ThirdPartyUpdateStatus::Unbound,
                asset_name: None,
                asset_format: None,
                asset_size_bytes: None,
                download_url: None,
                sha256_url: None,
                release_url: None,
                release_notes_summary: None,
                from_cache: false,
                can_auto_update: false,
                managed_app_id: cand.managed_app_id,
                tracked_id: cand.tracked_id,
                ignored_version: cand.ignored_version,
                include_prerelease: cand.include_prerelease,
                asset_pattern: cand.asset_pattern,
                rule_id: None,
                provider_badge: None,
            });
            continue;
        };

        let Some((owner, repo)) = parse_github_repo_input(repo_slug) else {
            items.push(ThirdPartySoftwareItem {
                id: cand.id,
                name: cand.name,
                source: cand.source,
                target_kind: cand.target_kind,
                github_repo: Some(repo_slug.clone()),
                current_version: cand.current_version,
                latest_version: None,
                has_rollback_backup: has_rollback_backup(cand.local_path.as_deref()),
                local_path: cand.local_path,
                package_name: cand.package_name,
                desktop_file: cand.desktop_file,
                status: ThirdPartyUpdateStatus::CheckFailed("Invalid GitHub repo slug".to_string()),
                asset_name: None,
                asset_format: None,
                asset_size_bytes: None,
                download_url: None,
                sha256_url: None,
                release_url: None,
                release_notes_summary: None,
                from_cache: false,
                can_auto_update: false,
                managed_app_id: cand.managed_app_id,
                tracked_id: cand.tracked_id,
                ignored_version: cand.ignored_version,
                include_prerelease: cand.include_prerelease,
                asset_pattern: cand.asset_pattern,
                rule_id: None,
                provider_badge: None,
            });
            continue;
        };

        let memo_key = (
            format!(
                "{}/{}",
                owner.to_ascii_lowercase(),
                repo.to_ascii_lowercase()
            ),
            cand.preferred_format.clone(),
            cand.asset_pattern.clone(),
            cand.include_prerelease,
        );
        let res = gh_memo
            .entry(memo_key)
            .or_insert_with(|| {
                fetch_github_release_with_options(
                    &owner,
                    &repo,
                    caps.arch,
                    caps.pkg_manager,
                    cand.preferred_format.as_deref(),
                    cand.asset_pattern.as_deref(),
                    cand.include_prerelease,
                    github_token,
                    force_refresh,
                )
            })
            .clone();

        match res {
            Ok(details) => {
                if let Some(rl) = details.rate_limit {
                    latest_rate_limit = Some(rl);
                }
                let is_skipped = cand
                    .ignored_version
                    .as_deref()
                    .is_some_and(|ign| version_tags_match(ign, &details.tag_name));
                let has_update = !is_skipped
                    && is_newer_version(cand.current_version.as_deref(), &details.tag_name);
                let asset = details.resolved_asset;
                let can_auto = has_update
                    && determine_can_auto_update(
                        &cand,
                        asset.as_ref().map(|a| a.format.as_str()),
                        caps,
                    );
                let status = if !has_update {
                    ThirdPartyUpdateStatus::UpToDate
                } else if can_auto {
                    ThirdPartyUpdateStatus::UpdateAvailable
                } else {
                    ThirdPartyUpdateStatus::NoCompatibleAsset
                };

                items.push(ThirdPartySoftwareItem {
                    id: cand.id,
                    name: cand.name,
                    source: cand.source,
                    target_kind: cand.target_kind,
                    github_repo: Some(format!("{owner}/{repo}")),
                    current_version: cand.current_version,
                    latest_version: Some(details.tag_name),
                    has_rollback_backup: has_rollback_backup(cand.local_path.as_deref()),
                    local_path: cand.local_path,
                    package_name: cand.package_name,
                    desktop_file: cand.desktop_file,
                    status,
                    asset_name: asset.as_ref().map(|a| a.asset_name.clone()),
                    asset_format: asset.as_ref().map(|a| a.format.clone()),
                    asset_size_bytes: asset.as_ref().map(|a| a.size_bytes),
                    download_url: asset.as_ref().map(|a| a.download_url.clone()),
                    sha256_url: asset.as_ref().and_then(|a| a.sha256_url.clone()),
                    release_url: Some(details.release_url),
                    release_notes_summary: summarize_release_notes(details.release_body.as_deref()),
                    from_cache: details.from_cache,
                    can_auto_update: can_auto,
                    managed_app_id: cand.managed_app_id,
                    tracked_id: cand.tracked_id,
                    ignored_version: cand.ignored_version,
                    include_prerelease: cand.include_prerelease,
                    asset_pattern: cand.asset_pattern,
                    rule_id: None,
                    provider_badge: None,
                });
            }
            Err(err) => {
                items.push(ThirdPartySoftwareItem {
                    id: cand.id,
                    name: cand.name,
                    source: cand.source,
                    target_kind: cand.target_kind,
                    github_repo: Some(format!("{owner}/{repo}")),
                    current_version: cand.current_version,
                    latest_version: None,
                    has_rollback_backup: has_rollback_backup(cand.local_path.as_deref()),
                    local_path: cand.local_path,
                    package_name: cand.package_name,
                    desktop_file: cand.desktop_file,
                    status: ThirdPartyUpdateStatus::CheckFailed(err),
                    asset_name: None,
                    asset_format: None,
                    asset_size_bytes: None,
                    download_url: None,
                    sha256_url: None,
                    release_url: Some(format!("https://github.com/{owner}/{repo}/releases")),
                    release_notes_summary: None,
                    from_cache: false,
                    can_auto_update: false,
                    managed_app_id: cand.managed_app_id,
                    tracked_id: cand.tracked_id,
                    ignored_version: cand.ignored_version,
                    include_prerelease: cand.include_prerelease,
                    asset_pattern: cand.asset_pattern,
                    rule_id: None,
                    provider_badge: None,
                });
            }
        }
    }

    append_rule_discovered_items(&mut items, &mut known_paths, &mut known_pkgs, caps);

    items.sort_by(|a, b| {
        let rank = |s: &ThirdPartyUpdateStatus| match s {
            ThirdPartyUpdateStatus::UpdateAvailable => 0u8,
            ThirdPartyUpdateStatus::NoCompatibleAsset => 1,
            ThirdPartyUpdateStatus::Unbound => 2,
            ThirdPartyUpdateStatus::CheckFailed(_) => 3,
            ThirdPartyUpdateStatus::UpToDate => 4,
        };
        rank(&a.status).cmp(&rank(&b.status)).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });

    ThirdPartyUpdateReport {
        items,
        rate_limit: latest_rate_limit,
        scanned_at_unix: unix_timestamp_secs(),
        include_toolchains,
    }
}

// ---------------------------------------------------------------------------
// SHA256 Verification, Atomic Replace with .bak Rollback & .desktop Sync
// ---------------------------------------------------------------------------

/// Parses a `.sha256` / `SHA256SUMS` / `checksums.txt` file and extracts the
/// expected 64-character hex digest for `asset_name`.
pub(crate) fn parse_sha256_checksum_text(content: &str, asset_name: &str) -> Option<String> {
    let target_lower = asset_name.trim().to_ascii_lowercase();
    let mut single_hash_candidate: Option<String> = None;
    let mut valid_hash_count = 0usize;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(first) = parts.next() else {
            continue;
        };
        let is_hex64 = first.len() == 64 && first.bytes().all(|b| b.is_ascii_hexdigit());
        if !is_hex64 {
            continue;
        }

        valid_hash_count += 1;
        let hash_lower = first.to_ascii_lowercase();
        if single_hash_candidate.is_none() {
            single_hash_candidate = Some(hash_lower.clone());
        }

        if let Some(rest) = parts.next() {
            let fname = rest.trim_start_matches(['*', '.', '/']);
            let base = Path::new(fname)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(fname)
                .to_ascii_lowercase();
            if base == target_lower {
                return Some(hash_lower);
            }
        }
    }

    if valid_hash_count == 1 {
        single_hash_candidate
    } else {
        None
    }
}

pub(crate) fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let mut file =
        fs::File::open(path).map_err(|e| format!("Failed to open {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn verify_sha256_if_available<F>(
    downloaded_file: &Path,
    sha256_url: Option<&str>,
    asset_name: &str,
    cancel: &CancelHandle,
    on_log: &mut F,
) -> Result<(), String>
where
    F: FnMut(String),
{
    let Some(url) = sha256_url.map(str::trim).filter(|u| !u.is_empty()) else {
        on_log("No SHA256 checksum asset published; skipping hash check.".to_string());
        return Ok(());
    };
    let tmp_sum = std::env::temp_dir().join(format!("coolview-sha256-{}.txt", temp_nonce()));
    let res = (|| {
        download_file_streaming(url, &tmp_sum, cancel, on_log)?;
        let content = fs::read_to_string(&tmp_sum)
            .map_err(|e| format!("Failed to read checksum file: {e}"))?;
        let Some(expected) = parse_sha256_checksum_text(&content, asset_name) else {
            on_log(format!(
                "Checksum file did not contain an entry for {asset_name}; continuing."
            ));
            return Ok(());
        };
        on_log("Verifying SHA256 checksum...".to_string());
        let actual = compute_file_sha256(downloaded_file)?;
        if actual != expected {
            return Err(format!(
                "SHA256 mismatch for {asset_name}: expected {expected}, got {actual}"
            ));
        }
        on_log(format!("SHA256 verified OK ({})", &actual[..12]));
        Ok(())
    })();
    let _ = fs::remove_file(&tmp_sum);
    res
}

/// Atomically replaces `target_path` with `staged_path`, preserving a single
/// `<target>.bak` backup copy for rollback. Automatically restores `.bak` if
/// replacement fails.
pub(crate) fn atomic_replace_with_backup<F>(
    staged_path: &Path,
    target_path: &Path,
    on_log: &mut F,
) -> Result<Option<PathBuf>, String>
where
    F: FnMut(String),
{
    let parent = target_path
        .parent()
        .ok_or_else(|| format!("Invalid target path: {}", target_path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;

    let same_fs_staged = parent.join(format!(
        ".{}.new-{}",
        target_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("app"),
        temp_nonce()
    ));
    if fs::rename(staged_path, &same_fs_staged).is_err() {
        fs::copy(staged_path, &same_fs_staged).map_err(|e| {
            format!(
                "Failed to stage {} -> {}: {e}",
                staged_path.display(),
                same_fs_staged.display()
            )
        })?;
        let _ = fs::remove_file(staged_path);
    }
    set_file_mode(&same_fs_staged, 0o755)?;

    let backup_path = if target_path.exists() {
        let bak = PathBuf::from(format!("{}.bak", target_path.display()));
        if bak.exists() {
            let _ = fs::remove_file(&bak);
        }
        fs::rename(target_path, &bak).map_err(|e| {
            let _ = fs::remove_file(&same_fs_staged);
            format!("Failed to create rollback backup {}: {e}", bak.display())
        })?;
        on_log(format!("Saved rollback backup: {}", bak.display()));
        Some(bak)
    } else {
        None
    };

    if let Err(err) = fs::rename(&same_fs_staged, target_path) {
        let _ = fs::remove_file(&same_fs_staged);
        if let Some(ref bak) = backup_path {
            let _ = fs::rename(bak, target_path);
            on_log("Restored previous version from .bak after replace error.".to_string());
        }
        return Err(format!(
            "Failed to replace {}: {err}",
            target_path.display()
        ));
    }

    Ok(backup_path)
}

/// Updates the `Exec=` line of an existing `.desktop` file when the AppImage path changes,
/// preserving icon, name, categories, and comments.
pub(crate) fn update_desktop_exec_path(desktop_file: &Path, new_exec: &Path) -> Result<(), String> {
    if !desktop_file.is_file() {
        return Ok(());
    }
    let content = fs::read_to_string(desktop_file)
        .map_err(|e| format!("Failed to read {}: {e}", desktop_file.display()))?;
    let mut updated = Vec::new();
    let mut replaced = false;
    for line in content.lines() {
        if !replaced && line.trim_start().starts_with("Exec=") {
            updated.push(format!("Exec=\"{}\" %U", new_exec.display()));
            replaced = true;
        } else {
            updated.push(line.to_string());
        }
    }
    if replaced {
        let mut out = updated.join("\n");
        out.push('\n');
        fs::write(desktop_file, out)
            .map_err(|e| format!("Failed to update {}: {e}", desktop_file.display()))?;
        refresh_desktop_icon_caches();
    }
    Ok(())
}

fn find_extracted_binary(dir: &Path, target_bin_name: &str) -> Option<PathBuf> {
    const MAX_VISITED: usize = 2048;
    let target_lower = target_bin_name.to_ascii_lowercase();
    let mut stack = vec![dir.to_path_buf()];
    let mut fallback: Option<PathBuf> = None;
    let mut visited = 0usize;

    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > MAX_VISITED {
                return fallback;
            }
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(p);
            } else if meta.is_file() {
                let name = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if name == target_lower {
                    return Some(p);
                }
                if fallback.is_none()
                    && is_executable_file(&p)
                    && !name.ends_with(".sh")
                    && !name.ends_with(".txt")
                    && !name.ends_with(".md")
                {
                    fallback = Some(p);
                }
            }
        }
    }
    fallback
}

fn update_manifests_after_success(
    item: &ThirdPartySoftwareItem,
    new_version: &str,
    new_install_path: Option<&Path>,
    new_asset_name: Option<&str>,
) {
    if let Some(ref managed_id) = item.managed_app_id {
        let mut records = load_managed_apps();
        if let Some(rec) = records.iter_mut().find(|r| r.app_id == *managed_id) {
            rec.version = new_version.to_string();
            if let Some(p) = new_install_path {
                rec.install_path = p.to_path_buf();
            }
            if let Some(an) = new_asset_name {
                rec.asset_name = an.to_string();
            }
            rec.installed_at_unix = unix_timestamp_secs();
            let _ = save_managed_apps(&records);
        }
    }

    if let Some(ref tracked_id) = item.tracked_id {
        let mut records = load_tracked_apps();
        if let Some(rec) = records.iter_mut().find(|r| r.id == *tracked_id) {
            rec.current_version = Some(new_version.to_string());
            if let Some(p) = new_install_path {
                rec.local_path = Some(p.to_path_buf());
            }
            let _ = save_tracked_apps(&records);
        }
    }
}

// ---------------------------------------------------------------------------
// Safe Streaming Single & Batch Updaters
// ---------------------------------------------------------------------------

/// Executes a safe streaming update for a single [`ThirdPartySoftwareItem`].
pub fn run_third_party_update_streaming<F>(
    item: &ThirdPartySoftwareItem,
    caps: &HostCapabilities,
    cancel: &CancelHandle,
    mut on_log: F,
) -> Result<String, String>
where
    F: FnMut(String),
{
    if cancel.is_cancelled() {
        return Err("Update cancelled.".to_string());
    }

    if item.target_kind == TrackedTargetKind::CargoCrate {
        let crate_name = item.package_name.as_deref().unwrap_or(item.name.as_str());
        if !is_valid_crate_name(crate_name) {
            return Err(format!("Invalid Cargo crate name: {crate_name}"));
        }
        on_log(format!(
            "Updating Cargo tool `{crate_name}` via cargo install..."
        ));
        let mut cmd = host_command("cargo");
        cmd.args(["install", "--", crate_name]);
        run_command_streaming(&mut cmd, cancel, &mut on_log)?;
        return Ok(format!(
            "Updated {} to {}",
            item.name,
            item.latest_version.as_deref().unwrap_or("latest")
        ));
    }

    if !item.can_auto_update {
        return Err(format!(
            "No compatible auto-update asset for {}. Please open the Release page manually.",
            item.name
        ));
    }

    let download_url = item
        .download_url
        .as_deref()
        .ok_or_else(|| format!("Missing download URL for {}", item.name))?;
    let asset_name = item.asset_name.as_deref().unwrap_or("update-asset");
    let safe_asset = safe_asset_filename(asset_name);
    let new_version = item.latest_version.as_deref().unwrap_or("latest");
    let asset_format = item.asset_format.as_deref().unwrap_or("AppImage");

    match (item.target_kind, asset_format) {
        (TrackedTargetKind::AppImage | TrackedTargetKind::Directory, "AppImage") => {
            let tmp_dl = std::env::temp_dir().join(format!(
                "coolview-upd-{}-{}",
                temp_nonce(),
                sanitize_id(&safe_asset)
            ));
            let res = (|| {
                download_file_streaming(download_url, &tmp_dl, cancel, &mut on_log)?;
                verify_sha256_if_available(
                    &tmp_dl,
                    item.sha256_url.as_deref(),
                    asset_name,
                    cancel,
                    &mut on_log,
                )?;
                set_file_mode(&tmp_dl, 0o755)?;

                let target_path = if let Some(ref existing) = item.local_path {
                    let expanded = expand_user_path(existing.clone());
                    if expanded.is_dir() {
                        expanded.join(&safe_asset)
                    } else {
                        expanded
                    }
                } else {
                    let safe_id = sanitize_id(&item.name);
                    crate::installer::managed_apps_dir()
                        .join(&safe_id)
                        .join(&safe_asset)
                };

                atomic_replace_with_backup(&tmp_dl, &target_path, &mut on_log)?;

                if let Some(ref desktop_file) = item.desktop_file {
                    let _ = update_desktop_exec_path(desktop_file, &target_path);
                }
                if let Some(ref managed_id) = item.managed_app_id {
                    let _ = extract_appimage_icon(&target_path, &sanitize_id(managed_id));
                }

                update_manifests_after_success(
                    item,
                    new_version,
                    Some(&target_path),
                    Some(asset_name),
                );
                Ok(format!("Updated {} -> {new_version}", item.name))
            })();
            let _ = fs::remove_file(&tmp_dl);
            res
        }

        (TrackedTargetKind::DebPackage, "deb") => {
            let tmp_deb = std::env::temp_dir().join(format!("coolview-upd-{}.deb", temp_nonce()));
            let res = (|| {
                download_file_streaming(download_url, &tmp_deb, cancel, &mut on_log)?;
                verify_sha256_if_available(
                    &tmp_deb,
                    item.sha256_url.as_deref(),
                    asset_name,
                    cancel,
                    &mut on_log,
                )?;
                set_file_mode(&tmp_deb, 0o644)?;
                on_log(format!(
                    "Installing {} (.deb) via pkexec apt-get...",
                    item.name
                ));
                let mut cmd = host_command("pkexec");
                cmd.args([
                    "env",
                    "DEBIAN_FRONTEND=noninteractive",
                    "apt-get",
                    "install",
                    "-y",
                    &tmp_deb.to_string_lossy(),
                ]);
                run_command_streaming(&mut cmd, cancel, &mut on_log)?;
                update_manifests_after_success(item, new_version, None, Some(asset_name));
                Ok(format!("Updated {} -> {new_version} (.deb)", item.name))
            })();
            let _ = fs::remove_file(&tmp_deb);
            res
        }

        (TrackedTargetKind::RpmPackage, "rpm") => {
            let tmp_rpm = std::env::temp_dir().join(format!("coolview-upd-{}.rpm", temp_nonce()));
            let res = (|| {
                download_file_streaming(download_url, &tmp_rpm, cancel, &mut on_log)?;
                verify_sha256_if_available(
                    &tmp_rpm,
                    item.sha256_url.as_deref(),
                    asset_name,
                    cancel,
                    &mut on_log,
                )?;
                set_file_mode(&tmp_rpm, 0o644)?;
                let mut cmd = host_command("pkexec");
                if caps.pkg_manager == PkgManager::Dnf {
                    on_log(format!("Installing {} (.rpm) via pkexec dnf...", item.name));
                    cmd.args(["dnf", "install", "-y", &tmp_rpm.to_string_lossy()]);
                } else {
                    on_log(format!("Installing {} (.rpm) via pkexec rpm...", item.name));
                    cmd.args([
                        "rpm",
                        "-Uvh",
                        "--replacepkgs",
                        "--replacefiles",
                        &tmp_rpm.to_string_lossy(),
                    ]);
                }
                run_command_streaming(&mut cmd, cancel, &mut on_log)?;
                update_manifests_after_success(item, new_version, None, Some(asset_name));
                Ok(format!("Updated {} -> {new_version} (.rpm)", item.name))
            })();
            let _ = fs::remove_file(&tmp_rpm);
            res
        }

        (TrackedTargetKind::Binary, "tar.gz" | "tar.xz" | "tar.zst" | "zip") => {
            let target_path = item
                .local_path
                .clone()
                .map(expand_user_path)
                .ok_or_else(|| format!("Missing local binary path for {}", item.name))?;
            let bin_name = item
                .package_name
                .as_deref()
                .or_else(|| target_path.file_name().and_then(|n| n.to_str()))
                .unwrap_or(item.name.as_str());

            let work_dir = std::env::temp_dir().join(format!("coolview-cli-upd-{}", temp_nonce()));
            fs::create_dir_all(&work_dir).map_err(|e| format!("Failed to create temp dir: {e}"))?;
            let archive_path = work_dir.join(&safe_asset);

            let res = (|| {
                download_file_streaming(download_url, &archive_path, cancel, &mut on_log)?;
                verify_sha256_if_available(
                    &archive_path,
                    item.sha256_url.as_deref(),
                    asset_name,
                    cancel,
                    &mut on_log,
                )?;
                let extract_dir = work_dir.join("extracted");
                fs::create_dir_all(&extract_dir)
                    .map_err(|e| format!("Failed to create extract dir: {e}"))?;

                on_log(format!("Extracting {asset_name}..."));
                let mut cmd = if asset_format == "zip" {
                    let mut c = host_command("unzip");
                    c.args([
                        "-o",
                        &archive_path.to_string_lossy(),
                        "-d",
                        &extract_dir.to_string_lossy(),
                    ]);
                    c
                } else {
                    let mut c = host_command("tar");
                    c.args([
                        "-xf",
                        &archive_path.to_string_lossy(),
                        "-C",
                        &extract_dir.to_string_lossy(),
                    ]);
                    c
                };
                run_command_streaming(&mut cmd, cancel, &mut on_log)?;

                let new_bin = find_extracted_binary(&extract_dir, bin_name).ok_or_else(|| {
                    format!("Could not locate executable `{bin_name}` inside {asset_name}")
                })?;
                atomic_replace_with_backup(&new_bin, &target_path, &mut on_log)?;
                update_manifests_after_success(
                    item,
                    new_version,
                    Some(&target_path),
                    Some(asset_name),
                );
                Ok(format!("Updated {} -> {new_version}", item.name))
            })();
            let _ = fs::remove_dir_all(&work_dir);
            res
        }

        (TrackedTargetKind::Directory, "tar.gz" | "tar.xz" | "tar.zst" | "zip") => {
            let target_dir = item
                .local_path
                .clone()
                .ok_or_else(|| format!("No local directory path recorded for {}", item.name))?;
            let work_dir = std::env::temp_dir().join(format!(
                "coolview_dir_upd_{}_{}",
                sanitize_id(&item.id),
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&work_dir);
            fs::create_dir_all(&work_dir)
                .map_err(|e| format!("Failed to create temp directory: {e}"))?;
            let archive_path = work_dir.join(asset_name);
            let res = (|| -> Result<String, String> {
                download_file_streaming(download_url, &archive_path, cancel, &mut on_log)?;
                verify_sha256_if_available(
                    &archive_path,
                    item.sha256_url.as_deref(),
                    asset_name,
                    cancel,
                    &mut on_log,
                )?;
                let registry = coolview_rules::RuleRegistry::load_default();
                let rule = item.rule_id.as_deref().and_then(|id| registry.get(id));
                let install_rule = rule.map(|r| r.install.clone()).unwrap_or_default();
                let verify_entries = rule
                    .map(|r| r.detect.verify_entries.clone())
                    .unwrap_or_default();
                crate::rule_providers::install_local_archive_to_directory(
                    &archive_path,
                    &target_dir,
                    &install_rule,
                    &verify_entries,
                    &mut |line| on_log(line.to_string()),
                )?;
                update_manifests_after_success(
                    item,
                    new_version,
                    Some(&target_dir),
                    Some(asset_name),
                );
                Ok(format!("Updated {} -> {new_version}", item.name))
            })();
            let _ = fs::remove_dir_all(&work_dir);
            res
        }

        _ => Err(format!(
            "Unsupported auto-update combination for {} ({:?} / {asset_format}).",
            item.name, item.target_kind
        )),
    }
}

/// Batch-updates multiple third-party items, automatically combining all `.deb`
/// packages into a single `pkexec apt-get install -y` invocation and all `.rpm`
/// packages into a single `pkexec dnf install -y` invocation to minimize password prompts.
pub fn run_batch_third_party_updates_streaming<F>(
    items: &[ThirdPartySoftwareItem],
    caps: &HostCapabilities,
    cancel: &CancelHandle,
    mut on_log: F,
) -> Result<String, String>
where
    F: FnMut(String),
{
    let actionable: Vec<&ThirdPartySoftwareItem> = items
        .iter()
        .filter(|i| i.can_auto_update && i.status == ThirdPartyUpdateStatus::UpdateAvailable)
        .collect();

    if actionable.is_empty() {
        return Err("No auto-updatable items selected.".to_string());
    }

    let mut deb_items = Vec::new();
    let mut rpm_items = Vec::new();
    let mut other_items = Vec::new();

    for item in actionable {
        match (item.target_kind, item.asset_format.as_deref()) {
            (TrackedTargetKind::DebPackage, Some("deb")) => deb_items.push(item),
            (TrackedTargetKind::RpmPackage, Some("rpm")) => rpm_items.push(item),
            _ => other_items.push(item),
        }
    }

    let mut succeeded = 0usize;
    let mut failed: Vec<String> = Vec::new();

    // 1. Combined `.deb` batch (single pkexec prompt)
    if !deb_items.is_empty() {
        let mut downloaded_debs: Vec<(&ThirdPartySoftwareItem, PathBuf)> = Vec::new();
        for item in &deb_items {
            if cancel.is_cancelled() {
                for (_, p) in &downloaded_debs {
                    let _ = fs::remove_file(p);
                }
                return Err("Batch update cancelled.".to_string());
            }
            let Some(url) = item.download_url.as_deref() else {
                failed.push(format!("{}: missing download URL", item.name));
                continue;
            };
            let asset_name = item.asset_name.as_deref().unwrap_or("pkg.deb");
            let tmp_deb = std::env::temp_dir().join(format!(
                "coolview-batch-{}-{}.deb",
                temp_nonce(),
                sanitize_id(&item.name)
            ));
            let dl_res = (|| {
                download_file_streaming(url, &tmp_deb, cancel, &mut on_log)?;
                verify_sha256_if_available(
                    &tmp_deb,
                    item.sha256_url.as_deref(),
                    asset_name,
                    cancel,
                    &mut on_log,
                )?;
                set_file_mode(&tmp_deb, 0o644)
            })();
            match dl_res {
                Ok(()) => downloaded_debs.push((*item, tmp_deb)),
                Err(e) => {
                    let _ = fs::remove_file(&tmp_deb);
                    on_log(format!("Skipped {}: {e}", item.name));
                    failed.push(format!("{}: {e}", item.name));
                }
            }
        }

        if !downloaded_debs.is_empty() {
            on_log(format!(
                "Installing {} .deb package(s) in a single pkexec apt-get call...",
                downloaded_debs.len()
            ));
            let mut cmd = host_command("pkexec");
            cmd.args([
                "env",
                "DEBIAN_FRONTEND=noninteractive",
                "apt-get",
                "install",
                "-y",
            ]);
            for (_, path) in &downloaded_debs {
                cmd.arg(path);
            }
            match run_command_streaming(&mut cmd, cancel, &mut on_log) {
                Ok(()) => {
                    for (item, _) in &downloaded_debs {
                        update_manifests_after_success(
                            item,
                            item.latest_version.as_deref().unwrap_or("latest"),
                            None,
                            item.asset_name.as_deref(),
                        );
                        succeeded += 1;
                    }
                }
                Err(e) => {
                    failed.push(format!("Batch .deb install failed: {e}"));
                }
            }
            for (_, path) in &downloaded_debs {
                let _ = fs::remove_file(path);
            }
        }
    }

    // 2. Combined `.rpm` batch (single pkexec prompt)
    if !rpm_items.is_empty() {
        let mut downloaded_rpms: Vec<(&ThirdPartySoftwareItem, PathBuf)> = Vec::new();
        for item in &rpm_items {
            if cancel.is_cancelled() {
                for (_, p) in &downloaded_rpms {
                    let _ = fs::remove_file(p);
                }
                return Err("Batch update cancelled.".to_string());
            }
            let Some(url) = item.download_url.as_deref() else {
                failed.push(format!("{}: missing download URL", item.name));
                continue;
            };
            let asset_name = item.asset_name.as_deref().unwrap_or("pkg.rpm");
            let tmp_rpm = std::env::temp_dir().join(format!(
                "coolview-batch-{}-{}.rpm",
                temp_nonce(),
                sanitize_id(&item.name)
            ));
            let dl_res = (|| {
                download_file_streaming(url, &tmp_rpm, cancel, &mut on_log)?;
                verify_sha256_if_available(
                    &tmp_rpm,
                    item.sha256_url.as_deref(),
                    asset_name,
                    cancel,
                    &mut on_log,
                )?;
                set_file_mode(&tmp_rpm, 0o644)
            })();
            match dl_res {
                Ok(()) => downloaded_rpms.push((*item, tmp_rpm)),
                Err(e) => {
                    let _ = fs::remove_file(&tmp_rpm);
                    on_log(format!("Skipped {}: {e}", item.name));
                    failed.push(format!("{}: {e}", item.name));
                }
            }
        }

        if !downloaded_rpms.is_empty() {
            on_log(format!(
                "Installing {} .rpm package(s) in a single pkexec call...",
                downloaded_rpms.len()
            ));
            let mut cmd = host_command("pkexec");
            if caps.pkg_manager == PkgManager::Dnf {
                cmd.args(["dnf", "install", "-y"]);
            } else {
                cmd.args(["rpm", "-Uvh", "--replacepkgs", "--replacefiles"]);
            }
            for (_, path) in &downloaded_rpms {
                cmd.arg(path);
            }
            match run_command_streaming(&mut cmd, cancel, &mut on_log) {
                Ok(()) => {
                    for (item, _) in &downloaded_rpms {
                        update_manifests_after_success(
                            item,
                            item.latest_version.as_deref().unwrap_or("latest"),
                            None,
                            item.asset_name.as_deref(),
                        );
                        succeeded += 1;
                    }
                }
                Err(e) => {
                    failed.push(format!("Batch .rpm install failed: {e}"));
                }
            }
            for (_, path) in &downloaded_rpms {
                let _ = fs::remove_file(path);
            }
        }
    }

    // 3. AppImages, CLI binaries, and Cargo tools sequentially
    for item in other_items {
        if cancel.is_cancelled() {
            return Err("Batch update cancelled.".to_string());
        }
        on_log(format!("--- Updating {} ---", item.name));
        match run_third_party_update_streaming(item, caps, cancel, &mut on_log) {
            Ok(msg) => {
                on_log(msg);
                succeeded += 1;
            }
            Err(err) => {
                on_log(format!("Failed {}: {err}", item.name));
                failed.push(format!("{}: {err}", item.name));
            }
        }
    }

    if failed.is_empty() {
        Ok(format!("Updated {succeeded} app(s) successfully."))
    } else if succeeded > 0 {
        Err(format!(
            "Updated {succeeded} app(s), {} failed: {}",
            failed.len(),
            failed.join("; ")
        ))
    } else {
        Err(failed.join("; "))
    }
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

/// Returns the `<path>.bak` rollback backup path for a given local executable/AppImage.
pub fn rollback_backup_path_for(local_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.bak", local_path.display()))
}

/// Returns `true` if a `.bak` file or `.coolview.bak` directory rollback backup exists next to `local_path`.
pub fn has_rollback_backup(local_path: Option<&Path>) -> bool {
    let Some(path) = local_path else {
        return false;
    };
    let bak = rollback_backup_path_for(path);
    let file_bak = fs::symlink_metadata(&bak)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false);
    if file_bak {
        return true;
    }
    let dir_bak = crate::rule_providers::backup_path_for(path);
    fs::symlink_metadata(&dir_bak)
        .map(|m| m.file_type().is_dir() || m.file_type().is_file())
        .unwrap_or(false)
}

/// Compares two release version tags loosely (ignoring leading `v`/`V` and ASCII case).
pub fn version_tags_match(a: &str, b: &str) -> bool {
    let norm = |v: &str| v.trim().trim_start_matches(['v', 'V']).to_ascii_lowercase();
    let na = norm(a);
    let nb = norm(b);
    !na.is_empty() && na == nb
}

/// Atomically rolls back a third-party AppImage, CLI binary, or directory install to its saved backup.
pub fn rollback_third_party_update(item: &ThirdPartySoftwareItem) -> Result<String, String> {
    let Some(target_path) = item.local_path.as_deref() else {
        return Err(format!(
            "No local file path recorded for {} — cannot rollback.",
            item.name
        ));
    };
    let dir_bak = crate::rule_providers::backup_path_for(target_path);
    if item.target_kind == TrackedTargetKind::Directory || dir_bak.is_dir() {
        return crate::rule_providers::rollback_directory_backup(target_path);
    }
    let bak_path = rollback_backup_path_for(target_path);
    let meta = fs::symlink_metadata(&bak_path)
        .map_err(|_| format!("No rollback backup found at {}", bak_path.display()))?;
    if !meta.file_type().is_file() {
        return Err(format!(
            "Refusing to rollback from non-regular file: {}",
            bak_path.display()
        ));
    }

    let parent = target_path
        .parent()
        .ok_or_else(|| format!("Invalid target path: {}", target_path.display()))?;
    let staged_current = parent.join(format!(
        ".{}.pre-rollback-{}",
        target_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("app"),
        temp_nonce()
    ));

    let had_current = target_path.exists();
    if had_current {
        fs::rename(target_path, &staged_current).map_err(|e| {
            format!(
                "Failed to move current binary {} aside: {e}",
                target_path.display()
            )
        })?;
    }

    if let Err(err) = fs::rename(&bak_path, target_path) {
        if had_current {
            let _ = fs::rename(&staged_current, target_path);
        }
        return Err(format!(
            "Failed to restore backup {} -> {}: {err}",
            bak_path.display(),
            target_path.display()
        ));
    }

    let _ = set_file_mode(target_path, 0o755);
    if had_current {
        let _ = fs::remove_file(&staged_current);
    }

    // Best-effort version metadata sync after rollback
    let restored_ver = target_path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(extract_version_from_filename);

    if let Some(ref managed_id) = item.managed_app_id {
        let mut managed = load_managed_apps();
        if let Some(rec) = managed.iter_mut().find(|a| a.app_id == *managed_id) {
            if let Some(ref v) = restored_ver {
                rec.version = v.clone();
            }
            let _ = save_managed_apps(&managed);
        }
    }

    if let Some(ref tracked_id) = item.tracked_id {
        let mut tracked = load_tracked_apps();
        if let Some(rec) = tracked.iter_mut().find(|r| r.id == *tracked_id) {
            rec.current_version = restored_ver.clone();
            let _ = save_tracked_apps(&tracked);
        }
    }

    Ok(format!(
        "Rolled back {} from {}",
        item.name,
        bak_path.display()
    ))
}

/// Persists (or clears) a skipped release tag for any third-party software item.
pub fn set_ignored_third_party_version(
    item: &ThirdPartySoftwareItem,
    ignored_version: Option<String>,
) -> Result<(), String> {
    let cleaned = ignored_version
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());

    let mut records = load_tracked_apps();
    if let Some(ref tid) = item.tracked_id
        && let Some(rec) = records.iter_mut().find(|r| r.id == *tid)
    {
        rec.ignored_version = cleaned;
        return save_tracked_apps(&records);
    }

    let repo_slug = item
        .github_repo
        .as_deref()
        .and_then(parse_github_repo_input)
        .map(|(o, r)| format!("{o}/{r}"));

    if let Some(ref slug) = repo_slug
        && let Some(rec) = records
            .iter_mut()
            .find(|r| r.github_repo.eq_ignore_ascii_case(slug))
    {
        rec.ignored_version = cleaned;
        return save_tracked_apps(&records);
    }

    // If clearing and no tracked record exists, nothing to persist.
    let Some(cleaned_ver) = cleaned else {
        return Ok(());
    };
    let Some(slug) = repo_slug else {
        return Err(format!(
            "Cannot skip version for {} without a linked GitHub repository.",
            item.name
        ));
    };

    records.push(TrackedAppRecord {
        id: format!("skip-{}", sanitize_id(&slug)),
        name: item.name.clone(),
        github_repo: slug,
        current_version: item.current_version.clone(),
        local_path: item.local_path.clone(),
        package_name: item.package_name.clone(),
        desktop_file: item.desktop_file.clone(),
        target_kind: item.target_kind,
        preferred_format: item.asset_format.clone(),
        ignored_version: Some(cleaned_ver),
        added_at_unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        include_prerelease: false,
        asset_pattern: None,
    });
    save_tracked_apps(&records)
}

/// Serializes the user's tracked third-party app list to pretty-printed JSON for backup/export.
pub fn export_tracked_apps_json() -> Result<String, String> {
    let records = load_tracked_apps();
    serde_json::to_string_pretty(&records)
        .map_err(|e| format!("Failed to serialize tracked apps: {e}"))
}

/// Validates and merges a JSON backup of tracked GitHub apps into `tracked_apps.json`.
/// Returns the number of imported/updated records.
pub fn import_tracked_apps_json(raw: &str) -> Result<usize, String> {
    let incoming: Vec<TrackedAppRecord> =
        serde_json::from_str(raw.trim()).map_err(|e| format!("Invalid tracked apps JSON: {e}"))?;
    if incoming.is_empty() {
        return Err("JSON array contains no tracked apps.".to_string());
    }

    let mut existing = load_tracked_apps();
    let mut imported = 0usize;
    for mut rec in incoming {
        let Some((owner, repo)) = parse_github_repo_input(&rec.github_repo) else {
            continue;
        };
        rec.github_repo = format!("{owner}/{repo}");
        if rec.id.trim().is_empty() {
            rec.id = format!("tracked-{}", sanitize_id(&rec.github_repo));
        }
        if rec.name.trim().is_empty() {
            rec.name = repo;
        }
        if let Some(lp) = rec.local_path.take() {
            rec.local_path = Some(expand_user_path(lp));
        }

        if let Some(slot) = existing
            .iter_mut()
            .find(|r| r.id == rec.id || r.github_repo.eq_ignore_ascii_case(&rec.github_repo))
        {
            *slot = rec;
        } else {
            existing.push(rec);
        }
        imported += 1;
    }

    if imported == 0 {
        return Err("No valid GitHub repositories found in JSON.".to_string());
    }
    save_tracked_apps(&existing)?;
    Ok(imported)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_compares_semver_with_prereleases_and_epochs() {
        assert!(is_newer_version(Some("v1.8.2"), "v1.9.0"));
        assert!(is_newer_version(Some("1.9.0-beta.1"), "1.9.0"));
        assert!(is_newer_version(Some("1.9.0-beta.2"), "1.9.0-beta.10"));
        assert!(!is_newer_version(Some("v1.9.0"), "1.9.0"));
        assert!(!is_newer_version(Some("v2.0.0"), "v1.9.9"));
        assert!(is_newer_version(Some("1:1.7.6-1ubuntu1"), "v1.7.7"));
        assert!(!is_newer_version(Some("1:1.7.7-1ubuntu1"), "v1.7.7"));
        assert!(is_newer_version(None, "v1.0.0"));
        assert!(is_newer_version(Some("official"), "v1.0.0"));
    }

    #[test]
    fn extracts_versions_from_filenames_and_cli_output() {
        assert_eq!(
            extract_version_from_filename("Obsidian-1.7.7-x86_64.AppImage"),
            Some("1.7.7".to_string())
        );
        assert_eq!(
            extract_version_from_filename("clash-verge_2.0.1_amd64.AppImage"),
            Some("2.0.1".to_string())
        );
        assert_eq!(
            extract_version_from_filename("Tool-v3.2.0-rc.1-linux.AppImage"),
            Some("3.2.0".to_string())
        );
        assert_eq!(extract_version_from_filename("Obsidian.AppImage"), None);

        assert_eq!(
            extract_version_from_text("ripgrep 14.1.1\n-SIMD -AVX"),
            Some("14.1.1".to_string())
        );
        assert_eq!(
            extract_version_from_text("NVIM v0.10.4\nBuild type: Release"),
            Some("0.10.4".to_string())
        );
    }

    #[test]
    fn summarizes_release_notes_and_formats_sizes() {
        let md = "<!-- comment -->\n## What's Changed\n- Fix Wayland scaling\n- Add dark mode\n\n- Extra 1\n- Extra 2\n";
        let summary = summarize_release_notes(Some(md)).unwrap();
        assert!(summary.contains("What's Changed"));
        assert!(summary.contains("Fix Wayland scaling"));
        assert_eq!(summary.lines().count(), 4);

        assert_eq!(format_size_human(86 * 1024 * 1024), "86 MB");
        assert_eq!(format_size_human(9_400_000), "9.0 MB");
        assert_eq!(format_size_human(512 * 1024), "512 KB");
    }

    #[test]
    fn excludes_official_system_libraries_fonts_and_kernels() {
        assert!(is_excluded_system_package("libssl3"));
        assert!(is_excluded_system_package("fonts-noto-cjk"));
        assert!(is_excluded_system_package("linux-image-6.8.0-generic"));
        assert!(is_excluded_system_package("flatpak"));
        assert!(is_excluded_system_package("nvidia-driver-550"));
        assert!(!is_excluded_system_package("obsidian"));
        assert!(!is_excluded_system_package("clash-verge"));
        assert!(!is_excluded_system_package("cursor"));
    }

    #[test]
    fn matches_catalog_and_known_cli_repos() {
        let index = build_catalog_repo_index();
        let obs = match_candidate_to_repo("Obsidian-1.7.7-x86_64.AppImage", &index).unwrap();
        assert_eq!(obs.github_repo, "obsidianmd/obsidian-releases");

        let rg = match_candidate_to_repo("rg", &index).unwrap();
        assert_eq!(rg.github_repo, "BurntSushi/ripgrep");

        let cv = match_candidate_to_repo("clash-verge_2.0.1_amd64.AppImage", &index).unwrap();
        assert_eq!(cv.github_repo, "clash-verge-rev/clash-verge-rev");
    }

    #[test]
    fn parses_apt_policy_pacman_dnf_and_cargo_outputs() {
        let apt_policy = "\
obsidian:
  Installed: 1.7.7
  Candidate: 1.7.7
  Version table:
 *** 1.7.7 100
        100 /var/lib/dpkg/status
firefox:
  Installed: 132.0
  Candidate: 132.0
  Version table:
 *** 132.0 500
        500 https://packages.mozilla.org/apt mozilla/main amd64 Packages
        100 /var/lib/dpkg/status
";
        let sideloaded = parse_apt_policy_sideloaded(apt_policy);
        assert!(sideloaded.contains("obsidian"));
        assert!(!sideloaded.contains("firefox"));

        let pacman = "obsidian 1.7.7-1\nlibfoo 1.0-1\nclash-verge-rev-bin 2.0.1-1\n";
        let foreign = parse_pacman_foreign_list(pacman);
        assert_eq!(foreign.len(), 2);
        assert_eq!(foreign[0].0, "obsidian");
        assert_eq!(foreign[1].0, "clash-verge-rev-bin");

        let dnf =
            "obsidian\t1.7.7\t@commandline\nfirefox\t132.0\tupdates\nlibbar\t1.0\t@commandline\n";
        let rpms = parse_dnf_commandline_rpms(dnf);
        assert_eq!(rpms, vec![("obsidian".to_string(), "1.7.7".to_string())]);

        let cargo = "\
ripgrep v14.1.0:
    rg
my-local-bin v0.1.0 (/home/user/dev/my-local-bin):
    my-local-bin
bat v0.24.0:
    bat
";
        let crates = parse_cargo_install_list(cargo);
        assert_eq!(
            crates,
            vec![
                ("ripgrep".to_string(), "14.1.0".to_string()),
                ("bat".to_string(), "0.24.0".to_string()),
            ]
        );
    }

    #[test]
    fn parses_sha256_checksums_and_verifies_file() {
        let tmp = std::env::temp_dir().join(format!("coolview-sha-test-{}.bin", temp_nonce()));
        fs::write(&tmp, b"hello coolview").unwrap();
        let digest = compute_file_sha256(&tmp).unwrap();
        assert_eq!(digest.len(), 64);

        let sums = format!(
            "0000000000000000000000000000000000000000000000000000000000000000  other.AppImage\n\
             {digest}  Obsidian-1.8.0.AppImage\n"
        );
        assert_eq!(
            parse_sha256_checksum_text(&sums, "Obsidian-1.8.0.AppImage"),
            Some(digest.clone())
        );
        assert_eq!(
            parse_sha256_checksum_text(&format!("{digest}\n"), "anything.AppImage"),
            Some(digest)
        );
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn atomic_replace_creates_backup_and_updates_desktop_exec() {
        let dir = std::env::temp_dir().join(format!("coolview-atomic-test-{}", temp_nonce()));
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("App.AppImage");
        let staged = dir.join("staged.AppImage");
        let desktop = dir.join("app.desktop");

        fs::write(&target, b"old-binary").unwrap();
        fs::write(&staged, b"new-binary").unwrap();
        fs::write(
            &desktop,
            "[Desktop Entry]\nName=App\nExec=\"/old/App.AppImage\" %U\nIcon=app\n",
        )
        .unwrap();

        let mut logs = Vec::new();
        let bak = atomic_replace_with_backup(&staged, &target, &mut |l| logs.push(l)).unwrap();
        assert!(bak.is_some());
        assert_eq!(fs::read(&target).unwrap(), b"new-binary");
        assert_eq!(fs::read(bak.unwrap()).unwrap(), b"old-binary");

        update_desktop_exec_path(&desktop, &target).unwrap();
        let updated_desktop = fs::read_to_string(&desktop).unwrap();
        assert!(updated_desktop.contains(&format!("Exec=\"{}\" %U", target.display())));
        assert!(updated_desktop.contains("Icon=app"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tracked_apps_manifest_roundtrips() {
        let tmp = std::env::temp_dir().join(format!("coolview-tracked-{}.json", temp_nonce()));
        let rec = TrackedAppRecord {
            id: "tracked-obsidian".to_string(),
            name: "Obsidian".to_string(),
            github_repo: "obsidianmd/obsidian-releases".to_string(),
            current_version: Some("1.7.7".to_string()),
            local_path: Some(PathBuf::from("/home/user/Applications/Obsidian.AppImage")),
            package_name: None,
            desktop_file: None,
            target_kind: TrackedTargetKind::AppImage,
            preferred_format: Some("AppImage".to_string()),
            ignored_version: None,
            added_at_unix: 1_700_000_000,
            include_prerelease: true,
            asset_pattern: Some("wayland".to_string()),
        };
        save_tracked_apps_to(&tmp, std::slice::from_ref(&rec)).unwrap();
        let loaded = load_tracked_apps_from(&tmp);
        assert_eq!(loaded, vec![rec]);
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn expands_tilde_and_sanitizes_asset_and_crate_names() {
        let expanded = expand_user_path(PathBuf::from("~/Applications/Foo.AppImage"));
        if let Some(home) = dirs::home_dir() {
            assert_eq!(expanded, home.join("Applications/Foo.AppImage"));
        }
        assert_eq!(
            expand_user_path(PathBuf::from("/opt/app/Foo.AppImage")),
            PathBuf::from("/opt/app/Foo.AppImage")
        );

        assert_eq!(
            safe_asset_filename("../../etc/passwd"),
            "passwd".to_string()
        );
        assert_eq!(
            safe_asset_filename("--malicious-flag"),
            "update-asset".to_string()
        );
        assert_eq!(
            safe_asset_filename("Obsidian-1.9.0.AppImage"),
            "Obsidian-1.9.0.AppImage".to_string()
        );

        assert!(is_valid_crate_name("ripgrep"));
        assert!(is_valid_crate_name("cargo-binstall"));
        assert!(is_valid_crate_name("my_tool_2"));
        assert!(!is_valid_crate_name(""));
        assert!(!is_valid_crate_name("--git"));
        assert!(!is_valid_crate_name("foo;rm -rf /"));
    }

    #[test]
    fn version_tags_match_ignores_prefix_and_case() {
        assert!(version_tags_match("v1.9.0", "1.9.0"));
        assert!(version_tags_match("V2.0.0-RC1", "2.0.0-rc1"));
        assert!(!version_tags_match("1.8.0", "1.9.0"));
        assert!(!version_tags_match("", "1.9.0"));
    }

    #[test]
    fn rollback_third_party_update_restores_bak_and_removes_backup() {
        let dir = std::env::temp_dir().join(format!("coolview-rb-test-{}", temp_nonce()));
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("demo-1.0.AppImage");
        let bak = rollback_backup_path_for(&target);
        fs::write(&target, b"broken-v2-binary").unwrap();
        fs::write(&bak, b"working-v1-binary").unwrap();

        let item = ThirdPartySoftwareItem {
            id: "test-rb".into(),
            name: "Demo".into(),
            source: ThirdPartySource::LocalAppImage,
            target_kind: TrackedTargetKind::AppImage,
            github_repo: Some("demo/demo".into()),
            current_version: Some("2.0.0".into()),
            latest_version: Some("2.0.0".into()),
            local_path: Some(target.clone()),
            package_name: None,
            desktop_file: None,
            status: ThirdPartyUpdateStatus::UpToDate,
            asset_name: None,
            asset_format: None,
            asset_size_bytes: None,
            download_url: None,
            sha256_url: None,
            release_url: None,
            release_notes_summary: None,
            from_cache: false,
            can_auto_update: false,
            managed_app_id: None,
            tracked_id: None,
            has_rollback_backup: true,
            ignored_version: None,
            include_prerelease: false,
            asset_pattern: None,
            rule_id: None,
            provider_badge: None,
        };

        assert!(has_rollback_backup(Some(&target)));
        let msg = rollback_third_party_update(&item).expect("rollback should succeed");
        assert!(msg.contains("Rolled back Demo"));
        assert_eq!(fs::read(&target).unwrap(), b"working-v1-binary");
        assert!(!bak.exists());
        assert!(!has_rollback_backup(Some(&target)));

        // Second rollback without .bak must fail cleanly
        assert!(rollback_third_party_update(&item).is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
