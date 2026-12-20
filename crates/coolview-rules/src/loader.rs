use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::schema::{RuleSetFile, SoftwareRule};

/// Built-in comprehensive software source & update rules compiled into Coolview.
pub const BUILTIN_RULES_TOML: &str = include_str!("../rules/builtin.toml");

/// Warning encountered while loading optional user override rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleLoadWarning {
    pub source: String,
    pub message: String,
}

/// Unified registry merging built-in rules with user-defined `~/.config/coolview/update_rules.d/*.toml`.
#[derive(Debug, Clone, Default)]
pub struct RuleRegistry {
    rules: Vec<SoftwareRule>,
    by_id: HashMap<String, usize>,
    warnings: Vec<RuleLoadWarning>,
}

impl RuleRegistry {
    /// Default user override directory: `~/.config/coolview/update_rules.d`.
    pub fn default_user_rules_dir() -> Option<PathBuf> {
        dirs::config_dir().map(|c| c.join("coolview").join("update_rules.d"))
    }

    /// Load built-in rules plus any user override TOML files from `~/.config/coolview/update_rules.d`.
    pub fn load_default() -> Self {
        let user_dir = Self::default_user_rules_dir();
        Self::load_with_user_dir(user_dir.as_deref())
    }

    /// Load built-in rules only (useful for deterministic tests).
    pub fn load_builtin_only() -> Self {
        Self::load_with_user_dir(None)
    }

    /// Load built-in rules and overlay all `*.toml` files from `user_dir` (sorted lexicographically).
    /// Rules with the same `id` replace the built-in rule.
    pub fn load_with_user_dir(user_dir: Option<&Path>) -> Self {
        let mut reg = Self::default();
        reg.merge_toml_str("builtin.toml", BUILTIN_RULES_TOML);

        if let Some(dir) = user_dir
            && dir.is_dir()
            && let Ok(entries) = fs::read_dir(dir)
        {
            let mut files: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
                })
                .collect();
            files.sort();
            for path in files {
                let source = path.display().to_string();
                match fs::read_to_string(&path) {
                    Ok(content) => reg.merge_toml_str(&source, &content),
                    Err(err) => reg.warnings.push(RuleLoadWarning {
                        source,
                        message: format!("failed to read rule file: {err}"),
                    }),
                }
            }
        }

        reg
    }

    fn merge_toml_str(&mut self, source: &str, raw: &str) {
        let parsed: RuleSetFile = match toml::from_str(raw) {
            Ok(file) => file,
            Err(err) => {
                self.warnings.push(RuleLoadWarning {
                    source: source.to_string(),
                    message: format!("TOML parse error: {err}"),
                });
                return;
            }
        };

        for rule in parsed.rules {
            if let Err(err) = rule.validate() {
                self.warnings.push(RuleLoadWarning {
                    source: source.to_string(),
                    message: err.to_string(),
                });
                continue;
            }
            let key = rule.id.to_ascii_lowercase();
            if let Some(&idx) = self.by_id.get(&key) {
                self.rules[idx] = rule;
            } else {
                let idx = self.rules.len();
                self.by_id.insert(key, idx);
                self.rules.push(rule);
            }
        }
    }

    pub fn all(&self) -> &[SoftwareRule] {
        &self.rules
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn warnings(&self) -> &[RuleLoadWarning] {
        &self.warnings
    }

    pub fn get(&self, id: &str) -> Option<&SoftwareRule> {
        self.by_id
            .get(&id.to_ascii_lowercase())
            .and_then(|&idx| self.rules.get(idx))
    }

    /// Match a rule by `.desktop` filename (e.g. `jetbrains-studio.desktop`).
    pub fn find_by_desktop_id(&self, desktop_id: &str) -> Option<&SoftwareRule> {
        let needle = desktop_id.trim().to_ascii_lowercase();
        self.rules.iter().find(|r| {
            r.detect
                .desktop_ids
                .iter()
                .any(|d| d.eq_ignore_ascii_case(&needle))
        })
    }

    /// Match a rule by system package name (e.g. `discord`, `code`, `wechat`).
    pub fn find_by_package_name(&self, pkg: &str) -> Option<&SoftwareRule> {
        let needle = pkg.trim().to_ascii_lowercase();
        self.rules.iter().find(|r| {
            r.detect
                .package_names
                .iter()
                .any(|p| p.eq_ignore_ascii_case(&needle))
        })
    }

    /// Match a rule by standalone binary name (e.g. `lazygit`, `rg`, `yazi`).
    pub fn find_by_binary_name(&self, bin: &str) -> Option<&SoftwareRule> {
        let needle = bin.trim().to_ascii_lowercase();
        self.rules.iter().find(|r| {
            r.detect
                .binary_names
                .iter()
                .any(|b| b.eq_ignore_ascii_case(&needle))
        })
    }
}
