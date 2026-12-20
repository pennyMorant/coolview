use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use coolview_rules::{
    InstallRule, ProviderKind, SoftwareRule, VendorAdapter, extract_version_from_text,
    normalize_version_str, verify_archive_magic_bytes,
};
use regex::Regex;

use crate::model::CpuArch;
use crate::third_party_updates::TrackedTargetKind;

const HTTPS_SCHEME: &str = "https";
const ANDROID_STUDIO_UPDATES_HOST: &str = "dl.google.com";
const ANDROID_STUDIO_UPDATES_PATH: &str = "/android/studio/patches/updates.xml";
const ANDROID_STUDIO_DL_HOST: &str = "redirector.gvt1.com";
const ANDROID_STUDIO_RELEASE_HOST: &str = "developer.android.com";
const JETBRAINS_API_HOST: &str = "data.services.jetbrains.com";
const GITLAB_DEFAULT_HOST: &str = "gitlab.com";
const CODEBERG_DEFAULT_HOST: &str = "codeberg.org";

/// Resolved remote update information returned by a declarative rule provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRuleUpdate {
    pub version: String,
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
    pub asset_format: Option<String>,
    pub sha256: Option<String>,
    pub release_url: Option<String>,
    pub notes: Option<String>,
    pub is_manual_only: bool,
}

