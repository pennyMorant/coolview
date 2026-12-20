//! User-space `.desktop` launcher & environment tweaker.
//!
//! Writes overrides strictly to `~/.local/share/applications/<file>.desktop` so system
//! package-managed entries under `/usr/share/applications/` are never mutated and can be
//! restored cleanly with one click.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const ORIGINAL_EXEC_MARKER: &str = "# X-Coolview-Original-Exec=";

/// Structured launch tweaks applied on top of a `.desktop` file's `Exec=` line.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopLaunchTweaks {
    /// Inject Fcitx5 Wayland IME environment variables + `--enable-wayland-ime`.
    pub fcitx5_wayland_ime: bool,
    /// Inject discrete GPU offload env vars (`DRI_PRIME=1`, NVIDIA PRIME offload).
    pub discrete_gpu_offload: bool,
    /// Optional single-app proxy URL (e.g. `socks5://127.0.0.1:7890`).
    pub proxy_url: String,
    /// Optional HiDPI scale override (e.g. `1.5` or `2`).
    pub hidpi_scale: String,
    /// Optional custom `KEY=VALUE` pairs separated by whitespace.
    pub extra_env: String,
    /// Optional extra CLI flags appended before desktop field codes (`%u`, `%F`, etc.).
    pub extra_args: String,
}

impl DesktopLaunchTweaks {
    pub fn is_empty(&self) -> bool {
        !self.fcitx5_wayland_ime
            && !self.discrete_gpu_offload
            && self.proxy_url.trim().is_empty()
            && self.hidpi_scale.trim().is_empty()
            && self.extra_env.trim().is_empty()
            && self.extra_args.trim().is_empty()
    }
}

/// Snapshot of a `.desktop` file's current tweak state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopTweakStatus {
    pub source_desktop_file: PathBuf,
    pub user_override_path: PathBuf,
    pub has_user_override: bool,
    pub original_exec: String,
    pub effective_exec: String,
    pub tweaks: DesktopLaunchTweaks,
}

/// Returns `~/.local/share/applications`.
pub fn user_applications_dir() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
        && !xdg.trim().is_empty()
    {
        return Some(PathBuf::from(xdg).join("applications"));
    }
    dirs::home_dir().map(|h| h.join(".local/share/applications"))
}

/// Computes the user-space override path for a given `.desktop` file.
pub fn user_override_path_for(desktop_file: &Path) -> Result<PathBuf, String> {
    let fname = desktop_file
        .file_name()
        .ok_or_else(|| "Invalid desktop file path (missing filename)".to_string())?;
    let user_dir = user_applications_dir()
        .ok_or_else(|| "Cannot resolve ~/.local/share/applications".to_string())?;
    Ok(user_dir.join(fname))
}

/// Loads the effective launch tweak status for `desktop_file`.
pub fn load_desktop_tweaks(desktop_file: &Path) -> Result<DesktopTweakStatus, String> {
    let user_override_path = user_override_path_for(desktop_file)?;
    let has_user_override = user_override_path.is_file() && user_override_path != desktop_file;

    let effective_path = if user_override_path.is_file() {
        &user_override_path
    } else {
        desktop_file
    };
    let content = fs::read_to_string(effective_path)
        .map_err(|e| format!("Failed to read {}: {e}", effective_path.display()))?;

    let effective_exec = extract_desktop_entry_exec(&content).unwrap_or_default();
    let original_exec = extract_original_exec_marker(&content)
        .or_else(|| {
            if has_user_override {
                fs::read_to_string(desktop_file)
                    .ok()
                    .and_then(|raw| extract_desktop_entry_exec(&raw))
            } else {
                None
            }
        })
        .unwrap_or_else(|| effective_exec.clone());

    let tweaks = parse_tweaks_from_exec(&effective_exec, &original_exec);

    Ok(DesktopTweakStatus {
        source_desktop_file: desktop_file.to_path_buf(),
        user_override_path,
        has_user_override: has_user_override || extract_original_exec_marker(&content).is_some(),
        original_exec,
        effective_exec,
        tweaks,
    })
}

