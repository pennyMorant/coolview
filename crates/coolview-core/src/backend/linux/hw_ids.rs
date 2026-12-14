//! Zero-root Linux hardware model identification via `amdgpu.ids`, `pci.ids`, `usb.ids`,
//! built-in modern GPU tables, DMI/EDAC sysfs, and one-time startup caching.

#[cfg(unix)]
use std::collections::HashMap;
use std::collections::{BTreeMap, HashSet};
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::path::{Path, PathBuf};

use crate::backend::linux::parsers::parse_thp_enabled;
use crate::model::{GpuSnapshot, MemoryDimmInfo};

/// Normalizes a hex ID string (e.g. `"0x1002"`, `"7550"`, `"0xC0"`) into an integer.
fn parse_hex_id(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if hex.is_empty() {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// Collapses runs of ASCII whitespace into single spaces and trims ends.
pub fn collapse_whitespace(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Filters out common firmware/OEM placeholder strings from DMI sysfs fields.
pub fn clean_dmi_string(raw: &str) -> Option<String> {
    let cleaned = collapse_whitespace(raw);
    if cleaned.is_empty() {
        return None;
    }
    let lower = cleaned.to_ascii_lowercase();
    const PLACEHOLDERS: &[&str] = &[
        "to be filled by o.e.m.",
        "to be filled by o.e.m",
        "default string",
        "system product name",
        "system manufacturer",
        "system version",
        "base board product name",
        "not specified",
        "none",
        "n/a",
        "tbd",
        "o.e.m.",
        "unknown",
        "0",
    ];
    if PLACEHOLDERS.contains(&lower.as_str()) {
        return None;
    }
    Some(cleaned)
}

/// Parses Linux sysfs CPU cache size strings such as `"32768K"`, `"64M"`, or `"1G"`.
pub fn parse_cache_size_bytes(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let split_idx = trimmed
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(trimmed.len());
    if split_idx == 0 {
        return None;
    }
    let num = trimmed[..split_idx].parse::<u64>().ok()?;
    let unit = trimmed[split_idx..].trim().to_ascii_uppercase();
    match unit.as_str() {
        "" | "B" => Some(num),
        "K" | "KB" | "KIB" => Some(num.saturating_mul(1024)),
        "M" | "MB" | "MIB" => Some(num.saturating_mul(1024 * 1024)),
        "G" | "GB" | "GIB" => Some(num.saturating_mul(1024 * 1024 * 1024)),
        _ => None,
    }
}

/// Normalizes Linux EDAC `mem_type` strings (e.g. `"Unbuffered-DDR5"`) into a concise spec.
pub fn normalize_edac_mem_type(raw: &str) -> Option<&'static str> {
    let upper = raw.trim().to_ascii_uppercase();
    if upper.contains("LPDDR5X") {
        Some("LPDDR5X")
    } else if upper.contains("LPDDR5") {
        Some("LPDDR5")
    } else if upper.contains("LPDDR4X") {
        Some("LPDDR4X")
    } else if upper.contains("LPDDR4") {
        Some("LPDDR4")
    } else if upper.contains("DDR5") {
        Some("DDR5")
    } else if upper.contains("DDR4") {
        Some("DDR4")
    } else if upper.contains("DDR3") {
        Some("DDR3")
    } else if upper.contains("DDR2") {
        Some("DDR2")
    } else {
        None
    }
}

/// Human-friendly label for virtual Linux network interfaces.
pub fn virtual_iface_label(iface: &str) -> &'static str {
    if iface == "lo" {
        "Loopback"
    } else if iface.starts_with("docker") {
        "Docker Bridge"
    } else if iface.starts_with("br-") || iface.starts_with("virbr") {
        "Virtual Bridge"
    } else if iface.starts_with("veth") {
        "Container veth"
    } else if iface.starts_with("tailscale") {
        "Tailscale VPN"
    } else if iface.starts_with("wg") {
        "WireGuard VPN"
    } else if iface.starts_with("tun") || iface.starts_with("tap") {
        "VPN Tunnel"
    } else {
        "Virtual Interface"
    }
}

/// Parses `/usr/share/libdrm/amdgpu.ids` (`<dev_hex>,\t<rev_hex>,\t<Marketing Name>`).
///
/// Prefers an exact `(device_hex, rev_hex)` match, falling back to the first matching
/// `device_hex` entry if the exact revision is not listed.
pub fn parse_amdgpu_ids(content: &str, device_hex: &str, rev_hex: Option<&str>) -> Option<String> {
    let target_dev = parse_hex_id(device_hex)?;
    let target_rev = rev_hex.and_then(parse_hex_id);
    let mut fallback: Option<String> = None;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut cols = trimmed.splitn(3, ',');
        let Some(dev_col) = cols.next() else {
            continue;
        };
        let Some(rev_col) = cols.next() else {
            continue;
        };
        let Some(name_col) = cols.next() else {
            continue;
        };

        let Some(dev_id) = parse_hex_id(dev_col) else {
            continue;
        };
        if dev_id != target_dev {
            continue;
        }

        let name = collapse_whitespace(name_col);
        if name.is_empty() {
            continue;
        }

        if let Some(wanted_rev) = target_rev
            && parse_hex_id(rev_col) == Some(wanted_rev)
        {
            return Some(name);
        }

        if fallback.is_none() {
            fallback = Some(name);
        }
    }

    fallback
}

/// Parses `pci.ids` (`/usr/share/hwdata/pci.ids`, `/usr/share/misc/pci.ids`, `/usr/share/pci.ids`).
///
/// Supports vendor, device, and optional subsystem entries, cleaning verbose PCI database
/// strings into concise marketing names (e.g. `"AMD Radeon RX 9070 / 9070 XT"`).
pub fn parse_pci_ids(
    content: &str,
    vendor_hex: &str,
    device_hex: &str,
    subsys_vendor: Option<&str>,
    subsys_device: Option<&str>,
) -> Option<String> {
    let target_vendor = parse_hex_id(vendor_hex)?;
    let target_device = parse_hex_id(device_hex)?;
    let target_subsys = match (
        subsys_vendor.and_then(parse_hex_id),
        subsys_device.and_then(parse_hex_id),
    ) {
        (Some(sv), Some(sd)) => Some((sv, sd)),
        _ => None,
    };

    let mut in_vendor = false;
    let mut in_device = false;
    let mut vendor_name: Option<String> = None;
    let mut device_name: Option<String> = None;
    let mut subsys_name: Option<String> = None;

    for line in content.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Device classes start with "C " at the bottom of pci.ids; stop scanning PCI vendors.
        if line.starts_with("C ") {
            break;
        }

        if let Some(rest) = line.strip_prefix("\t\t") {
            if in_device
                && subsys_name.is_none()
                && let Some((want_sv, want_sd)) = target_subsys
            {
                let mut parts = rest.split_whitespace();
                let sv = parts.next().and_then(parse_hex_id);
                let sd = parts.next().and_then(parse_hex_id);
                if sv == Some(want_sv) && sd == Some(want_sd) {
                    let remainder = rest
                        .splitn(3, char::is_whitespace)
                        .nth(2)
                        .map(collapse_whitespace)
                        .unwrap_or_default();
                    if !remainder.is_empty() {
                        subsys_name = Some(remainder);
                        break;
                    }
                }
            }
        } else if let Some(rest) = line.strip_prefix('\t') {
            if !in_vendor {
                continue;
            }
            if in_device {
                // We moved past the matching device without finding a subsystem match.
                break;
            }
            if let Some((id_str, name_str)) = split_id_and_name(rest)
                && parse_hex_id(id_str) == Some(target_device)
            {
                let cleaned = collapse_whitespace(name_str);
                if !cleaned.is_empty() {
                    device_name = Some(cleaned);
                }
                in_device = true;
                if target_subsys.is_none() {
                    break;
                }
            }
        } else {
            if in_vendor {
                // Moved to the next vendor block.
                break;
            }
            if let Some((id_str, name_str)) = split_id_and_name(line)
                && parse_hex_id(id_str) == Some(target_vendor)
            {
                vendor_name = Some(collapse_whitespace(name_str));
                in_vendor = true;
            }
        }
    }

    let raw_name = subsys_name.or(device_name)?;
    Some(format_hardware_name(vendor_name.as_deref(), &raw_name))
}