fn curl_get_text(url: &str) -> Result<String, String> {
    let output = Command::new("curl")
        .args([
            "-fsSL",
            "--connect-timeout",
            "10",
            "--max-time",
            "25",
            "-A",
            "Coolview-RuleEngine/1.0",
            url,
        ])
        .output()
        .map_err(|e| format!("failed to run curl: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("HTTP fetch failed: {}", stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn curl_resolve_redirect_url(url: &str) -> Result<String, String> {
    let output = Command::new("curl")
        .args([
            "-fsSLI",
            "--connect-timeout",
            "10",
            "--max-time",
            "20",
            "-A",
            "Coolview-RuleEngine/1.0",
            "-o",
            "/dev/null",
            "-w",
            "%{url_effective}",
            url,
        ])
        .output()
        .map_err(|e| format!("failed to run curl HEAD: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("redirect probe failed: {}", stderr.trim()));
    }
    let final_url = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if final_url.is_empty() {
        return Err("redirect probe returned empty effective URL".to_string());
    }
    Ok(final_url)
}

/// Resolve the latest version and download asset for any non-GitHub / non-crates rule.
pub fn resolve_rule_update(
    rule: &SoftwareRule,
    arch: CpuArch,
) -> Result<ResolvedRuleUpdate, String> {
    match rule.provider.kind {
        ProviderKind::VendorFeed => resolve_vendor_feed(rule, arch),
        ProviderKind::RedirectUrl => resolve_redirect_provider(rule),
        ProviderKind::GitLabRelease => resolve_gitlab_release(rule, arch),
        ProviderKind::CodebergRelease => resolve_codeberg_release(rule, arch),
        ProviderKind::ManualDownload => Ok(ResolvedRuleUpdate {
            version: String::new(),
            download_url: None,
            asset_name: None,
            asset_format: rule.install.archive_format.clone(),
            sha256: None,
            release_url: rule
                .provider
                .resolved_url()
                .or_else(|| rule.provider.homepage.clone()),
            notes: Some("Manual official download — use local package upgrade".to_string()),
            is_manual_only: true,
        }),
        ProviderKind::GitHubRelease | ProviderKind::CratesIo => {
            Err("GitHub and crates.io rules are handled by the primary provider".to_string())
        }
    }
}

fn resolve_vendor_feed(rule: &SoftwareRule, arch: CpuArch) -> Result<ResolvedRuleUpdate, String> {
    let adapter = rule
        .provider
        .adapter
        .ok_or_else(|| format!("rule '{}' missing vendor adapter", rule.id))?;
    match adapter {
        VendorAdapter::AndroidStudio => {
            let channel = rule.provider.channel.as_deref().unwrap_or("release");
            let url = format!(
                "{HTTPS_SCHEME}://{ANDROID_STUDIO_UPDATES_HOST}{ANDROID_STUDIO_UPDATES_PATH}"
            );
            let xml = curl_get_text(&url)?;
            parse_android_studio_updates_xml(&xml, channel)
        }
        VendorAdapter::JetBrains => {
            let code = rule
                .provider
                .product_code
                .as_deref()
                .ok_or_else(|| format!("rule '{}' missing product_code", rule.id))?;
            let release_type = match rule.provider.channel.as_deref() {
                Some("eap" | "beta" | "canary") => "eap",
                _ => "release",
            };
            let url = format!(
                "{HTTPS_SCHEME}://{JETBRAINS_API_HOST}/products/releases?code={code}&latest=true&type={release_type}"
            );
            let body = curl_get_text(&url)?;
            parse_jetbrains_release_json(&body, code, arch)
        }
        VendorAdapter::JsonFeed => {
            let url = rule
                .provider
                .resolved_url()
                .ok_or_else(|| format!("rule '{}' missing feed_url", rule.id))?;
            let body = curl_get_text(&url)?;
            parse_generic_json_feed(&body, rule)
        }
        VendorAdapter::HtmlRegex => {
            let url = rule
                .provider
                .resolved_url()
                .ok_or_else(|| format!("rule '{}' missing feed_url", rule.id))?;
            let body = curl_get_text(&url)?;
            parse_generic_html_regex(&body, rule)
        }
    }
}

/// Parse Google's official Android Studio `updates.xml` to extract the latest version
/// for the requested channel (`release`, `beta`, `canary`) and construct the Linux `.tar.gz` URL.
pub fn parse_android_studio_updates_xml(
    xml: &str,
    channel: &str,
) -> Result<ResolvedRuleUpdate, String> {
    let wanted_status = match channel.to_ascii_lowercase().as_str() {
        "canary" => "canary",
        "beta" => "beta",
        _ => "release",
    };

    let channel_re = Regex::new(r#"(?is)<channel\b[^>]*\bstatus="([^"]+)"[^>]*>(.*?)</channel>"#)
        .map_err(|e| e.to_string())?;
    let build_re =
        Regex::new(r#"(?is)<build\b[^>]*\bversion="([^"]+)"[^>]*\bfullNumber="([^"]+)"[^>]*>"#)
            .map_err(|e| e.to_string())?;
    let build_alt_re =
        Regex::new(r#"(?is)<build\b[^>]*\bfullNumber="([^"]+)"[^>]*\bversion="([^"]+)"[^>]*>"#)
            .map_err(|e| e.to_string())?;

    let mut best: Option<(String, String)> = None;

    for cap in channel_re.captures_iter(xml) {
        let status = cap.get(1).map(|m| m.as_str()).unwrap_or_default();
        if !status.eq_ignore_ascii_case(wanted_status) {
            continue;
        }
        let inner = cap.get(2).map(|m| m.as_str()).unwrap_or_default();
        if let Some(bcap) = build_re.captures(inner) {
            let ver_text = bcap.get(1).map(|m| m.as_str()).unwrap_or_default();
            let full_num = bcap.get(2).map(|m| m.as_str()).unwrap_or_default();
            let version = extract_version_from_text(ver_text, None)
                .unwrap_or_else(|| normalize_version_str(full_num));
            best = Some((version, full_num.to_string()));
            break;
        }
        if let Some(bcap) = build_alt_re.captures(inner) {
            let full_num = bcap.get(1).map(|m| m.as_str()).unwrap_or_default();
            let ver_text = bcap.get(2).map(|m| m.as_str()).unwrap_or_default();
            let version = extract_version_from_text(ver_text, None)
                .unwrap_or_else(|| normalize_version_str(full_num));
            best = Some((version, full_num.to_string()));
            break;
        }
    }

    let (version, build_num) = best.ok_or_else(|| {
        format!("no Android Studio build found for channel '{wanted_status}' in updates.xml")
    })?;

    let asset_name = format!("android-studio-{version}-linux.tar.gz");
    let download_url = format!(
        "{HTTPS_SCHEME}://{ANDROID_STUDIO_DL_HOST}/edgedl/android/studio/ide-zips/{version}/{asset_name}"
    );
    Ok(ResolvedRuleUpdate {
        version,
        download_url: Some(download_url),
        asset_name: Some(asset_name),
        asset_format: Some("tar.gz".to_string()),
        sha256: None,
        release_url: Some(format!(
            "{HTTPS_SCHEME}://{ANDROID_STUDIO_RELEASE_HOST}/studio/releases"
        )),
        notes: Some(format!(
            "Android Studio ({wanted_status}) · build {build_num}"
        )),
        is_manual_only: false,
    })
}

/// Parse JetBrains Products Releases JSON response for a given `product_code` and architecture.
pub fn parse_jetbrains_release_json(
    body: &str,
    product_code: &str,
    arch: CpuArch,
) -> Result<ResolvedRuleUpdate, String> {
    let json: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("invalid JetBrains JSON: {e}"))?;
    let entry = json
        .get(product_code)
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .ok_or_else(|| format!("JetBrains API returned no release for '{product_code}'"))?;

    let version = entry
        .get("version")
        .and_then(|v| v.as_str())
        .map(normalize_version_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "JetBrains release missing version".to_string())?;

    let downloads = entry
        .get("downloads")
        .ok_or_else(|| "JetBrains release missing downloads".to_string())?;
    let key = match arch {
        CpuArch::Aarch64 => {
            if downloads.get("linuxARM64").is_some() {
                "linuxARM64"
            } else {
                "linux"
            }
        }
        CpuArch::X86_64 | CpuArch::Other => "linux",
    };

    let dl_obj = downloads
        .get(key)
        .ok_or_else(|| format!("JetBrains release missing '{key}' download"))?;
    let download_url = dl_obj
        .get("link")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let asset_name = download_url
        .as_deref()
        .and_then(|u| u.rsplit('/').next())
        .map(str::to_string);
    let release_url = entry
        .get("whatsnew")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    let sha256 = dl_obj
        .get("checksumLink")
        .and_then(|v| v.as_str())
        .and_then(|cs_url| curl_get_text(cs_url).ok())
        .and_then(|txt| {
            txt.split_whitespace()
                .next()
                .filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
                .map(|h| h.to_ascii_lowercase())
        });

    Ok(ResolvedRuleUpdate {
        version,
        download_url,
        asset_name,
        asset_format: Some("tar.gz".to_string()),
        sha256,
        release_url,
        notes: entry
            .get("build")
            .and_then(|v| v.as_str())
            .map(|b| format!("JetBrains build {b}")),
        is_manual_only: false,
    })
}

fn json_path_str<'a>(val: &'a serde_json::Value, path: &str) -> Option<&'a str> {
    let mut cur = val;
    for seg in path.split('.') {
        if let Ok(idx) = seg.parse::<usize>() {
            cur = cur.get(idx)?;
        } else {
            cur = cur.get(seg)?;
        }
    }
    cur.as_str()
}

/// Generic JSON feed parser driven by `version_json_path`, `download_url_json_path`, and `download_url_template`.
pub fn parse_generic_json_feed(
    body: &str,
    rule: &SoftwareRule,
) -> Result<ResolvedRuleUpdate, String> {
    let json: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("invalid JSON feed: {e}"))?;
    let v_path = rule
        .provider
        .version_json_path
        .as_deref()
        .unwrap_or("version");
    let version = json_path_str(&json, v_path)
        .map(normalize_version_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("JSON feed missing version at '{v_path}'"))?;

    let download_url = rule
        .provider
        .download_url_json_path
        .as_deref()
        .and_then(|p| json_path_str(&json, p))
        .map(str::to_string)
        .or_else(|| {
            rule.provider
                .download_url_template
                .as_deref()
                .map(|tpl| tpl.replace("{version}", &version))
        });
    let sha256 = rule
        .provider
        .sha256_json_path
        .as_deref()
        .and_then(|p| json_path_str(&json, p))
        .map(|s| s.trim().to_ascii_lowercase());
    let asset_name = download_url
        .as_deref()
        .and_then(|u| u.rsplit('/').next())
        .map(str::to_string);

    Ok(ResolvedRuleUpdate {
        version,
        download_url,
        asset_name,
        asset_format: rule.install.archive_format.clone(),
        sha256,
        release_url: rule.provider.homepage.clone(),
        notes: None,
        is_manual_only: false,
    })
}

/// Generic HTML/text regex parser driven by `version_regex` and `download_url_regex` / `download_url_template`.
pub fn parse_generic_html_regex(
    body: &str,
    rule: &SoftwareRule,
) -> Result<ResolvedRuleUpdate, String> {
    let version = extract_version_from_text(body, rule.provider.version_regex.as_deref())
        .ok_or_else(|| format!("HTML feed did not match version for '{}'", rule.id))?;
    let download_url = if let Some(pat) = rule.provider.download_url_regex.as_deref() {
        let re = Regex::new(pat).map_err(|e| e.to_string())?;
        re.captures(body)
            .and_then(|c| c.get(1).or_else(|| c.get(0)))
            .map(|m| m.as_str().to_string())
    } else {
        rule.provider
            .download_url_template
            .as_deref()
            .map(|tpl| tpl.replace("{version}", &version))
    };
    let asset_name = download_url
        .as_deref()
        .and_then(|u| u.rsplit('/').next())
        .map(str::to_string);

    Ok(ResolvedRuleUpdate {
        version,
        download_url,
        asset_name,
        asset_format: rule.install.archive_format.clone(),
        sha256: None,
        release_url: rule.provider.homepage.clone(),
        notes: None,
        is_manual_only: false,
    })
}

fn resolve_redirect_provider(rule: &SoftwareRule) -> Result<ResolvedRuleUpdate, String> {
    let start_url = rule
        .provider
        .resolved_url()
        .ok_or_else(|| format!("rule '{}' missing redirect URL", rule.id))?;
    let final_url = curl_resolve_redirect_url(&start_url)?;
    let version = extract_version_from_text(&final_url, rule.provider.version_regex.as_deref())
        .ok_or_else(|| format!("could not extract version from redirected URL '{final_url}'"))?;
    let asset_name = final_url
        .split('?')
        .next()
        .unwrap_or(&final_url)
        .rsplit('/')
        .next()
        .map(str::to_string);
    let asset_format = rule
        .install
        .archive_format
        .clone()
        .or_else(|| infer_archive_format_from_name(asset_name.as_deref().unwrap_or("")));

    Ok(ResolvedRuleUpdate {
        version,
        download_url: Some(final_url),
        asset_name,
        asset_format,
        sha256: None,
        release_url: rule.provider.homepage.clone(),
        notes: None,
        is_manual_only: false,
    })
}

fn resolve_gitlab_release(
    rule: &SoftwareRule,
    arch: CpuArch,
) -> Result<ResolvedRuleUpdate, String> {
    let repo = rule
        .provider
        .repo
        .as_deref()
        .ok_or_else(|| format!("rule '{}' missing GitLab repo", rule.id))?;
    let host = rule.provider.host.as_deref().unwrap_or(GITLAB_DEFAULT_HOST);
    let encoded = repo.replace('/', "%2F");
    let url = format!("{HTTPS_SCHEME}://{host}/api/v4/projects/{encoded}/releases?per_page=5");
    let body = curl_get_text(&url)?;
    let releases: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("invalid GitLab JSON: {e}"))?;
    let first = releases
        .as_array()
        .and_then(|arr| arr.first())
        .ok_or_else(|| "no GitLab releases found".to_string())?;
    let version = first
        .get("tag_name")
        .and_then(|v| v.as_str())
        .map(normalize_version_str)
        .ok_or_else(|| "GitLab release missing tag_name".to_string())?;

    let links = first
        .get("assets")
        .and_then(|a| a.get("links"))
        .and_then(|l| l.as_array())
        .cloned()
        .unwrap_or_default();
    let best = pick_best_named_url(&links, "name", "direct_asset_url", "url", arch, rule);
    let (asset_name, download_url) = best.unwrap_or((None, None));
    let asset_format = asset_name
        .as_deref()
        .and_then(infer_archive_format_from_name)
        .or_else(|| rule.install.archive_format.clone());

    Ok(ResolvedRuleUpdate {
        version,
        download_url,
        asset_name,
        asset_format,
        sha256: None,
        release_url: first
            .get("_links")
            .and_then(|l| l.get("self"))
            .and_then(|v| v.as_str())
            .map(str::to_string),
        notes: None,
        is_manual_only: false,
    })
}

fn resolve_codeberg_release(
    rule: &SoftwareRule,
    arch: CpuArch,
) -> Result<ResolvedRuleUpdate, String> {
    let repo = rule
        .provider
        .repo
        .as_deref()
        .ok_or_else(|| format!("rule '{}' missing Codeberg repo", rule.id))?;
    let host = rule
        .provider
        .host
        .as_deref()
        .unwrap_or(CODEBERG_DEFAULT_HOST);
    let url = format!("{HTTPS_SCHEME}://{host}/api/v1/repos/{repo}/releases?limit=5");
    let body = curl_get_text(&url)?;
    let releases: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("invalid Codeberg JSON: {e}"))?;
    let first = releases
        .as_array()
        .and_then(|arr| {
            arr.iter().find(|r| {
                rule.provider.include_prerelease
                    || !r
                        .get("prerelease")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
            })
        })
        .ok_or_else(|| "no Codeberg releases found".to_string())?;
    let version = first
        .get("tag_name")
        .and_then(|v| v.as_str())
        .map(normalize_version_str)
        .ok_or_else(|| "Codeberg release missing tag_name".to_string())?;

    let assets = first
        .get("assets")
        .and_then(|a| a.as_array())
        .cloned()
        .unwrap_or_default();
    let best = pick_best_named_url(
        &assets,
        "name",
        "browser_download_url",
        "browser_download_url",
        arch,
        rule,
    );
    let (asset_name, download_url) = best.unwrap_or((None, None));
    let asset_format = asset_name
        .as_deref()
        .and_then(infer_archive_format_from_name)
        .or_else(|| rule.install.archive_format.clone());

    Ok(ResolvedRuleUpdate {
        version,
        download_url,
        asset_name,
        asset_format,
        sha256: None,
        release_url: first
            .get("html_url")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        notes: None,
        is_manual_only: false,
    })
}

