//! Mole-inspired Linux Safe Cleaner Engine.
//!
//! Provides a declarative set of 17 curated Linux cleanup rules across user caches,
//! system package caches, and developer tool caches, paired with strict path-guard
//! validation, symlink-safe recursive deletion, persistent whitelisting, and audit logging.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// High-level grouping for cleanup rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CleanupCategory {
    UserSafe,
    SystemPackages,
    DevCaches,
}

/// Risk level communicated to the user before cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupRisk {
    Safe,
    Moderate,
}

/// Scan result for a single declarative cleanup rule.
#[derive(Debug, Clone)]
pub struct CleanupRuleScan {
    pub id: &'static str,
    pub category: CleanupCategory,
    pub risk: CleanupRisk,
    pub requires_root: bool,
    pub default_selected: bool,
    pub title_zh: &'static str,
    pub title_en: &'static str,
    pub desc_zh: &'static str,
    pub desc_en: &'static str,
    pub protected_zh: &'static str,
    pub protected_en: &'static str,
    pub available: bool,
    pub whitelisted: bool,
    pub size_bytes: u64,
    pub item_count: usize,
    pub preview_targets: Vec<String>,
}

/// Outcome of executing a single cleanup rule.
#[derive(Debug, Clone)]
pub struct CleanupRunItemResult {
    pub id: &'static str,
    pub freed_bytes: u64,
    pub ok: bool,
    pub message: String,
}

/// Aggregated result of a cleanup run.
#[derive(Debug, Clone)]
pub struct CleanupRunSummary {
    pub total_freed_bytes: u64,
    pub results: Vec<CleanupRunItemResult>,
    pub audit_log_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy)]
enum RuleKind {
    /// Clears contents of resolved user-owned directories via `safe_clear_dir_contents`.
    UserDirs,
    /// Executes an external command (optionally via `pkexec`) and measures an optional size dir.
    Command,
}

struct RuleSpec {
    id: &'static str,
    category: CleanupCategory,
    risk: CleanupRisk,
    requires_root: bool,
    default_selected: bool,
    title_zh: &'static str,
    title_en: &'static str,
    desc_zh: &'static str,
    desc_en: &'static str,
    protected_zh: &'static str,
    protected_en: &'static str,
    kind: RuleKind,
}

