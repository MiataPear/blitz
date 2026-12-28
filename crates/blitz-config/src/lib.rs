//! TOML-backed configuration and preferences for Blitz.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Errors returned when loading, saving, or validating Blitz configuration.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read or write config file: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse TOML configuration: {0}")]
    Deserialize(#[from] toml::de::Error),
    #[error("failed to serialize TOML configuration: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("invalid configuration value: {0}")]
    Validation(String),
}

/// Current configuration schema version for one-time default migrations.
pub const CURRENT_CONFIG_SCHEMA_VERSION: u32 = 1;

const LEGACY_SEARCH_TEMPLATE: &str = "https://duckduckgo.com/?q={query}";
const LEGACY_HOMEPAGE: &str = "https://duckduckgo.com";

/// Top-level Blitz browser configuration stored as TOML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlitzConfig {
    /// Schema version written to disk (`0` for legacy pre-v0.2 configs).
    pub schema_version: u32,
    pub general: GeneralConfig,
    pub performance: PerformanceConfig,
    pub security: SecurityConfig,
    pub ui: UiConfig,
}

impl Default for BlitzConfig {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_CONFIG_SCHEMA_VERSION,
            general: GeneralConfig::default(),
            performance: PerformanceConfig::default(),
            security: SecurityConfig::default(),
            ui: UiConfig::default(),
        }
    }
}

/// General startup and navigation preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub homepage: String,
    pub search_engine_template: String,
    pub restore_session: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            homepage: "https://www.google.com".to_string(),
            search_engine_template: "https://www.google.com/search?q={query}".to_string(),
            restore_session: true,
        }
    }
}

/// Resource limits, lazy loading, and automatic tab hibernation settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PerformanceConfig {
    /// Automatically hibernate inactive background tabs.
    pub auto_hibernate_tabs: bool,
    /// Seconds a background tab can remain idle before hibernation.
    pub hibernate_after_secs: u64,
    /// Maximum number of concurrently live (non-hibernated) tabs.
    pub max_live_tabs: usize,
    /// Defer loading restored or background tabs until activated.
    pub lazy_load_tabs: bool,
    /// Hard upper bound for in-memory asset/metadata caches in mebibytes.
    pub max_memory_cache_mb: usize,
    /// Maximum number of entries retained in bounded in-memory caches.
    pub max_cache_entries: usize,
    /// Maximum number of hostnames retained in the bounded DNS cache.
    pub max_dns_cache_entries: usize,
    /// Maximum TTL in seconds for cached DNS records.
    pub dns_cache_max_ttl_secs: u64,
}

impl Default for PerformanceConfig {
    fn default() -> Self {
        Self {
            auto_hibernate_tabs: true,
            hibernate_after_secs: 300,
            max_live_tabs: 8,
            lazy_load_tabs: true,
            max_memory_cache_mb: 64,
            max_cache_entries: 512,
            max_dns_cache_entries: 256,
            dns_cache_max_ttl_secs: 600,
        }
    }
}

/// Security and process isolation policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecurityConfig {
    /// Prefer Servo multiprocess content isolation when supported.
    pub enable_multiprocess: bool,
    /// Enable OS sandboxing for web content processes.
    pub enable_sandbox: bool,
    /// Upgrade insecure HTTP navigations to HTTPS where possible.
    pub https_first: bool,
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            enable_multiprocess: true,
            enable_sandbox: true,
            https_first: true,
        }
    }
}

/// Native UI chrome preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub window_width: u32,
    pub window_height: u32,
    pub dark_mode: bool,
    pub show_bookmarks_bar: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            window_width: 1280,
            window_height: 800,
            dark_mode: true,
            show_bookmarks_bar: false,
        }
    }
}

impl BlitzConfig {
    /// Parse a [`BlitzConfig`] from a TOML string and validate its constraints.
    pub fn from_toml_str(input: &str) -> Result<Self, ConfigError> {
        let mut cfg: Self = toml::from_str(input)?;
        // Unversioned pre-v0.2 files omit `schema_version`, so mark them version 0 before migration.
        if !input.contains("schema_version") {
            cfg.schema_version = 0;
        }
        cfg.validate()?;
        Ok(cfg)
    }

