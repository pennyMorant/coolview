//! System repository package manager discovery (APT / DNF / Pacman),
//! upgradable package checking, dry-run removal impact preview, and
//! three-tier safety risk classification.

#[cfg(target_os = "linux")]
use std::collections::{HashMap, HashSet};
#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::apps::is_protected_package;

/// Native Linux system package manager detected on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SystemPkgManagerKind {
    Apt,
    Dnf,
    Pacman,
    Unknown,
}

impl SystemPkgManagerKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Apt => "APT",
            Self::Dnf => "DNF",
            Self::Pacman => "Pacman",
            Self::Unknown => "Unknown",
        }
    }
}

/// Three-tier uninstall safety classification for system packages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageRiskLevel {
    /// Standard user package; normal confirmation with dry-run preview.
    Normal,
    /// Important system/desktop/network/driver component, or cascading removal (>5 packages).
    /// Allowed to uninstall after explicit warning & risk acknowledgement.
    Warning,
    /// Core unbreakable OS package (glibc, systemd, dpkg/apt/pacman, current kernel, coolview).
    /// Blocked from one-click removal; copy-command escape hatch only.
    CriticalLocked,
}

/// Metadata for an installed system-repository package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemPackageInfo {
    pub name: String,
    pub version: String,
    pub summary: String,
    pub size_bytes: u64,
    pub is_manual: bool,
    pub risk: PackageRiskLevel,
    pub upgradable_to: Option<String>,
}

/// Metadata for a system package that has an available upgrade in system repositories.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpgradablePackage {
    pub name: String,
    pub current_version: String,
    pub target_version: String,
    pub is_kernel_or_driver: bool,
}

/// Full snapshot of system repository packages and pending upgrades.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemPackageReport {
    pub manager: SystemPkgManagerKind,
    pub is_kde_neon: bool,
    pub packages: Vec<SystemPackageInfo>,
    pub upgradable: Vec<UpgradablePackage>,
    pub manual_count: usize,
    pub total_count: usize,
    pub scanned_at_unix: u64,
    pub upgrade_command_preview: String,
    pub upgrade_full_command_preview: String,
}

/// Dry-run impact preview returned before removing a system package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovalImpactPreview {
    pub package_name: String,
    pub risk: PackageRiskLevel,
    pub affected_packages: Vec<String>,
    pub command_preview: String,
    pub warning_reason: Option<String>,
}

const WARNING_EXACT: &[&str] = &[
    "plasma-workspace",
    "sddm",
    "gdm3",
    "lightdm",
    "pipewire",
    "wireplumber",
    "pulseaudio",
    "bluez",
    "cups",
    "fcitx5",
    "ibus",
    "ufw",
    "firewalld",
    "openssh-server",
    "openssh-client",
    "xdg-desktop-portal",
    "xdg-desktop-portal-kde",
    "xdg-desktop-portal-gtk",
    "flatpak",
    "snapd",
    "docker-ce",
    "docker.io",
    "podman",
    "mesa-vulkan-drivers",
    "xwayland",
];

const WARNING_PREFIXES: &[&str] = &[
    "plasma-",
    "kde-",
    "kwin-",
    "sddm-",
    "gnome-",
    "pipewire-",
    "nvidia-",
    "xserver-",
    "network-manager",
    "networkmanager",
    "fcitx5-",
    "ibus-",
    "mesa-",
    "vulkan-",
    "linux-modules",
    "firmware-",
    "intel-microcode",
    "amd64-microcode",
];

/// Returns `true` if upgrading this package typically benefits from a system reboot.
pub fn is_kernel_or_driver_package(pkg: &str) -> bool {
    let lower = pkg.trim().to_ascii_lowercase();
    lower.starts_with("linux-image")
        || lower.starts_with("linux-headers")
        || lower.starts_with("linux-modules")
        || lower == "linux"
        || lower == "linux-lts"
        || lower == "linux-zen"
        || lower == "kernel"
        || lower == "kernel-core"
        || lower.starts_with("nvidia-")
        || lower.starts_with("mesa-")
        || lower.starts_with("amdgpu")
        || lower.starts_with("systemd")
        || lower.starts_with("libc6")
        || lower == "glibc"
}

