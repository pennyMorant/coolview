//! Host Linux capability detection, sanitized command spawning, and
//! distro-aware installation method ranking.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::model::{CpuArch, HostCapabilities, InstallMethod, PkgManager};

/// Prepends common user-space runtime and CLI bin directories ahead of the
/// inherited `PATH` (deduplicated) so GUI launches from `.desktop` files
/// always discover tools like `uv`, `npm`, `cargo`, `bun`, `flutter`, etc.
pub fn augmented_user_path() -> String {
    let home = dirs::home_dir().or_else(|| std::env::var_os("HOME").map(PathBuf::from));
    let inherited = std::env::var("PATH").unwrap_or_default();
    build_augmented_path(home.as_deref(), &inherited)
}

fn build_augmented_path(home: Option<&Path>, inherited_path: &str) -> String {
    let mut entries: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut push_unique = |p: String| {
        if !p.is_empty() && seen.insert(p.clone()) {
            entries.push(p);
        }
    };

    if let Some(home_dir) = home {
        for rel in [
            ".local/bin",
            ".cargo/bin",
            ".bun/bin",
            ".local/share/flutter/bin",
            ".npm-global/bin",
        ] {
            push_unique(home_dir.join(rel).to_string_lossy().into_owned());
        }
    }

    push_unique("/usr/local/bin".to_string());

    let sep = if cfg!(windows) { ';' } else { ':' };
    for part in inherited_path.split(sep) {
        let trimmed = part.trim();
        if !trimmed.is_empty() {
            push_unique(trimmed.to_string());
        }
    }

    entries.join(&sep.to_string())
}

/// Builds a [`Command`] configured to execute cleanly on the host system,
/// scrubbing AppImage-injected environment variables and injecting
/// [`augmented_user_path`].
pub fn host_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    for var in ["LD_LIBRARY_PATH", "APPIMAGE", "APPDIR", "OWD", "ARGV0"] {
        cmd.env_remove(var);
    }
    cmd.env("PATH", augmented_user_path());
    cmd
}

/// Detects CPU architecture, package manager, distro metadata, desktop
/// session, and available package/CLI tooling on the current host.
pub fn detect_host_capabilities() -> HostCapabilities {
    let path = augmented_user_path();
    let arch = CpuArch::current();

    let pkg_manager = if binary_in_path("apt-get", &path) {
        PkgManager::Apt
    } else if binary_in_path("dnf", &path) {
        PkgManager::Dnf
    } else if binary_in_path("pacman", &path) {
        PkgManager::Pacman
    } else if binary_in_path("zypper", &path) {
        PkgManager::Zypper
    } else {
        PkgManager::Unknown
    };

    let distro_id = std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|content| parse_os_release_id(&content))
        .unwrap_or_else(|| std::env::consts::OS.to_string());

    let session_type = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    let desktop_env = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();

    let has_flatpak = binary_in_path("flatpak", &path);
    let has_flathub_remote = if has_flatpak {
        detect_flathub_remote()
    } else {
        false
    };

    HostCapabilities {
        arch,
        pkg_manager,
        distro_id,
        session_type,
        desktop_env,
        has_flatpak,
        has_flathub_remote,
        has_pkexec: binary_in_path("pkexec", &path),
        has_curl: binary_in_path("curl", &path),
        has_npm: binary_in_path("npm", &path),
        has_uv: binary_in_path("uv", &path),
        has_pipx: binary_in_path("pipx", &path),
    }
}

fn detect_flathub_remote() -> bool {
    match host_command("flatpak")
        .args(["remotes", "--columns=name"])
        .output()
    {
        Ok(out) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            stdout
                .lines()
                .any(|line| line.trim().eq_ignore_ascii_case("flathub"))
        }
        _ => false,
    }
}

/// Returns `true` if an executable file named `binary` exists in any directory of `path_env`.
pub fn binary_in_path(binary: &str, path_env: &str) -> bool {
    let sep = if cfg!(windows) { ';' } else { ':' };
    for dir in path_env.split(sep) {
        if dir.is_empty() {
            continue;
        }
        let candidate = Path::new(dir).join(binary);
        if is_executable_file(&candidate) {
            return true;
        }
    }
    false
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(meta) => meta.is_file() && (meta.permissions().mode() & 0o111 != 0),
        Err(_) => false,
    }
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

