//! GitHub Releases & Search and Flathub v2 Search providers with disk caching
//! and strict Linux CPU architecture asset matching.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::distro::host_command;
use crate::installer::temp_nonce;
use crate::model::{
    CpuArch, GitHubRateLimit, InstallMethod, MarketApp, MarketCategory, MarketOrigin, PkgManager,
    ResolvedGitHubAsset,
};

const CACHE_TTL: Duration = Duration::from_secs(30 * 60);
const USER_AGENT: &str = "Coolview-Market/0.1";
const FLATHUB_MAX_RESULTS: usize = 24;

// ---------------------------------------------------------------------------
// 30-minute disk cache (~/.cache/coolview/market-cache/)
// ---------------------------------------------------------------------------

fn market_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("coolview")
        .join("market-cache")
}

fn cache_file_path(key: &str) -> PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(key.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    market_cache_dir().join(format!("{hex}.json"))
}

fn read_cache(key: &str) -> Option<String> {
    let path = cache_file_path(key);
    let meta = fs::metadata(&path).ok()?;
    let modified = meta.modified().ok()?;
    let age = SystemTime::now().duration_since(modified).ok()?;
    if age > CACHE_TTL {
        return None;
    }
    fs::read_to_string(&path).ok()
}

fn write_cache(key: &str, body: &str) {
    let dir = market_cache_dir();
    if fs::create_dir_all(&dir).is_ok() {
        let _ = fs::write(cache_file_path(key), body);
    }
}

// ---------------------------------------------------------------------------
// GitHub repo URL / slug parsing
// ---------------------------------------------------------------------------

fn is_valid_github_slug(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Parses `"owner/repo"`, `"https://github.com/owner/repo"`,
/// `"https://github.com/owner/repo/releases/..."`, or `"git@github.com:owner/repo.git"`,
/// stripping `.git` and trailing slashes cleanly.
pub fn parse_github_repo_input(input: &str) -> Option<(String, String)> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Strip query string and fragment if present.
    let without_query = trimmed
        .split(['?', '#'])
        .next()
        .unwrap_or(trimmed)
        .trim_end_matches('/');

    let path_part = if let Some(rest) = without_query.strip_prefix("git@github.com:") {
        rest
    } else if let Some(rest) = without_query
        .strip_prefix("https://")
        .or_else(|| without_query.strip_prefix("http://"))
    {
        let rest = rest.strip_prefix("www.").unwrap_or(rest);
        rest.strip_prefix("github.com/")?
    } else if let Some(rest) = without_query
        .strip_prefix("www.github.com/")
        .or_else(|| without_query.strip_prefix("github.com/"))
    {
        rest
    } else {
        without_query
    };

    let mut segments = path_part.split('/').filter(|s| !s.is_empty());
    let owner = segments.next()?;
    let raw_repo = segments.next()?;
    let repo = raw_repo.strip_suffix(".git").unwrap_or(raw_repo);

    if !is_valid_github_slug(owner) || !is_valid_github_slug(repo) {
        return None;
    }

    Some((owner.to_string(), repo.to_string()))
}

// ---------------------------------------------------------------------------
// Strict CPU ArchMatcher & GitHub Release asset scoring
// ---------------------------------------------------------------------------

fn contains_token(lower: &str, token: &str) -> bool {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| part == token)
}