/// Classify a system package into `Normal`, `Warning`, or `CriticalLocked`.
pub fn classify_package_risk(
    pkg_name: &str,
    running_kernel_release: Option<&str>,
) -> PackageRiskLevel {
    let lower = pkg_name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return PackageRiskLevel::Normal;
    }

    if let Some(krel) = running_kernel_release {
        let krel_lower = krel.trim().to_ascii_lowercase();
        if !krel_lower.is_empty()
            && (lower == format!("linux-image-{krel_lower}")
                || lower == format!("linux-modules-{krel_lower}")
                || lower == format!("kernel-core-{krel_lower}"))
        {
            return PackageRiskLevel::CriticalLocked;
        }
    }

    // Core unbreakable packages (glibc, systemd, package managers, bootloader, coolview).
    if is_protected_package(&lower) {
        // Desktop shells & network manager can be downgraded from CriticalLocked to Warning
        // only when they aren't core init/libc/pkgmgr, keeping init/pkgmgr strictly locked.
        let is_downgradable_warning = matches!(
            lower.as_str(),
            "network-manager" | "networkmanager" | "flatpak" | "snapd" | "openssh"
        ) || lower.starts_with("plasma-desktop")
            || lower.starts_with("gnome-shell")
            || lower.starts_with("gnome-session")
            || lower.starts_with("kwin");
        if is_downgradable_warning {
            return PackageRiskLevel::Warning;
        }
        return PackageRiskLevel::CriticalLocked;
    }

    if WARNING_EXACT.contains(&lower.as_str())
        || WARNING_PREFIXES.iter().any(|p| lower.starts_with(p))
    {
        return PackageRiskLevel::Warning;
    }

    PackageRiskLevel::Normal
}

/// Build the `(program, args)` command pair for one-click full system upgrade.
pub fn build_system_upgrade_command(
    manager: SystemPkgManagerKind,
    is_kde_neon: bool,
    full_upgrade: bool,
    has_pkcon: bool,
) -> (String, Vec<String>) {
    match manager {
        SystemPkgManagerKind::Apt => {
            if is_kde_neon && has_pkcon {
                (
                    "pkexec".to_string(),
                    vec![
                        "sh".to_string(),
                        "-c".to_string(),
                        "pkcon refresh && pkcon update -y".to_string(),
                    ],
                )
            } else if is_kde_neon || full_upgrade {
                (
                    "pkexec".to_string(),
                    vec![
                        "sh".to_string(),
                        "-c".to_string(),
                        "apt-get update && DEBIAN_FRONTEND=noninteractive apt-get full-upgrade -y"
                            .to_string(),
                    ],
                )
            } else {
                (
                    "pkexec".to_string(),
                    vec![
                        "sh".to_string(),
                        "-c".to_string(),
                        "apt-get update && DEBIAN_FRONTEND=noninteractive apt-get upgrade -y"
                            .to_string(),
                    ],
                )
            }
        }
        SystemPkgManagerKind::Dnf => (
            "pkexec".to_string(),
            vec!["dnf".to_string(), "upgrade".to_string(), "-y".to_string()],
        ),
        SystemPkgManagerKind::Pacman => (
            "pkexec".to_string(),
            vec![
                "pacman".to_string(),
                "-Syu".to_string(),
                "--noconfirm".to_string(),
            ],
        ),
        SystemPkgManagerKind::Unknown => (String::new(), Vec::new()),
    }
}