const RULES: &[RuleSpec] = &[
    // --- UserSafe (zero root, default_selected: true) ---
    RuleSpec {
        id: "user-trash",
        category: CleanupCategory::UserSafe,
        risk: CleanupRisk::Safe,
        requires_root: false,
        default_selected: true,
        title_zh: "回收站文件",
        title_en: "Trash Bin",
        desc_zh: "清空当前用户的 FreeDesktop 回收站内容与元数据。",
        desc_en: "Empty the current user's FreeDesktop Trash files and metadata.",
        protected_zh: "不触碰桌面、文档及任何未移入回收站的文件。",
        protected_en: "Never touches Desktop, Documents, or any file outside Trash.",
        kind: RuleKind::UserDirs,
    },
    RuleSpec {
        id: "user-thumbnails",
        category: CleanupCategory::UserSafe,
        risk: CleanupRisk::Safe,
        requires_root: false,
        default_selected: true,
        title_zh: "缩略图缓存",
        title_en: "Thumbnail Cache",
        desc_zh: "清理文件管理器生成的图片与视频缩略图缓存，浏览时会自动重建。",
        desc_en: "Clear file manager image and video thumbnails; regenerated on demand.",
        protected_zh: "不触碰任何原始图片、视频或相册目录。",
        protected_en: "Never touches original photos, videos, or media libraries.",
        kind: RuleKind::UserDirs,
    },
    RuleSpec {
        id: "user-browser-cache",
        category: CleanupCategory::UserSafe,
        risk: CleanupRisk::Safe,
        requires_root: false,
        default_selected: true,
        title_zh: "浏览器网页缓存",
        title_en: "Browser Web Cache",
        desc_zh: "清理 Chrome、Chromium、Edge、Brave 与 Firefox 的网页及着色器缓存。",
        desc_en: "Clear web, code, and GPU caches for Chrome, Chromium, Edge, Brave, and Firefox.",
        protected_zh: "严格保留 Cookie、登录态、书签、密码、扩展与浏览器配置文件。",
        protected_en: "Strictly preserves cookies, logins, bookmarks, passwords, extensions, and profiles.",
        kind: RuleKind::UserDirs,
    },
    RuleSpec {
        id: "user-coolview-cache",
        category: CleanupCategory::UserSafe,
        risk: CleanupRisk::Safe,
        requires_root: false,
        default_selected: true,
        title_zh: "Coolview 应用缓存",
        title_en: "Coolview Cache",
        desc_zh: "清理 Coolview 更新安装包与临时缓存文件。",
        desc_en: "Clear Coolview downloaded update artifacts and temporary cache files.",
        protected_zh: "不触碰 Coolview 配置文件、历史记录或白名单设置。",
        protected_en: "Never touches Coolview settings, history data, or cleaner whitelist.",
        kind: RuleKind::UserDirs,
    },
    // --- SystemPackages (auto-detects host) ---
    RuleSpec {
        id: "sys-apt-cache",
        category: CleanupCategory::SystemPackages,
        risk: CleanupRisk::Safe,
        requires_root: true,
        default_selected: true,
        title_zh: "APT 软件包缓存",
        title_en: "APT Package Cache",
        desc_zh: "清理 /var/cache/apt/archives 中已下载的 .deb 安装包缓存。",
        desc_en: "Clean downloaded .deb archives in /var/cache/apt/archives via apt-get clean.",
        protected_zh: "不卸载任何已安装软件包，也不修改 APT 软件源配置。",
        protected_en: "Does not uninstall packages or alter APT repository sources.",
        kind: RuleKind::Command,
    },
    RuleSpec {
        id: "sys-dnf-cache",
        category: CleanupCategory::SystemPackages,
        risk: CleanupRisk::Safe,
        requires_root: true,
        default_selected: true,
        title_zh: "DNF 软件包缓存",
        title_en: "DNF Package Cache",
        desc_zh: "清理 /var/cache/dnf 中已下载的 RPM 软件包缓存。",
        desc_en: "Clean cached RPM packages in /var/cache/dnf via dnf clean packages.",
        protected_zh: "不卸载任何已安装软件包，也不删除 DNF 仓库配置。",
        protected_en: "Does not remove installed packages or DNF repo configuration.",
        kind: RuleKind::Command,
    },
    RuleSpec {
        id: "sys-pacman-cache",
        category: CleanupCategory::SystemPackages,
        risk: CleanupRisk::Safe,
        requires_root: true,
        default_selected: true,
        title_zh: "Pacman 软件包缓存",
        title_en: "Pacman Package Cache",
        desc_zh: "使用 paccache（保留最近 2 个版本）或 pacman -Sc 清理旧包缓存。",
        desc_en: "Prune old package archives using paccache -rk2 (or pacman -Sc fallback).",
        protected_zh: "保留当前已安装及最近可回滚版本，不卸载任何软件包。",
        protected_en: "Keeps recent rollback versions when paccache is installed; never uninstalls apps.",
        kind: RuleKind::Command,
    },
    RuleSpec {
        id: "sys-flatpak-unused",
        category: CleanupCategory::SystemPackages,
        risk: CleanupRisk::Safe,
        requires_root: false,
        default_selected: true,
        title_zh: "未使用的 Flatpak 运行时",
        title_en: "Unused Flatpak Runtimes",
        desc_zh: "移除不再被任何 Flatpak 应用依赖的旧版运行时与扩展。",
        desc_en: "Remove orphaned Flatpak runtimes and extensions no longer needed by any app.",
        protected_zh: "不触碰已安装的 Flatpak 应用及其用户数据 (~/.var/app)。",
        protected_en: "Never touches installed Flatpak applications or ~/.var/app user data.",
        kind: RuleKind::Command,
    },
    RuleSpec {
        id: "sys-journal-logs",
        category: CleanupCategory::SystemPackages,
        risk: CleanupRisk::Safe,
        requires_root: true,
        default_selected: true,
        title_zh: "Systemd 历史日志",
        title_en: "Systemd Journal Logs",
        desc_zh: "清理 7 天以前的 systemd journal 归档日志以释放 /var/log/journal 空间。",
        desc_en: "Vacuum systemd journal logs older than 7 days in /var/log/journal.",
        protected_zh: "保留最近 7 天的活跃系统日志，不修改 journald 配置。",
        protected_en: "Preserves the last 7 days of active system logs and journald config.",
        kind: RuleKind::Command,
    },
    RuleSpec {
        id: "sys-coredumps",
        category: CleanupCategory::SystemPackages,
        risk: CleanupRisk::Moderate,
        requires_root: true,
        default_selected: false,
        title_zh: "系统崩溃转储文件",
        title_en: "Systemd Coredumps",
        desc_zh: "清理 /var/lib/systemd/coredump 中的崩溃转储归档文件。",
        desc_en: "Remove crash dump archives stored in /var/lib/systemd/coredump.",
        protected_zh: "不触碰系统服务、内核配置或用户主目录文件。",
        protected_en: "Never touches systemd units, kernel settings, or home directory files.",
        kind: RuleKind::Command,
    },
    // --- DevCaches (zero root, Moderate, default_selected: false) ---
    RuleSpec {
        id: "dev-cargo-cache",
        category: CleanupCategory::DevCaches,
        risk: CleanupRisk::Moderate,
        requires_root: false,
        default_selected: false,
        title_zh: "Cargo 依赖缓存",
        title_en: "Cargo Registry & Git Cache",
        desc_zh: "清理 ~/.cargo/registry/cache 与 ~/.cargo/git/checkouts 中的下载缓存。",
        desc_en: "Clear downloaded crate archives and git checkouts in ~/.cargo.",
        protected_zh: "不触碰 ~/.cargo/bin 工具链、config.toml 或本地项目源码。",
        protected_en: "Never touches ~/.cargo/bin binaries, config.toml, or project repositories.",
        kind: RuleKind::UserDirs,
    },
    RuleSpec {
        id: "dev-pip-uv-cache",
        category: CleanupCategory::DevCaches,
        risk: CleanupRisk::Moderate,
        requires_root: false,
        default_selected: false,
        title_zh: "Python (pip / uv) 缓存",
        title_en: "Python (pip / uv) Cache",
        desc_zh: "清理 ~/.cache/pip 与 ~/.cache/uv 中的 wheel 与源码包下载缓存。",
        desc_en: "Clear wheel and HTTP download caches in ~/.cache/pip and ~/.cache/uv.",
        protected_zh: "不触碰虚拟环境 (.venv)、已安装包或 Python 解释器。",
        protected_en: "Never touches virtualenvs (.venv), installed packages, or Python interpreters.",
        kind: RuleKind::UserDirs,
    },
    RuleSpec {
        id: "dev-node-cache",
        category: CleanupCategory::DevCaches,
        risk: CleanupRisk::Moderate,
        requires_root: false,
        default_selected: false,
        title_zh: "Node.js 包管理器缓存",
        title_en: "Node.js Package Caches",
        desc_zh: "清理 npm (~/.npm/_cacache)、Yarn 与 pnpm 本地包缓存。",
        desc_en: "Clear npm (_cacache), Yarn cache, and pnpm content-addressable store.",
        protected_zh: "不触碰全局 CLI 工具、.npmrc 凭据或项目 node_modules。",
        protected_en: "Never touches global CLIs, .npmrc credentials, or project node_modules.",
        kind: RuleKind::UserDirs,
    },
    RuleSpec {
        id: "dev-go-cache",
        category: CleanupCategory::DevCaches,
        risk: CleanupRisk::Moderate,
        requires_root: false,
        default_selected: false,
        title_zh: "Go 编译缓存",
        title_en: "Go Build Cache",
        desc_zh: "清理 ~/.cache/go-build 中的 Go 增量编译缓存。",
        desc_en: "Clear Go incremental compilation artifacts in ~/.cache/go-build.",
        protected_zh: "不触碰 GOPATH/bin、go.mod 或任何 Go 项目源码。",
        protected_en: "Never touches GOPATH/bin, go.mod, or Go project source code.",
        kind: RuleKind::UserDirs,
    },
    RuleSpec {
        id: "dev-docker-builder",
        category: CleanupCategory::DevCaches,
        risk: CleanupRisk::Moderate,
        requires_root: false,
        default_selected: false,
        title_zh: "Docker 构建缓存",
        title_en: "Docker Build Cache",
        desc_zh: "执行 docker builder prune -f 清理未使用的 BuildKit 层缓存。",
        desc_en: "Run docker builder prune -f to reclaim unused BuildKit build cache.",
        protected_zh: "不删除运行中的容器、数据卷 (Volumes) 或已标记镜像。",
        protected_en: "Never removes running containers, volumes, or tagged images.",
        kind: RuleKind::Command,
    },
    RuleSpec {
        id: "dev-docker-dangling",
        category: CleanupCategory::DevCaches,
        risk: CleanupRisk::Safe,
        requires_root: false,
        default_selected: false,
        title_zh: "Docker 悬空镜像",
        title_en: "Docker Dangling Images",
        desc_zh: "执行 docker image prune -f 回收未标记的悬空 (<none>) 镜像层。",
        desc_en: "Run docker image prune -f to reclaim untagged dangling (<none>) image layers.",
        protected_zh: "不删除任何已标记镜像、容器或数据卷 (Volumes)。",
        protected_en: "Never removes tagged images, containers, or data volumes.",
        kind: RuleKind::Command,
    },
    RuleSpec {
        id: "dev-podman-prune",
        category: CleanupCategory::DevCaches,
        risk: CleanupRisk::Safe,
        requires_root: false,
        default_selected: false,
        title_zh: "Podman 悬空镜像",
        title_en: "Podman Dangling Images",
        desc_zh: "执行 podman image prune -f 清理无根容器未标记的悬空镜像层。",
        desc_en: "Run podman image prune -f to reclaim untagged rootless container image layers.",
        protected_zh: "不删除 Distrobox、运行中容器、已标记镜像或数据卷。",
        protected_en: "Never removes Distrobox environments, running containers, tagged images, or volumes.",
        kind: RuleKind::Command,
    },
];

