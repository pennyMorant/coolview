use serde::{Deserialize, Serialize};

/// Three-tier uninstall safety classification for system repository packages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageRiskTier {
    Normal,
    Warning,
    CriticalLocked,
}

/// Returns true if the package is a Linux kernel, GPU driver, or core firmware/init component
/// whose upgrade should trigger a reboot reminder.
pub fn is_kernel_or_driver_pkg(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("linux-image-")
        || lower.starts_with("linux-headers-")
        || lower.starts_with("linux-modules-")
        || lower == "linux"
        || lower == "linux-lts"
        || lower == "linux-zen"
        || lower.starts_with("kernel")
        || lower.starts_with("nvidia-")
        || lower.starts_with("xserver-xorg-video-")
        || lower.starts_with("mesa")
        || lower.starts_with("libgl")
        || lower.starts_with("firmware-")
        || lower == "linux-firmware"
        || lower == "systemd"
        || lower == "dbus"
}

const CRITICAL_EXACT: &[&str] = &[
    "systemd",
    "systemd-sysv",
    "libc6",
    "glibc",
    "apt",
    "dpkg",
    "dnf",
    "rpm",
    "pacman",
    "sudo",
    "polkitd",
    "policykit-1",
    "polkit",
    "dbus",
    "dbus-broker",
    "openssh-server",
    "bash",
    "coreutils",
    "util-linux",
    "init",
    "base-files",
    "base",
    "filesystem",
    "mount",
    "login",
    "passwd",
    "ca-certificates",
];

const CRITICAL_PREFIXES: &[&str] = &[
    "grub-",
    "grub2-",
    "shim-",
    "systemd-",
    "libsystemd",
    "libpam",
    "libssl",
    "libcrypto",
    "libapt-pkg",
];

const WARNING_PREFIXES: &[&str] = &[
    "plasma-",
    "kde-",
    "kwin",
    "sddm",
    "gdm",
    "gnome-shell",
    "mutter",
    "xserver-xorg",
    "xorg",
    "wayland",
    "pipewire",
    "wireplumber",
    "pulseaudio",
    "network-manager",
    "networkmanager",
    "nvidia-",
    "mesa",
    "libgl",
    "libvulkan",
    "linux-image-",
    "linux-headers-",
    "linux-firmware",
    "firmware-",
    "flatpak",
    "snapd",
    "docker",
    "containerd",
    "qemu-",
    "libvirt",
    "bluez",
    "cups",
    "ufw",
    "firewalld",
];

/// Classify a system package into `Normal`, `Warning`, or `CriticalLocked`.
/// Automatically protects the currently running kernel (`linux-image-<uname -r>`),
/// and escalates to `Warning` if dry-run removal affects more than 5 packages.
pub fn classify_system_package_risk(
    pkg_name: &str,
    running_kernel: Option<&str>,
    affected_count: usize,
) -> (PackageRiskTier, Option<&'static str>) {
    let lower = pkg_name.trim().to_ascii_lowercase();

    if let Some(kernel) = running_kernel
        && !kernel.trim().is_empty()
    {
        let k = kernel.trim().to_ascii_lowercase();
        if lower == format!("linux-image-{k}")
            || lower == format!("linux-modules-{k}")
            || lower == format!("kernel-core-{k}")
        {
            return (
                PackageRiskTier::CriticalLocked,
                Some("Currently running Linux kernel — removal locked for safety"),
            );
        }
    }

    if CRITICAL_EXACT.contains(&lower.as_str())
        || CRITICAL_PREFIXES.iter().any(|p| lower.starts_with(p))
    {
        return (
            PackageRiskTier::CriticalLocked,
            Some("Core operating system component — removal locked in UI"),
        );
    }

    if WARNING_PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return (
            PackageRiskTier::Warning,
            Some(
                "Desktop, driver, or system service component — removing may break GUI or hardware",
            ),
        );
    }

    if affected_count > 5 {
        return (
            PackageRiskTier::Warning,
            Some("Dry-run removal affects more than 5 dependent packages"),
        );
    }

    (PackageRiskTier::Normal, None)
}