/// Parses `usb.ids` (`/usr/share/hwdata/usb.ids`, `/usr/share/misc/usb.ids`).
pub fn parse_usb_ids(content: &str, vendor_hex: &str, product_hex: &str) -> Option<String> {
    let target_vendor = parse_hex_id(vendor_hex)?;
    let target_product = parse_hex_id(product_hex)?;

    let mut in_vendor = false;
    let mut vendor_name: Option<String> = None;

    for line in content.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with("C ") || line.starts_with("AT ") || line.starts_with("HID ") {
            break;
        }

        if line.starts_with("\t\t") {
            continue;
        } else if let Some(rest) = line.strip_prefix('\t') {
            if !in_vendor {
                continue;
            }
            if let Some((id_str, name_str)) = split_id_and_name(rest)
                && parse_hex_id(id_str) == Some(target_product)
            {
                let product = collapse_whitespace(name_str);
                if !product.is_empty() {
                    return Some(format_hardware_name(vendor_name.as_deref(), &product));
                }
            }
        } else {
            if in_vendor {
                break;
            }
            if let Some((id_str, name_str)) = split_id_and_name(line)
                && parse_hex_id(id_str) == Some(target_vendor)
            {
                vendor_name = Some(collapse_whitespace(name_str));
                in_vendor = true;
            }
        }
    }

    None
}

/// Built-in modern GPU fallback table for LTS distros with older `amdgpu.ids` / `pci.ids`.
pub fn builtin_gpu_name(vendor_hex: &str, device_hex: &str) -> Option<&'static str> {
    let vendor = parse_hex_id(vendor_hex)?;
    let device = parse_hex_id(device_hex)?;
    match (vendor, device) {
        // AMD RDNA 4
        (0x1002, 0x7550) => Some("AMD Radeon RX 9070 XT"),
        (0x1002, 0x7551) => Some("AMD Radeon RX 9070"),
        (0x1002, 0x7590) => Some("AMD Radeon RX 9060 XT"),
        // AMD RDNA 3
        (0x1002, 0x744c) => Some("AMD Radeon RX 7900 XTX / XT"),
        (0x1002, 0x747e) => Some("AMD Radeon RX 7800 XT"),
        (0x1002, 0x7470) => Some("AMD Radeon RX 7700 XT"),
        (0x1002, 0x7480) => Some("AMD Radeon RX 7600"),
        // AMD Zen 4/5 iGPUs
        (0x1002, 0x13c0) => Some("AMD Radeon Graphics (Granite Ridge)"),
        (0x1002, 0x164e) => Some("AMD Radeon Graphics (Raphael)"),
        (0x1002, 0x15bf) => Some("AMD Radeon 780M"),
        (0x1002, 0x150e) => Some("AMD Radeon 890M"),
        // Intel Arc
        (0x8086, 0xe20b) => Some("Intel Arc B580"),
        (0x8086, 0xe20c) => Some("Intel Arc B570"),
        (0x8086, 0x56a0) => Some("Intel Arc A770"),
        (0x8086, 0x56a1) => Some("Intel Arc A750"),
        _ => None,
    }
}

fn split_id_and_name(line: &str) -> Option<(&str, &str)> {
    let idx = line.find(char::is_whitespace)?;
    let id = &line[..idx];
    let rest = line[idx..].trim_start();
    if id.is_empty() || rest.is_empty() {
        return None;
    }
    Some((id, rest))
}

fn shorten_vendor_name(raw: &str) -> &str {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("advanced micro devices") || lower.contains("[amd") {
        "AMD"
    } else if lower.starts_with("intel") {
        "Intel"
    } else if lower.starts_with("nvidia") {
        "NVIDIA"
    } else if lower.starts_with("realtek") {
        "Realtek"
    } else if lower.starts_with("broadcom") {
        "Broadcom"
    } else if lower.starts_with("qualcomm") {
        "Qualcomm"
    } else if lower.starts_with("mediatek") {
        "MediaTek"
    } else if lower.starts_with("marvell") {
        "Marvell"
    } else if lower.starts_with("aquantia") {
        "Aquantia"
    } else if lower.starts_with("mellanox") {
        "Mellanox"
    } else if lower.starts_with("asix") {
        "ASIX"
    } else {
        raw.trim()
    }
}

fn format_hardware_name(vendor_raw: Option<&str>, device_raw: &str) -> String {
    // Prefer marketing name inside `[...]` when the PCI DB uses "Codename [Marketing Name]".
    let core_name = if let (Some(open), Some(close)) = (device_raw.find('['), device_raw.rfind(']'))
        && close > open + 2
    {
        let bracketed = device_raw[open + 1..close].trim();
        if !bracketed.is_empty() {
            bracketed
        } else {
            device_raw.trim()
        }
    } else {
        device_raw.trim()
    };

    let Some(vendor_str) = vendor_raw
        .map(shorten_vendor_name)
        .filter(|v| !v.is_empty())
    else {
        return core_name.to_string();
    };

    let core_lower = core_name.to_ascii_lowercase();
    let vendor_lower = vendor_str.to_ascii_lowercase();
    if core_lower.starts_with(&vendor_lower) || core_lower.contains(&vendor_lower) {
        core_name.to_string()
    } else {
        format!("{vendor_str} {core_name}")
    }
}

/// Cached DRM GPU metadata resolved once at startup.
#[cfg(unix)]
#[derive(Debug, Clone)]
pub struct CachedGpuMeta {
    pub id: String,
    pub dev_path: PathBuf,
    pub resolved_name: String,
    pub vendor: String,
    pub driver: String,
    pub hwmon_dir: Option<PathBuf>,
}

/// Cached block device hardware metadata resolved once per disk name.
#[cfg(unix)]
#[derive(Debug, Clone)]
pub struct CachedDiskMeta {
    pub model: String,
    pub kind: String,
    pub total_bytes: u64,
    pub hwmon_temp_path: Option<PathBuf>,
    pub interface: Option<String>,
    pub pcie_link: Option<String>,
    pub firmware_rev: Option<String>,
    pub serial: Option<String>,
    pub io_scheduler: Option<String>,
    pub logical_block_size: Option<u32>,
    pub physical_block_size: Option<u32>,
    pub queue_depth: Option<u32>,
    pub trim_supported: Option<bool>,
}

/// Cached network interface hardware metadata resolved once per interface name.
#[cfg(unix)]
#[derive(Debug, Clone)]
pub struct CachedNetMeta {
    pub model: Option<String>,
    pub is_virtual: bool,
    pub driver: Option<String>,
    pub mac_address: Option<String>,
}

/// One-time resolved hardware catalog for Linux GPUs, disks, and network adapters.
#[cfg(unix)]
#[derive(Debug, Default)]
pub struct LinuxHardwareCatalog {
    pub gpus: Vec<CachedGpuMeta>,
    disks: HashMap<String, CachedDiskMeta>,
    networks: HashMap<String, CachedNetMeta>,
}

#[cfg(unix)]
impl LinuxHardwareCatalog {
    /// Discovers DRM GPUs, block devices, and network interfaces once at startup.
    pub fn discover() -> Self {
        let amdgpu_ids = read_first_existing(&["/usr/share/libdrm/amdgpu.ids"]);
        let pci_ids = read_first_existing(&[
            "/usr/share/hwdata/pci.ids",
            "/usr/share/misc/pci.ids",
            "/usr/share/pci.ids",
            "/var/lib/pciutils/pci.ids",
        ]);
        let usb_ids = read_first_existing(&[
            "/usr/share/hwdata/usb.ids",
            "/usr/share/misc/usb.ids",
            "/usr/share/usb.ids",
        ]);

        let gpus = discover_drm_gpus(amdgpu_ids.as_deref(), pci_ids.as_deref());

        let mut disks = HashMap::new();
        if let Ok(entries) = fs::read_dir("/sys/block") {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if let Some(name_str) = name.to_str() {
                    disks.insert(name_str.to_string(), resolve_disk_meta(name_str));
                }
            }
        }

        let mut networks = HashMap::new();
        if let Ok(entries) = fs::read_dir("/sys/class/net") {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if let Some(iface) = name.to_str() {
                    networks.insert(
                        iface.to_string(),
                        resolve_net_meta(iface, pci_ids.as_deref(), usb_ids.as_deref()),
                    );
                }
            }
        }

        Self {
            gpus,
            disks,
            networks,
        }
    }

    /// Returns cached disk metadata, resolving once if a hot-plugged block device appears.
    pub fn disk_meta(&mut self, name: &str) -> &CachedDiskMeta {
        if !self.disks.contains_key(name) {
            self.disks.insert(name.to_string(), resolve_disk_meta(name));
        }
        self.disks.get(name).expect("disk entry just inserted")
    }

    /// Returns cached network metadata, resolving once if a hot-plugged interface appears.
    pub fn net_meta(&mut self, iface: &str) -> &CachedNetMeta {
        if !self.networks.contains_key(iface) {
            let pci_ids = read_first_existing(&[
                "/usr/share/hwdata/pci.ids",
                "/usr/share/misc/pci.ids",
                "/usr/share/pci.ids",
                "/var/lib/pciutils/pci.ids",
            ]);
            let usb_ids = read_first_existing(&[
                "/usr/share/hwdata/usb.ids",
                "/usr/share/misc/usb.ids",
                "/usr/share/usb.ids",
            ]);
            self.networks.insert(
                iface.to_string(),
                resolve_net_meta(iface, pci_ids.as_deref(), usb_ids.as_deref()),
            );
        }
        self.networks.get(iface).expect("net entry just inserted")
    }
}

