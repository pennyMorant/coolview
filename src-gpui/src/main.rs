mod app_icons;
mod command_palette;
mod desktop_integration;
mod i18n;
mod market_icons;
mod state;
mod theme;
mod tray;
mod update_popover;
mod views;
mod widgets;
mod workspace;

use std::sync::Arc;

use anyhow::Result;
use clap::Parser;
use coolview_app::{AppHub, run_mcp_stdio_server, single_instance};
use gpui_kit::{
    AppContext, AssetSource, Bounds, SharedString, Size, TaskExt, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowOptions, px,
};

gpui_kit::assets::icon_assets!(
    CoolviewIcons,
    [
        Layers,
        Activity,
        Cpu,
        Package,
        ServerCog,
        Network,
        Settings,
        Sun,
        Moon,
        Search,
        PanelLeftOpen,
        PanelLeftClose,
        Palette,
        Gauge,
        Bot,
        CircleArrowUp,
        Box,
        Terminal,
        ChevronRight,
        ChevronDown,
        Clock,
        Monitor,
        Zap,
        Leaf,
        Copy,
        Check,
        HardDrive,
        Thermometer,
        X,
        Shield,
        TriangleAlert,
        Play,
        Pause,
        RefreshCw,
        Download,
        Trash,
        ChevronUp,
    ]
);

/// Composite asset source bundling Coolview's Lucide SVG icons together with `gpui-component`'s
/// default component icons (`Assets`).
#[derive(Clone, Copy, Debug, Default)]
struct CoolviewAssets;

impl AssetSource for CoolviewAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some(bytes) = CoolviewIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut out = CoolviewIcons.list(path)?;
        out.extend(gpui_kit::assets::Assets.list(path)?);
        Ok(out)
    }
}
use tracing_subscriber::EnvFilter;

use crate::tray::TrayCapabilities;
use crate::workspace::WorkspaceView;

#[derive(Debug, Parser)]
#[command(
    name = "coolview",
    version,
    about = "GPU-accelerated Linux system monitor & task manager"
)]
struct CliArgs {
    /// Use deterministic mock telemetry backend for UI development & testing
    #[arg(long)]
    mock: bool,

    /// Run read-only stdio MCP server for AI diagnostics
    #[arg(long)]
    mcp: bool,

    /// Toggle an already-running Coolview instance window via Unix socket IPC
    #[arg(long)]
    toggle: bool,

    /// Install or refresh Coolview's desktop launcher and hicolor icons, then exit
    #[arg(long)]
    install_desktop: bool,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

    let args = CliArgs::parse();

    // 0. Handle `--install-desktop` headless launcher & icon installation.
    if args.install_desktop {
        let path = desktop_integration::install_desktop_launcher_cli()?;
        println!("Installed Coolview desktop launcher: {}", path.display());
        return Ok(());
    }

    // 1. Handle `--toggle` fast path for Wayland/X11 global shortcut wakeups.
    if args.toggle && single_instance::try_send_toggle() {
        return Ok(());
    }

    // 2. Handle `--mcp` headless stdio AI diagnostics server mode.
    if args.mcp {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        let hub = rt.block_on(async { AppHub::start(args.mock) })?;
        run_mcp_stdio_server(hub)?;
        return Ok(());
    }

    // 3. Normal GUI mode: initialize background Tokio runtime & AppHub telemetry scheduler.
    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?,
    );
    let hub = rt.block_on(async { AppHub::start(args.mock) })?;

    // Register Unix socket single-instance listener for future `--toggle` invocations.
    let _ipc_handle = rt.block_on(async {
        single_instance::spawn_toggle_listener(Arc::new(|| {
            tracing::info!("Received --toggle IPC wakeup signal");
        }))
    });

    // Probe D-Bus StatusNotifierWatcher once at startup to prevent GNOME ghost processes.
    let tray_caps = TrayCapabilities::probe();

    // Ensure Wayland/X11 desktop & Dock icon assets exist (including portable AppImage launches).
    desktop_integration::ensure_linux_desktop_assets();

    // Warm up Linux `.desktop` & icon-theme index in a background thread.
    app_icons::warmup_async();

    // Launch GPUI desktop window with Linux modern Client-Side Decorations (no macOS traffic lights).
    gpui_kit::application()
        .with_assets(CoolviewAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let app_id = desktop_integration::resolve_app_id();
            cx.set_app_identity(&app_id, desktop_integration::APP_NAME);
            crate::theme::init_font_families(cx);
            crate::theme::sync_gpui_theme(hub.settings().dark_mode, cx);

            let bounds = Bounds::centered(None, Size::new(px(1240.0), px(780.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(Size::new(px(760.0), px(540.0))),
                titlebar: None,
                window_background: WindowBackgroundAppearance::Transparent,
                window_decorations: Some(WindowDecorations::Client),
                app_id: Some(app_id),
                icon: desktop_integration::load_window_icon(),
                ..Default::default()
            };

            let hub_for_window = hub.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title(desktop_integration::APP_NAME);
                cx.new(|cx| WorkspaceView::new(hub_for_window, tray_caps, window, cx))
            })
            .detach_and_log_err(cx);
        });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::assets::IconName;

    #[test]
    fn all_coolview_sidebar_and_topbar_svg_icons_are_embedded() {
        let required = [
            IconName::Layers,
            IconName::Activity,
            IconName::Cpu,
            IconName::Package,
            IconName::ServerCog,
            IconName::Network,
            IconName::Settings,
            IconName::Sun,
            IconName::Moon,
            IconName::Search,
            IconName::PanelLeftOpen,
            IconName::PanelLeftClose,
            IconName::Palette,
            IconName::Gauge,
            IconName::Bot,
            IconName::CircleArrowUp,
            IconName::Box,
            IconName::Terminal,
            IconName::ChevronRight,
            IconName::ChevronDown,
            IconName::Clock,
            IconName::Monitor,
            IconName::Zap,
            IconName::Leaf,
            IconName::Copy,
            IconName::Check,
            IconName::HardDrive,
            IconName::Thermometer,
            IconName::X,
            IconName::Shield,
            IconName::TriangleAlert,
            IconName::Play,
            IconName::Pause,
            IconName::RefreshCw,
            IconName::Download,
            IconName::Trash,
            IconName::ChevronUp,
        ];
        for icon in required {
            let path = icon.path();
            let loaded = CoolviewAssets
                .load(path.as_ref())
                .expect("asset load should not error");
            assert!(
                loaded.as_ref().is_some_and(|b| !b.is_empty()),
                "SVG icon `{path}` must be embedded in CoolviewAssets"
            );
        }
    }
}
