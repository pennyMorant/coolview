//! Cross-distro Linux App Market, GitHub/Flathub providers, streaming installer,
//! managed AppImage host, third-party GitHub update tracker, and 25-item developer
//! environment provisioner.

pub mod catalog;
pub mod distro;
pub mod env_setup;
pub mod installer;
pub mod model;
pub mod profile_snapshot;
pub mod providers;
pub mod rule_providers;
pub mod third_party_updates;

pub use catalog::{curated_catalog, filter_curated_catalog};
pub use coolview_rules::RuleRegistry;
pub use distro::{
    augmented_user_path, binary_in_path, detect_host_capabilities, host_command,
    pick_recommended_method, rank_methods_for_host,
};
pub use env_setup::{probe_all_environments, run_env_setup_streaming};
pub use installer::{
    CancelHandle, SleepInhibitGuard, clear_completed_task_history, list_managed_apps,
    load_managed_apps, load_task_history, preview_install_command, run_market_install_streaming,
    save_task_history, strip_ansi_codes,
};
pub use model::*;
pub use profile_snapshot::{
    CustomRuleSnapshot, MachineProfileSnapshot, PROFILE_SCHEMA_VERSION, ProfileDiffPlan,
    ProfileRestoreItem, RestoreItemKind, RestoreItemStatus, diff_machine_profile,
    export_machine_profile, parse_profile_toml, run_profile_restore_streaming,
    serialize_profile_toml, write_profile_to_file,
};
pub use providers::{
    GitHubReleaseDetails, fetch_github_latest_release_cached, parse_github_repo_input,
    resolve_github_latest_release, search_flathub, search_github_apps,
};
pub use rule_providers::{
    ResolvedRuleUpdate, apply_local_package_upgrade, cleanup_rollback_backup,
    install_local_archive_to_directory, resolve_rule_update, rollback_directory_backup,
};
pub use third_party_updates::{
    ThirdPartySoftwareItem, ThirdPartySource, ThirdPartyUpdateReport, ThirdPartyUpdateStatus,
    TrackedAppRecord, TrackedTargetKind, add_manual_tracked_repo,
    add_manual_tracked_repo_with_options, bind_repo_to_item, export_tracked_apps_json,
    format_size_human, has_rollback_backup, import_tracked_apps_json, is_newer_version,
    load_tracked_apps, remove_tracked_app, rollback_backup_path_for, rollback_third_party_update,
    run_batch_third_party_updates_streaming, run_third_party_update_streaming,
    scan_and_check_third_party_updates, set_ignored_third_party_version, tracked_manifest_path,
    upsert_tracked_app, version_tags_match,
};
