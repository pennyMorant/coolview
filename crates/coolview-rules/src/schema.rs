use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Top-level TOML file wrapper (`rules/builtin.toml` or `~/.config/coolview/update_rules.d/*.toml`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuleSetFile {
    #[serde(default)]
    pub rules: Vec<SoftwareRule>,
}

/// Target installation form for an application or binary managed by a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleTargetKind {
    Directory,
    #[serde(rename = "appimage", alias = "app_image")]
    AppImage,
    Binary,
    Deb,
    Rpm,
    Cargo,
}

impl RuleTargetKind {
    pub const fn badge(self, is_zh: bool) -> &'static str {
        match (self, is_zh) {
            (Self::Directory, true) => "官方目录包",
            (Self::Directory, false) => "Official Dir",
            (Self::AppImage, true) => "AppImage",
            (Self::AppImage, false) => "AppImage",
            (Self::Binary, true) => "本地二进制",
            (Self::Binary, false) => "Local Binary",
            (Self::Deb, true) => "DEB 安装包",
            (Self::Deb, false) => "DEB Package",
            (Self::Rpm, true) => "RPM 安装包",
            (Self::Rpm, false) => "RPM Package",
            (Self::Cargo, true) => "Cargo 工具",
            (Self::Cargo, false) => "Cargo Crate",
        }
    }
}

/// How local installed version is extracted for a rule.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionSourceKind {
    #[default]
    Auto,
    ProductInfoJson,
    BuildTxt,
    PackageJson,
    VersionFile,
    Dpkg,
    Rpm,
    Filename,
    Cli,
}

/// Upstream update provider kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    #[serde(rename = "github_release", alias = "git_hub_release")]
    GitHubRelease,
    #[serde(rename = "gitlab_release", alias = "git_lab_release")]
    GitLabRelease,
    CodebergRelease,
    VendorFeed,
    RedirectUrl,
    CratesIo,
    ManualDownload,
}

impl ProviderKind {
    pub const fn badge(self, is_zh: bool) -> &'static str {
        match (self, is_zh) {
            (Self::GitHubRelease, _) => "GitHub",
            (Self::GitLabRelease, _) => "GitLab",
            (Self::CodebergRelease, _) => "Codeberg",
            (Self::VendorFeed, true) => "官方源",
            (Self::VendorFeed, false) => "Vendor Feed",
            (Self::RedirectUrl, true) => "官方直链",
            (Self::RedirectUrl, false) => "302 Direct",
            (Self::CratesIo, _) => "crates.io",
            (Self::ManualDownload, true) => "官网手动包",
            (Self::ManualDownload, false) => "Manual Pkg",
        }
    }
}

/// Built-in or generic adapter used by `ProviderKind::VendorFeed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VendorAdapter {
    AndroidStudio,
    #[serde(rename = "jetbrains", alias = "jet_brains")]
    JetBrains,
    JsonFeed,
    HtmlRegex,
}

/// Complete declarative rule for discovering and updating a third-party or official software item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoftwareRule {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub category: Option<String>,
    pub target_kind: RuleTargetKind,
    #[serde(default)]
    pub detect: DetectRule,
    pub provider: ProviderRule,
    #[serde(default)]
    pub install: InstallRule,
    #[serde(default)]
    pub notes: Option<String>,
}

/// Local discovery & version detection rule.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectRule {
    #[serde(default)]
    pub desktop_ids: Vec<String>,
    #[serde(default)]
    pub package_names: Vec<String>,
    #[serde(default)]
    pub search_dirs: Vec<String>,
    #[serde(default)]
    pub binary_names: Vec<String>,
    #[serde(default)]
    pub version_source: VersionSourceKind,
    #[serde(default)]
    pub version_file: Option<String>,
    #[serde(default)]
    pub version_args: Vec<String>,
    #[serde(default)]
    pub version_regex: Option<String>,
    #[serde(default)]
    pub verify_entries: Vec<String>,
}

/// Upstream version resolution & download source rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderRule {
    pub kind: ProviderKind,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub endpoint_path: Option<String>,
    #[serde(default)]
    pub adapter: Option<VendorAdapter>,
    #[serde(default)]
    pub product_code: Option<String>,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub feed_url: Option<String>,
    #[serde(default)]
    pub version_json_path: Option<String>,
    #[serde(default)]
    pub download_url_json_path: Option<String>,
    #[serde(default)]
    pub sha256_json_path: Option<String>,
    #[serde(default)]
    pub version_regex: Option<String>,
    #[serde(default)]
    pub download_url_regex: Option<String>,
    #[serde(default)]
    pub download_url_template: Option<String>,
    #[serde(default)]
    pub asset_pattern: Option<String>,
    #[serde(default)]
    pub include_prerelease: bool,
    #[serde(default)]
    pub homepage: Option<String>,
}