/// Format a human-readable shell preview string from `(program, args)`.
pub fn format_command_preview(program: &str, args: &[String]) -> String {
    if program.is_empty() {
        return String::new();
    }
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(program.to_string());
    for arg in args {
        if arg.contains(' ') {
            parts.push(format!("\"{arg}\""));
        } else {
            parts.push(arg.clone());
        }
    }
    parts.join(" ")
}

/// Build the `(program, args)` command pair for removing a single system package.
pub fn build_system_remove_command(
    manager: SystemPkgManagerKind,
    pkg: &str,
    purge: bool,
) -> (String, Vec<String>) {
    let pkg = pkg.trim().to_string();
    match manager {
        SystemPkgManagerKind::Apt => (
            "pkexec".to_string(),
            vec![
                "apt-get".to_string(),
                if purge { "purge" } else { "remove" }.to_string(),
                "-y".to_string(),
                pkg,
            ],
        ),
        SystemPkgManagerKind::Dnf => (
            "pkexec".to_string(),
            vec![
                "dnf".to_string(),
                "remove".to_string(),
                "-y".to_string(),
                pkg,
            ],
        ),
        SystemPkgManagerKind::Pacman => (
            "pkexec".to_string(),
            vec![
                "pacman".to_string(),
                if purge { "-Rns" } else { "-Rs" }.to_string(),
                "--noconfirm".to_string(),
                pkg,
            ],
        ),
        SystemPkgManagerKind::Unknown => (String::new(), Vec::new()),
    }
}

/// Parse `apt list --upgradable` stdout into `UpgradablePackage` records.
pub fn parse_apt_upgradable_lines(stdout: &str) -> Vec<UpgradablePackage> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("Listing") {
            continue;
        }
        // Format: `firefox/noble-updates 137.0+build1-0ubuntu0.24.04.1 amd64 [upgradable from: 136.0.1-1]`
        let Some((name_part, rest)) = trimmed.split_once('/') else {
            continue;
        };
        let name = name_part.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let mut tokens = rest.split_whitespace();
        let _suite = tokens.next();
        let target_version = tokens.next().unwrap_or("—").to_string();
        let current_version = trimmed
            .split_once("upgradable from:")
            .and_then(|(_, after)| after.split(']').next())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("—")
            .to_string();
        let is_kernel_or_driver = is_kernel_or_driver_package(&name);
        out.push(UpgradablePackage {
            name,
            current_version,
            target_version,
            is_kernel_or_driver,
        });
    }
    out
}

/// Parse `pacman -Qu` stdout into `UpgradablePackage` records.
pub fn parse_pacman_qu_lines(stdout: &str) -> Vec<UpgradablePackage> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        // Format: `pkg 1.0-1 -> 1.1-1`
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 4 && parts[2] == "->" {
            let name = parts[0].to_string();
            let is_kernel_or_driver = is_kernel_or_driver_package(&name);
            out.push(UpgradablePackage {
                name,
                current_version: parts[1].to_string(),
                target_version: parts[3].to_string(),
                is_kernel_or_driver,
            });
        }
    }
    out
}

/// Parse `apt-get -s remove <pkg>` stdout to collect every package that would be removed.
pub fn parse_apt_simulate_remove_output(stdout: &str) -> Vec<String> {
    let mut affected = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        // Format: `Remv firefox [136.0.1-1]` or `Purg firefox [136.0.1-1]`
        if let Some(rest) = trimmed
            .strip_prefix("Remv ")
            .or_else(|| trimmed.strip_prefix("Purg "))
            && let Some(pkg) = rest.split_whitespace().next()
        {
            let pkg_clean = pkg.split(':').next().unwrap_or(pkg).trim();
            if !pkg_clean.is_empty() && !affected.iter().any(|p| p == pkg_clean) {
                affected.push(pkg_clean.to_string());
            }
        }
    }
    affected
}

/// Scan installed system repository packages and pending upgrades.
pub fn scan_system_packages_with_mode(force_mock: bool) -> SystemPackageReport {
    if force_mock {
        return mock_system_package_report();
    }

    #[cfg(target_os = "linux")]
    {
        scan_linux_system_packages()
    }

    #[cfg(not(target_os = "linux"))]
    {
        mock_system_package_report()
    }
}

