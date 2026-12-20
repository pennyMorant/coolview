//! Machine Profile Snapshot (`coolview-profile.toml`) — portable, credential-free
//! export, cross-distro diffing, and one-click environment restoration.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::catalog::curated_catalog;
use crate::distro::host_command;
use crate::env_setup::{probe_all_environments, run_env_setup_streaming};
use crate::installer::{CancelHandle, SleepInhibitGuard, run_market_install_streaming};
use crate::model::{HostCapabilities, PkgManager};
use crate::third_party_updates::{TrackedAppRecord, load_tracked_apps, upsert_tracked_app};

pub const PROFILE_SCHEMA_VERSION: u32 = 1;

/// User-defined TOML rule file captured from `~/.config/coolview/update_rules.d/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomRuleSnapshot {
    pub filename: String,
    pub content: String,
}

/// Portable, credential-free machine setup snapshot (`coolview-profile.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineProfileSnapshot {
    pub schema_version: u32,
    pub exported_at_unix: u64,
    pub source_distro: String,
    pub source_pkg_manager: String,
    #[serde(default)]
    pub curated_app_ids: Vec<String>,
    #[serde(default)]
    pub flatpak_app_ids: Vec<String>,
    #[serde(default)]
    pub env_item_ids: Vec<String>,
    #[serde(default)]
    pub rule_ids: Vec<String>,
    #[serde(default)]
    pub tracked_apps: Vec<TrackedAppRecord>,
    #[serde(default)]
    pub manual_system_packages: Vec<String>,
    #[serde(default)]
    pub custom_rule_files: Vec<CustomRuleSnapshot>,
}

/// Kind of item inside a [`ProfileDiffPlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RestoreItemKind {
    CuratedApp,
    FlatpakApp,
    EnvItem,
    TrackedRepo,
    SystemPackage,
    CustomRule,
    ManualRuleGuide,
}

/// Readiness status of an item when diffed against the target machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RestoreItemStatus {
    AlreadyInstalled,
    ReadyToInstall,
    CrossDistroNeedsConfirm,
    ManualGuideOnly,
}

/// Single actionable row in a machine profile restore plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileRestoreItem {
    pub id: String,
    pub title: String,
    pub kind: RestoreItemKind,
    pub status: RestoreItemStatus,
    pub detail: String,
    pub selected: bool,
    pub target_ref: String,
}

/// Diff between an imported [`MachineProfileSnapshot`] and the current machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileDiffPlan {
    pub source_distro: String,
    pub target_distro: String,
    pub is_cross_distro: bool,
    pub items: Vec<ProfileRestoreItem>,
}

impl ProfileDiffPlan {
    pub fn ready_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.status == RestoreItemStatus::ReadyToInstall)
            .count()
    }

    pub fn already_installed_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.status == RestoreItemStatus::AlreadyInstalled)
            .count()
    }
}

