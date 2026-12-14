//! 28-item cross-distro Linux developer environment prober and 1-click streaming provisioner.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use crate::distro::{augmented_user_path, host_command};
use crate::installer::{CancelHandle, is_pkexec_command, stream_reader_to_channel};
use crate::model::{CpuArch, EnvCategory, EnvItemStatus, EnvMode, HostCapabilities, PkgManager};

/// Builds a host command with AppImage env scrubbed and augmented user `PATH` applied so
/// GUI launches detect user-space toolchains (`~/.cargo/bin`, `~/.local/bin`, `~/.bun/bin`,
/// `~/.local/share/flutter/bin`, etc.).
fn env_command(program: &str) -> Command {
    let mut cmd = host_command(program);
    cmd.env("PATH", full_probe_path());
    cmd
}

/// Extends [`augmented_user_path`] with additional runtime locations commonly used by the
/// 28 environment items while keeping `augmented_user_path()` as the primary search path.
fn full_probe_path() -> String {
    let base = augmented_user_path();
    let mut entries: Vec<String> = base
        .split(':')
        .filter(|segment| !segment.is_empty())
        .map(ToString::to_string)
        .collect();

    let mut push_unique = |dir: String| {
        if !dir.is_empty() && !entries.iter().any(|existing| existing == &dir) {
            entries.push(dir);
        }
    };

    if let Some(home) = dirs::home_dir() {
        for rel in [
            ".cargo/bin",
            ".local/bin",
            ".bun/bin",
            ".local/share/flutter/bin",
            ".local/share/kotlin/bin",
            ".local/share/zig",
            ".dotnet",
            ".pixi/bin",
            ".local/share/mise/shims",
            ".rbenv/shims",
            ".sdkman/candidates/kotlin/current/bin",
            "Android/Sdk/platform-tools",
            "go/bin",
        ] {
            push_unique(home.join(rel).to_string_lossy().into_owned());
        }
    }

    for sys_dir in ["/usr/local/go/bin", "/usr/local/cuda/bin", "/opt/rocm/bin"] {
        push_unique(sys_dir.to_string());
    }

    entries.join(":")
}

/// Runs a lightweight version probe command and returns the first non-empty line from
/// stdout or stderr when the command exits successfully.
fn probe_version(program: &str, args: &[&str]) -> Option<String> {
    let output = env_command(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    first_non_empty_line(&output.stdout).or_else(|| first_non_empty_line(&output.stderr))
}

fn first_non_empty_line(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(ToString::to_string)
}

/// Detects CJK & Emoji fonts via `fc-list : family`.
fn probe_cjk_fonts() -> (bool, Option<String>) {
    let output = match env_command("fc-list").args([":", "family"]).output() {
        Ok(out) if out.status.success() => out,
        _ => return (false, None),
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let lower = text.to_ascii_lowercase();

    let has_cjk = lower.contains("noto sans cjk")
        || lower.contains("noto serif cjk")
        || lower.contains("source han sans");
    let has_emoji = lower.contains("noto color emoji");

    match (has_cjk, has_emoji) {
        (true, true) => (true, Some("Noto Sans CJK + Noto Color Emoji".to_string())),
        (true, false) => (
            false,
            Some("Noto Sans CJK (missing Noto Color Emoji)".to_string()),
        ),
        (false, true) => (
            false,
            Some("Noto Color Emoji (missing Noto Sans CJK)".to_string()),
        ),
        (false, false) => (false, None),
    }
}

/// Detects FUSE2 runtime library needed by AppImage binaries.
fn probe_fuse2() -> (bool, Option<String>) {
    const CANDIDATE_PATHS: &[&str] = &[
        "/usr/lib/libfuse.so.2",
        "/usr/lib64/libfuse.so.2",
        "/usr/lib/x86_64-linux-gnu/libfuse.so.2",
        "/usr/lib/aarch64-linux-gnu/libfuse.so.2",
        "/lib/x86_64-linux-gnu/libfuse.so.2",
        "/lib/aarch64-linux-gnu/libfuse.so.2",
        "/lib64/libfuse.so.2",
    ];
    for candidate in CANDIDATE_PATHS {
        if Path::new(candidate).exists() {
            return (true, Some((*candidate).to_string()));
        }
    }
    if let Ok(output) = env_command("ldconfig").arg("-p").output()
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        if let Some(line) = stdout.lines().find(|l| l.contains("libfuse.so.2")) {
            return (true, Some(line.trim().to_string()));
        }
    }
    (false, None)
}

/// Detects whether hardware RTC is configured to local time (Windows dual-boot fix).
fn probe_local_rtc() -> (bool, Option<String>) {
    if let Ok(output) = env_command("timedatectl")
        .args(["show", "-p", "LocalRTC", "--value"])
        .output()
        && output.status.success()
    {
        let value = String::from_utf8_lossy(&output.stdout)
            .trim()
            .to_ascii_lowercase();
        if value == "yes" {
            return (true, Some("LocalRTC=yes (timedatectl)".to_string()));
        }
        if value == "no" {
            return (false, Some("LocalRTC=no (UTC)".to_string()));
        }
    }
    if let Ok(adjtime) = std::fs::read_to_string("/etc/adjtime") {
        if adjtime.lines().any(|line| line.trim() == "LOCAL") {
            return (true, Some("LOCAL (/etc/adjtime)".to_string()));
        }
        if adjtime.lines().any(|line| line.trim() == "UTC") {
            return (false, Some("UTC (/etc/adjtime)".to_string()));
        }
    }
    (false, None)
}

/// Writes `~/.config/environment.d/coolview-fcitx5.conf` with Wayland-safe defaults.
///
/// On Wayland sessions, ONLY `XMODIFIERS=@im=fcitx` is written so native Wayland
/// `text-input-v3` in KDE Plasma 6 and GNOME Wayland is never disrupted.
/// On X11 sessions, `GTK_IM_MODULE=fcitx`, `QT_IM_MODULE=fcitx`, and `XMODIFIERS=@im=fcitx`
/// are all written.
pub fn write_fcitx5_env_conf(session_type: &str, home: &Path) -> Result<PathBuf, String> {
    let dir = home.join(".config").join("environment.d");
    std::fs::create_dir_all(&dir)
        .map_err(|err| format!("failed to create {}: {err}", dir.display()))?;

    let path = dir.join("coolview-fcitx5.conf");
    let is_wayland = session_type.trim().eq_ignore_ascii_case("wayland");

    let content = if is_wayland {
        "# Generated by Coolview Environment Setup (Wayland-safe)\n\
         # Only XMODIFIERS is exported for XWayland apps so native Wayland text-input-v3\n\
         # in KDE Plasma 6 / GNOME Wayland continues working cleanly.\n\
         XMODIFIERS=@im=fcitx\n"
    } else {
        "# Generated by Coolview Environment Setup (X11)\n\
         GTK_IM_MODULE=fcitx\n\
         QT_IM_MODULE=fcitx\n\
         XMODIFIERS=@im=fcitx\n"
    };

    std::fs::write(&path, content)
        .map_err(|err| format!("failed to write {}: {err}", path.display()))?;
    Ok(path)
}

/// Ensures `~/.config/environment.d/coolview-devtools.conf` includes user-space dev tool
/// `PATH` entries and optional environment variables (e.g. `DOTNET_ROOT`).
pub fn write_devtools_env_conf(
    home: &Path,
    extra_path_entries: &[&str],
    extra_vars: &[(&str, &str)],
) -> Result<PathBuf, String> {
    let dir = home.join(".config").join("environment.d");
    std::fs::create_dir_all(&dir)
        .map_err(|err| format!("failed to create {}: {err}", dir.display()))?;

    let path = dir.join("coolview-devtools.conf");
    let existing = std::fs::read_to_string(&path).unwrap_or_default();

    let mut path_segments: Vec<String> = Vec::new();
    let mut vars: Vec<(String, String)> = Vec::new();

    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("PATH=") {
            for seg in rest.split(':') {
                let s = seg.trim();
                if !s.is_empty() && s != "$PATH" && !path_segments.iter().any(|p| p == s) {
                    path_segments.push(s.to_string());
                }
            }
        } else if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim().to_string();
            let val = v.trim().to_string();
            if let Some(entry) = vars.iter_mut().find(|(ek, _)| ek == &key) {
                entry.1 = val;
            } else {
                vars.push((key, val));
            }
        }
    }

    for entry in extra_path_entries {
        if !path_segments.iter().any(|p| p == entry) {
            path_segments.push((*entry).to_string());
        }
    }
    for (k, v) in extra_vars {
        if let Some(entry) = vars.iter_mut().find(|(ek, _)| ek == k) {
            entry.1 = (*v).to_string();
        } else {
            vars.push(((*k).to_string(), (*v).to_string()));
        }
    }

    let mut out = String::from("# Generated by Coolview Environment Setup\n");
    for (k, v) in &vars {
        out.push_str(&format!("{k}={v}\n"));
    }
    if !path_segments.is_empty() {
        out.push_str(&format!("PATH={}:$PATH\n", path_segments.join(":")));
    }

    std::fs::write(&path, out)
        .map_err(|err| format!("failed to write {}: {err}", path.display()))?;
    Ok(path)
}

