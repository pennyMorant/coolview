//! Bounded background icon downloader and disk cache for Coolview's App Market.
//!
//! Resolves original application logos in three fast, non-blocking tiers:
//! 1. Local Linux `.desktop` & icon-theme index via [`crate::app_icons::resolve_process_icon`].
//! 2. In-memory memoized resolution map (`RwLock<HashMap<String, Option<PathBuf>>>`).
//! 3. On-disk cache at `~/.cache/coolview/market-icons/<safe_id>.{png,svg,webp,jpg}`.
//!
//! On a cache miss with a valid `icon_url`, a bounded pool of at most 4 background
//! `curl` workers fetches the asset, validates its magic bytes via [`detect_image_ext`],
//! writes it atomically (`tmp` + `rename`), and bumps an atomic revision counter so the
//! UI can re-render once icons arrive.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

use coolview_core::model::ProcessOrigin;
use coolview_market::host_command;

const MAX_CONCURRENT_DOWNLOADS: usize = 4;
const MAX_ICON_BYTES: usize = 4 * 1024 * 1024;
const CACHE_EXTS: &[&str] = &["png", "svg", "webp", "jpg"];

static CACHE: OnceLock<MarketIconCache> = OnceLock::new();

struct MarketIconCache {
    cache_dir: PathBuf,
    resolved: RwLock<HashMap<String, Option<PathBuf>>>,
    in_flight: Mutex<HashSet<String>>,
    active_workers: AtomicUsize,
    pending_queue: Mutex<VecDeque<(String, String)>>,
    revision: AtomicU64,
}

impl MarketIconCache {
    fn new() -> Self {
        let cache_dir = dirs::cache_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("coolview")
            .join("market-icons");
        Self {
            cache_dir,
            resolved: RwLock::new(HashMap::new()),
            in_flight: Mutex::new(HashSet::new()),
            active_workers: AtomicUsize::new(0),
            pending_queue: Mutex::new(VecDeque::new()),
            revision: AtomicU64::new(0),
        }
    }

    fn find_cached_on_disk(&self, key: &str) -> Option<PathBuf> {
        for ext in CACHE_EXTS {
            let candidate = self.cache_dir.join(format!("{key}.{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }

    fn enqueue_download(&'static self, key: String, url: String) {
        let inserted = self
            .in_flight
            .lock()
            .map(|mut set| set.insert(key.clone()))
            .unwrap_or(false);
        if !inserted {
            return;
        }
        if let Ok(mut queue) = self.pending_queue.lock() {
            queue.push_back((key, url));
        }
        self.maybe_spawn_worker();
    }

    fn maybe_spawn_worker(&'static self) {
        loop {
            let current = self.active_workers.load(Ordering::Acquire);
            if current >= MAX_CONCURRENT_DOWNLOADS {
                return;
            }
            if self
                .active_workers
                .compare_exchange(current, current + 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                let spawned = std::thread::Builder::new()
                    .name(format!("coolview-market-icon-{}", current + 1))
                    .spawn(move || self.worker_loop());
                if spawned.is_err() {
                    self.active_workers.fetch_sub(1, Ordering::AcqRel);
                }
                return;
            }
        }
    }

    fn worker_loop(&'static self) {
        loop {
            let next = self
                .pending_queue
                .lock()
                .ok()
                .and_then(|mut q| q.pop_front());
            let Some((key, url)) = next else {
                break;
            };

            let saved = self.download_and_cache(&key, &url);

            if let Ok(mut resolved) = self.resolved.write() {
                resolved.insert(key.clone(), saved.clone());
            }
            if let Ok(mut inflight) = self.in_flight.lock() {
                inflight.remove(&key);
            }
            if saved.is_some() {
                self.revision.fetch_add(1, Ordering::Release);
            }
        }

        self.active_workers.fetch_sub(1, Ordering::AcqRel);

        // Guard against a producer pushing right before this worker decremented `active_workers`.
        let has_more = self
            .pending_queue
            .lock()
            .map(|q| !q.is_empty())
            .unwrap_or(false);
        if has_more {
            self.maybe_spawn_worker();
        }
    }

    fn download_and_cache(&self, key: &str, url: &str) -> Option<PathBuf> {
        let output = host_command("curl")
            .args([
                "-fsSL",
                "--connect-timeout",
                "6",
                "--max-time",
                "12",
                "-H",
                "User-Agent: Coolview-Icons/0.1",
                url,
            ])
            .output()
            .ok()?;

        if !output.status.success()
            || output.stdout.is_empty()
            || output.stdout.len() > MAX_ICON_BYTES
        {
            return None;
        }

        let ext = detect_image_ext(&output.stdout)?;
        fs::create_dir_all(&self.cache_dir).ok()?;

        let final_path = self.cache_dir.join(format!("{key}.{ext}"));
        let tmp_path = self
            .cache_dir
            .join(format!(".{key}.{}.{ext}.tmp", std::process::id()));

        if fs::write(&tmp_path, &output.stdout).is_err() {
            let _ = fs::remove_file(&tmp_path);
            return None;
        }
        if fs::rename(&tmp_path, &final_path).is_err() {
            let _ = fs::remove_file(&tmp_path);
            return None;
        }

        Some(final_path)
    }
}

fn cache() -> &'static MarketIconCache {
    CACHE.get_or_init(MarketIconCache::new)
}

/// Strictly inspects image magic bytes / SVG XML header and returns the safe file extension.
///
/// Rejects HTML error pages, `.ico` files, empty buffers, and truncated headers so corrupted
/// assets are never persisted to disk.
pub fn detect_image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.is_empty() {
        return None;
    }

    // PNG: 89 50 4E 47 0D 0A 1A 0A
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("png");
    }

    // JPEG: FF D8 FF
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("jpg");
    }

