use std::cmp::Ordering;

use regex::Regex;

/// Normalized parsed version supporting SemVer, CalVer, 4-part builds (Android Studio),
/// Debian/RPM epochs (`1:2.3.4`), and pre-release suffixes (`-beta.1`, `-rc2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedVersion {
    pub epoch: u64,
    pub segments: Vec<u64>,
    pub prerelease: Option<String>,
}

/// Normalize a raw version string by trimming whitespace, leading `v`/`V`/`release-`,
/// and stripping `+build` metadata.
pub fn normalize_version_str(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_prefix = trimmed
        .strip_prefix("release-")
        .or_else(|| trimmed.strip_prefix("Release-"))
        .or_else(|| trimmed.strip_prefix("rel-"))
        .or_else(|| trimmed.strip_prefix('v'))
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    without_prefix
        .split('+')
        .next()
        .unwrap_or(without_prefix)
        .trim()
        .to_string()
}

/// Parse a version string into structured numeric segments + optional pre-release tag.
pub fn parse_version(raw: &str) -> Option<ParsedVersion> {
    let norm = normalize_version_str(raw);
    if norm.is_empty() {
        return None;
    }

    let (epoch, rest) = if let Some((ep, after)) = norm.split_once(':') {
        if let Ok(ep_num) = ep.trim().parse::<u64>() {
            (ep_num, after.trim())
        } else {
            (0, norm.as_str())
        }
    } else {
        (0, norm.as_str())
    };

    // Split off prerelease or Debian revision suffix.
    // Note: Debian package revision like `1.2.3-1ubuntu1` is not a prerelease unless it
    // contains alpha/beta/rc/dev/nightly/canary/pre/preview.
    let (core_part, prerelease) = if let Some((left, right)) = rest.split_once('-') {
        let lower_right = right.to_ascii_lowercase();
        let is_pre = [
            "alpha", "beta", "rc", "pre", "preview", "dev", "nightly", "canary", "eap",
        ]
        .iter()
        .any(|kw| lower_right.contains(kw));
        if is_pre {
            (left, Some(lower_right))
        } else {
            // Treat numeric revision like `-1` as an extra numeric segment if purely numeric.
            (left, None)
        }
    } else if let Some((left, right)) = rest.split_once('~') {
        (left, Some(right.to_ascii_lowercase()))
    } else {
        (rest, None)
    };

    let mut segments = Vec::new();
    for part in core_part.split('.') {
        let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            break;
        }
        if let Ok(n) = digits.parse::<u64>() {
            segments.push(n);
        }
    }

    if segments.is_empty() {
        return None;
    }

    Some(ParsedVersion {
        epoch,
        segments,
        prerelease,
    })
}

fn prerelease_rank(pre: &str) -> u8 {
    let lower = pre.to_ascii_lowercase();
    if lower.contains("nightly") || lower.contains("dev") || lower.contains("canary") {
        1
    } else if lower.contains("alpha") {
        2
    } else if lower.contains("beta") || lower.contains("eap") {
        3
    } else if lower.contains("rc") || lower.contains("pre") || lower.contains("preview") {
        4
    } else {
        3
    }
}

impl Ord for ParsedVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        match self.epoch.cmp(&other.epoch) {
            Ordering::Equal => {}
            ord => return ord,
        }

        let max_len = self.segments.len().max(other.segments.len());
        for i in 0..max_len {
            let a = self.segments.get(i).copied().unwrap_or(0);
            let b = other.segments.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => {}
                ord => return ord,
            }
        }

        // Stable release (`None`) is newer than any pre-release (`Some`).
        match (&self.prerelease, &other.prerelease) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => prerelease_rank(a)
                .cmp(&prerelease_rank(b))
                .then_with(|| a.cmp(b)),
        }
    }
}

impl PartialOrd for ParsedVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Compare two version strings, falling back to normalized case-insensitive comparison.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    match (parse_version(a), parse_version(b)) {
        (Some(va), Some(vb)) => va.cmp(&vb),
        _ => normalize_version_str(a)
            .to_ascii_lowercase()
            .cmp(&normalize_version_str(b).to_ascii_lowercase()),
    }
}

/// Returns true if `candidate` is strictly newer than `current`.
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    compare_versions(candidate, current) == Ordering::Greater
}

/// Returns true if two version strings represent the same release.
pub fn versions_match(a: &str, b: &str) -> bool {
    compare_versions(a, b) == Ordering::Equal
}

/// Extract the first version string from arbitrary text (URL, filename, `--version` output).
pub fn extract_version_from_text(text: &str, custom_regex: Option<&str>) -> Option<String> {
    if let Some(pat) = custom_regex
        && let Ok(re) = Regex::new(pat)
        && let Some(caps) = re.captures(text)
    {
        if let Some(m) = caps.get(1) {
            return Some(normalize_version_str(m.as_str()));
        }
        if let Some(m) = caps.get(0) {
            return Some(normalize_version_str(m.as_str()));
        }
    }

    // Default pattern matching 2-to-4 numeric dot-separated segments with optional prerelease.
    let re = Regex::new(
        r"(?i)(?:^|[^0-9])v?([0-9]+\.[0-9]+(?:\.[0-9]+){0,2}(?:-(?:alpha|beta|rc|pre|preview|canary|eap)[0-9._-]*)?)",
    )
    .ok()?;
    re.captures(text)
        .and_then(|caps| caps.get(1))
        .map(|m| normalize_version_str(m.as_str()))
}
