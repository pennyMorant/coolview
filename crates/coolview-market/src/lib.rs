//! Cross-distro Linux App Market, GitHub/Flathub providers, streaming installer,
//! managed AppImage host, and 25-item developer environment provisioner.

pub mod catalog;
pub mod distro;
pub mod env_setup;
pub mod installer;
pub mod model;
pub mod providers;

pub use catalog::{curated_catalog, filter_curated_catalog};
pub use distro::{
    augmented_user_path, binary_in_path, detect_host_capabilities, host_command,
    pick_recommended_method, rank_methods_for_host,
};
pub use env_setup::{probe_all_environments, run_env_setup_streaming};
pub use installer::{
    CancelHandle, clear_completed_task_history, list_managed_apps, load_managed_apps,
    load_task_history, preview_install_command, run_market_install_streaming, save_task_history,
    strip_ansi_codes,
};
pub use model::*;
pub use providers::{
    parse_github_repo_input, resolve_github_latest_release, search_flathub, search_github_apps,
};
