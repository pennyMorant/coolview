//! Application orchestration layer for Coolview:
//! multi-tier sampling scheduler, unified `AppHub`, XDG settings,
//! Unix socket single-instance IPC, read-only MCP stdio server, and Linux auto-updater.

use coolview_core::error::CoreError;
use thiserror::Error;

pub mod apps;
pub mod cleaner;
pub mod containers;
pub mod desktop_tweaker;
pub mod disk_radar;
pub mod history_storage;
pub mod hub;
pub mod mcp;
pub mod scheduler;
pub mod settings;
pub mod single_instance;
pub mod system_packages;
pub mod updater;

pub type AppResult<T> = Result<T, AppError>;

#[derive(Debug, Error)]
pub enum AppError {
    #[error(transparent)]
    Core(#[from] CoreError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("configuration error: {0}")]
    Config(String),
}

pub use apps::{
    AppSource, InstalledApp, ResidualPath, UninstallResult, is_protected_package,
    preview_uninstall_command, scan_installed_apps, scan_installed_apps_with_mode,
    scan_residual_paths, uninstall_app,
};
pub use cleaner::{
    CleanupCategory, CleanupRisk, CleanupRuleScan, CleanupRunItemResult, CleanupRunSummary,
    audit_log_path, load_whitelist, run_cleanup_rules, safe_clear_dir_contents, save_whitelist,
    scan_all_rules, toggle_whitelist_entry, validate_safe_delete_path, whitelist_path,
};
pub use containers::{
    ContainerAction, ContainerInfo, ContainerInventory, ContainerRuntime, fetch_container_logs,
    open_container_shell, probe_containers, prune_container_cache, run_container_action,
};
pub use desktop_tweaker::{
    DesktopLaunchTweaks, DesktopTweakStatus, apply_desktop_tweaks, build_tweaked_exec,
    load_desktop_tweaks, reset_desktop_tweaks,
};
pub use disk_radar::{
    DiskRadarNode, DiskRadarRootOption, DiskRadarScan, find_node_by_path, list_radar_roots,
    scan_directory,
};
pub use history_storage::{DEFAULT_HISTORY_MAX_AGE_SECS, HistoryPersistence};
pub use hub::{AppHub, ServiceAction};
pub use mcp::{handle_mcp_request, run_mcp_stdio_server};
pub use scheduler::ActivePage;
pub use settings::{AppLanguage, AppSettings, ChartRefreshMode, UpdateChannel};
pub use single_instance::{socket_path, spawn_toggle_listener, try_send_toggle};
pub use system_packages::{
    PackageRiskLevel, RemovalImpactPreview, SystemPackageInfo, SystemPackageReport,
    SystemPkgManagerKind, UpgradablePackage, build_system_remove_command,
    build_system_upgrade_command, classify_package_risk, format_command_preview,
    is_kernel_or_driver_package, preview_system_package_removal, scan_system_packages_with_mode,
};
pub use updater::{
    BuildInfo, GITHUB_REPO_SLUG, InstallKind, ReleaseTransport, SystemHttpTransport,
    TransportError, UpdateCandidate, UpdateStatus, check_for_updates, download_and_install_update,
    relaunch_process, updates_cache_dir,
};
