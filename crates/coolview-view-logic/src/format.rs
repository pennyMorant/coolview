//! Pure value & unit formatting helpers for Coolview UI layers.

/// Format a byte count using IEC binary units (B, KiB, MiB, GiB, TiB).
pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;

    let value = bytes as f64;
    if value < KIB {
        format!("{bytes} B")
    } else if value < MIB {
        format!("{:.1} KiB", value / KIB)
    } else if value < GIB {
        format!("{:.1} MiB", value / MIB)
    } else if value < TIB {
        format!("{:.2} GiB", value / GIB)
    } else {
        format!("{:.2} TiB", value / TIB)
    }
}

/// Format a bytes-per-second throughput rate (B/s, KB/s, MB/s, GB/s).
pub fn format_bps(bps: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;

    let value = bps as f64;
    if value < KB {
        format!("{bps} B/s")
    } else if value < MB {
        format!("{:.1} KB/s", value / KB)
    } else if value < GB {
        format!("{:.1} MB/s", value / MB)
    } else {
        format!("{:.2} GB/s", value / GB)
    }
}

/// Format a percentage value with one decimal place (e.g. `42.5%`).
pub fn format_pct(pct: f32) -> String {
    if !pct.is_finite() {
        return "0.0%".to_string();
    }
    let clamped = pct.max(0.0);
    format!("{clamped:.1}%")
}

/// Format a CPU frequency in MHz (e.g. `4.38 GHz` or `800 MHz`).
pub fn format_freq_mhz(mhz: u32) -> String {
    if mhz >= 1000 {
        format!("{:.2} GHz", mhz as f64 / 1000.0)
    } else {
        format!("{mhz} MHz")
    }
}

/// Format a duration in seconds as human-readable uptime (e.g. `4d 11h 23m`).
pub fn format_uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;

    if days > 0 {
        format!("{days}d {hours}h {mins}m")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else if mins > 0 {
        format!("{mins}m")
    } else {
        format!("{secs}s")
    }
}

/// Format a CPU frequency concisely for compact core cells (e.g. `5.62G` or `800M`).
pub fn compact_freq_ghz(mhz: u32) -> String {
    if mhz >= 1000 {
        format!("{:.2}G", mhz as f64 / 1000.0)
    } else if mhz > 0 {
        format!("{mhz}M")
    } else {
        "—".to_string()
    }
}

/// Extract a crisp, zero-overflow CPU model badge for sidebar pulse cards.
///
/// Examples:
/// - `"AMD Ryzen 9 9950X3D 16-Core Processor"` -> `"9950X3D"`
/// - `"AMD Ryzen 7 7840HS w/ Radeon 780M Graphics"` -> `"7840HS"`
/// - `"Intel(R) Core(TM) Ultra 9 285K"` -> `"Ultra 9 285K"`
/// - `"Intel(R) Core(TM) i9-14900K"` -> `"i9-14900K"`
/// - `"Apple M4 Max"` -> `"M4 Max"`
pub fn compact_cpu_model(raw: &str) -> String {
    let cleaned = raw
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace("(tm)", "")
        .replace("(r)", "");
    let base = cleaned
        .split(" w/ ")
        .next()
        .unwrap_or(&cleaned)
        .split(" with ")
        .next()
        .unwrap_or(&cleaned)
        .split(" @ ")
        .next()
        .unwrap_or(&cleaned);

    let tokens: Vec<&str> = base.split_whitespace().collect();
    if tokens.is_empty() {
        return "CPU".to_string();
    }

    // Intel Core Ultra: "Ultra 9 285K"
    if let Some(pos) = tokens.iter().position(|t| t.eq_ignore_ascii_case("Ultra")) {
        let slice = &tokens[pos..tokens.len().min(pos + 3)];
        if !slice.is_empty() {
            return slice.join(" ");
        }
    }

    // Intel Core i3/i5/i7/i9-XXXXX
    if let Some(tok) = tokens.iter().find(|t| {
        let lower = t.to_ascii_lowercase();
        (lower.starts_with("i3-")
            || lower.starts_with("i5-")
            || lower.starts_with("i7-")
            || lower.starts_with("i9-"))
            && t.len() >= 5
    }) {
        return (*tok).to_string();
    }

    // Apple Silicon: "M1/M2/M3/M4 [Pro|Max|Ultra]"
    if let Some(pos) = tokens
        .iter()
        .position(|t| t.starts_with('M') && t.len() == 2 && t.as_bytes()[1].is_ascii_digit())
    {
        let next_is_tier = tokens
            .get(pos + 1)
            .is_some_and(|n| matches!(*n, "Pro" | "Max" | "Ultra"));
        let end = if next_is_tier { pos + 2 } else { pos + 1 };
        return tokens[pos..end].join(" ");
    }

    // AMD Ryzen / Threadripper / EPYC: pick the 4-digit SKU token (e.g. 9950X3D, 7840HS, 7950X)
    if let Some(sku) = tokens.iter().find(|t| {
        let digits = t.bytes().take_while(|b| b.is_ascii_digit()).count();
        digits >= 4 && !t.ends_with("-Core") && !t.ends_with("-core")
    }) {
        return (*sku).to_string();
    }

    // Fallback: drop common boilerplate tokens and keep concise
    let filtered: Vec<&str> = tokens
        .into_iter()
        .filter(|t| {
            let l = t.to_ascii_lowercase();
            !matches!(
                l.as_str(),
                "amd" | "intel" | "core" | "processor" | "cpu" | "gen"
            ) && !l.ends_with("-core")
                && !l.ends_with("th")
        })
        .take(2)
        .collect();

    if filtered.is_empty() {
        truncate_chars(raw.trim(), 14)
    } else {
        truncate_chars(&filtered.join(" "), 14)
    }
}