/// Scores a GitHub Release asset filename for a target Linux CPU architecture and
/// package manager. Returns `Some((score, normalized_format))` or `None` if rejected.
pub fn score_github_asset(
    name: &str,
    arch: CpuArch,
    pkg_manager: PkgManager,
    preferred_format: Option<&str>,
) -> Option<(i32, String)> {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }

    // 1. Reject non-Linux / checksum / signature / metadata / source extensions.
    const REJECT_SUFFIXES: &[&str] = &[
        ".exe",
        ".msi",
        ".dmg",
        ".pkg",
        ".apk",
        ".ipa",
        ".msix",
        ".appx",
        ".sha256",
        ".sha256sum",
        ".sha512",
        ".sha1",
        ".md5",
        ".sig",
        ".asc",
        ".zsync",
        ".blockmap",
        ".yml",
        ".yaml",
        ".txt",
        ".json",
        ".sbom",
        ".nupkg",
        ".pdb",
        ".ddeb",
    ];
    if REJECT_SUFFIXES.iter().any(|ext| lower.ends_with(ext)) {
        return None;
    }

    // 2. Reject non-Linux OS & source keywords.
    const REJECT_SUBSTRINGS: &[&str] = &[
        "darwin", "macos", "mac-os", "osx", "windows", "win32", "win64", "mingw", "msvc",
        "freebsd", "openbsd", "netbsd", "android", "sha256", "checksum", "shasum", "source",
    ];
    if REJECT_SUBSTRINGS.iter().any(|kw| lower.contains(kw)) {
        return None;
    }

    const REJECT_TOKENS: &[&str] = &["mac", "win", "ios", "src", "debug", "symbols"];
    if REJECT_TOKENS.iter().any(|tok| contains_token(&lower, tok)) {
        return None;
    }

    // 3. Strict CPU architecture check.
    let arch_bonus: i32 = match arch {
        CpuArch::X86_64 => {
            const NON_X64_ARCHS: &[&str] = &[
                "arm64",
                "aarch64",
                "armv7",
                "armv6",
                "armhf",
                "armel",
                "i386",
                "i686",
                "ppc64",
                "s390x",
                "riscv",
                "mips",
                "loongarch",
                "ia32",
            ];
            if NON_X64_ARCHS.iter().any(|a| lower.contains(a)) || contains_token(&lower, "arm") {
                return None;
            }
            if lower.contains("x86_64") || lower.contains("amd64") || contains_token(&lower, "x64")
            {
                25
            } else {
                0
            }
        }
        CpuArch::Aarch64 => {
            const NON_ARM64_ARCHS: &[&str] = &[
                "x86_64", "amd64", "i386", "i686", "armv7", "armv6", "armhf", "ppc64", "s390x",
                "riscv", "ia32",
            ];
            if NON_ARM64_ARCHS.iter().any(|a| lower.contains(a)) || contains_token(&lower, "x64") {
                return None;
            }
            if lower.contains("arm64") || lower.contains("aarch64") {
                25
            } else {
                return None;
            }
        }
        CpuArch::Other => {
            const KNOWN_ARCHS: &[&str] = &[
                "x86_64", "amd64", "arm64", "aarch64", "i386", "i686", "armv7",
            ];
            if KNOWN_ARCHS.iter().any(|a| lower.contains(a)) || contains_token(&lower, "x64") {
                return None;
            }
            0
        }
    };

    // 4. Determine format and base score — strictly prefer native distro packages (.deb/.rpm)
    //    when they match the host package manager, falling back to AppImage only when needed.
    let (format, base_score): (&str, i32) = if lower.ends_with(".deb") {
        let s = if pkg_manager == PkgManager::Apt {
            105
        } else {
            25
        };
        ("deb", s)
    } else if lower.ends_with(".rpm") {
        let s = if matches!(pkg_manager, PkgManager::Dnf | PkgManager::Zypper) {
            105
        } else {
            25
        };
        ("rpm", s)
    } else if lower.ends_with(".appimage") {
        ("AppImage", 90)
    } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        ("tar.gz", 45)
    } else if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
        ("tar.xz", 45)
    } else if lower.ends_with(".tar.zst") {
        ("tar.zst", 42)
    } else if lower.ends_with(".zip") {
        ("zip", 10)
    } else {
        return None;
    };

    let mut score = base_score + arch_bonus;

    // 5. Boost if explicitly matches preferred_format.
    if let Some(pref) = preferred_format {
        let norm_pref = pref.trim().trim_start_matches('.').to_ascii_lowercase();
        if !norm_pref.is_empty() && norm_pref == format.to_ascii_lowercase() {
            score += 20;
        }
    }

    // Small preference for explicitly Linux-tagged builds.
    if lower.contains("linux") {
        score += 5;
    }

    Some((score, format.to_string()))
}

// ---------------------------------------------------------------------------
// HTTP helper via host_command("curl")
// ---------------------------------------------------------------------------