fn pick_best_named_url(
    items: &[serde_json::Value],
    name_key: &str,
    url_key_primary: &str,
    url_key_fallback: &str,
    arch: CpuArch,
    rule: &SoftwareRule,
) -> Option<(Option<String>, Option<String>)> {
    let arch_tokens: &[&str] = match arch {
        CpuArch::X86_64 => &["x86_64", "amd64", "x64", "linux64"],
        CpuArch::Aarch64 => &["aarch64", "arm64"],
        CpuArch::Other => &[],
    };
    let foreign_arch: &[&str] = match arch {
        CpuArch::X86_64 => &["aarch64", "arm64", "armv7"],
        CpuArch::Aarch64 => &["x86_64", "amd64", "x64", "i386", "i686"],
        CpuArch::Other => &[],
    };
    let pattern_lower = rule
        .provider
        .asset_pattern
        .as_deref()
        .map(|s| s.to_ascii_lowercase());

    let mut best: Option<(i32, String, String)> = None;
    for item in items {
        let Some(name) = item.get(name_key).and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(url) = item
            .get(url_key_primary)
            .or_else(|| item.get(url_key_fallback))
            .and_then(|v| v.as_str())
        else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".sha256")
            || lower.ends_with(".sig")
            || lower.ends_with(".asc")
            || lower.contains("windows")
            || lower.contains("darwin")
            || lower.contains("macos")
            || lower.ends_with(".exe")
            || lower.ends_with(".dmg")
        {
            continue;
        }
        if foreign_arch.iter().any(|t| lower.contains(t)) {
            continue;
        }
        let mut score = 0i32;
        if arch_tokens.iter().any(|t| lower.contains(t)) {
            score += 40;
        }
        if lower.contains("linux") {
            score += 20;
        }
        if let Some(ref pat) = pattern_lower
            && lower.contains(pat)
        {
            score += 50;
        }
        if let Some(fmt) = rule.install.archive_format.as_deref()
            && lower.ends_with(&fmt.to_ascii_lowercase())
        {
            score += 30;
        }
        if best.as_ref().is_none_or(|(bs, _, _)| score > *bs) {
            best = Some((score, name.to_string(), url.to_string()));
        }
    }
    best.map(|(_, n, u)| (Some(n), Some(u)))
}