/// Extract a crisp memory generation + frequency label for sidebar pulse cards.
///
/// Examples:
/// - `Some("DDR5 6000 MT/s (2 DIMMs)")` -> `"DDR5 6000"`
/// - `Some("LPDDR5X 6400 MT/s (2 DIMMs)")` -> `"LPDDR5X 6400"`
/// - `Some("DDR5")` -> `"DDR5"`
/// - `None` -> `"内存"`
pub fn compact_memory_label(spec: Option<&str>) -> String {
    let Some(raw) = spec.map(str::trim).filter(|s| !s.is_empty()) else {
        return "内存".to_string();
    };
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    if tokens.is_empty() {
        return "内存".to_string();
    }
    let mem_gen = tokens[0];
    let speed = tokens
        .iter()
        .skip(1)
        .find(|t| t.bytes().all(|b| b.is_ascii_digit()) && t.len() >= 3);
    match speed {
        Some(mts) => format!("{mem_gen} {mts}"),
        None => truncate_chars(mem_gen, 12),
    }
}

/// Extract a crisp GPU model badge for sidebar pulse cards.
///
/// Examples:
/// - `"AMD Radeon RX 9070 XT"` -> `"RX 9070 XT"`
/// - `"AMD Radeon RX 9070 / 9070 XT"` -> `"RX 9070 XT"`
/// - `"NVIDIA GeForce RTX 4090"` -> `"RTX 4090"`
/// - `"Intel Arc B580 Graphics"` -> `"Arc B580"`
/// - `"AMD Radeon 780M Graphics"` -> `"Radeon 780M"`
pub fn compact_gpu_model(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "GPU".to_string();
    }
    let cleaned = trimmed
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace(" Graphics", "")
        .replace(" Series", "")
        .replace(" Laptop GPU", "");

    // Handle slash combos like "AMD Radeon RX 9070 / 9070 XT" -> prefer rightmost SKU if it looks like a full model
    if let Some((left, right)) = cleaned.split_once(" / ") {
        let left_tokens: Vec<&str> = left.split_whitespace().collect();
        let right_trim = right.trim();
        if let Some(prefix) = left_tokens
            .iter()
            .find(|t| matches!(**t, "RX" | "RTX" | "GTX" | "Arc"))
        {
            if right_trim.starts_with(prefix) {
                return truncate_chars(right_trim, 14);
            }
            return truncate_chars(&format!("{prefix} {right_trim}"), 14);
        }
    }

    let tokens: Vec<&str> = cleaned.split_whitespace().collect();
    if let Some(pos) = tokens
        .iter()
        .position(|t| matches!(*t, "RX" | "RTX" | "GTX" | "Arc" | "Radeon"))
    {
        // If "Radeon" is immediately followed by "RX", start from "RX"
        let start = if tokens[pos] == "Radeon" && tokens.get(pos + 1) == Some(&"RX") {
            pos + 1
        } else {
            pos
        };
        return truncate_chars(&tokens[start..tokens.len().min(start + 3)].join(" "), 14);
    }

    truncate_chars(&cleaned, 14)
}