/// Preview the exact removal impact (dry-run affected packages + upgraded risk level) for `pkg`.
pub fn preview_system_package_removal(
    manager: SystemPkgManagerKind,
    pkg: &str,
    purge: bool,
    force_mock: bool,
) -> RemovalImpactPreview {
    let (prog, args) = build_system_remove_command(manager, pkg, purge);
    let command_preview = format_command_preview(&prog, &args);

    if force_mock || cfg!(not(target_os = "linux")) {
        return mock_removal_preview(pkg, command_preview);
    }

    #[cfg(target_os = "linux")]
    {
        linux_preview_system_package_removal(manager, pkg, purge, command_preview)
    }

    #[cfg(not(target_os = "linux"))]
    {
        unreachable!()
    }
}

#[cfg(target_os = "linux")]
fn which_cmd(name: &str) -> Option<PathBuf> {
    for fixed in [format!("/usr/bin/{name}"), format!("/bin/{name}")] {
        let p = PathBuf::from(fixed);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in path_var.split(':') {
            let cand = PathBuf::from(dir).join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn detect_is_kde_neon() -> bool {
    let Ok(raw) = std::fs::read_to_string("/etc/os-release") else {
        return false;
    };
    let lower = raw.to_ascii_lowercase();
    lower.contains("id=neon") || lower.contains("id=\"neon\"") || lower.contains("kde neon")
}

#[cfg(target_os = "linux")]
fn running_kernel_release() -> Option<String> {
    Command::new("uname")
        .arg("-r")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(target_os = "linux")]
fn detect_system_pkg_manager() -> SystemPkgManagerKind {
    if which_cmd("dpkg-query").is_some() && which_cmd("apt-get").is_some() {
        return SystemPkgManagerKind::Apt;
    }
    if which_cmd("dnf").is_some() && which_cmd("rpm").is_some() {
        return SystemPkgManagerKind::Dnf;
    }
    if which_cmd("pacman").is_some() {
        return SystemPkgManagerKind::Pacman;
    }
    SystemPkgManagerKind::Unknown
}

#[cfg(target_os = "linux")]
fn scan_linux_system_packages() -> SystemPackageReport {
    let manager = detect_system_pkg_manager();
    let is_kde_neon = detect_is_kde_neon();
    let has_pkcon = which_cmd("pkcon").is_some();
    let krel = running_kernel_release();

    let (up_prog, up_args) = build_system_upgrade_command(manager, is_kde_neon, false, has_pkcon);
    let (up_full_prog, up_full_args) =
        build_system_upgrade_command(manager, is_kde_neon, true, has_pkcon);
    let upgrade_command_preview = format_command_preview(&up_prog, &up_args);
    let upgrade_full_command_preview = format_command_preview(&up_full_prog, &up_full_args);

    let (mut packages, upgradable) = match manager {
        SystemPkgManagerKind::Apt => scan_apt_packages(krel.as_deref()),
        SystemPkgManagerKind::Pacman => scan_pacman_packages(krel.as_deref()),
        SystemPkgManagerKind::Dnf => scan_dnf_packages(krel.as_deref()),
        SystemPkgManagerKind::Unknown => (Vec::new(), Vec::new()),
    };

    let upgradable_map: HashMap<&str, &str> = upgradable
        .iter()
        .map(|u| (u.name.as_str(), u.target_version.as_str()))
        .collect();
    for pkg in &mut packages {
        if let Some(target) = upgradable_map.get(pkg.name.as_str()) {
            pkg.upgradable_to = Some((*target).to_string());
        }
    }

    packages.sort_by(|a, b| {
        b.upgradable_to
            .is_some()
            .cmp(&a.upgradable_to.is_some())
            .then_with(|| b.is_manual.cmp(&a.is_manual))
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
    });

    let manual_count = packages.iter().filter(|p| p.is_manual).count();
    let total_count = packages.len();
    let scanned_at_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    SystemPackageReport {
        manager,
        is_kde_neon,
        packages,
        upgradable,
        manual_count,
        total_count,
        scanned_at_unix,
        upgrade_command_preview,
        upgrade_full_command_preview,
    }
}

#[cfg(target_os = "linux")]
fn scan_apt_packages(krel: Option<&str>) -> (Vec<SystemPackageInfo>, Vec<UpgradablePackage>) {
    let mut manual_set: HashSet<String> = HashSet::new();
    if let Some(apt_mark) = which_cmd("apt-mark")
        && let Ok(out) = Command::new(apt_mark).arg("showmanual").output()
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                manual_set.insert(trimmed.to_string());
            }
        }
    }

    let mut packages = Vec::new();
    if let Some(dpkg_query) = which_cmd("dpkg-query")
        && let Ok(out) = Command::new(dpkg_query)
            .args([
                "-W",
                "-f=${db:Status-Abbrev}\t${Package}\t${Version}\t${Installed-Size}\t${binary:Summary}\n",
            ])
            .output()
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 4 || !cols[0].starts_with("ii") {
                continue;
            }
            let name = cols[1].trim().to_string();
            if name.is_empty() {
                continue;
            }
            let version = cols[2].trim().to_string();
            let size_bytes = cols[3]
                .trim()
                .parse::<u64>()
                .unwrap_or(0)
                .saturating_mul(1024);
            let summary = cols.get(4).map(|s| s.trim()).unwrap_or("").to_string();
            let is_manual = manual_set.contains(&name);
            let risk = classify_package_risk(&name, krel);
            packages.push(SystemPackageInfo {
                name,
                version,
                summary,
                size_bytes,
                is_manual,
                risk,
                upgradable_to: None,
            });
        }
    }

    let upgradable = which_cmd("apt")
        .and_then(|apt| {
            Command::new(apt)
                .args(["list", "--upgradable"])
                .output()
                .ok()
        })
        .map(|out| parse_apt_upgradable_lines(&String::from_utf8_lossy(&out.stdout)))
        .unwrap_or_default();

    (packages, upgradable)
}