fn parse_os_release_id(content: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("ID=") {
            let val = rest.trim().trim_matches('"').trim_matches('\'').trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

/// Computes the host-suitability score for a single [`InstallMethod`].
/// Returns `None` if the method is incompatible with the host's CPU
/// architecture or package manager and must be filtered out.
fn score_method_for_host(method: &InstallMethod, caps: &HostCapabilities) -> Option<u32> {
    if !method.supports_arch(caps.arch) {
        return None;
    }

    match method {
        InstallMethod::SystemPackage { manager, .. } => {
            if *manager == caps.pkg_manager && *manager != PkgManager::Unknown {
                Some(100)
            } else {
                None
            }
        }
        InstallMethod::NpmCli { .. } | InstallMethod::UvTool { .. } => Some(95),
        InstallMethod::OfficialUrl { format, .. } => {
            let fmt = format.trim().to_ascii_lowercase();
            match fmt.as_str() {
                ".deb" | "deb" => {
                    if caps.pkg_manager == PkgManager::Apt {
                        Some(92)
                    } else {
                        None
                    }
                }
                ".rpm" | "rpm" => {
                    if matches!(caps.pkg_manager, PkgManager::Dnf | PkgManager::Zypper) {
                        Some(92)
                    } else {
                        None
                    }
                }
                ".appimage" | "appimage" => Some(70),
                ".sh" | "sh" => Some(88),
                _ => Some(65),
            }
        }
        InstallMethod::Flathub { .. } => Some(if caps.has_flatpak { 85 } else { 40 }),
        InstallMethod::GitHubRelease { .. } => Some(80),
        InstallMethod::WebApp { .. } => Some(78),
    }
}

/// Filters incompatible methods (unsupported CPU architecture, foreign
/// distro package managers, mismatched `.deb`/`.rpm` URLs) and returns the
/// remaining methods sorted from most recommended to least recommended.
pub fn rank_methods_for_host(
    methods: &[InstallMethod],
    caps: &HostCapabilities,
) -> Vec<InstallMethod> {
    let mut scored: Vec<(u32, usize, InstallMethod)> = methods
        .iter()
        .enumerate()
        .filter_map(|(idx, m)| score_method_for_host(m, caps).map(|score| (score, idx, m.clone())))
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, m)| m).collect()
}