/// Applies `tweaks` by writing a user-space override under `~/.local/share/applications/`.
/// Never modifies system files under `/usr/share/applications/`.
pub fn apply_desktop_tweaks(
    desktop_file: &Path,
    tweaks: &DesktopLaunchTweaks,
) -> Result<PathBuf, String> {
    let status = load_desktop_tweaks(desktop_file)?;
    if tweaks.is_empty() {
        let _ = reset_desktop_tweaks(desktop_file)?;
        return Ok(status.user_override_path);
    }

    let base_path = if status.user_override_path.is_file() {
        &status.user_override_path
    } else {
        desktop_file
    };
    let raw = fs::read_to_string(base_path)
        .map_err(|e| format!("Failed to read {}: {e}", base_path.display()))?;

    let new_exec = build_tweaked_exec(&status.original_exec, tweaks);
    let updated = rewrite_desktop_entry_exec(&raw, &new_exec, &status.original_exec)?;

    if let Some(parent) = status.user_override_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }
    fs::write(&status.user_override_path, updated).map_err(|e| {
        format!(
            "Failed to write {}: {e}",
            status.user_override_path.display()
        )
    })?;

    Ok(status.user_override_path)
}

/// Resets user tweaks for `desktop_file`.
/// - If `desktop_file` is a system file, deletes the `~/.local/share/applications/` override.
/// - If `desktop_file` itself lives in `~/.local/share/applications/`, restores `# X-Coolview-Original-Exec=`.
pub fn reset_desktop_tweaks(desktop_file: &Path) -> Result<bool, String> {
    let user_override = user_override_path_for(desktop_file)?;
    if !user_override.is_file() {
        return Ok(false);
    }

    let same_file = fs::canonicalize(&user_override)
        .ok()
        .zip(fs::canonicalize(desktop_file).ok())
        .is_some_and(|(a, b)| a == b);

    if !same_file {
        fs::remove_file(&user_override)
            .map_err(|e| format!("Failed to remove override {}: {e}", user_override.display()))?;
        return Ok(true);
    }

    let raw = fs::read_to_string(&user_override)
        .map_err(|e| format!("Failed to read {}: {e}", user_override.display()))?;
    let Some(orig_exec) = extract_original_exec_marker(&raw) else {
        return Ok(false);
    };
    let restored = restore_original_exec_in_content(&raw, &orig_exec)?;
    fs::write(&user_override, restored)
        .map_err(|e| format!("Failed to restore {}: {e}", user_override.display()))?;
    Ok(true)
}

/// Builds the rewritten `Exec=` value from `original_exec` and `tweaks`,
/// preserving desktop field codes (`%u`, `%U`, `%f`, `%F`, etc.) at the end.
pub fn build_tweaked_exec(original_exec: &str, tweaks: &DesktopLaunchTweaks) -> String {
    let trimmed = original_exec.trim();
    if tweaks.is_empty() || trimmed.is_empty() {
        return trimmed.to_string();
    }

    let mut env_pairs: Vec<String> = Vec::new();
    let mut extra_flags: Vec<String> = Vec::new();

    if tweaks.fcitx5_wayland_ime {
        env_pairs.push("GTK_IM_MODULE=fcitx".to_string());
        env_pairs.push("QT_IM_MODULE=fcitx".to_string());
        env_pairs.push("XMODIFIERS=@im=fcitx".to_string());
        extra_flags.push("--enable-wayland-ime".to_string());
    }
    if tweaks.discrete_gpu_offload {
        env_pairs.push("DRI_PRIME=1".to_string());
        env_pairs.push("__NV_PRIME_RENDER_OFFLOAD=1".to_string());
        env_pairs.push("__GLX_VENDOR_LIBRARY_NAME=nvidia".to_string());
    }
    let proxy = tweaks.proxy_url.trim();
    if !proxy.is_empty() {
        let safe_proxy = sanitize_env_value(proxy);
        env_pairs.push(format!("HTTP_PROXY={safe_proxy}"));
        env_pairs.push(format!("HTTPS_PROXY={safe_proxy}"));
        env_pairs.push(format!("ALL_PROXY={safe_proxy}"));
    }
    let scale = tweaks.hidpi_scale.trim();
    if !scale.is_empty() {
        let safe_scale = sanitize_env_value(scale);
        env_pairs.push(format!("GDK_SCALE={safe_scale}"));
        env_pairs.push(format!("QT_SCALE_FACTOR={safe_scale}"));
    }
    for tok in tweaks.extra_env.split_whitespace() {
        if let Some((k, v)) = tok.split_once('=')
            && !k.is_empty()
            && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            env_pairs.push(format!("{k}={}", sanitize_env_value(v)));
        }
    }
    for flag in tweaks.extra_args.split_whitespace() {
        extra_flags.push(flag.to_string());
    }

    let (cmd_part, field_codes) = split_trailing_field_codes(trimmed);
    let mut parts: Vec<String> = Vec::new();
    if !env_pairs.is_empty() {
        parts.push("env".to_string());
        parts.extend(env_pairs);
    }
    parts.push(cmd_part.to_string());
    parts.extend(extra_flags);
    if !field_codes.is_empty() {
        parts.push(field_codes.to_string());
    }
    parts.join(" ")
}