fn pkg_preview(
    caps: &HostCapabilities,
    apt: &str,
    dnf: &str,
    pacman: &str,
    zypper: &str,
) -> String {
    let prefix = if caps.has_pkexec { "pkexec " } else { "sudo " };
    match caps.pkg_manager {
        PkgManager::Apt => format!("{prefix}sh -c \"apt-get update && apt-get install -y {apt}\""),
        PkgManager::Dnf => format!("{prefix}dnf install -y {dnf}"),
        PkgManager::Pacman => format!("{prefix}pacman -S --noconfirm --needed {pacman}"),
        PkgManager::Zypper => format!("{prefix}zypper --non-interactive install {zypper}"),
        PkgManager::Unknown => format!("(Install via your distro package manager: {apt})"),
    }
}

/// Probes all 28 environment items across the 3 [`EnvCategory`] sections.
pub fn probe_all_environments(caps: &HostCapabilities) -> Vec<EnvItemStatus> {
    let mut items = Vec::with_capacity(28);

    // =========================================================================
    // 1. SystemEssentials (9 items, EnvMode::OneClick)
    // =========================================================================

    // 1. env-fcitx5
    let fcitx5_ver = probe_version("fcitx5", &["--version"]);
    let fcitx5_cmd = format!(
        "{} && write ~/.config/environment.d/coolview-fcitx5.conf",
        pkg_preview(
            caps,
            "fcitx5 fcitx5-chinese-addons fcitx5-frontend-gtk3 fcitx5-frontend-gtk4 fcitx5-frontend-qt5",
            "fcitx5 fcitx5-chinese-addons fcitx5-gtk fcitx5-qt",
            "fcitx5-im fcitx5-chinese-addons",
            "fcitx5 fcitx5-chinese-addons fcitx5-gtk3 fcitx5-gtk4 fcitx5-qt5",
        )
    );
    items.push(EnvItemStatus {
        id: "env-fcitx5".to_string(),
        name_zh: "中文输入法（Fcitx5 + 中文拼音）".to_string(),
        name_en: "Chinese Input Method (Fcitx5)".to_string(),
        desc_zh: "安装 Fcitx5 及中文拼音引擎，并按 Wayland / X11 自动写入安全环境变量配置。".to_string(),
        desc_en: "Install Fcitx5 with Chinese Pinyin addons and write Wayland-safe environment.d configuration.".to_string(),
        category: EnvCategory::SystemEssentials,
        mode: EnvMode::OneClick,
        installed: fcitx5_ver.is_some(),
        detected_version: fcitx5_ver,
        command_preview: fcitx5_cmd,
        docs_url: "https://fcitx-im.org/wiki/Using_Fcitx_5_on_Wayland".to_string(),
        post_note_zh: Some(
            "注销并重新登录后生效。KDE Plasma 6 Wayland 请在「系统设置 → 虚拟键盘」中选择 Fcitx 5。".to_string(),
        ),
        post_note_en: Some(
            "Log out and back in to apply. On KDE Plasma 6 Wayland, select Fcitx 5 in System Settings -> Virtual Keyboard.".to_string(),
        ),
    });

    // 2. env-cjk-fonts
    let (cjk_installed, cjk_ver) = probe_cjk_fonts();
    let cjk_cmd = format!(
        "{} && fc-cache -fv",
        pkg_preview(
            caps,
            "fonts-noto-cjk fonts-noto-color-emoji",
            "google-noto-sans-cjk-ttc-fonts google-noto-emoji-color-fonts",
            "noto-fonts-cjk noto-fonts-emoji",
            "noto-sans-cjk-fonts noto-coloremoji-fonts",
        )
    );
    items.push(EnvItemStatus {
        id: "env-cjk-fonts".to_string(),
        name_zh: "高清中文字体 & Emoji".to_string(),
        name_en: "CJK & Emoji Fonts".to_string(),
        desc_zh: "安装 Noto Sans CJK 思源黑体与 Noto Color Emoji 彩色表情字体并刷新字体缓存。"
            .to_string(),
        desc_en:
            "Install Noto Sans CJK and Noto Color Emoji fonts and refresh the fontconfig cache."
                .to_string(),
        category: EnvCategory::SystemEssentials,
        mode: EnvMode::OneClick,
        installed: cjk_installed,
        detected_version: cjk_ver,
        command_preview: cjk_cmd,
        docs_url: "https://fonts.google.com/noto/specimen/Noto+Sans+SC".to_string(),
        post_note_zh: Some("字体缓存刷新后，重启正在运行的应用即可生效。".to_string()),
        post_note_en: Some(
            "Restart running apps after font cache refresh to pick up new fonts.".to_string(),
        ),
    });

    // 3. env-flatpak
    let flatpak_installed = caps.has_flatpak && caps.has_flathub_remote;
    let flatpak_ver = if caps.has_flatpak {
        let ver = probe_version("flatpak", &["--version"]).unwrap_or_else(|| "flatpak".to_string());
        if caps.has_flathub_remote {
            Some(format!("{ver} (Flathub)"))
        } else {
            Some(format!("{ver} (Flathub remote missing)"))
        }
    } else {
        None
    };
    let flatpak_cmd = if caps.has_flatpak {
        "flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo".to_string()
    } else {
        format!(
            "{} && flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo",
            pkg_preview(caps, "flatpak", "flatpak", "flatpak", "flatpak")
        )
    };
    items.push(EnvItemStatus {
        id: "env-flatpak".to_string(),
        name_zh: "Flatpak + Flathub 商店源".to_string(),
        name_en: "Flatpak + Flathub Remote".to_string(),
        desc_zh: "启用跨发行版 Flatpak 应用沙箱并添加官方 Flathub 用户级软件源。".to_string(),
        desc_en: "Install Flatpak cross-distro runtime and configure the official user-level Flathub remote.".to_string(),
        category: EnvCategory::SystemEssentials,
        mode: EnvMode::OneClick,
        installed: flatpak_installed,
        detected_version: flatpak_ver,
        command_preview: flatpak_cmd,
        docs_url: "https://flathub.org/setup".to_string(),
        post_note_zh: Some("配置完成后可直接在软件市场一键安装 Flathub 应用。".to_string()),
        post_note_en: Some("Once configured, you can install Flathub apps directly from Coolview Market.".to_string()),
    });

    // 4. env-fuse2
    let (fuse2_installed, fuse2_ver) = probe_fuse2();
    let fuse2_cmd = match caps.pkg_manager {
        PkgManager::Apt => {
            let prefix = if caps.has_pkexec { "pkexec " } else { "sudo " };
            format!(
                "{prefix}sh -c \"apt-get update && (apt-get install -y libfuse2t64 || apt-get install -y libfuse2)\""
            )
        }
        _ => pkg_preview(caps, "libfuse2t64", "fuse fuse-libs", "fuse2", "libfuse2"),
    };
    items.push(EnvItemStatus {
        id: "env-fuse2".to_string(),
        name_zh: "AppImage 运行支持 (FUSE2)".to_string(),
        name_en: "AppImage Support (FUSE2)".to_string(),
        desc_zh: "安装 libfuse.so.2 运行时库，解决 Ubuntu 24.04+ 等系统无法直接运行 AppImage 的问题。".to_string(),
        desc_en: "Install libfuse.so.2 so AppImage applications launch smoothly across modern Linux distros.".to_string(),
        category: EnvCategory::SystemEssentials,
        mode: EnvMode::OneClick,
        installed: fuse2_installed,
        detected_version: fuse2_ver,
        command_preview: fuse2_cmd,
        docs_url: "https://docs.appimage.org/user-guide/troubleshooting/fuse.html".to_string(),
        post_note_zh: None,
        post_note_en: None,
    });

    // 5. env-ffmpeg
    let ffmpeg_ver = probe_version("ffmpeg", &["-version"]);
    let ffmpeg_cmd = pkg_preview(caps, "ffmpeg", "ffmpeg-free", "ffmpeg", "ffmpeg");
    items.push(EnvItemStatus {
        id: "env-ffmpeg".to_string(),
        name_zh: "音视频解码器 (FFmpeg)".to_string(),
        name_en: "Media Codecs (FFmpeg)".to_string(),
        desc_zh: "安装系统级 FFmpeg 编解码器套件，支持 H.264/HEVC/AV1 播放与转码。".to_string(),
        desc_en: "Install the system FFmpeg multimedia framework for playback, streaming, and transcoding.".to_string(),
        category: EnvCategory::SystemEssentials,
        mode: EnvMode::OneClick,
        installed: ffmpeg_ver.is_some(),
        detected_version: ffmpeg_ver,
        command_preview: ffmpeg_cmd,
        docs_url: "https://ffmpeg.org/documentation.html".to_string(),
        post_note_zh: None,
        post_note_en: None,
    });

    // 6. env-build-tools
    let gcc_ver = probe_version("gcc", &["--version"]);
    let git_ver = probe_version("git", &["--version"]);
    let build_installed = gcc_ver.is_some() && git_ver.is_some();
    let build_ver = match (gcc_ver, git_ver) {
        (Some(gcc), Some(git)) => Some(format!("{gcc} | {git}")),
        (Some(gcc), None) => Some(format!("{gcc} (git missing)")),
        (None, Some(git)) => Some(format!("{git} (gcc missing)")),
        (None, None) => None,
    };
    let build_cmd = pkg_preview(
        caps,
        "build-essential cmake git curl",
        "gcc gcc-c++ make cmake git curl",
        "base-devel cmake git curl",
        "gcc gcc-c++ make cmake git curl",
    );
    items.push(EnvItemStatus {
        id: "env-build-tools".to_string(),
        name_zh: "C/C++ 基础编译工具链".to_string(),
        name_en: "C/C++ Build Toolchain".to_string(),
        desc_zh: "安装 GCC/G++、Make、CMake、Git 与 curl，作为绝大多数源码编译的前置依赖。"
            .to_string(),
        desc_en: "Install GCC/G++, Make, CMake, Git, and curl required for native compilation."
            .to_string(),
        category: EnvCategory::SystemEssentials,
        mode: EnvMode::OneClick,
        installed: build_installed,
        detected_version: build_ver,
        command_preview: build_cmd,
        docs_url: "https://gcc.gnu.org/onlinedocs/".to_string(),
        post_note_zh: None,
        post_note_en: None,
    });

    // 7. sys-appimage-fuse
    let (sys_fuse2_installed, sys_fuse2_ver) = probe_fuse2();
    let sys_fuse2_cmd = match caps.pkg_manager {
        PkgManager::Apt => {
            let prefix = if caps.has_pkexec { "pkexec " } else { "sudo " };
            format!(
                "{prefix}sh -c \"apt-get update && (apt-get install -y libfuse2t64 || apt-get install -y libfuse2)\""
            )
        }
        _ => pkg_preview(caps, "libfuse2t64", "fuse fuse-libs", "fuse2", "libfuse2"),
    };
    items.push(EnvItemStatus {
        id: "sys-appimage-fuse".to_string(),
        name_zh: "AppImage 运行支持 (FUSE 2)".to_string(),
        name_en: "AppImage Runtime (FUSE 2)".to_string(),
        desc_zh: "修复 Ubuntu 22.04/24.04 等发行版双击 AppImage 无反应问题，自动补齐 libfuse2 / fuse2 运行库。".to_string(),
        desc_en: "Fixes AppImage launch failures on Ubuntu 22.04/24.04 and other distros by installing libfuse2 / fuse2.".to_string(),
        category: EnvCategory::SystemEssentials,
        mode: EnvMode::OneClick,
        installed: sys_fuse2_installed,
        detected_version: sys_fuse2_ver,
        command_preview: sys_fuse2_cmd,
        docs_url: "https://docs.appimage.org/user-guide/troubleshooting/fuse.html".to_string(),
        post_note_zh: None,
        post_note_en: None,
    });

    // 8. sys-dualboot-clock
    let (dualboot_clock_installed, dualboot_clock_ver) = probe_local_rtc();
    let dualboot_clock_cmd = if caps.has_pkexec {
        "timedatectl set-local-rtc 1 --adjust-system-clock || pkexec timedatectl set-local-rtc 1 --adjust-system-clock"
            .to_string()
    } else {
        "timedatectl set-local-rtc 1 --adjust-system-clock || sudo timedatectl set-local-rtc 1 --adjust-system-clock"
            .to_string()
    };
    items.push(EnvItemStatus {
        id: "sys-dualboot-clock".to_string(),
        name_zh: "双系统时间差修复 (Local RTC)".to_string(),
        name_en: "Dual-Boot Clock Fix (Local RTC)".to_string(),
        desc_zh: "解决 Windows 与 Linux 双系统切换后系统时钟相差 8 小时的经典问题（将硬件 RTC 设为本地时间）。".to_string(),
        desc_en: "Fixes the 8-hour clock skew when dual-booting Windows and Linux by setting hardware RTC to local time.".to_string(),
        category: EnvCategory::SystemEssentials,
        mode: EnvMode::OneClick,
        installed: dualboot_clock_installed,
        detected_version: dualboot_clock_ver,
        command_preview: dualboot_clock_cmd,
        docs_url: "https://wiki.archlinux.org/title/System_time#UTC_in_Microsoft_Windows".to_string(),
        post_note_zh: Some("已将硬件 RTC 设为本地时间；重启切换 Windows 后系统时钟将保持一致。".to_string()),
        post_note_en: Some("Hardware RTC is now set to local time; Windows and Linux clocks will stay in sync across reboots.".to_string()),
    });

    // 9. sys-refresh-caches
    items.push(EnvItemStatus {
        id: "sys-refresh-caches".to_string(),
        name_zh: "刷新桌面图标与字体缓存".to_string(),
        name_en: "Refresh Icon & Font Caches".to_string(),
        desc_zh: "一键重建 Fontconfig 字体缓存、桌面启动器数据库与图标主题缓存，解决新装字体/应用图标不生效。".to_string(),
        desc_en: "Rebuilds Fontconfig, desktop launcher, and icon theme caches to fix missing app icons or newly added fonts.".to_string(),
        category: EnvCategory::SystemEssentials,
        mode: EnvMode::OneClick,
        installed: false,
        detected_version: None,
        command_preview: "fc-cache -f && (update-desktop-database \"$HOME/.local/share/applications\" 2>/dev/null || true) && (gtk-update-icon-cache -f -t \"$HOME/.local/share/icons/hicolor\" 2>/dev/null || true)".to_string(),
        docs_url: "https://specifications.freedesktop.org/icon-theme-spec/latest/".to_string(),
        post_note_zh: Some("无需管理员权限，安装新字体或桌面应用后可随时重复运行。".to_string()),
        post_note_en: Some("No sudo required; safe to re-run anytime after adding new fonts or desktop apps.".to_string()),
    });

    // =========================================================================
    // 2. LanguageRuntimes (11 items, EnvMode::OneClick)
    // =========================================================================

    // 7. lang-rust
    let rust_ver = probe_version("rustc", &["--version"]);
    items.push(EnvItemStatus {
        id: "lang-rust".to_string(),
        name_zh: "Rust (rustup)".to_string(),
        name_en: "Rust (rustup)".to_string(),
        desc_zh: "通过官方 rustup 安装最新稳定版 Rust 编译器与 Cargo 包管理器。".to_string(),
        desc_en: "Install the latest stable Rust toolchain and Cargo via official rustup.".to_string(),
        category: EnvCategory::LanguageRuntimes,
        mode: EnvMode::OneClick,
        installed: rust_ver.is_some(),
        detected_version: rust_ver,
        command_preview: "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y".to_string(),
        docs_url: "https://rustup.rs/".to_string(),
        post_note_zh: Some("已写入 ~/.config/environment.d/coolview-devtools.conf；新开终端即可使用 cargo。".to_string()),
        post_note_en: Some("Updated ~/.config/environment.d/coolview-devtools.conf; open a new terminal to use cargo.".to_string()),
    });

    // 8. lang-node
    let node_ver = probe_version("node", &["-v"]);
    items.push(EnvItemStatus {
        id: "lang-node".to_string(),
        name_zh: "Node.js & npm".to_string(),
        name_en: "Node.js & npm".to_string(),
        desc_zh: "安装系统 Node.js 运行时与 npm 包管理器，支持前端开发与 CLI 工具安装。"
            .to_string(),
        desc_en: "Install Node.js runtime and npm package manager for JS/TS apps and CLI tools."
            .to_string(),
        category: EnvCategory::LanguageRuntimes,
        mode: EnvMode::OneClick,
        installed: node_ver.is_some(),
        detected_version: node_ver,
        command_preview: pkg_preview(caps, "nodejs npm", "nodejs npm", "nodejs npm", "nodejs npm"),
        docs_url: "https://nodejs.org/en/download".to_string(),
        post_note_zh: None,
        post_note_en: None,
    });

    // 9. lang-python-uv
    let uv_ver = probe_version("uv", &["--version"]);
    let py_ver = probe_version("python3", &["--version"]);
    let py_uv_installed = uv_ver.is_some();
    let py_uv_ver = match (uv_ver, py_ver) {
        (Some(uv), Some(py)) => Some(format!("{uv} | {py}")),
        (Some(uv), None) => Some(uv),
        (None, Some(py)) => Some(format!("{py} (uv missing)")),
        (None, None) => None,
    };
    items.push(EnvItemStatus {
        id: "lang-python-uv".to_string(),
        name_zh: "Python + uv".to_string(),
        name_en: "Python + uv".to_string(),
        desc_zh: "安装极速 Python 包与虚拟环境管理器 uv（兼容 pip 与独立 Python 版本管理）。"
            .to_string(),
        desc_en:
            "Install Astral uv for ultra-fast Python version, virtualenv, and tool management."
                .to_string(),
        category: EnvCategory::LanguageRuntimes,
        mode: EnvMode::OneClick,
        installed: py_uv_installed,
        detected_version: py_uv_ver,
        command_preview: "curl -LsSf https://astral.sh/uv/install.sh | sh".to_string(),
        docs_url: "https://docs.astral.sh/uv/".to_string(),
        post_note_zh: Some(
            "可使用 `uv python install 3.12` 快速安装任意 Python 版本。".to_string(),
        ),
        post_note_en: Some(
            "Run `uv python install 3.12` anytime to provision managed Python interpreters."
                .to_string(),
        ),
    });

    // 10. lang-go
    let go_ver = probe_version("go", &["version"]);
    items.push(EnvItemStatus {
        id: "lang-go".to_string(),
        name_zh: "Go (Golang)".to_string(),
        name_en: "Go (Golang)".to_string(),
        desc_zh: "安装 Go 语言编译器与标准工具链，适合云原生与高性能后端开发。".to_string(),
        desc_en: "Install the Go compiler and toolchain for cloud-native and systems development."
            .to_string(),
        category: EnvCategory::LanguageRuntimes,
        mode: EnvMode::OneClick,
        installed: go_ver.is_some(),
        detected_version: go_ver,
        command_preview: pkg_preview(caps, "golang-go", "golang", "go", "go"),
        docs_url: "https://go.dev/doc/install".to_string(),
        post_note_zh: None,
        post_note_en: None,
    });

    // 11. lang-java
    let java_ver = probe_version("java", &["-version"]);
    items.push(EnvItemStatus {
        id: "lang-java".to_string(),
        name_zh: "Java (OpenJDK 21 LTS)".to_string(),
        name_en: "Java (OpenJDK 21 LTS)".to_string(),
        desc_zh: "安装 OpenJDK 21 长期支持版开发套件（含 javac、jar 与 JVM）。".to_string(),
        desc_en: "Install OpenJDK 21 LTS Development Kit (javac, jar, and JVM).".to_string(),
        category: EnvCategory::LanguageRuntimes,
        mode: EnvMode::OneClick,
        installed: java_ver.is_some(),
        detected_version: java_ver,
        command_preview: pkg_preview(
            caps,
            "openjdk-21-jdk",
            "java-21-openjdk-devel",
            "jdk21-openjdk",
            "java-21-openjdk-devel",
        ),
        docs_url: "https://openjdk.org/projects/jdk/21/".to_string(),
        post_note_zh: None,
        post_note_en: None,
    });

    // 12. lang-flutter
    let flutter_ver = probe_version("flutter", &["--version"]);
    items.push(EnvItemStatus {
        id: "lang-flutter".to_string(),
        name_zh: "Flutter + Dart SDK".to_string(),
        name_en: "Flutter + Dart SDK".to_string(),
        desc_zh: "安装官方 Linux Flutter SDK 至 ~/.local/share/flutter 并自动写入环境 PATH。".to_string(),
        desc_en: "Install official Linux Flutter & Dart SDK into ~/.local/share/flutter and update environment.d PATH.".to_string(),
        category: EnvCategory::LanguageRuntimes,
        mode: EnvMode::OneClick,
        installed: flutter_ver.is_some(),
        detected_version: flutter_ver,
        command_preview: "git clone https://github.com/flutter/flutter.git -b stable --depth 1 ~/.local/share/flutter && update coolview-devtools.conf".to_string(),
        docs_url: "https://docs.flutter.dev/get-started/install/linux".to_string(),
        post_note_zh: Some("安装后可运行 `flutter doctor` 检查 Linux 桌面与 Android 构建依赖。".to_string()),
        post_note_en: Some("Run `flutter doctor` afterwards to verify Linux desktop or Android build dependencies.".to_string()),
    });

    // 13. lang-kotlin
    let kotlin_ver = probe_version("kotlinc", &["-version"]);
    let kotlin_cmd = match caps.pkg_manager {
        PkgManager::Pacman => pkg_preview(caps, "kotlin", "kotlin", "kotlin", "kotlin"),
        _ => "Install official Kotlin compiler release into ~/.local/share/kotlin".to_string(),
    };
    items.push(EnvItemStatus {
        id: "lang-kotlin".to_string(),
        name_zh: "Kotlin (kotlinc)".to_string(),
        name_en: "Kotlin (kotlinc)".to_string(),
        desc_zh: "安装 Kotlin 命令行编译器（kotlinc），需配合 OpenJDK 使用。".to_string(),
        desc_en:
            "Install the Kotlin command-line compiler (kotlinc) for JVM and multiplatform projects."
                .to_string(),
        category: EnvCategory::LanguageRuntimes,
        mode: EnvMode::OneClick,
        installed: kotlin_ver.is_some(),
        detected_version: kotlin_ver,
        command_preview: kotlin_cmd,
        docs_url: "https://kotlinlang.org/docs/command-line.html".to_string(),
        post_note_zh: Some("如尚未安装 Java，请先一键安装 OpenJDK 21 LTS。".to_string()),
        post_note_en: Some(
            "Install OpenJDK 21 LTS first if Java is not yet installed.".to_string(),
        ),
    });

    // 14. lang-dotnet
    let dotnet_ver = probe_version("dotnet", &["--version"]);
    items.push(EnvItemStatus {
        id: "lang-dotnet".to_string(),
        name_zh: "C# / .NET SDK".to_string(),
        name_en: "C# / .NET SDK".to_string(),
        desc_zh: "使用微软官方脚本安装 .NET LTS SDK 至 ~/.dotnet 并配置 DOTNET_ROOT。".to_string(),
        desc_en: "Install .NET LTS SDK into ~/.dotnet using Microsoft's official script and configure DOTNET_ROOT.".to_string(),
        category: EnvCategory::LanguageRuntimes,
        mode: EnvMode::OneClick,
        installed: dotnet_ver.is_some(),
        detected_version: dotnet_ver,
        command_preview: "curl -sSL https://dot.net/v1/dotnet-install.sh | bash -s -- --channel LTS --install-dir ~/.dotnet".to_string(),
        docs_url: "https://learn.microsoft.com/dotnet/core/install/linux".to_string(),
        post_note_zh: Some("已写入 DOTNET_ROOT 与 PATH 至 ~/.config/environment.d/coolview-devtools.conf。".to_string()),
        post_note_en: Some("Configured DOTNET_ROOT and PATH in ~/.config/environment.d/coolview-devtools.conf.".to_string()),
    });

    // 15. lang-bun
    let bun_ver = probe_version("bun", &["--version"]);
    items.push(EnvItemStatus {
        id: "lang-bun".to_string(),
        name_zh: "Bun (JS/TS Runtime)".to_string(),
        name_en: "Bun (JS/TS Runtime)".to_string(),
        desc_zh: "安装一体化高性能 JavaScript/TypeScript 运行时、打包器与包管理器 Bun。"
            .to_string(),
        desc_en:
            "Install Bun all-in-one JavaScript/TypeScript runtime, bundler, and package manager."
                .to_string(),
        category: EnvCategory::LanguageRuntimes,
        mode: EnvMode::OneClick,
        installed: bun_ver.is_some(),
        detected_version: bun_ver,
        command_preview: "curl -fsSL https://bun.sh/install | bash".to_string(),
        docs_url: "https://bun.sh/docs/installation".to_string(),
        post_note_zh: Some(
            "已将 ~/.bun/bin 写入 ~/.config/environment.d/coolview-devtools.conf。".to_string(),
        ),
        post_note_en: Some(
            "Added ~/.bun/bin to ~/.config/environment.d/coolview-devtools.conf.".to_string(),
        ),
    });

    // 16. lang-zig
    let zig_ver = probe_version("zig", &["version"]);
    let zig_cmd = match caps.pkg_manager {
        PkgManager::Pacman | PkgManager::Dnf | PkgManager::Zypper => {
            pkg_preview(caps, "zig", "zig", "zig", "zig")
        }
        PkgManager::Apt | PkgManager::Unknown => {
            "Download official Zig Linux tarball into ~/.local/share/zig".to_string()
        }
    };
    items.push(EnvItemStatus {
        id: "lang-zig".to_string(),
        name_zh: "Zig".to_string(),
        name_en: "Zig".to_string(),
        desc_zh: "安装 Zig 系统编程语言编译器与内置 C/C++ 交叉编译工具链。".to_string(),
        desc_en:
            "Install the Zig systems programming language compiler and cross-compilation toolchain."
                .to_string(),
        category: EnvCategory::LanguageRuntimes,
        mode: EnvMode::OneClick,
        installed: zig_ver.is_some(),
        detected_version: zig_ver,
        command_preview: zig_cmd,
        docs_url: "https://ziglang.org/learn/getting-started/".to_string(),
        post_note_zh: None,
        post_note_en: None,
    });

    // 17. lang-containers
    let docker_ver = probe_version("docker", &["--version"]);
    let podman_ver = probe_version("podman", &["--version"]);
    let container_installed = docker_ver.is_some() || podman_ver.is_some();
    let container_ver = match (docker_ver, podman_ver) {
        (Some(d), Some(p)) => Some(format!("{d} | {p}")),
        (Some(d), None) => Some(d),
        (None, Some(p)) => Some(p),
        (None, None) => None,
    };
    items.push(EnvItemStatus {
        id: "lang-containers".to_string(),
        name_zh: "Docker / Podman 容器引擎".to_string(),
        name_en: "Docker / Podman".to_string(),
        desc_zh: "安装无守护进程、免 root 权限的 Podman 容器引擎（与 Docker CLI 完全兼容）。".to_string(),
        desc_en: "Install rootless Podman container engine (Docker CLI compatible) across Linux distros.".to_string(),
        category: EnvCategory::LanguageRuntimes,
        mode: EnvMode::OneClick,
        installed: container_installed,
        detected_version: container_ver,
        command_preview: pkg_preview(caps, "podman", "podman", "podman", "podman"),
        docs_url: "https://podman.io/docs/installation".to_string(),
        post_note_zh: Some("Podman 无需重启即可免 root 运行容器；如需 Docker Desktop 也可按官方文档安装。".to_string()),
        post_note_en: Some("Podman works rootless right away without rebooting or adding your user to the docker group.".to_string()),
    });

    // =========================================================================
    // 3. FrameworksGuided (8 items, EnvMode::GuidedManual)
    // =========================================================================

    // 18. fw-android
    let adb_ver = probe_version("adb", &["--version"]);
    items.push(EnvItemStatus {
        id: "fw-android".to_string(),
        name_zh: "Android SDK & ADB".to_string(),
        name_en: "Android SDK & ADB".to_string(),
        desc_zh: "检测 ADB 调试桥与 Android SDK；推荐通过 Android Studio 管理 SDK 与模拟器。".to_string(),
        desc_en: "Detects ADB & Android SDK; recommended to manage SDKs and emulators via Android Studio.".to_string(),
        category: EnvCategory::FrameworksGuided,
        mode: EnvMode::GuidedManual,
        installed: adb_ver.is_some(),
        detected_version: adb_ver,
        command_preview: pkg_preview(
            caps,
            "adb android-sdk-platform-tools",
            "android-tools",
            "android-tools",
            "android-tools",
        ),
        docs_url: "https://developer.android.com/studio/install#linux".to_string(),
        post_note_zh: Some("建议同时配置 ANDROID_HOME=~/Android/Sdk 及 udev 规则以支持真机调试。".to_string()),
        post_note_en: Some("Set ANDROID_HOME=~/Android/Sdk and configure udev rules for USB device debugging.".to_string()),
    });

    // 19. fw-gpu-compute
    let nvcc_ver = probe_version("nvcc", &["--version"]);
    let rocm_ver = probe_version("rocminfo", &[]).map(|_| "ROCm detected (rocminfo)".to_string());
    let gpu_installed = nvcc_ver.is_some() || rocm_ver.is_some();
    let gpu_ver = nvcc_ver.or(rocm_ver);
    items.push(EnvItemStatus {
        id: "fw-gpu-compute".to_string(),
        name_zh: "CUDA / ROCm (GPU 算力)".to_string(),
        name_en: "CUDA / ROCm (GPU Compute)".to_string(),
        desc_zh: "检测 NVIDIA CUDA (nvcc) 或 AMD ROCm (rocminfo) 算力驱动与工具包。".to_string(),
        desc_en: "Detects NVIDIA CUDA (nvcc) or AMD ROCm (rocminfo) compute toolkits.".to_string(),
        category: EnvCategory::FrameworksGuided,
        mode: EnvMode::GuidedManual,
        installed: gpu_installed,
        detected_version: gpu_ver,
        command_preview: "NVIDIA: https://developer.nvidia.com/cuda-downloads | AMD: https://rocm.docs.amd.com/".to_string(),
        docs_url: "https://developer.nvidia.com/cuda-downloads".to_string(),
        post_note_zh: Some("GPU 算力套件依赖内核驱动版本，建议按发行版官方文档手动安装。".to_string()),
        post_note_en: Some("GPU compute stacks depend closely on kernel drivers; follow your distro's official guide.".to_string()),
    });

    // 20. fw-tauri
    let tauri_ver = probe_version("pkg-config", &["--modversion", "webkit2gtk-4.1"]);
    items.push(EnvItemStatus {
        id: "fw-tauri".to_string(),
        name_zh: "Tauri / GTK 桌面开发依赖".to_string(),
        name_en: "Tauri / GTK Desktop Deps".to_string(),
        desc_zh: "检测 webkit2gtk-4.1 等 Tauri v2 / GTK Linux 桌面编译所需的系统开发头文件。".to_string(),
        desc_en: "Detects webkit2gtk-4.1 and GTK development headers required to build Tauri v2 Linux apps.".to_string(),
        category: EnvCategory::FrameworksGuided,
        mode: EnvMode::GuidedManual,
        installed: tauri_ver.is_some(),
        detected_version: tauri_ver.map(|v| format!("webkit2gtk-4.1 {v}")),
        command_preview: pkg_preview(
            caps,
            "libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf",
            "webkit2gtk4.1-devel openssl-devel curl wget file libappindicator-gtk3-devel librsvg2-devel",
            "webkit2gtk-4.1 base-devel curl wget file openssl appmenu-gtk-module libappindicator-gtk3 librsvg",
            "webkit2gtk3-soup2-devel libopenssl-devel librsvg-devel",
        ),
        docs_url: "https://v2.tauri.app/start/prerequisites/#linux".to_string(),
        post_note_zh: None,
        post_note_en: None,
    });

    // 21. fw-swift
    let swift_ver = probe_version("swift", &["--version"]);
    items.push(EnvItemStatus {
        id: "fw-swift".to_string(),
        name_zh: "Swift".to_string(),
        name_en: "Swift".to_string(),
        desc_zh: "检测 Swift 编译器，推荐使用官方 swiftly 工具按发行版安装对应工具链。".to_string(),
        desc_en:
            "Detects Swift toolchain; recommended to install via the official swiftly installer."
                .to_string(),
        category: EnvCategory::FrameworksGuided,
        mode: EnvMode::GuidedManual,
        installed: swift_ver.is_some(),
        detected_version: swift_ver,
        command_preview: "curl -L https://swiftlang.github.io/swiftly/swiftly-install.sh | bash"
            .to_string(),
        docs_url: "https://www.swift.org/install/linux/".to_string(),
        post_note_zh: None,
        post_note_en: None,
    });

    // 22. fw-ruby
    let ruby_ver = probe_version("ruby", &["-v"]);
    items.push(EnvItemStatus {
        id: "fw-ruby".to_string(),
        name_zh: "Ruby (mise / rbenv)".to_string(),
        name_en: "Ruby (mise / rbenv)".to_string(),
        desc_zh: "检测 Ruby 解释器，建议使用 mise 或 rbenv 管理多版本 Ruby 与 Bundler。"
            .to_string(),
        desc_en: "Detects Ruby interpreter; recommended to manage versions via mise or rbenv."
            .to_string(),
        category: EnvCategory::FrameworksGuided,
        mode: EnvMode::GuidedManual,
        installed: ruby_ver.is_some(),
        detected_version: ruby_ver,
        command_preview: "curl https://mise.run | sh && mise use -g ruby@latest".to_string(),
        docs_url: "https://mise.jdx.dev/lang/ruby.html".to_string(),
        post_note_zh: None,
        post_note_en: None,
    });

    // 23. fw-php
    let php_ver = probe_version("php", &["-v"]);
    items.push(EnvItemStatus {
        id: "fw-php".to_string(),
        name_zh: "PHP & Composer".to_string(),
        name_en: "PHP & Composer".to_string(),
        desc_zh: "检测 PHP CLI 运行时，支持按发行版安装 PHP 8.x 及 Composer 依赖管理器。"
            .to_string(),
        desc_en:
            "Detects PHP CLI runtime; install PHP 8.x and Composer via your distro or php.new."
                .to_string(),
        category: EnvCategory::FrameworksGuided,
        mode: EnvMode::GuidedManual,
        installed: php_ver.is_some(),
        detected_version: php_ver,
        command_preview: pkg_preview(
            caps,
            "php php-cli composer",
            "php php-cli composer",
            "php composer",
            "php8 composer",
        ),
        docs_url: "https://www.php.net/manual/en/install.unix.php".to_string(),
        post_note_zh: None,
        post_note_en: None,
    });

    // 24. fw-elixir
    let elixir_ver = probe_version("elixir", &["--version"]);
    items.push(EnvItemStatus {
        id: "fw-elixir".to_string(),
        name_zh: "Elixir & Erlang".to_string(),
        name_en: "Elixir & Erlang".to_string(),
        desc_zh: "检测 Elixir & Erlang/OTP 运行时，适合高并发 Phoenix 与分布式系统开发。"
            .to_string(),
        desc_en:
            "Detects Elixir & Erlang/OTP runtime for Phoenix and fault-tolerant distributed apps."
                .to_string(),
        category: EnvCategory::FrameworksGuided,
        mode: EnvMode::GuidedManual,
        installed: elixir_ver.is_some(),
        detected_version: elixir_ver,
        command_preview: pkg_preview(
            caps,
            "elixir erlang",
            "elixir erlang",
            "elixir erlang",
            "elixir erlang",
        ),
        docs_url: "https://elixir-lang.org/install.html#gnulinux".to_string(),
        post_note_zh: None,
        post_note_en: None,
    });

    // 25. fw-conda
    let pixi_ver = probe_version("pixi", &["--version"]);
    let conda_ver = probe_version("conda", &["--version"]);
    let conda_installed = pixi_ver.is_some() || conda_ver.is_some();
    let conda_detected = match (pixi_ver, conda_ver) {
        (Some(p), Some(c)) => Some(format!("{p} | {c}")),
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (None, None) => None,
    };
    items.push(EnvItemStatus {
        id: "fw-conda".to_string(),
        name_zh: "Conda / Pixi (AI / 数据科学)".to_string(),
        name_en: "Conda / Pixi (AI / Data Science)".to_string(),
        desc_zh: "检测 Pixi 或 Conda 科学计算环境管理器，支持 conda-forge 与 PyPI 混合依赖。"
            .to_string(),
        desc_en:
            "Detects Pixi or Conda scientific package managers for AI and data science workflows."
                .to_string(),
        category: EnvCategory::FrameworksGuided,
        mode: EnvMode::GuidedManual,
        installed: conda_installed,
        detected_version: conda_detected,
        command_preview: "curl -fsSL https://pixi.sh/install.sh | bash".to_string(),
        docs_url: "https://pixi.sh/latest/".to_string(),
        post_note_zh: None,
        post_note_en: None,
    });

    items
}