/// Hard system deny-list roots that must never be deleted or cleared.
const HARD_DENY_PATHS: &[&str] = &[
    "/", "/bin", "/sbin", "/usr", "/etc", "/boot", "/lib", "/lib64", "/dev", "/proc", "/sys",
    "/root",
];

/// Validates that `path` is strictly safe to delete/clear under Mole-style guardrails.
///
/// Rejects:
/// - Empty paths, relative paths, control characters (`\n`, `\r`, `\t`, `\0`, etc.), or `..`.
/// - Any path matching the hard system deny list or sensitive user roots (`home`, `.ssh`, `.gnupg`, `.config`).
/// - Any path not inside an explicitly allow-listed cache subtree.
pub fn validate_safe_delete_path(path: &Path, home: &Path) -> Result<(), String> {
    let raw = path.as_os_str().to_string_lossy();
    if raw.is_empty() {
        return Err("Refused empty path".to_string());
    }
    if raw
        .chars()
        .any(|c| c == '\n' || c == '\r' || c == '\t' || c == '\0' || c.is_control())
    {
        return Err(format!(
            "Refused path containing control characters: {raw:?}"
        ));
    }
    if !path.is_absolute() {
        return Err(format!("Refused non-absolute path: {}", path.display()));
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(format!(
                "Refused path with parent traversal (..): {}",
                path.display()
            ));
        }
    }

    // Hard system deny list: exact match or inside critical OS trees (except explicitly
    // allow-listed /var/* subtrees checked below).
    for denied in HARD_DENY_PATHS {
        let denied_path = Path::new(denied);
        if path == denied_path {
            return Err(format!("Refused protected system path: {}", path.display()));
        }
        if *denied != "/" && path.starts_with(denied_path) {
            return Err(format!(
                "Refused path inside protected system directory {denied}: {}",
                path.display()
            ));
        }
    }

    // Hard user deny list
    if path == home {
        return Err("Refused user home directory itself".to_string());
    }
    let home_ssh = home.join(".ssh");
    let home_gnupg = home.join(".gnupg");
    let home_config = home.join(".config");
    if path == home_ssh || path.starts_with(&home_ssh) {
        return Err(format!("Refused protected SSH path: {}", path.display()));
    }
    if path == home_gnupg || path.starts_with(&home_gnupg) {
        return Err(format!("Refused protected GnuPG path: {}", path.display()));
    }
    if path == home_config {
        return Err("Refused user .config root directory".to_string());
    }

    // Hard Allow Subtrees
    if is_in_allowed_subtree(path, home) {
        return Ok(());
    }

    Err(format!(
        "Refused path outside approved cache allow-list: {}",
        path.display()
    ))
}

