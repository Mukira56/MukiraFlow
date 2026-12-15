//! MukiraFlow configuration.
//!
//! Configuration is a TOML file in the platform config directory:
//!
//! * Windows: `%APPDATA%\MukiraFlow\MukiraFlow\config\config.toml`
//! * Linux:   `$XDG_CONFIG_HOME/mukiraflow/config.toml`
//!
//! Unknown keys are rejected so that typos in settings fail loudly instead of
//! being silently ignored. All values are range-checked by
//! [`Config::validate`]. Saves are atomic (write to a temporary file in the
//! same directory, then rename over the original).
//!
//! The config holds no secrets. Device keys (Milestone 2) are stored
//! separately with restrictive permissions.

#![forbid(unsafe_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const FILE_NAME: &str = "config.toml";

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("could not determine the platform configuration directory")]
    NoConfigDir,
    #[error("I/O error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid TOML in {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: Box<toml::de::Error>,
    },
    #[error("could not serialize configuration: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("invalid setting `{field}`: {reason}")]
    Invalid { field: &'static str, reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub device: DeviceConfig,
    pub input: InputConfig,
    pub network: NetworkConfig,
    pub clipboard: ClipboardConfig,
    pub files: FilesConfig,
    pub logging: LoggingConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ClipboardConfig {
    /// Share clipboard text with the computer the pointer moves to (and
    /// back). Off: the clipboard never leaves this computer.
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FilesConfig {
    /// Accept files sent from paired computers.
    pub enabled: bool,
    /// Where received files go. Empty: `Downloads/MukiraFlow`.
    pub dir: String,
    /// Largest file accepted, in MiB.
    pub max_mb: u64,
}

impl Default for FilesConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            dir: String::new(),
            max_mb: 4096,
        }
    }
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct NetworkConfig {
    /// UDP port the agent listens on for paired devices.
    pub port: u16,
    /// Announce this device on the local network (mDNS) and find paired
    /// devices there, so addresses need not be typed or kept up to date.
    /// Announcing reveals the device name and key fingerprint to the LAN;
    /// it grants nothing, because every connection still needs pairing.
    pub discovery: bool,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            port: 47800,
            discovery: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DeviceConfig {
    /// Display name shown to peers. Empty means "use the hostname".
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct InputConfig {
    pub transition_timeout_ms: u32,
    pub recovery_timeout_ms: u32,
    pub heartbeat_interval_ms: u32,
    pub watchdog_timeout_ms: u32,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            transition_timeout_ms: 300,
            recovery_timeout_ms: 2000,
            heartbeat_interval_ms: 250,
            watchdog_timeout_ms: 1000,
        }
    }
}

impl InputConfig {
    pub fn transition_timeout(&self) -> Duration {
        Duration::from_millis(self.transition_timeout_ms.into())
    }
    pub fn recovery_timeout(&self) -> Duration {
        Duration::from_millis(self.recovery_timeout_ms.into())
    }
    pub fn heartbeat_interval(&self) -> Duration {
        Duration::from_millis(self.heartbeat_interval_ms.into())
    }
    pub fn watchdog_timeout(&self) -> Duration {
        Duration::from_millis(self.watchdog_timeout_ms.into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Error,
    Warn,
    #[default]
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            LogLevel::Error => "error",
            LogLevel::Warn => "warn",
            LogLevel::Info => "info",
            LogLevel::Debug => "debug",
            LogLevel::Trace => "trace",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LoggingConfig {
    pub level: LogLevel,
    /// Also write rotating log files to the data directory.
    pub to_file: bool,
    /// Number of daily log files kept.
    pub max_files: u16,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: LogLevel::Info,
            to_file: true,
            max_files: 7,
        }
    }
}

fn invalid(field: &'static str, reason: impl Into<String>) -> ConfigError {
    ConfigError::Invalid {
        field,
        reason: reason.into(),
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.network.port == 0 {
            return Err(invalid("network.port", "must be a fixed port (1-65535)"));
        }
        let name = &self.device.name;
        if name.len() > 64 {
            return Err(invalid("device.name", "must be at most 64 bytes"));
        }
        if name.chars().any(char::is_control) {
            return Err(invalid(
                "device.name",
                "must not contain control characters",
            ));
        }

        let i = &self.input;
        let range = |field, v: u32, lo: u32, hi: u32| {
            if (lo..=hi).contains(&v) {
                Ok(())
            } else {
                Err(invalid(field, format!("{v} is outside {lo}..={hi}")))
            }
        };
        range(
            "input.transition_timeout_ms",
            i.transition_timeout_ms,
            50,
            5000,
        )?;
        range(
            "input.recovery_timeout_ms",
            i.recovery_timeout_ms,
            100,
            60_000,
        )?;
        range(
            "input.heartbeat_interval_ms",
            i.heartbeat_interval_ms,
            50,
            5000,
        )?;
        range(
            "input.watchdog_timeout_ms",
            i.watchdog_timeout_ms,
            200,
            30_000,
        )?;
        if i.watchdog_timeout_ms < i.heartbeat_interval_ms.saturating_mul(3) {
            return Err(invalid(
                "input.watchdog_timeout_ms",
                "must be at least 3 × heartbeat_interval_ms, or a single delayed heartbeat would release held keys",
            ));
        }
        if self.logging.max_files == 0 {
            return Err(invalid("logging.max_files", "must be at least 1"));
        }
        Ok(())
    }

    pub fn from_toml(text: &str, path: &Path) -> Result<Self, ConfigError> {
        let cfg: Config = toml::from_str(text).map_err(|source| ConfigError::Parse {
            path: path.to_owned(),
            source: Box::new(source),
        })?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Load from `path`. A missing file yields the defaults (not written).
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::from_toml(&text, path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(ConfigError::Io {
                path: path.to_owned(),
                source,
            }),
        }
    }

    /// Validate, then atomically replace the file at `path`.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        self.validate()?;
        let text = toml::to_string_pretty(self)?;
        let io = |source| ConfigError::Io {
            path: path.to_owned(),
            source,
        };
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir).map_err(io)?;
        let tmp = path.with_extension("toml.tmp");
        {
            let mut f = std::fs::File::create(&tmp).map_err(io)?;
            f.write_all(text.as_bytes()).map_err(io)?;
            f.sync_all().map_err(io)?;
        }
        // std::fs::rename replaces the destination on both Windows
        // (MoveFileExW with MOVEFILE_REPLACE_EXISTING) and Unix.
        std::fs::rename(&tmp, path).map_err(io)
    }
}

