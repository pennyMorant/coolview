# Contributing to Coolview

Thank you for your interest in contributing to **Coolview**! This guide covers our Cargo workspace architecture, cross-platform `--mock` UI development workflow, engineering invariants, and pre-PR checks.

For deep architectural specifications and dataflow diagrams, please read [`ARCHITECTURE.md`](./ARCHITECTURE.md).

---

## 1. Workspace Architecture

Coolview is organized as a strict yet zero-DTO-overhead 4-crate Rust workspace:

```text
coolview/
├── crates/
│   ├── coolview-core/        # Pure domain models + OS telemetry backends + 24h RingBuffer history
│   ├── coolview-view-logic/  # Pure Rust view models (0 OS/UI deps; <0.2s unit tests)
│   └── coolview-app/         # Sampling scheduler, watch::Channel bus, Unix IPC (--toggle), stdio MCP (--mcp)
├── src-gpui/                 # Thin GPU-accelerated UI layer built on gpui-kit (binary: `coolview`)
└── packaging/                # .desktop, SVG icon, AppImage builder, Arch PKGBUILD, Flatpak manifest
```

### Crate Responsibilities & Boundaries

1. **`coolview-core`**
   - `coolview_core::model` defines pure, I/O-free domain structs (`SystemSnapshot`, `ProcessIdentity(pid, starttime)`, `ProcessOrigin`, `PsiMetrics`, `ZramInfo`, etc.) shared across layers without redundant DTO conversion.
   - `coolview_core::backend` implements `SystemBackend`, `ProcessController`, and `ServiceController` for:
     - `linux`: `/proc`, `/sys`, `cgroup v2` Flatpak/container attribution, `(pid, starttime)` static cache, two-tier `statm` + on-demand `smaps_rollup` PSS accounting, DRM `fdinfo`, dynamic `dlopen` NVML, Netlink `sock_diag`, and `systemd` / `udisks2` D-Bus.
     - `macos` & `mock`: local cross-platform development and deterministic waveform/spike simulation.
2. **`coolview-view-logic`**
   - **Must remain 100% free of OS syscalls, `tokio`, `coolview-app`, and `gpui-kit` dependencies.**
   - Only reads `coolview_core::model` types to compute `cgroup` app grouping, process trees, anti-misclick `OrderSnapshot` row-freeze state machines, micro-bar ratios, Time-Machine hover scrubbing nearest-neighbor lookups, and unit formatting.
3. **`coolview-app`**
   - Orchestrates background `Fast / Slow / On-Demand` sampling threads, publishes immutable `Arc<SystemSnapshot>` frames over a zero-contention `tokio::sync::watch` channel, manages XDG settings, handles `$XDG_RUNTIME_DIR/coolview.sock` single-instance `--toggle` IPC, and serves the read-only JSON-RPC 2.0 stdio MCP server (`--mcp`).
4. **`src-gpui`**
   - Renders the 4 workspaces (*Processes*, *Performance & Time-Machine*, *Services & Containers*, *Network & File Locks*), right-aligned Linux Client-Side Decorations (CSD), `Ctrl+K` Command Palette, and adaptive 120Hz/1Hz spline canvases.

### Core Engineering Invariants

- **Zero I/O inside `Render::render()`**: UI render passes must never read `/proc`, query D-Bus, or block on mutexes. All data enters via `Arc<SystemSnapshot>` or async on-demand tasks.
- **Two-tier memory sampling**: Never scan `/proc/*/smaps_rollup` across all processes. High-frequency list ticks read `/proc/<pid>/statm` (`Private = RSS - Shared`); `smaps_rollup` is queried exclusively for the single selected process in the Floating Inspector.
- **`(pid, starttime)` identity**: Cache static metadata (`cmdline`, `exe`, `cgroup`) keyed by `ProcessIdentity` and bind all signal/renice actions to `ProcessIdentity` to prevent PID-wraparound mis-targeting.
- **Adaptive refresh rate**: Request continuous animation frames (`60/120Hz`) **only** when the Performance view is active, the window is focused, and the system is not on battery/power-saver mode; otherwise redraw strictly at `1Hz` when new snapshots arrive.

---

## 2. Cross-Platform Development Workflow (`--mock`)

You can develop and test Coolview's UI, Time-Machine scrubber, container/Flatpak badges, and MCP server on **both Linux and macOS** without root privileges or specific GPU hardware by passing `--mock`:

```bash
# Launch the GPUI desktop UI with deterministic waves, load spikes, Flatpak & Docker workloads
cargo run -p coolview -- --mock

# Smoke-test the read-only MCP stdio server against mock telemetry
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"query_history_spikes","arguments":{"range_secs":120,"metric":"cpu","top_n":3}}}' \
  | cargo run -p coolview -- --mcp --mock
```

For rapid iteration on sorting, `OrderSnapshot` row freezing, `cgroup v2` grouping, or Time-Machine scrubbing math, run the pure view-logic unit tests (typically completes in `<0.2s`):

```bash
cargo test -p coolview-view-logic -p coolview-core
```

---

## 3. Linux Packaging Verification

When modifying desktop assets (`packaging/coolview.desktop`, `packaging/coolview.svg`) or installation metadata (`src-gpui/Cargo.toml`):

- **Debian / Ubuntu (`.deb`)**: `cargo deb -p coolview`
- **Fedora / RHEL / openSUSE (`.rpm`)**: `cargo generate-rpm -p src-gpui`
- **AppImage**: `cargo build --release -p coolview && ./packaging/build-appimage.sh`
- **Arch Linux**: test `makepkg -f` inside `packaging/aur/`
- **Flatpak**: validate `packaging/flatpak/io.github.pennymorant.Coolview.yml` with `flatpak-builder`

---

## 4. Pre-PR Checklist

Before opening a Pull Request, please verify all three checks pass locally with zero warnings:

```bash
# 1. Check formatting
cargo fmt --all -- --check

# 2. Lint all workspace crates and targets with warnings denied
cargo clippy --workspace --all-targets -- -D warnings

# 3. Run the full test suite
cargo test --workspace
```

By contributing to Coolview, you agree that your contributions will be dual-licensed under the **MIT** and **Apache-2.0** licenses (matching `Cargo.toml`).