pub fn infer_archive_format_from_name(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".appimage") {
        Some("AppImage".to_string())
    } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        Some("tar.gz".to_string())
    } else if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
        Some("tar.xz".to_string())
    } else if lower.ends_with(".tar.zst") || lower.ends_with(".tzst") {
        Some("tar.zst".to_string())
    } else if lower.ends_with(".zip") {
        Some("zip".to_string())
    } else if lower.ends_with(".deb") {
        Some("deb".to_string())
    } else if lower.ends_with(".rpm") {
        Some("rpm".to_string())
    } else {
        None
    }
}

// =============================================================================
// Directory-Level Atomic Archive Replacement, Rollback & Local Package Upgrade
// =============================================================================

pub fn backup_path_for(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".coolview.bak");
    PathBuf::from(os)
}

fn dir_is_user_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".coolview_write_probe_{}", std::process::id()));
    if fs::File::create(&probe).is_ok() {
        let _ = fs::remove_file(&probe);
        true
    } else {
        false
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("failed to create {}: {e}", dst.display()))?;
    let entries =
        fs::read_dir(src).map_err(|e| format!("failed to read {}: {e}", src.display()))?;
    for entry in entries.flatten() {
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&sp)
            .map_err(|e| format!("stat failed for {}: {e}", sp.display()))?;
        if meta.file_type().is_dir() {
            copy_dir_recursive(&sp, &dp)?;
        } else if meta.file_type().is_symlink() {
            let link_target = fs::read_link(&sp)
                .map_err(|e| format!("read_link failed for {}: {e}", sp.display()))?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(&link_target, &dp)
                .map_err(|e| format!("symlink failed for {}: {e}", dp.display()))?;
        } else {
            fs::copy(&sp, &dp).map_err(|e| format!("copy failed for {}: {e}", sp.display()))?;
        }
    }
    Ok(())
}

