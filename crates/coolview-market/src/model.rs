//! Shared data models for Coolview's cross-distro App Market & Environment Manager.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Target Linux CPU architecture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CpuArch {
    X86_64,
    Aarch64,
    Other,
}

impl CpuArch {
    pub fn current() -> Self {
        match std::env::consts::ARCH {
            "x86_64" => Self::X86_64,
            "aarch64" => Self::Aarch64,
            _ => Self::Other,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
            Self::Other => "unknown",
        }
    }
}

/// Primary host Linux package manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PkgManager {
    Apt,
    Dnf,
    Pacman,
    Zypper,
    Unknown,
}

impl PkgManager {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Apt => "APT",
            Self::Dnf => "DNF",
            Self::Pacman => "Pacman",
            Self::Zypper => "Zypper",
            Self::Unknown => "Linux",
        }
    }
}

/// Cached host capabilities detected once lazily when the App Center is opened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostCapabilities {
    pub arch: CpuArch,
    pub pkg_manager: PkgManager,
    pub distro_id: String,
    pub session_type: String,
    pub desktop_env: String,
    pub has_flatpak: bool,
    pub has_flathub_remote: bool,
    pub has_pkexec: bool,
    pub has_curl: bool,
    pub has_npm: bool,
    pub has_uv: bool,
    pub has_pipx: bool,
}

/// Curated 8-category taxonomy for the Linux App Market.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarketCategory {
    AiAgents,
    DevTools,
    BrowsersNet,
    Social,
    Productivity,
    MediaCreative,
    Gaming,
    SystemUtils,
}

impl MarketCategory {
    pub const ALL: [Self; 8] = [
        Self::AiAgents,
        Self::DevTools,
        Self::BrowsersNet,
        Self::Social,
        Self::Productivity,
        Self::MediaCreative,
        Self::Gaming,
        Self::SystemUtils,
    ];

    pub const fn label(self, is_zh: bool) -> &'static str {
        match (self, is_zh) {
            (Self::AiAgents, true) => "AI 与 Agent",
            (Self::AiAgents, false) => "AI & Agents",
            (Self::DevTools, true) => "开发与终端",
            (Self::DevTools, false) => "Dev & Terminal",
            (Self::BrowsersNet, true) => "浏览器与传输",
            (Self::BrowsersNet, false) => "Browsers & Net",
            (Self::Social, true) => "社交与通讯",
            (Self::Social, false) => "Social & Chat",
            (Self::Productivity, true) => "效率与笔记",
            (Self::Productivity, false) => "Productivity",
            (Self::MediaCreative, true) => "影音与创意",
            (Self::MediaCreative, false) => "Media & Creative",
            (Self::Gaming, true) => "游戏与启动器",
            (Self::Gaming, false) => "Gaming",
            (Self::SystemUtils, true) => "系统与工具",
            (Self::SystemUtils, false) => "System & Utils",
        }
    }
}

/// Origin badge shown on a market app card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarketOrigin {
    GitHub,
    Flathub,
    Official,
    System,
}

impl MarketOrigin {
    pub const fn badge(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::Flathub => "Flathub",
            Self::Official => "Official",
            Self::System => "System",
        }
    }
}

/// A concrete installation strategy available for a [`MarketApp`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InstallMethod {
    /// Native system package (`apt` / `dnf` / `pacman` / `zypper`).
    SystemPackage {
        manager: PkgManager,
        package: String,
    },
    /// Official Flathub Flatpak package (cross-distro).
    Flathub { app_id: String },
    /// GitHub Releases asset (auto-matched by CPU arch & format: AppImage / .deb / .rpm).
    GitHubRelease {
        owner: String,
        repo: String,
        preferred_format: Option<String>,
    },
    /// Official vendor direct download URL (`.deb` / `.rpm` / `.AppImage` / `.sh`).
    OfficialUrl {
        format: String,
        url: String,
        supported_archs: Vec<CpuArch>,
    },
    /// Node.js user-space CLI via `NPM_CONFIG_PREFIX=~/.local npm install -g <pkg>`.
    NpmCli { package: String, binary: String },
    /// Python user-space CLI via `uv tool install <pkg>` (fallback `pipx`).
    UvTool { package: String, binary: String },
    /// Standalone chromeless browser WebApp `.desktop` launcher pinned to the Linux Dock.
    WebApp { url: String, wm_class: String },
}

