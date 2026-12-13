<div align="center">
  <img src="./packaging/coolview.svg" width="96" height="96" alt="Coolview Icon" />
  <h1>Coolview</h1>
  <p><strong>Modern GPU-accelerated Linux desktop system monitor &amp; task manager</strong></p>
  <p>
    Built in <strong>Rust + <code>gpui-kit</code></strong> for Wayland &amp; X11 (Vulkan) &middot; Inspired by <a href="https://github.com/Ray-lea/Argus">Argus</a>
  </p>
  <p>
    <strong>English</strong> | <a href="./README.zh-CN.md">简体中文</a>
  </p>
  <p>
    <a href="https://github.com/pennyMorant/coolview/actions/workflows/release.yml"><img src="https://github.com/pennyMorant/coolview/actions/workflows/release.yml/badge.svg" alt="Build &amp; Release" /></a>
    <a href="https://github.com/pennyMorant/coolview/releases/tag/preview"><img src="https://img.shields.io/badge/preview-rolling%20build-38bdf8?style=flat-square" alt="Preview Build" /></a>
    <a href="https://github.com/pennyMorant/coolview/releases"><img src="https://img.shields.io/github/v/release/pennyMorant/coolview?include_prereleases&amp;style=flat-square&amp;color=22d3ee" alt="Release" /></a>
    <a href="./LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-3b82f6?style=flat-square" alt="License: MIT OR Apache-2.0" /></a>
    <img src="https://img.shields.io/badge/platform-Linux%20(Wayland%20%2F%20X11%20%2B%20Vulkan)-0f172a?style=flat-square" alt="Platform: Linux Wayland/X11 + Vulkan" />
  </p>
</div>

---