fn is_in_allowed_subtree(path: &Path, home: &Path) -> bool {
    let fixed_user_subtrees: &[&str] = &[
        ".local/share/Trash/files",
        ".local/share/Trash/info",
        ".cache/thumbnails",
        ".cache/google-chrome/Default/Cache",
        ".cache/google-chrome/Default/Code Cache",
        ".cache/google-chrome/Default/GPUCache",
        ".cache/chromium/Default/Cache",
        ".cache/chromium/Default/Code Cache",
        ".cache/chromium/Default/GPUCache",
        ".cache/microsoft-edge/Default/Cache",
        ".cache/microsoft-edge/Default/Code Cache",
        ".cache/microsoft-edge/Default/GPUCache",
        ".cache/BraveSoftware/Brave-Browser/Default/Cache",
        ".cache/BraveSoftware/Brave-Browser/Default/Code Cache",
        ".cache/BraveSoftware/Brave-Browser/Default/GPUCache",
        ".cache/coolview",
        ".cargo/registry/cache",
        ".cargo/git/checkouts",
        ".cache/pip",
        ".cache/uv",
        ".npm/_cacache",
        ".cache/yarn",
        ".local/share/pnpm/store",
        ".cache/go-build",
    ];

    for rel in fixed_user_subtrees {
        let allowed = home.join(rel);
        if path == allowed || path.starts_with(&allowed) {
            return true;
        }
    }

    // Firefox profile cache: ~/.cache/mozilla/firefox/<profile>/cache2
    let firefox_root = home.join(".cache/mozilla/firefox");
    if let Ok(rel) = path.strip_prefix(&firefox_root) {
        let mut comps = rel.components();
        if let (Some(Component::Normal(profile)), Some(Component::Normal(cache_dir))) =
            (comps.next(), comps.next())
        {
            let profile_s = profile.to_string_lossy();
            if profile_s.contains(".default") && cache_dir == "cache2" {
                return true;
            }
        }
    }

    // System cache subtrees: strictly inside /var/cache/* (never /var/cache itself)
    let var_cache = Path::new("/var/cache");
    if let Ok(rel) = path.strip_prefix(var_cache)
        && rel.components().next().is_some()
    {
        return true;
    }

    // Systemd coredump subtree
    let coredump = Path::new("/var/lib/systemd/coredump");
    path == coredump || path.starts_with(coredump)
}

/// Safely clears all entries inside `dir` without deleting `dir` itself.
///
/// - Validates `dir` with `validate_safe_delete_path`.
/// - Refuses to traverse if `dir` itself is a symlink.
/// - For child entries, inspects `fs::symlink_metadata`: symlinks are unlinked directly
///   without following them into external targets.
/// - Returns `(freed_bytes, deleted_count)`.
pub fn safe_clear_dir_contents(dir: &Path, home: &Path) -> Result<(u64, usize), String> {
    validate_safe_delete_path(dir, home)?;

    let root_meta = match fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(err) => {
            return Err(format!(
                "Failed to inspect directory {}: {err}",
                dir.display()
            ));
        }
    };

    if root_meta.file_type().is_symlink() {
        return Err(format!(
            "Refused to traverse symlinked cache directory: {}",
            dir.display()
        ));
    }
    if !root_meta.is_dir() {
        return Err(format!("Expected directory, got file: {}", dir.display()));
    }

    let read_dir = fs::read_dir(dir)
        .map_err(|err| format!("Failed to read directory {}: {err}", dir.display()))?;

    let mut freed_bytes = 0u64;
    let mut deleted_count = 0usize;
    let mut skipped_errors = 0usize;

    for entry_res in read_dir {
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => {
                skipped_errors += 1;
                continue;
            }
        };
        let child_path = entry.path();
        match safe_remove_entry(&child_path, home) {
            Ok((bytes, count)) => {
                freed_bytes = freed_bytes.saturating_add(bytes);
                deleted_count = deleted_count.saturating_add(count);
            }
            Err(_) => {
                // Skip locked/busy files (e.g. active browser cache lockfile) so the rest
                // of the cache directory still gets reclaimed cleanly.
                skipped_errors += 1;
            }
        }
    }

    if deleted_count == 0 && skipped_errors > 0 {
        return Err(format!(
            "Could not clear {skipped_errors} busy or protected item(s) in {}",
            dir.display()
        ));
    }

    Ok((freed_bytes, deleted_count))
}

fn safe_remove_entry(path: &Path, home: &Path) -> Result<(u64, usize), String> {
    validate_safe_delete_path(path, home)?;

    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(err) => return Err(format!("Failed to stat {}: {err}", path.display())),
    };

    let ft = meta.file_type();
    if ft.is_symlink() {
        // Unlink ONLY the symlink; never follow into the target.
        fs::remove_file(path)
            .map_err(|err| format!("Failed to unlink symlink {}: {err}", path.display()))?;
        return Ok((0, 1));
    }

    if ft.is_file() {
        let len = meta.len();
        fs::remove_file(path)
            .map_err(|err| format!("Failed to remove file {}: {err}", path.display()))?;
        return Ok((len, 1));
    }

    if ft.is_dir() {
        let mut freed = 0u64;
        let mut count = 0usize;
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                let (b, c) = safe_remove_entry(&entry.path(), home)?;
                freed = freed.saturating_add(b);
                count = count.saturating_add(c);
            }
        }
        fs::remove_dir(path)
            .map_err(|err| format!("Failed to remove directory {}: {err}", path.display()))?;
        return Ok((freed, count.saturating_add(1)));
    }

    Ok((0, 0))
}

// ---------------------------------------------------------------------------
// Persistent Whitelist (~/.config/coolview/cleaner_whitelist.txt)
// ---------------------------------------------------------------------------