/// Captures the current machine's portable software & dev environment snapshot.
/// Never reads or exports credentials, tokens, SSH keys, or browser profiles.
pub fn export_machine_profile(
    caps: &HostCapabilities,
    manual_system_packages: &[String],
    flatpak_app_ids: &[String],
) -> MachineProfileSnapshot {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let pkg_set: HashSet<String> = manual_system_packages
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let fp_set: HashSet<String> = flatpak_app_ids
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();

    // Identify installed curated catalog apps (cross-distro portable IDs).
    let mut curated_app_ids: Vec<String> = Vec::new();
    let mut matched_pkg_names: HashSet<String> = HashSet::new();
    for app in curated_catalog() {
        let matched = app.methods.iter().any(|m| match m {
            crate::model::InstallMethod::SystemPackage { package, .. } => {
                pkg_set.contains(&package.to_ascii_lowercase())
            }
            crate::model::InstallMethod::Flathub { app_id } => {
                fp_set.contains(&app_id.to_ascii_lowercase())
            }
            _ => false,
        });
        if matched {
            curated_app_ids.push(app.id.clone());
            for m in &app.methods {
                if let crate::model::InstallMethod::SystemPackage { package, .. } = m {
                    matched_pkg_names.insert(package.to_ascii_lowercase());
                }
            }
        }
    }
    curated_app_ids.sort();
    curated_app_ids.dedup();

    // Probe installed Env Setup components.
    let mut env_item_ids: Vec<String> = probe_all_environments(caps)
        .into_iter()
        .filter(|e| e.installed)
        .map(|e| e.id)
        .collect();
    env_item_ids.sort();
    env_item_ids.dedup();

    // Probe locally detected declarative rules (e.g. Android Studio, JetBrains, Discord).
    let registry = coolview_rules::RuleRegistry::load_default();
    let mut rule_ids: Vec<String> = registry
        .all()
        .iter()
        .filter(|r| coolview_rules::probe_rule_local_install(r).is_some())
        .map(|r| r.id.clone())
        .collect();
    rule_ids.sort();
    rule_ids.dedup();

    // Load user custom rule files from `~/.config/coolview/update_rules.d/`.
    let mut custom_rule_files: Vec<CustomRuleSnapshot> = Vec::new();
    if let Some(dir) = coolview_rules::RuleRegistry::default_user_rules_dir()
        && let Ok(entries) = fs::read_dir(&dir)
    {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("toml")
                && let (Some(fname), Ok(content)) = (
                    p.file_name().and_then(|n| n.to_str()),
                    fs::read_to_string(&p),
                )
            {
                custom_rule_files.push(CustomRuleSnapshot {
                    filename: fname.to_string(),
                    content,
                });
            }
        }
    }
    custom_rule_files.sort_by(|a, b| a.filename.cmp(&b.filename));

    // Keep remaining manual system packages that aren't already represented by curated_app_ids,
    // excluding core OS/kernel packages via coolview_rules.
    let mut remaining_sys: Vec<String> = manual_system_packages
        .iter()
        .filter(|p| {
            let low = p.to_ascii_lowercase();
            !matched_pkg_names.contains(&low) && !coolview_rules::is_kernel_or_driver_pkg(&low)
        })
        .cloned()
        .collect();
    remaining_sys.sort();
    remaining_sys.dedup();

    let mut clean_flatpaks: Vec<String> = flatpak_app_ids.to_vec();
    clean_flatpaks.sort();
    clean_flatpaks.dedup();

    MachineProfileSnapshot {
        schema_version: PROFILE_SCHEMA_VERSION,
        exported_at_unix: now,
        source_distro: caps.distro_id.clone(),
        source_pkg_manager: pkg_manager_tag(caps.pkg_manager).to_string(),
        curated_app_ids,
        flatpak_app_ids: clean_flatpaks,
        env_item_ids,
        rule_ids,
        tracked_apps: load_tracked_apps(),
        manual_system_packages: remaining_sys,
        custom_rule_files,
    }
}

/// Serializes a snapshot to clean, human-readable TOML.
pub fn serialize_profile_toml(profile: &MachineProfileSnapshot) -> Result<String, String> {
    toml::to_string_pretty(profile).map_err(|e| format!("Failed to serialize profile TOML: {e}"))
}

/// Parses a `coolview-profile.toml` document and validates its schema version.
pub fn parse_profile_toml(raw: &str) -> Result<MachineProfileSnapshot, String> {
    let parsed: MachineProfileSnapshot =
        toml::from_str(raw).map_err(|e| format!("Invalid coolview-profile.toml: {e}"))?;
    if parsed.schema_version == 0 || parsed.schema_version > PROFILE_SCHEMA_VERSION {
        return Err(format!(
            "Unsupported profile schema_version {} (supported: 1..={PROFILE_SCHEMA_VERSION})",
            parsed.schema_version
        ));
    }
    Ok(parsed)
}

/// Writes the exported profile TOML to `dest_path`.
pub fn write_profile_to_file(
    profile: &MachineProfileSnapshot,
    dest_path: &Path,
) -> Result<usize, String> {
    let toml_str = serialize_profile_toml(profile)?;
    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }
    fs::write(dest_path, &toml_str)
        .map_err(|e| format!("Failed to write {}: {e}", dest_path.display()))?;
    Ok(toml_str.len())
}