fn sanitize_env_value(raw: &str) -> String {
    raw.chars()
        .filter(|c| !matches!(c, '\n' | '\r' | '\'' | '"' | ';' | '`' | '$'))
        .collect()
}

fn split_trailing_field_codes(exec: &str) -> (&str, &str) {
    let tokens: Vec<&str> = exec.split_whitespace().collect();
    let mut cut = tokens.len();
    while cut > 0 {
        let tok = tokens[cut - 1];
        if tok.len() == 2
            && tok.starts_with('%')
            && matches!(
                tok.as_bytes()[1],
                b'f' | b'F' | b'u' | b'U' | b'i' | b'c' | b'k'
            )
        {
            cut -= 1;
        } else {
            break;
        }
    }
    if cut == tokens.len() {
        return (exec.trim(), "");
    }
    // Find byte offset of the first trailing field code.
    let needle = tokens[cut..].join(" ");
    if let Some(pos) = exec.rfind(&needle) {
        (exec[..pos].trim_end(), exec[pos..].trim())
    } else {
        (exec.trim(), "")
    }
}

fn extract_desktop_entry_exec(content: &str) -> Option<String> {
    let mut in_main = false;
    for line in content.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            in_main = t == "[Desktop Entry]";
            continue;
        }
        if in_main && let Some(rest) = t.strip_prefix("Exec=") {
            return Some(rest.trim().to_string());
        }
    }
    None
}