    /// Upgrade legacy pre-v0.2 built-in defaults (`DuckDuckGo`) to current defaults (Google).
    ///
    /// Returns `true` if the configuration was updated and should be re-saved.
    pub fn migrate_legacy_defaults(&mut self) -> bool {
        if self.schema_version >= CURRENT_CONFIG_SCHEMA_VERSION {
            return false;
        }
        let defaults = GeneralConfig::default();
        if self.general.search_engine_template == LEGACY_SEARCH_TEMPLATE {
            self.general.search_engine_template = defaults.search_engine_template;
        }
        if self.general.homepage == LEGACY_HOMEPAGE {
            self.general.homepage = defaults.homepage;
        }
        self.schema_version = CURRENT_CONFIG_SCHEMA_VERSION;
        true
    }

    /// Serialize this configuration into a pretty-printed TOML string.
    pub fn to_toml_string(&self) -> Result<String, ConfigError> {
        self.validate()?;
        Ok(toml::to_string_pretty(self)?)
    }

    /// Load configuration from disk, returning [`BlitzConfig::default`] if the file does not exist.
    pub fn load_or_default(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let path = path.as_ref();
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        Self::from_toml_str(&raw)
    }

    /// Persist configuration to disk, creating parent directories if necessary.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), ConfigError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let serialized = self.to_toml_string()?;
        fs::write(path, serialized)?;
        Ok(())
    }

    /// Validate resource budgets and invariants.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.performance.max_live_tabs == 0 {
            return Err(ConfigError::Validation(
                "performance.max_live_tabs must be at least 1".to_string(),
            ));
        }
        if self.performance.max_memory_cache_mb == 0 {
            return Err(ConfigError::Validation(
                "performance.max_memory_cache_mb must be at least 1".to_string(),
            ));
        }
        if self.performance.max_cache_entries == 0 {
            return Err(ConfigError::Validation(
                "performance.max_cache_entries must be at least 1".to_string(),
            ));
        }
        if self.ui.window_width < 320 || self.ui.window_height < 240 {
            return Err(ConfigError::Validation(
                "ui window dimensions must be at least 320x240".to_string(),
            ));
        }
        Ok(())
    }

    /// Return the configured in-memory cache byte budget.
    #[must_use]
    pub const fn max_memory_cache_bytes(&self) -> usize {
        self.performance.max_memory_cache_mb * 1024 * 1024
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrips_toml() {
        let cfg = BlitzConfig::default();
        let encoded = cfg.to_toml_string().expect("serialize default config");
        let decoded = BlitzConfig::from_toml_str(&encoded).expect("parse default config");
        assert_eq!(cfg, decoded);
    }

    #[test]
    fn partial_toml_fills_defaults() {
        let raw = r"
[performance]
hibernate_after_secs = 120
max_live_tabs = 4
";
        let cfg = BlitzConfig::from_toml_str(raw).expect("parse partial config");
        assert_eq!(cfg.performance.hibernate_after_secs, 120);
        assert_eq!(cfg.performance.max_live_tabs, 4);
        assert!(cfg.performance.lazy_load_tabs);
        assert!(cfg.security.enable_multiprocess);
    }

    #[test]
    fn rejects_zero_cache_or_live_tabs() {
        let mut cfg = BlitzConfig::default();
        cfg.performance.max_live_tabs = 0;
        assert!(matches!(cfg.validate(), Err(ConfigError::Validation(_))));
    }

    #[test]
    fn migrates_legacy_unversioned_duckduckgo_defaults_once() {
        let legacy = r#"
[general]
homepage = "https://duckduckgo.com"
search_engine_template = "https://duckduckgo.com/?q={query}"
restore_session = true
"#;
        let mut cfg = BlitzConfig::from_toml_str(legacy).expect("parse legacy config");
        assert_eq!(cfg.schema_version, 0);
        assert!(cfg.migrate_legacy_defaults());
        assert_eq!(cfg.schema_version, CURRENT_CONFIG_SCHEMA_VERSION);
        assert_eq!(cfg.general.homepage, "https://www.google.com");
        assert_eq!(
            cfg.general.search_engine_template,
            "https://www.google.com/search?q={query}"
        );
        // Subsequent runs leave explicit user choices untouched.
        cfg.general.search_engine_template = "https://duckduckgo.com/?q={query}".to_string();
        assert!(!cfg.migrate_legacy_defaults());
        assert_eq!(
            cfg.general.search_engine_template,
            "https://duckduckgo.com/?q={query}"
        );
    }
}