/// Extract a crisp disk model badge for sidebar pulse cards.
///
/// Examples:
/// - `("Samsung SSD 990 PRO 2TB", "nvme0n1")` -> `"990 PRO"`
/// - `("WD_BLACK SN850X 2000GB", "nvme0n1")` -> `"SN850X"`
pub fn compact_disk_model(raw: &str, fallback_name: &str) -> String {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    if tokens.is_empty() {
        return truncate_chars(fallback_name, 12);
    }
    let filtered: Vec<&str> = tokens
        .into_iter()
        .filter(|t| {
            let l = t.to_ascii_lowercase();
            !matches!(
                l.as_str(),
                "samsung"
                    | "ssd"
                    | "nvme"
                    | "wd_black"
                    | "western"
                    | "digital"
                    | "crucial"
                    | "kingston"
                    | "kioxia"
                    | "sk"
                    | "hynix"
                    | "solidigm"
                    | "sabrent"
                    | "micron"
                    | "intel"
                    | "heatsink"
                    | "with"
            ) && !(l.ends_with("tb") || l.ends_with("gb"))
        })
        .take(2)
        .collect();

    if filtered.is_empty() {
        truncate_chars(fallback_name, 12)
    } else {
        truncate_chars(&filtered.join(" "), 12)
    }
}

