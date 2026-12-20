//! Streaming cross-distro application installer, cancellation handle,
//! and Coolview-managed AppImage host (`~/.local/share/coolview/`).

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::distro::{augmented_user_path, binary_in_path, host_command};
use crate::model::{
    HostCapabilities, InstallMethod, ManagedAppRecord, MarketApp, MarketCategory, MarketTask,
    PkgManager, TaskPhase,
};
use crate::providers::resolve_github_latest_release;

const FLATHUB_REPO_URL: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";
const DEVTOOLS_ENV_CONTENT: &str =
    "PATH=$HOME/.local/bin:$HOME/.cargo/bin:$HOME/.bun/bin:$HOME/.local/share/flutter/bin:$PATH\n";
const MAX_TASK_HISTORY: usize = 50;
const MAX_TASK_LOG_LINES: usize = 150;
const INTERRUPTED_TASK_LOG_NOTE: &str = "⏹ Interrupted when application closed";

// ---------------------------------------------------------------------------
// Cooperative cancellation handle
// ---------------------------------------------------------------------------

/// Thread-safe cooperative cancellation token for streaming install tasks.
#[derive(Clone, Default, Debug)]
pub struct CancelHandle(Arc<AtomicBool>);

impl CancelHandle {
    pub fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Best-effort RAII sleep inhibitor for long-running Linux package operations.
/// Uses `systemd-inhibit` on Linux when available and releases automatically on drop.
pub struct SleepInhibitGuard {
    #[cfg(target_os = "linux")]
    child: Option<std::process::Child>,
}

impl SleepInhibitGuard {
    pub fn acquire(reason: &str) -> Self {
        #[cfg(target_os = "linux")]
        {
            let child = Command::new("systemd-inhibit")
                .args([
                    "--what=idle:sleep",
                    "--who=Coolview",
                    &format!("--why={reason}"),
                    "--mode=block",
                    "sleep",
                    "infinity",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok();
            Self { child }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = reason;
            Self {}
        }
    }
}

impl Drop for SleepInhibitGuard {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

// ---------------------------------------------------------------------------
// Managed AppImage directory & manifest persistence
// ---------------------------------------------------------------------------

pub(crate) fn local_share_dir() -> PathBuf {
    dirs::data_local_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".local").join("share")))
        .unwrap_or_else(|| PathBuf::from("/tmp/coolview-local-share"))
}

/// Standard user directory storing local AppImage binaries (`~/Applications`).
pub fn managed_apps_dir() -> PathBuf {
    dirs::home_dir()
        .map(|h| h.join("Applications"))
        .unwrap_or_else(|| local_share_dir().join("Applications"))
}

/// JSON manifest tracking Coolview-managed AppImages (`~/.local/share/coolview/managed_apps.json`).
pub fn managed_manifest_path() -> PathBuf {
    local_share_dir().join("coolview").join("managed_apps.json")
}

/// Loads all persisted managed AppImage records from `managed_apps.json`.
pub fn load_managed_apps() -> Vec<ManagedAppRecord> {
    let path = managed_manifest_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<ManagedAppRecord>>(&raw).unwrap_or_default()
}

/// Lists Coolview-managed AppImage installations, newest first.
pub fn list_managed_apps() -> Vec<ManagedAppRecord> {
    let mut records = load_managed_apps();
    records.sort_by_key(|a| std::cmp::Reverse(a.installed_at_unix));
    records
}

pub(crate) fn save_managed_apps(records: &[ManagedAppRecord]) -> Result<(), String> {
    let path = managed_manifest_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(records)
        .map_err(|e| format!("Failed to serialize managed_apps.json: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

pub(crate) fn upsert_managed_app(record: ManagedAppRecord) -> Result<(), String> {
    let mut records = load_managed_apps();
    records.retain(|r| r.app_id != record.app_id);
    records.push(record);
    save_managed_apps(&records)
}

// ---------------------------------------------------------------------------
// ANSI escape stripping & persistent task history
// ---------------------------------------------------------------------------

/// Strips ANSI CSI (`\x1b[...<letter>`) and OSC (`\x1b]...\x07` or `\x1b\\`)
/// escape sequences from subprocess output.
pub fn strip_ansi_codes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                // CSI sequence: ESC [ ... <final byte 0x40..=0x7E>
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC sequence: ESC ] ... (BEL \x07 or ST ESC \)
                Some(']') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                // Character-set designator sequences (e.g. ESC ( B)
                Some('(' | ')') => {
                    chars.next();
                    let _ = chars.next();
                }
                _ => {}
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// JSON file storing persistent market/env task history (`~/.local/share/coolview/task_history.json`).
pub fn task_history_path() -> PathBuf {
    local_share_dir().join("coolview").join("task_history.json")
}

/// Loads persisted task history from `~/.local/share/coolview/task_history.json`.
/// Any stale [`TaskPhase::Running`] entry left behind by a previous session is
/// transitioned to [`TaskPhase::Cancelled`] with an interruption log note.
pub fn load_task_history() -> Vec<MarketTask> {
    load_task_history_from(&task_history_path())
}

fn load_task_history_from(path: &Path) -> Vec<MarketTask> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut tasks = serde_json::from_str::<Vec<MarketTask>>(&raw).unwrap_or_default();
    let now = unix_timestamp_secs();
    for task in &mut tasks {
        if task.phase == TaskPhase::Running {
            task.phase = TaskPhase::Cancelled;
            if task.finished_at_unix.is_none() {
                task.finished_at_unix = Some(now);
            }
            task.log_lines.push(INTERRUPTED_TASK_LOG_NOTE.to_string());
        }
    }
    tasks
}

/// Persists task history to `~/.local/share/coolview/task_history.json`,
/// capping the stored history to at most 50 tasks and 150 log lines per task.
pub fn save_task_history(tasks: &[MarketTask]) {
    save_task_history_to(&task_history_path(), tasks);
}

fn save_task_history_to(path: &Path, tasks: &[MarketTask]) {
    let capped_slice = if tasks.len() > MAX_TASK_HISTORY {
        let ascending = tasks
            .first()
            .zip(tasks.last())
            .is_some_and(|(first, last)| first.task_id < last.task_id);
        if ascending {
            &tasks[tasks.len() - MAX_TASK_HISTORY..]
        } else {
            &tasks[..MAX_TASK_HISTORY]
        }
    } else {
        tasks
    };

    let capped: Vec<MarketTask> = capped_slice
        .iter()
        .cloned()
        .map(|mut task| {
            if task.log_lines.len() > MAX_TASK_LOG_LINES {
                let drain_end = task.log_lines.len() - MAX_TASK_LOG_LINES;
                task.log_lines.drain(..drain_end);
            }
            task
        })
        .collect();

    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&capped) {
        let _ = fs::write(path, json);
    }
}

/// Clears all completed/failed/cancelled tasks from `tasks`, retaining only
/// [`TaskPhase::Running`] tasks, and persists the updated history.
pub fn clear_completed_task_history(tasks: &mut Vec<MarketTask>) {
    tasks.retain(|t| t.phase == TaskPhase::Running);
    save_task_history(tasks);
}

// ---------------------------------------------------------------------------
// Command preview for UI confirmation
// ---------------------------------------------------------------------------

/// Returns a human-readable shell command preview for UI confirmation dialogs.
pub fn preview_install_command(
    _app: &MarketApp,
    method: &InstallMethod,
    caps: &HostCapabilities,
) -> String {
    match method {
        InstallMethod::SystemPackage { manager, package } => match manager {
            PkgManager::Apt => {
                format!("pkexec env DEBIAN_FRONTEND=noninteractive apt-get install -y {package}")
            }
            PkgManager::Dnf => format!("pkexec dnf install -y {package}"),
            PkgManager::Pacman => format!("pkexec pacman -S --noconfirm {package}"),
            PkgManager::Zypper => format!("pkexec zypper --non-interactive install {package}"),
            PkgManager::Unknown => {
                format!("# Unsupported package manager for system package '{package}'")
            }
        },
        InstallMethod::Flathub { app_id } => {
            format!("flatpak install -y --user flathub {app_id}")
        }
        InstallMethod::GitHubRelease {
            owner,
            repo,
            preferred_format,
        } => {
            let fmt = preferred_format.as_deref().unwrap_or("AppImage");
            format!(
                "GitHub Release: {owner}/{repo} (latest {fmt} for {})",
                caps.arch.as_str()
            )
        }
        InstallMethod::OfficialUrl { format, url, .. } => {
            format!("curl -fL \"{url}\" -> install ({format})")
        }
        InstallMethod::NpmCli { package, .. } => {
            format!("NPM_CONFIG_PREFIX=\"$HOME/.local\" npm install -g {package}")
        }
        InstallMethod::UvTool { package, .. } => {
            if caps.has_uv || !caps.has_pipx {
                format!("uv tool install {package}")
            } else {
                format!("pipx install {package}")
            }
        }
        InstallMethod::WebApp { url, .. } => {
            format!("Create standalone desktop WebApp launcher -> {url}")
        }
    }
}

// ---------------------------------------------------------------------------
// Subprocess streaming runner with cancellation
// ---------------------------------------------------------------------------

/// Reads raw byte chunks from a child stdout/stderr pipe, splitting on both
/// `\n` and `\r` (UTF-8 lossy) and stripping ANSI escape sequences.
/// Lines terminated by bare `\r` (not `\r\n`) are prefixed with `"\r"` so the
/// UI can update live progress bars in-place.
pub(crate) fn stream_reader_to_channel<R: Read>(mut reader: R, tx: mpsc::Sender<String>) {
    let mut buf = [0u8; 4096];
    let mut line_buf: Vec<u8> = Vec::with_capacity(256);
    let mut skip_next_lf = false;

    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };

