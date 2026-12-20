//! Linux install-kind aware auto-updater, GitHub Releases client,
//! mandatory SHA-256 verification, atomic binary replacement, and process relaunch.

use std::cmp::Ordering;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::AppResult;
use crate::settings::UpdateChannel;

/// Canonical GitHub repository slug queried for Stable and Preview releases.
pub const GITHUB_REPO_SLUG: &str = "pennyMorant/coolview";

const STABLE_RELEASE_API_URL: &str =
    "https://api.github.com/repos/pennyMorant/coolview/releases/latest";
const PREVIEW_RELEASE_API_URL: &str =
    "https://api.github.com/repos/pennyMorant/coolview/releases/tags/preview";

/// Compile-time version, short git commit SHA, and build track baked into the binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct BuildInfo {
    pub version: &'static str,
    pub short_sha: &'static str,
    pub build_channel: UpdateChannel,
}

impl BuildInfo {
    /// Returns the compile-time fingerprint of the running Coolview binary.
    pub const fn current() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION"),
            short_sha: env!("COOLVIEW_BUILD_SHA"),
            build_channel: UpdateChannel::default_for_build(),
        }
    }

    /// Formats a human-readable version badge, e.g. `"v0.1.0 (preview · 4fa3969)"`.
    pub fn display_badge(&self) -> String {
        let ver = self.version.trim_start_matches('v');
        format!(
            "v{ver} ({} · {})",
            self.build_channel.as_str(),
            self.short_sha
        )
    }
}

/// Detected packaging/installation mechanism for the currently running binary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InstallKind {
    AppImage { path: PathBuf },
    DebPackage { exe_path: PathBuf },
    RpmPackage { exe_path: PathBuf },
    StandaloneBinary { exe_path: PathBuf },
    ManagedReadOnly { reason: String },
}

#[derive(Debug, Clone)]
struct InstallProbe {
    flatpak_id: Option<String>,
    appimage_path: Option<PathBuf>,
    appimage_is_file: bool,
    exe_path: Option<PathBuf>,
    canonical_exe_path: Option<PathBuf>,
    dpkg_list_exists: bool,
    dpkg_owns_exe: bool,
    rpm_owns_exe: bool,
    pacman_db_exists: bool,
    parent_dir_writable: bool,
}

impl InstallKind {
    /// Detect how the current Coolview executable was installed on the host.
    pub fn detect() -> Self {
        let flatpak_id = std::env::var("FLATPAK_ID")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());

        let appimage_path = std::env::var_os("APPIMAGE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let appimage_is_file = appimage_path.as_deref().is_some_and(Path::is_file);

        let exe_path = std::env::current_exe().ok();
        let canonical_exe_path = exe_path
            .as_deref()
            .and_then(|path| std::fs::canonicalize(path).ok());

        let in_usr = exe_path
            .as_deref()
            .is_some_and(|path| path.starts_with("/usr/"));

        let dpkg_list_exists = Path::new("/var/lib/dpkg/info/coolview.list").is_file();
        let dpkg_owns_exe = in_usr
            && !dpkg_list_exists
            && Path::new("/usr/bin/dpkg").is_file()
            && exe_path
                .as_deref()
                .is_some_and(|exe| command_succeeds("dpkg", &["-S"], exe));

        let rpm_bin_exists = Path::new("/usr/bin/rpm").is_file() || Path::new("/bin/rpm").is_file();
        let rpm_owns_exe = in_usr
            && rpm_bin_exists
            && exe_path
                .as_deref()
                .is_some_and(|exe| command_succeeds("rpm", &["-qf"], exe));

        let pacman_db_exists = Path::new("/var/lib/pacman").is_dir();
        let parent_dir_writable = exe_path
            .as_deref()
            .and_then(Path::parent)
            .is_some_and(is_dir_writable);

        classify_install_kind(InstallProbe {
            flatpak_id,
            appimage_path,
            appimage_is_file,
            exe_path,
            canonical_exe_path,
            dpkg_list_exists,
            dpkg_owns_exe,
            rpm_owns_exe,
            pacman_db_exists,
            parent_dir_writable,
        })
    }

    /// Short display label describing the installation format.
    pub fn label(&self) -> &'static str {
        match self {
            Self::AppImage { .. } => "AppImage",
            Self::DebPackage { .. } => "Debian/Ubuntu (.deb)",
            Self::RpmPackage { .. } => "Fedora/RHEL (.rpm)",
            Self::StandaloneBinary { .. } => "Standalone Binary",
            Self::ManagedReadOnly { .. } => "Managed Package (Read-Only)",
        }
    }

    /// Whether Coolview can apply an update directly from within the app.
    pub fn supports_in_app_install(&self) -> bool {
        match self {
            Self::AppImage { .. }
            | Self::DebPackage { .. }
            | Self::RpmPackage { .. }
            | Self::StandaloneBinary { .. } => true,
            Self::ManagedReadOnly { .. } => false,
        }
    }
}

fn classify_install_kind(probe: InstallProbe) -> InstallKind {
    if let Some(flatpak_id) = probe.flatpak_id {
        return InstallKind::ManagedReadOnly {
            reason: format!("Managed by Flatpak ({flatpak_id})"),
        };
    }

    if let Some(path) = probe.appimage_path
        && probe.appimage_is_file
    {
        return InstallKind::AppImage { path };
    }

    let Some(exe_path) = probe.exe_path else {
        return InstallKind::ManagedReadOnly {
            reason: "Unable to resolve current executable path".to_string(),
        };
    };

    if exe_path.starts_with("/nix/store")
        || probe
            .canonical_exe_path
            .as_deref()
            .is_some_and(|p| p.starts_with("/nix/store"))
    {
        return InstallKind::ManagedReadOnly {
            reason: "Managed by Nix (/nix/store)".to_string(),
        };
    }

    if exe_path.starts_with("/usr/") {
        if (exe_path == Path::new("/usr/bin/coolview") && probe.dpkg_list_exists)
            || probe.dpkg_owns_exe
        {
            return InstallKind::DebPackage { exe_path };
        }
        if probe.rpm_owns_exe {
            return InstallKind::RpmPackage { exe_path };
        }
        if probe.pacman_db_exists && !probe.parent_dir_writable {
            return InstallKind::ManagedReadOnly {
                reason: "Managed by pacman / AUR (/var/lib/pacman)".to_string(),
            };
        }
        if !probe.parent_dir_writable {
            return InstallKind::ManagedReadOnly {
                reason: format!(
                    "Installed in read-only system directory ({})",
                    exe_path.display()
                ),
            };
        }
    }

    if probe.parent_dir_writable {
        InstallKind::StandaloneBinary { exe_path }
    } else {
        InstallKind::ManagedReadOnly {
            reason: format!(
                "Executable directory is not writable by current user ({})",
                exe_path.display()
            ),
        }
    }
}

/// Metadata describing an available remote release matched to the host's `InstallKind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCandidate {
    pub channel: UpdateChannel,
    pub version_label: String,
    pub remote_sha: Option<String>,
    pub release_url: String,
    pub notes_summary: String,
    pub asset_name: String,
    pub asset_url: String,
    pub asset_size_bytes: u64,
    pub sha256_url: Option<String>,
}

/// Lifecycle state machine of the built-in auto-updater.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate {
        checked_version: String,
    },
    Available(UpdateCandidate),
    Downloading {
        candidate: UpdateCandidate,
        progress_hint: String,
    },
    Verifying {
        candidate: UpdateCandidate,
    },
    InstallingPackage {
        candidate: UpdateCandidate,
    },
    ReadyToRestart {
        candidate: UpdateCandidate,
        target_exe: PathBuf,
    },
    ManualUpdateRequired {
        candidate: UpdateCandidate,
        instruction: String,
    },
    Failed {
        message: String,
    },
}

/// Errors emitted by `ReleaseTransport` implementations.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TransportError {
    #[error("HTTP 404 Not Found: {0}")]
    NotFound(String),

    #[error("HTTP {status} when requesting {url}")]
    HttpStatus { url: String, status: u16 },

    #[error("{0}")]
    Failed(String),
}

/// Abstract HTTP transport for querying GitHub Releases JSON and downloading assets.
pub trait ReleaseTransport: Send + Sync {
    fn get_text(&self, url: &str) -> Result<String, TransportError>;
    fn download_to_file(&self, url: &str, dest: &Path) -> Result<(), TransportError>;
}

/// Spawns a host system binary (`curl`, `wget`, `tar`, `pkexec`) with AppImage runtime
/// environment variables scrubbed so host tools never load incompatible bundled `.so` libs.
fn host_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_remove("LD_LIBRARY_PATH")
        .env_remove("APPIMAGE")
        .env_remove("APPDIR")
        .env_remove("OWD")
        .env_remove("ARGV0");
    cmd
}

/// Production HTTP transport backed by system `curl` (with `wget` fallback).
#[derive(Debug, Default, Clone)]
pub struct SystemHttpTransport {
    github_token: Option<String>,
}

impl SystemHttpTransport {
    /// Construct a transport that attaches an optional GitHub Personal Access Token
    /// (`Authorization: Bearer <token>`) on `api.github.com` requests to raise rate limits
    /// from 60 to 5,000 requests/hour.
    pub fn with_github_token(token: Option<String>) -> Self {
        let cleaned = token
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        Self {
            github_token: cleaned,
        }
    }
}