/// Runs a 1-click environment provisioning job with real-time line-by-line log streaming
/// and cooperative cancellation via [`CancelHandle`].
pub fn run_env_setup_streaming<F>(
    env_id: &str,
    caps: &HostCapabilities,
    cancel: &CancelHandle,
    mut on_log: F,
) -> Result<String, String>
where
    F: FnMut(String),
{
    if cancel.is_cancelled() {
        return Err("Cancelled before starting.".to_string());
    }

    let home =
        dirs::home_dir().ok_or_else(|| "Unable to determine user home directory.".to_string())?;

    match env_id {
        // =====================================================================
        // SystemEssentials (9 items)
        // =====================================================================
        "env-fcitx5" => {
            on_log("[coolview] Installing Fcitx5 + Chinese Pinyin addons...".to_string());
            let script = distro_pkg_script(
                caps,
                "apt-get update && apt-get install -y fcitx5 fcitx5-chinese-addons fcitx5-frontend-gtk3 fcitx5-frontend-gtk4 fcitx5-frontend-qt5",
                "dnf install -y fcitx5 fcitx5-chinese-addons fcitx5-gtk fcitx5-qt",
                "pacman -S --noconfirm --needed fcitx5-im fcitx5-chinese-addons",
                "zypper --non-interactive install fcitx5 fcitx5-chinese-addons fcitx5-gtk3 fcitx5-gtk4 fcitx5-qt5",
            )?;
            run_privileged_streaming(caps, &script, cancel, &mut on_log)?;

            let conf_path = write_fcitx5_env_conf(&caps.session_type, &home)?;
            on_log(format!(
                "[coolview] Wrote session-aware Fcitx5 env file ({}): {}",
                caps.session_type,
                conf_path.display()
            ));
            Ok(format!(
                "Fcitx5 installed and configured at {}",
                conf_path.display()
            ))
        }
        "env-cjk-fonts" => {
            on_log("[coolview] Installing Noto CJK & Emoji fonts...".to_string());
            let script = distro_pkg_script(
                caps,
                "apt-get update && apt-get install -y fonts-noto-cjk fonts-noto-color-emoji",
                "dnf install -y google-noto-sans-cjk-ttc-fonts google-noto-emoji-color-fonts",
                "pacman -S --noconfirm --needed noto-fonts-cjk noto-fonts-emoji",
                "zypper --non-interactive install noto-sans-cjk-fonts noto-coloremoji-fonts",
            )?;
            run_privileged_streaming(caps, &script, cancel, &mut on_log)?;
            on_log("[coolview] Refreshing font cache (fc-cache -fv)...".to_string());
            run_shell_streaming("fc-cache -fv", cancel, &mut on_log)?;
            Ok("CJK & Emoji fonts installed and font cache refreshed.".to_string())
        }
        "env-flatpak" => {
            if !caps.has_flatpak {
                on_log("[coolview] Installing Flatpak package...".to_string());
                let script = distro_pkg_script(
                    caps,
                    "apt-get update && apt-get install -y flatpak",
                    "dnf install -y flatpak",
                    "pacman -S --noconfirm --needed flatpak",
                    "zypper --non-interactive install flatpak",
                )?;
                run_privileged_streaming(caps, &script, cancel, &mut on_log)?;
            }
            on_log("[coolview] Adding user-level Flathub remote...".to_string());
            run_shell_streaming(
                "flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo",
                cancel,
                &mut on_log,
            )?;
            Ok("Flatpak and Flathub remote configured successfully.".to_string())
        }
        "env-fuse2" => {
            on_log(
                "[coolview] Installing FUSE2 (libfuse.so.2) for AppImage support...".to_string(),
            );
            let script = distro_pkg_script(
                caps,
                "apt-get update && (apt-get install -y libfuse2t64 || apt-get install -y libfuse2)",
                "dnf install -y fuse fuse-libs",
                "pacman -S --noconfirm --needed fuse2",
                "zypper --non-interactive install libfuse2",
            )?;
            run_privileged_streaming(caps, &script, cancel, &mut on_log)?;
            Ok("FUSE2 runtime installed successfully.".to_string())
        }
        "env-ffmpeg" => {
            on_log("[coolview] Installing FFmpeg media codecs...".to_string());
            let script = distro_pkg_script(
                caps,
                "apt-get update && apt-get install -y ffmpeg",
                "dnf install -y ffmpeg-free || dnf install -y ffmpeg",
                "pacman -S --noconfirm --needed ffmpeg",
                "zypper --non-interactive install ffmpeg",
            )?;
            run_privileged_streaming(caps, &script, cancel, &mut on_log)?;
            Ok("FFmpeg installed successfully.".to_string())
        }
        "env-build-tools" => {
            on_log("[coolview] Installing C/C++ build toolchain...".to_string());
            let script = distro_pkg_script(
                caps,
                "apt-get update && apt-get install -y build-essential cmake git curl",
                "dnf install -y gcc gcc-c++ make cmake git curl",
                "pacman -S --noconfirm --needed base-devel cmake git curl",
                "zypper --non-interactive install gcc gcc-c++ make cmake git curl",
            )?;
            run_privileged_streaming(caps, &script, cancel, &mut on_log)?;
            Ok("C/C++ build toolchain installed successfully.".to_string())
        }
        "sys-appimage-fuse" => {
            on_log(
                "[coolview] Installing FUSE 2 (libfuse2 / fuse2) for AppImage support..."
                    .to_string(),
            );
            let script = distro_pkg_script(
                caps,
                "apt-get update && (apt-get install -y libfuse2t64 || apt-get install -y libfuse2)",
                "dnf install -y fuse fuse-libs",
                "pacman -S --noconfirm --needed fuse2",
                "zypper --non-interactive install libfuse2",
            )?;
            run_privileged_streaming(caps, &script, cancel, &mut on_log)?;
            Ok("FUSE 2 runtime installed successfully.".to_string())
        }
        "sys-dualboot-clock" => {
            on_log(
                "[coolview] Configuring hardware RTC to local time for Windows dual-boot..."
                    .to_string(),
            );
            let script = if caps.has_pkexec {
                "timedatectl set-local-rtc 1 --adjust-system-clock || pkexec timedatectl set-local-rtc 1 --adjust-system-clock"
            } else {
                "timedatectl set-local-rtc 1 --adjust-system-clock || sudo timedatectl set-local-rtc 1 --adjust-system-clock"
            };
            run_shell_streaming(script, cancel, &mut on_log)?;
            Ok("Hardware RTC set to local time successfully.".to_string())
        }
        "sys-refresh-caches" => {
            on_log(
                "[coolview] Refreshing Fontconfig, desktop launcher, and icon theme caches..."
                    .to_string(),
            );
            run_shell_streaming(
                "fc-cache -f && (update-desktop-database \"$HOME/.local/share/applications\" 2>/dev/null || true) && (gtk-update-icon-cache -f -t \"$HOME/.local/share/icons/hicolor\" 2>/dev/null || true)",
                cancel,
                &mut on_log,
            )?;
            Ok("Desktop icon and font caches refreshed successfully.".to_string())
        }

        // =====================================================================
        // LanguageRuntimes (11 items)
        // =====================================================================
        "lang-rust" => {
            on_log("[coolview] Installing Rust via official rustup...".to_string());
            run_shell_streaming(
                "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y",
                cancel,
                &mut on_log,
            )?;
            let cargo_bin = home.join(".cargo").join("bin");
            let conf = write_devtools_env_conf(&home, &[&cargo_bin.to_string_lossy()], &[])?;
            on_log(format!("[coolview] Updated {}", conf.display()));
            Ok("Rust toolchain installed via rustup.".to_string())
        }
        "lang-node" => {
            on_log("[coolview] Installing Node.js & npm...".to_string());
            let script = distro_pkg_script(
                caps,
                "apt-get update && apt-get install -y nodejs npm",
                "dnf install -y nodejs npm",
                "pacman -S --noconfirm --needed nodejs npm",
                "zypper --non-interactive install nodejs npm",
            )?;
            run_privileged_streaming(caps, &script, cancel, &mut on_log)?;
            Ok("Node.js & npm installed successfully.".to_string())
        }
        "lang-python-uv" => {
            on_log("[coolview] Installing Astral uv...".to_string());
            run_shell_streaming(
                "curl -LsSf https://astral.sh/uv/install.sh | sh",
                cancel,
                &mut on_log,
            )?;
            let local_bin = home.join(".local").join("bin");
            let conf = write_devtools_env_conf(&home, &[&local_bin.to_string_lossy()], &[])?;
            on_log(format!("[coolview] Updated {}", conf.display()));
            Ok("uv installed successfully.".to_string())
        }
        "lang-go" => {
            on_log("[coolview] Installing Go (Golang)...".to_string());
            let script = distro_pkg_script(
                caps,
                "apt-get update && apt-get install -y golang-go",
                "dnf install -y golang",
                "pacman -S --noconfirm --needed go",
                "zypper --non-interactive install go",
            )?;
            run_privileged_streaming(caps, &script, cancel, &mut on_log)?;
            Ok("Go installed successfully.".to_string())
        }
        "lang-java" => {
            on_log("[coolview] Installing OpenJDK 21 LTS...".to_string());
            let script = distro_pkg_script(
                caps,
                "apt-get update && apt-get install -y openjdk-21-jdk",
                "dnf install -y java-21-openjdk-devel",
                "pacman -S --noconfirm --needed jdk21-openjdk",
                "zypper --non-interactive install java-21-openjdk-devel",
            )?;
            run_privileged_streaming(caps, &script, cancel, &mut on_log)?;
            Ok("OpenJDK 21 LTS installed successfully.".to_string())
        }
        "lang-flutter" => {
            on_log(
                "[coolview] Installing official Linux Flutter SDK into ~/.local/share/flutter..."
                    .to_string(),
            );
            let flutter_dir = home.join(".local").join("share").join("flutter");
            let flutter_bin = flutter_dir.join("bin");
            let script = format!(
                "set -euo pipefail\n\
                 mkdir -p \"$HOME/.local/share\"\n\
                 if [ -d \"{dir}/.git\" ]; then\n\
                   git -C \"{dir}\" pull --ff-only\n\
                 else\n\
                   git clone https://github.com/flutter/flutter.git -b stable --depth 1 \"{dir}\"\n\
                 fi\n\
                 \"{bin}/flutter\" --version",
                dir = flutter_dir.display(),
                bin = flutter_bin.display(),
            );
            run_shell_streaming(&script, cancel, &mut on_log)?;
            let conf = write_devtools_env_conf(&home, &[&flutter_bin.to_string_lossy()], &[])?;
            on_log(format!("[coolview] Updated {}", conf.display()));
            Ok(format!(
                "Flutter SDK installed at {} and PATH updated in {}",
                flutter_dir.display(),
                conf.display()
            ))
        }
        "lang-kotlin" => {
            if caps.pkg_manager == PkgManager::Pacman {
                on_log("[coolview] Installing Kotlin compiler via pacman...".to_string());
                run_privileged_streaming(
                    caps,
                    "pacman -S --noconfirm --needed kotlin",
                    cancel,
                    &mut on_log,
                )?;
                Ok("Kotlin compiler installed via pacman.".to_string())
            } else {
                on_log(
                    "[coolview] Installing official Kotlin compiler into ~/.local/share/kotlin..."
                        .to_string(),
                );
                let kotlin_dir = home.join(".local").join("share").join("kotlin");
                let kotlin_bin = kotlin_dir.join("bin");
                let script = format!(
                    "set -euo pipefail\n\
                     TMP_ZIP=\"$(mktemp /tmp/kotlin-compiler-XXXXXX.zip)\"\n\
                     trap 'rm -f \"$TMP_ZIP\"' EXIT\n\
                     URL=\"$(curl -fsSL https://api.github.com/repos/JetBrains/kotlin/releases/latest | grep -oE 'https://[^\"]+kotlin-compiler-[0-9.]+\\.zip' | head -n 1)\"\n\
                     if [ -z \"$URL\" ]; then echo 'Failed to resolve Kotlin compiler download URL' >&2; exit 1; fi\n\
                     echo \"Downloading $URL\"\n\
                     curl -fL \"$URL\" -o \"$TMP_ZIP\"\n\
                     rm -rf \"{dir}\" \"$HOME/.local/share/kotlinc\"\n\
                     mkdir -p \"$HOME/.local/share\"\n\
                     unzip -q \"$TMP_ZIP\" -d \"$HOME/.local/share\"\n\
                     mv \"$HOME/.local/share/kotlinc\" \"{dir}\"\n\
                     \"{bin}/kotlinc\" -version",
                    dir = kotlin_dir.display(),
                    bin = kotlin_bin.display(),
                );
                run_shell_streaming(&script, cancel, &mut on_log)?;
                let conf = write_devtools_env_conf(&home, &[&kotlin_bin.to_string_lossy()], &[])?;
                on_log(format!("[coolview] Updated {}", conf.display()));
                Ok(format!(
                    "Kotlin compiler installed at {}",
                    kotlin_dir.display()
                ))
            }
        }
        "lang-dotnet" => {
            on_log("[coolview] Installing .NET LTS SDK into ~/.dotnet...".to_string());
            let dotnet_dir = home.join(".dotnet");
            let script = format!(
                "set -euo pipefail\n\
                 curl -sSL https://dot.net/v1/dotnet-install.sh | bash -s -- --channel LTS --install-dir \"{dir}\"\n\
                 \"{dir}/dotnet\" --version",
                dir = dotnet_dir.display(),
            );
            run_shell_streaming(&script, cancel, &mut on_log)?;
            let dotnet_str = dotnet_dir.to_string_lossy().into_owned();
            let conf =
                write_devtools_env_conf(&home, &[&dotnet_str], &[("DOTNET_ROOT", &dotnet_str)])?;
            on_log(format!("[coolview] Updated {}", conf.display()));
            Ok(format!(
                ".NET LTS SDK installed at {}",
                dotnet_dir.display()
            ))
        }
        "lang-bun" => {
            on_log("[coolview] Installing Bun runtime...".to_string());
            run_shell_streaming(
                "curl -fsSL https://bun.sh/install | bash",
                cancel,
                &mut on_log,
            )?;
            let bun_bin = home.join(".bun").join("bin");
            let conf = write_devtools_env_conf(&home, &[&bun_bin.to_string_lossy()], &[])?;
            on_log(format!("[coolview] Updated {}", conf.display()));
            Ok("Bun installed successfully.".to_string())
        }
        "lang-zig" => {
            match caps.pkg_manager {
                PkgManager::Pacman => {
                    on_log("[coolview] Installing Zig via pacman...".to_string());
                    run_privileged_streaming(
                        caps,
                        "pacman -S --noconfirm --needed zig",
                        cancel,
                        &mut on_log,
                    )?;
                    Ok("Zig installed via pacman.".to_string())
                }
                PkgManager::Dnf => {
                    on_log("[coolview] Installing Zig via dnf...".to_string());
                    run_privileged_streaming(caps, "dnf install -y zig", cancel, &mut on_log)?;
                    Ok("Zig installed via dnf.".to_string())
                }
                PkgManager::Zypper => {
                    on_log("[coolview] Installing Zig via zypper...".to_string());
                    run_privileged_streaming(
                        caps,
                        "zypper --non-interactive install zig",
                        cancel,
                        &mut on_log,
                    )?;
                    Ok("Zig installed via zypper.".to_string())
                }
                PkgManager::Apt | PkgManager::Unknown => {
                    on_log("[coolview] Installing official Zig Linux tarball into ~/.local/share/zig...".to_string());
                    let zig_arch = match caps.arch {
                        CpuArch::X86_64 => "x86_64-linux",
                        CpuArch::Aarch64 => "aarch64-linux",
                        CpuArch::Other => {
                            return Err(format!(
                                "Unsupported CPU architecture for automated Zig tarball install: {}",
                                caps.arch.as_str()
                            ));
                        }
                    };
                    let zig_dir = home.join(".local").join("share").join("zig");
                    let script = format!(
                        "set -euo pipefail\n\
                     TMP_TAR=\"$(mktemp /tmp/zig-XXXXXX.tar.xz)\"\n\
                     trap 'rm -f \"$TMP_TAR\"' EXIT\n\
                     URL=\"$(curl -fsSL https://ziglang.org/download/index.json | grep -oE 'https://ziglang\\.org/download/[0-9.]+/zig-linux-{arch}-[0-9.]+\\.tar\\.xz|https://ziglang\\.org/download/[0-9.]+/zig-{arch}-[0-9.]+\\.tar\\.xz' | head -n 1)\"\n\
                     if [ -z \"$URL\" ]; then echo 'Failed to resolve Zig download URL' >&2; exit 1; fi\n\
                     echo \"Downloading $URL\"\n\
                     curl -fL \"$URL\" -o \"$TMP_TAR\"\n\
                     rm -rf \"{dir}\"\n\
                     mkdir -p \"{dir}\"\n\
                     tar -xJf \"$TMP_TAR\" --strip-components=1 -C \"{dir}\"\n\
                     \"{dir}/zig\" version",
                        arch = zig_arch,
                        dir = zig_dir.display(),
                    );
                    run_shell_streaming(&script, cancel, &mut on_log)?;
                    let conf = write_devtools_env_conf(&home, &[&zig_dir.to_string_lossy()], &[])?;
                    on_log(format!("[coolview] Updated {}", conf.display()));
                    Ok(format!("Zig installed at {}", zig_dir.display()))
                }
            }
        }
        "lang-containers" => {
            on_log("[coolview] Installing Podman rootless container engine...".to_string());
            let script = distro_pkg_script(
                caps,
                "apt-get update && apt-get install -y podman",
                "dnf install -y podman",
                "pacman -S --noconfirm --needed podman",
                "zypper --non-interactive install podman",
            )?;
            run_privileged_streaming(caps, &script, cancel, &mut on_log)?;
            Ok("Podman installed successfully.".to_string())
        }

        // =====================================================================
        // FrameworksGuided (8 items) — politely refuse 1-click auto-execution
        // =====================================================================
        "fw-android" | "fw-gpu-compute" | "fw-tauri" | "fw-swift" | "fw-ruby" | "fw-php"
        | "fw-elixir" | "fw-conda" => Err(format!(
            "'{env_id}' is a guided manual environment item. Please copy the recommended command or open the official documentation link to configure it safely for your system."
        )),

        _ => Err(format!("Unknown environment setup item: '{env_id}'")),
    }
}

