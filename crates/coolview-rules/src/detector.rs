use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::schema::{RuleTargetKind, SoftwareRule, VersionSourceKind};
use crate::version::{extract_version_from_text, normalize_version_str};

/// Result of probing the local filesystem for a declarative software rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedRuleInstance {
    pub rule_id: String,
    pub install_path: PathBuf,
    pub detected_version: Option<String>,
    pub build_number: Option<String>,
    pub verified_entry: Option<PathBuf>,
}

/// Expand leading `~` or `~/` using the current user's home directory.
pub fn expand_tilde(path: &str) -> PathBuf {
    let trimmed = path.trim();
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    if trimmed == "~"
        && let Some(home) = dirs::home_dir()
    {
        return home;
    }
    PathBuf::from(trimmed)
}

/// Expand a directory search pattern that may contain a trailing `*` prefix wildcard
/// (e.g. `/opt/RustRover*` or `~/Applications/android-studio*`).
pub fn expand_glob_dir(pattern: &str) -> Vec<PathBuf> {
    let expanded = expand_tilde(pattern);
    let raw = expanded.to_string_lossy();
    if !raw.contains('*') {
        return if expanded.exists() {
            vec![expanded]
        } else {
            Vec::new()
        };
    }

    let Some(parent) = expanded.parent() else {
        return Vec::new();
    };
    let Some(file_pat) = expanded.file_name().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };

    let mut matches = Vec::new();
    let lower_pat = file_pat.to_ascii_lowercase();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if wildcard_matches(&lower_pat, &name) {
            matches.push(entry.path());
        }
    }
    matches.sort();
    matches
}

fn wildcard_matches(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let mut pos = 0usize;
    for (idx, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if idx == 0 {
            if !text.starts_with(part) {
                return false;
            }
            pos = part.len();
        } else if idx == parts.len() - 1 {
            if !text[pos..].ends_with(part) {
                return false;
            }
        } else if let Some(found) = text[pos..].find(part) {
            pos += found + part.len();
        } else {
            return false;
        }
    }
    true
}

/// Read version and buildNumber from JetBrains / Android Studio `product-info.json`.
pub fn read_product_info_json(dir: &Path) -> Option<(String, Option<String>)> {
    let path = dir.join("product-info.json");
    let raw = fs::read_to_string(path).ok()?;
    let json: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let version = json
        .get("version")
        .and_then(|v| v.as_str())
        .map(normalize_version_str)
        .filter(|v| !v.is_empty())?;
    let build = json
        .get("buildNumber")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    Some((version, build))
}

/// Read build/version string from `build.txt`.
pub fn read_build_txt(dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(dir.join("build.txt")).ok()?;
    let line = raw.lines().next()?.trim();
    if line.is_empty() {
        return None;
    }
    extract_version_from_text(line, None).or_else(|| Some(line.to_string()))
}

/// Read version from `resources/app/package.json` or `package.json` (Electron / Node apps).
pub fn read_package_json_version(dir: &Path) -> Option<String> {
    for rel in ["resources/app/package.json", "package.json"] {
        let path = dir.join(rel);
        if let Ok(raw) = fs::read_to_string(path)
            && let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw)
            && let Some(ver) = json.get("version").and_then(|v| v.as_str())
        {
            let norm = normalize_version_str(ver);
            if !norm.is_empty() {
                return Some(norm);
            }
        }
    }
    None
}

/// Read version from an explicit or conventional version file inside `dir`.
pub fn read_version_file(
    dir: &Path,
    rel_path: Option<&str>,
    custom_regex: Option<&str>,
) -> Option<String> {
    let candidates: Vec<&str> = if let Some(rel) = rel_path {
        vec![rel]
    } else {
        vec!["VERSION", "version", "version.txt", "application.ini"]
    };
    for rel in candidates {
        let path = dir.join(rel);
        if let Ok(raw) = fs::read_to_string(path)
            && let Some(ver) = extract_version_from_text(&raw, custom_regex)
        {
            return Some(ver);
        }
    }
    None
}

/// Detect local version and optional build number for a rule at `install_path`.
pub fn detect_local_version(
    rule: &SoftwareRule,
    install_path: &Path,
) -> (Option<String>, Option<String>) {
    let custom_re = rule.detect.version_regex.as_deref();

    match rule.detect.version_source {
        VersionSourceKind::ProductInfoJson => {
            if let Some((v, b)) = read_product_info_json(install_path) {
                return (Some(v), b);
            }
            if let Some(b) = read_build_txt(install_path) {
                return (Some(b.clone()), Some(b));
            }
        }
        VersionSourceKind::BuildTxt => {
            if let Some(b) = read_build_txt(install_path) {
                return (Some(b.clone()), Some(b));
            }
        }
        VersionSourceKind::PackageJson => {
            if let Some(v) = read_package_json_version(install_path) {
                return (Some(v), None);
            }
        }
        VersionSourceKind::VersionFile => {
            if let Some(v) =
                read_version_file(install_path, rule.detect.version_file.as_deref(), custom_re)
            {
                return (Some(v), None);
            }
        }
        VersionSourceKind::Filename => {
            let name = install_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            if let Some(v) = extract_version_from_text(name, custom_re) {
                return (Some(v), None);
            }
        }
        VersionSourceKind::Cli => {
            if let Some(v) = probe_cli_version(rule, install_path, custom_re) {
                return (Some(v), None);
            }
        }
        VersionSourceKind::Dpkg | VersionSourceKind::Rpm => {
            // Handled via system package DB query in coolview-market/coolview-app.
        }
        VersionSourceKind::Auto => {
            if install_path.is_dir() {
                if let Some((v, b)) = read_product_info_json(install_path) {
                    return (Some(v), b);
                }
                if let Some(v) = read_package_json_version(install_path) {
                    return (Some(v), None);
                }
                if let Some(v) =
                    read_version_file(install_path, rule.detect.version_file.as_deref(), custom_re)
                {
                    return (Some(v), None);
                }
                if let Some(b) = read_build_txt(install_path) {
                    return (Some(b.clone()), Some(b));
                }
            }
            let name = install_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            if let Some(v) = extract_version_from_text(name, custom_re) {
                return (Some(v), None);
            }
            if rule.target_kind == RuleTargetKind::Binary
                && let Some(v) = probe_cli_version(rule, install_path, custom_re)
            {
                return (Some(v), None);
            }
        }
    }

    (None, None)
}