impl InstallMethod {
    pub fn label(&self, is_zh: bool) -> String {
        match self {
            Self::SystemPackage { manager, .. } => {
                if is_zh {
                    format!("{} 系统包", manager.label())
                } else {
                    format!("{} Package", manager.label())
                }
            }
            Self::Flathub { .. } => "Flatpak (Flathub)".to_string(),
            Self::GitHubRelease {
                preferred_format, ..
            } => {
                let fmt = preferred_format.as_deref().unwrap_or("AppImage");
                format!("GitHub ({fmt})")
            }
            Self::OfficialUrl { format, .. } => {
                if is_zh {
                    format!("官方直装 ({format})")
                } else {
                    format!("Official ({format})")
                }
            }
            Self::NpmCli { .. } => "npm CLI (~/.local)".to_string(),
            Self::UvTool { .. } => "uv / pipx CLI".to_string(),
            Self::WebApp { .. } => {
                if is_zh {
                    "独立桌面窗口 (WebApp)".to_string()
                } else {
                    "Desktop WebApp".to_string()
                }
            }
        }
    }

    pub fn supports_arch(&self, arch: CpuArch) -> bool {
        match self {
            Self::OfficialUrl {
                supported_archs, ..
            } => supported_archs.is_empty() || supported_archs.contains(&arch),
            _ => true,
        }
    }
}

/// An application entry in Coolview's Market (from curated Top 56, Flathub search, or GitHub).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarketApp {
    pub id: String,
    pub name: String,
    pub summary_zh: String,
    pub summary_en: String,
    pub category: MarketCategory,
    pub origin: MarketOrigin,
    pub homepage: String,
    pub icon_hint: String,
    pub icon_url: Option<String>,
    pub tags: Vec<String>,
    pub methods: Vec<InstallMethod>,
    /// Binary or desktop ID hint used to detect if already installed.
    pub detect_bin: Option<String>,
    pub detect_flatpak: Option<String>,
    pub stars: Option<u64>,
    pub featured_rank: Option<u8>,
}

/// Persisted record of a Coolview-managed AppImage installation (`managed_apps.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedAppRecord {
    pub app_id: String,
    pub name: String,
    pub version: String,
    pub github_repo: Option<String>,
    pub asset_name: String,
    pub install_path: PathBuf,
    pub desktop_file: PathBuf,
    pub installed_at_unix: u64,
}

/// Resolved GitHub Release asset candidate matched for the host's CPU arch & distro.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedGitHubAsset {
    pub owner: String,
    pub repo: String,
    pub tag_name: String,
    pub release_url: String,
    pub asset_name: String,
    pub download_url: String,
    pub size_bytes: u64,
    pub format: String,
    pub sha256_url: Option<String>,
}

/// Streaming task progress & log state for any install / env-setup job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskPhase {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

/// Distinguishes App Market installs, Environment Setup, and Third-Party Updates in history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    #[default]
    AppInstall,
    EnvSetup,
    ThirdPartyUpdate,
    SystemUpgrade,
    SystemRemove,
}

/// GitHub REST API rate-limit status parsed from `X-RateLimit-*` response headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubRateLimit {
    pub remaining: u32,
    pub limit: u32,
    pub reset_unix: u64,
    pub authenticated: bool,
}

/// A single cleaned streaming log update from a background installer subprocess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogChunk {
    pub text: String,
    /// When `true` (e.g. `\r` progress bar update), replaces the last log line in-place.
    pub replace_last: bool,
}

/// Snapshot of a running or completed background installation / environment task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarketTask {
    pub task_id: u64,
    pub title: String,
    #[serde(default)]
    pub kind: TaskKind,
    pub command_preview: String,
    pub phase: TaskPhase,
    #[serde(default)]
    pub started_at_unix: u64,
    #[serde(default)]
    pub finished_at_unix: Option<u64>,
    pub log_lines: Vec<String>,
}

/// Category for the 25-item Environment Setup tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EnvCategory {
    SystemEssentials,
    LanguageRuntimes,
    FrameworksGuided,
}

impl EnvCategory {
    pub const fn label(self, is_zh: bool) -> &'static str {
        match (self, is_zh) {
            (Self::SystemEssentials, true) => "系统基础环境（一键配置）",
            (Self::SystemEssentials, false) => "System Essentials (1-Click)",
            (Self::LanguageRuntimes, true) => "编程语言与运行时（一键配置）",
            (Self::LanguageRuntimes, false) => "Languages & Runtimes (1-Click)",
            (Self::FrameworksGuided, true) => "框架与进阶工具链（检测与手动引导）",
            (Self::FrameworksGuided, false) => "Frameworks & Toolchains (Guided)",
        }
    }
}

/// Whether an environment item supports 1-click auto-provision or guided manual setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EnvMode {
    OneClick,
    GuidedManual,
}

/// Live detection state for a single environment item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvItemStatus {
    pub id: String,
    pub name_zh: String,
    pub name_en: String,
    pub desc_zh: String,
    pub desc_en: String,
    pub category: EnvCategory,
    pub mode: EnvMode,
    pub installed: bool,
    pub detected_version: Option<String>,
    pub command_preview: String,
    pub docs_url: String,
    pub post_note_zh: Option<String>,
    pub post_note_en: Option<String>,
}