fn dir_size_bytes(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    let mut total = 0u64;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            total = total.saturating_add(dir_size_bytes(&entry.path()));
        }
    }
    total
}

/// Extract an archive (`.tar.gz`, `.tar.xz`, `.tar.zst`, `.zip`) and atomically replace
/// `target_dir`, preserving `install_rule.preserve_files`, verifying `verify_entries`,
/// and saving the previous directory as `<target_dir>.coolview.bak` for 1-click rollback.
pub fn install_local_archive_to_directory(
    archive_path: &Path,
    target_dir: &Path,
    install_rule: &InstallRule,
    verify_entries: &[String],
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    if !archive_path.is_file() {
        return Err(format!("archive not found: {}", archive_path.display()));
    }

    let detected_fmt = verify_archive_magic_bytes(archive_path, None)?;
    log(&format!(
        "→ Verified archive magic bytes: {detected_fmt} ({})",
        archive_path.display()
    ));

    let parent = target_dir
        .parent()
        .ok_or_else(|| format!("target directory '{}' has no parent", target_dir.display()))?;
    let user_writable = dir_is_user_writable(parent);

    let staging_root = if user_writable {
        parent.join(format!(
            ".{}.coolview.staging.{}",
            target_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("app"),
            std::process::id()
        ))
    } else {
        std::env::temp_dir().join(format!(
            "coolview_dir_staging_{}_{}",
            target_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("app"),
            std::process::id()
        ))
    };

    let _ = fs::remove_dir_all(&staging_root);
    fs::create_dir_all(&staging_root).map_err(|e| format!("failed to create staging dir: {e}"))?;

    log(&format!(
        "→ Extracting archive into {}",
        staging_root.display()
    ));
    let extract_status = match detected_fmt {
        "tar.gz" | "tar.xz" | "tar.zst" => Command::new("tar")
            .args([
                "-xf",
                &archive_path.to_string_lossy(),
                "-C",
                &staging_root.to_string_lossy(),
            ])
            .status()
            .map_err(|e| format!("failed to run tar: {e}"))?,
        "zip" => Command::new("unzip")
            .args([
                "-q",
                &archive_path.to_string_lossy(),
                "-d",
                &staging_root.to_string_lossy(),
            ])
            .status()
            .map_err(|e| format!("failed to run unzip: {e}"))?,
        other => {
            let _ = fs::remove_dir_all(&staging_root);
            return Err(format!(
                "unsupported archive format for directory update: {other}"
            ));
        }
    };

    if !extract_status.success() {
        let _ = fs::remove_dir_all(&staging_root);
        return Err(format!(
            "archive extraction failed with status {extract_status}"
        ));
    }

    let content_dir = if install_rule.strip_top_dir {
        let top_entries: Vec<PathBuf> = fs::read_dir(&staging_root)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.path())
            .collect();
        if top_entries.len() == 1 && top_entries[0].is_dir() {
            top_entries[0].clone()
        } else {
            staging_root.clone()
        }
    } else {
        staging_root.clone()
    };

    if !verify_entries.is_empty() {
        let has_entry = verify_entries
            .iter()
            .any(|rel| content_dir.join(rel).is_file());
        if !has_entry {
            let _ = fs::remove_dir_all(&staging_root);
            return Err(format!(
                "archive safety check failed: none of {:?} found in extracted directory",
                verify_entries
            ));
        }
    }

    if target_dir.is_dir() {
        for rel in &install_rule.preserve_files {
            let old_file = target_dir.join(rel);
            let new_file = content_dir.join(rel);
            if old_file.is_file() {
                if let Some(p) = new_file.parent() {
                    let _ = fs::create_dir_all(p);
                }
                if fs::copy(&old_file, &new_file).is_ok() {
                    log(&format!("→ Preserved user file: {rel}"));
                }
            }
        }
    }

    let backup_dir = backup_path_for(target_dir);
    if user_writable {
        if backup_dir.exists() {
            let _ = fs::remove_dir_all(&backup_dir);
        }
        let had_existing = target_dir.exists();
        if had_existing {
            fs::rename(target_dir, &backup_dir)
                .map_err(|e| format!("failed to back up existing dir: {e}"))?;
        }
        let move_res = fs::rename(&content_dir, target_dir)
            .or_else(|_| copy_dir_recursive(&content_dir, target_dir));
        if let Err(err) = move_res {
            if had_existing && backup_dir.exists() {
                let _ = fs::remove_dir_all(target_dir);
                let _ = fs::rename(&backup_dir, target_dir);
            }
            let _ = fs::remove_dir_all(&staging_root);
            return Err(format!("failed to move new directory into place: {err}"));
        }
        if staging_root.exists() {
            let _ = fs::remove_dir_all(&staging_root);
        }
        if !install_rule.backup_for_rollback && backup_dir.exists() {
            let _ = fs::remove_dir_all(&backup_dir);
        }
    } else {
        log("→ Target directory requires root privileges; invoking pkexec for atomic swap");
        let cmd = format!(
            "rm -rf {bak} && ([ ! -e {dst} ] || mv {dst} {bak}) && (mv {src} {dst} || (rm -rf {dst} && [ -e {bak} ] && mv {bak} {dst} && exit 1))",
            bak = shell_quote(&backup_dir.to_string_lossy()),
            dst = shell_quote(&target_dir.to_string_lossy()),
            src = shell_quote(&content_dir.to_string_lossy()),
        );
        let status = Command::new("pkexec")
            .args(["sh", "-c", &cmd])
            .status()
            .map_err(|e| format!("failed to invoke pkexec: {e}"))?;
        let _ = fs::remove_dir_all(&staging_root);
        if !status.success() {
            return Err(format!(
                "privileged directory swap failed with status {status}"
            ));
        }
    }

    log(&format!(
        "✓ Directory updated atomically: {} (backup at {})",
        target_dir.display(),
        backup_dir.display()
    ));
    Ok(())
}