/// Default path to the cleaner whitelist file (`~/.config/coolview/cleaner_whitelist.txt`).
pub fn whitelist_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".config/coolview/cleaner_whitelist.txt"))
}

/// Load whitelisted rule IDs from `~/.config/coolview/cleaner_whitelist.txt`.
pub fn load_whitelist() -> HashSet<String> {
    whitelist_path()
        .map(|p| load_whitelist_from(&p))
        .unwrap_or_default()
}

/// Load whitelisted rule IDs from a specific path (useful for tests).
pub fn load_whitelist_from(path: &Path) -> HashSet<String> {
    let Ok(content) = fs::read_to_string(path) else {
        return HashSet::new();
    };
    content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(ToOwned::to_owned)
        .collect()
}

/// Save whitelisted rule IDs to `~/.config/coolview/cleaner_whitelist.txt`.
pub fn save_whitelist(entries: &HashSet<String>) -> std::io::Result<()> {
    let Some(path) = whitelist_path() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "Unable to resolve home directory for whitelist",
        ));
    };
    save_whitelist_to(&path, entries)
}

/// Save whitelisted rule IDs to a specific path (useful for tests).
pub fn save_whitelist_to(path: &Path, entries: &HashSet<String>) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut sorted: Vec<&str> = entries.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    let mut out = String::from("# Coolview Safe Cleaner whitelist (one rule ID per line)\n");
    for id in sorted {
        out.push_str(id);
        out.push('\n');
    }
    fs::write(path, out)
}

/// Toggle `id` in `~/.config/coolview/cleaner_whitelist.txt`.
/// Returns `Ok(true)` if `id` is now whitelisted, `Ok(false)` if removed.
pub fn toggle_whitelist_entry(id: &str) -> std::io::Result<bool> {
    let Some(path) = whitelist_path() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "Unable to resolve home directory for whitelist",
        ));
    };
    toggle_whitelist_entry_at(&path, id)
}

/// Toggle `id` in a whitelist file at `path` (useful for tests).
pub fn toggle_whitelist_entry_at(path: &Path, id: &str) -> std::io::Result<bool> {
    let mut entries = load_whitelist_from(path);
    let now_whitelisted = if entries.contains(id) {
        entries.remove(id);
        false
    } else {
        entries.insert(id.to_string());
        true
    };
    save_whitelist_to(path, &entries)?;
    Ok(now_whitelisted)
}

// ---------------------------------------------------------------------------
// Audit Log (~/.local/share/coolview/cleaner_audit.log)
// ---------------------------------------------------------------------------

/// Default path to the cleaner audit log (`~/.local/share/coolview/cleaner_audit.log`).
pub fn audit_log_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".local/share/coolview/cleaner_audit.log"))
}

fn append_audit_log(results: &[CleanupRunItemResult], total_freed: u64) -> Option<PathBuf> {
    let path = audit_log_path()?;
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()?;
    let summary_parts: Vec<String> = results
        .iter()
        .map(|r| {
            format!(
                "{}:{}({}B)",
                r.id,
                if r.ok { "ok" } else { "err" },
                r.freed_bytes
            )
        })
        .collect();
    let _ = writeln!(
        file,
        "[epoch={ts}] total_freed={total_freed}B rules=[{}]",
        summary_parts.join(", ")
    );
    Some(path)
}

// ---------------------------------------------------------------------------
// Host & Rule Introspection
// ---------------------------------------------------------------------------

fn binary_exists(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| {
        let candidate = dir.join(bin);
        candidate.is_file()
    })
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir())
}

fn measure_dir_no_follow(dir: &Path) -> (u64, usize) {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return (0, 0);
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return (0, 0);
    }
    let mut total_bytes = 0u64;
    let mut total_items = 0usize;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(curr) = stack.pop() {
        let Ok(entries) = fs::read_dir(&curr) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let Ok(m) = fs::symlink_metadata(&p) else {
                continue;
            };
            let ft = m.file_type();
            if ft.is_symlink() {
                total_items = total_items.saturating_add(1);
            } else if ft.is_file() {
                total_bytes = total_bytes.saturating_add(m.len());
                total_items = total_items.saturating_add(1);
            } else if ft.is_dir() {
                stack.push(p);
            }
        }
    }
    (total_bytes, total_items)
}

fn resolve_user_dirs(rule_id: &str, home: &Path) -> Vec<PathBuf> {
    match rule_id {
        "user-trash" => vec![
            home.join(".local/share/Trash/files"),
            home.join(".local/share/Trash/info"),
        ],
        "user-thumbnails" => vec![home.join(".cache/thumbnails")],
        "user-browser-cache" => {
            let mut dirs = vec![
                home.join(".cache/google-chrome/Default/Cache"),
                home.join(".cache/google-chrome/Default/Code Cache"),
                home.join(".cache/google-chrome/Default/GPUCache"),
                home.join(".cache/chromium/Default/Cache"),
                home.join(".cache/chromium/Default/Code Cache"),
                home.join(".cache/chromium/Default/GPUCache"),
                home.join(".cache/microsoft-edge/Default/Cache"),
                home.join(".cache/microsoft-edge/Default/Code Cache"),
                home.join(".cache/microsoft-edge/Default/GPUCache"),
                home.join(".cache/BraveSoftware/Brave-Browser/Default/Cache"),
                home.join(".cache/BraveSoftware/Brave-Browser/Default/Code Cache"),
                home.join(".cache/BraveSoftware/Brave-Browser/Default/GPUCache"),
            ];
            let ff_root = home.join(".cache/mozilla/firefox");
            if is_real_dir(&ff_root)
                && let Ok(entries) = fs::read_dir(&ff_root)
            {
                for entry in entries.flatten() {
                    let profile_path = entry.path();
                    if !is_real_dir(&profile_path) {
                        continue;
                    }
                    let name = entry.file_name();
                    if name.to_string_lossy().contains(".default") {
                        let cache2 = profile_path.join("cache2");
                        if is_real_dir(&cache2) {
                            dirs.push(cache2);
                        }
                    }
                }
            }
            dirs
        }
        "user-coolview-cache" => vec![home.join(".cache/coolview")],
        "dev-cargo-cache" => vec![
            home.join(".cargo/registry/cache"),
            home.join(".cargo/git/checkouts"),
        ],
        "dev-pip-uv-cache" => vec![home.join(".cache/pip"), home.join(".cache/uv")],
        "dev-node-cache" => vec![
            home.join(".npm/_cacache"),
            home.join(".cache/yarn"),
            home.join(".local/share/pnpm/store"),
        ],
        "dev-go-cache" => vec![home.join(".cache/go-build")],
        _ => Vec::new(),
    }
}