        let chunk = &buf[..n];
        let mut i = 0;
        while i < chunk.len() {
            match chunk[i] {
                b'\r' => {
                    skip_next_lf = false;
                    if i + 1 < chunk.len() && chunk[i + 1] == b'\n' {
                        let cleaned = strip_ansi_codes(&String::from_utf8_lossy(&line_buf));
                        line_buf.clear();
                        if tx.send(cleaned).is_err() {
                            return;
                        }
                        i += 2;
                    } else {
                        if !line_buf.is_empty() {
                            let cleaned = strip_ansi_codes(&String::from_utf8_lossy(&line_buf));
                            line_buf.clear();
                            if !cleaned.trim().is_empty()
                                && tx.send(format!("\r{cleaned}")).is_err()
                            {
                                return;
                            }
                        }
                        if i + 1 == chunk.len() {
                            skip_next_lf = true;
                        }
                        i += 1;
                    }
                }
                b'\n' => {
                    if skip_next_lf && line_buf.is_empty() {
                        skip_next_lf = false;
                    } else {
                        skip_next_lf = false;
                        let cleaned = strip_ansi_codes(&String::from_utf8_lossy(&line_buf));
                        line_buf.clear();
                        if tx.send(cleaned).is_err() {
                            return;
                        }
                    }
                    i += 1;
                }
                b => {
                    skip_next_lf = false;
                    line_buf.push(b);
                    i += 1;
                }
            }
        }
    }

    if !line_buf.is_empty() {
        let cleaned = strip_ansi_codes(&String::from_utf8_lossy(&line_buf));
        let _ = tx.send(cleaned);
    }
}

pub(crate) fn is_pkexec_command(cmd: &Command) -> bool {
    let program = cmd.get_program().to_string_lossy();
    program == "pkexec" || program.ends_with("/pkexec")
}