/// Extract a crisp network adapter label for sidebar pulse cards.
///
/// Examples:
/// - `(Some("Intel Ethernet Controller I225-V"), "enp8s0")` -> `"I225-V"`
/// - `(Some("Realtek RTL8125 2.5GbE Controller"), "enp5s0")` -> `"RTL8125"`
pub fn compact_nic_model(model: Option<&str>, iface: &str) -> String {
    let Some(raw) = model.map(str::trim).filter(|s| !s.is_empty()) else {
        return truncate_chars(iface, 12);
    };
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    // Prefer alphanumeric hardware chip codes (e.g. I225-V, RTL8125, AX210, MT7925, E810)
    if let Some(code) = tokens.iter().find(|t| {
        let has_alpha = t.bytes().any(|b| b.is_ascii_alphabetic());
        let has_digit = t.bytes().any(|b| b.is_ascii_digit());
        has_alpha
            && has_digit
            && !t.to_ascii_lowercase().ends_with("gbe")
            && !t.to_ascii_lowercase().starts_with("wi-fi")
    }) {
        return truncate_chars(code, 12);
    }
    truncate_chars(iface, 12)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Derive 2 crisp uppercase letters for an application or process avatar badge.
pub fn avatar_initials(name: &str) -> String {
    let tokens: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect();

    if tokens.len() >= 2 {
        let mut out = String::with_capacity(2);
        if let Some(c1) = tokens[0].chars().next() {
            out.extend(c1.to_uppercase());
        }
        if let Some(c2) = tokens[1].chars().next() {
            out.extend(c2.to_uppercase());
        }
        return out;
    }

    if let Some(token) = tokens.first() {
        let chars: Vec<char> = token.chars().collect();
        if chars.len() >= 2 {
            // Prefer CamelCase boundary (e.g. "CoolView" -> "CV") when present.
            if let Some(second_upper) = chars.iter().skip(1).find(|c| c.is_uppercase()) {
                let mut out = String::with_capacity(2);
                out.extend(chars[0].to_uppercase());
                out.extend(second_upper.to_uppercase());
                return out;
            }
            let mut out = String::with_capacity(2);
            out.extend(chars[0].to_uppercase());
            out.extend(chars[1].to_uppercase());
            return out;
        }
        if let Some(first) = chars.first() {
            return first.to_uppercase().to_string();
        }
    }

    "??".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_bytes_across_iec_units() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(1024 * 1024 * 12), "12.0 MiB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.00 GiB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024 * 1024), "3.00 TiB");
    }

    #[test]
    fn formats_throughput_bps() {
        assert_eq!(format_bps(0), "0 B/s");
        assert_eq!(format_bps(999), "999 B/s");
        assert_eq!(format_bps(1_500), "1.5 KB/s");
        assert_eq!(format_bps(12_500_000), "12.5 MB/s");
        assert_eq!(format_bps(2_500_000_000), "2.50 GB/s");
    }

    #[test]
    fn formats_percentages_and_handles_non_finite() {
        assert_eq!(format_pct(0.0), "0.0%");
        assert_eq!(format_pct(42.56), "42.6%");
        assert_eq!(format_pct(-3.2), "0.0%");
        assert_eq!(format_pct(f32::NAN), "0.0%");
        assert_eq!(format_pct(f32::INFINITY), "0.0%");
    }

    #[test]
    fn formats_frequency() {
        assert_eq!(format_freq_mhz(800), "800 MHz");
        assert_eq!(format_freq_mhz(1000), "1.00 GHz");
        assert_eq!(format_freq_mhz(4380), "4.38 GHz");
    }

    #[test]
    fn formats_uptime() {
        assert_eq!(format_uptime(45), "45s");
        assert_eq!(format_uptime(125), "2m");
        assert_eq!(format_uptime(3 * 3600 + 14 * 60), "3h 14m");
        assert_eq!(
            format_uptime(4 * 86_400 + 11 * 3600 + 23 * 60),
            "4d 11h 23m"
        );
    }

    #[test]
    fn derives_crisp_avatar_initials() {
        assert_eq!(avatar_initials("Visual Studio Code"), "VS");
        assert_eq!(avatar_initials("org.mozilla.firefox"), "OM");
        assert_eq!(avatar_initials("docker-proxy"), "DP");
        assert_eq!(avatar_initials("CoolView"), "CV");
        assert_eq!(avatar_initials("firefox"), "FI");
        assert_eq!(avatar_initials("x"), "X");
        assert_eq!(avatar_initials("   "), "??");
    }

    #[test]
    fn compacts_hardware_models_for_sidebar_cards() {
        assert_eq!(
            compact_cpu_model("AMD Ryzen 9 9950X3D 16-Core Processor"),
            "9950X3D"
        );
        assert_eq!(
            compact_cpu_model("AMD Ryzen 7 7840HS w/ Radeon 780M Graphics"),
            "7840HS"
        );
        assert_eq!(
            compact_cpu_model("Intel(R) Core(TM) Ultra 9 285K"),
            "Ultra 9 285K"
        );
        assert_eq!(
            compact_cpu_model("13th Gen Intel(R) Core(TM) i9-14900K"),
            "i9-14900K"
        );
        assert_eq!(compact_cpu_model("Apple M4 Max"), "M4 Max");

        assert_eq!(
            compact_memory_label(Some("DDR5 6000 MT/s (2 DIMMs)")),
            "DDR5 6000"
        );
        assert_eq!(
            compact_memory_label(Some("LPDDR5X 6400 MT/s (2 DIMMs)")),
            "LPDDR5X 6400"
        );
        assert_eq!(compact_memory_label(Some("DDR5")), "DDR5");
        assert_eq!(compact_memory_label(None), "内存");

        assert_eq!(compact_gpu_model("AMD Radeon RX 9070 XT"), "RX 9070 XT");
        assert_eq!(
            compact_gpu_model("AMD Radeon RX 9070 / 9070 XT"),
            "RX 9070 XT"
        );
        assert_eq!(compact_gpu_model("NVIDIA GeForce RTX 4090"), "RTX 4090");
        assert_eq!(compact_gpu_model("Intel Arc B580 Graphics"), "Arc B580");
        assert_eq!(compact_gpu_model("AMD Radeon 780M Graphics"), "Radeon 780M");

        assert_eq!(
            compact_disk_model("Samsung SSD 990 PRO 2TB", "nvme0n1"),
            "990 PRO"
        );
        assert_eq!(
            compact_disk_model("WD_BLACK SN850X 2000GB", "nvme0n1"),
            "SN850X"
        );
        assert_eq!(
            compact_nic_model(Some("Intel Ethernet Controller I225-V"), "enp8s0"),
            "I225-V"
        );
        assert_eq!(
            compact_nic_model(Some("Realtek RTL8125 2.5GbE Controller"), "enp5s0"),
            "RTL8125"
        );
        assert_eq!(compact_freq_ghz(5620), "5.62G");
        assert_eq!(compact_freq_ghz(800), "800M");
    }
}