fn distro_pkg_script(
    caps: &HostCapabilities,
    apt: &str,
    dnf: &str,
    pacman: &str,
    zypper: &str,
) -> Result<String, String> {
    match caps.pkg_manager {
        PkgManager::Apt => Ok(apt.to_string()),
        PkgManager::Dnf => Ok(dnf.to_string()),
        PkgManager::Pacman => Ok(pacman.to_string()),
        PkgManager::Zypper => Ok(zypper.to_string()),
        PkgManager::Unknown => Err(format!(
            "Unsupported package manager on distro '{}'. Please install required packages manually.",
            caps.distro_id
        )),
    }
}

fn run_privileged_streaming<F>(
    caps: &HostCapabilities,
    script: &str,
    cancel: &CancelHandle,
    on_log: &mut F,
) -> Result<(), String>
where
    F: FnMut(String),
{
    let mut cmd = if caps.has_pkexec {
        let mut c = env_command("pkexec");
        c.args(["env", "DEBIAN_FRONTEND=noninteractive", "sh", "-c", script]);
        c
    } else {
        let mut c = env_command("sudo");
        c.args(["env", "DEBIAN_FRONTEND=noninteractive", "sh", "-c", script]);
        c
    };
    run_command_streaming(&mut cmd, cancel, on_log)
}