pub(crate) fn run_command_streaming<F>(
    cmd: &mut Command,
    cancel: &CancelHandle,
    on_log: &mut F,
) -> Result<(), String>
where
    F: FnMut(String),
{
    if cancel.is_cancelled() {
        return Err("Installation cancelled.".to_string());
    }

    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    let use_pgid = !is_pkexec_command(cmd);
    #[cfg(unix)]
    if use_pgid {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn process: {e}"))?;

    let (tx, rx) = mpsc::channel::<String>();

    let stdout_thread = child.stdout.take().map(|stdout| {
        let tx = tx.clone();
        thread::spawn(move || stream_reader_to_channel(stdout, tx))
    });

    let stderr_thread = child.stderr.take().map(|stderr| {
        let tx = tx.clone();
        thread::spawn(move || stream_reader_to_channel(stderr, tx))
    });

    drop(tx);

    let exit_status = loop {
        if cancel.is_cancelled() {
            #[cfg(unix)]
            if use_pgid {
                unsafe {
                    libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
                }
            }
            let _ = child.kill();
            let _ = child.wait();
            on_log("Cancelled by user.".to_string());
            if let Some(h) = stdout_thread {
                let _ = h.join();
            }
            if let Some(h) = stderr_thread {
                let _ = h.join();
            }
            return Err("Installation cancelled.".to_string());
        }

        match rx.recv_timeout(Duration::from_millis(80)) {
            Ok(line) => on_log(line),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(status) = child
                    .try_wait()
                    .map_err(|e| format!("Failed to poll child process: {e}"))?
                {
                    break status;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                break child
                    .wait()
                    .map_err(|e| format!("Failed to wait for child process: {e}"))?;
            }
        }
    };

    if let Some(h) = stdout_thread {
        let _ = h.join();
    }
    if let Some(h) = stderr_thread {
        let _ = h.join();
    }
    // Drain any remaining buffered lines after reader threads finish flushing.
    while let Ok(line) = rx.try_recv() {
        on_log(line);
    }

    if exit_status.success() {
        Ok(())
    } else {
        Err(format!(
            "Command exited with status {}",
            exit_status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "signal".to_string())
        ))
    }
}

// ---------------------------------------------------------------------------
// Helper utilities (.desktop generation, permissions, downloads, env.d)
// ---------------------------------------------------------------------------

pub(crate) fn sanitize_id(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "app".to_string()
    } else {
        trimmed
    }
}

pub(crate) fn unix_timestamp_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn temp_nonce() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

#[cfg(unix)]
pub(crate) fn set_file_mode(path: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let perms = fs::Permissions::from_mode(mode);
    fs::set_permissions(path, perms)
        .map_err(|e| format!("Failed to chmod {:o} {}: {e}", mode, path.display()))
}

#[cfg(not(unix))]
pub(crate) fn set_file_mode(_path: &Path, _mode: u32) -> Result<(), String> {
    Ok(())
}

fn desktop_categories(category: MarketCategory) -> &'static str {
    match category {
        MarketCategory::AiAgents => "Development;Utility;",
        MarketCategory::DevTools => "Development;IDE;",
        MarketCategory::BrowsersNet => "Network;WebBrowser;",
        MarketCategory::Social => "Network;InstantMessaging;",
        MarketCategory::Productivity => "Office;Utility;",
        MarketCategory::MediaCreative => "AudioVideo;Graphics;",
        MarketCategory::Gaming => "Game;",
        MarketCategory::SystemUtils => "System;Utility;",
    }
}

/// Detects valid desktop-compatible icon format from magic bytes (PNG, SVG, JPEG, WebP).
/// Rejects HTML error pages and raw ICO blobs that Linux desktop launchers fail to decode.
fn detect_desktop_icon_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("png");
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("jpg");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    let head = std::str::from_utf8(&bytes[..bytes.len().min(512)]).ok()?;
    let trimmed = head.trim_start();
    if trimmed.starts_with("<svg")
        || (trimmed.starts_with("<?xml") && head.to_ascii_lowercase().contains("<svg"))
    {
        return Some("svg");
    }
    None
}

/// Persists validated icon bytes into the standard Freedesktop hicolor icon hierarchy
/// (`~/.local/share/icons/hicolor/...`) so GNOME/KDE/XFCE launchers display the real logo.
fn install_icon_to_hicolor(safe_id: &str, bytes: &[u8]) -> Option<PathBuf> {
    let ext = detect_desktop_icon_ext(bytes)?;
    let subdir = if ext == "svg" {
        "scalable/apps"
    } else {
        "128x128/apps"
    };
    let icon_dir = local_share_dir().join("icons").join("hicolor").join(subdir);
    fs::create_dir_all(&icon_dir).ok()?;
    let icon_path = icon_dir.join(format!("{safe_id}.{ext}"));
    fs::write(&icon_path, bytes).ok()?;
    Some(icon_path)
}