/// Compares an imported snapshot against the current host and produces a safe restore plan.
pub fn diff_machine_profile(
    profile: &MachineProfileSnapshot,
    caps: &HostCapabilities,
    current_sys_pkgs: &[String],
    current_flatpaks: &[String],
) -> ProfileDiffPlan {
    let target_mgr = pkg_manager_tag(caps.pkg_manager);
    let is_cross_distro = !profile.source_pkg_manager.eq_ignore_ascii_case(target_mgr);

    let sys_set: HashSet<String> = current_sys_pkgs
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let fp_set: HashSet<String> = current_flatpaks
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let installed_env: HashSet<String> = probe_all_environments(caps)
        .into_iter()
        .filter(|e| e.installed)
        .map(|e| e.id)
        .collect();
    let existing_tracked: HashSet<String> = load_tracked_apps()
        .into_iter()
        .map(|r| r.github_repo.to_ascii_lowercase())
        .collect();

    let catalog = curated_catalog();
    let registry = coolview_rules::RuleRegistry::load_default();
    let mut items: Vec<ProfileRestoreItem> = Vec::new();

    // 1. Curated catalog apps (cross-distro!)
    for app_id in &profile.curated_app_ids {
        let Some(app) = catalog.iter().find(|a| &a.id == app_id) else {
            continue;
        };
        let already = app.methods.iter().any(|m| match m {
            crate::model::InstallMethod::SystemPackage { package, .. } => {
                sys_set.contains(&package.to_ascii_lowercase())
            }
            crate::model::InstallMethod::Flathub { app_id } => {
                fp_set.contains(&app_id.to_ascii_lowercase())
            }
            _ => false,
        });
        items.push(ProfileRestoreItem {
            id: format!("curated:{app_id}"),
            title: app.name.clone(),
            kind: RestoreItemKind::CuratedApp,
            status: if already {
                RestoreItemStatus::AlreadyInstalled
            } else {
                RestoreItemStatus::ReadyToInstall
            },
            detail: if already {
                "Already installed".to_string()
            } else {
                format!("Auto-select best method for {}", caps.distro_id)
            },
            selected: !already,
            target_ref: app_id.clone(),
        });
    }

    // 2. Flatpak apps (cross-distro!)
    for fp_id in &profile.flatpak_app_ids {
        let already = fp_set.contains(&fp_id.to_ascii_lowercase());
        items.push(ProfileRestoreItem {
            id: format!("flatpak:{fp_id}"),
            title: fp_id.clone(),
            kind: RestoreItemKind::FlatpakApp,
            status: if already {
                RestoreItemStatus::AlreadyInstalled
            } else if caps.has_flatpak {
                RestoreItemStatus::ReadyToInstall
            } else {
                RestoreItemStatus::CrossDistroNeedsConfirm
            },
            detail: if already {
                "Already installed via Flatpak".to_string()
            } else if caps.has_flatpak {
                "Batch install via Flathub".to_string()
            } else {
                "Flatpak not installed on target host".to_string()
            },
            selected: !already && caps.has_flatpak,
            target_ref: fp_id.clone(),
        });
    }

    // 3. Env Setup components
    for env_id in &profile.env_item_ids {
        let already = installed_env.contains(env_id);
        items.push(ProfileRestoreItem {
            id: format!("env:{env_id}"),
            title: format!("Env: {env_id}"),
            kind: RestoreItemKind::EnvItem,
            status: if already {
                RestoreItemStatus::AlreadyInstalled
            } else {
                RestoreItemStatus::ReadyToInstall
            },
            detail: if already {
                "Toolchain already present".to_string()
            } else {
                "Provision via Coolview Env Setup".to_string()
            },
            selected: !already,
            target_ref: env_id.clone(),
        });
    }

    // 4. Tracked third-party repos
    for rec in &profile.tracked_apps {
        let already = existing_tracked.contains(&rec.github_repo.to_ascii_lowercase());
        items.push(ProfileRestoreItem {
            id: format!("tracked:{}", rec.id),
            title: format!("{} ({})", rec.name, rec.github_repo),
            kind: RestoreItemKind::TrackedRepo,
            status: if already {
                RestoreItemStatus::AlreadyInstalled
            } else {
                RestoreItemStatus::ReadyToInstall
            },
            detail: if already {
                "Already tracked".to_string()
            } else {
                "Restore tracked repo entry".to_string()
            },
            selected: !already,
            target_ref: rec.id.clone(),
        });
    }

    // 5. Custom rule files
    let user_rules_dir = coolview_rules::RuleRegistry::default_user_rules_dir();
    for rf in &profile.custom_rule_files {
        let already = user_rules_dir
            .as_ref()
            .is_some_and(|d| d.join(&rf.filename).is_file());
        items.push(ProfileRestoreItem {
            id: format!("rulefile:{}", rf.filename),
            title: format!("Rule: {}", rf.filename),
            kind: RestoreItemKind::CustomRule,
            status: if already {
                RestoreItemStatus::AlreadyInstalled
            } else {
                RestoreItemStatus::ReadyToInstall
            },
            detail: "Restore into ~/.config/coolview/update_rules.d/".to_string(),
            selected: !already,
            target_ref: rf.filename.clone(),
        });
    }

    // 6. Rule-detected official/manual packages
    for rule_id in &profile.rule_ids {
        let Some(rule) = registry.get(rule_id) else {
            continue;
        };
        let already = coolview_rules::probe_rule_local_install(rule).is_some();
        items.push(ProfileRestoreItem {
            id: format!("rule:{rule_id}"),
            title: rule.name.clone(),
            kind: RestoreItemKind::ManualRuleGuide,
            status: if already {
                RestoreItemStatus::AlreadyInstalled
            } else {
                RestoreItemStatus::ManualGuideOnly
            },
            detail: if already {
                "Detected locally".to_string()
            } else {
                "Download official package & apply via Local Pkg".to_string()
            },
            selected: false,
            target_ref: rule_id.clone(),
        });
    }

    // 7. Manual system packages (same-distro ready, cross-distro needs confirmation)
    for pkg in &profile.manual_system_packages {
        let already = sys_set.contains(&pkg.to_ascii_lowercase());
        let status = if already {
            RestoreItemStatus::AlreadyInstalled
        } else if is_cross_distro {
            RestoreItemStatus::CrossDistroNeedsConfirm
        } else {
            RestoreItemStatus::ReadyToInstall
        };
        items.push(ProfileRestoreItem {
            id: format!("syspkg:{pkg}"),
            title: pkg.clone(),
            kind: RestoreItemKind::SystemPackage,
            status,
            detail: if already {
                "Already installed".to_string()
            } else if is_cross_distro {
                format!(
                    "From {} ({}) — verify package name on {}",
                    profile.source_distro, profile.source_pkg_manager, caps.distro_id
                )
            } else {
                format!("Batch install via {target_mgr}")
            },
            selected: status == RestoreItemStatus::ReadyToInstall,
            target_ref: pkg.clone(),
        });
    }

    ProfileDiffPlan {
        source_distro: profile.source_distro.clone(),
        target_distro: caps.distro_id.clone(),
        is_cross_distro,
        items,
    }
}

