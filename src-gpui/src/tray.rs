/// Runtime Linux D-Bus `org.kde.StatusNotifierWatcher` availability probe.
///
/// Prevents Wayland/GNOME ghost processes: if no tray host (e.g. AppIndicator extension)
/// is registered on the session D-Bus, closing the window exits cleanly instead of hiding
/// to an invisible tray.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayCapabilities {
    pub status_notifier_available: bool,
}

impl TrayCapabilities {
    /// Probe whether a StatusNotifierWatcher host is active on this desktop session.
    pub fn probe() -> Self {
        Self {
            status_notifier_available: probe_status_notifier_watcher(),
        }
    }

    /// Whether closing the main window is allowed to minimize/hide to tray.
    pub fn can_close_to_tray(&self, user_prefers_tray: bool) -> bool {
        user_prefers_tray && self.status_notifier_available
    }
}

#[cfg(target_os = "linux")]
fn probe_status_notifier_watcher() -> bool {
    use std::process::Command;

    // Fast, dependency-free runtime check using `busctl` or `dbus-send` if available.
    // Falls back cleanly to `false` when no StatusNotifierWatcher exists (e.g. stock GNOME).
    if let Ok(output) = Command::new("busctl")
        .args([
            "--user",
            "get-property",
            "org.kde.StatusNotifierWatcher",
            "/StatusNotifierWatcher",
            "org.kde.StatusNotifierWatcher",
            "IsStatusNotifierHostRegistered",
        ])
        .output()
    {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            return stdout.contains("true");
        }
    }

    if let Ok(output) = Command::new("dbus-send")
        .args([
            "--session",
            "--dest=org.freedesktop.DBus",
            "--type=method_call",
            "--print-reply",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus.NameHasOwner",
            "string:org.kde.StatusNotifierWatcher",
        ])
        .output()
    {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            return stdout.contains("boolean true");
        }
    }

    false
}

#[cfg(not(target_os = "linux"))]
fn probe_status_notifier_watcher() -> bool {
    // Safe stub on non-Linux development platforms (macOS / Windows):
    // always close cleanly rather than hiding into a missing Linux tray.
    false
}