fn run_shell_streaming<F>(script: &str, cancel: &CancelHandle, on_log: &mut F) -> Result<(), String>
where
    F: FnMut(String),
{
    let mut cmd = env_command("bash");
    cmd.args(["-c", script]);
    run_command_streaming(&mut cmd, cancel, on_log)
}

fn run_command_streaming<F>(
    cmd: &mut Command,
    cancel: &CancelHandle,
    on_log: &mut F,
) -> Result<(), String>
where
    F: FnMut(String),
{
    if cancel.is_cancelled() {
        return Err("Cancelled by user.".to_string());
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
        .map_err(|err| format!("failed to spawn command: {err}"))?;

    let (tx, rx) = mpsc::channel::<String>();

    let stdout_handle = child.stdout.take().map(|stdout| {
        let tx = tx.clone();
        std::thread::spawn(move || stream_reader_to_channel(stdout, tx))
    });

    let stderr_handle = child.stderr.take().map(|stderr| {
        let tx = tx.clone();
        std::thread::spawn(move || stream_reader_to_channel(stderr, tx))
    });
    drop(tx);

    loop {
        if cancel.is_cancelled() {
            #[cfg(unix)]
            if use_pgid {
                unsafe {
                    libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
                }
            }
            let _ = child.kill();
            let _ = child.wait();
            if let Some(h) = stdout_handle {
                let _ = h.join();
            }
            if let Some(h) = stderr_handle {
                let _ = h.join();
            }
            return Err("Cancelled by user.".to_string());
        }

        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => on_log(line),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    if let Some(h) = stdout_handle {
        let _ = h.join();
    }
    if let Some(h) = stderr_handle {
        let _ = h.join();
    }

    let status = child
        .wait()
        .map_err(|err| format!("failed waiting for command: {err}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "Command exited with status {}",
            status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "signal".to_string())
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn mock_caps(pkg_manager: PkgManager, session_type: &str) -> HostCapabilities {
        HostCapabilities {
            arch: CpuArch::X86_64,
            pkg_manager,
            distro_id: "ubuntu".to_string(),
            session_type: session_type.to_string(),
            desktop_env: "KDE".to_string(),
            has_flatpak: true,
            has_flathub_remote: true,
            has_pkexec: true,
            has_curl: true,
            has_npm: false,
            has_uv: false,
            has_pipx: false,
        }
    }

    #[test]
    fn probe_all_returns_all_28_unique_items_across_3_categories() {
        let caps = mock_caps(PkgManager::Apt, "wayland");
        let items = probe_all_environments(&caps);

        assert_eq!(items.len(), 28, "must return exactly 28 environment items");

        let unique_ids: HashSet<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            unique_ids.len(),
            28,
            "all 28 environment IDs must be unique"
        );

        let sys_count = items
            .iter()
            .filter(|i| i.category == EnvCategory::SystemEssentials)
            .count();
        let lang_count = items
            .iter()
            .filter(|i| i.category == EnvCategory::LanguageRuntimes)
            .count();
        let fw_count = items
            .iter()
            .filter(|i| i.category == EnvCategory::FrameworksGuided)
            .count();

        assert_eq!(sys_count, 9);
        assert_eq!(lang_count, 11);
        assert_eq!(fw_count, 8);

        assert!(
            items
                .iter()
                .filter(|i| i.category != EnvCategory::FrameworksGuided)
                .all(|i| i.mode == EnvMode::OneClick)
        );
        assert!(
            items
                .iter()
                .filter(|i| i.category == EnvCategory::FrameworksGuided)
                .all(|i| i.mode == EnvMode::GuidedManual)
        );
    }

    #[test]
    fn write_fcitx5_env_conf_is_wayland_safe_and_full_on_x11() {
        let base =
            std::env::temp_dir().join(format!("coolview-fcitx5-env-test-{}", std::process::id()));
        let wayland_home = base.join("wayland");
        let x11_home = base.join("x11");

        let wayland_file =
            write_fcitx5_env_conf("wayland", &wayland_home).expect("wayland conf should write");
        let wayland_content =
            std::fs::read_to_string(&wayland_file).expect("wayland conf should be readable");
        assert!(wayland_content.contains("XMODIFIERS=@im=fcitx"));
        assert!(
            !wayland_content.contains("GTK_IM_MODULE=fcitx"),
            "Wayland config must NOT set GTK_IM_MODULE=fcitx"
        );
        assert!(
            !wayland_content.contains("QT_IM_MODULE=fcitx"),
            "Wayland config must NOT set QT_IM_MODULE=fcitx"
        );

        let x11_file = write_fcitx5_env_conf("x11", &x11_home).expect("x11 conf should write");
        let x11_content = std::fs::read_to_string(&x11_file).expect("x11 conf should be readable");
        assert!(x11_content.contains("GTK_IM_MODULE=fcitx"));
        assert!(x11_content.contains("QT_IM_MODULE=fcitx"));
        assert!(x11_content.contains("XMODIFIERS=@im=fcitx"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn guided_manual_items_refuse_one_click_execution_cleanly() {
        let caps = mock_caps(PkgManager::Apt, "wayland");
        let cancel = CancelHandle::default();
        let mut logs = Vec::new();
        let res = run_env_setup_streaming("fw-android", &caps, &cancel, |line| logs.push(line));
        assert!(res.is_err());
        let err = res.unwrap_err();
        assert!(err.contains("guided manual"));
    }
}