/// Roll back a directory update by restoring `<target_dir>.coolview.bak`.
pub fn rollback_directory_backup(target_dir: &Path) -> Result<String, String> {
    let backup_dir = backup_path_for(target_dir);
    if !backup_dir.is_dir() {
        return Err(format!(
            "no directory rollback backup found at {}",
            backup_dir.display()
        ));
    }
    let parent = target_dir
        .parent()
        .ok_or_else(|| "target directory has no parent".to_string())?;
    if dir_is_user_writable(parent) {
        let tmp_bad = parent.join(format!(
            ".{}.coolview.rollback_tmp.{}",
            target_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("app"),
            std::process::id()
        ));
        if target_dir.exists() {
            fs::rename(target_dir, &tmp_bad)
                .map_err(|e| format!("failed to stage current dir for rollback: {e}"))?;
        }
        if let Err(err) = fs::rename(&backup_dir, target_dir) {
            if tmp_bad.exists() {
                let _ = fs::rename(&tmp_bad, target_dir);
            }
            return Err(format!("failed to restore backup dir: {err}"));
        }
        let _ = fs::remove_dir_all(&tmp_bad);
    } else {
        let tmp_bad = parent.join(format!(
            ".{}.coolview.rollback_tmp.{}",
            target_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("app"),
            std::process::id()
        ));
        let cmd = format!(
            "rm -rf -- {tmp} && ([ ! -e {dst} ] || mv -- {dst} {tmp}) && (mv -- {bak} {dst} && rm -rf -- {tmp} || ([ -e {tmp} ] && mv -- {tmp} {dst}; exit 1))",
            tmp = shell_quote(&tmp_bad.to_string_lossy()),
            dst = shell_quote(&target_dir.to_string_lossy()),
            bak = shell_quote(&backup_dir.to_string_lossy()),
        );
        let status = Command::new("pkexec")
            .args(["sh", "-c", &cmd])
            .status()
            .map_err(|e| format!("failed to invoke pkexec rollback: {e}"))?;
        if !status.success() {
            return Err(format!("privileged rollback failed with status {status}"));
        }
    }

    Ok(format!("Rolled back directory {}", target_dir.display()))
}