#[cfg(target_os = "linux")]
fn scan_pacman_packages(krel: Option<&str>) -> (Vec<SystemPackageInfo>, Vec<UpgradablePackage>) {
    let Some(pacman) = which_cmd("pacman") else {
        return (Vec::new(), Vec::new());
    };
    let mut manual_set: HashSet<String> = HashSet::new();
    if let Ok(out) = Command::new(&pacman).args(["-Qeq"]).output()
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                manual_set.insert(trimmed.to_string());
            }
        }
    }

    let mut packages = Vec::new();
    if let Ok(out) = Command::new(&pacman).arg("-Q").output()
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let mut parts = line.split_whitespace();
            let Some(name) = parts.next() else {
                continue;
            };
            let version = parts.next().unwrap_or("—").to_string();
            let is_manual = manual_set.contains(name);
            let risk = classify_package_risk(name, krel);
            packages.push(SystemPackageInfo {
                name: name.to_string(),
                version,
                summary: String::new(),
                size_bytes: 0,
                is_manual,
                risk,
                upgradable_to: None,
            });
        }
    }

    let upgradable = Command::new(&pacman)
        .arg("-Qu")
        .output()
        .ok()
        .map(|out| parse_pacman_qu_lines(&String::from_utf8_lossy(&out.stdout)))
        .unwrap_or_default();

    (packages, upgradable)
}

