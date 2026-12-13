use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

/// Canonical FreeDesktop application ID matching `coolview.desktop`,
/// Wayland `xdg_toplevel.set_app_id`, and X11 `WM_CLASS` / `StartupWMClass`.
pub const APP_ID: &str = "coolview";

/// Human-readable window and desktop application name.
pub const APP_NAME: &str = "Coolview";

const ICON_SVG: &str = include_str!("../../packaging/coolview.svg");
const ICON_PNG_64: &[u8] = include_bytes!("../../packaging/icons/coolview-64.png");
const ICON_PNG_128: &[u8] = include_bytes!("../../packaging/icons/coolview-128.png");
const ICON_PNG_256: &[u8] = include_bytes!("../../packaging/icons/coolview-256.png");

/// Resolve the runtime Wayland `app_id` / X11 `WM_CLASS`.
/// Defaults to `"coolview"` for `.deb`, `.rpm`, `AppImage`, and AUR packages,
/// while honoring `$FLATPAK_ID` when running inside a Flatpak sandbox.
pub fn resolve_app_id() -> String {
    std::env::var("FLATPAK_ID")
        .ok()
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| APP_ID.to_string())
}

/// Decode the embedded 128x128 RGBA brand icon for X11 `_NET_WM_ICON` window property.
pub fn load_window_icon() -> Option<Arc<image::RgbaImage>> {
    let decoded =
        image::load_from_memory_with_format(ICON_PNG_128, image::ImageFormat::Png).ok()?;
    Some(Arc::new(decoded.into_rgba8()))
}

/// Ensure Wayland/X11 desktop environments and Docks can resolve `coolview.desktop`
/// and `Icon=coolview` even when Coolview is launched as a portable `AppImage`,
/// standalone `.tar.gz` binary, or `cargo run` without system-wide `/usr/share` packages.
pub fn ensure_linux_desktop_assets() {
    if !cfg!(target_os = "linux") || std::env::var_os("FLATPAK_ID").is_some() {
        return;
    }

    let system_desktop = Path::new("/usr/share/applications/coolview.desktop").is_file();
    let system_svg = Path::new("/usr/share/icons/hicolor/scalable/apps/coolview.svg").is_file();
    let system_png = Path::new("/usr/share/icons/hicolor/256x256/apps/coolview.png").is_file();
    let appimage_path = std::env::var("APPIMAGE")
        .ok()
        .filter(|val| !val.trim().is_empty());

    // Skip user-local writes when full system package assets exist and not running from AppImage.
    if system_desktop && system_svg && system_png && appimage_path.is_none() {
        return;
    }

    let Some(data_dir) = dirs::data_local_dir() else {
        return;
    };

    let install_desktop_entry = !system_desktop || appimage_path.is_some();
    let exec_target = appimage_path
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok());

    if let Err(err) = sync_user_xdg_assets(&data_dir, exec_target.as_deref(), install_desktop_entry)
    {
        tracing::debug!("Skipped user XDG desktop icon sync: {err}");
    }
}

/// Explicitly installs/updates the user-local desktop launcher (`~/.local/share/applications/coolview.desktop`)
/// and hicolor icons for the current executable (used by `coolview --install-desktop`).
pub fn install_desktop_launcher_cli() -> io::Result<PathBuf> {
    let data_dir = dirs::data_local_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "could not resolve XDG data dir"))?;
    let exec_target = std::env::var("APPIMAGE")
        .ok()
        .filter(|val| !val.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "could not resolve executable path")
        })?;

    sync_user_xdg_assets(&data_dir, Some(&exec_target), true)?;
    refresh_user_desktop_caches(&data_dir);
    Ok(data_dir.join("applications/coolview.desktop"))
}

fn sync_user_xdg_assets(
    data_dir: &Path,
    exec_target: Option<&Path>,
    install_desktop_entry: bool,
) -> io::Result<()> {
    let hicolor = data_dir.join("icons/hicolor");
    let mut changed = false;
    changed |= write_if_changed(
        &hicolor.join("scalable/apps/coolview.svg"),
        ICON_SVG.as_bytes(),
    )?;
    changed |= write_if_changed(&hicolor.join("64x64/apps/coolview.png"), ICON_PNG_64)?;
    changed |= write_if_changed(&hicolor.join("128x128/apps/coolview.png"), ICON_PNG_128)?;
    changed |= write_if_changed(&hicolor.join("256x256/apps/coolview.png"), ICON_PNG_256)?;
    changed |= write_if_changed(&data_dir.join("icons/coolview.png"), ICON_PNG_256)?;

    if install_desktop_entry && let Some(exec_path) = exec_target {
        let desktop_contents = format_desktop_entry(exec_path);
        changed |= write_if_changed(
            &data_dir.join("applications/coolview.desktop"),
            desktop_contents.as_bytes(),
        )?;
    }

    if changed && cfg!(target_os = "linux") {
        refresh_user_desktop_caches(data_dir);
    }

    Ok(())
}

fn refresh_user_desktop_caches(data_dir: &Path) {
    let apps_dir = data_dir.join("applications");
    let _ = Command::new("update-desktop-database")
        .arg(&apps_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .output();

    let hicolor_dir = data_dir.join("icons/hicolor");
    let _ = Command::new("gtk-update-icon-cache")
        .args(["-f", "-t"])
        .arg(&hicolor_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .output();
}

fn format_desktop_entry(exec_path: &Path) -> String {
    let raw = exec_path.to_string_lossy();
    let quoted_exec = if raw.contains([' ', '\t', '"', '\\']) {
        let escaped = raw.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        raw.into_owned()
    };

    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=Coolview\n\
         GenericName=System Monitor\n\
         Comment=GPU-accelerated Linux system monitor, process manager, and telemetry hub\n\
         Exec={quoted_exec}\n\
         Icon=coolview\n\
         Terminal=false\n\
         Categories=System;Monitor;\n\
         Keywords=task manager;system monitor;cpu;gpu;memory;processes;\n\
         StartupNotify=true\n\
         StartupWMClass=coolview\n"
    )
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    if let Ok(existing) = fs::read(path)
        && existing == bytes
    {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, bytes)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_window_icon_decodes_to_128px_rgba() {
        let icon = load_window_icon().expect("embedded PNG icon must decode");
        assert_eq!(icon.width(), 128);
        assert_eq!(icon.height(), 128);
        // Corners outside the squircle must remain transparent.
        assert_eq!(icon.get_pixel(0, 0).0[3], 0);
        // Center area inside the chassis must be opaque.
        assert_eq!(icon.get_pixel(64, 64).0[3], 255);
    }

    #[test]
    fn user_xdg_sync_writes_icons_and_desktop_entry() {
        let temp_dir =
            std::env::temp_dir().join(format!("coolview-xdg-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp_dir);

        let fake_appimage = Path::new("/home/linux/Applications/Coolview Preview.AppImage");
        sync_user_xdg_assets(&temp_dir, Some(fake_appimage), true).expect("sync XDG assets");

        assert!(
            temp_dir
                .join("icons/hicolor/scalable/apps/coolview.svg")
                .is_file()
        );
        assert!(
            temp_dir
                .join("icons/hicolor/256x256/apps/coolview.png")
                .is_file()
        );
        let desktop =
            fs::read_to_string(temp_dir.join("applications/coolview.desktop")).expect("desktop");
        assert!(desktop.contains("Exec=\"/home/linux/Applications/Coolview Preview.AppImage\""));
        assert!(desktop.contains("Icon=coolview"));
        assert!(desktop.contains("StartupWMClass=coolview"));

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