/// Attempts lightweight extraction of an AppImage's bundled `.DirIcon` / top-level icon
/// without executing the application itself.
pub(crate) fn extract_appimage_icon(appimage_path: &Path, safe_id: &str) -> Option<PathBuf> {
    let tmp_dir = PathBuf::from(format!("/tmp/coolview-icon-extract-{}", temp_nonce()));
    fs::create_dir_all(&tmp_dir).ok()?;

    let result = (|| {
        // Extract `.DirIcon` first; if it is a symlink (common in Electron AppImages),
        // also extract the target file name it points to.
        let _ = host_command(&appimage_path.to_string_lossy())
            .current_dir(&tmp_dir)
            .env("APPIMAGE_EXTRACT_AND_RUN", "0")
            .args(["--appimage-extract", ".DirIcon"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .output();

        let squash_root = tmp_dir.join("squashfs-root");
        let dir_icon = squash_root.join(".DirIcon");

        if let Ok(bytes) = fs::read(&dir_icon)
            && let Some(installed) = install_icon_to_hicolor(safe_id, &bytes)
        {
            return Some(installed);
        }

        // If `.DirIcon` was a symlink pointing to e.g. `cursor.png` or `usr/share/icons/...`,
        // extract that target directly.
        if let Ok(link_target) = fs::read_link(&dir_icon) {
            let target_str = link_target
                .to_string_lossy()
                .trim_start_matches("./")
                .to_string();
            if !target_str.is_empty() && !target_str.starts_with('/') && !target_str.contains("..")
            {
                let _ = host_command(&appimage_path.to_string_lossy())
                    .current_dir(&tmp_dir)
                    .env("APPIMAGE_EXTRACT_AND_RUN", "0")
                    .args(["--appimage-extract", &target_str])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .output();
                let resolved = squash_root.join(&target_str);
                if let Ok(bytes) = fs::read(&resolved)
                    && let Some(installed) = install_icon_to_hicolor(safe_id, &bytes)
                {
                    return Some(installed);
                }
            }
        }

        None
    })();

    let _ = fs::remove_dir_all(&tmp_dir);
    result
}

/// Downloads `app.icon_url`, validates its magic bytes, and installs it into
/// `~/.local/share/icons/hicolor/...` with the real extension.
fn download_app_icon_to_hicolor<F>(
    app: &MarketApp,
    safe_id: &str,
    on_log: &mut F,
) -> Option<PathBuf>
where
    F: FnMut(String),
{
    let icon_url = app
        .icon_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())?;
    let tmp_path = PathBuf::from(format!("/tmp/coolview-icon-dl-{}", temp_nonce()));
    on_log(format!("Fetching app icon from {icon_url}..."));
    let output = host_command("curl")
        .args([
            "-fsSL",
            "--connect-timeout",
            "8",
            "--max-time",
            "15",
            "-o",
            &tmp_path.to_string_lossy(),
            icon_url,
        ])
        .output();

    let installed = if matches!(output, Ok(ref out) if out.status.success()) {
        fs::read(&tmp_path)
            .ok()
            .and_then(|bytes| install_icon_to_hicolor(safe_id, &bytes))
    } else {
        None
    };
    let _ = fs::remove_file(&tmp_path);

    if let Some(ref path) = installed {
        on_log(format!("Installed launcher icon: {}", path.display()));
    } else {
        on_log("Icon download skipped or unsupported format; using fallback icon.".to_string());
    }
    installed
}

/// Refreshes standard Freedesktop application and icon theme caches when available
/// so GNOME/KDE/XFCE launchers display the new app and logo immediately.
pub(crate) fn refresh_desktop_icon_caches() {
    let apps_dir = local_share_dir().join("applications");
    let _ = host_command("update-desktop-database")
        .arg(&apps_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .output();

    let hicolor_dir = local_share_dir().join("icons").join("hicolor");
    let _ = host_command("gtk-update-icon-cache")
        .args(["-f", "-t"])
        .arg(&hicolor_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .output();
}

/// Renders a standard Freedesktop `.desktop` entry for a local AppImage.
pub(crate) fn render_desktop_entry(app: &MarketApp, exec_path: &Path, icon_value: &str) -> String {
    let summary = if !app.summary_en.trim().is_empty() {
        app.summary_en.trim()
    } else {
        app.summary_zh.trim()
    };
    let icon = if !icon_value.trim().is_empty() {
        icon_value.trim()
    } else if !app.icon_hint.trim().is_empty() {
        app.icon_hint.trim()
    } else {
        "application-x-executable"
    };
    let categories = desktop_categories(app.category);
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={name}\n\
         Comment={summary}\n\
         Exec=\"{exec}\" %U\n\
         Icon={icon}\n\
         Terminal=false\n\
         Categories={categories}\n\
         StartupNotify=true\n\
         X-Coolview-Managed=true\n\
         X-Coolview-AppId={app_id}\n",
        name = app.name.replace('\n', " "),
        summary = summary.replace('\n', " "),
        exec = exec_path.display(),
        icon = icon,
        categories = categories,
        app_id = app.id,
    )
}

const WEBAPP_BROWSER_CANDIDATES: &[&str] = &[
    "google-chrome-stable",
    "google-chrome",
    "brave-browser",
    "brave",
    "microsoft-edge-stable",
    "microsoft-edge",
    "chromium",
    "chromium-browser",
    "firefox",
];

fn detect_webapp_browser(path_env: &str) -> Option<&'static str> {
    WEBAPP_BROWSER_CANDIDATES
        .iter()
        .copied()
        .find(|browser| binary_in_path(browser, path_env))
}

pub(crate) fn render_webapp_desktop_entry(
    app: &MarketApp,
    browser: &str,
    url: &str,
    wm_class: &str,
    icon_value: &str,
) -> String {
    let exec_line = if browser == "firefox" {
        format!("firefox --new-window {url}")
    } else {
        format!("{browser} --app={url} --class={wm_class}")
    };
    let summary = if !app.summary_en.trim().is_empty() {
        app.summary_en.trim()
    } else {
        app.summary_zh.trim()
    };
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={name}\n\
         Comment={summary}\n\
         Exec={exec_line}\n\
         Icon={icon}\n\
         Terminal=false\n\
         Categories=Network;Utility;\n\
         StartupNotify=true\n\
         StartupWMClass={wm_class}\n\
         X-Coolview-Managed=true\n\
         X-Coolview-AppId={app_id}\n",
        name = app.name.replace('\n', " "),
        summary = summary.replace('\n', " "),
        exec_line = exec_line,
        icon = icon_value,
        wm_class = wm_class.replace('\n', " "),
        app_id = app.id,
    )
}

fn install_webapp_launcher<F>(
    app: &MarketApp,
    url: &str,
    wm_class: &str,
    on_log: &mut F,
) -> Result<String, String>
where
    F: FnMut(String),
{
    let path_env = augmented_user_path();
    let browser = detect_webapp_browser(&path_env).ok_or_else(|| {
        "No supported browser found in PATH (tried Chrome, Brave, Edge, Chromium, Firefox)."
            .to_string()
    })?;
    on_log(format!("Detected browser for WebApp: {browser}"));

    let safe_id = sanitize_id(&app.id);
    let icon_value = download_app_icon_to_hicolor(app, &safe_id, on_log)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| {
            if !app.icon_hint.trim().is_empty() {
                app.icon_hint.trim().to_string()
            } else {
                "web-browser".to_string()
            }
        });

    let desktop_dir = local_share_dir().join("applications");
    fs::create_dir_all(&desktop_dir)
        .map_err(|e| format!("Failed to create {}: {e}", desktop_dir.display()))?;
    let desktop_file = desktop_dir.join(format!("{safe_id}.desktop"));
    let desktop_content = render_webapp_desktop_entry(app, browser, url, wm_class, &icon_value);
    fs::write(&desktop_file, desktop_content)
        .map_err(|e| format!("Failed to write {}: {e}", desktop_file.display()))?;
    refresh_desktop_icon_caches();
    on_log(format!(
        "Created WebApp desktop launcher: {}",
        desktop_file.display()
    ));

    Ok(format!(
        "Created WebApp launcher for {} ({})",
        app.name,
        desktop_file.display()
    ))
}

