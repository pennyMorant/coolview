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
}