struct CommandPlan {
    program: &'static str,
    args: Vec<&'static str>,
    preview: String,
    measure_dir: Option<PathBuf>,
    available: bool,
}

fn resolve_command_plan(rule_id: &str) -> CommandPlan {
    match rule_id {
        "sys-apt-cache" => {
            let available = binary_exists("apt-get");
            CommandPlan {
                program: "pkexec",
                args: vec!["apt-get", "clean"],
                preview: "pkexec apt-get clean (/var/cache/apt/archives)".to_string(),
                measure_dir: Some(PathBuf::from("/var/cache/apt/archives")),
                available,
            }
        }
        "sys-dnf-cache" => {
            let available = binary_exists("dnf");
            CommandPlan {
                program: "pkexec",
                args: vec!["dnf", "clean", "packages"],
                preview: "pkexec dnf clean packages (/var/cache/dnf)".to_string(),
                measure_dir: Some(PathBuf::from("/var/cache/dnf")),
                available,
            }
        }
        "sys-pacman-cache" => {
            let available = binary_exists("pacman");
            if binary_exists("paccache") {
                CommandPlan {
                    program: "pkexec",
                    args: vec!["paccache", "-rk2"],
                    preview: "pkexec paccache -rk2 (/var/cache/pacman/pkg)".to_string(),
                    measure_dir: Some(PathBuf::from("/var/cache/pacman/pkg")),
                    available,
                }
            } else {
                CommandPlan {
                    program: "pkexec",
                    args: vec!["pacman", "-Sc", "--noconfirm"],
                    preview: "pkexec pacman -Sc --noconfirm (/var/cache/pacman/pkg)".to_string(),
                    measure_dir: Some(PathBuf::from("/var/cache/pacman/pkg")),
                    available,
                }
            }
        }
        "sys-flatpak-unused" => {
            let available = binary_exists("flatpak");
            CommandPlan {
                program: "flatpak",
                args: vec!["uninstall", "--unused", "-y"],
                preview: "flatpak uninstall --unused -y".to_string(),
                measure_dir: None,
                available,
            }
        }
        "sys-journal-logs" => {
            let available = binary_exists("journalctl");
            CommandPlan {
                program: "pkexec",
                args: vec!["journalctl", "--vacuum-time=7d"],
                preview: "pkexec journalctl --vacuum-time=7d (/var/log/journal)".to_string(),
                measure_dir: Some(PathBuf::from("/var/log/journal")),
                available,
            }
        }
        "sys-coredumps" => {
            let dir = PathBuf::from("/var/lib/systemd/coredump");
            let available = is_real_dir(&dir) && binary_exists("pkexec");
            CommandPlan {
                program: "pkexec",
                args: vec![
                    "find",
                    "/var/lib/systemd/coredump",
                    "-mindepth",
                    "1",
                    "-maxdepth",
                    "1",
                    "-type",
                    "f",
                    "-delete",
                ],
                preview:
                    "pkexec find /var/lib/systemd/coredump -mindepth 1 -maxdepth 1 -type f -delete"
                        .to_string(),
                measure_dir: Some(dir),
                available,
            }
        }
        "dev-docker-builder" => {
            let available = binary_exists("docker");
            CommandPlan {
                program: "docker",
                args: vec!["builder", "prune", "-f"],
                preview: "docker builder prune -f".to_string(),
                measure_dir: None,
                available,
            }
        }
        "dev-docker-dangling" => {
            let available = binary_exists("docker");
            CommandPlan {
                program: "docker",
                args: vec!["image", "prune", "-f"],
                preview: "docker image prune -f".to_string(),
                measure_dir: None,
                available,
            }
        }
        "dev-podman-prune" => {
            let available = binary_exists("podman");
            CommandPlan {
                program: "podman",
                args: vec!["image", "prune", "-f"],
                preview: "podman image prune -f".to_string(),
                measure_dir: None,
                available,
            }
        }
        _ => CommandPlan {
            program: "",
            args: Vec::new(),
            preview: String::new(),
            measure_dir: None,
            available: false,
        },
    }
}