fn probe_cli_version(
    rule: &SoftwareRule,
    install_path: &Path,
    custom_regex: Option<&str>,
) -> Option<String> {
    let exe = if install_path.is_file() {
        install_path.to_path_buf()
    } else {
        rule.detect
            .verify_entries
            .iter()
            .map(|rel| install_path.join(rel))
            .find(|p| p.is_file())?
    };

    let args: Vec<&str> = if rule.detect.version_args.is_empty() {
        vec!["--version"]
    } else {
        rule.detect
            .version_args
            .iter()
            .map(String::as_str)
            .collect()
    };

    let output = Command::new(&exe).args(&args).output().ok()?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    extract_version_from_text(&combined, custom_regex)
}

/// Probe the local filesystem for a directory or standalone binary installation matching `rule`.
pub fn probe_rule_local_install(rule: &SoftwareRule) -> Option<DetectedRuleInstance> {
    match rule.target_kind {
        RuleTargetKind::Directory => {
            for pat in &rule.detect.search_dirs {
                for dir in expand_glob_dir(pat) {
                    if !dir.is_dir() {
                        continue;
                    }
                    let verified_entry = if rule.detect.verify_entries.is_empty() {
                        None
                    } else {
                        let found = rule
                            .detect
                            .verify_entries
                            .iter()
                            .map(|rel| dir.join(rel))
                            .find(|p| p.is_file());
                        if found.is_none() {
                            continue;
                        }
                        found
                    };
                    let (detected_version, build_number) = detect_local_version(rule, &dir);
                    return Some(DetectedRuleInstance {
                        rule_id: rule.id.clone(),
                        install_path: dir,
                        detected_version,
                        build_number,
                        verified_entry,
                    });
                }
            }
        }
        RuleTargetKind::Binary => {
            let search_roots = [
                expand_tilde("~/.local/bin"),
                PathBuf::from("/usr/local/bin"),
                expand_tilde("~/.cargo/bin"),
                expand_tilde("~/go/bin"),
            ];
            for bin_name in &rule.detect.binary_names {
                for root in &search_roots {
                    let candidate = root.join(bin_name);
                    if candidate.is_file() {
                        let (detected_version, build_number) =
                            detect_local_version(rule, &candidate);
                        return Some(DetectedRuleInstance {
                            rule_id: rule.id.clone(),
                            install_path: candidate.clone(),
                            detected_version,
                            build_number,
                            verified_entry: Some(candidate),
                        });
                    }
                }
            }
        }
        _ => {}
    }
    None
}

/// Validate file magic bytes before extraction/installation so HTML error or login pages
/// are never mistakenly unpacked or executed as binaries/archives.
pub fn verify_archive_magic_bytes(
    path: &Path,
    expected_format: Option<&str>,
) -> Result<&'static str, String> {
    let mut file =
        fs::File::open(path).map_err(|e| format!("failed to open {}: {e}", path.display()))?;
    let mut buf = [0u8; 64];
    let n = file
        .read(&mut buf)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    if n < 4 {
        return Err("downloaded file is too small to be a valid package".to_string());
    }
    let head = &buf[..n];

    // Explicitly reject HTML/XML error or login pages.
    let head_str = String::from_utf8_lossy(head)
        .trim_start()
        .to_ascii_lowercase();
    if head_str.starts_with("<!doctype")
        || head_str.starts_with("<html")
        || head_str.starts_with("<?xml")
    {
        return Err(
            "downloaded file appears to be an HTML/XML page instead of a package".to_string(),
        );
    }

    let detected = if head.starts_with(&[0x7f, b'E', b'L', b'F']) {
        "elf"
    } else if head.starts_with(&[0x1f, 0x8b]) {
        "tar.gz"
    } else if n >= 6 && head.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0x00]) {
        "tar.xz"
    } else if head.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        "tar.zst"
    } else if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        "zip"
    } else if n >= 8 && head.starts_with(b"!<arch>\n") {
        "deb"
    } else if head.starts_with(&[0xed, 0xab, 0xee, 0xdb]) {
        "rpm"
    } else {
        return Err(format!(
            "unrecognized package magic bytes: {:02x?}",
            &head[..4]
        ));
    };

    if let Some(exp) = expected_format {
        let exp_norm = exp.trim().trim_start_matches('.').to_ascii_lowercase();
        let compatible = matches!(
            (exp_norm.as_str(), detected),
            ("appimage" | "binary" | "elf", "elf")
                | ("tgz" | "tar.gz" | "gz", "tar.gz")
                | ("txz" | "tar.xz" | "xz", "tar.xz")
                | ("tzst" | "tar.zst" | "zst", "tar.zst")
                | ("zip", "zip")
                | ("deb", "deb")
                | ("rpm", "rpm")
        );
        if !compatible {
            return Err(format!(
                "magic bytes mismatch: expected '{exp_norm}', detected '{detected}'"
            ));
        }
    }

    Ok(detected)
}