/// Remove `.coolview.bak` directory/file backups and legacy `.bak` file backups,
/// returning total bytes freed.
pub fn cleanup_rollback_backup(target_path: &Path) -> Result<u64, String> {
    let mut freed = 0u64;
    let dir_bak = backup_path_for(target_path);
    let legacy_bak = PathBuf::from(format!("{}.bak", target_path.display()));

    for backup in [&dir_bak, &legacy_bak] {
        let Ok(meta) = fs::symlink_metadata(backup) else {
            continue;
        };
        // Never follow symlinks when deleting backup paths.
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to remove symlink backup path: {}",
                backup.display()
            ));
        }
        let bytes = dir_size_bytes(backup);
        let parent = backup
            .parent()
            .ok_or_else(|| "backup path has no parent".to_string())?;
        if dir_is_user_writable(parent) {
            if meta.file_type().is_dir() {
                fs::remove_dir_all(backup)
                    .map_err(|e| format!("failed to remove backup dir: {e}"))?;
            } else {
                fs::remove_file(backup)
                    .map_err(|e| format!("failed to remove backup file: {e}"))?;
            }
        } else {
            let status = Command::new("pkexec")
                .args(["rm", "-rf", "--", &backup.to_string_lossy()])
                .status()
                .map_err(|e| format!("failed to invoke pkexec rm: {e}"))?;
            if !status.success() {
                return Err(format!(
                    "privileged backup cleanup failed with status {status}"
                ));
            }
        }
        freed = freed.saturating_add(bytes);
    }
    Ok(freed)
}