fn curl_request(
    url: &str,
    method: &str,
    headers: &[(&str, String)],
    json_body: Option<&str>,
) -> Result<String, String> {
    let mut cmd = host_command("curl");
    cmd.args([
        "-sSL",
        "--connect-timeout",
        "10",
        "--max-time",
        "25",
        "-w",
        "\n%{http_code}",
    ]);

    if method != "GET" {
        cmd.args(["-X", method]);
    }

    cmd.args(["-H", &format!("User-Agent: {USER_AGENT}")]);
    for (k, v) in headers {
        cmd.args(["-H", &format!("{k}: {v}")]);
    }

    if let Some(body) = json_body {
        cmd.args(["-H", "Content-Type: application/json", "-d", body]);
    }

    cmd.arg(url);

    let output = cmd
        .output()
        .map_err(|e| format!("Failed to invoke curl: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("curl request failed for {url}: {}", stderr.trim()));
    }

    let raw = String::from_utf8_lossy(&output.stdout);
    let (body, status_str) = raw.rsplit_once('\n').unwrap_or((raw.as_ref(), "0"));
    let status_code: u16 = status_str.trim().parse().unwrap_or(0);

    if !(200..300).contains(&status_code) {
        if status_code == 403 && url.contains("api.github.com") {
            return Err(
                "GitHub API rate limit exceeded (HTTP 403). Configure a GitHub token to increase quota."
                    .to_string(),
            );
        }
        return Err(format!("HTTP {status_code} from {url}"));
    }

    Ok(body.to_string())
}

fn github_headers(github_token: Option<&str>) -> Vec<(&'static str, String)> {
    let mut headers = vec![
        ("Accept", "application/vnd.github+json".to_string()),
        ("X-GitHub-Api-Version", "2022-11-28".to_string()),
    ];
    if let Some(tok) = github_token.map(str::trim).filter(|t| !t.is_empty()) {
        headers.push(("Authorization", format!("Bearer {tok}")));
    }
    headers
}

fn url_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                use std::fmt::Write as _;
                let _ = write!(&mut out, "%{b:02X}");
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// ETag-aware HTTP request & GitHub rate-limit header parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedHttpEntry {
    body: String,
    #[serde(default)]
    etag: Option<String>,
    #[serde(default)]
    cached_at_unix: u64,
    #[serde(default)]
    rate_limit: Option<GitHubRateLimit>,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn etag_cache_path(key: &str) -> PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(format!("etag:{key}").as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    market_cache_dir().join(format!("etag-{hex}.json"))
}

fn read_etag_cache(key: &str) -> Option<CachedHttpEntry> {
    let raw = fs::read_to_string(etag_cache_path(key)).ok()?;
    serde_json::from_str::<CachedHttpEntry>(&raw).ok()
}

fn write_etag_cache(key: &str, entry: &CachedHttpEntry) {
    let dir = market_cache_dir();
    if fs::create_dir_all(&dir).is_ok()
        && let Ok(json) = serde_json::to_string(entry)
    {
        let _ = fs::write(etag_cache_path(key), json);
    }
}

/// Extracts the final HTTP header block (after any 301/302 redirects).
fn last_http_header_block(raw_headers: &str) -> &str {
    let normalized = raw_headers.trim_end();
    if let Some(pos) = normalized.rfind("\r\n\r\n") {
        &normalized[pos + 4..]
    } else if let Some(pos) = normalized.rfind("\n\n") {
        &normalized[pos + 2..]
    } else {
        normalized
    }
}

/// Parses `ETag` from raw curl response headers.
pub(crate) fn parse_etag_header(raw_headers: &str) -> Option<String> {
    let block = last_http_header_block(raw_headers);
    for line in block.lines() {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("etag")
        {
            let val = v.trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

/// Parses `X-RateLimit-Remaining`, `X-RateLimit-Limit`, and `X-RateLimit-Reset`.
pub(crate) fn parse_rate_limit_headers(
    raw_headers: &str,
    authenticated: bool,
) -> Option<GitHubRateLimit> {
    let block = last_http_header_block(raw_headers);
    let mut remaining: Option<u32> = None;
    let mut limit: Option<u32> = None;
    let mut reset_unix: u64 = 0;

    for line in block.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            match key.as_str() {
                "x-ratelimit-remaining" => remaining = val.parse().ok(),
                "x-ratelimit-limit" => limit = val.parse().ok(),
                "x-ratelimit-reset" => reset_unix = val.parse().unwrap_or(0),
                _ => {}
            }
        }
    }

    Some(GitHubRateLimit {
        remaining: remaining?,
        limit: limit?,
        reset_unix,
        authenticated,
    })
}

struct CurlConditionalResponse {
    status_code: u16,
    body: String,
    etag: Option<String>,
    rate_limit: Option<GitHubRateLimit>,
}

fn curl_get_conditional(
    url: &str,
    headers: &[(&str, String)],
    if_none_match: Option<&str>,
    authenticated: bool,
) -> Result<CurlConditionalResponse, String> {
    let hdr_file = std::env::temp_dir().join(format!("coolview-hdr-{}.txt", temp_nonce()));
    let mut cmd = host_command("curl");
    cmd.args([
        "-sSL",
        "--connect-timeout",
        "10",
        "--max-time",
        "25",
        "-D",
        &hdr_file.to_string_lossy(),
        "-w",
        "\n%{http_code}",
    ]);
    cmd.args(["-H", &format!("User-Agent: {USER_AGENT}")]);
    for (k, v) in headers {
        cmd.args(["-H", &format!("{k}: {v}")]);
    }
    if let Some(etag) = if_none_match.map(str::trim).filter(|e| !e.is_empty()) {
        cmd.args(["-H", &format!("If-None-Match: {etag}")]);
    }
    cmd.arg(url);

    let output = cmd.output();
    let raw_headers = fs::read_to_string(&hdr_file).unwrap_or_default();
    let _ = fs::remove_file(&hdr_file);

    let output = output.map_err(|e| format!("Failed to invoke curl: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("curl request failed for {url}: {}", stderr.trim()));
    }

    let raw = String::from_utf8_lossy(&output.stdout);
    let (body, status_str) = raw.rsplit_once('\n').unwrap_or((raw.as_ref(), "0"));
    let status_code: u16 = status_str.trim().parse().unwrap_or(0);
    let etag = parse_etag_header(&raw_headers);
    let rate_limit = parse_rate_limit_headers(&raw_headers, authenticated);

    Ok(CurlConditionalResponse {
        status_code,
        body: body.to_string(),
        etag,
        rate_limit,
    })
}

/// Cached GET helper for general JSON APIs (e.g. crates.io) with 30-minute TTL.
pub(crate) fn cached_http_get(
    cache_key: &str,
    url: &str,
    force_refresh: bool,
) -> Result<(String, bool), String> {
    if !force_refresh && let Some(cached) = read_cache(cache_key) {
        return Ok((cached, true));
    }
    let fetched = curl_request(url, "GET", &[], None)?;
    write_cache(cache_key, &fetched);
    Ok((fetched, false))
}

// ---------------------------------------------------------------------------
// GitHub Latest Release resolver (with ETag / 304 & rate-limit reporting)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct GitHubReleaseResponse {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<GitHubReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// Detailed GitHub Release metadata including release notes, ETag cache status,
/// API rate-limit quota, and an optional architecture-matched asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubReleaseDetails {
    pub owner: String,
    pub repo: String,
    pub tag_name: String,
    pub release_url: String,
    pub release_body: Option<String>,
    pub prerelease: bool,
    pub resolved_asset: Option<ResolvedGitHubAsset>,
    pub rate_limit: Option<GitHubRateLimit>,
    pub from_cache: bool,
}

fn match_release_asset(
    owner: &str,
    repo: &str,
    release: &GitHubReleaseResponse,
    arch: CpuArch,
    pkg_manager: PkgManager,
    preferred_format: Option<&str>,
    asset_pattern: Option<&str>,
) -> Option<ResolvedGitHubAsset> {
    let pattern_lower = asset_pattern
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());
    let (_, format, asset) = release
        .assets
        .iter()
        .filter_map(|asset| {
            score_github_asset(&asset.name, arch, pkg_manager, preferred_format).map(
                |(mut score, format)| {
                    if let Some(ref pat) = pattern_lower
                        && asset.name.to_ascii_lowercase().contains(pat)
                    {
                        score += 60;
                    }
                    (score, format, asset)
                },
            )
        })
        .max_by(|(s1, _, a1), (s2, _, a2)| s1.cmp(s2).then_with(|| a1.name.cmp(&a2.name)))?;

    let target_lower = asset.name.to_ascii_lowercase();
    let sha256_url = release
        .assets
        .iter()
        .find(|a| {
            let l = a.name.to_ascii_lowercase();
            l == format!("{target_lower}.sha256")
                || l == format!("{target_lower}.sha256sum")
                || l.contains("sha256sums")
                || l == "sha256.txt"
                || l == "checksums.txt"
        })
        .map(|a| a.browser_download_url.clone());

    Some(ResolvedGitHubAsset {
        owner: owner.to_string(),
        repo: repo.to_string(),
        tag_name: release.tag_name.clone(),
        release_url: release.html_url.clone(),
        asset_name: asset.name.clone(),
        download_url: asset.browser_download_url.clone(),
        size_bytes: asset.size,
        format,
        sha256_url,
    })
}

/// Fetches `owner/repo`'s latest GitHub Release using a 30-minute disk cache
/// and `If-None-Match` ETag conditional requests (HTTP 304 does not consume
/// GitHub API quota). Returns `Ok` even when no compatible Linux asset exists
/// (`resolved_asset: None`) so callers can gracefully degrade to opening the
/// release page.
pub fn fetch_github_latest_release_cached(
    owner: &str,
    repo: &str,
    arch: CpuArch,
    pkg_manager: PkgManager,
    preferred_format: Option<&str>,
    github_token: Option<&str>,
    force_refresh: bool,
) -> Result<GitHubReleaseDetails, String> {
    fetch_github_release_with_options(
        owner,
        repo,
        arch,
        pkg_manager,
        preferred_format,
        None,
        false,
        github_token,
        force_refresh,
    )
}

/// Fetches either the latest stable release (`include_prerelease == false`) or the newest
/// non-draft release including pre-releases (`include_prerelease == true`), with optional
/// case-insensitive `asset_pattern` preference and ETag 304 caching.
#[allow(clippy::too_many_arguments)]
pub fn fetch_github_release_with_options(
    owner: &str,
    repo: &str,
    arch: CpuArch,
    pkg_manager: PkgManager,
    preferred_format: Option<&str>,
    asset_pattern: Option<&str>,
    include_prerelease: bool,
    github_token: Option<&str>,
    force_refresh: bool,
) -> Result<GitHubReleaseDetails, String> {
    let parse_release = |raw: &str| -> Result<GitHubReleaseResponse, String> {
        if include_prerelease {
            let list: Vec<GitHubReleaseResponse> = serde_json::from_str(raw).map_err(|e| {
                format!("Failed to parse GitHub releases list for {owner}/{repo}: {e}")
            })?;
            list.into_iter()
                .find(|r| !r.draft)
                .ok_or_else(|| format!("No published releases found for {owner}/{repo}"))
        } else {
            serde_json::from_str(raw)
                .map_err(|e| format!("Failed to parse GitHub release JSON for {owner}/{repo}: {e}"))
        }
    };

    let cache_key = if include_prerelease {
        format!(
            "gh_releases_pre:{}/{}",
            owner.to_ascii_lowercase(),
            repo.to_ascii_lowercase()
        )
    } else {
        format!(
            "gh_release:{}/{}",
            owner.to_ascii_lowercase(),
            repo.to_ascii_lowercase()
        )
    };
    let authenticated = github_token.map(str::trim).is_some_and(|t| !t.is_empty());
    let now = now_unix_secs();
    let existing = read_etag_cache(&cache_key);

    // 1. Fresh TTL hit (zero network calls, zero API quota).
    if !force_refresh
        && let Some(ref entry) = existing
        && now.saturating_sub(entry.cached_at_unix) <= CACHE_TTL.as_secs()
    {
        let release = parse_release(&entry.body)?;
        let resolved_asset = match_release_asset(
            owner,
            repo,
            &release,
            arch,
            pkg_manager,
            preferred_format,
            asset_pattern,
        );
        return Ok(GitHubReleaseDetails {
            owner: owner.to_string(),
            repo: repo.to_string(),
            tag_name: release.tag_name,
            release_url: release.html_url,
            release_body: release.body,
            prerelease: release.prerelease,
            resolved_asset,
            rate_limit: entry.rate_limit,
            from_cache: true,
        });
    }

    // 2. Conditional GET with ETag (`If-None-Match`) when cached entry exists.
    let url = if include_prerelease {
        format!("https://api.github.com/repos/{owner}/{repo}/releases?per_page=8")
    } else {
        format!("https://api.github.com/repos/{owner}/{repo}/releases/latest")
    };
    let headers = github_headers(github_token);
    let if_none_match = existing.as_ref().and_then(|e| e.etag.as_deref());
    let resp = curl_get_conditional(&url, &headers, if_none_match, authenticated)?;

    let (body, from_cache, rate_limit) = if resp.status_code == 304 {
        if let Some(mut entry) = existing {
            entry.cached_at_unix = now;
            if resp.rate_limit.is_some() {
                entry.rate_limit = resp.rate_limit;
            }
            write_etag_cache(&cache_key, &entry);
            (entry.body, true, entry.rate_limit)
        } else {
            return Err(format!(
                "Unexpected HTTP 304 without cached body for {owner}/{repo}"
            ));
        }
    } else if (200..300).contains(&resp.status_code) {
        let entry = CachedHttpEntry {
            body: resp.body.clone(),
            etag: resp.etag,
            cached_at_unix: now,
            rate_limit: resp.rate_limit,
        };
        write_etag_cache(&cache_key, &entry);
        (resp.body, false, resp.rate_limit)
    } else if resp.status_code == 403 {
        return Err(
            "GitHub API rate limit exceeded (HTTP 403). Configure a GitHub token in Settings to increase quota."
                .to_string(),
        );
    } else if resp.status_code == 404 {
        return Err(format!(
            "Repository or latest release not found: {owner}/{repo} (HTTP 404)"
        ));
    } else {
        return Err(format!("HTTP {} from {url}", resp.status_code));
    };

    let release = parse_release(&body)?;
    let resolved_asset = match_release_asset(
        owner,
        repo,
        &release,
        arch,
        pkg_manager,
        preferred_format,
        asset_pattern,
    );

    Ok(GitHubReleaseDetails {
        owner: owner.to_string(),
        repo: repo.to_string(),
        tag_name: release.tag_name,
        release_url: release.html_url,
        release_body: release.body,
        prerelease: release.prerelease,
        resolved_asset,
        rate_limit,
        from_cache,
    })
}

/// Resolves the best Linux release asset from `owner/repo`'s latest GitHub Release.
pub fn resolve_github_latest_release(
    owner: &str,
    repo: &str,
    arch: CpuArch,
    pkg_manager: PkgManager,
    preferred_format: Option<&str>,
    github_token: Option<&str>,
) -> Result<ResolvedGitHubAsset, String> {
    let details = fetch_github_latest_release_cached(
        owner,
        repo,
        arch,
        pkg_manager,
        preferred_format,
        github_token,
        false,
    )?;
    details.resolved_asset.ok_or_else(|| {
        format!(
            "No compatible Linux {} asset found in {owner}/{repo} ({})",
            arch.as_str(),
            details.tag_name
        )
    })
}

// ---------------------------------------------------------------------------
// Flathub v2 Search
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct FlathubSearchResponse {
    #[serde(default)]
    hits: Vec<FlathubHit>,
}

#[derive(Debug, Deserialize)]
struct FlathubHit {
    app_id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    categories: Option<Vec<String>>,
}

fn infer_flathub_category(categories: &[String]) -> MarketCategory {
    for c in categories {
        match c.to_ascii_lowercase().as_str() {
            "development" => return MarketCategory::DevTools,
            "network" | "webbrowser" => return MarketCategory::BrowsersNet,
            "chat" | "instantmessaging" | "email" => return MarketCategory::Social,
            "office" | "education" => return MarketCategory::Productivity,
            "audiovideo" | "graphics" | "audio" | "video" => return MarketCategory::MediaCreative,
            "game" => return MarketCategory::Gaming,
            "system" | "utility" | "settings" => return MarketCategory::SystemUtils,
            _ => {}
        }
    }
    MarketCategory::SystemUtils
}

/// Searches Flathub via `POST https://flathub.org/api/v2/search` (capped to 24 results).
pub fn search_flathub(query: &str) -> Result<Vec<MarketApp>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let payload = serde_json::json!({ "query": trimmed }).to_string();
    let body = curl_request(
        "https://flathub.org/api/v2/search",
        "POST",
        &[],
        Some(&payload),
    )?;

    let parsed: FlathubSearchResponse = serde_json::from_str(&body)
        .map_err(|e| format!("Failed to parse Flathub search response: {e}"))?;

    let apps = parsed
        .hits
        .into_iter()
        .take(FLATHUB_MAX_RESULTS)
        .filter(|h| !h.app_id.trim().is_empty())
        .map(|hit| {
            let name = hit
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| hit.app_id.clone());
            let summary = hit
                .summary
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| "Flathub Linux application".to_string());
            let cats = hit.categories.unwrap_or_default();
            let category = infer_flathub_category(&cats);
            let icon_url = hit.icon.filter(|u| !u.trim().is_empty());

            MarketApp {
                id: format!("flathub-{}", hit.app_id.to_ascii_lowercase()),
                name,
                summary_zh: summary.clone(),
                summary_en: summary,
                category,
                origin: MarketOrigin::Flathub,
                homepage: format!("https://flathub.org/apps/{}", hit.app_id),
                icon_hint: "flatpak".to_string(),
                icon_url,
                tags: vec!["flathub".to_string(), "flatpak".to_string()],
                methods: vec![InstallMethod::Flathub {
                    app_id: hit.app_id.clone(),
                }],
                detect_bin: None,
                detect_flatpak: Some(hit.app_id),
                stars: None,
                featured_rank: None,
            }
        })
        .collect();

    Ok(apps)
}