impl ReleaseTransport for SystemHttpTransport {
    fn get_text(&self, url: &str) -> Result<String, TransportError> {
        let mut cmd = host_command("curl");
        cmd.args([
            "-sSL",
            "--connect-timeout",
            "15",
            "--max-time",
            "120",
            "--retry",
            "3",
            "--retry-delay",
            "2",
            "-H",
            "User-Agent: Coolview-Updater",
            "-w",
            "\n%{http_code}",
        ]);
        if url.contains("api.github.com") {
            cmd.args(["-H", "Accept: application/vnd.github+json"]);
            if let Some(ref token) = self.github_token {
                cmd.args(["-H", &format!("Authorization: Bearer {token}")]);
            }
        }
        cmd.arg(url);
        let curl_output = cmd.output();

        match curl_output {
            Ok(output) => {
                let combined = String::from_utf8_lossy(&output.stdout);
                if let Some((body, status_str)) = combined.rsplit_once('\n')
                    && let Ok(code) = status_str.trim().parse::<u16>()
                {
                    if code == 404 {
                        return Err(TransportError::NotFound(url.to_string()));
                    }
                    if (200..300).contains(&code) {
                        return Ok(body.to_string());
                    }
                    if code > 0 {
                        return Err(TransportError::HttpStatus {
                            url: url.to_string(),
                            status: code,
                        });
                    }
                }

                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                Err(TransportError::Failed(if stderr.is_empty() {
                    format!("curl failed requesting {url} (status {})", output.status)
                } else {
                    format!("curl error requesting {url}: {stderr}")
                }))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                wget_get_text(url, self.github_token.as_deref())
            }
            Err(err) => Err(TransportError::Failed(format!(
                "failed to spawn curl: {err}"
            ))),
        }
    }

    fn download_to_file(&self, url: &str, dest: &Path) -> Result<(), TransportError> {
        let dest_str = dest.to_str().ok_or_else(|| {
            TransportError::Failed(format!("non-UTF8 destination path: {}", dest.display()))
        })?;

        let curl_output = host_command("curl")
            .args([
                "-fsSL",
                "--connect-timeout",
                "15",
                "--max-time",
                "300",
                "--retry",
                "3",
                "--retry-delay",
                "2",
                "-H",
                "Accept: application/octet-stream",
                "-H",
                "User-Agent: Coolview-Updater",
                "-o",
                dest_str,
                url,
            ])
            .output();

        match curl_output {
            Ok(output) if output.status.success() => Ok(()),
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                Err(TransportError::Failed(if stderr.is_empty() {
                    format!("curl download failed for {url} (status {})", output.status)
                } else {
                    format!("curl download failed for {url}: {stderr}")
                }))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                wget_download_to_file(url, dest_str)
            }
            Err(err) => Err(TransportError::Failed(format!(
                "failed to spawn curl: {err}"
            ))),
        }
    }
}

fn wget_get_text(url: &str, github_token: Option<&str>) -> Result<String, TransportError> {
    let mut cmd = Command::new("wget");
    cmd.args([
        "-SO-",
        "--timeout=30",
        "--header=Accept: application/vnd.github+json",
        "--header=User-Agent: Coolview-Updater",
    ]);
    if url.contains("api.github.com")
        && let Some(token) = github_token.map(str::trim).filter(|t| !t.is_empty())
    {
        cmd.arg(format!("--header=Authorization: Bearer {token}"));
    }
    cmd.arg(url);
    let output = cmd.output().map_err(|err| {
        TransportError::Failed(format!("neither curl nor wget is available: {err}"))
    })?;

    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }

    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains(" 404 ") || stderr.contains("ERROR 404") {
        return Err(TransportError::NotFound(url.to_string()));
    }

    Err(TransportError::Failed(format!(
        "wget failed requesting {url}: {}",
        stderr.trim()
    )))
}

fn wget_download_to_file(url: &str, dest_str: &str) -> Result<(), TransportError> {
    let output = Command::new("wget")
        .args([
            "-qO",
            dest_str,
            "--timeout=300",
            "--tries=3",
            "--header=User-Agent: Coolview-Updater",
            url,
        ])
        .output()
        .map_err(|err| {
            TransportError::Failed(format!("neither curl nor wget is available: {err}"))
        })?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(TransportError::Failed(if stderr.is_empty() {
            format!("wget download failed for {url} (status {})", output.status)
        } else {
            format!("wget download failed for {url}: {stderr}")
        }))
    }
}

/// Directory used to stage downloaded update packages (`$XDG_CACHE_HOME/coolview/updates/`).
pub fn updates_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("coolview")
        .join("updates")
}

#[derive(Debug, Deserialize)]
struct GithubReleaseResponse {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    target_commitish: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GithubReleaseAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct GithubReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// Query GitHub Releases for `channel` and determine whether an update is available.
pub fn check_for_updates(
    transport: &dyn ReleaseTransport,
    build_info: BuildInfo,
    channel: UpdateChannel,
    install_kind: &InstallKind,
) -> UpdateStatus {
    let checked_label = match channel {
        UpdateChannel::Stable => format!("v{}", build_info.version.trim_start_matches('v')),
        UpdateChannel::Preview => build_info.display_badge(),
    };

    let endpoint = match channel {
        UpdateChannel::Stable => STABLE_RELEASE_API_URL,
        UpdateChannel::Preview => PREVIEW_RELEASE_API_URL,
    };

    let raw_json = match transport.get_text(endpoint) {
        Ok(text) => text,
        // Graceful 404 when no non-prerelease (or no rolling preview) exists yet on GitHub.
        Err(TransportError::NotFound(_)) => {
            return UpdateStatus::UpToDate {
                checked_version: checked_label,
            };
        }
        Err(TransportError::HttpStatus {
            status: 403 | 429, ..
        }) => {
            return UpdateStatus::Failed {
                message: "GitHub API rate limit reached (HTTP 403/429). Configure a GitHub Token in Settings to raise the limit to 5,000 req/hr.".to_string(),
            };
        }
        Err(err) => {
            return UpdateStatus::Failed {
                message: format!("Failed to check GitHub releases: {err}"),
            };
        }
    };

    let release: GithubReleaseResponse = match serde_json::from_str(&raw_json) {
        Ok(parsed) => parsed,
        Err(err) => {
            return UpdateStatus::Failed {
                message: format!("Invalid GitHub release metadata: {err}"),
            };
        }
    };

    if release.draft {
        return UpdateStatus::UpToDate {
            checked_version: checked_label,
        };
    }

    match channel {
        UpdateChannel::Stable => evaluate_stable_release(build_info, install_kind, release),
        UpdateChannel::Preview => evaluate_preview_release(build_info, install_kind, release),
    }
}

fn evaluate_stable_release(
    build_info: BuildInfo,
    install_kind: &InstallKind,
    release: GithubReleaseResponse,
) -> UpdateStatus {
    let checked_version = format!("v{}", build_info.version.trim_start_matches('v'));
    if release.prerelease {
        return UpdateStatus::UpToDate { checked_version };
    }

    let Some(local_ver) = SemVer::parse(build_info.version) else {
        return UpdateStatus::Failed {
            message: format!("Invalid local SemVer version '{}'", build_info.version),
        };
    };
    let Some(remote_ver) = SemVer::parse(&release.tag_name) else {
        return UpdateStatus::UpToDate { checked_version };
    };

    if remote_ver <= local_ver {
        return UpdateStatus::UpToDate { checked_version };
    }

    let remote_sha = release
        .target_commitish
        .as_deref()
        .and_then(parse_hex_commit_short);

    let version_label = if release.tag_name.starts_with('v') || release.tag_name.starts_with('V') {
        format!("v{}", release.tag_name[1..].trim())
    } else {
        format!("v{}", release.tag_name.trim())
    };

    build_candidate_status(
        UpdateChannel::Stable,
        version_label,
        remote_sha,
        &release,
        install_kind,
    )
}

fn evaluate_preview_release(
    build_info: BuildInfo,
    install_kind: &InstallKind,
    release: GithubReleaseResponse,
) -> UpdateStatus {
    let checked_version = build_info.display_badge();

    if build_info.short_sha.trim().eq_ignore_ascii_case("dev") {
        return UpdateStatus::UpToDate { checked_version };
    }

    let local_short = normalize_short_sha(build_info.short_sha);
    let Some(remote_short) = extract_preview_short_sha(&release) else {
        return UpdateStatus::UpToDate { checked_version };
    };

    if remote_short.eq_ignore_ascii_case(&local_short) {
        return UpdateStatus::UpToDate { checked_version };
    }

    let version_label = extract_preview_version_label(&release, build_info.version, &remote_short);

    build_candidate_status(
        UpdateChannel::Preview,
        version_label,
        Some(remote_short),
        &release,
        install_kind,
    )
}

fn build_candidate_status(
    channel: UpdateChannel,
    version_label: String,
    remote_sha: Option<String>,
    release: &GithubReleaseResponse,
    install_kind: &InstallKind,
) -> UpdateStatus {
    let Some(selected_asset) = select_asset_for_install_kind(&release.assets, install_kind) else {
        return UpdateStatus::Failed {
            message: format!(
                "Release {} has no compatible package asset for {} ({})",
                version_label,
                install_kind.label(),
                std::env::consts::ARCH
            ),
        };
    };

    let sha256_url = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .map(|a| a.browser_download_url.clone());

    let release_url = release.html_url.clone().unwrap_or_else(|| {
        format!(
            "https://github.com/{GITHUB_REPO_SLUG}/releases/tag/{}",
            release.tag_name
        )
    });

    let notes_summary = summarize_release_notes(release.body.as_deref().unwrap_or(""));

    UpdateStatus::Available(UpdateCandidate {
        channel,
        version_label,
        remote_sha,
        release_url,
        notes_summary,
        asset_name: selected_asset.name.clone(),
        asset_url: selected_asset.browser_download_url.clone(),
        asset_size_bytes: selected_asset.size,
        sha256_url,
    })
}

fn select_asset_for_install_kind<'a>(
    assets: &'a [GithubReleaseAsset],
    install_kind: &InstallKind,
) -> Option<&'a GithubReleaseAsset> {
    select_asset_for_arch(assets, install_kind, std::env::consts::ARCH)
}