#[cfg(unix)]
fn read_first_existing(paths: &[&str]) -> Option<String> {
    for path in paths {
        if let Ok(content) = fs::read_to_string(path) {
            return Some(content);
        }
    }
    None
}

#[cfg(unix)]
fn read_trimmed_path(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(unix)]
fn is_generic_gpu_product_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("vga compatible")
        || lower.contains("display controller")
        || lower.contains("3d controller")
        || lower == "gpu"
        || lower == "graphics"
}

#[cfg(unix)]
fn find_first_hwmon_dir(parent: &Path) -> Option<PathBuf> {
    let hwmon_root = parent.join("hwmon");
    if let Ok(entries) = fs::read_dir(&hwmon_root) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.to_str().is_some_and(|s| s.starts_with("hwmon")) {
                return Some(entry.path());
            }
        }
    }
    None
}

#[cfg(unix)]
fn discover_drm_gpus(amdgpu_ids: Option<&str>, pci_ids: Option<&str>) -> Vec<CachedGpuMeta> {
    let Ok(dir) = fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let mut gpus = Vec::new();
    for entry in dir.flatten() {
        let name = entry.file_name();
        let Some(id) = name.to_str() else {
            continue;
        };
        if !id.starts_with("card") || id.contains('-') {
            continue;
        }
        let dev_path = entry.path().join("device");
        if !dev_path.exists() {
            continue;
        }

        let vendor_hex = read_trimmed_path(&dev_path.join("vendor")).unwrap_or_default();
        let device_hex = read_trimmed_path(&dev_path.join("device")).unwrap_or_default();
        let rev_hex = read_trimmed_path(&dev_path.join("revision"));
        let subsys_vendor = read_trimmed_path(&dev_path.join("subsystem_vendor"));
        let subsys_device = read_trimmed_path(&dev_path.join("subsystem_device"));

        let vendor = match parse_hex_id(&vendor_hex) {
            Some(0x1002) => "AMD",
            Some(0x8086) => "Intel",
            Some(0x10de) => "NVIDIA",
            _ => "GPU",
        }
        .to_string();

        let driver = fs::read_to_string(dev_path.join("uevent"))
            .ok()
            .and_then(|s| {
                s.lines()
                    .find_map(|l| l.strip_prefix("DRIVER="))
                    .map(ToString::to_string)
            })
            .unwrap_or_else(|| "drm".into());

        // Resolution priority:
        // 1. product_name (if non-empty and not generic)
        // 2. amdgpu.ids (for AMD 0x1002)
        // 3. pci.ids
        // 4. builtin_gpu_name(vendor, device)
        // 5. "{vendor} Graphics ({id})"
        let product_name = read_trimmed_path(&dev_path.join("product_name"))
            .and_then(|s| clean_dmi_string(&s))
            .filter(|s| !is_generic_gpu_product_name(s));

        let resolved_name = product_name
            .or_else(|| {
                if parse_hex_id(&vendor_hex) == Some(0x1002) {
                    amdgpu_ids.and_then(|db| parse_amdgpu_ids(db, &device_hex, rev_hex.as_deref()))
                } else {
                    None
                }
            })
            .or_else(|| {
                pci_ids.and_then(|db| {
                    parse_pci_ids(
                        db,
                        &vendor_hex,
                        &device_hex,
                        subsys_vendor.as_deref(),
                        subsys_device.as_deref(),
                    )
                })
            })
            .or_else(|| builtin_gpu_name(&vendor_hex, &device_hex).map(ToString::to_string))
            .unwrap_or_else(|| format!("{vendor} Graphics ({id})"));

        let hwmon_dir = find_first_hwmon_dir(&dev_path);

        gpus.push(CachedGpuMeta {
            id: id.to_string(),
            dev_path,
            resolved_name,
            vendor,
            driver,
            hwmon_dir,
        });
    }
    gpus.sort_by(|a, b| a.id.cmp(&b.id));
    gpus
}

/// Extracts the active bracketed I/O scheduler name from `/sys/block/<dev>/queue/scheduler`
/// (e.g. `"[none] mq-deadline kyber bfq"` -> `Some("none")`).
pub fn parse_active_io_scheduler(raw: &str) -> Option<String> {
    if let Some(start) = raw.find('[')
        && let Some(end_rel) = raw[start + 1..].find(']')
    {
        let sched = raw[start + 1..start + 1 + end_rel].trim();
        if !sched.is_empty() {
            return Some(sched.to_string());
        }
    }
    let trimmed = raw.trim();
    if !trimmed.is_empty() && !trimmed.contains(' ') {
        Some(trimmed.to_string())
    } else {
        None
    }
}

/// Maps a Linux partition block device name (e.g. `nvme0n1p2`, `sda1`, `mmcblk0p1`) back to
/// its parent whole-disk name (`nvme0n1`, `sda`, `mmcblk0`).
pub fn parent_whole_disk_name(dev_name: &str) -> Option<String> {
    let base = dev_name.rsplit('/').next().unwrap_or(dev_name).trim();
    if base.is_empty() {
        return None;
    }
    if base.starts_with("nvme") || base.starts_with("mmcblk") {
        if let Some((prefix, suffix)) = base.rsplit_once('p')
            && !prefix.is_empty()
            && !suffix.is_empty()
            && suffix.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(prefix.to_string());
        }
        return Some(base.to_string());
    }
    if base.starts_with("sd")
        || base.starts_with("vd")
        || base.starts_with("hd")
        || base.starts_with("xvd")
    {
        let trimmed = base.trim_end_matches(|c: char| c.is_ascii_digit());
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

#[cfg(unix)]
fn resolve_disk_meta(name: &str) -> CachedDiskMeta {
    let block_dir = PathBuf::from(format!("/sys/block/{name}"));
    let model = read_trimmed_path(&block_dir.join("device/model"))
        .map(|s| collapse_whitespace(&s))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| name.to_string());

    let kind = if name.starts_with("nvme") {
        "NVMe".to_string()
    } else {
        match read_trimmed_path(&block_dir.join("queue/rotational")).as_deref() {
            Some("1") => "HDD".to_string(),
            Some("0") => "SATA SSD".to_string(),
            _ => "Disk".to_string(),
        }
    };

    let total_bytes = read_trimmed_path(&block_dir.join("size"))
        .and_then(|s| s.parse::<u64>().ok())
        .map(|sectors| sectors.saturating_mul(512))
        .unwrap_or(0);

    let hwmon_temp_path = find_disk_hwmon_temp_path(&block_dir.join("device"));

    let serial = read_trimmed_path(&block_dir.join("device/serial"))
        .map(|s| collapse_whitespace(&s))
        .filter(|s| !s.is_empty());

    let queue_dir = block_dir.join("queue");
    let io_scheduler =
        read_trimmed_path(&queue_dir.join("scheduler")).and_then(|s| parse_active_io_scheduler(&s));
    let logical_block_size = read_trimmed_path(&queue_dir.join("logical_block_size"))
        .and_then(|s| s.parse::<u32>().ok());
    let physical_block_size = read_trimmed_path(&queue_dir.join("physical_block_size"))
        .and_then(|s| s.parse::<u32>().ok());
    let queue_depth =
        read_trimmed_path(&queue_dir.join("nr_requests")).and_then(|s| s.parse::<u32>().ok());
    let trim_supported = read_trimmed_path(&queue_dir.join("discard_max_bytes"))
        .and_then(|s| s.parse::<u64>().ok())
        .map(|v| v > 0);

    let (interface, pcie_link, firmware_rev) = if name.starts_with("nvme") {
        let nvme_dev = block_dir.join("device");
        let firmware = read_trimmed_path(&nvme_dev.join("firmware_rev"))
            .map(|s| collapse_whitespace(&s))
            .filter(|s| !s.is_empty());
        // Walk up canonical ancestors of `device` (e.g. `.../0000:01:00.0/nvme/nvme0` -> `0000:01:00.0`)
        // so PCIe Gen/width is reliably resolved across all Linux kernels.
        let pcie = read_pcie_link(&nvme_dev.join("device"))
            .or_else(|| read_pcie_link(&nvme_dev))
            .or_else(|| {
                fs::canonicalize(&nvme_dev).ok().and_then(|canon| {
                    let mut cur = canon.as_path();
                    for _ in 0..4 {
                        if let Some(link) = read_pcie_link(cur) {
                            return Some(link);
                        }
                        cur = cur.parent()?;
                    }
                    None
                })
            });
        let iface = match &pcie {
            Some(link) => format!("NVMe · {link}"),
            None => "NVMe".to_string(),
        };
        (Some(iface), pcie, firmware)
    } else if name.starts_with("sd") {
        let firmware = read_trimmed_path(&block_dir.join("device/rev"))
            .map(|s| collapse_whitespace(&s))
            .filter(|s| !s.is_empty());
        (Some("SATA / SCSI".to_string()), None, firmware)
    } else if name.starts_with("vd") {
        (Some("VirtIO".to_string()), None, None)
    } else if name.starts_with("mmcblk") {
        (Some("eMMC / SD".to_string()), None, None)
    } else {
        (None, None, None)
    };

    CachedDiskMeta {
        model,
        kind,
        total_bytes,
        hwmon_temp_path,
        interface,
        pcie_link,
        firmware_rev,
        serial,
        io_scheduler,
        logical_block_size,
        physical_block_size,
        queue_depth,
        trim_supported,
    }
}