/// Scan all curated cleanup rules against the live host filesystem and installed tools.
pub fn scan_all_rules() -> Vec<CleanupRuleScan> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/nonexistent"));
    let whitelist = load_whitelist();

    RULES
        .iter()
        .map(|spec| {
            let whitelisted = whitelist.contains(spec.id);
            match spec.kind {
                RuleKind::UserDirs => {
                    let dirs = resolve_user_dirs(spec.id, &home);
                    let mut size_bytes = 0u64;
                    let mut item_count = 0usize;
                    let mut preview_targets = Vec::new();
                    let mut any_exists = false;

                    for dir in dirs {
                        if is_real_dir(&dir) {
                            any_exists = true;
                            let (sz, cnt) = measure_dir_no_follow(&dir);
                            size_bytes = size_bytes.saturating_add(sz);
                            item_count = item_count.saturating_add(cnt);
                            preview_targets.push(dir.display().to_string());
                        }
                    }

                    CleanupRuleScan {
                        id: spec.id,
                        category: spec.category,
                        risk: spec.risk,
                        requires_root: spec.requires_root,
                        default_selected: spec.default_selected,
                        title_zh: spec.title_zh,
                        title_en: spec.title_en,
                        desc_zh: spec.desc_zh,
                        desc_en: spec.desc_en,
                        protected_zh: spec.protected_zh,
                        protected_en: spec.protected_en,
                        available: any_exists,
                        whitelisted,
                        size_bytes,
                        item_count,
                        preview_targets,
                    }
                }
                RuleKind::Command => {
                    let plan = resolve_command_plan(spec.id);
                    let (size_bytes, item_count) = plan
                        .measure_dir
                        .as_deref()
                        .map(measure_dir_no_follow)
                        .unwrap_or((0, 0));
                    let preview_targets = if plan.preview.is_empty() {
                        Vec::new()
                    } else {
                        vec![plan.preview]
                    };

                    CleanupRuleScan {
                        id: spec.id,
                        category: spec.category,
                        risk: spec.risk,
                        requires_root: spec.requires_root,
                        default_selected: spec.default_selected,
                        title_zh: spec.title_zh,
                        title_en: spec.title_en,
                        desc_zh: spec.desc_zh,
                        desc_en: spec.desc_en,
                        protected_zh: spec.protected_zh,
                        protected_en: spec.protected_en,
                        available: plan.available,
                        whitelisted,
                        size_bytes,
                        item_count,
                        preview_targets,
                    }
                }
            }
        })
        .collect()
}