fn select_asset_for_arch<'a>(
    assets: &'a [GithubReleaseAsset],
    install_kind: &InstallKind,
    arch: &str,
) -> Option<&'a GithubReleaseAsset> {
    let non_checksum = |asset: &&GithubReleaseAsset| {
        !asset.name.eq_ignore_ascii_case("SHA256SUMS.txt")
            && !asset.name.to_ascii_lowercase().ends_with(".sha256")
    };

    let find_suffix = |suffix: &str| {
        let lower_suffix = suffix.to_ascii_lowercase();
        assets
            .iter()
            .filter(non_checksum)
            .find(|a| a.name.to_ascii_lowercase().ends_with(&lower_suffix))
    };

    let (appimage_suffix, deb_suffix, rpm_suffix, tarball_suffix) = match arch {
        "x86_64" => (
            "-x86_64.AppImage",
            "_amd64.deb",
            ".x86_64.rpm",
            "x86_64-unknown-linux-gnu.tar.gz",
        ),
        "aarch64" => (
            "-aarch64.AppImage",
            "_arm64.deb",
            ".aarch64.rpm",
            "aarch64-unknown-linux-gnu.tar.gz",
        ),
        _ => return None,
    };

    match install_kind {
        InstallKind::AppImage { .. } => find_suffix(appimage_suffix),
        InstallKind::DebPackage { .. } => find_suffix(deb_suffix),
        InstallKind::RpmPackage { .. } => find_suffix(rpm_suffix),
        InstallKind::StandaloneBinary { .. } | InstallKind::ManagedReadOnly { .. } => {
            find_suffix(tarball_suffix).or_else(|| find_suffix(appimage_suffix))
        }
    }
}

/// Download, SHA-256 verify, and apply `candidate` according to `install_kind`,
/// reporting intermediate lifecycle transitions via `on_status`.
pub fn download_and_install_update<F>(
    transport: &dyn ReleaseTransport,
    candidate: &UpdateCandidate,
    install_kind: &InstallKind,
    on_status: F,
) -> UpdateStatus
where
    F: FnMut(UpdateStatus),
{
    download_and_install_in_dir(
        transport,
        candidate,
        install_kind,
        &updates_cache_dir(),
        on_status,
    )
}

pub(crate) fn download_and_install_in_dir<F>(
    transport: &dyn ReleaseTransport,
    candidate: &UpdateCandidate,
    install_kind: &InstallKind,
    cache_dir: &Path,
    mut on_status: F,
) -> UpdateStatus
where
    F: FnMut(UpdateStatus),
{
    if let InstallKind::ManagedReadOnly { reason } = install_kind {
        let status = UpdateStatus::ManualUpdateRequired {
            candidate: candidate.clone(),
            instruction: format!(
                "{reason}. Update Coolview via your system/package manager or download {} from {}",
                candidate.version_label, candidate.release_url
            ),
        };
        on_status(status.clone());
        return status;
    }

    let Some(ref sha256_url) = candidate.sha256_url else {
        let failed = UpdateStatus::Failed {
            message: format!(
                "Refusing to install {}: release is missing mandatory SHA256SUMS.txt",
                candidate.asset_name
            ),
        };
        on_status(failed.clone());
        return failed;
    };

    let Some(safe_file_name) = Path::new(&candidate.asset_name)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && *n != "." && *n != "..")
    else {
        let failed = UpdateStatus::Failed {
            message: format!("Invalid asset filename '{}'", candidate.asset_name),
        };
        on_status(failed.clone());
        return failed;
    };

    if let Err(err) = std::fs::create_dir_all(cache_dir) {
        let failed = UpdateStatus::Failed {
            message: format!(
                "Failed to create update cache directory {}: {err}",
                cache_dir.display()
            ),
        };
        on_status(failed.clone());
        return failed;
    }

    let size_hint = if candidate.asset_size_bytes > 0 {
        format_bytes_human(candidate.asset_size_bytes)
    } else {
        "package".to_string()
    };
    on_status(UpdateStatus::Downloading {
        candidate: candidate.clone(),
        progress_hint: format!("Downloading {} ({size_hint})...", safe_file_name),
    });

    let unique_tag = unique_nonce();
    let temp_part_path = cache_dir.join(format!(".{safe_file_name}.{unique_tag}.part"));
    let verified_cache_path = cache_dir.join(safe_file_name);

    // Retry once on SHA-256 mismatch to survive rolling `preview` tag updates mid-download.
    let mut attempt = 0_u8;
    loop {
        attempt += 1;
        if let Err(err) = transport.download_to_file(&candidate.asset_url, &temp_part_path) {
            let _ = std::fs::remove_file(&temp_part_path);
            let failed = UpdateStatus::Failed {
                message: format!("Failed to download {}: {err}", safe_file_name),
            };
            on_status(failed.clone());
            return failed;
        }

        on_status(UpdateStatus::Verifying {
            candidate: candidate.clone(),
        });

        let sums_text = match transport.get_text(sha256_url) {
            Ok(text) => text,
            Err(err) => {
                let _ = std::fs::remove_file(&temp_part_path);
                let failed = UpdateStatus::Failed {
                    message: format!("Failed to download SHA256SUMS.txt: {err}"),
                };
                on_status(failed.clone());
                return failed;
            }
        };

        let Some(expected_sha256) = parse_sha256_for_asset(&sums_text, safe_file_name) else {
            let _ = std::fs::remove_file(&temp_part_path);
            let failed = UpdateStatus::Failed {
                message: format!(
                    "SHA256SUMS.txt does not contain an entry for {}",
                    safe_file_name
                ),
            };
            on_status(failed.clone());
            return failed;
        };

        let actual_sha256 = match compute_file_sha256_hex(&temp_part_path) {
            Ok(digest) => digest,
            Err(err) => {
                let _ = std::fs::remove_file(&temp_part_path);
                let failed = UpdateStatus::Failed {
                    message: format!("Failed to compute SHA-256 of downloaded asset: {err}"),
                };
                on_status(failed.clone());
                return failed;
            }
        };

        if actual_sha256.eq_ignore_ascii_case(&expected_sha256) {
            break;
        }

        let _ = std::fs::remove_file(&temp_part_path);
        if attempt < 2 && candidate.channel == UpdateChannel::Preview {
            on_status(UpdateStatus::Downloading {
                candidate: candidate.clone(),
                progress_hint: format!("Retrying {} (rolling preview updated)...", safe_file_name),
            });
            continue;
        }

        let failed = UpdateStatus::Failed {
            message: format!(
                "SHA-256 verification failed for {}: expected {}, got {}",
                safe_file_name, expected_sha256, actual_sha256
            ),
        };
        on_status(failed.clone());
        return failed;
    }

    if let Err(err) = std::fs::rename(&temp_part_path, &verified_cache_path) {
        let _ = std::fs::remove_file(&temp_part_path);
        let failed = UpdateStatus::Failed {
            message: format!("Failed to finalize verified update file: {err}"),
        };
        on_status(failed.clone());
        return failed;
    }

    let final_status = match install_kind {
        InstallKind::AppImage { path } => {
            install_appimage_atomic(&verified_cache_path, path, candidate)
        }
        InstallKind::StandaloneBinary { exe_path } => {
            install_standalone_binary_atomic(&verified_cache_path, cache_dir, exe_path, candidate)
        }
        InstallKind::DebPackage { exe_path } => {
            install_deb_package(&verified_cache_path, exe_path, candidate, &mut on_status)
        }
        InstallKind::RpmPackage { exe_path } => {
            install_rpm_package(&verified_cache_path, exe_path, candidate, &mut on_status)
        }
        InstallKind::ManagedReadOnly { reason } => UpdateStatus::ManualUpdateRequired {
            candidate: candidate.clone(),
            instruction: reason.clone(),
        },
    };

    on_status(final_status.clone());
    final_status
}

fn install_appimage_atomic(
    verified_cache_path: &Path,
    target_appimage: &Path,
    candidate: &UpdateCandidate,
) -> UpdateStatus {
    let real_target =
        std::fs::canonicalize(target_appimage).unwrap_or_else(|_| target_appimage.to_path_buf());
    let Some(parent_dir) = real_target.parent() else {
        return UpdateStatus::Failed {
            message: format!("Invalid AppImage target path {}", real_target.display()),
        };
    };
    let file_name = real_target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Coolview.AppImage");
    let sibling_temp = parent_dir.join(format!(".{file_name}.coolview-new"));

    if let Err(err) = std::fs::copy(verified_cache_path, &sibling_temp) {
        let _ = std::fs::remove_file(&sibling_temp);
        if err.kind() == std::io::ErrorKind::PermissionDenied {
            let manual_cmd = format!(
                "sudo install -m 0755 {} {}",
                verified_cache_path.display(),
                real_target.display()
            );
            if !command_exists_on_path("pkexec") {
                return UpdateStatus::ManualUpdateRequired {
                    candidate: candidate.clone(),
                    instruction: manual_cmd,
                };
            }
            let pkexec_res = Command::new("pkexec")
                .args(["install", "-m", "0755"])
                .arg(verified_cache_path)
                .arg(&real_target)
                .output();
            return match pkexec_res {
                Ok(output) if output.status.success() => {
                    let _ = std::fs::remove_file(verified_cache_path);
                    UpdateStatus::ReadyToRestart {
                        candidate: candidate.clone(),
                        target_exe: target_appimage.to_path_buf(),
                    }
                }
                Ok(output) if matches!(output.status.code(), Some(126 | 127)) => {
                    UpdateStatus::ManualUpdateRequired {
                        candidate: candidate.clone(),
                        instruction: manual_cmd,
                    }
                }
                Ok(output) => {
                    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                    UpdateStatus::Failed {
                        message: format!(
                            "Privileged AppImage install failed ({stderr}). Install manually with: {manual_cmd}"
                        ),
                    }
                }
                Err(pkexec_err) => UpdateStatus::Failed {
                    message: format!(
                        "Failed to execute pkexec ({pkexec_err}). Install manually with: {manual_cmd}"
                    ),
                },
            };
        }
        return UpdateStatus::Failed {
            message: format!(
                "Failed to write new AppImage into {}: {err}",
                parent_dir.display()
            ),
        };
    }

    if let Err(err) = set_executable_0755(&sibling_temp) {
        let _ = std::fs::remove_file(&sibling_temp);
        return UpdateStatus::Failed {
            message: format!("Failed to mark new AppImage executable: {err}"),
        };
    }

    if let Err(err) = std::fs::rename(&sibling_temp, &real_target) {
        let _ = std::fs::remove_file(&sibling_temp);
        return UpdateStatus::Failed {
            message: format!(
                "Failed to atomically replace AppImage {}: {err}",
                real_target.display()
            ),
        };
    }

    let _ = std::fs::remove_file(verified_cache_path);

    UpdateStatus::ReadyToRestart {
        candidate: candidate.clone(),
        target_exe: target_appimage.to_path_buf(),
    }
}