**Coolview** is a native, zero-WebView system telemetry hub and process manager crafted for modern Linux desktops (**Wayland / X11 + Vulkan**). Built with **Rust** and **`gpui-kit`**, it pairs spatial glass hierarchy and Linux-native Client-Side Decorations with the high-refresh telemetry engineering philosophy of [Argus](https://github.com/Ray-lea/Argus)—keeping resident memory around **30–60 MB** and 1,000-process incremental sampling within **1–3 ms**.

## Signature Features

- **Adaptive 120Hz / 1Hz GPU Spline Curves & Inline Time-Machine**
  - Renders silky **60/120Hz sub-frame interpolated Bezier curves** when the Performance workspace is focused on AC power, and automatically drops to **1Hz event-driven redraws** (zero idle GPU load) when unfocused, viewing process lists, or running on battery.
  - **Hover Scrubbing Time-Machine**: switch between `60s`, `15m`, `1h`, and `24h` persisted history right on the live chart and scrub across any spike to inspect the exact **Top culprit processes** and PSI stall metrics in an inline frosted-glass popover.
- **Linux `cgroup v2` Semantic App & Container Grouping**
  - Parses `systemd` and `cgroup v2` hierarchies to group workloads the way humans think about them—penetrating `bwrap` sandboxes to resolve real **Flatpak** app identities (`app-flatpak-*`) and badging **Docker / Podman** containers alongside native desktop apps and daemons.
- **Two-Tier Zero-Jank Memory Accounting + ZRAM + Linux PSI**
  - **Tier 1 (1Hz List)**: reads lightweight `/proc/<pid>/statm` to report accurate **Private memory (`RSS - Shared`)** without ever stalling the kernel on global `smaps` scans.
  - **Tier 2 (On-Demand Inspector)**: queries `/proc/<pid>/smaps_rollup` strictly for the single selected process in the Floating Inspector Card to visualize **Private / Shared PSS / Swap** breakdown, paired with system-wide **ZRAM compression ratio** and **Linux PSI** (`/proc/pressure/{cpu,memory,io}`) stall indicators.
- **Multi-GPU Telemetry with Zero Proprietary Compile Dependencies**
  - Tracks overall utilization, VRAM, temperature, power, and **per-process GPU usage** across **AMD / Intel** (DRM `sysfs` + `/proc/<pid>/fdinfo`) and **NVIDIA** via runtime `dlopen` of `libnvidia-ml.so.1` (**NVML**)—requiring zero proprietary headers at compile time.
- **Anti-Misclick Row-Order Freeze & File Lock Inspector**
  - Press `Space`—or simply right-click a row to open its context menu—to **freeze list row ordering** (`LIVE` &rarr; `FROZEN`) while live CPU/memory numbers continue updating in place. Every action binds to `ProcessIdentity(pid, starttime)` so rapid PID wraparound or sorting jumps never kill the wrong process.
  - Drag and drop any file or folder (or use the Diagnostics workspace / `Ctrl+K` Command Palette) to pinpoint processes holding open descriptors, memory maps, or `/proc/locks`, alongside fast Netlink `sock_diag` port-to-PID lookups.
- **Built-in Read-Only MCP Server & Wayland Single-Instance Wakeup**
  - Run `coolview --mcp` to expose a zero-mutation **Model Context Protocol** server over `stdio` so AI assistants can diagnose load spikes, PSI stalls, and systemd units locally.
  - Bind `coolview --toggle` to any compositor shortcut for instant window wakeup over `$XDG_RUNTIME_DIR/coolview.sock`, backed by startup `StatusNotifierWatcher` D-Bus detection so closing the window on tray-less vanilla GNOME never leaves a ghost background process.

---

## Installation

Coolview publishes two automated channels on [GitHub Releases](https://github.com/pennyMorant/coolview/releases):
- **Preview Channel ([`preview`](https://github.com/pennyMorant/coolview/releases/tag/preview))**: automatically built and updated on every push to `main` (and `v*-preview*` / `v*-rc*` tags).
- **Stable Release Channel (`Latest`)**: published whenever an official `vX.Y.Z` tag is pushed.

### One-Line CLI Installer (Auto-Detects Distro + Creates Desktop Launcher)

```bash
# Installs native .deb / .rpm when available, or AppImage -> ~/Applications + desktop launcher & icons
curl -fsSL https://raw.githubusercontent.com/pennyMorant/coolview/main/packaging/install.sh | sh
```

### Quick Try — Rolling Preview (`AppImage` / `.deb` / `.rpm`)

```bash
# Universal AppImage (no installation required)
curl -LO https://github.com/pennyMorant/coolview/releases/download/preview/Coolview-preview-x86_64.AppImage
chmod +x Coolview-preview-x86_64.AppImage
./Coolview-preview-x86_64.AppImage

# Debian / Ubuntu (.deb)
curl -LO https://github.com/pennyMorant/coolview/releases/download/preview/coolview_preview_amd64.deb
sudo apt install ./coolview_preview_amd64.deb

# Fedora / RHEL / openSUSE (.rpm)
sudo dnf install https://github.com/pennyMorant/coolview/releases/download/preview/coolview-preview.x86_64.rpm
```

### Official Stable Releases (`vX.Y.Z`)

#### Debian / Ubuntu (`.deb`)

```bash
curl -LO https://github.com/pennyMorant/coolview/releases/latest/download/coolview_0.1.0_amd64.deb
sudo apt install ./coolview_0.1.0_amd64.deb
```

#### Fedora / RHEL / openSUSE (`.rpm`)

```bash
# Fedora / RHEL
sudo dnf install https://github.com/pennyMorant/coolview/releases/latest/download/coolview-0.1.0.x86_64.rpm

# openSUSE Tumbleweed / Leap
sudo zypper install https://github.com/pennyMorant/coolview/releases/latest/download/coolview-0.1.0.x86_64.rpm
```

#### Universal Linux (`AppImage`)

```bash
curl -LO https://github.com/pennyMorant/coolview/releases/latest/download/Coolview-0.1.0-x86_64.AppImage
chmod +x Coolview-0.1.0-x86_64.AppImage
./Coolview-0.1.0-x86_64.AppImage
```

### Arch Linux (`PKGBUILD` / AUR)

Using an AUR helper (once published to AUR):

```bash
paru -S coolview
```

Or build directly from the bundled [`packaging/aur/PKGBUILD`](./packaging/aur/PKGBUILD):

```bash
git clone https://github.com/pennyMorant/coolview.git
cd coolview/packaging/aur
makepkg -si
```

### Flatpak

A Flatpak manifest template is provided in [`packaging/flatpak/io.github.pennymorant.Coolview.yml`](./packaging/flatpak/io.github.pennymorant.Coolview.yml):

```bash
flatpak-builder --user --install --force-clean build-flatpak \
  packaging/flatpak/io.github.pennymorant.Coolview.yml
flatpak run io.github.pennymorant.Coolview
```

> **Note on Flatpak Sandboxing**: Flatpak isolates applications inside a private PID namespace, which restricts full host `/proc/<pid>` visibility and `SIGTERM`/`SIGKILL` process control. For full host task management, prefer `.deb`, `.rpm`, `PKGBUILD`, or `AppImage`.

### Build from Source

Ensure Rust (stable toolchain supporting Edition 2024, Rust `1.85+`) and Vulkan / Wayland / XKB development headers are installed:

```bash
# Debian / Ubuntu
sudo apt install build-essential pkg-config libvulkan-dev libwayland-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev libfontconfig1-dev

# Fedora
sudo dnf install gcc pkgconf-pkg-config vulkan-loader-devel wayland-devel \
  libxkbcommon-devel libxkbcommon-x11-devel libxcb-devel fontconfig-devel

# Arch Linux
sudo pacman -S --needed base-devel pkgconf vulkan-icd-loader vulkan-headers \
  wayland libxkbcommon libxcb fontconfig
```

Compile and install:

```bash
git clone https://github.com/pennyMorant/coolview.git
cd coolview
cargo build --release -p coolview
sudo install -Dm755 target/release/coolview /usr/local/bin/coolview
coolview --install-desktop
```

---

## Global Shortcut (`Ctrl+Shift+Esc` via `coolview --toggle`)

Wayland intentionally forbids untrusted apps from sniffing global keystrokes. Instead, Coolview uses a lightweight Unix domain socket (`$XDG_RUNTIME_DIR/coolview.sock`) so binding your desktop environment's native shortcut manager to `coolview --toggle` launches or toggles Coolview instantaneously:

### GNOME

Open **Settings &rarr; Keyboard &rarr; View and Customize Shortcuts &rarr; Custom Shortcuts**, click **+**, and set:

- **Name**: `Coolview`
- **Command**: `coolview --toggle`
- **Shortcut**: `Ctrl+Shift+Escape`

Or configure it via `gsettings`:

```bash
gsettings set org.gnome.settings-daemon.plugins.media-keys custom-keybindings \
  "['/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/coolview/']"
gsettings set org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/coolview/ \
  name 'Coolview'
gsettings set org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/coolview/ \
  command 'coolview --toggle'
gsettings set org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/coolview/ \
  binding '<Control><Shift>Escape'
```

### KDE Plasma

1. Open **System Settings &rarr; Keyboard &rarr; Shortcuts**.
2. Click **Add New &rarr; Command or Script**.
3. Enter `coolview --toggle` as the command, name it **Coolview**, and assign **`Ctrl+Shift+Esc`**.

### Hyprland

Add the following binding (and optional floating rule) to `~/.config/hypr/hyprland.conf`:

```ini
bind = CTRL SHIFT, Escape, exec, coolview --toggle
```

---

## AI Performance Diagnostics (`coolview --mcp`)

Coolview ships a built-in, strictly **read-only** JSON-RPC 2.0 [Model Context Protocol (MCP)](https://modelcontextprotocol.io) server over `stdio`. No signals, service mutations, or network ports are exposed.

### Client Configuration (Claude Desktop / Cursor / Windsurf / Zed)

Add `coolview` to your client's `mcpServers` configuration (e.g. `~/.config/Claude/claude_desktop_config.json` or `.cursor/mcp.json`):

```json
{
  "mcpServers": {
    "coolview": {
      "command": "/usr/bin/coolview",
      "args": ["--mcp"]
    }
  }
}
```

### Exposed Read-Only MCP Tools

| Tool | Description |
| :--- | :--- |
| `get_system_overview` | Snapshot of host CPU, frequency/temperature/power, Memory + ZRAM ratio, Linux PSI pressure, GPUs, disk/net throughput, and battery. |
| `list_top_processes` | Top `1..=100` processes sorted by `cpu`, `memory` (Private bytes), `disk`, or `gpu` with `cgroup v2` origin badges (`Flatpak`, `Docker`, etc.). |
| `query_history_spikes` | Scans historical telemetry (`10s..=24h`) for peak load spikes and returns the PSI stall metrics and culprit Top processes recorded at each spike. |
| `list_services` | Lists system and user `systemd` services with optional substring `filter` and `active_only` filtering. |

---

## CLI Flags

```text
Usage: coolview [OPTIONS]

Options:
      --mock     Use deterministic mock telemetry backend for UI development & testing
      --mcp      Run read-only stdio MCP server for AI diagnostics
      --toggle   Toggle an already-running Coolview instance window via Unix socket IPC
  -h, --help     Print help
  -V, --version  Print version
```

---

## Architecture & Contributing

Coolview is structured as a pragmatic 4-crate Rust workspace (`coolview-core`, `coolview-view-logic`, `coolview-app`, and `src-gpui`) with zero DTO duplication and `<0.2s` pure-Rust view-model unit tests.

- Architecture & dataflow specification: [`ARCHITECTURE.md`](./ARCHITECTURE.md)
- Contributor setup, `--mock` cross-platform UI workflow & PR guidelines: [`CONTRIBUTING.md`](./CONTRIBUTING.md)

## License

Dual-licensed under either of:

- **MIT License** ([`LICENSE-MIT`](./LICENSE-MIT) or <https://opensource.org/licenses/MIT>)
- **Apache License, Version 2.0** ([`LICENSE-APACHE`](./LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)

at your option.
