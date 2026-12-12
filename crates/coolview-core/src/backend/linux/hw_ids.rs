//! Zero-root Linux hardware model identification via `amdgpu.ids`, `pci.ids`, `usb.ids`,
//! built-in modern GPU tables, DMI/EDAC sysfs, and one-time startup caching.

#[cfg(unix)]
use std::collections::{HashMap, HashSet};
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::path::{Path, PathBuf};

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
}

/// Cached network interface hardware metadata resolved once per interface name.
#[cfg(unix)]
#[derive(Debug, Clone)]
pub struct CachedNetMeta {
    pub model: Option<String>,
    pub is_virtual: bool,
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

    CachedDiskMeta {
        model,
        kind,
        total_bytes,
        hwmon_temp_path,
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
    let dev_dir = PathBuf::from(format!("/sys/class/net/{iface}/device"));
    if !dev_dir.exists() {
        return CachedNetMeta {
            model: Some(virtual_iface_label(iface).to_string()),
            is_virtual: true,
        };
    }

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
            };
        }
        cur = dir.parent();
    }

    CachedNetMeta {
        model: None,
        is_virtual: false,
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

/// Reads temperature in °C from a block device's cached `hwmon` `temp1_input` file.
#[cfg(unix)]
pub fn read_disk_hwmon_temp(temp_path: &Path) -> Option<f32> {
    read_trimmed_path(temp_path)?
        .parse::<f32>()
        .ok()
        .map(|millideg| millideg / 1000.0)
}

/// Sums unique L3 cache slices across `/sys/devices/system/cpu/cpu*/cache/index*`,
/// deduplicated by `shared_cpu_list` so multi-CCD CPUs (e.g. Ryzen 9 9950X) report total L3.
#[cfg(unix)]
pub fn read_cpu_l3_cache_bytes() -> Option<u64> {
    let cpu_root = Path::new("/sys/devices/system/cpu");
    let entries = fs::read_dir(cpu_root).ok()?;
    let mut seen_shared: HashSet<String> = HashSet::new();
    let mut total_bytes: u64 = 0;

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
            if read_trimmed_path(&idx_path.join("level")).as_deref() != Some("3") {
                continue;
            }
            let Some(size_str) = read_trimmed_path(&idx_path.join("size")) else {
                continue;
            };
            let Some(bytes) = parse_cache_size_bytes(&size_str) else {
                continue;
            };
            let shared_key = read_trimmed_path(&idx_path.join("shared_cpu_list"))
                .unwrap_or_else(|| "cpu0".to_string());
            if seen_shared.insert(shared_key) {
                total_bytes = total_bytes.saturating_add(bytes);
            }
        }
    }

    (total_bytes > 0).then_some(total_bytes)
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

/// Parses systemd's world-readable `/run/udev/data/+dmi:id` for real consumer & server
/// RAM specs (e.g. `"DDR5 · 6000 MT/s (2 DIMMs)"`) without requiring root privileges.
pub fn parse_udev_dmi_memory(content: &str) -> Option<String> {
    let mut mem_type: Option<&'static str> = None;
    let mut configured_mts: Option<u32> = None;
    let mut rated_mts: Option<u32> = None;
    let mut populated_dimms: usize = 0;

    for line in content.lines() {
        let Some(kv) = line.strip_prefix("E:") else {
            continue;
        };
        let Some((key, val)) = kv.split_once('=') else {
            continue;
        };
        if !key.starts_with("MEMORY_DEVICE_") {
            continue;
        }
        if key.ends_with("_SIZE") {
            if val.trim().parse::<u64>().is_ok_and(|bytes| bytes > 0) {
                populated_dimms += 1;
            }
        } else if key.ends_with("_TYPE") {
            if let Some(norm) = normalize_edac_mem_type(val) {
                mem_type.get_or_insert(norm);
            }
        } else if key.ends_with("_CONFIGURED_SPEED_MTS") {
            if let Ok(mts) = val.trim().parse::<u32>()
                && mts > 0
            {
                configured_mts = Some(configured_mts.map_or(mts, |prev| prev.max(mts)));
            }
        } else if key.ends_with("_SPEED_MTS")
            && let Ok(mts) = val.trim().parse::<u32>()
            && mts > 0
        {
            rated_mts = Some(rated_mts.map_or(mts, |prev| prev.max(mts)));
        }
    }

    let mut parts: Vec<String> = Vec::new();
    if let Some(t) = mem_type {
        parts.push(t.to_string());
    }
    if let Some(mts) = configured_mts.or(rated_mts) {
        parts.push(format!("{mts} MT/s"));
    }
    if parts.is_empty() {
        return None;
    }
    let base = parts.join(" · ");
    if populated_dimms > 0 {
        Some(format!("{base} ({populated_dimms} DIMMs)"))
    } else {
        Some(base)
    }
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
        assert_eq!(
            parse_udev_dmi_memory(udev).as_deref(),
            Some("DDR5 · 6000 MT/s (2 DIMMs)")
        );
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
}