fn install_standalone_binary_atomic(
    verified_cache_path: &Path,
    cache_dir: &Path,
    exe_path: &Path,
    candidate: &UpdateCandidate,
) -> UpdateStatus {
    let Some(exe_dir) = exe_path.parent() else {
        return UpdateStatus::Failed {
            message: format!("Invalid executable path {}", exe_path.display()),
        };
    };

    let sibling_temp = exe_dir.join(".coolview.new");
    let is_tar_gz = verified_cache_path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().ends_with(".tar.gz"));

    if is_tar_gz {
        let staging_dir = cache_dir.join(format!(".extract-{}", unique_nonce()));
        if let Err(err) = std::fs::create_dir_all(&staging_dir) {
            return UpdateStatus::Failed {
                message: format!("Failed to create extraction staging directory: {err}"),
            };
        }

        let tar_result = Command::new("tar")
            .arg("-xzf")
            .arg(verified_cache_path)
            .arg("-C")
            .arg(&staging_dir)
            .output();

        match tar_result {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                let _ = std::fs::remove_dir_all(&staging_dir);
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return UpdateStatus::Failed {
                    message: format!("Failed to extract update archive with tar: {stderr}"),
                };
            }
            Err(err) => {
                let _ = std::fs::remove_dir_all(&staging_dir);
                return UpdateStatus::Failed {
                    message: format!("Failed to invoke tar to extract update: {err}"),
                };
            }
        }

        let Some(extracted_bin) = locate_extracted_coolview_binary(&staging_dir) else {
            let _ = std::fs::remove_dir_all(&staging_dir);
            return UpdateStatus::Failed {
                message: "Extracted archive did not contain a 'coolview' executable".to_string(),
            };
        };

        if let Err(err) = std::fs::copy(&extracted_bin, &sibling_temp) {
            let _ = std::fs::remove_dir_all(&staging_dir);
            let _ = std::fs::remove_file(&sibling_temp);
            return UpdateStatus::Failed {
                message: format!(
                    "Failed to stage updated binary in {}: {err}",
                    exe_dir.display()
                ),
            };
        }
        let _ = std::fs::remove_dir_all(&staging_dir);
    } else if let Err(err) = std::fs::copy(verified_cache_path, &sibling_temp) {
        let _ = std::fs::remove_file(&sibling_temp);
        return UpdateStatus::Failed {
            message: format!(
                "Failed to stage updated binary in {}: {err}",
                exe_dir.display()
            ),
        };
    }

    if let Err(err) = set_executable_0755(&sibling_temp) {
        let _ = std::fs::remove_file(&sibling_temp);
        return UpdateStatus::Failed {
            message: format!("Failed to chmod 0755 staged binary: {err}"),
        };
    }

    if let Err(err) = std::fs::rename(&sibling_temp, exe_path) {
        let _ = std::fs::remove_file(&sibling_temp);
        return UpdateStatus::Failed {
            message: format!("Failed to atomically replace {}: {err}", exe_path.display()),
        };
    }

    let _ = std::fs::remove_file(verified_cache_path);

    UpdateStatus::ReadyToRestart {
        candidate: candidate.clone(),
        target_exe: exe_path.to_path_buf(),
    }
}

fn locate_extracted_coolview_binary(staging_dir: &Path) -> Option<PathBuf> {
    let direct = staging_dir.join("coolview");
    if direct.is_file() {
        return Some(direct);
    }

    let entries = std::fs::read_dir(staging_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let nested = path.join("coolview");
            if nested.is_file() {
                return Some(nested);
            }
        }
    }
    None
}

fn stage_world_readable_temp_package(verified_path: &Path, ext: &str) -> std::io::Result<PathBuf> {
    let tmp_path = Path::new("/tmp").join(format!("coolview-update-{}.{ext}", unique_nonce()));
    std::fs::copy(verified_path, &tmp_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o644))?;
    }
    Ok(tmp_path)
}

fn install_deb_package<F>(
    verified_deb_path: &Path,
    exe_path: &Path,
    candidate: &UpdateCandidate,
    on_status: &mut F,
) -> UpdateStatus
where
    F: FnMut(UpdateStatus),
{
    let manual_cmd = format!(
        "sudo apt install --reinstall {}",
        verified_deb_path.display()
    );

    if !command_exists_on_path("pkexec") {
        return UpdateStatus::ManualUpdateRequired {
            candidate: candidate.clone(),
            instruction: manual_cmd,
        };
    }

    on_status(UpdateStatus::InstallingPackage {
        candidate: candidate.clone(),
    });

    let tmp_deb = match stage_world_readable_temp_package(verified_deb_path, "deb") {
        Ok(path) => path,
        Err(err) => {
            return UpdateStatus::Failed {
                message: format!(
                    "Failed to stage Debian package in /tmp ({err}). Install manually with: {manual_cmd}"
                ),
            };
        }
    };

    let pkg_res = if command_exists_on_path("apt-get") {
        host_command("pkexec")
            .args([
                "env",
                "DEBIAN_FRONTEND=noninteractive",
                "apt-get",
                "install",
                "-y",
                "--reinstall",
                "--allow-downgrades",
            ])
            .arg(&tmp_deb)
            .output()
    } else {
        host_command("pkexec")
            .args(["dpkg", "-i"])
            .arg(&tmp_deb)
            .output()
    };

    let _ = std::fs::remove_file(&tmp_deb);

    match pkg_res {
        Ok(output) if output.status.success() => {
            let _ = std::fs::remove_file(verified_deb_path);
            UpdateStatus::ReadyToRestart {
                candidate: candidate.clone(),
                target_exe: exe_path.to_path_buf(),
            }
        }
        // Exit code 126/127 indicates Polkit authorization was dismissed or denied.
        Ok(output) if matches!(output.status.code(), Some(126 | 127)) => {
            UpdateStatus::ManualUpdateRequired {
                candidate: candidate.clone(),
                instruction: manual_cmd,
            }
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            UpdateStatus::Failed {
                message: format!(
                    "Debian package installation failed ({stderr}). Install manually with: {manual_cmd}"
                ),
            }
        }
        Err(err) => UpdateStatus::Failed {
            message: format!(
                "Failed to execute pkexec ({err}). Install manually with: {manual_cmd}"
            ),
        },
    }
}

fn install_rpm_package<F>(
    verified_rpm_path: &Path,
    exe_path: &Path,
    candidate: &UpdateCandidate,
    on_status: &mut F,
) -> UpdateStatus
where
    F: FnMut(UpdateStatus),
{
    let manual_cmd = format!(
        "sudo rpm -Uvh --replacepkgs --replacefiles {}",
        verified_rpm_path.display()
    );

    if !command_exists_on_path("pkexec") {
        return UpdateStatus::ManualUpdateRequired {
            candidate: candidate.clone(),
            instruction: manual_cmd,
        };
    }

    on_status(UpdateStatus::InstallingPackage {
        candidate: candidate.clone(),
    });

    let tmp_rpm = match stage_world_readable_temp_package(verified_rpm_path, "rpm") {
        Ok(path) => path,
        Err(err) => {
            return UpdateStatus::Failed {
                message: format!(
                    "Failed to stage RPM package in /tmp ({err}). Install manually with: {manual_cmd}"
                ),
            };
        }
    };

    let rpm_output = if command_exists_on_path("rpm") {
        host_command("pkexec")
            .args([
                "rpm",
                "-Uvh",
                "--replacepkgs",
                "--replacefiles",
                "--nosignature",
            ])
            .arg(&tmp_rpm)
            .output()
    } else {
        host_command("pkexec")
            .args(["dnf", "reinstall", "-y", "--nogpgcheck"])
            .arg(&tmp_rpm)
            .output()
    };

    let _ = std::fs::remove_file(&tmp_rpm);

    match rpm_output {
        Ok(output) if output.status.success() => {
            let _ = std::fs::remove_file(verified_rpm_path);
            UpdateStatus::ReadyToRestart {
                candidate: candidate.clone(),
                target_exe: exe_path.to_path_buf(),
            }
        }
        Ok(output) if matches!(output.status.code(), Some(126 | 127)) => {
            UpdateStatus::ManualUpdateRequired {
                candidate: candidate.clone(),
                instruction: manual_cmd,
            }
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            UpdateStatus::Failed {
                message: format!(
                    "RPM installation failed ({stderr}). Install manually with: {manual_cmd}"
                ),
            }
        }
        Err(err) => UpdateStatus::Failed {
            message: format!(
                "Failed to execute pkexec ({err}). Install manually with: {manual_cmd}"
            ),
        },
    }
}

/// Remove the single-instance IPC socket, spawn `target_exe` detached with clean
/// AppImage environment variables, and exit `0`.
pub fn relaunch_process(target_exe: &Path) -> AppResult<()> {
    let _ = std::fs::remove_file(crate::single_instance::socket_path());

    Command::new(target_exe)
        .env_remove("APPIMAGE")
        .env_remove("APPDIR")
        .env_remove("OWD")
        .env_remove("ARGV0")
        .env_remove("LD_LIBRARY_PATH")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;

    std::process::exit(0);
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Option<String>,
}