// ---------------------------------------------------------------------------
// GitHub Repository Search
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct GitHubSearchResponse {
    #[serde(default)]
    items: Vec<GitHubRepoItem>,
}

#[derive(Debug, Deserialize)]
struct GitHubRepoItem {
    name: String,
    #[serde(default)]
    description: Option<String>,
    html_url: String,
    #[serde(default)]
    homepage: Option<String>,
    #[serde(default)]
    stargazers_count: u64,
    owner: GitHubRepoOwner,
    #[serde(default)]
    topics: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubRepoOwner {
    login: String,
    #[serde(default)]
    avatar_url: Option<String>,
}

fn infer_github_category(topics: &[String]) -> MarketCategory {
    for t in topics {
        let lower = t.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "ai" | "llm" | "agent" | "agents" | "chatgpt"
        ) {
            return MarketCategory::AiAgents;
        }
        if matches!(lower.as_str(), "browser" | "vpn" | "proxy" | "network") {
            return MarketCategory::BrowsersNet;
        }
        if matches!(lower.as_str(), "chat" | "messenger" | "matrix" | "telegram") {
            return MarketCategory::Social;
        }
        if matches!(
            lower.as_str(),
            "notes" | "markdown" | "productivity" | "office"
        ) {
            return MarketCategory::Productivity;
        }
        if matches!(
            lower.as_str(),
            "music" | "video" | "audio" | "media" | "graphics"
        ) {
            return MarketCategory::MediaCreative;
        }
        if matches!(lower.as_str(), "game" | "gaming" | "emulator" | "launcher") {
            return MarketCategory::Gaming;
        }
    }
    MarketCategory::DevTools
}