#[cfg(unix)]
fn find_disk_hwmon_temp_path(device_dir: &Path) -> Option<PathBuf> {
    // Check both `device/hwmon/hwmon*/temp1_input` and `device/hwmon*/temp1_input`
    // (NVMe controllers expose either layout depending on kernel version).
    if let Some(hwmon_dir) = find_first_hwmon_dir(device_dir) {
        let candidate = hwmon_dir.join("temp1_input");
        if candidate.exists() {
            return Some(candidate);
        }
    }
    if let Ok(entries) = fs::read_dir(device_dir) {
        for entry in entries.flatten() {
            let fname = entry.file_name();
            if fname.to_str().is_some_and(|s| s.starts_with("hwmon")) {
                let candidate = entry.path().join("temp1_input");
                if candidate.exists() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

#[cfg(unix)]
fn resolve_net_meta(iface: &str, pci_ids: Option<&str>, usb_ids: Option<&str>) -> CachedNetMeta {
    let net_dir = PathBuf::from(format!("/sys/class/net/{iface}"));
    let mac_address =
        read_trimmed_path(&net_dir.join("address")).filter(|mac| mac != "00:00:00:00:00:00");
    let dev_dir = net_dir.join("device");
    if !dev_dir.exists() {
        return CachedNetMeta {
            model: Some(virtual_iface_label(iface).to_string()),
            is_virtual: true,
            driver: None,
            mac_address,
        };
    }

    let driver = fs::read_link(dev_dir.join("driver"))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .filter(|s| !s.is_empty());

    // Try PCI IDs directly under `/sys/class/net/<iface>/device`.
    let pci_model = read_trimmed_path(&dev_dir.join("vendor"))
        .zip(read_trimmed_path(&dev_dir.join("device")))
        .and_then(|(vendor, device)| {
            let sv = read_trimmed_path(&dev_dir.join("subsystem_vendor"));
            let sd = read_trimmed_path(&dev_dir.join("subsystem_device"));
            pci_ids.and_then(|db| parse_pci_ids(db, &vendor, &device, sv.as_deref(), sd.as_deref()))
        });

    if pci_model.is_some() {
        return CachedNetMeta {
            model: pci_model,
            is_virtual: false,
            driver,
            mac_address,
        };
    }

    // Try USB IDs on the device or its parent USB device directory.
    let canonical = fs::canonicalize(&dev_dir).unwrap_or(dev_dir);
    let mut cur = Some(canonical.as_path());
    for _ in 0..4 {
        let Some(dir) = cur else {
            break;
        };
        if let (Some(vid), Some(pid)) = (
            read_trimmed_path(&dir.join("idVendor")),
            read_trimmed_path(&dir.join("idProduct")),
        ) && let Some(model) = usb_ids.and_then(|db| parse_usb_ids(db, &vid, &pid))
        {
            return CachedNetMeta {
                model: Some(model),
                is_virtual: false,
                driver,
                mac_address,
            };
        }
        cur = dir.parent();
    }

    CachedNetMeta {
        model: None,
        is_virtual: false,
        driver,
        mac_address,
    }
}

/// Reads temperature in °C from a GPU's own `hwmon` directory (`temp1_input` / `temp2_input`).
#[cfg(unix)]
pub fn read_gpu_hwmon_temp(hwmon_dir: &Path) -> Option<f32> {
    for file in ["temp1_input", "temp2_input"] {
        if let Some(raw) = read_trimmed_path(&hwmon_dir.join(file))
            && let Ok(millideg) = raw.parse::<f32>()
        {
            return Some(millideg / 1000.0);
        }
    }
    None
}

/// Reads power draw in Watts from a GPU's own `hwmon` directory (`power1_average` / `power1_input`).
#[cfg(unix)]
pub fn read_gpu_hwmon_power(hwmon_dir: &Path) -> Option<f32> {
    for file in ["power1_average", "power1_input"] {
        if let Some(raw) = read_trimmed_path(&hwmon_dir.join(file))
            && let Ok(microwatts) = raw.parse::<f32>()
        {
            return Some(microwatts / 1_000_000.0);
        }
    }
    None
}

/// Reads fan speed in RPM from a GPU's own `hwmon` directory (`fan1_input`).
#[cfg(unix)]
pub fn read_gpu_hwmon_fan_rpm(hwmon_dir: &Path) -> Option<u32> {
    read_trimmed_path(&hwmon_dir.join("fan1_input"))?
        .parse::<u32>()
        .ok()
}

/// Formats sysfs PCIe `current_link_speed` and `current_link_width` into e.g. `"PCIe 5.0 x16"`.
pub fn format_pcie_link(speed_raw: Option<&str>, width_raw: Option<&str>) -> Option<String> {
    let pcie_gen = speed_raw.and_then(|raw| {
        let token = raw.split_whitespace().next()?;
        let gt = token.parse::<f32>().ok()?;
        if (gt - 2.5).abs() < 0.2 {
            Some("1.0")
        } else if (gt - 5.0).abs() < 0.2 {
            Some("2.0")
        } else if (gt - 8.0).abs() < 0.2 {
            Some("3.0")
        } else if (gt - 16.0).abs() < 0.3 {
            Some("4.0")
        } else if (gt - 32.0).abs() < 0.5 {
            Some("5.0")
        } else if (gt - 64.0).abs() < 1.0 {
            Some("6.0")
        } else {
            None
        }
    });

    let width = width_raw.and_then(|raw| {
        let trimmed = raw.trim();
        let digits = trimmed
            .strip_prefix('x')
            .or_else(|| trimmed.strip_prefix('X'))
            .unwrap_or(trimmed);
        digits.parse::<u32>().ok().filter(|&w| w > 0)
    });

    match (pcie_gen, width) {
        (Some(g), Some(w)) => Some(format!("PCIe {g} x{w}")),
        (Some(g), None) => Some(format!("PCIe {g}")),
        (None, Some(w)) => Some(format!("PCIe x{w}")),
        (None, None) => None,
    }
}

/// Reads PCIe link speed and width from a PCI sysfs device directory.
#[cfg(unix)]
pub fn read_pcie_link(dev_path: &Path) -> Option<String> {
    let speed = read_trimmed_path(&dev_path.join("current_link_speed"));
    let width = read_trimmed_path(&dev_path.join("current_link_width"));
    format_pcie_link(speed.as_deref(), width.as_deref())
}

/// Reads maximum supported PCIe link speed and width from a PCI sysfs device directory.
#[cfg(unix)]
pub fn read_pcie_max_link(dev_path: &Path) -> Option<String> {
    let speed = read_trimmed_path(&dev_path.join("max_link_speed"));
    let width = read_trimmed_path(&dev_path.join("max_link_width"));
    format_pcie_link(speed.as_deref(), width.as_deref())
}

/// Detects Resizable BAR (ReBAR / SAM) status for AMD DRM GPUs via `mem_info_vis_vram_total`
/// vs `mem_info_vram_total`.
#[cfg(unix)]
pub fn read_gpu_rebar_enabled(dev_path: &Path) -> Option<bool> {
    const MIB_256: u64 = 256 * 1024 * 1024;
    let vis_vram = read_trimmed_path(&dev_path.join("mem_info_vis_vram_total"))?
        .parse::<u64>()
        .ok()?;
    let total_vram = read_trimmed_path(&dev_path.join("mem_info_vram_total"))?
        .parse::<u64>()
        .ok()?;
    if total_vram == 0 {
        return None;
    }
    if vis_vram >= total_vram && vis_vram > MIB_256 {
        Some(true)
    } else if vis_vram < total_vram {
        Some(false)
    } else {
        None
    }
}

/// Reads the MTU for a network interface from `/sys/class/net/<iface>/mtu`.
#[cfg(unix)]
pub fn read_interface_mtu(iface: &str) -> Option<u32> {
    read_trimmed_path(&PathBuf::from(format!("/sys/class/net/{iface}/mtu")))?
        .parse::<u32>()
        .ok()
}

/// Returns `true` if a GPU's name indicates integrated graphics (iGPU).
pub fn is_integrated_gpu_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("radeon graphics")
        || lower.contains("raphael")
        || lower.contains("granite ridge")
        || lower.contains("phoenix")
        || lower.contains("uhd")
        || lower.contains("iris")
        || lower.contains("radeon 780m")
        || lower.contains("radeon 890m")
        || lower.contains("radeon 680m")
        || lower.contains("radeon 610m")
}

/// Classifies `is_discrete` for GPUs (when unset) and sorts discrete GPUs before integrated GPUs,
/// breaking ties by `vram_total_bytes` descending and then `id` ascending.
pub fn classify_and_sort_gpus(gpus: &mut [GpuSnapshot]) {
    const TWO_GIB: u64 = 2 * 1024 * 1024 * 1024;
    const FOUR_GIB: u64 = 4 * 1024 * 1024 * 1024;

    let has_large_vram_gpu = gpus.iter().any(|g| g.vram_total_bytes >= FOUR_GIB);

    for gpu in gpus.iter_mut() {
        if gpu.is_discrete.is_none() {
            let integrated = is_integrated_gpu_name(&gpu.name)
                || (has_large_vram_gpu && gpu.vram_total_bytes < TWO_GIB);
            gpu.is_discrete = Some(!integrated);
        }
    }

    gpus.sort_by(|a, b| {
        let rank = |d: Option<bool>| match d {
            Some(true) => 0u8,
            None => 1u8,
            Some(false) => 2u8,
        };
        rank(a.is_discrete)
            .cmp(&rank(b.is_discrete))
            .then_with(|| b.vram_total_bytes.cmp(&a.vram_total_bytes))
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// `(ipv4, ipv4_cidr, ipv6)` tuple resolved per network interface.
#[cfg(unix)]
pub type InterfaceIpDetails = (Option<String>, Option<String>, Option<String>);

/// Reads active IPv4, IPv4 CIDR, and IPv6 addresses per network interface using a single
/// POSIX `getifaddrs` call. Prefers non-link-local IPv6 addresses over `fe80::`.
#[cfg(unix)]
pub fn read_interface_ip_details() -> HashMap<String, InterfaceIpDetails> {
    let mut result: HashMap<String, InterfaceIpDetails> = HashMap::new();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut ifap) } != 0 || ifap.is_null() {
        return result;
    }

    let mut cur = ifap;
    while !cur.is_null() {
        let ifa = unsafe { &*cur };
        if !ifa.ifa_name.is_null() && !ifa.ifa_addr.is_null() {
            let family = unsafe { (*ifa.ifa_addr).sa_family } as i32;
            if family == libc::AF_INET {
                let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }
                    .to_string_lossy()
                    .into_owned();
                let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
                let ip = std::net::Ipv4Addr::from(sin.sin_addr.s_addr.to_ne_bytes());
                let cidr = if !ifa.ifa_netmask.is_null() {
                    let mask_sin = unsafe { &*(ifa.ifa_netmask as *const libc::sockaddr_in) };
                    let prefix = mask_sin.sin_addr.s_addr.count_ones();
                    Some(format!("{ip}/{prefix}"))
                } else {
                    None
                };
                let entry = result.entry(name).or_insert((None, None, None));
                if entry.0.is_none() {
                    entry.0 = Some(ip.to_string());
                    entry.1 = cidr;
                }
            } else if family == libc::AF_INET6 {
                let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }
                    .to_string_lossy()
                    .into_owned();
                let sin6 = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in6) };
                let ip6 = std::net::Ipv6Addr::from(sin6.sin6_addr.s6_addr);
                let is_link_local = (ip6.segments()[0] & 0xffc0) == 0xfe80;
                let entry = result.entry(name).or_insert((None, None, None));
                let should_replace = match entry.2.as_deref() {
                    None => true,
                    Some(existing) => existing.starts_with("fe80:") && !is_link_local,
                };
                if should_replace {
                    entry.2 = Some(ip6.to_string());
                }
            }
        }
        cur = ifa.ifa_next;
    }

    unsafe {
        libc::freeifaddrs(ifap);
    }
    result
}