impl SemVer {
    fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);

        let without_build = without_v.split('+').next().unwrap_or(without_v);
        let (core, prerelease) = match without_build.split_once('-') {
            Some((c, pre)) => (c, Some(pre.to_string()).filter(|s| !s.is_empty())),
            None => (without_build, None),
        };

        let mut parts = core.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next()?.parse::<u64>().ok()?;
        let patch = match parts.next() {
            Some(p) => p.parse::<u64>().ok()?,
            None => 0,
        };
        if parts.next().is_some() {
            return None;
        }

        Some(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        let core_cmp =
            (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch));
        if core_cmp != Ordering::Equal {
            return core_cmp;
        }

        match (&self.prerelease, &other.prerelease) {
            (None, None) => Ordering::Equal,
            // Pre-release suffix is older than a clean release of the same (major, minor, patch).
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(lhs), Some(rhs)) => compare_prerelease_identifiers(lhs, rhs),
        }
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease_identifiers(lhs: &str, rhs: &str) -> Ordering {
    let mut lhs_iter = lhs.split('.');
    let mut rhs_iter = rhs.split('.');

    loop {
        match (lhs_iter.next(), rhs_iter.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(a), Some(b)) => {
                let ord = match (a.parse::<u64>(), b.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => na.cmp(&nb),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => a.cmp(b),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

fn parse_hex_commit_short(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if (7..=40).contains(&trimmed.len()) && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(trimmed[..7].to_ascii_lowercase())
    } else {
        None
    }
}

fn normalize_short_sha(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 7 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        trimmed[..7].to_ascii_lowercase()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

fn extract_preview_short_sha(release: &GithubReleaseResponse) -> Option<String> {
    if let Some(ref commitish) = release.target_commitish
        && let Some(short) = parse_hex_commit_short(commitish)
    {
        return Some(short);
    }

    if let Some(ref title) = release.name
        && let Some(short) = extract_sha_from_text(title)
    {
        return Some(short);
    }

    if let Some(ref body) = release.body
        && let Some(short) = extract_sha_from_text(body)
    {
        return Some(short);
    }

    None
}

fn extract_sha_from_text(text: &str) -> Option<String> {
    if let Some((_, after_dev)) = text.split_once("-dev.") {
        let hex_prefix: String = after_dev
            .chars()
            .take_while(|c| c.is_ascii_hexdigit())
            .collect();
        if let Some(short) = parse_hex_commit_short(&hex_prefix) {
            return Some(short);
        }
    }

    // Also match backticked short SHAs such as (`4fa3969`) in rolling preview notes.
    let mut remainder = text;
    while let Some((_, after_tick)) = remainder.split_once('`') {
        if let Some((inside, rest)) = after_tick.split_once('`') {
            if let Some(short) = parse_hex_commit_short(inside) {
                return Some(short);
            }
            remainder = rest;
        } else {
            break;
        }
    }

    None
}

fn extract_preview_version_label(
    release: &GithubReleaseResponse,
    fallback_base_ver: &str,
    remote_short_sha: &str,
) -> String {
    if let Some(ref title) = release.name
        && let Some(idx) = title.find("-dev.")
    {
        let prefix = &title[..idx];
        let ver_start = prefix
            .rfind(|c: char| !c.is_ascii_digit() && c != '.')
            .map(|i| i + 1)
            .unwrap_or(0);
        let base_ver = &prefix[ver_start..];
        let sha_part: String = title[idx + 5..]
            .chars()
            .take_while(|c| c.is_ascii_hexdigit())
            .take(7)
            .collect();
        if !base_ver.is_empty() && sha_part.len() == 7 {
            return format!("{base_ver}-dev.{}", sha_part.to_ascii_lowercase());
        }
    }

    format!(
        "{}-dev.{remote_short_sha}",
        fallback_base_ver.trim_start_matches('v')
    )
}

/// Produce a compact 1-3 line summary from GitHub release notes, stripping fenced code blocks.
pub fn summarize_release_notes(body: &str) -> String {
    let mut lines = Vec::new();
    let mut in_code_fence = false;

    for raw_line in body.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence || trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') || trimmed.starts_with("**Full Changelog**") {
            continue;
        }

        let cleaned = trimmed.replace("**", "").replace('`', "");
        let compact = truncate_chars(&cleaned, 160);
        if !compact.is_empty() {
            lines.push(compact);
            if lines.len() == 3 {
                break;
            }
        }
    }

    if lines.is_empty() {
        "Release package and changelog available on GitHub.".to_string()
    } else {
        lines.join("\n")
    }
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let mut chars = input.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

/// Parse `SHA256SUMS.txt` (`<hex64>  <filename>`) and return the expected hex digest for `asset_name`.
pub fn parse_sha256_for_asset(sums_text: &str, asset_name: &str) -> Option<String> {
    for raw_line in sums_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let mut split_idx = None;
        for (idx, ch) in line.char_indices() {
            if ch.is_whitespace() {
                split_idx = Some(idx);
                break;
            }
        }
        let Some(idx) = split_idx else {
            continue;
        };

        let digest = &line[..idx];
        if digest.len() != 64 || !digest.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }

        let rhs = line[idx..].trim_start();
        let rhs = rhs.strip_prefix('*').unwrap_or(rhs);
        let rhs = rhs.strip_prefix("./").unwrap_or(rhs);
        let entry_file_name = Path::new(rhs)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(rhs);

        if rhs == asset_name || entry_file_name == asset_name {
            return Some(digest.to_ascii_lowercase());
        }
    }
    None
}

fn compute_file_sha256_hex(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];

    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }

    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

fn set_executable_0755(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
    }
    #[cfg(not(unix))]
    {
        let mut perms = std::fs::metadata(path)?.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(path, perms)
    }
}

fn is_dir_writable(dir: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let Ok(c_path) = CString::new(dir.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `c_path` points to a valid NUL-terminated string for the duration of `access`.
        unsafe { libc::access(c_path.as_ptr(), libc::W_OK) == 0 }
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(dir)
            .map(|m| !m.permissions().readonly())
            .unwrap_or(false)
    }
}

fn command_succeeds(program: &str, flags: &[&str], target: &Path) -> bool {
    Command::new(program)
        .args(flags)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn command_exists_on_path(binary_name: &str) -> bool {
    let Some(path_os) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_os).any(|dir| {
        let candidate = dir.join(binary_name);
        candidate.is_file() && is_executable_file(&candidate)
    })
}

fn is_executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