pub(crate) fn download_file_streaming<F>(
    url: &str,
    dest: &Path,
    cancel: &CancelHandle,
    on_log: &mut F,
) -> Result<(), String>
where
    F: FnMut(String),
{
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }
    on_log(format!("Downloading {url} -> {}", dest.display()));
    let mut cmd = host_command("curl");
    cmd.args([
        "-fL",
        "--progress-bar",
        "--retry",
        "2",
        "--connect-timeout",
        "15",
        "-o",
        &dest.to_string_lossy(),
        url,
    ]);
    run_command_streaming(&mut cmd, cancel, on_log)
}

fn write_devtools_environment_d<F>(on_log: &mut F)
where
    F: FnMut(String),
{
    let Some(home) = dirs::home_dir() else {
        return;
    };
    let env_dir = home.join(".config").join("environment.d");
    let env_file = env_dir.join("coolview-devtools.conf");
    if fs::create_dir_all(&env_dir).is_ok() && fs::write(&env_file, DEVTOOLS_ENV_CONTENT).is_ok() {
        on_log(format!("Updated PATH config: {}", env_file.display()));
    }
}

fn install_managed_appimage<F>(
    app: &MarketApp,
    url: &str,
    asset_name: &str,
    version: &str,
    github_repo: Option<String>,
    cancel: &CancelHandle,
    on_log: &mut F,
) -> Result<String, String>
where
    F: FnMut(String),
{
    let safe_id = sanitize_id(&app.id);
    let app_dir = managed_apps_dir().join(&safe_id);
    fs::create_dir_all(&app_dir)
        .map_err(|e| format!("Failed to create {}: {e}", app_dir.display()))?;

    let file_name = if asset_name.trim().is_empty() {
        format!("{safe_id}.AppImage")
    } else {
        asset_name.to_string()
    };
    let install_path = app_dir.join(&file_name);

    download_file_streaming(url, &install_path, cancel, on_log)?;
    set_file_mode(&install_path, 0o755)?;

    // Prefer the AppImage's own bundled icon, falling back to magic-byte validated `icon_url`.
    let icon_value = extract_appimage_icon(&install_path, &safe_id)
        .map(|p| {
            on_log(format!("Extracted bundled AppImage icon: {}", p.display()));
            p.to_string_lossy().into_owned()
        })
        .or_else(|| {
            download_app_icon_to_hicolor(app, &safe_id, on_log)
                .map(|p| p.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| {
            if !app.icon_hint.trim().is_empty() {
                app.icon_hint.trim().to_string()
            } else {
                "application-x-executable".to_string()
            }
        });

    let desktop_dir = local_share_dir().join("applications");
    fs::create_dir_all(&desktop_dir)
        .map_err(|e| format!("Failed to create {}: {e}", desktop_dir.display()))?;
    let desktop_file = desktop_dir.join(format!("{safe_id}.desktop"));
    let desktop_content = render_desktop_entry(app, &install_path, &icon_value);
    fs::write(&desktop_file, desktop_content)
        .map_err(|e| format!("Failed to write {}: {e}", desktop_file.display()))?;
    refresh_desktop_icon_caches();
    on_log(format!("Created desktop entry: {}", desktop_file.display()));

    let record = ManagedAppRecord {
        app_id: app.id.clone(),
        name: app.name.clone(),
        version: version.to_string(),
        github_repo,
        asset_name: file_name,
        install_path: install_path.clone(),
        desktop_file,
        installed_at_unix: unix_timestamp_secs(),
    };
    upsert_managed_app(record)?;

    Ok(format!(
        "Installed {} ({version}) to {}",
        app.name,
        install_path.display()
    ))
}

fn install_deb_from_url<F>(
    app_name: &str,
    url: &str,
    cancel: &CancelHandle,
    on_log: &mut F,
) -> Result<String, String>
where
    F: FnMut(String),
{
    let tmp_path = PathBuf::from(format!("/tmp/coolview-market-{}.deb", temp_nonce()));
    let result = (|| {
        download_file_streaming(url, &tmp_path, cancel, on_log)?;
        set_file_mode(&tmp_path, 0o644)?;
        on_log(format!(
            "Installing .deb package for {app_name} via apt-get..."
        ));
        let mut cmd = host_command("pkexec");
        cmd.args([
            "env",
            "DEBIAN_FRONTEND=noninteractive",
            "apt-get",
            "install",
            "-y",
            &tmp_path.to_string_lossy(),
        ]);
        run_command_streaming(&mut cmd, cancel, on_log)?;
        Ok(format!("Installed {app_name} (.deb)"))
    })();
    let _ = fs::remove_file(&tmp_path);
    result
}

fn install_rpm_from_url<F>(
    app_name: &str,
    url: &str,
    cancel: &CancelHandle,
    on_log: &mut F,
) -> Result<String, String>
where
    F: FnMut(String),
{
    let tmp_path = PathBuf::from(format!("/tmp/coolview-market-{}.rpm", temp_nonce()));
    let result = (|| {
        download_file_streaming(url, &tmp_path, cancel, on_log)?;
        set_file_mode(&tmp_path, 0o644)?;
        on_log(format!("Installing .rpm package for {app_name} via rpm..."));
        let mut cmd = host_command("pkexec");
        cmd.args([
            "rpm",
            "-Uvh",
            "--replacepkgs",
            "--replacefiles",
            "--nosignature",
            &tmp_path.to_string_lossy(),
        ]);
        run_command_streaming(&mut cmd, cancel, on_log)?;
        Ok(format!("Installed {app_name} (.rpm)"))
    })();
    let _ = fs::remove_file(&tmp_path);
    result
}

fn install_archive_from_url<F>(
    app: &MarketApp,
    url: &str,
    asset_name: &str,
    format: &str,
    cancel: &CancelHandle,
    on_log: &mut F,
) -> Result<String, String>
where
    F: FnMut(String),
{
    let safe_id = sanitize_id(&app.id);
    let app_dir = managed_apps_dir().join(&safe_id);
    fs::create_dir_all(&app_dir)
        .map_err(|e| format!("Failed to create {}: {e}", app_dir.display()))?;
    let archive_path = app_dir.join(asset_name);
    download_file_streaming(url, &archive_path, cancel, on_log)?;

    on_log(format!(
        "Extracting {} into {}...",
        asset_name,
        app_dir.display()
    ));
    let mut cmd = if format == "zip" {
        let mut c = host_command("unzip");
        c.args([
            "-o",
            &archive_path.to_string_lossy(),
            "-d",
            &app_dir.to_string_lossy(),
        ]);
        c
    } else {
        let mut c = host_command("tar");
        c.args([
            "-xf",
            &archive_path.to_string_lossy(),
            "-C",
            &app_dir.to_string_lossy(),
        ]);
        c
    };
    run_command_streaming(&mut cmd, cancel, on_log)?;
    Ok(format!("Extracted {} into {}", app.name, app_dir.display()))
}

// ---------------------------------------------------------------------------
// Main streaming installer entrypoint
// ---------------------------------------------------------------------------

/// Runs an installation for any [`InstallMethod`], streaming live stdout/stderr
/// lines into `on_log` and honoring cooperative cancellation via `cancel`.
pub fn run_market_install_streaming<F>(
    app: &MarketApp,
    method: &InstallMethod,
    caps: &HostCapabilities,
    github_token: Option<&str>,
    cancel: &CancelHandle,
    mut on_log: F,
) -> Result<String, String>
where
    F: FnMut(String),
{
    let _inhibit = SleepInhibitGuard::acquire("Coolview application install");
    if cancel.is_cancelled() {
        return Err("Installation cancelled.".to_string());
    }

    match method {
        InstallMethod::SystemPackage { manager, package } => {
            on_log(format!(
                "Installing system package '{package}' via {}...",
                manager.label()
            ));
            let mut cmd = host_command("pkexec");
            match manager {
                PkgManager::Apt => {
                    cmd.args([
                        "env",
                        "DEBIAN_FRONTEND=noninteractive",
                        "apt-get",
                        "install",
                        "-y",
                        package,
                    ]);
                }
                PkgManager::Dnf => {
                    cmd.args(["dnf", "install", "-y", package]);
                }
                PkgManager::Pacman => {
                    cmd.args(["pacman", "-S", "--noconfirm", package]);
                }
                PkgManager::Zypper => {
                    cmd.args(["zypper", "--non-interactive", "install", package]);
                }
                PkgManager::Unknown => {
                    return Err(format!(
                        "Unsupported system package manager for package '{package}'."
                    ));
                }
            }
            run_command_streaming(&mut cmd, cancel, &mut on_log)?;
            Ok(format!("Installed {} ({package})", app.name))
        }

        InstallMethod::Flathub { app_id } => {
            on_log("Ensuring Flathub user remote is configured...".to_string());
            let mut remote_cmd = host_command("flatpak");
            remote_cmd.args([
                "remote-add",
                "--user",
                "--if-not-exists",
                "flathub",
                FLATHUB_REPO_URL,
            ]);
            run_command_streaming(&mut remote_cmd, cancel, &mut on_log)?;

            on_log(format!("Installing {app_id} from Flathub..."));
            let mut install_cmd = host_command("flatpak");
            install_cmd.args(["install", "-y", "--user", "flathub", app_id]);
            run_command_streaming(&mut install_cmd, cancel, &mut on_log)?;
            Ok(format!("Installed {} (Flatpak: {app_id})", app.name))
        }

        InstallMethod::GitHubRelease {
            owner,
            repo,
            preferred_format,
        } => {
            on_log(format!(
                "Resolving latest GitHub release for {owner}/{repo} ({})...",
                caps.arch.as_str()
            ));
            let resolved = resolve_github_latest_release(
                owner,
                repo,
                caps.arch,
                caps.pkg_manager,
                preferred_format.as_deref(),
                github_token,
            )?;
            on_log(format!(
                "Matched {} ({}, {} bytes) from {}",
                resolved.asset_name, resolved.format, resolved.size_bytes, resolved.tag_name
            ));

            if cancel.is_cancelled() {
                return Err("Installation cancelled.".to_string());
            }

            match resolved.format.as_str() {
                "AppImage" => install_managed_appimage(
                    app,
                    &resolved.download_url,
                    &resolved.asset_name,
                    &resolved.tag_name,
                    Some(format!("{owner}/{repo}")),
                    cancel,
                    &mut on_log,
                ),
                "deb" => {
                    install_deb_from_url(&app.name, &resolved.download_url, cancel, &mut on_log)
                }
                "rpm" => {
                    install_rpm_from_url(&app.name, &resolved.download_url, cancel, &mut on_log)
                }
                other => install_archive_from_url(
                    app,
                    &resolved.download_url,
                    &resolved.asset_name,
                    other,
                    cancel,
                    &mut on_log,
                ),
            }
        }

        InstallMethod::OfficialUrl { format, url, .. } => {
            let norm = format.trim().trim_start_matches('.').to_ascii_lowercase();
            match norm.as_str() {
                "appimage" => {
                    let asset_name = url
                        .rsplit('/')
                        .next()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("app.AppImage");
                    install_managed_appimage(
                        app,
                        url,
                        asset_name,
                        "official",
                        None,
                        cancel,
                        &mut on_log,
                    )
                }
                "deb" => install_deb_from_url(&app.name, url, cancel, &mut on_log),
                "rpm" => install_rpm_from_url(&app.name, url, cancel, &mut on_log),
                "sh" => {
                    let tmp_path =
                        PathBuf::from(format!("/tmp/coolview-market-{}.sh", temp_nonce()));
                    let result = (|| {
                        download_file_streaming(url, &tmp_path, cancel, &mut on_log)?;
                        set_file_mode(&tmp_path, 0o755)?;
                        let mut cmd = host_command("sh");
                        cmd.arg(&tmp_path);
                        run_command_streaming(&mut cmd, cancel, &mut on_log)?;
                        Ok(format!("Ran official installer script for {}", app.name))
                    })();
                    let _ = fs::remove_file(&tmp_path);
                    result
                }
                other => {
                    let asset_name = url
                        .rsplit('/')
                        .next()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("archive.tar.gz");
                    install_archive_from_url(app, url, asset_name, other, cancel, &mut on_log)
                }
            }
        }

        InstallMethod::NpmCli { package, binary } => {
            let home = dirs::home_dir()
                .ok_or_else(|| "Could not determine user home directory.".to_string())?;
            let prefix = home.join(".local");
            fs::create_dir_all(prefix.join("bin"))
                .map_err(|e| format!("Failed to create ~/.local/bin: {e}"))?;

            on_log(format!(
                "Installing npm CLI '{package}' into {} (no sudo)...",
                prefix.display()
            ));
            let mut cmd = host_command("npm");
            cmd.env("NPM_CONFIG_PREFIX", &prefix)
                .args(["install", "-g", package]);
            run_command_streaming(&mut cmd, cancel, &mut on_log)?;
            write_devtools_environment_d(&mut on_log);

            Ok(format!(
                "Installed {} (binary: ~/.local/bin/{binary})",
                app.name
            ))
        }

        InstallMethod::UvTool { package, binary } => {
            let use_uv = caps.has_uv || !caps.has_pipx;
            let mut cmd = if use_uv {
                on_log(format!("Installing '{package}' via uv tool install..."));
                let mut c = host_command("uv");
                c.args(["tool", "install", package]);
                c
            } else {
                on_log(format!("Installing '{package}' via pipx install..."));
                let mut c = host_command("pipx");
                c.args(["install", package]);
                c
            };
            run_command_streaming(&mut cmd, cancel, &mut on_log)?;
            write_devtools_environment_d(&mut on_log);

            Ok(format!("Installed {} (CLI: {binary})", app.name))
        }

        InstallMethod::WebApp { url, wm_class } => {
            install_webapp_launcher(app, url, wm_class, &mut on_log)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CpuArch, MarketOrigin};

    fn sample_app() -> MarketApp {
        MarketApp {
            id: "obsidian".to_string(),
            name: "Obsidian".to_string(),
            summary_zh: "本地 Markdown 知识库".to_string(),
            summary_en: "Local-first Markdown knowledge base".to_string(),
            category: MarketCategory::Productivity,
            origin: MarketOrigin::GitHub,
            homepage: "https://obsidian.md".to_string(),
            icon_hint: "obsidian".to_string(),
            icon_url: None,
            tags: vec!["notes".to_string()],
            methods: vec![],
            detect_bin: Some("obsidian".to_string()),
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(1),
        }
    }

    fn sample_caps() -> HostCapabilities {
        HostCapabilities {
            arch: CpuArch::X86_64,
            pkg_manager: PkgManager::Apt,
            distro_id: "ubuntu".to_string(),
            session_type: "wayland".to_string(),
            desktop_env: "GNOME".to_string(),
            has_flatpak: true,
            has_flathub_remote: true,
            has_pkexec: true,
            has_curl: true,
            has_npm: true,
            has_uv: true,
            has_pipx: false,
        }
    }

    #[test]
    fn cancel_handle_toggles_across_clones() {
        let handle = CancelHandle::new();
        let clone = handle.clone();
        assert!(!handle.is_cancelled());
        assert!(!clone.is_cancelled());
        clone.cancel();
        assert!(handle.is_cancelled());
        assert!(clone.is_cancelled());
    }

    #[test]
    fn previews_commands_for_all_install_methods() {
        let app = sample_app();
        let mut caps = sample_caps();

        assert_eq!(
            preview_install_command(
                &app,
                &InstallMethod::SystemPackage {
                    manager: PkgManager::Apt,
                    package: "ripgrep".into(),
                },
                &caps
            ),
            "pkexec env DEBIAN_FRONTEND=noninteractive apt-get install -y ripgrep"
        );
        assert_eq!(
            preview_install_command(
                &app,
                &InstallMethod::SystemPackage {
                    manager: PkgManager::Dnf,
                    package: "ripgrep".into(),
                },
                &caps
            ),
            "pkexec dnf install -y ripgrep"
        );
        assert_eq!(
            preview_install_command(
                &app,
                &InstallMethod::SystemPackage {
                    manager: PkgManager::Pacman,
                    package: "ripgrep".into(),
                },
                &caps
            ),
            "pkexec pacman -S --noconfirm ripgrep"
        );
        assert_eq!(
            preview_install_command(
                &app,
                &InstallMethod::SystemPackage {
                    manager: PkgManager::Zypper,
                    package: "ripgrep".into(),
                },
                &caps
            ),
            "pkexec zypper --non-interactive install ripgrep"
        );
        assert_eq!(
            preview_install_command(
                &app,
                &InstallMethod::Flathub {
                    app_id: "md.obsidian.Obsidian".into(),
                },
                &caps
            ),
            "flatpak install -y --user flathub md.obsidian.Obsidian"
        );
        assert!(
            preview_install_command(
                &app,
                &InstallMethod::GitHubRelease {
                    owner: "obsidianmd".into(),
                    repo: "obsidian-releases".into(),
                    preferred_format: Some("AppImage".into()),
                },
                &caps
            )
            .contains("obsidianmd/obsidian-releases")
        );
        assert_eq!(
            preview_install_command(
                &app,
                &InstallMethod::NpmCli {
                    package: "@anthropic-ai/claude-code".into(),
                    binary: "claude".into(),
                },
                &caps
            ),
            "NPM_CONFIG_PREFIX=\"$HOME/.local\" npm install -g @anthropic-ai/claude-code"
        );
        assert_eq!(
            preview_install_command(
                &app,
                &InstallMethod::UvTool {
                    package: "aider-chat".into(),
                    binary: "aider".into(),
                },
                &caps
            ),
            "uv tool install aider-chat"
        );

        caps.has_uv = false;
        caps.has_pipx = true;
        assert_eq!(
            preview_install_command(
                &app,
                &InstallMethod::UvTool {
                    package: "aider-chat".into(),
                    binary: "aider".into(),
                },
                &caps
            ),
            "pipx install aider-chat"
        );
        assert_eq!(
            preview_install_command(
                &app,
                &InstallMethod::WebApp {
                    url: "https://chatgpt.com".into(),
                    wm_class: "chatgpt.com".into(),
                },
                &caps
            ),
            "Create standalone desktop WebApp launcher -> https://chatgpt.com"
        );
    }

    #[test]
    fn renders_valid_webapp_desktop_entries() {
        let app = sample_app();
        let chrome_entry = render_webapp_desktop_entry(
            &app,
            "google-chrome-stable",
            "https://chatgpt.com",
            "chatgpt.com",
            "/home/user/.local/share/icons/hicolor/128x128/apps/coolview-webapp-obsidian.png",
        );
        assert!(
            chrome_entry.contains(
                "Exec=google-chrome-stable --app=https://chatgpt.com --class=chatgpt.com\n"
            )
        );
        assert!(chrome_entry.contains("StartupWMClass=chatgpt.com\n"));
        assert!(chrome_entry.contains("Categories=Network;Utility;\n"));
        assert!(chrome_entry.contains(
            "Icon=/home/user/.local/share/icons/hicolor/128x128/apps/coolview-webapp-obsidian.png\n"
        ));

        let firefox_entry = render_webapp_desktop_entry(
            &app,
            "firefox",
            "https://chatgpt.com",
            "chatgpt.com",
            "chatgpt",
        );
        assert!(firefox_entry.contains("Exec=firefox --new-window https://chatgpt.com\n"));
        assert!(firefox_entry.contains("StartupWMClass=chatgpt.com\n"));
    }

    #[test]
    fn renders_valid_desktop_entry() {
        let app = sample_app();
        let exec = Path::new("/home/user/Applications/obsidian/Obsidian.AppImage");
        let entry = render_desktop_entry(
            &app,
            exec,
            "/home/user/.local/share/icons/hicolor/128x128/apps/obsidian.png",
        );

        assert!(entry.starts_with("[Desktop Entry]\n"));
        assert!(entry.contains("Type=Application\n"));
        assert!(entry.contains("Name=Obsidian\n"));
        assert!(entry.contains("Comment=Local-first Markdown knowledge base\n"));
        assert!(entry.contains("Exec=\"/home/user/Applications/obsidian/Obsidian.AppImage\" %U\n"));
        assert!(
            entry
                .contains("Icon=/home/user/.local/share/icons/hicolor/128x128/apps/obsidian.png\n")
        );
        assert!(entry.contains("Categories=Office;Utility;\n"));
        assert!(entry.contains("X-Coolview-Managed=true\n"));
        assert!(entry.contains("X-Coolview-AppId=obsidian\n"));
    }

    #[test]
    fn strip_ansi_codes_removes_csi_and_osc_sequences() {
        assert_eq!(strip_ansi_codes("plain text"), "plain text");
        assert_eq!(
            strip_ansi_codes("\x1b[1;32mSuccess\x1b[0m: installed \x1b[36mfoo\x1b[0m"),
            "Success: installed foo"
        );
        assert_eq!(strip_ansi_codes("\x1b[2K\x1b[1G### 42.0%"), "### 42.0%");
        // OSC terminated by BEL (\x07)
        assert_eq!(strip_ansi_codes("\x1b]0;Downloading\x07Done"), "Done");
        // OSC terminated by ST (\x1b\\)
        assert_eq!(
            strip_ansi_codes("\x1b]8;;https://example.com\x1b\\Example\x1b]8;;\x1b\\"),
            "Example"
        );
    }

    #[test]
    fn stream_reader_splits_lf_crlf_and_cr_progress_updates() {
        let payload = b"line1\nline2\r\n\x1b[32m### 10%\x1b[0m\r### 50%\rDone\n";
        let (tx, rx) = mpsc::channel();
        stream_reader_to_channel(&payload[..], tx);
        let collected: Vec<String> = rx.iter().collect();
        assert_eq!(
            collected,
            vec!["line1", "line2", "\r### 10%", "\r### 50%", "Done"]
        );
    }

    #[test]
    fn load_task_history_transitions_stale_running_to_cancelled() {
        let tmp =
            std::env::temp_dir().join(format!("coolview-task-history-test-{}.json", temp_nonce()));
        let tasks = vec![
            MarketTask {
                task_id: 1,
                title: "Install Obsidian".to_string(),
                kind: crate::model::TaskKind::AppInstall,
                command_preview: "curl ...".to_string(),
                phase: TaskPhase::Running,
                started_at_unix: 1_700_000_000,
                finished_at_unix: None,
                log_lines: vec!["Downloading...".to_string()],
            },
            MarketTask {
                task_id: 2,
                title: "Install Rust".to_string(),
                kind: crate::model::TaskKind::EnvSetup,
                command_preview: "rustup".to_string(),
                phase: TaskPhase::Succeeded,
                started_at_unix: 1_700_000_010,
                finished_at_unix: Some(1_700_000_050),
                log_lines: vec!["Done".to_string()],
            },
        ];

        save_task_history_to(&tmp, &tasks);
        let loaded = load_task_history_from(&tmp);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].phase, TaskPhase::Cancelled);
        assert!(loaded[0].finished_at_unix.is_some());
        assert_eq!(
            loaded[0].log_lines.last().map(String::as_str),
            Some("⏹ Interrupted when application closed")
        );
        assert_eq!(loaded[1].phase, TaskPhase::Succeeded);

        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn save_task_history_caps_tasks_and_log_lines() {
        let tmp =
            std::env::temp_dir().join(format!("coolview-task-history-cap-{}.json", temp_nonce()));
        let tasks: Vec<MarketTask> = (1..=65)
            .map(|i| MarketTask {
                task_id: i,
                title: format!("Task {i}"),
                kind: crate::model::TaskKind::AppInstall,
                command_preview: "cmd".to_string(),
                phase: TaskPhase::Succeeded,
                started_at_unix: 1_700_000_000 + i,
                finished_at_unix: Some(1_700_000_100 + i),
                log_lines: (0..200).map(|l| format!("log-{l}")).collect(),
            })
            .collect();

        save_task_history_to(&tmp, &tasks);
        let loaded = load_task_history_from(&tmp);
        assert_eq!(loaded.len(), 50);
        assert_eq!(loaded[0].task_id, 16);
        assert_eq!(loaded[49].task_id, 65);
        assert_eq!(loaded[0].log_lines.len(), 150);
        assert_eq!(loaded[0].log_lines[0], "log-50");
        assert_eq!(loaded[0].log_lines[149], "log-199");

        let _ = fs::remove_file(&tmp);
    }
}