/// Executes the selected items from a machine profile snapshot in a streaming batch queue,
/// automatically acquiring a `systemd-inhibit` sleep guard for the duration of the restore.
pub fn run_profile_restore_streaming<F>(
    profile: &MachineProfileSnapshot,
    selected_ids: &HashSet<String>,
    caps: &HostCapabilities,
    cancel: &CancelHandle,
    mut on_log: F,
) -> Result<String, String>
where
    F: FnMut(String),
{
    let _inhibit = SleepInhibitGuard::acquire("Coolview machine profile restore");
    let mut restored = 0usize;
    let mut failed = 0usize;

    // 1. Custom rule files
    if let Some(dir) = coolview_rules::RuleRegistry::default_user_rules_dir() {
        for rf in &profile.custom_rule_files {
            let key = format!("rulefile:{}", rf.filename);
            if !selected_ids.contains(&key) {
                continue;
            }
            if cancel.is_cancelled() {
                return Err("Restore cancelled by user".to_string());
            }
            let _ = fs::create_dir_all(&dir);
            let safe_name = Path::new(&rf.filename)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("custom.toml");
            match fs::write(dir.join(safe_name), &rf.content) {
                Ok(()) => {
                    on_log(format!("✓ Restored custom rule file {safe_name}"));
                    restored += 1;
                }
                Err(e) => {
                    on_log(format!("✗ Failed to restore rule {safe_name}: {e}"));
                    failed += 1;
                }
            }
        }
    }

    // 2. Tracked repos
    for rec in &profile.tracked_apps {
        let key = format!("tracked:{}", rec.id);
        if !selected_ids.contains(&key) {
            continue;
        }
        match upsert_tracked_app(rec.clone()) {
            Ok(()) => {
                on_log(format!("✓ Restored tracked repo {}", rec.github_repo));
                restored += 1;
            }
            Err(e) => {
                on_log(format!("✗ Failed to restore tracked {}: {e}", rec.name));
                failed += 1;
            }
        }
    }

    // 3. Batch Flatpak installs (single invocation)
    let fp_batch: Vec<String> = profile
        .flatpak_app_ids
        .iter()
        .filter(|id| selected_ids.contains(&format!("flatpak:{id}")))
        .cloned()
        .collect();
    if !fp_batch.is_empty() && caps.has_flatpak {
        if cancel.is_cancelled() {
            return Err("Restore cancelled by user".to_string());
        }
        on_log(format!(
            "▶ Batch installing {} Flatpak app(s)...",
            fp_batch.len()
        ));
        let mut cmd = host_command("flatpak");
        cmd.args(["install", "-y", "flathub"]).args(&fp_batch);
        match cmd.status() {
            Ok(s) if s.success() => {
                on_log(format!("✓ Installed {} Flatpak app(s)", fp_batch.len()));
                restored += fp_batch.len();
            }
            Ok(s) => {
                on_log(format!("✗ Flatpak batch install exited with {s}"));
                failed += fp_batch.len();
            }
            Err(e) => {
                on_log(format!("✗ Failed to run flatpak: {e}"));
                failed += fp_batch.len();
            }
        }
    }

    // 4. Batch system packages (single pkexec prompt)
    let sys_batch: Vec<String> = profile
        .manual_system_packages
        .iter()
        .filter(|p| selected_ids.contains(&format!("syspkg:{p}")))
        .cloned()
        .collect();
    if !sys_batch.is_empty() {
        if cancel.is_cancelled() {
            return Err("Restore cancelled by user".to_string());
        }
        on_log(format!(
            "▶ Batch installing {} system package(s)...",
            sys_batch.len()
        ));
        let mut cmd = Command::new("pkexec");
        match caps.pkg_manager {
            PkgManager::Apt => {
                cmd.args(["apt-get", "install", "-y"]).args(&sys_batch);
            }
            PkgManager::Dnf => {
                cmd.args(["dnf", "install", "-y"]).args(&sys_batch);
            }
            PkgManager::Pacman => {
                cmd.args(["pacman", "-S", "--noconfirm", "--needed"])
                    .args(&sys_batch);
            }
            PkgManager::Zypper => {
                cmd.args(["zypper", "--non-interactive", "install"])
                    .args(&sys_batch);
            }
            PkgManager::Unknown => {
                on_log(
                    "✗ Unknown system package manager; skipping system package batch".to_string(),
                );
                failed += sys_batch.len();
            }
        }
        if caps.pkg_manager != PkgManager::Unknown {
            match cmd.status() {
                Ok(s) if s.success() => {
                    on_log(format!("✓ Installed {} system package(s)", sys_batch.len()));
                    restored += sys_batch.len();
                }
                Ok(s) => {
                    on_log(format!("✗ System package batch exited with {s}"));
                    failed += sys_batch.len();
                }
                Err(e) => {
                    on_log(format!("✗ Failed to invoke pkexec: {e}"));
                    failed += sys_batch.len();
                }
            }
        }
    }

    // 5. Curated catalog apps (auto-pick best method for target host)
    let catalog = curated_catalog();
    for app_id in &profile.curated_app_ids {
        let key = format!("curated:{app_id}");
        if !selected_ids.contains(&key) {
            continue;
        }
        if cancel.is_cancelled() {
            return Err("Restore cancelled by user".to_string());
        }
        let Some(app) = catalog.iter().find(|a| &a.id == app_id) else {
            continue;
        };
        let Some(method) = crate::distro::pick_recommended_method(&app.methods, caps) else {
            on_log(format!(
                "⚠ No compatible method for {} on this host",
                app.name
            ));
            failed += 1;
            continue;
        };
        on_log(format!("▶ Installing {}...", app.name));
        match run_market_install_streaming(app, &method, caps, None, cancel, &mut on_log) {
            Ok(_) => restored += 1,
            Err(e) => {
                on_log(format!("✗ Failed to install {}: {e}", app.name));
                failed += 1;
            }
        }
    }

    // 6. Env Setup items
    for env_id in &profile.env_item_ids {
        let key = format!("env:{env_id}");
        if !selected_ids.contains(&key) {
            continue;
        }
        if cancel.is_cancelled() {
            return Err("Restore cancelled by user".to_string());
        }
        on_log(format!("▶ Provisioning environment {env_id}..."));
        match run_env_setup_streaming(env_id, caps, cancel, &mut on_log) {
            Ok(_) => restored += 1,
            Err(e) => {
                on_log(format!("✗ Failed to provision {env_id}: {e}"));
                failed += 1;
            }
        }
    }

    if failed > 0 && restored == 0 {
        Err(format!("Profile restore failed ({failed} item(s) failed)"))
    } else {
        Ok(format!(
            "Profile restore finished: {restored} restored, {failed} failed"
        ))
    }
}