fn format_bytes_human(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const KIB: f64 = 1024.0;
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / MIB)
    } else if bytes >= 1024 {
        format!("{:.0} KiB", bytes as f64 / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn unique_nonce() -> u128 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    nanos ^ u128::from(std::process::id())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct MockTransport {
        texts: Mutex<HashMap<String, Result<String, TransportError>>>,
        files: Mutex<HashMap<String, Result<Vec<u8>, TransportError>>>,
    }

    impl MockTransport {
        fn with_text(self, url: &str, result: Result<String, TransportError>) -> Self {
            self.texts
                .lock()
                .expect("lock texts")
                .insert(url.to_string(), result);
            self
        }

        fn with_file(self, url: &str, result: Result<Vec<u8>, TransportError>) -> Self {
            self.files
                .lock()
                .expect("lock files")
                .insert(url.to_string(), result);
            self
        }
    }

    impl ReleaseTransport for MockTransport {
        fn get_text(&self, url: &str) -> Result<String, TransportError> {
            self.texts
                .lock()
                .expect("lock texts")
                .get(url)
                .cloned()
                .unwrap_or_else(|| Err(TransportError::NotFound(url.to_string())))
        }

        fn download_to_file(&self, url: &str, dest: &Path) -> Result<(), TransportError> {
            let payload = self
                .files
                .lock()
                .expect("lock files")
                .get(url)
                .cloned()
                .unwrap_or_else(|| Err(TransportError::NotFound(url.to_string())))?;
            std::fs::write(dest, payload)
                .map_err(|err| TransportError::Failed(format!("mock write failed: {err}")))
        }
    }

    fn sha256_hex_bytes(bytes: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        let digest = hasher.finalize();
        let mut out = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }

    fn sample_stable_json(tag: &str, ver_no_v: &str) -> String {
        serde_json::json!({
            "tag_name": tag,
            "name": format!("Coolview {tag}"),
            "target_commitish": "8b91c2a999999999999999999999999999999999",
            "html_url": format!("https://github.com/pennyMorant/coolview/releases/tag/{tag}"),
            "draft": false,
            "prerelease": false,
            "body": "## What's Changed\n* **feat**: GPU sensor telemetry\n* `fix`: tray activation\n\n```bash\ncurl -LO example\n```\n**Full Changelog**: https://github.com/pennyMorant/coolview/compare/v0.1.0...v0.2.0",
            "assets": [
                {
                    "name": format!("Coolview-{ver_no_v}-x86_64.AppImage"),
                    "browser_download_url": format!("https://example.invalid/Coolview-{ver_no_v}-x86_64.AppImage"),
                    "size": 25165824
                },
                {
                    "name": format!("Coolview-{ver_no_v}-aarch64.AppImage"),
                    "browser_download_url": format!("https://example.invalid/Coolview-{ver_no_v}-aarch64.AppImage"),
                    "size": 24117248
                },
                {
                    "name": format!("coolview_{ver_no_v}_amd64.deb"),
                    "browser_download_url": format!("https://example.invalid/coolview_{ver_no_v}_amd64.deb"),
                    "size": 9437184
                },
                {
                    "name": format!("coolview_{ver_no_v}_arm64.deb"),
                    "browser_download_url": format!("https://example.invalid/coolview_{ver_no_v}_arm64.deb"),
                    "size": 9175040
                },
                {
                    "name": format!("coolview-{ver_no_v}.x86_64.rpm"),
                    "browser_download_url": format!("https://example.invalid/coolview-{ver_no_v}.x86_64.rpm"),
                    "size": 9961472
                },
                {
                    "name": format!("coolview-{ver_no_v}.aarch64.rpm"),
                    "browser_download_url": format!("https://example.invalid/coolview-{ver_no_v}.aarch64.rpm"),
                    "size": 9699328
                },
                {
                    "name": format!("coolview-{ver_no_v}-x86_64-unknown-linux-gnu.tar.gz"),
                    "browser_download_url": format!("https://example.invalid/coolview-{ver_no_v}-x86_64-unknown-linux-gnu.tar.gz"),
                    "size": 8388608
                },
                {
                    "name": format!("coolview-{ver_no_v}-aarch64-unknown-linux-gnu.tar.gz"),
                    "browser_download_url": format!("https://example.invalid/coolview-{ver_no_v}-aarch64-unknown-linux-gnu.tar.gz"),
                    "size": 8126464
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://example.invalid/SHA256SUMS.txt",
                    "size": 512
                }
            ]
        })
        .to_string()
    }

    fn sample_preview_json(commitish: &str, title: &str, body: &str) -> String {
        serde_json::json!({
            "tag_name": "preview",
            "name": title,
            "target_commitish": commitish,
            "html_url": "https://github.com/pennyMorant/coolview/releases/tag/preview",
            "draft": false,
            "prerelease": true,
            "body": body,
            "assets": [
                {
                    "name": "Coolview-preview-x86_64.AppImage",
                    "browser_download_url": "https://example.invalid/Coolview-preview-x86_64.AppImage",
                    "size": 25000000
                },
                {
                    "name": "Coolview-preview-aarch64.AppImage",
                    "browser_download_url": "https://example.invalid/Coolview-preview-aarch64.AppImage",
                    "size": 24000000
                },
                {
                    "name": "coolview_preview_amd64.deb",
                    "browser_download_url": "https://example.invalid/coolview_preview_amd64.deb",
                    "size": 9100000
                },
                {
                    "name": "coolview_preview_arm64.deb",
                    "browser_download_url": "https://example.invalid/coolview_preview_arm64.deb",
                    "size": 8900000
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://example.invalid/SHA256SUMS.txt",
                    "size": 320
                }
            ]
        })
        .to_string()
    }

    #[test]
    fn semver_comparison_handles_upgrades_equals_and_prereleases() {
        assert!(SemVer::parse("0.2.0") > SemVer::parse("0.1.0"));
        assert_eq!(SemVer::parse("0.1.0"), SemVer::parse("0.1.0"));
        assert!(SemVer::parse("v0.1.1") > SemVer::parse("0.1.0"));
        assert!(SemVer::parse("0.1.10") > SemVer::parse("0.1.2"));
        assert!(SemVer::parse("0.2.0-rc.1") < SemVer::parse("0.2.0"));

        let local = BuildInfo {
            version: "0.1.0",
            short_sha: "4fa3969",
            build_channel: UpdateChannel::Stable,
        };
        let appimage_kind = InstallKind::AppImage {
            path: PathBuf::from("/tmp/Coolview.AppImage"),
        };

        let expected_appimage_020 = match std::env::consts::ARCH {
            "aarch64" => "Coolview-0.2.0-aarch64.AppImage",
            _ => "Coolview-0.2.0-x86_64.AppImage",
        };
        let expected_deb_011 = match std::env::consts::ARCH {
            "aarch64" => "coolview_0.1.1_arm64.deb",
            _ => "coolview_0.1.1_amd64.deb",
        };

        // 0.1.0 vs 0.2.0 -> Available
        let transport_newer = MockTransport::default().with_text(
            STABLE_RELEASE_API_URL,
            Ok(sample_stable_json("v0.2.0", "0.2.0")),
        );
        match check_for_updates(
            &transport_newer,
            local,
            UpdateChannel::Stable,
            &appimage_kind,
        ) {
            UpdateStatus::Available(candidate) => {
                assert_eq!(candidate.version_label, "v0.2.0");
                assert_eq!(candidate.asset_name, expected_appimage_020);
                assert_eq!(candidate.remote_sha.as_deref(), Some("8b91c2a"));
                assert!(!candidate.notes_summary.contains("```"));
                assert!(candidate.notes_summary.contains("GPU sensor telemetry"));
            }
            other => panic!("expected Available for v0.2.0, got {other:?}"),
        }

        // 0.1.0 vs 0.1.0 -> UpToDate
        let transport_same = MockTransport::default().with_text(
            STABLE_RELEASE_API_URL,
            Ok(sample_stable_json("v0.1.0", "0.1.0")),
        );
        assert_eq!(
            check_for_updates(
                &transport_same,
                local,
                UpdateChannel::Stable,
                &appimage_kind
            ),
            UpdateStatus::UpToDate {
                checked_version: "v0.1.0".to_string()
            }
        );

        // v0.1.1 vs 0.1.0 -> Available (and selects .deb for DebPackage)
        let deb_kind = InstallKind::DebPackage {
            exe_path: PathBuf::from("/usr/bin/coolview"),
        };
        let transport_patch = MockTransport::default().with_text(
            STABLE_RELEASE_API_URL,
            Ok(sample_stable_json("v0.1.1", "0.1.1")),
        );
        match check_for_updates(&transport_patch, local, UpdateChannel::Stable, &deb_kind) {
            UpdateStatus::Available(candidate) => {
                assert_eq!(candidate.version_label, "v0.1.1");
                assert_eq!(candidate.asset_name, expected_deb_011);
            }
            other => panic!("expected Available for v0.1.1, got {other:?}"),
        }

        // 404 when no non-prerelease exists yet -> graceful UpToDate
        let transport_404 = MockTransport::default();
        assert_eq!(
            check_for_updates(&transport_404, local, UpdateChannel::Stable, &appimage_kind),
            UpdateStatus::UpToDate {
                checked_version: "v0.1.0".to_string()
            }
        );
    }

    #[test]
    fn preview_sha_detection_matches_commitish_and_dev_title() {
        let local = BuildInfo {
            version: "0.1.0",
            short_sha: "4fa3969",
            build_channel: UpdateChannel::Preview,
        };
        let appimage_kind = InstallKind::AppImage {
            path: PathBuf::from("/tmp/Coolview-preview.AppImage"),
        };

        // Different target_commitish SHA -> Available
        let diff_json = sample_preview_json(
            "8b91c2a0123456789abcdef0123456789abcdef0",
            "Coolview Preview (0.1.0-dev.8b91c2a)",
            "Automated **Preview** build from `main` (`8b91c2a`).\n```bash\ncurl -LO test\n```",
        );
        let transport_diff =
            MockTransport::default().with_text(PREVIEW_RELEASE_API_URL, Ok(diff_json));
        let expected_preview_appimage = match std::env::consts::ARCH {
            "aarch64" => "Coolview-preview-aarch64.AppImage",
            _ => "Coolview-preview-x86_64.AppImage",
        };
        match check_for_updates(
            &transport_diff,
            local,
            UpdateChannel::Preview,
            &appimage_kind,
        ) {
            UpdateStatus::Available(candidate) => {
                assert_eq!(candidate.channel, UpdateChannel::Preview);
                assert_eq!(candidate.version_label, "0.1.0-dev.8b91c2a");
                assert_eq!(candidate.remote_sha.as_deref(), Some("8b91c2a"));
                assert_eq!(candidate.asset_name, expected_preview_appimage);
                assert_eq!(
                    candidate.notes_summary,
                    "Automated Preview build from main (8b91c2a)."
                );
            }
            other => panic!("expected Available for newer preview SHA, got {other:?}"),
        }

        // Branch name in target_commitish ("main") falls back to parsing `-dev.<sha>` in title
        let fallback_title_json = sample_preview_json(
            "main",
            "Coolview Preview (0.1.0-dev.9c0ffee)",
            "Preview notes",
        );
        let transport_title =
            MockTransport::default().with_text(PREVIEW_RELEASE_API_URL, Ok(fallback_title_json));
        match check_for_updates(
            &transport_title,
            local,
            UpdateChannel::Preview,
            &appimage_kind,
        ) {
            UpdateStatus::Available(candidate) => {
                assert_eq!(candidate.remote_sha.as_deref(), Some("9c0ffee"));
                assert_eq!(candidate.version_label, "0.1.0-dev.9c0ffee");
            }
            other => panic!("expected Available from title -dev.<sha>, got {other:?}"),
        }

        // Matching SHA -> UpToDate
        let same_json = sample_preview_json(
            "4fa3969abcdef0123456789abcdef01234567890",
            "Coolview Preview (0.1.0-dev.4fa3969)",
            "Automated Preview build",
        );
        let transport_same =
            MockTransport::default().with_text(PREVIEW_RELEASE_API_URL, Ok(same_json));
        assert!(matches!(
            check_for_updates(
                &transport_same,
                local,
                UpdateChannel::Preview,
                &appimage_kind
            ),
            UpdateStatus::UpToDate { .. }
        ));

        // Local "dev" build never triggers false preview update prompts
        let dev_local = BuildInfo {
            version: "0.1.0",
            short_sha: "dev",
            build_channel: UpdateChannel::Preview,
        };
        assert!(matches!(
            check_for_updates(
                &transport_diff,
                dev_local,
                UpdateChannel::Preview,
                &appimage_kind
            ),
            UpdateStatus::UpToDate { .. }
        ));
    }

    #[test]
    fn sha256_verification_rejects_tampered_bytes_and_deletes_temp_file() {
        let test_dir =
            std::env::temp_dir().join(format!("coolview-updater-tamper-test-{}", unique_nonce()));
        let cache_dir = test_dir.join("cache");
        let app_dir = test_dir.join("app");
        std::fs::create_dir_all(&app_dir).expect("create app dir");

        let target_appimage = app_dir.join("Coolview.AppImage");
        std::fs::write(&target_appimage, b"original-v1-binary").expect("seed original appimage");

        let legitimate_bytes = b"verified-v2-appimage-payload";
        let expected_hash = sha256_hex_bytes(legitimate_bytes);
        let tampered_bytes = b"TAMPERED-v2-appimage-payload".to_vec();

        let sums_manifest = format!("{expected_hash}  Coolview-0.2.0-x86_64.AppImage\n");

        let candidate = UpdateCandidate {
            channel: UpdateChannel::Stable,
            version_label: "v0.2.0".to_string(),
            remote_sha: Some("8b91c2a".to_string()),
            release_url: "https://github.com/pennyMorant/coolview/releases/tag/v0.2.0".to_string(),
            notes_summary: "v0.2.0".to_string(),
            asset_name: "Coolview-0.2.0-x86_64.AppImage".to_string(),
            asset_url: "https://example.invalid/Coolview-0.2.0-x86_64.AppImage".to_string(),
            asset_size_bytes: tampered_bytes.len() as u64,
            sha256_url: Some("https://example.invalid/SHA256SUMS.txt".to_string()),
        };

        let transport = MockTransport::default()
            .with_file(&candidate.asset_url, Ok(tampered_bytes))
            .with_text("https://example.invalid/SHA256SUMS.txt", Ok(sums_manifest));

        let install_kind = InstallKind::AppImage {
            path: target_appimage.clone(),
        };

        let mut observed = Vec::new();
        let final_status =
            download_and_install_in_dir(&transport, &candidate, &install_kind, &cache_dir, |st| {
                observed.push(st)
            });

        match final_status {
            UpdateStatus::Failed { message } => {
                assert!(
                    message.contains("SHA-256 verification failed"),
                    "unexpected error message: {message}"
                );
            }
            other => panic!("expected Failed on tampered digest, got {other:?}"),
        }

        // Original binary must remain completely untouched, and temp/cache files must be cleaned up.
        assert_eq!(
            std::fs::read(&target_appimage).expect("read original"),
            b"original-v1-binary"
        );
        let leftover_files: Vec<_> = std::fs::read_dir(&cache_dir)
            .expect("read cache dir")
            .flatten()
            .collect();
        assert!(
            leftover_files.is_empty(),
            "tampered temp file must be deleted from cache dir, found: {leftover_files:?}"
        );

        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn appimage_atomic_replacement_verifies_digest_and_sets_0755() {
        let test_dir =
            std::env::temp_dir().join(format!("coolview-updater-appimage-test-{}", unique_nonce()));
        let cache_dir = test_dir.join("cache");
        let app_dir = test_dir.join("bin");
        std::fs::create_dir_all(&app_dir).expect("create bin dir");

        let target_appimage = app_dir.join("Coolview-x86_64.AppImage");
        std::fs::write(&target_appimage, b"old-appimage-bytes").expect("write old appimage");

        let new_payload = b"#!/bin/sh\necho coolview-0.2.0\n".to_vec();
        let digest = sha256_hex_bytes(&new_payload);
        let sums_manifest = format!(
            "0000000000000000000000000000000000000000000000000000000000000000  coolview_0.2.0_amd64.deb\n{digest}  Coolview-0.2.0-x86_64.AppImage\n"
        );

        let candidate = UpdateCandidate {
            channel: UpdateChannel::Stable,
            version_label: "v0.2.0".to_string(),
            remote_sha: Some("8b91c2a".to_string()),
            release_url: "https://github.com/pennyMorant/coolview/releases/tag/v0.2.0".to_string(),
            notes_summary: "Release v0.2.0".to_string(),
            asset_name: "Coolview-0.2.0-x86_64.AppImage".to_string(),
            asset_url: "https://example.invalid/Coolview-0.2.0-x86_64.AppImage".to_string(),
            asset_size_bytes: new_payload.len() as u64,
            sha256_url: Some("https://example.invalid/SHA256SUMS.txt".to_string()),
        };

        let transport = MockTransport::default()
            .with_file(&candidate.asset_url, Ok(new_payload.clone()))
            .with_text("https://example.invalid/SHA256SUMS.txt", Ok(sums_manifest));

        let install_kind = InstallKind::AppImage {
            path: target_appimage.clone(),
        };

        let mut transitions = Vec::new();
        let final_status =
            download_and_install_in_dir(&transport, &candidate, &install_kind, &cache_dir, |st| {
                transitions.push(st)
            });

        assert_eq!(
            final_status,
            UpdateStatus::ReadyToRestart {
                candidate: candidate.clone(),
                target_exe: target_appimage.clone(),
            }
        );
        assert!(
            transitions
                .iter()
                .any(|s| matches!(s, UpdateStatus::Downloading { .. }))
        );
        assert!(
            transitions
                .iter()
                .any(|s| matches!(s, UpdateStatus::Verifying { .. }))
        );
        assert_eq!(
            std::fs::read(&target_appimage).expect("read replaced appimage"),
            new_payload
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target_appimage)
                .expect("stat replaced appimage")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o755);
        }

        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn install_kind_classification_covers_all_linux_packaging_variants() {
        let base_probe = InstallProbe {
            flatpak_id: None,
            appimage_path: None,
            appimage_is_file: false,
            exe_path: Some(PathBuf::from("/usr/bin/coolview")),
            canonical_exe_path: None,
            dpkg_list_exists: false,
            dpkg_owns_exe: false,
            rpm_owns_exe: false,
            pacman_db_exists: false,
            parent_dir_writable: false,
        };

        // 1. AppImage
        let appimage = classify_install_kind(InstallProbe {
            appimage_path: Some(PathBuf::from("/home/user/Apps/Coolview.AppImage")),
            appimage_is_file: true,
            ..base_probe.clone()
        });
        assert_eq!(
            appimage,
            InstallKind::AppImage {
                path: PathBuf::from("/home/user/Apps/Coolview.AppImage")
            }
        );
        assert!(appimage.supports_in_app_install());

        // 2. Debian (.deb)
        let deb = classify_install_kind(InstallProbe {
            dpkg_list_exists: true,
            ..base_probe.clone()
        });
        assert_eq!(
            deb,
            InstallKind::DebPackage {
                exe_path: PathBuf::from("/usr/bin/coolview")
            }
        );
        assert!(deb.supports_in_app_install());

        // 3. Fedora/RHEL (.rpm)
        let rpm = classify_install_kind(InstallProbe {
            rpm_owns_exe: true,
            ..base_probe.clone()
        });
        assert_eq!(
            rpm,
            InstallKind::RpmPackage {
                exe_path: PathBuf::from("/usr/bin/coolview")
            }
        );
        assert!(rpm.supports_in_app_install());

        // 4. Standalone writable user binary (~/.local/bin/coolview)
        let standalone = classify_install_kind(InstallProbe {
            exe_path: Some(PathBuf::from("/home/user/.local/bin/coolview")),
            parent_dir_writable: true,
            ..base_probe.clone()
        });
        assert_eq!(
            standalone,
            InstallKind::StandaloneBinary {
                exe_path: PathBuf::from("/home/user/.local/bin/coolview")
            }
        );
        assert!(standalone.supports_in_app_install());

        // 5. Flatpak / Nix / Pacman -> ManagedReadOnly
        let flatpak = classify_install_kind(InstallProbe {
            flatpak_id: Some("io.github.pennyMorant.Coolview".to_string()),
            ..base_probe.clone()
        });
        assert!(matches!(flatpak, InstallKind::ManagedReadOnly { .. }));
        assert!(!flatpak.supports_in_app_install());

        let nix = classify_install_kind(InstallProbe {
            exe_path: Some(PathBuf::from(
                "/nix/store/abc123-coolview-0.1.0/bin/coolview",
            )),
            ..base_probe.clone()
        });
        assert!(matches!(nix, InstallKind::ManagedReadOnly { .. }));

        let pacman = classify_install_kind(InstallProbe {
            pacman_db_exists: true,
            ..base_probe
        });
        assert!(matches!(pacman, InstallKind::ManagedReadOnly { .. }));
    }

    #[test]
    fn standalone_binary_tar_gz_extracts_and_replaces_atomically() {
        let test_dir = std::env::temp_dir().join(format!(
            "coolview-updater-standalone-test-{}",
            unique_nonce()
        ));
        let cache_dir = test_dir.join("cache");
        let bin_dir = test_dir.join("local-bin");
        let archive_build_dir = test_dir.join("archive-src");
        let nested_stage = archive_build_dir.join("coolview-0.2.0-x86_64-unknown-linux-gnu");
        std::fs::create_dir_all(&bin_dir).expect("create local-bin");
        std::fs::create_dir_all(&nested_stage).expect("create nested stage");

        let target_exe = bin_dir.join("coolview");
        std::fs::write(&target_exe, b"old-standalone-binary").expect("seed old binary");

        let new_exe_bytes = b"#!/bin/sh\necho coolview-standalone-0.2.0\n";
        std::fs::write(nested_stage.join("coolview"), new_exe_bytes).expect("write staged binary");

        let tar_path = test_dir.join("coolview-0.2.0-x86_64-unknown-linux-gnu.tar.gz");
        let tar_status = Command::new("tar")
            .arg("-czf")
            .arg(&tar_path)
            .arg("-C")
            .arg(&archive_build_dir)
            .arg("coolview-0.2.0-x86_64-unknown-linux-gnu")
            .status()
            .expect("invoke tar to build test archive");
        assert!(tar_status.success());

        let tar_bytes = std::fs::read(&tar_path).expect("read tar.gz");
        let digest = sha256_hex_bytes(&tar_bytes);
        let sums = format!("{digest}  coolview-0.2.0-x86_64-unknown-linux-gnu.tar.gz\n");

        let candidate = UpdateCandidate {
            channel: UpdateChannel::Stable,
            version_label: "v0.2.0".to_string(),
            remote_sha: Some("8b91c2a".to_string()),
            release_url: "https://github.com/pennyMorant/coolview/releases/tag/v0.2.0".to_string(),
            notes_summary: "Release v0.2.0".to_string(),
            asset_name: "coolview-0.2.0-x86_64-unknown-linux-gnu.tar.gz".to_string(),
            asset_url: "https://example.invalid/coolview-0.2.0-x86_64-unknown-linux-gnu.tar.gz"
                .to_string(),
            asset_size_bytes: tar_bytes.len() as u64,
            sha256_url: Some("https://example.invalid/SHA256SUMS.txt".to_string()),
        };

        let transport = MockTransport::default()
            .with_file(&candidate.asset_url, Ok(tar_bytes))
            .with_text("https://example.invalid/SHA256SUMS.txt", Ok(sums));

        let install_kind = InstallKind::StandaloneBinary {
            exe_path: target_exe.clone(),
        };

        let final_status =
            download_and_install_in_dir(&transport, &candidate, &install_kind, &cache_dir, |_| {});

        assert_eq!(
            final_status,
            UpdateStatus::ReadyToRestart {
                candidate,
                target_exe: target_exe.clone(),
            }
        );
        assert_eq!(
            std::fs::read(&target_exe).expect("read replaced binary"),
            new_exe_bytes
        );

        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn stage_world_readable_temp_package_copies_to_tmp_with_0644() {
        let src_dir = std::env::temp_dir().join(format!("coolview-stage-src-{}", unique_nonce()));
        std::fs::create_dir_all(&src_dir).expect("create src dir");
        let src_pkg = src_dir.join("coolview.deb");
        let payload = b"fake-deb-package-bytes";
        std::fs::write(&src_pkg, payload).expect("write src pkg");

        let staged = stage_world_readable_temp_package(&src_pkg, "deb").expect("stage deb to /tmp");
        assert!(staged.starts_with(Path::new("/tmp")));
        assert_eq!(staged.extension().and_then(|e| e.to_str()), Some("deb"));
        assert_eq!(std::fs::read(&staged).expect("read staged"), payload);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&staged)
                .expect("stat staged")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o644);
        }

        let _ = std::fs::remove_file(&staged);
        let _ = std::fs::remove_dir_all(&src_dir);
    }

    #[cfg(unix)]
    #[test]
    fn appimage_atomic_replacement_follows_symlink_to_real_target() {
        use std::os::unix::fs::symlink;

        let test_dir =
            std::env::temp_dir().join(format!("coolview-updater-symlink-test-{}", unique_nonce()));
        let cache_dir = test_dir.join("cache");
        let real_dir = test_dir.join("real");
        let link_dir = test_dir.join("links");
        std::fs::create_dir_all(&cache_dir).expect("create cache");
        std::fs::create_dir_all(&real_dir).expect("create real");
        std::fs::create_dir_all(&link_dir).expect("create links");

        let real_appimage = real_dir.join("Coolview-0.1.0.AppImage");
        std::fs::write(&real_appimage, b"old-appimage").expect("seed real appimage");

        let link_appimage = link_dir.join("coolview.AppImage");
        symlink(&real_appimage, &link_appimage).expect("create symlink");

        let verified_cache = cache_dir.join("Coolview-0.2.0.AppImage");
        let new_bytes = b"#!/bin/sh\necho new-symlinked-appimage\n";
        std::fs::write(&verified_cache, new_bytes).expect("seed verified cache");

        let candidate = UpdateCandidate {
            channel: UpdateChannel::Stable,
            version_label: "v0.2.0".to_string(),
            remote_sha: Some("8b91c2a".to_string()),
            release_url: "https://github.com/pennyMorant/coolview/releases/tag/v0.2.0".to_string(),
            notes_summary: "v0.2.0".to_string(),
            asset_name: "Coolview-0.2.0.AppImage".to_string(),
            asset_url: "https://example.invalid/Coolview-0.2.0.AppImage".to_string(),
            asset_size_bytes: new_bytes.len() as u64,
            sha256_url: Some("https://example.invalid/SHA256SUMS.txt".to_string()),
        };

        let status = install_appimage_atomic(&verified_cache, &link_appimage, &candidate);
        assert_eq!(
            status,
            UpdateStatus::ReadyToRestart {
                candidate,
                target_exe: link_appimage.clone(),
            }
        );

        // Symlink itself must remain a symlink, while the real target file has the new bytes.
        assert!(
            std::fs::symlink_metadata(&link_appimage)
                .expect("lstat symlink")
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read(&real_appimage).expect("read real target"),
            new_bytes
        );

        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn select_asset_for_arch_matches_x86_64_and_aarch64_and_rejects_wrong_arch() {
        let mk_asset = |name: &str| GithubReleaseAsset {
            name: name.to_string(),
            browser_download_url: format!("https://example.invalid/{name}"),
            size: 1024,
        };

        let x86_assets = vec![
            mk_asset("Coolview-0.2.0-x86_64.AppImage"),
            mk_asset("coolview_0.2.0_amd64.deb"),
            mk_asset("coolview-0.2.0.x86_64.rpm"),
            mk_asset("coolview-0.2.0-x86_64-unknown-linux-gnu.tar.gz"),
            mk_asset("SHA256SUMS.txt"),
        ];
        let arm_assets = vec![
            mk_asset("Coolview-0.2.0-aarch64.AppImage"),
            mk_asset("coolview_0.2.0_arm64.deb"),
            mk_asset("coolview-0.2.0.aarch64.rpm"),
            mk_asset("coolview-0.2.0-aarch64-unknown-linux-gnu.tar.gz"),
            mk_asset("SHA256SUMS.txt"),
        ];
        let mut combined_assets = Vec::new();
        combined_assets.extend(x86_assets.clone());
        combined_assets.extend(arm_assets.clone());

        let appimage = InstallKind::AppImage {
            path: PathBuf::from("/tmp/Coolview.AppImage"),
        };
        let deb = InstallKind::DebPackage {
            exe_path: PathBuf::from("/usr/bin/coolview"),
        };
        let rpm = InstallKind::RpmPackage {
            exe_path: PathBuf::from("/usr/bin/coolview"),
        };
        let standalone = InstallKind::StandaloneBinary {
            exe_path: PathBuf::from("/home/user/.local/bin/coolview"),
        };

        // Combined dual-arch release: x86_64 picks x86_64/amd64 assets across all 4 install kinds.
        assert_eq!(
            select_asset_for_arch(&combined_assets, &appimage, "x86_64").map(|a| a.name.as_str()),
            Some("Coolview-0.2.0-x86_64.AppImage")
        );
        assert_eq!(
            select_asset_for_arch(&combined_assets, &deb, "x86_64").map(|a| a.name.as_str()),
            Some("coolview_0.2.0_amd64.deb")
        );
        assert_eq!(
            select_asset_for_arch(&combined_assets, &rpm, "x86_64").map(|a| a.name.as_str()),
            Some("coolview-0.2.0.x86_64.rpm")
        );
        assert_eq!(
            select_asset_for_arch(&combined_assets, &standalone, "x86_64").map(|a| a.name.as_str()),
            Some("coolview-0.2.0-x86_64-unknown-linux-gnu.tar.gz")
        );

        // Combined dual-arch release: aarch64 picks aarch64/arm64 assets across all 4 install kinds.
        assert_eq!(
            select_asset_for_arch(&combined_assets, &appimage, "aarch64").map(|a| a.name.as_str()),
            Some("Coolview-0.2.0-aarch64.AppImage")
        );
        assert_eq!(
            select_asset_for_arch(&combined_assets, &deb, "aarch64").map(|a| a.name.as_str()),
            Some("coolview_0.2.0_arm64.deb")
        );
        assert_eq!(
            select_asset_for_arch(&combined_assets, &rpm, "aarch64").map(|a| a.name.as_str()),
            Some("coolview-0.2.0.aarch64.rpm")
        );
        assert_eq!(
            select_asset_for_arch(&combined_assets, &standalone, "aarch64")
                .map(|a| a.name.as_str()),
            Some("coolview-0.2.0-aarch64-unknown-linux-gnu.tar.gz")
        );

        // Strict cross-arch rejection: aarch64 MUST NEVER fall back to x86_64/amd64 assets.
        for kind in [&appimage, &deb, &rpm, &standalone] {
            assert!(
                select_asset_for_arch(&x86_assets, kind, "aarch64").is_none(),
                "aarch64 must reject x86_64-only assets for {kind:?}"
            );
            assert!(
                select_asset_for_arch(&arm_assets, kind, "x86_64").is_none(),
                "x86_64 must reject aarch64-only assets for {kind:?}"
            );
            assert!(
                select_asset_for_arch(&combined_assets, kind, "riscv64").is_none(),
                "unsupported arch must not match any asset for {kind:?}"
            );
        }

        // StandaloneBinary falls back to same-arch AppImage only when tarball is absent.
        let appimage_only = vec![
            mk_asset("Coolview-0.2.0-x86_64.AppImage"),
            mk_asset("Coolview-0.2.0-aarch64.AppImage"),
        ];
        assert_eq!(
            select_asset_for_arch(&appimage_only, &standalone, "x86_64").map(|a| a.name.as_str()),
            Some("Coolview-0.2.0-x86_64.AppImage")
        );
        assert_eq!(
            select_asset_for_arch(&appimage_only, &standalone, "aarch64").map(|a| a.name.as_str()),
            Some("Coolview-0.2.0-aarch64.AppImage")
        );
    }

    #[test]
    fn rate_limit_http_403_returns_actionable_token_hint() {
        struct RateLimitedTransport;
        impl ReleaseTransport for RateLimitedTransport {
            fn get_text(&self, url: &str) -> Result<String, TransportError> {
                Err(TransportError::HttpStatus {
                    url: url.to_string(),
                    status: 403,
                })
            }
            fn download_to_file(&self, _url: &str, _dest: &Path) -> Result<(), TransportError> {
                unreachable!()
            }
        }

        let status = check_for_updates(
            &RateLimitedTransport,
            BuildInfo::current(),
            UpdateChannel::Stable,
            &InstallKind::AppImage {
                path: PathBuf::from("/tmp/Coolview.AppImage"),
            },
        );
        match status {
            UpdateStatus::Failed { message } => {
                assert!(
                    message.contains("rate limit") && message.contains("GitHub Token"),
                    "unexpected rate-limit error message: {message}"
                );
            }
            other => panic!("expected Failed status on HTTP 403, got {other:?}"),
        }

        let tr = SystemHttpTransport::with_github_token(Some("  ghp_example  ".to_string()));
        assert_eq!(tr.github_token.as_deref(), Some("ghp_example"));
        let empty = SystemHttpTransport::with_github_token(Some("   ".to_string()));
        assert_eq!(empty.github_token, None);
    }
}