/// Execute cleanup for the selected rule IDs, respecting the persistent whitelist and
/// writing a timestamped record to the audit log.
pub fn run_cleanup_rules(rule_ids: &[String]) -> CleanupRunSummary {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/nonexistent"));
    let whitelist = load_whitelist();
    let requested: HashSet<&str> = rule_ids.iter().map(String::as_str).collect();

    let mut results = Vec::new();
    let mut total_freed_bytes = 0u64;

    for spec in RULES {
        if !requested.contains(spec.id) {
            continue;
        }
        if whitelist.contains(spec.id) {
            results.push(CleanupRunItemResult {
                id: spec.id,
                freed_bytes: 0,
                ok: true,
                message: "Skipped (whitelisted)".to_string(),
            });
            continue;
        }

        let item_result = match spec.kind {
            RuleKind::UserDirs => {
                let dirs = resolve_user_dirs(spec.id, &home);
                let mut rule_freed = 0u64;
                let mut rule_deleted = 0usize;
                let mut errors = Vec::new();

                for dir in dirs {
                    if !is_real_dir(&dir) {
                        continue;
                    }
                    match safe_clear_dir_contents(&dir, &home) {
                        Ok((freed, count)) => {
                            rule_freed = rule_freed.saturating_add(freed);
                            rule_deleted = rule_deleted.saturating_add(count);
                        }
                        Err(err) => errors.push(err),
                    }
                }

                if errors.is_empty() {
                    CleanupRunItemResult {
                        id: spec.id,
                        freed_bytes: rule_freed,
                        ok: true,
                        message: format!("Removed {rule_deleted} item(s)"),
                    }
                } else {
                    CleanupRunItemResult {
                        id: spec.id,
                        freed_bytes: rule_freed,
                        ok: false,
                        message: errors.join("; "),
                    }
                }
            }
            RuleKind::Command => {
                let plan = resolve_command_plan(spec.id);
                if !plan.available {
                    CleanupRunItemResult {
                        id: spec.id,
                        freed_bytes: 0,
                        ok: false,
                        message: "Tool or target not available on this host".to_string(),
                    }
                } else {
                    let before_bytes = plan
                        .measure_dir
                        .as_deref()
                        .map(|d| measure_dir_no_follow(d).0)
                        .unwrap_or(0);

                    match Command::new(plan.program).args(&plan.args).output() {
                        Ok(output) if output.status.success() => {
                            let after_bytes = plan
                                .measure_dir
                                .as_deref()
                                .map(|d| measure_dir_no_follow(d).0)
                                .unwrap_or(0);
                            let freed = before_bytes.saturating_sub(after_bytes);
                            CleanupRunItemResult {
                                id: spec.id,
                                freed_bytes: freed,
                                ok: true,
                                message: format!("Executed: {}", plan.preview),
                            }
                        }
                        Ok(output) => {
                            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
                            let detail = if !stderr.is_empty() { stderr } else { stdout };
                            CleanupRunItemResult {
                                id: spec.id,
                                freed_bytes: 0,
                                ok: false,
                                message: if detail.is_empty() {
                                    format!("Command failed with status {}", output.status)
                                } else {
                                    detail
                                },
                            }
                        }
                        Err(err) => CleanupRunItemResult {
                            id: spec.id,
                            freed_bytes: 0,
                            ok: false,
                            message: format!("Failed to spawn {}: {err}", plan.program),
                        },
                    }
                }
            }
        };

        total_freed_bytes = total_freed_bytes.saturating_add(item_result.freed_bytes);
        results.push(item_result);
    }

    let audit_log_path = append_audit_log(&results, total_freed_bytes);

    CleanupRunSummary {
        total_freed_bytes,
        results,
        audit_log_path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "coolview-cleaner-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn path_guard_denies_dangerous_paths_and_allows_cache_subtrees() {
        let home = Path::new("/home/alice");

        // Empty, relative, control chars, traversal
        assert!(validate_safe_delete_path(Path::new(""), home).is_err());
        assert!(validate_safe_delete_path(Path::new(".cache/thumbnails"), home).is_err());
        assert!(
            validate_safe_delete_path(Path::new("/home/alice/.cache/thumbnails\nrm"), home)
                .is_err()
        );
        assert!(
            validate_safe_delete_path(Path::new("/home/alice/.cache/thumbnails\0x"), home).is_err()
        );
        assert!(
            validate_safe_delete_path(Path::new("/home/alice/.cache/thumbnails/../foo"), home)
                .is_err()
        );

        // Hard system deny list
        for denied in [
            "/",
            "/bin",
            "/sbin",
            "/usr",
            "/usr/local",
            "/etc",
            "/etc/passwd",
            "/boot",
            "/lib",
            "/lib64",
            "/dev",
            "/proc",
            "/sys",
            "/root",
            "/var/cache",
        ] {
            assert!(
                validate_safe_delete_path(Path::new(denied), home).is_err(),
                "expected deny for {denied}"
            );
        }

        // Sensitive user roots
        for denied in [
            "/home/alice",
            "/home/alice/.ssh",
            "/home/alice/.ssh/id_ed25519",
            "/home/alice/.gnupg",
            "/home/alice/.config",
            "/home/alice/.config/google-chrome/Default/Cookies",
            "/home/alice/Documents",
        ] {
            assert!(
                validate_safe_delete_path(Path::new(denied), home).is_err(),
                "expected deny for {denied}"
            );
        }

        // Allowed cache subtrees
        for allowed in [
            "/home/alice/.local/share/Trash/files",
            "/home/alice/.local/share/Trash/files/old.txt",
            "/home/alice/.local/share/Trash/info",
            "/home/alice/.cache/thumbnails",
            "/home/alice/.cache/google-chrome/Default/Cache",
            "/home/alice/.cache/mozilla/firefox/abcd1234.default-release/cache2",
            "/home/alice/.cache/coolview",
            "/home/alice/.cargo/registry/cache",
            "/home/alice/.cargo/git/checkouts",
            "/home/alice/.cache/pip",
            "/home/alice/.cache/uv",
            "/home/alice/.npm/_cacache",
            "/home/alice/.cache/yarn",
            "/home/alice/.local/share/pnpm/store",
            "/home/alice/.cache/go-build",
            "/var/cache/apt/archives",
            "/var/lib/systemd/coredump",
        ] {
            assert!(
                validate_safe_delete_path(Path::new(allowed), home).is_ok(),
                "expected allow for {allowed}"
            );
        }
    }

    #[test]
    fn safe_clear_dir_contents_does_not_follow_symlinks() {
        let fake_home = unique_temp_dir("symlink");
        let cache_dir = fake_home.join(".cache/thumbnails");
        let external_dir = fake_home.join("Documents/important");
        fs::create_dir_all(&cache_dir).unwrap();
        fs::create_dir_all(&external_dir).unwrap();

        let external_file = external_dir.join("precious.txt");
        fs::write(&external_file, b"do not delete me").unwrap();

        let cache_file = cache_dir.join("thumb1.png");
        fs::write(&cache_file, b"0123456789").unwrap();

        let nested = cache_dir.join("normal");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("thumb2.png"), b"abcde").unwrap();

        // Symlink inside cache pointing to external directory
        let evil_link = cache_dir.join("escape_link");
        symlink(&external_dir, &evil_link).unwrap();

        let (freed, count) = safe_clear_dir_contents(&cache_dir, &fake_home).unwrap();
        assert_eq!(freed, 15);
        assert!(count >= 4);
        // Cache dir itself still exists and is empty
        assert!(cache_dir.is_dir());
        assert_eq!(fs::read_dir(&cache_dir).unwrap().count(), 0);
        // External target and file remain completely untouched!
        assert!(external_file.exists());
        assert_eq!(fs::read(&external_file).unwrap(), b"do not delete me");

        let _ = fs::remove_dir_all(&fake_home);
    }

    #[test]
    fn whitelist_persistence_and_toggle_roundtrip() {
        let dir = unique_temp_dir("whitelist");
        let wl = dir.join("cleaner_whitelist.txt");

        assert!(load_whitelist_from(&wl).is_empty());

        let added = toggle_whitelist_entry_at(&wl, "dev-cargo-cache").unwrap();
        assert!(added);
        assert!(load_whitelist_from(&wl).contains("dev-cargo-cache"));

        let added2 = toggle_whitelist_entry_at(&wl, "user-trash").unwrap();
        assert!(added2);
        let loaded = load_whitelist_from(&wl);
        assert_eq!(loaded.len(), 2);
        assert!(loaded.contains("user-trash"));

        let removed = toggle_whitelist_entry_at(&wl, "dev-cargo-cache").unwrap();
        assert!(!removed);
        let loaded = load_whitelist_from(&wl);
        assert_eq!(loaded.len(), 1);
        assert!(!loaded.contains("dev-cargo-cache"));
        assert!(loaded.contains("user-trash"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn curated_rules_have_unique_ids_and_non_empty_metadata() {
        let mut seen = HashSet::new();
        assert_eq!(RULES.len(), 17);
        for rule in RULES {
            assert!(seen.insert(rule.id), "duplicate rule id: {}", rule.id);
            assert!(!rule.title_zh.is_empty());
            assert!(!rule.title_en.is_empty());
            assert!(!rule.desc_zh.is_empty());
            assert!(!rule.desc_en.is_empty());
            assert!(!rule.protected_zh.is_empty());
            assert!(!rule.protected_en.is_empty());
        }
    }
}