#[cfg(target_os = "linux")]
fn scan_dnf_packages(krel: Option<&str>) -> (Vec<SystemPackageInfo>, Vec<UpgradablePackage>) {
    let mut manual_set: HashSet<String> = HashSet::new();
    if let Some(dnf) = which_cmd("dnf")
        && let Ok(out) = Command::new(&dnf)
            .args(["repoquery", "--userinstalled", "--qf", "%{name}\n"])
            .output()
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                manual_set.insert(trimmed.to_string());
            }
        }
    }

    let mut packages = Vec::new();
    if let Some(rpm) = which_cmd("rpm")
        && let Ok(out) = Command::new(rpm)
            .args([
                "-qa",
                "--qf",
                "%{NAME}\t%{VERSION}-%{RELEASE}\t%{SIZE}\t%{SUMMARY}\n",
            ])
            .output()
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 3 {
                continue;
            }
            let name = cols[0].trim().to_string();
            if name.is_empty() {
                continue;
            }
            let version = cols[1].trim().to_string();
            let size_bytes = cols[2].trim().parse::<u64>().unwrap_or(0);
            let summary = cols.get(3).map(|s| s.trim()).unwrap_or("").to_string();
            let is_manual = manual_set.contains(&name);
            let risk = classify_package_risk(&name, krel);
            packages.push(SystemPackageInfo {
                name,
                version,
                summary,
                size_bytes,
                is_manual,
                risk,
                upgradable_to: None,
            });
        }
    }

    let mut upgradable = Vec::new();
    if let Some(dnf) = which_cmd("dnf")
        && let Ok(out) = Command::new(dnf).args(["check-update", "-q"]).output()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 && parts[0].contains('.') {
                let name = parts[0]
                    .rsplit_once('.')
                    .map(|(n, _)| n)
                    .unwrap_or(parts[0])
                    .to_string();
                let is_kernel_or_driver = is_kernel_or_driver_package(&name);
                upgradable.push(UpgradablePackage {
                    name,
                    current_version: "—".to_string(),
                    target_version: parts[1].to_string(),
                    is_kernel_or_driver,
                });
            }
        }
    }

    (packages, upgradable)
}

#[cfg(target_os = "linux")]
fn linux_preview_system_package_removal(
    manager: SystemPkgManagerKind,
    pkg: &str,
    purge: bool,
    command_preview: String,
) -> RemovalImpactPreview {
    let krel = running_kernel_release();
    let mut risk = classify_package_risk(pkg, krel.as_deref());
    let mut affected = Vec::new();

    match manager {
        SystemPkgManagerKind::Apt => {
            if let Some(apt_get) = which_cmd("apt-get")
                && let Ok(out) = Command::new(apt_get)
                    .args(["-s", if purge { "purge" } else { "remove" }, pkg])
                    .output()
            {
                affected = parse_apt_simulate_remove_output(&String::from_utf8_lossy(&out.stdout));
            }
        }
        SystemPkgManagerKind::Pacman => {
            if let Some(pacman) = which_cmd("pacman")
                && let Ok(out) = Command::new(pacman)
                    .args([
                        if purge { "-Rnsp" } else { "-Rsp" },
                        "--print-format",
                        "%n",
                        pkg,
                    ])
                    .output()
                && out.status.success()
            {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    let t = line.trim();
                    if !t.is_empty() {
                        affected.push(t.to_string());
                    }
                }
            }
        }
        SystemPkgManagerKind::Dnf | SystemPkgManagerKind::Unknown => {}
    }

    if affected.is_empty() {
        affected.push(pkg.to_string());
    }

    let mut warning_reason = None;
    if risk == PackageRiskLevel::CriticalLocked {
        warning_reason = Some(format!(
            "'{pkg}' is a core OS package; removing it can render the system unbootable."
        ));
    } else if affected.len() > 5 {
        risk = PackageRiskLevel::Warning;
        warning_reason = Some(format!(
            "Removing '{pkg}' will cascade and remove {} packages.",
            affected.len()
        ));
    } else if risk == PackageRiskLevel::Warning {
        warning_reason = Some(format!(
            "'{pkg}' is a system/desktop component; removing it may disrupt desktop or network features."
        ));
    }

    RemovalImpactPreview {
        package_name: pkg.to_string(),
        risk,
        affected_packages: affected,
        command_preview,
        warning_reason,
    }
}