/// Apply a user-downloaded local package (`.tar.gz`, `.tar.xz`, `.tar.zst`, `.zip`,
/// `.AppImage`, `.deb`, `.rpm`) to upgrade an existing installation in place.
pub fn apply_local_package_upgrade(
    local_pkg_path: &Path,
    target_path: Option<&Path>,
    target_kind: TrackedTargetKind,
    rule: Option<&SoftwareRule>,
    log: &mut dyn FnMut(&str),
) -> Result<String, String> {
    if !local_pkg_path.is_file() {
        return Err(format!(
            "local package not found: {}",
            local_pkg_path.display()
        ));
    }
    let detected = verify_archive_magic_bytes(local_pkg_path, None)?;
    log(&format!(
        "→ Local package verified ({detected}): {}",
        local_pkg_path.display()
    ));

    match (target_kind, detected) {
        (TrackedTargetKind::Directory, "tar.gz" | "tar.xz" | "tar.zst" | "zip") => {
            let dst = target_path
                .ok_or_else(|| "missing target directory path for directory upgrade".to_string())?;
            let install_rule = rule.map(|r| r.install.clone()).unwrap_or_default();
            let verify_entries = rule
                .map(|r| r.detect.verify_entries.clone())
                .unwrap_or_default();
            install_local_archive_to_directory(
                local_pkg_path,
                dst,
                &install_rule,
                &verify_entries,
                log,
            )?;
            Ok(format!(
                "Upgraded directory {} from local archive",
                dst.display()
            ))
        }
        (TrackedTargetKind::DebPackage, "deb") | (_, "deb") => {
            log(&format!(
                "$ pkexec apt-get install -y --allow-downgrades {}",
                local_pkg_path.display()
            ));
            let status = Command::new("pkexec")
                .args([
                    "apt-get",
                    "install",
                    "-y",
                    "--allow-downgrades",
                    &local_pkg_path.to_string_lossy(),
                ])
                .status()
                .map_err(|e| format!("failed to run pkexec apt-get: {e}"))?;
            if !status.success() {
                return Err(format!("apt-get install failed with status {status}"));
            }
            Ok(format!("Installed local DEB {}", local_pkg_path.display()))
        }
        (TrackedTargetKind::RpmPackage, "rpm") | (_, "rpm") => {
            log(&format!(
                "$ pkexec dnf install -y {}",
                local_pkg_path.display()
            ));
            let status = Command::new("pkexec")
                .args(["dnf", "install", "-y", &local_pkg_path.to_string_lossy()])
                .status()
                .map_err(|e| format!("failed to run pkexec dnf: {e}"))?;
            if !status.success() {
                return Err(format!("dnf install failed with status {status}"));
            }
            Ok(format!("Installed local RPM {}", local_pkg_path.display()))
        }
        (TrackedTargetKind::AppImage | TrackedTargetKind::Binary, "elf") => {
            let dst = target_path.ok_or_else(|| {
                "missing target file path for binary/AppImage upgrade".to_string()
            })?;
            let backup = backup_path_for(dst);
            let parent = dst
                .parent()
                .ok_or_else(|| "target path has no parent".to_string())?;
            if dir_is_user_writable(parent) {
                if dst.exists() {
                    let _ = fs::remove_file(&backup);
                    fs::copy(dst, &backup).map_err(|e| format!("failed to create backup: {e}"))?;
                }
                fs::copy(local_pkg_path, dst)
                    .map_err(|e| format!("failed to copy new binary: {e}"))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(dst, fs::Permissions::from_mode(0o755));
                }
            } else {
                let cmd = format!(
                    "cp -f {dst} {bak} && install -m 0755 {src} {dst}",
                    dst = shell_quote(&dst.to_string_lossy()),
                    bak = shell_quote(&backup.to_string_lossy()),
                    src = shell_quote(&local_pkg_path.to_string_lossy()),
                );
                let status = Command::new("pkexec")
                    .args(["sh", "-c", &cmd])
                    .status()
                    .map_err(|e| format!("failed to run pkexec install: {e}"))?;
                if !status.success() {
                    return Err(format!("privileged binary replace failed: {status}"));
                }
            }
            Ok(format!("Upgraded {} from local binary", dst.display()))
        }
        (_, other) => Err(format!(
            "incompatible local package format '{other}' for target kind '{target_kind:?}'"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_android_studio_updates_xml_release_and_canary_channels() {
        let sample_xml = r#"
<products>
  <product name="Android Studio">
    <channel id="AI-2-eap" status="canary">
      <build number="251.12345" version="Android Studio Narwhal | 2025.1.1 Canary 2" fullNumber="2025.1.1.2"/>
    </channel>
    <channel id="AI-2-release" status="release">
      <build number="243.22562" version="Android Studio Meerkat | 2024.3.1 Patch 1" fullNumber="2024.3.1.14"/>
    </channel>
  </product>
</products>
"#;
        let rel = parse_android_studio_updates_xml(sample_xml, "release").unwrap();
        assert_eq!(rel.version, "2024.3.1");
        assert!(
            rel.asset_name
                .as_deref()
                .unwrap()
                .ends_with("-linux.tar.gz")
        );

        let canary = parse_android_studio_updates_xml(sample_xml, "canary").unwrap();
        assert_eq!(canary.version, "2025.1.1");
    }

    #[test]
    fn parses_jetbrains_release_json_for_x64_and_arm64() {
        let sample = r#"{
          "RR": [{
            "version": "2024.3.5",
            "build": "243.24978.86",
            "downloads": {
              "linux": { "link": "downloads/rustrover/RustRover-2024.3.5.tar.gz" },
              "linuxARM64": { "link": "downloads/rustrover/RustRover-2024.3.5-aarch64.tar.gz" }
            }
          }]
        }"#;
        let x64 = parse_jetbrains_release_json(sample, "RR", CpuArch::X86_64).unwrap();
        assert_eq!(x64.version, "2024.3.5");
        assert_eq!(x64.asset_name.as_deref(), Some("RustRover-2024.3.5.tar.gz"));

        let arm = parse_jetbrains_release_json(sample, "RR", CpuArch::Aarch64).unwrap();
        assert_eq!(
            arm.asset_name.as_deref(),
            Some("RustRover-2024.3.5-aarch64.tar.gz")
        );
    }

    #[test]
    fn directory_archive_atomic_replace_preserves_files_and_rolls_back() {
        let root =
            std::env::temp_dir().join(format!("coolview_dir_atomic_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let live_dir = root.join("android-studio");
        fs::create_dir_all(live_dir.join("bin")).unwrap();
        fs::write(live_dir.join("bin/studio"), b"old-binary").unwrap();
        fs::write(live_dir.join("bin/studio64.vmoptions"), b"-Xmx4096m\n").unwrap();
        fs::write(live_dir.join("VERSION"), b"2024.2.1\n").unwrap();

        let src_pkg = root.join("pkg_src/android-studio");
        fs::create_dir_all(src_pkg.join("bin")).unwrap();
        fs::write(src_pkg.join("bin/studio"), b"new-binary").unwrap();
        fs::write(src_pkg.join("VERSION"), b"2024.3.1\n").unwrap();

        let archive = root.join("android-studio-2024.3.1-linux.tar.gz");
        let status = Command::new("tar")
            .args([
                "-czf",
                &archive.to_string_lossy(),
                "-C",
                &root.join("pkg_src").to_string_lossy(),
                "android-studio",
            ])
            .status()
            .unwrap();
        assert!(status.success());

        let install_rule = InstallRule {
            archive_format: Some("tar.gz".to_string()),
            strip_top_dir: true,
            binary_name: None,
            preserve_files: vec!["bin/studio64.vmoptions".to_string()],
            require_sha256: false,
            backup_for_rollback: true,
            desktop_exec_rel: None,
        };
        let mut logs = Vec::new();
        install_local_archive_to_directory(
            &archive,
            &live_dir,
            &install_rule,
            &["bin/studio".to_string()],
            &mut |line| logs.push(line.to_string()),
        )
        .unwrap();

        assert_eq!(
            fs::read_to_string(live_dir.join("VERSION")).unwrap(),
            "2024.3.1\n"
        );
        assert_eq!(
            fs::read_to_string(live_dir.join("bin/studio64.vmoptions")).unwrap(),
            "-Xmx4096m\n"
        );
        assert!(backup_path_for(&live_dir).is_dir());

        rollback_directory_backup(&live_dir).unwrap();
        assert_eq!(
            fs::read_to_string(live_dir.join("VERSION")).unwrap(),
            "2024.2.1\n"
        );
        assert!(!backup_path_for(&live_dir).exists());

        let _ = fs::remove_dir_all(&root);
    }
}