    // WebP: RIFF....WEBP
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }

    // SVG: trimmed UTF-8 prefix starts with `<svg` or (`<?xml` and contains `<svg`).
    let prefix_len = bytes.len().min(4096);
    let prefix = match std::str::from_utf8(&bytes[..prefix_len]) {
        Ok(s) => s,
        Err(err) => std::str::from_utf8(&bytes[..err.valid_up_to()]).ok()?,
    };
    let trimmed = prefix.trim_start_matches('\u{feff}').trim_start();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("<svg") || (lower.starts_with("<?xml") && lower.contains("<svg")) {
        return Some("svg");
    }

    None
}

/// Converts an arbitrary app identifier into a safe, flat filename stem for disk caching.
pub fn sanitize_cache_key(app_id: &str) -> String {
    let sanitized: String = app_id
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = sanitized.trim_matches('_');
    if trimmed.is_empty() {
        "app".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Monotonic counter incremented each time a newly downloaded market icon is saved to disk.
pub fn icon_revision() -> u64 {
    CACHE
        .get()
        .map(|c| c.revision.load(Ordering::Acquire))
        .unwrap_or(0)
}

/// Returns `true` while any background market icon download is active or queued.
pub fn has_pending_downloads() -> bool {
    let Some(c) = CACHE.get() else {
        return false;
    };
    if c.active_workers.load(Ordering::Acquire) > 0 {
        return true;
    }
    if c.in_flight.lock().map(|s| !s.is_empty()).unwrap_or(false) {
        return true;
    }
    c.pending_queue
        .lock()
        .map(|q| !q.is_empty())
        .unwrap_or(false)
}

/// Resolves an application's logo path without blocking the UI thread.
///
/// 1. Checks local Linux `.desktop` / icon-theme cache first.
/// 2. Checks the in-memory memoization table.
/// 3. Checks the on-disk cache (`~/.cache/coolview/market-icons/<safe_id>.{png,svg,webp,jpg}`).
/// 4. On a miss with `icon_url = Some(url)`, schedules a bounded background download once and
///    returns `None` for the current frame.
pub fn resolve_or_fetch_market_icon(
    app_id: &str,
    icon_url: Option<&str>,
    fallback_name: &str,
    fallback_bin: &str,
) -> Option<PathBuf> {
    let origin = ProcessOrigin::DesktopApp {
        app_id: app_id.to_string(),
    };
    if let Some(local) =
        crate::app_icons::resolve_process_icon(fallback_name, fallback_bin, &origin)
    {
        return Some(local);
    }

    let c = cache();
    let key = sanitize_cache_key(app_id);

    if let Ok(resolved) = c.resolved.read()
        && let Some(entry) = resolved.get(&key)
    {
        return entry.clone();
    }

    if let Some(disk_path) = c.find_cached_on_disk(&key) {
        if let Ok(mut resolved) = c.resolved.write() {
            resolved.insert(key, Some(disk_path.clone()));
        }
        return Some(disk_path);
    }

    if let Some(raw_url) = icon_url {
        let url = raw_url.trim();
        if url.starts_with("https://") || url.starts_with("http://") {
            c.enqueue_download(key, url.to_string());
            return None;
        }
    }

    if let Ok(mut resolved) = c.resolved.write() {
        resolved.insert(key, None);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_image_ext_accepts_valid_formats() {
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00];
        assert_eq!(detect_image_ext(&png), Some("png"));

        let jpg = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        assert_eq!(detect_image_ext(&jpg), Some("jpg"));

        let webp = b"RIFF\x24\x00\x00\x00WEBPVP8 ";
        assert_eq!(detect_image_ext(webp), Some("webp"));

        let svg_direct = b"  \n<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";
        assert_eq!(detect_image_ext(svg_direct), Some("svg"));

        let svg_xml =
            b"\xEF\xBB\xBF<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<SVG viewBox=\"0 0 24 24\"></SVG>";
        assert_eq!(detect_image_ext(svg_xml), Some("svg"));
    }

    #[test]
    fn detect_image_ext_rejects_invalid_and_html_payloads() {
        assert_eq!(detect_image_ext(b""), None);
        assert_eq!(detect_image_ext(b"\x89PNG"), None);
        assert_eq!(detect_image_ext(b"RIFF\x00\x00\x00\x00WAVE"), None);

        // ICO header (00 00 01 00) must be rejected
        let ico = [0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x20, 0x20];
        assert_eq!(detect_image_ext(&ico), None);

        // HTML 404 page (even if it contains an inline `<svg>`) must be rejected
        let html_404 = b"<!DOCTYPE html><html><body><h1>404</h1><svg></svg></body></html>";
        assert_eq!(detect_image_ext(html_404), None);

        // Non-SVG XML payload must be rejected
        let xml_err = b"<?xml version=\"1.0\"?><Error><Code>NoSuchKey</Code></Error>";
        assert_eq!(detect_image_ext(xml_err), None);
    }

    #[test]
    fn sanitize_cache_key_produces_safe_filenames() {
        assert_eq!(sanitize_cache_key("firefox"), "firefox");
        assert_eq!(
            sanitize_cache_key("org.mozilla.Firefox"),
            "org_mozilla_firefox"
        );
        assert_eq!(
            sanitize_cache_key("gh:owner/repo-name"),
            "gh_owner_repo-name"
        );
        assert_eq!(sanitize_cache_key("../etc/passwd"), "etc_passwd");
        assert_eq!(sanitize_cache_key("   "), "app");
        assert_eq!(sanitize_cache_key("...///"), "app");
    }
}