/// Reads active IPv4 addresses per network interface using POSIX `getifaddrs`.
#[cfg(unix)]
pub fn read_interface_ipv4_map() -> HashMap<String, String> {
    read_interface_ip_details()
        .into_iter()
        .filter_map(|(iface, (ipv4, _, _))| ipv4.map(|ip| (iface, ip)))
        .collect()
}

/// Reads temperature in °C from a block device's cached `hwmon` `temp1_input` file.
#[cfg(unix)]
pub fn read_disk_hwmon_temp(temp_path: &Path) -> Option<f32> {
    read_trimmed_path(temp_path)?
        .parse::<f32>()
        .ok()
        .map(|millideg| millideg / 1000.0)
}

/// Sums unique L1, L2, and L3 cache slices across `/sys/devices/system/cpu/cpu*/cache/index*`,
/// deduplicated by `(level, type, shared_cpu_list)` so multi-CCD CPUs report accurate totals.
#[cfg(unix)]
pub fn read_cpu_cache_levels() -> (Option<u64>, Option<u64>, Option<u64>) {
    let cpu_root = Path::new("/sys/devices/system/cpu");
    let Ok(entries) = fs::read_dir(cpu_root) else {
        return (None, None, None);
    };
    let mut seen: HashSet<(u8, String, String)> = HashSet::new();
    let mut l1_bytes: u64 = 0;
    let mut l2_bytes: u64 = 0;
    let mut l3_bytes: u64 = 0;

    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(name_str) = fname.to_str() else {
            continue;
        };
        let Some(suffix) = name_str.strip_prefix("cpu") else {
            continue;
        };
        if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let cache_dir = entry.path().join("cache");
        let Ok(indices) = fs::read_dir(&cache_dir) else {
            continue;
        };
        for idx_entry in indices.flatten() {
            let idx_path = idx_entry.path();
            let Some(level) = read_trimmed_path(&idx_path.join("level"))
                .and_then(|s| s.parse::<u8>().ok())
                .filter(|&lvl| matches!(lvl, 1..=3))
            else {
                continue;
            };
            let Some(size_str) = read_trimmed_path(&idx_path.join("size")) else {
                continue;
            };
            let Some(bytes) = parse_cache_size_bytes(&size_str) else {
                continue;
            };
            let cache_type = read_trimmed_path(&idx_path.join("type")).unwrap_or_default();
            let shared_key = read_trimmed_path(&idx_path.join("shared_cpu_list"))
                .unwrap_or_else(|| name_str.to_string());
            if seen.insert((level, cache_type, shared_key)) {
                match level {
                    1 => l1_bytes = l1_bytes.saturating_add(bytes),
                    2 => l2_bytes = l2_bytes.saturating_add(bytes),
                    3 => l3_bytes = l3_bytes.saturating_add(bytes),
                    _ => {}
                }
            }
        }
    }

    (
        (l1_bytes > 0).then_some(l1_bytes),
        (l2_bytes > 0).then_some(l2_bytes),
        (l3_bytes > 0).then_some(l3_bytes),
    )
}

/// Sums unique L3 cache slices across `/sys/devices/system/cpu/cpu*/cache/index*`,
/// deduplicated by `shared_cpu_list` so multi-CCD CPUs (e.g. Ryzen 9 9950X) report total L3.
#[cfg(unix)]
pub fn read_cpu_l3_cache_bytes() -> Option<u64> {
    read_cpu_cache_levels().2
}

/// Reads CPU maximum boost frequency in MHz from `cpu0/cpufreq/cpuinfo_max_freq`.
#[cfg(unix)]
pub fn read_cpu_max_freq_mhz() -> Option<u32> {
    let khz = read_trimmed_path(Path::new(
        "/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq",
    ))?
    .parse::<u64>()
    .ok()?;
    (khz > 0).then_some((khz / 1000) as u32)
}

/// Reads the active CPU frequency scaling governor from `cpu0/cpufreq/scaling_governor`.
#[cfg(unix)]
pub fn read_cpu_governor() -> Option<String> {
    read_trimmed_path(Path::new(
        "/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor",
    ))
}

