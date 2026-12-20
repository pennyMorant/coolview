pub mod detector;
pub mod loader;
pub mod ownership;
pub mod safety;
pub mod schema;
pub mod version;

pub use detector::{
    DetectedRuleInstance, detect_local_version, expand_glob_dir, expand_tilde,
    probe_rule_local_install, read_build_txt, read_package_json_version, read_product_info_json,
    read_version_file, verify_archive_magic_bytes,
};
pub use loader::{BUILTIN_RULES_TOML, RuleLoadWarning, RuleRegistry};
pub use ownership::{OwnershipSource, ownership_priority, pick_primary_source};
pub use safety::{PackageRiskTier, classify_system_package_risk, is_kernel_or_driver_pkg};
pub use schema::{
    DetectRule, InstallRule, ProviderKind, ProviderRule, RuleSetFile, RuleTargetKind,
    RuleValidationError, SoftwareRule, VendorAdapter, VersionSourceKind,
};
pub use version::{
    ParsedVersion, compare_versions, extract_version_from_text, is_newer_version,
    normalize_version_str, parse_version, versions_match,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn builtin_rules_parse_and_validate_with_zero_warnings() {
        let reg = RuleRegistry::load_builtin_only();
        assert!(
            reg.warnings().is_empty(),
            "builtin rules should have zero validation warnings, got: {:?}",
            reg.warnings()
        );
        assert!(
            reg.len() >= 45,
            "expected comprehensive built-in rule set (>= 45 rules), got {}",
            reg.len()
        );
        assert!(reg.get("android-studio").is_some());
        assert!(reg.get("jetbrains-rustrover").is_some());
        assert!(reg.get("discord").is_some());
        assert!(reg.get("telegram-desktop").is_some());
        assert!(reg.get("obsidian").is_some());
        assert!(reg.get("lazygit").is_some());
        assert!(reg.get("wechat-linux").is_some());
    }

    #[test]
    fn user_override_replaces_builtin_rule_by_id() {
        let dir =
            std::env::temp_dir().join(format!("coolview_rules_override_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("01-custom.toml"),
            r#"
[[rules]]
id = "android-studio"
name = "Android Studio Canary"
target_kind = "directory"

[rules.detect]
search_dirs = ["~/android-studio-canary"]
version_source = "product_info_json"

[rules.provider]
kind = "vendor_feed"
adapter = "android_studio"
channel = "canary"
"#,
        )
        .unwrap();

        let reg = RuleRegistry::load_with_user_dir(Some(&dir));
        assert!(reg.warnings().is_empty());
        let studio = reg.get("android-studio").unwrap();
        assert_eq!(studio.name, "Android Studio Canary");
        assert_eq!(studio.provider.channel.as_deref(), Some("canary"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_comparison_handles_semver_calver_four_part_epoch_and_prerelease() {
        assert!(is_newer_version("2024.3.1.12", "2024.3.1.13"));
        assert!(is_newer_version("v1.2.3-beta.1", "1.2.3"));
        assert!(is_newer_version("1.2.3-alpha", "1.2.3-rc.1"));
        assert!(is_newer_version("0:9.9.9", "1:1.0.0"));
        assert!(versions_match("v2.5.0", "2.5.0"));
        assert_eq!(
            extract_version_from_text(
                "apps/linux/0.0.85/discord-0.0.85.deb",
                Some(r"discord-([0-9]+\.[0-9]+\.[0-9]+)\.deb")
            ),
            Some("0.0.85".to_string())
        );
    }

    #[test]
    fn product_info_json_and_magic_bytes_detection_work() {
        let dir =
            std::env::temp_dir().join(format!("coolview_rules_detect_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("product-info.json"),
            r#"{"name":"Android Studio","version":"2024.3.1.13","buildNumber":"AI-243.22562.218"}"#,
        )
        .unwrap();
        let (ver, build) = read_product_info_json(&dir).unwrap();
        assert_eq!(ver, "2024.3.1.13");
        assert_eq!(build.as_deref(), Some("AI-243.22562.218"));

        let html_file = dir.join("fake.tar.gz");
        fs::write(
            &html_file,
            b"<!DOCTYPE html><html><body>Login</body></html>",
        )
        .unwrap();
        assert!(verify_archive_magic_bytes(&html_file, Some("tar.gz")).is_err());

        let gz_file = dir.join("real.tar.gz");
        fs::write(&gz_file, [0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00]).unwrap();
        assert_eq!(
            verify_archive_magic_bytes(&gz_file, Some("tar.gz")).unwrap(),
            "tar.gz"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ownership_priority_and_safety_tiers_match_spec() {
        assert_eq!(
            pick_primary_source(&[OwnershipSource::LocalBinary, OwnershipSource::SystemRepo]),
            Some(OwnershipSource::SystemRepo)
        );
        assert_eq!(
            classify_system_package_risk(
                "linux-image-6.8.0-45-generic",
                Some("6.8.0-45-generic"),
                1
            )
            .0,
            PackageRiskTier::CriticalLocked
        );
        assert_eq!(
            classify_system_package_risk("plasma-desktop", None, 2).0,
            PackageRiskTier::Warning
        );
        assert_eq!(
            classify_system_package_risk("some-lib", None, 8).0,
            PackageRiskTier::Warning
        );
        assert_eq!(
            classify_system_package_risk("htop", None, 1).0,
            PackageRiskTier::Normal
        );
    }
}