/// Returns the single top-ranked [`InstallMethod`] for the current host.
pub fn pick_recommended_method(
    methods: &[InstallMethod],
    caps: &HostCapabilities,
) -> Option<InstallMethod> {
    rank_methods_for_host(methods, caps).into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(arch: CpuArch, pkg_manager: PkgManager, has_flatpak: bool) -> HostCapabilities {
        HostCapabilities {
            arch,
            pkg_manager,
            distro_id: "linux".to_string(),
            session_type: "wayland".to_string(),
            desktop_env: "GNOME".to_string(),
            has_flatpak,
            has_flathub_remote: has_flatpak,
            has_pkexec: true,
            has_curl: true,
            has_npm: true,
            has_uv: true,
            has_pipx: false,
        }
    }

    #[test]
    fn augmented_path_prepends_user_bins_and_deduplicates() {
        let home = Path::new("/home/alice");
        let inherited = "/usr/local/bin:/usr/bin:/home/alice/.cargo/bin:/bin";
        let result = build_augmented_path(Some(home), inherited);
        let parts: Vec<&str> = result.split(':').collect();

        assert_eq!(parts[0], "/home/alice/.local/bin");
        assert_eq!(parts[1], "/home/alice/.cargo/bin");
        assert_eq!(parts[2], "/home/alice/.bun/bin");
        assert_eq!(parts[3], "/home/alice/.local/share/flutter/bin");
        assert_eq!(parts[4], "/home/alice/.npm-global/bin");
        assert_eq!(parts[5], "/usr/local/bin");
        assert_eq!(
            parts
                .iter()
                .filter(|&&p| p == "/home/alice/.cargo/bin")
                .count(),
            1
        );
        assert_eq!(parts.iter().filter(|&&p| p == "/usr/local/bin").count(), 1);
        assert!(parts.contains(&"/usr/bin"));
    }

    #[test]
    fn parse_os_release_extracts_id() {
        let sample = "NAME=\"Ubuntu\"\nID=ubuntu\nVERSION_ID=\"24.04\"\n";
        assert_eq!(parse_os_release_id(sample).as_deref(), Some("ubuntu"));

        let quoted = "ID=\"arch\"\n";
        assert_eq!(parse_os_release_id(quoted).as_deref(), Some("arch"));
    }

    #[test]
    fn rank_methods_on_apt_prefers_apt_and_filters_foreign_pkg_managers() {
        let host = caps(CpuArch::X86_64, PkgManager::Apt, true);
        let methods = vec![
            InstallMethod::SystemPackage {
                manager: PkgManager::Pacman,
                package: "foo".into(),
            },
            InstallMethod::GitHubRelease {
                owner: "org".into(),
                repo: "foo".into(),
                preferred_format: Some("AppImage".into()),
            },
            InstallMethod::Flathub {
                app_id: "org.example.Foo".into(),
            },
            InstallMethod::OfficialUrl {
                format: ".deb".into(),
                url: "https://example.com/foo.deb".into(),
                supported_archs: vec![CpuArch::X86_64],
            },
            InstallMethod::OfficialUrl {
                format: ".rpm".into(),
                url: "https://example.com/foo.rpm".into(),
                supported_archs: vec![CpuArch::X86_64],
            },
            InstallMethod::SystemPackage {
                manager: PkgManager::Apt,
                package: "foo".into(),
            },
        ];

        let ranked = rank_methods_for_host(&methods, &host);
        assert_eq!(ranked.len(), 4);
        assert!(matches!(
            ranked[0],
            InstallMethod::SystemPackage {
                manager: PkgManager::Apt,
                ..
            }
        ));
        assert!(matches!(
            &ranked[1],
            InstallMethod::OfficialUrl { format, .. } if format == ".deb"
        ));
        assert!(matches!(ranked[2], InstallMethod::Flathub { .. }));
        assert!(matches!(ranked[3], InstallMethod::GitHubRelease { .. }));
        // Pacman and .rpm must be excluded on APT host.
        assert!(!ranked.iter().any(|m| matches!(
            m,
            InstallMethod::SystemPackage {
                manager: PkgManager::Pacman,
                ..
            }
        )));
    }

    #[test]
    fn rank_methods_on_pacman_and_dnf_hosts() {
        let pacman_host = caps(CpuArch::X86_64, PkgManager::Pacman, false);
        let dnf_host = caps(CpuArch::X86_64, PkgManager::Dnf, true);

        let methods = vec![
            InstallMethod::SystemPackage {
                manager: PkgManager::Apt,
                package: "tool".into(),
            },
            InstallMethod::SystemPackage {
                manager: PkgManager::Pacman,
                package: "tool".into(),
            },
            InstallMethod::OfficialUrl {
                format: ".rpm".into(),
                url: "https://example.com/tool.rpm".into(),
                supported_archs: vec![CpuArch::X86_64],
            },
            InstallMethod::Flathub {
                app_id: "org.example.Tool".into(),
            },
            InstallMethod::GitHubRelease {
                owner: "org".into(),
                repo: "tool".into(),
                preferred_format: Some("AppImage".into()),
            },
        ];

        // On Pacman without Flatpak: Pacman (100) > GitHubRelease (80) > Flathub (40)
        let pacman_ranked = rank_methods_for_host(&methods, &pacman_host);
        assert_eq!(pacman_ranked.len(), 3);
        assert!(matches!(
            pacman_ranked[0],
            InstallMethod::SystemPackage {
                manager: PkgManager::Pacman,
                ..
            }
        ));
        assert!(matches!(
            pacman_ranked[1],
            InstallMethod::GitHubRelease { .. }
        ));
        assert!(matches!(pacman_ranked[2], InstallMethod::Flathub { .. }));

        // On DNF with Flatpak: Official .rpm (92) > Flathub (85) > GitHubRelease (80)
        let dnf_ranked = rank_methods_for_host(&methods, &dnf_host);
        assert_eq!(dnf_ranked.len(), 3);
        assert!(matches!(
            &dnf_ranked[0],
            InstallMethod::OfficialUrl { format, .. } if format == ".rpm"
        ));
        assert!(matches!(dnf_ranked[1], InstallMethod::Flathub { .. }));
        assert!(matches!(dnf_ranked[2], InstallMethod::GitHubRelease { .. }));
    }

    #[test]
    fn aarch64_filters_out_x86_64_only_official_urls() {
        let arm_apt_host = caps(CpuArch::Aarch64, PkgManager::Apt, true);
        let chrome_methods = vec![
            InstallMethod::OfficialUrl {
                format: ".deb".into(),
                url: "https://dl.google.com/linux/direct/google-chrome-stable_current_amd64.deb"
                    .into(),
                supported_archs: vec![CpuArch::X86_64],
            },
            InstallMethod::OfficialUrl {
                format: ".rpm".into(),
                url: "https://dl.google.com/linux/direct/google-chrome-stable_current_x86_64.rpm"
                    .into(),
                supported_archs: vec![CpuArch::X86_64],
            },
            InstallMethod::Flathub {
                app_id: "com.google.Chrome".into(),
            },
        ];

        let ranked = rank_methods_for_host(&chrome_methods, &arm_apt_host);
        assert_eq!(ranked.len(), 1);
        assert!(matches!(ranked[0], InstallMethod::Flathub { .. }));
        assert_eq!(
            pick_recommended_method(&chrome_methods, &arm_apt_host),
            Some(InstallMethod::Flathub {
                app_id: "com.google.Chrome".into(),
            })
        );
    }

    #[test]
    fn webapp_scores_78_between_github_release_and_appimage_url() {
        let host = caps(CpuArch::X86_64, PkgManager::Apt, false);
        let methods = vec![
            InstallMethod::OfficialUrl {
                format: ".AppImage".into(),
                url: "https://example.com/app.AppImage".into(),
                supported_archs: vec![CpuArch::X86_64],
            },
            InstallMethod::WebApp {
                url: "https://chatgpt.com".into(),
                wm_class: "chatgpt.com".into(),
            },
            InstallMethod::GitHubRelease {
                owner: "org".into(),
                repo: "app".into(),
                preferred_format: Some("AppImage".into()),
            },
        ];

        let ranked = rank_methods_for_host(&methods, &host);
        assert_eq!(ranked.len(), 3);
        assert!(matches!(ranked[0], InstallMethod::GitHubRelease { .. }));
        assert!(matches!(ranked[1], InstallMethod::WebApp { .. }));
        assert!(matches!(ranked[2], InstallMethod::OfficialUrl { .. }));
    }
}