impl ProviderRule {
    /// Resolve the effective endpoint URL from `url`, `feed_url`, or `host` + `endpoint_path`.
    pub fn resolved_url(&self) -> Option<String> {
        if let Some(u) = self.url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(u.to_string());
        }
        if let Some(u) = self
            .feed_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(u.to_string());
        }
        let host = self
            .host
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        let path = self.endpoint_path.as_deref().unwrap_or("");
        Some(format!("https://{host}{path}"))
    }
}

/// Installation, atomic replacement, preservation, and rollback options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallRule {
    #[serde(default)]
    pub archive_format: Option<String>,
    #[serde(default = "default_true")]
    pub strip_top_dir: bool,
    #[serde(default)]
    pub binary_name: Option<String>,
    #[serde(default)]
    pub preserve_files: Vec<String>,
    #[serde(default)]
    pub require_sha256: bool,
    #[serde(default = "default_true")]
    pub backup_for_rollback: bool,
    #[serde(default)]
    pub desktop_exec_rel: Option<String>,
}

const fn default_true() -> bool {
    true
}

impl Default for InstallRule {
    fn default() -> Self {
        Self {
            archive_format: None,
            strip_top_dir: true,
            binary_name: None,
            preserve_files: Vec::new(),
            require_sha256: false,
            backup_for_rollback: true,
            desktop_exec_rel: None,
        }
    }
}

#[derive(Debug, Error)]
pub enum RuleValidationError {
    #[error("rule id cannot be empty")]
    EmptyId,
    #[error("rule '{0}' name cannot be empty")]
    EmptyName(String),
    #[error("rule '{0}' missing required field '{1}'")]
    MissingField(String, &'static str),
    #[error("rule '{0}' has invalid regex '{1}': {2}")]
    InvalidRegex(String, String, String),
}

impl SoftwareRule {
    /// Validate required fields and regex syntax so broken user rules fail cleanly.
    pub fn validate(&self) -> Result<(), RuleValidationError> {
        if self.id.trim().is_empty() {
            return Err(RuleValidationError::EmptyId);
        }
        if self.name.trim().is_empty() {
            return Err(RuleValidationError::EmptyName(self.id.clone()));
        }

        match self.provider.kind {
            ProviderKind::GitHubRelease
            | ProviderKind::GitLabRelease
            | ProviderKind::CodebergRelease => {
                if self
                    .provider
                    .repo
                    .as_deref()
                    .is_none_or(|r| !r.contains('/'))
                {
                    return Err(RuleValidationError::MissingField(
                        self.id.clone(),
                        "provider.repo",
                    ));
                }
            }
            ProviderKind::VendorFeed => {
                let adapter = self.provider.adapter.ok_or_else(|| {
                    RuleValidationError::MissingField(self.id.clone(), "provider.adapter")
                })?;
                match adapter {
                    VendorAdapter::JetBrains => {
                        if self
                            .provider
                            .product_code
                            .as_deref()
                            .is_none_or(|c| c.trim().is_empty())
                        {
                            return Err(RuleValidationError::MissingField(
                                self.id.clone(),
                                "provider.product_code",
                            ));
                        }
                    }
                    VendorAdapter::JsonFeed | VendorAdapter::HtmlRegex => {
                        if self.provider.resolved_url().is_none() {
                            return Err(RuleValidationError::MissingField(
                                self.id.clone(),
                                "provider.feed_url",
                            ));
                        }
                    }
                    VendorAdapter::AndroidStudio => {}
                }
            }
            ProviderKind::RedirectUrl => {
                if self.provider.resolved_url().is_none() {
                    return Err(RuleValidationError::MissingField(
                        self.id.clone(),
                        "provider.url",
                    ));
                }
            }
            ProviderKind::CratesIo | ProviderKind::ManualDownload => {}
        }

        for pat in [
            self.detect.version_regex.as_deref(),
            self.provider.version_regex.as_deref(),
            self.provider.download_url_regex.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if let Err(err) = regex::Regex::new(pat) {
                return Err(RuleValidationError::InvalidRegex(
                    self.id.clone(),
                    pat.to_string(),
                    err.to_string(),
                ));
            }
        }

        Ok(())
    }
}