fn extract_original_exec_marker(content: &str) -> Option<String> {
    content
        .lines()
        .find_map(|line| line.trim().strip_prefix(ORIGINAL_EXEC_MARKER))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn rewrite_desktop_entry_exec(
    content: &str,
    new_exec: &str,
    original_exec: &str,
) -> Result<String, String> {
    let mut out: Vec<String> = Vec::new();
    let mut in_main = false;
    let mut replaced = false;
    let mut has_marker = false;

    for line in content.lines() {
        let t = line.trim();
        if t.starts_with(ORIGINAL_EXEC_MARKER) {
            has_marker = true;
            out.push(format!("{ORIGINAL_EXEC_MARKER}{original_exec}"));
            continue;
        }
        if t.starts_with('[') && t.ends_with(']') {
            in_main = t == "[Desktop Entry]";
            out.push(line.to_string());
            continue;
        }
        if in_main && !replaced && t.starts_with("Exec=") {
            if !has_marker {
                out.push(format!("{ORIGINAL_EXEC_MARKER}{original_exec}"));
                has_marker = true;
            }
            out.push(format!("Exec={new_exec}"));
            replaced = true;
            continue;
        }
        out.push(line.to_string());
    }
    if !replaced {
        return Err("Desktop file has no Exec= line under [Desktop Entry]".to_string());
    }
    let mut joined = out.join("\n");
    joined.push('\n');
    Ok(joined)
}

fn restore_original_exec_in_content(content: &str, original_exec: &str) -> Result<String, String> {
    let mut out: Vec<String> = Vec::new();
    let mut in_main = false;
    let mut replaced = false;

    for line in content.lines() {
        let t = line.trim();
        if t.starts_with(ORIGINAL_EXEC_MARKER) {
            continue;
        }
        if t.starts_with('[') && t.ends_with(']') {
            in_main = t == "[Desktop Entry]";
            out.push(line.to_string());
            continue;
        }
        if in_main && !replaced && t.starts_with("Exec=") {
            out.push(format!("Exec={original_exec}"));
            replaced = true;
            continue;
        }
        out.push(line.to_string());
    }
    if !replaced {
        return Err("Desktop file has no Exec= line to restore".to_string());
    }
    let mut joined = out.join("\n");
    joined.push('\n');
    Ok(joined)
}

fn parse_tweaks_from_exec(effective_exec: &str, original_exec: &str) -> DesktopLaunchTweaks {
    let mut tweaks = DesktopLaunchTweaks::default();
    if effective_exec.trim() == original_exec.trim() {
        return tweaks;
    }

    let mut extra_envs: Vec<String> = Vec::new();
    let tokens: Vec<&str> = effective_exec.split_whitespace().collect();
    if tokens.first().copied() == Some("env") {
        for &tok in &tokens[1..] {
            let Some((k, v)) = tok.split_once('=') else {
                break;
            };
            match k {
                "GTK_IM_MODULE" | "QT_IM_MODULE" | "XMODIFIERS" if v.contains("fcitx") => {
                    tweaks.fcitx5_wayland_ime = true;
                }
                "DRI_PRIME" | "__NV_PRIME_RENDER_OFFLOAD" | "__GLX_VENDOR_LIBRARY_NAME" => {
                    tweaks.discrete_gpu_offload = true;
                }
                "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY" => {
                    if tweaks.proxy_url.is_empty() {
                        tweaks.proxy_url = v.to_string();
                    }
                }
                "GDK_SCALE" | "QT_SCALE_FACTOR" => {
                    if tweaks.hidpi_scale.is_empty() {
                        tweaks.hidpi_scale = v.to_string();
                    }
                }
                _ => extra_envs.push(tok.to_string()),
            }
        }
    }
    tweaks.extra_env = extra_envs.join(" ");

    if effective_exec.contains("--enable-wayland-ime") {
        tweaks.fcitx5_wayland_ime = true;
    }
    tweaks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_parses_desktop_tweaks_preserving_field_codes() {
        let orig = "/usr/bin/code --unity-launch %F";
        let tweaks = DesktopLaunchTweaks {
            fcitx5_wayland_ime: true,
            discrete_gpu_offload: true,
            proxy_url: "socks5://127.0.0.1:7890".to_string(),
            hidpi_scale: "1.5".to_string(),
            extra_env: "ELECTRON_OZONE_PLATFORM_HINT=auto".to_string(),
            extra_args: "--disable-gpu-sandbox".to_string(),
        };
        let exec = build_tweaked_exec(orig, &tweaks);
        assert!(exec.starts_with("env "));
        assert!(exec.contains("GTK_IM_MODULE=fcitx"));
        assert!(exec.contains("DRI_PRIME=1"));
        assert!(exec.contains("ALL_PROXY=socks5://127.0.0.1:7890"));
        assert!(exec.contains("GDK_SCALE=1.5"));
        assert!(exec.contains("ELECTRON_OZONE_PLATFORM_HINT=auto"));
        assert!(exec.contains("--enable-wayland-ime"));
        assert!(exec.ends_with("%F"));

        let parsed = parse_tweaks_from_exec(&exec, orig);
        assert!(parsed.fcitx5_wayland_ime);
        assert!(parsed.discrete_gpu_offload);
        assert_eq!(parsed.proxy_url, "socks5://127.0.0.1:7890");
        assert_eq!(parsed.hidpi_scale, "1.5");
        assert_eq!(parsed.extra_env, "ELECTRON_OZONE_PLATFORM_HINT=auto");
    }

    #[test]
    fn rewrites_and_restores_desktop_entry_cleanly() {
        let raw = "[Desktop Entry]\nName=Demo\nExec=/usr/bin/demo %U\nType=Application\n";
        let tweaked =
            rewrite_desktop_entry_exec(raw, "env DRI_PRIME=1 /usr/bin/demo %U", "/usr/bin/demo %U")
                .unwrap();
        assert!(tweaked.contains("# X-Coolview-Original-Exec=/usr/bin/demo %U"));
        assert!(tweaked.contains("Exec=env DRI_PRIME=1 /usr/bin/demo %U"));

        let restored = restore_original_exec_in_content(&tweaked, "/usr/bin/demo %U").unwrap();
        assert!(!restored.contains("X-Coolview-Original-Exec"));
        assert!(restored.contains("Exec=/usr/bin/demo %U"));
    }
}