/// Extracts CPU microcode revision from `/proc/cpuinfo` (`microcode : 0x...`).
pub fn parse_cpuinfo_microcode(content: &str) -> Option<String> {
    for line in content.lines() {
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        if key.trim() == "microcode" {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Reads CPU microcode revision from `/proc/cpuinfo`.
#[cfg(unix)]
pub fn read_cpu_microcode() -> Option<String> {
    fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|s| parse_cpuinfo_microcode(&s))
}

/// Reads the CPU frequency scaling driver from `cpu0/cpufreq/scaling_driver`.
#[cfg(unix)]
pub fn read_cpu_scaling_driver() -> Option<String> {
    read_trimmed_path(Path::new(
        "/sys/devices/system/cpu/cpu0/cpufreq/scaling_driver",
    ))
}

/// Reads the CPU Energy Performance Preference (EPP) from `cpu0/cpufreq/energy_performance_preference`.
#[cfg(unix)]
pub fn read_cpu_epp() -> Option<String> {
    read_trimmed_path(Path::new(
        "/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference",
    ))
}

/// Reads whether CPU frequency boost is enabled from `/sys/devices/system/cpu/cpufreq/boost`.
#[cfg(unix)]
pub fn read_cpu_boost_enabled() -> Option<bool> {
    match read_trimmed_path(Path::new("/sys/devices/system/cpu/cpufreq/boost")).as_deref() {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    }
}

/// Reads `vm.swappiness` from `/proc/sys/vm/swappiness`.
#[cfg(unix)]
pub fn read_vm_swappiness() -> Option<u32> {
    read_trimmed_path(Path::new("/proc/sys/vm/swappiness"))?
        .parse::<u32>()
        .ok()
}

/// Reads active Transparent Huge Pages mode from `/sys/kernel/mm/transparent_hugepage/enabled`.
#[cfg(unix)]
pub fn read_thp_mode() -> Option<String> {
    read_trimmed_path(Path::new("/sys/kernel/mm/transparent_hugepage/enabled"))
        .and_then(|raw| parse_thp_enabled(&raw))
}

/// Reads active TCP congestion control algorithm from `/proc/sys/net/ipv4/tcp_congestion_control`.
#[cfg(unix)]
pub fn read_tcp_congestion_control() -> Option<String> {
    read_trimmed_path(Path::new("/proc/sys/net/ipv4/tcp_congestion_control"))
}

/// Extracts curated notable ISA feature tags from `/proc/cpuinfo` `flags` lines.
pub fn parse_cpuinfo_features(content: &str) -> Vec<String> {
    let mut flags: HashSet<&str> = HashSet::new();
    for line in content.lines() {
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        let key_trimmed = key.trim();
        if key_trimmed == "flags" || key_trimmed == "Features" {
            for tok in val.split_whitespace() {
                flags.insert(tok);
            }
            break;
        }
    }

    const CURATED: &[(&str, &str)] = &[
        ("avx512f", "AVX-512"),
        ("avx2", "AVX2"),
        ("aes", "AES-NI"),
        ("sha_ni", "SHA"),
        ("svm", "AMD-V"),
        ("vmx", "VT-x"),
    ];

    let mut out = Vec::new();
    for &(flag, label) in CURATED {
        if flags.contains(flag) {
            out.push(label.to_string());
        }
    }
    out
}

/// Reads curated notable CPU ISA features from `/proc/cpuinfo`.
#[cfg(unix)]
pub fn read_cpu_features() -> Vec<String> {
    fs::read_to_string("/proc/cpuinfo")
        .map(|s| parse_cpuinfo_features(&s))
        .unwrap_or_default()
}

/// Reads motherboard vendor & model from `/sys/devices/virtual/dmi/id` without root privileges.
#[cfg(unix)]
pub fn read_dmi_motherboard() -> Option<String> {
    let dmi = Path::new("/sys/devices/virtual/dmi/id");
    let board_vendor =
        read_trimmed_path(&dmi.join("board_vendor")).and_then(|s| clean_dmi_string(&s));
    let board_name = read_trimmed_path(&dmi.join("board_name")).and_then(|s| clean_dmi_string(&s));

    if let Some(name) = board_name {
        return Some(combine_vendor_and_model(board_vendor.as_deref(), &name));
    }

    let sys_vendor = read_trimmed_path(&dmi.join("sys_vendor")).and_then(|s| clean_dmi_string(&s));
    let product_name =
        read_trimmed_path(&dmi.join("product_name")).and_then(|s| clean_dmi_string(&s))?;
    Some(combine_vendor_and_model(
        sys_vendor.as_deref(),
        &product_name,
    ))
}

#[cfg(unix)]
fn combine_vendor_and_model(vendor: Option<&str>, model: &str) -> String {
    let Some(v) = vendor.filter(|s| !s.is_empty()) else {
        return model.to_string();
    };
    let model_lower = model.to_ascii_lowercase();
    let v_lower = v.to_ascii_lowercase();
    if model_lower.starts_with(&v_lower) {
        model.to_string()
    } else {
        format!("{v} {model}")
    }
}

/// Reads BIOS version from `/sys/devices/virtual/dmi/id/bios_version`.
#[cfg(unix)]
pub fn read_dmi_bios_version() -> Option<String> {
    read_trimmed_path(Path::new("/sys/devices/virtual/dmi/id/bios_version"))
        .and_then(|s| clean_dmi_string(&s))
}

/// Reads BIOS release date from `/sys/devices/virtual/dmi/id/bios_date`.
#[cfg(unix)]
pub fn read_dmi_bios_date() -> Option<String> {
    read_trimmed_path(Path::new("/sys/devices/virtual/dmi/id/bios_date"))
        .and_then(|s| clean_dmi_string(&s))
}

/// Reads memory generation, speed (MT/s), and populated DIMM count without root
/// by parsing systemd's world-readable `/run/udev/data/+dmi:id` first, then falling
/// back to EDAC sysfs (`/sys/devices/system/edac/mc`).
#[cfg(unix)]
pub fn read_edac_memory_spec() -> Option<String> {
    if let Ok(content) = fs::read_to_string("/run/udev/data/+dmi:id")
        && let Some(spec) = parse_udev_dmi_memory(&content)
    {
        return Some(spec);
    }

    let mc_root = Path::new("/sys/devices/system/edac/mc");
    let entries = fs::read_dir(mc_root).ok()?;
    let mut detected_type: Option<&'static str> = None;
    let mut dimm_count: usize = 0;

    for mc_entry in entries.flatten() {
        let mc_name = mc_entry.file_name();
        if !mc_name.to_str().is_some_and(|s| s.starts_with("mc")) {
            continue;
        }
        let Ok(children) = fs::read_dir(mc_entry.path()) else {
            continue;
        };
        for child in children.flatten() {
            let cname = child.file_name();
            if !cname.to_str().is_some_and(|s| s.starts_with("dimm")) {
                continue;
            }
            if let Some(raw) = read_trimmed_path(&child.path().join("mem_type"))
                && let Some(spec) = normalize_edac_mem_type(&raw)
            {
                detected_type.get_or_insert(spec);
                dimm_count += 1;
            }
        }
    }

    let spec = detected_type?;
    if dimm_count > 1 {
        Some(format!("{spec} ({dimm_count} DIMMs)"))
    } else {
        Some(spec.to_string())
    }
}

/// Reads memory summary, total slot count, and populated per-DIMM specs without root
/// by parsing systemd's world-readable `/run/udev/data/+dmi:id` first, then falling
/// back to EDAC sysfs for the summary string.
#[cfg(unix)]
pub fn read_memory_details() -> (Option<String>, Option<usize>, Vec<MemoryDimmInfo>) {
    if let Ok(content) = fs::read_to_string("/run/udev/data/+dmi:id") {
        let (summary, slots_total, dimms) = parse_udev_dmi_memory_details(&content);
        if summary.is_some() || slots_total.is_some() || !dimms.is_empty() {
            return (summary.or_else(read_edac_memory_spec), slots_total, dimms);
        }
    }
    (read_edac_memory_spec(), None, Vec::new())
}

/// Parses systemd's world-readable `/run/udev/data/+dmi:id` for real consumer & server
/// RAM specs (e.g. `"DDR5 · 6000 MT/s (2 DIMMs)"`) without requiring root privileges.
pub fn parse_udev_dmi_memory(content: &str) -> Option<String> {
    parse_udev_dmi_memory_details(content).0
}

#[derive(Default)]
struct RawUdevDimm {
    size_bytes: u64,
    mem_type: Option<String>,
    edac_type: Option<&'static str>,
    configured_speed_mts: Option<u32>,
    rated_speed_mts: Option<u32>,
    manufacturer: Option<String>,
    part_number: Option<String>,
    form_factor: Option<String>,
    locator: Option<String>,
}

/// Parses `/run/udev/data/+dmi:id` into `(memory_spec, memory_slots_total, populated_dimms)`.
pub fn parse_udev_dmi_memory_details(
    content: &str,
) -> (Option<String>, Option<usize>, Vec<MemoryDimmInfo>) {
    let mut slots_total: Option<usize> = None;
    let mut raw_dimms: BTreeMap<usize, RawUdevDimm> = BTreeMap::new();

    for line in content.lines() {
        let Some(kv) = line.strip_prefix("E:") else {
            continue;
        };
        let Some((key, val)) = kv.split_once('=') else {
            continue;
        };
        if key == "MEMORY_ARRAY_NUM_DEVICES" {
            if let Ok(n) = val.trim().parse::<usize>()
                && n > 0
            {
                slots_total = Some(n);
            }
            continue;
        }
        let Some(rest) = key.strip_prefix("MEMORY_DEVICE_") else {
            continue;
        };
        let Some((idx_str, field)) = rest.split_once('_') else {
            continue;
        };
        let Ok(idx) = idx_str.parse::<usize>() else {
            continue;
        };
        let entry = raw_dimms.entry(idx).or_default();
        match field {
            "SIZE" => {
                if let Ok(bytes) = val.trim().parse::<u64>() {
                    entry.size_bytes = bytes;
                }
            }
            "TYPE" => {
                if let Some(norm) = normalize_edac_mem_type(val) {
                    entry.edac_type = Some(norm);
                    entry.mem_type = Some(norm.to_string());
                } else if let Some(clean) = clean_dmi_string(val) {
                    entry.mem_type = Some(clean);
                }
            }
            "CONFIGURED_SPEED_MTS" => {
                if let Ok(mts) = val.trim().parse::<u32>()
                    && mts > 0
                {
                    entry.configured_speed_mts = Some(mts);
                }
            }
            "SPEED_MTS" => {
                if let Ok(mts) = val.trim().parse::<u32>()
                    && mts > 0
                {
                    entry.rated_speed_mts = Some(mts);
                }
            }
            "MANUFACTURER" => {
                entry.manufacturer = clean_dmi_string(val);
            }
            "PART_NUMBER" => {
                entry.part_number = clean_dmi_string(val);
            }
            "FORM_FACTOR" => {
                entry.form_factor = clean_dmi_string(val);
            }
            "LOCATOR" => {
                entry.locator = clean_dmi_string(val);
            }
            _ => {}
        }
    }

    let mut summary_type: Option<&'static str> = None;
    let mut configured_mts: Option<u32> = None;
    let mut rated_mts: Option<u32> = None;
    let mut all_dimm_slots = Vec::new();
    let mut populated_count = 0usize;

    for (idx, raw) in raw_dimms {
        if let Some(t) = raw.edac_type {
            summary_type.get_or_insert(t);
        }
        if let Some(mts) = raw.configured_speed_mts {
            configured_mts = Some(configured_mts.map_or(mts, |prev| prev.max(mts)));
        }
        if let Some(mts) = raw.rated_speed_mts {
            rated_mts = Some(rated_mts.map_or(mts, |prev| prev.max(mts)));
        }
        if raw.size_bytes > 0 {
            populated_count += 1;
        }
        all_dimm_slots.push(MemoryDimmInfo {
            slot: raw.locator.unwrap_or_else(|| format!("DIMM {idx}")),
            size_bytes: raw.size_bytes,
            mem_type: raw.mem_type,
            speed_mts: raw.configured_speed_mts.or(raw.rated_speed_mts),
            manufacturer: raw.manufacturer,
            part_number: raw.part_number,
            form_factor: raw.form_factor,
        });
    }

    let mut parts: Vec<String> = Vec::new();
    if let Some(t) = summary_type {
        parts.push(t.to_string());
    }
    if let Some(mts) = configured_mts.or(rated_mts) {
        parts.push(format!("{mts} MT/s"));
    }
    let summary = if parts.is_empty() {
        None
    } else {
        let base = parts.join(" · ");
        if populated_count > 0 {
            Some(format!("{base} ({populated_count} DIMMs)"))
        } else {
            Some(base)
        }
    };

    (summary, slots_total, all_dimm_slots)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_amdgpu_ids_exact_rev_and_device_fallback() {
        let fixture = "\
# AMD GPU IDs
744C,\tC8,\tAMD Radeon RX 7900 XTX
744C,\tCC,\tAMD Radeon RX 7900 XT
7550,\tC0,\tAMD Radeon RX 9070 XT
";
        assert_eq!(
            parse_amdgpu_ids(fixture, "0x744c", Some("0xcc")).as_deref(),
            Some("AMD Radeon RX 7900 XT")
        );
        assert_eq!(
            parse_amdgpu_ids(fixture, "744C", Some("0xff")).as_deref(),
            Some("AMD Radeon RX 7900 XTX")
        );
        assert_eq!(
            parse_amdgpu_ids(fixture, "0x7550", None).as_deref(),
            Some("AMD Radeon RX 9070 XT")
        );
        assert_eq!(parse_amdgpu_ids(fixture, "0x9999", None), None);
    }

    #[test]
    fn parses_udev_dmi_memory_for_consumer_ddr5() {
        let udev = "\
E:MEMORY_ARRAY_NUM_DEVICES=4
E:MEMORY_DEVICE_0_SIZE=0
E:MEMORY_DEVICE_1_SIZE=34359738368
E:MEMORY_DEVICE_1_TYPE=DDR5
E:MEMORY_DEVICE_1_SPEED_MTS=4800
E:MEMORY_DEVICE_1_CONFIGURED_SPEED_MTS=6000
E:MEMORY_DEVICE_2_SIZE=0
E:MEMORY_DEVICE_3_SIZE=34359738368
E:MEMORY_DEVICE_3_TYPE=DDR5
E:MEMORY_DEVICE_3_SPEED_MTS=4800
E:MEMORY_DEVICE_3_CONFIGURED_SPEED_MTS=6000
";
        let (summary, slots_total, dimms) = parse_udev_dmi_memory_details(udev);
        assert_eq!(summary.as_deref(), Some("DDR5 · 6000 MT/s (2 DIMMs)"));
        assert_eq!(slots_total, Some(4));
        assert_eq!(dimms.len(), 4);
        assert_eq!(dimms[0].size_bytes, 0);
        assert_eq!(dimms[1].size_bytes, 34_359_738_368);
        assert_eq!(dimms[2].size_bytes, 0);
        assert_eq!(dimms[3].size_bytes, 34_359_738_368);
        assert_eq!(parse_udev_dmi_memory("E:ID_MODEL=foo\n"), None);
    }

    #[test]
    fn parses_pci_ids_with_bracket_cleanup_and_subsystem_override() {
        let fixture = "\
# PCI IDs
1002  Advanced Micro Devices, Inc. [AMD/ATI]
\t7550  Navi 48 [Radeon RX 9070 / 9070 XT]
\t\t1462 5310  Radeon RX 9070 XT GAMING TRIO
10ec  Realtek Semiconductor Co., Ltd.
\t8125  RTL8125 2.5GbE Controller
C 03  Display controller
\t00  VGA compatible controller
";
        assert_eq!(
            parse_pci_ids(fixture, "0x1002", "0x7550", None, None).as_deref(),
            Some("AMD Radeon RX 9070 / 9070 XT")
        );
        assert_eq!(
            parse_pci_ids(fixture, "0x1002", "0x7550", Some("0x1462"), Some("0x5310")).as_deref(),
            Some("AMD Radeon RX 9070 XT GAMING TRIO")
        );
        assert_eq!(
            parse_pci_ids(fixture, "10ec", "8125", None, None).as_deref(),
            Some("Realtek RTL8125 2.5GbE Controller")
        );
        assert_eq!(parse_pci_ids(fixture, "0xdead", "0xbeef", None, None), None);
    }

    #[test]
    fn parses_usb_ids_for_wifi_and_ethernet_adapters() {
        let fixture = "\
# USB IDs
0bda  Realtek Semiconductor Corp.
\t8156  RTL8156 2.5GbE Ethernet Adapter
0e8d  MediaTek Inc.
\t7961  Wireless_Device
C 00  (Defined at Interface level)
";
        assert_eq!(
            parse_usb_ids(fixture, "0x0bda", "0x8156").as_deref(),
            Some("Realtek RTL8156 2.5GbE Ethernet Adapter")
        );
        assert_eq!(
            parse_usb_ids(fixture, "0e8d", "7961").as_deref(),
            Some("MediaTek Wireless_Device")
        );
        assert_eq!(parse_usb_ids(fixture, "0bda", "9999"), None);
    }

    #[test]
    fn builtin_gpu_table_resolves_modern_amd_and_intel_gpus() {
        assert_eq!(
            builtin_gpu_name("0x1002", "0x7550"),
            Some("AMD Radeon RX 9070 XT")
        );
        assert_eq!(builtin_gpu_name("1002", "150E"), Some("AMD Radeon 890M"));
        assert_eq!(builtin_gpu_name("0x8086", "0xe20b"), Some("Intel Arc B580"));
        assert_eq!(builtin_gpu_name("0x10de", "0x1234"), None);
    }

    #[test]
    fn helper_parsers_handle_cache_dmi_edac_and_virtual_nics() {
        assert_eq!(parse_cache_size_bytes("32768K"), Some(32 * 1024 * 1024));
        assert_eq!(parse_cache_size_bytes("64M"), Some(64 * 1024 * 1024));
        assert_eq!(clean_dmi_string("To be filled by O.E.M."), None);
        assert_eq!(
            clean_dmi_string("  ASUS   ROG STRIX X870E-E  ").as_deref(),
            Some("ASUS ROG STRIX X870E-E")
        );
        assert_eq!(normalize_edac_mem_type("Unbuffered-DDR5"), Some("DDR5"));
        assert_eq!(virtual_iface_label("lo"), "Loopback");
        assert_eq!(virtual_iface_label("tailscale0"), "Tailscale VPN");
        assert_eq!(virtual_iface_label("docker0"), "Docker Bridge");
    }

    #[test]
    fn parses_udev_dmi_memory_details_per_dimm() {
        let udev = "\
E:MEMORY_ARRAY_NUM_DEVICES=4
E:MEMORY_DEVICE_0_SIZE=0
E:MEMORY_DEVICE_0_LOCATOR=DIMM_A1
E:MEMORY_DEVICE_1_SIZE=34359738368
E:MEMORY_DEVICE_1_TYPE=DDR5
E:MEMORY_DEVICE_1_SPEED_MTS=4800
E:MEMORY_DEVICE_1_CONFIGURED_SPEED_MTS=6000
E:MEMORY_DEVICE_1_MANUFACTURER=G.Skill
E:MEMORY_DEVICE_1_PART_NUMBER=F5-6000J3038F16GX2-TZ5N
E:MEMORY_DEVICE_1_FORM_FACTOR=DIMM
E:MEMORY_DEVICE_1_LOCATOR=DIMM_A2
E:MEMORY_DEVICE_2_SIZE=0
E:MEMORY_DEVICE_3_SIZE=34359738368
E:MEMORY_DEVICE_3_TYPE=DDR5
E:MEMORY_DEVICE_3_SPEED_MTS=4800
E:MEMORY_DEVICE_3_MANUFACTURER=Unknown
E:MEMORY_DEVICE_3_PART_NUMBER=F5-6000J3038F16GX2-TZ5N
E:MEMORY_DEVICE_3_FORM_FACTOR=DIMM
";
        let (summary, slots_total, dimms) = parse_udev_dmi_memory_details(udev);
        assert_eq!(summary.as_deref(), Some("DDR5 · 6000 MT/s (2 DIMMs)"));
        assert_eq!(slots_total, Some(4));
        assert_eq!(dimms.len(), 4);
        assert_eq!(dimms[0].size_bytes, 0);
        assert_eq!(
            dimms[1],
            MemoryDimmInfo {
                slot: "DIMM_A2".to_string(),
                size_bytes: 34_359_738_368,
                mem_type: Some("DDR5".to_string()),
                speed_mts: Some(6000),
                manufacturer: Some("G.Skill".to_string()),
                part_number: Some("F5-6000J3038F16GX2-TZ5N".to_string()),
                form_factor: Some("DIMM".to_string()),
            }
        );
        assert_eq!(dimms[2].size_bytes, 0);
        // Device 3 has no LOCATOR (falls back to "DIMM 3"), Unknown manufacturer filtered out,
        // and no CONFIGURED_SPEED_MTS (falls back to SPEED_MTS = 4800).
        assert_eq!(dimms[3].slot, "DIMM 3");
        assert_eq!(dimms[3].speed_mts, Some(4800));
        assert_eq!(dimms[3].manufacturer, None);
    }

    #[test]
    fn formats_pcie_link_generations_and_widths() {
        assert_eq!(
            format_pcie_link(Some("32.0 GT/s PCIe"), Some("16")).as_deref(),
            Some("PCIe 5.0 x16")
        );
        assert_eq!(
            format_pcie_link(Some("16.0 GT/s PCIe"), Some("4")).as_deref(),
            Some("PCIe 4.0 x4")
        );
        assert_eq!(
            format_pcie_link(Some("8.0 GT/s PCIe"), Some("x8")).as_deref(),
            Some("PCIe 3.0 x8")
        );
        assert_eq!(
            format_pcie_link(Some("5.0 GT/s PCIe"), Some("1")).as_deref(),
            Some("PCIe 2.0 x1")
        );
        assert_eq!(
            format_pcie_link(Some("2.5 GT/s PCIe"), Some("4")).as_deref(),
            Some("PCIe 1.0 x4")
        );
        assert_eq!(
            format_pcie_link(Some("64.0 GT/s PCIe"), Some("16")).as_deref(),
            Some("PCIe 6.0 x16")
        );
        assert_eq!(format_pcie_link(Some("Unknown"), Some("0")), None);
        assert_eq!(format_pcie_link(None, None), None);
    }

    #[test]
    fn extracts_curated_cpu_isa_features() {
        let amd_cpuinfo = "\
processor\t: 0
model name\t: AMD Ryzen 9 9950X 16-Core Processor
flags\t\t: fpu vme de pse tsc msr pae avx2 aes sha_ni avx512f svm sse4_2
";
        assert_eq!(
            parse_cpuinfo_features(amd_cpuinfo),
            vec!["AVX-512", "AVX2", "AES-NI", "SHA", "AMD-V"]
        );

        let intel_cpuinfo = "\
processor\t: 0
flags\t\t: fpu vme vmx aes avx2
";
        assert_eq!(
            parse_cpuinfo_features(intel_cpuinfo),
            vec!["AVX2", "AES-NI", "VT-x"]
        );
        assert!(parse_cpuinfo_features("processor\t: 0\n").is_empty());
    }

    #[test]
    fn classifies_and_sorts_discrete_gpus_before_integrated() {
        const GIB: u64 = 1024 * 1024 * 1024;
        let make_gpu = |id: &str, name: &str, vram_gib: u64| GpuSnapshot {
            id: id.to_string(),
            name: name.to_string(),
            vendor: "AMD".to_string(),
            driver: "amdgpu".to_string(),
            busy_pct: 0.0,
            vram_used_bytes: 0,
            vram_total_bytes: vram_gib * GIB,
            temp_celsius: None,
            power_watts: None,
            is_discrete: None,
            pcie_link: None,
            pcie_max_link: None,
            rebar_enabled: None,
            fan_rpm: None,
        };

        let mut gpus = vec![
            make_gpu("card0", "AMD Radeon Graphics (Granite Ridge)", 4),
            make_gpu("card1", "Intel Arc A770", 16),
            make_gpu("card2", "AMD Radeon RX 9070 XT", 16),
            make_gpu("card3", "NVIDIA GeForce RTX 4090", 24),
        ];

        classify_and_sort_gpus(&mut gpus);

        // Discrete GPUs sorted by VRAM descending, then id ascending; iGPU last even with 4 GiB VRAM.
        assert_eq!(gpus[0].name, "NVIDIA GeForce RTX 4090");
        assert_eq!(gpus[0].is_discrete, Some(true));
        assert_eq!(gpus[1].name, "Intel Arc A770");
        assert_eq!(gpus[1].is_discrete, Some(true));
        assert_eq!(gpus[2].name, "AMD Radeon RX 9070 XT");
        assert_eq!(gpus[2].is_discrete, Some(true));
        assert_eq!(gpus[3].name, "AMD Radeon Graphics (Granite Ridge)");
        assert_eq!(gpus[3].is_discrete, Some(false));
    }

    #[test]
    fn parses_disk_io_scheduler_and_parent_whole_disk() {
        assert_eq!(
            parse_active_io_scheduler("[none] mq-deadline kyber bfq").as_deref(),
            Some("none")
        );
        assert_eq!(
            parse_active_io_scheduler("none [mq-deadline] bfq").as_deref(),
            Some("mq-deadline")
        );
        assert_eq!(parse_active_io_scheduler("none").as_deref(), Some("none"));
        assert_eq!(parse_active_io_scheduler(""), None);

        assert_eq!(
            parent_whole_disk_name("/dev/nvme0n1p2").as_deref(),
            Some("nvme0n1")
        );
        assert_eq!(
            parent_whole_disk_name("nvme1n1").as_deref(),
            Some("nvme1n1")
        );
        assert_eq!(parent_whole_disk_name("/dev/sda1").as_deref(), Some("sda"));
        assert_eq!(
            parent_whole_disk_name("/dev/mmcblk0p1").as_deref(),
            Some("mmcblk0")
        );
        assert_eq!(parent_whole_disk_name("loop0"), None);
    }
}