/// Searches GitHub repositories tagged with `topic:linux` sorted by stars.
pub fn search_github_apps(
    query: &str,
    github_token: Option<&str>,
) -> Result<Vec<MarketApp>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let cache_key = format!("gh_search:{}", trimmed.to_ascii_lowercase());
    let body = if let Some(cached) = read_cache(&cache_key) {
        cached
    } else {
        let encoded = url_encode_query(trimmed);
        let url = format!(
            "https://api.github.com/search/repositories?q={encoded}+topic:linux&sort=stars&order=desc&per_page=15"
        );
        let headers = github_headers(github_token);
        let fetched = curl_request(&url, "GET", &headers, None)?;
        write_cache(&cache_key, &fetched);
        fetched
    };

    let parsed: GitHubSearchResponse = serde_json::from_str(&body)
        .map_err(|e| format!("Failed to parse GitHub search response: {e}"))?;

    let apps = parsed
        .items
        .into_iter()
        .map(|item| {
            let owner = item.owner.login;
            let repo = item.name;
            let summary = item
                .description
                .filter(|d| !d.trim().is_empty())
                .unwrap_or_else(|| format!("GitHub project {owner}/{repo}"));
            let homepage = item
                .homepage
                .filter(|h| h.starts_with("http://") || h.starts_with("https://"))
                .unwrap_or(item.html_url);
            let category = infer_github_category(&item.topics);
            let mut tags: Vec<String> = item.topics.into_iter().take(5).collect();
            if tags.is_empty() {
                tags.push("github".to_string());
            }

            MarketApp {
                id: format!(
                    "github-{}-{}",
                    owner.to_ascii_lowercase(),
                    repo.to_ascii_lowercase()
                ),
                name: repo.clone(),
                summary_zh: summary.clone(),
                summary_en: summary,
                category,
                origin: MarketOrigin::GitHub,
                homepage,
                icon_hint: "github".to_string(),
                icon_url: item.owner.avatar_url.filter(|u| !u.trim().is_empty()),
                tags,
                methods: vec![InstallMethod::GitHubRelease {
                    owner,
                    repo: repo.clone(),
                    preferred_format: Some("AppImage".to_string()),
                }],
                detect_bin: Some(repo.to_ascii_lowercase()),
                detect_flatpak: None,
                stars: Some(item.stargazers_count),
                featured_rank: None,
            }
        })
        .collect();

    Ok(apps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_slugs_and_urls() {
        assert_eq!(
            parse_github_repo_input("obsidianmd/obsidian-releases"),
            Some(("obsidianmd".into(), "obsidian-releases".into()))
        );
        assert_eq!(
            parse_github_repo_input("https://github.com/neovim/neovim/"),
            Some(("neovim".into(), "neovim".into()))
        );
        assert_eq!(
            parse_github_repo_input("https://github.com/neovim/neovim.git"),
            Some(("neovim".into(), "neovim".into()))
        );
        assert_eq!(
            parse_github_repo_input("https://github.com/zed-industries/zed/releases/tag/v0.180.0"),
            Some(("zed-industries".into(), "zed".into()))
        );
        assert_eq!(
            parse_github_repo_input("git@github.com:BurntSushi/ripgrep.git"),
            Some(("BurntSushi".into(), "ripgrep".into()))
        );
        assert_eq!(parse_github_repo_input(""), None);
        assert_eq!(parse_github_repo_input("only-one-segment"), None);
        assert_eq!(
            parse_github_repo_input("https://gitlab.com/owner/repo"),
            None
        );
    }

    #[test]
    fn rejects_non_linux_and_checksum_assets() {
        let bad = [
            "App-1.0-x64.exe",
            "App-1.0.msi",
            "App-1.0-arm64.dmg",
            "App-1.0.pkg",
            "App-1.0-darwin-x86_64.tar.gz",
            "App-1.0-macos-universal.tar.gz",
            "App-1.0-windows-x64.zip",
            "App-1.0-win64.zip",
            "App-1.0-x86_64.AppImage.sha256",
            "App-1.0-x86_64.AppImage.sig",
            "App-1.0-x86_64.AppImage.asc",
            "App-1.0-x86_64.AppImage.zsync",
            "App-1.0-source.tar.gz",
            "App-1.0-src.tar.xz",
        ];
        for name in bad {
            assert_eq!(
                score_github_asset(name, CpuArch::X86_64, PkgManager::Apt, None),
                None,
                "expected {name} to be rejected"
            );
        }
    }

    #[test]
    fn enforces_strict_cpu_arch_matching() {
        // x86_64 rejects arm64/aarch64/riscv/i386
        assert_eq!(
            score_github_asset(
                "CoolApp-1.2.0-arm64.AppImage",
                CpuArch::X86_64,
                PkgManager::Apt,
                None
            ),
            None
        );
        assert_eq!(
            score_github_asset(
                "CoolApp-1.2.0-aarch64.deb",
                CpuArch::X86_64,
                PkgManager::Apt,
                None
            ),
            None
        );
        assert_eq!(
            score_github_asset(
                "CoolApp-1.2.0-i686.AppImage",
                CpuArch::X86_64,
                PkgManager::Apt,
                None
            ),
            None
        );
        assert_eq!(
            score_github_asset(
                "CoolApp-1.2.0-riscv64.tar.gz",
                CpuArch::X86_64,
                PkgManager::Apt,
                None
            ),
            None
        );

        // aarch64 REQUIRES arm64/aarch64 and rejects x86_64/untagged
        assert_eq!(
            score_github_asset(
                "CoolApp-1.2.0-x86_64.AppImage",
                CpuArch::Aarch64,
                PkgManager::Apt,
                None
            ),
            None
        );
        assert_eq!(
            score_github_asset(
                "CoolApp-1.2.0.AppImage",
                CpuArch::Aarch64,
                PkgManager::Apt,
                None
            ),
            None
        );
        let arm_ok = score_github_asset(
            "CoolApp-1.2.0-aarch64.AppImage",
            CpuArch::Aarch64,
            PkgManager::Apt,
            None,
        );
        assert!(arm_ok.is_some());
        assert_eq!(arm_ok.unwrap().1, "AppImage");
    }

    #[test]
    fn scores_appimage_vs_deb_and_preferred_format() {
        // On APT hosts, native .deb strictly beats AppImage when no format override is given.
        let appimage = score_github_asset(
            "Obsidian-1.7.7-x86_64.AppImage",
            CpuArch::X86_64,
            PkgManager::Apt,
            None,
        )
        .unwrap();
        let deb = score_github_asset(
            "obsidian_1.7.7_amd64.deb",
            CpuArch::X86_64,
            PkgManager::Apt,
            None,
        )
        .unwrap();
        assert_eq!(appimage.1, "AppImage");
        assert_eq!(deb.1, "deb");
        assert!(deb.0 > appimage.0);

        // On Arch/Pacman hosts (no native .deb/.rpm), AppImage beats foreign .deb.
        let appimage_arch = score_github_asset(
            "Obsidian-1.7.7-x86_64.AppImage",
            CpuArch::X86_64,
            PkgManager::Pacman,
            None,
        )
        .unwrap();
        let deb_arch = score_github_asset(
            "obsidian_1.7.7_amd64.deb",
            CpuArch::X86_64,
            PkgManager::Pacman,
            None,
        )
        .unwrap();
        assert!(appimage_arch.0 > deb_arch.0);

        // Explicit preferred_format override still boosts the chosen format.
        let appimage_pref = score_github_asset(
            "Obsidian-1.7.7-x86_64.AppImage",
            CpuArch::X86_64,
            PkgManager::Apt,
            Some("AppImage"),
        )
        .unwrap();
        let deb_non_pref = score_github_asset(
            "obsidian_1.7.7_amd64.deb",
            CpuArch::X86_64,
            PkgManager::Apt,
            Some("AppImage"),
        )
        .unwrap();
        assert!(appimage_pref.0 > deb_non_pref.0);

        // On Dnf, native .rpm beats both .deb and .AppImage.
        let rpm_dnf = score_github_asset(
            "tool-1.0.x86_64.rpm",
            CpuArch::X86_64,
            PkgManager::Dnf,
            None,
        )
        .unwrap();
        let deb_dnf =
            score_github_asset("tool_1.0_amd64.deb", CpuArch::X86_64, PkgManager::Dnf, None)
                .unwrap();
        let appimage_dnf = score_github_asset(
            "tool-1.0-x86_64.AppImage",
            CpuArch::X86_64,
            PkgManager::Dnf,
            None,
        )
        .unwrap();
        assert!(rpm_dnf.0 > deb_dnf.0);
        assert!(rpm_dnf.0 > appimage_dnf.0);
    }

    #[test]
    fn parses_flathub_response_with_null_categories() {
        let json = r#"{
            "hits": [{
                "app_id": "com.obsproject.Studio",
                "name": "OBS Studio",
                "summary": "Live stream and record videos",
                "icon": "https://dl.flathub.org/icon.png",
                "categories": null
            }]
        }"#;
        let parsed: FlathubSearchResponse = serde_json::from_str(json).expect("should parse null");
        assert_eq!(parsed.hits.len(), 1);
        assert_eq!(parsed.hits[0].app_id, "com.obsproject.Studio");
        assert!(parsed.hits[0].categories.is_none());
    }

    #[test]
    fn parses_etag_and_rate_limit_headers_across_redirects() {
        let raw = "HTTP/1.1 302 Found\r\nLocation: /releases/1\r\n\r\nHTTP/2 200\r\netag: W/\"abc123\"\r\nx-ratelimit-remaining: 42\r\nx-ratelimit-limit: 60\r\nx-ratelimit-reset: 1700000000\r\n\r\n";
        assert_eq!(parse_etag_header(raw).as_deref(), Some("W/\"abc123\""));
        let rl = parse_rate_limit_headers(raw, true).expect("rate limit");
        assert_eq!(rl.remaining, 42);
        assert_eq!(rl.limit, 60);
        assert_eq!(rl.reset_unix, 1_700_000_000);
        assert!(rl.authenticated);
    }

    #[test]
    fn asset_pattern_prefers_matching_variant() {
        let release = GitHubReleaseResponse {
            tag_name: "v1.2.3".to_string(),
            html_url: "/acme/tool/releases/tag/v1.2.3".to_string(),
            body: None,
            prerelease: false,
            draft: false,
            assets: vec![
                GitHubReleaseAsset {
                    name: "tool-1.2.3-x86_64-gnu.AppImage".to_string(),
                    browser_download_url: "/dl/gnu.AppImage".to_string(),
                    size: 10_000,
                },
                GitHubReleaseAsset {
                    name: "tool-1.2.3-x86_64-wayland.AppImage".to_string(),
                    browser_download_url: "/dl/wayland.AppImage".to_string(),
                    size: 10_000,
                },
            ],
        };
        let picked = match_release_asset(
            "acme",
            "tool",
            &release,
            CpuArch::X86_64,
            PkgManager::Apt,
            Some("AppImage"),
            Some("wayland"),
        )
        .expect("should resolve asset");
        assert_eq!(picked.asset_name, "tool-1.2.3-x86_64-wayland.AppImage");
    }
}