fn pkg_manager_tag(mgr: PkgManager) -> &'static str {
    match mgr {
        PkgManager::Apt => "apt",
        PkgManager::Dnf => "dnf",
        PkgManager::Pacman => "pacman",
        PkgManager::Zypper => "zypper",
        PkgManager::Unknown => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CpuArch;

    fn sample_caps(distro: &str, mgr: PkgManager) -> HostCapabilities {
        HostCapabilities {
            arch: CpuArch::X86_64,
            pkg_manager: mgr,
            distro_id: distro.to_ascii_lowercase(),
            session_type: "wayland".to_string(),
            desktop_env: "GNOME".to_string(),
            has_flatpak: true,
            has_flathub_remote: true,
            has_pkexec: true,
            has_curl: true,
            has_npm: false,
            has_uv: false,
            has_pipx: false,
        }
    }

    #[test]
    fn profile_toml_roundtrip_and_cross_distro_diff() {
        let snap = MachineProfileSnapshot {
            schema_version: PROFILE_SCHEMA_VERSION,
            exported_at_unix: 1_760_000_000,
            source_distro: "Ubuntu 24.04".to_string(),
            source_pkg_manager: "apt".to_string(),
            curated_app_ids: vec!["vscode".to_string()],
            flatpak_app_ids: vec!["md.obsidian.Obsidian".to_string()],
            env_item_ids: vec![],
            rule_ids: vec!["android-studio".to_string()],
            tracked_apps: vec![],
            manual_system_packages: vec!["htop".to_string(), "ripgrep".to_string()],
            custom_rule_files: vec![],
        };

        let encoded = serialize_profile_toml(&snap).unwrap();
        let decoded = parse_profile_toml(&encoded).unwrap();
        assert_eq!(decoded, snap);

        let fedora = sample_caps("Fedora 42", PkgManager::Dnf);
        let plan = diff_machine_profile(&decoded, &fedora, &["htop".to_string()], &[]);
        assert!(plan.is_cross_distro);

        let htop = plan.items.iter().find(|i| i.target_ref == "htop").unwrap();
        assert_eq!(htop.status, RestoreItemStatus::AlreadyInstalled);
        assert!(!htop.selected);

        let rg = plan
            .items
            .iter()
            .find(|i| i.target_ref == "ripgrep")
            .unwrap();
        assert_eq!(rg.status, RestoreItemStatus::CrossDistroNeedsConfirm);
        assert!(!rg.selected);

        let obs = plan
            .items
            .iter()
            .find(|i| i.target_ref == "md.obsidian.Obsidian")
            .unwrap();
        assert_eq!(obs.status, RestoreItemStatus::ReadyToInstall);
        assert!(obs.selected);
    }
}