/// Platform directories used by MukiraFlow.
#[derive(Debug, Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl Paths {
    pub fn discover() -> Result<Self, ConfigError> {
        let dirs = directories::ProjectDirs::from("dev", "MukiraFlow", "MukiraFlow")
            .ok_or(ConfigError::NoConfigDir)?;
        Ok(Self {
            config_dir: dirs.config_dir().to_owned(),
            data_dir: dirs.data_local_dir().to_owned(),
        })
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join(FILE_NAME)
    }

    pub fn log_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        Config::default().validate().unwrap();
    }

    #[test]
    fn missing_file_yields_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config::load(&dir.path().join("nope.toml")).unwrap();
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn save_then_load_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join(FILE_NAME);
        let mut cfg = Config::default();
        cfg.device.name = "parrot-laptop".into();
        cfg.input.watchdog_timeout_ms = 1500;
        cfg.logging.level = LogLevel::Debug;
        cfg.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), cfg);
        // Overwrite in place.
        cfg.device.name = "renamed".into();
        cfg.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap().device.name, "renamed");
        assert!(!path.with_extension("toml.tmp").exists());
    }

    #[test]
    fn partial_file_fills_defaults() {
        let cfg = Config::from_toml("[device]\nname = \"win11\"\n", Path::new("x")).unwrap();
        assert_eq!(cfg.device.name, "win11");
        assert_eq!(cfg.input, InputConfig::default());
    }

    #[test]
    fn network_port_defaults_and_zero_rejected() {
        assert_eq!(Config::default().network.port, 47800);
        let err = Config::from_toml("[network]\nport = 0\n", Path::new("x"));
        assert!(matches!(
            err,
            Err(ConfigError::Invalid {
                field: "network.port",
                ..
            })
        ));
    }

    #[test]
    fn unknown_keys_rejected() {
        let err = Config::from_toml("[input]\nwatchdog_timout_ms = 5\n", Path::new("x"));
        assert!(matches!(err, Err(ConfigError::Parse { .. })));
    }

    #[test]
    fn out_of_range_rejected() {
        let err = Config::from_toml("[input]\ntransition_timeout_ms = 1\n", Path::new("x"));
        assert!(matches!(
            err,
            Err(ConfigError::Invalid {
                field: "input.transition_timeout_ms",
                ..
            })
        ));
    }

    #[test]
    fn watchdog_must_tolerate_heartbeat_jitter() {
        let mut cfg = Config::default();
        cfg.input.heartbeat_interval_ms = 500;
        cfg.input.watchdog_timeout_ms = 1000;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn control_chars_in_name_rejected() {
        let mut cfg = Config::default();
        cfg.device.name = "a\nb".into();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn invalid_config_is_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let mut cfg = Config::default();
        cfg.logging.max_files = 0;
        assert!(cfg.save(&path).is_err());
        assert!(!path.exists());
    }
}