fn mock_removal_preview(pkg: &str, command_preview: String) -> RemovalImpactPreview {
    let risk = classify_package_risk(pkg, Some("6.8.0-52-generic"));
    let (affected, warning_reason) = match risk {
        PackageRiskLevel::CriticalLocked => (
            vec![pkg.to_string()],
            Some(format!(
                "'{pkg}' is a core OS package; removing it can render the system unbootable."
            )),
        ),
        PackageRiskLevel::Warning => (
            vec![
                pkg.to_string(),
                "plasma-desktop".to_string(),
                "kde-plasma-desktop".to_string(),
                "sddm-theme-breeze".to_string(),
                "kwin-wayland".to_string(),
                "kscreen".to_string(),
            ],
            Some(format!(
                "Removing '{pkg}' will cascade and affect desktop or network components (6 packages)."
            )),
        ),
        PackageRiskLevel::Normal => (vec![pkg.to_string()], None),
    };
    RemovalImpactPreview {
        package_name: pkg.to_string(),
        risk,
        affected_packages: affected,
        command_preview,
        warning_reason,
    }
}

fn mock_system_package_report() -> SystemPackageReport {
    let upgradable = vec![
        UpgradablePackage {
            name: "firefox".to_string(),
            current_version: "136.0.1-1".to_string(),
            target_version: "137.0.0-1".to_string(),
            is_kernel_or_driver: false,
        },
        UpgradablePackage {
            name: "plasma-workspace".to_string(),
            current_version: "6.3.2-0zneon".to_string(),
            target_version: "6.3.3-0zneon".to_string(),
            is_kernel_or_driver: false,
        },
        UpgradablePackage {
            name: "linux-image-6.8.0-53-generic".to_string(),
            current_version: "6.8.0-52.53".to_string(),
            target_version: "6.8.0-53.54".to_string(),
            is_kernel_or_driver: true,
        },
    ];
    let packages = vec![
        SystemPackageInfo {
            name: "firefox".to_string(),
            version: "136.0.1-1".to_string(),
            summary: "Safe and easy web browser from Mozilla".to_string(),
            size_bytes: 268_435_456,
            is_manual: true,
            risk: PackageRiskLevel::Normal,
            upgradable_to: Some("137.0.0-1".to_string()),
        },
        SystemPackageInfo {
            name: "plasma-workspace".to_string(),
            version: "6.3.2-0zneon".to_string(),
            summary: "KDE Plasma Workspace desktop shell and services".to_string(),
            size_bytes: 94_371_840,
            is_manual: true,
            risk: PackageRiskLevel::Warning,
            upgradable_to: Some("6.3.3-0zneon".to_string()),
        },
        SystemPackageInfo {
            name: "htop".to_string(),
            version: "3.3.0-4build1".to_string(),
            summary: "Interactive processes viewer".to_string(),
            size_bytes: 412_672,
            is_manual: true,
            risk: PackageRiskLevel::Normal,
            upgradable_to: None,
        },
        SystemPackageInfo {
            name: "network-manager".to_string(),
            version: "1.46.0-1ubuntu2".to_string(),
            summary: "Network management framework (daemon and userspace tools)".to_string(),
            size_bytes: 16_777_216,
            is_manual: true,
            risk: PackageRiskLevel::Warning,
            upgradable_to: None,
        },
        SystemPackageInfo {
            name: "systemd".to_string(),
            version: "255.4-1ubuntu8".to_string(),
            summary: "System and service manager".to_string(),
            size_bytes: 21_495_808,
            is_manual: false,
            risk: PackageRiskLevel::CriticalLocked,
            upgradable_to: None,
        },
        SystemPackageInfo {
            name: "libc6".to_string(),
            version: "2.39-0ubuntu8".to_string(),
            summary: "GNU C Library: Shared libraries".to_string(),
            size_bytes: 14_680_064,
            is_manual: false,
            risk: PackageRiskLevel::CriticalLocked,
            upgradable_to: None,
        },
    ];
    let manual_count = packages.iter().filter(|p| p.is_manual).count();
    let total_count = packages.len();
    let (up_p, up_a) = build_system_upgrade_command(SystemPkgManagerKind::Apt, true, false, true);
    let (up_fp, up_fa) = build_system_upgrade_command(SystemPkgManagerKind::Apt, true, true, false);
    SystemPackageReport {
        manager: SystemPkgManagerKind::Apt,
        is_kde_neon: true,
        packages,
        upgradable,
        manual_count,
        total_count,
        scanned_at_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        upgrade_command_preview: format_command_preview(&up_p, &up_a),
        upgrade_full_command_preview: format_command_preview(&up_fp, &up_fa),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_tier_risk_classification_separates_normal_warning_and_critical() {
        assert_eq!(
            classify_package_risk("htop", Some("6.8.0-52-generic")),
            PackageRiskLevel::Normal
        );
        assert_eq!(
            classify_package_risk("plasma-workspace", Some("6.8.0-52-generic")),
            PackageRiskLevel::Warning
        );
        assert_eq!(
            classify_package_risk("network-manager", Some("6.8.0-52-generic")),
            PackageRiskLevel::Warning
        );
        assert_eq!(
            classify_package_risk("systemd", Some("6.8.0-52-generic")),
            PackageRiskLevel::CriticalLocked
        );
        assert_eq!(
            classify_package_risk("libc6", Some("6.8.0-52-generic")),
            PackageRiskLevel::CriticalLocked
        );
        assert_eq!(
            classify_package_risk("linux-image-6.8.0-52-generic", Some("6.8.0-52-generic")),
            PackageRiskLevel::CriticalLocked
        );
    }

    #[test]
    fn parses_apt_upgradable_and_simulate_remove_outputs() {
        let apt_list = "\
Listing... Done
firefox/noble-updates 137.0+build1 amd64 [upgradable from: 136.0.1-1]
linux-image-6.8.0-53-generic/noble-security 6.8.0-53.54 amd64 [upgradable from: 6.8.0-52.53]
";
        let ups = parse_apt_upgradable_lines(apt_list);
        assert_eq!(ups.len(), 2);
        assert_eq!(ups[0].name, "firefox");
        assert_eq!(ups[0].current_version, "136.0.1-1");
        assert_eq!(ups[0].target_version, "137.0+build1");
        assert!(!ups[0].is_kernel_or_driver);
        assert!(ups[1].is_kernel_or_driver);

        let sim = "\
Reading package lists...
The following packages will be REMOVED:
  plasma-workspace sddm
Remv plasma-workspace [6.3.2]
Remv sddm:amd64 [0.21.0]
";
        let affected = parse_apt_simulate_remove_output(sim);
        assert_eq!(affected, vec!["plasma-workspace", "sddm"]);
    }

    #[test]
    fn kde_neon_prefers_pkcon_or_full_upgrade_command() {
        let (p1, a1) = build_system_upgrade_command(SystemPkgManagerKind::Apt, true, false, true);
        let cmd1 = format_command_preview(&p1, &a1);
        assert!(cmd1.contains("pkcon update -y"));

        let (p2, a2) = build_system_upgrade_command(SystemPkgManagerKind::Apt, true, false, false);
        let cmd2 = format_command_preview(&p2, &a2);
        assert!(cmd2.contains("apt-get full-upgrade -y"));

        let (p3, a3) = build_system_upgrade_command(SystemPkgManagerKind::Apt, false, false, false);
        let cmd3 = format_command_preview(&p3, &a3);
        assert!(cmd3.contains("apt-get upgrade -y"));
    }
}
