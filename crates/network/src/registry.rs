//! Paired-device registry.
//!
//! A JSON file in the data directory listing every device this one has
//! paired with. Revoked devices stay listed (so a revoked key is recognised
//! and refused instead of being treated as merely unknown) until the user
//! removes them. Saves are atomic.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use mf_protocol::Side;

use crate::identity::Fingerprint;

pub const REGISTRY_FILE: &str = "devices.json";

#[derive(Debug, Error)]
pub enum RegistryError {
    #[error("I/O error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("corrupt device registry {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub fingerprint: Fingerprint,
    /// Name the peer announced when paired. Display only, never trusted.
    pub name: String,
    /// Unix seconds.
    pub paired_at: u64,
    #[serde(default)]
    pub revoked: bool,
    /// Where this device's screen sits relative to ours. `None`: not
    /// placed yet, so the pointer never crosses to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
    /// Last address it was reached at (`ip:port`), used to reconnect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addr: Option<String>,
}

/// What the registry says about a peer key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    Paired,
    Revoked,
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    pub devices: Vec<Device>,
}

impl Registry {
    pub fn load(path: &Path) -> Result<Self, RegistryError> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|source| RegistryError::Parse {
                path: path.to_owned(),
                source,
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(RegistryError::Io {
                path: path.to_owned(),
                source,
            }),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), RegistryError> {
        let io = |source| RegistryError::Io {
            path: path.to_owned(),
            source,
        };
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir).map_err(io)?;
        let text = serde_json::to_vec_pretty(self).map_err(|source| RegistryError::Parse {
            path: path.to_owned(),
            source,
        })?;
        let tmp = path.with_extension("json.tmp");
        {
            let mut f = std::fs::File::create(&tmp).map_err(io)?;
            f.write_all(&text).map_err(io)?;
            f.sync_all().map_err(io)?;
        }
        std::fs::rename(&tmp, path).map_err(io)
    }

    pub fn trust(&self, fp: Fingerprint) -> Trust {
        match self.devices.iter().find(|d| d.fingerprint == fp) {
            Some(d) if d.revoked => Trust::Revoked,
            Some(_) => Trust::Paired,
            None => Trust::Unknown,
        }
    }

    pub fn get(&self, fp: Fingerprint) -> Option<&Device> {
        self.devices.iter().find(|d| d.fingerprint == fp)
    }

    /// Record a successful pairing. Re-pairing a revoked device un-revokes it
    /// (the user explicitly confirmed the SAS again).
    pub fn add_paired(&mut self, fp: Fingerprint, name: &str) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        match self.devices.iter_mut().find(|d| d.fingerprint == fp) {
            Some(d) => {
                d.name = name.to_owned();
                d.paired_at = now;
                d.revoked = false;
            }
            None => self.devices.push(Device {
                fingerprint: fp,
                name: name.to_owned(),
                paired_at: now,
                revoked: false,
                side: None,
                addr: None,
            }),
        }
    }

    /// Place a device's screen. Returns false if it is not in the registry.
    pub fn set_side(&mut self, fp: Fingerprint, side: Option<Side>) -> bool {
        match self.devices.iter_mut().find(|d| d.fingerprint == fp) {
            Some(d) => {
                d.side = side;
                true
            }
            None => false,
        }
    }

    /// Remember where a device was reached. Returns true if it changed.
    pub fn set_addr(&mut self, fp: Fingerprint, addr: &str) -> bool {
        match self.devices.iter_mut().find(|d| d.fingerprint == fp) {
            Some(d) if d.addr.as_deref() != Some(addr) => {
                d.addr = Some(addr.to_owned());
                true
            }
            _ => false,
        }
    }

    /// Find devices whose hex fingerprint starts with `prefix` (dashes and
    /// case ignored), for CLI convenience.
    pub fn find_by_prefix(&self, prefix: &str) -> Vec<&Device> {
        let p: String = prefix
            .chars()
            .filter(|c| *c != '-')
            .flat_map(char::to_lowercase)
            .collect();
        if p.is_empty() {
            return Vec::new();
        }
        self.devices
            .iter()
            .filter(|d| d.fingerprint.to_hex().starts_with(&p))
            .collect()
    }

    /// Mark a device revoked. Returns false if it is not in the registry.
    pub fn revoke(&mut self, fp: Fingerprint) -> bool {
        match self.devices.iter_mut().find(|d| d.fingerprint == fp) {
            Some(d) => {
                d.revoked = true;
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_states_and_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(REGISTRY_FILE);
        let a = Fingerprint([0xab; 32]);
        let b = Fingerprint([0xcd; 32]);

        let mut reg = Registry::load(&path).unwrap();
        assert_eq!(reg.trust(a), Trust::Unknown);
        reg.add_paired(a, "laptop");
        reg.add_paired(b, "parrot");
        assert!(reg.revoke(b));
        assert!(reg.set_side(a, Some(Side::Right)));
        assert!(reg.set_addr(a, "192.168.1.20:47800"));
        assert!(!reg.set_addr(a, "192.168.1.20:47800"));
        reg.save(&path).unwrap();

        let reg = Registry::load(&path).unwrap();
        assert_eq!(reg.trust(a), Trust::Paired);
        assert_eq!(reg.trust(b), Trust::Revoked);
        assert_eq!(reg.get(a).unwrap().side, Some(Side::Right));
        assert_eq!(
            reg.get(a).unwrap().addr.as_deref(),
            Some("192.168.1.20:47800")
        );
        // Fields added in M3 are optional: an M2 registry still loads.
        let old = r#"{"devices":[{"fingerprint":"abababababababababababababababababababababababababababababababab","name":"x","paired_at":1}]}"#;
        let r: Registry = serde_json::from_str(old).unwrap();
        assert_eq!(r.devices[0].side, None);
        assert_eq!(reg.find_by_prefix("ABAB-ab").len(), 1);
        assert!(reg.find_by_prefix("").is_empty());
    }

    #[test]
    fn repairing_unrevokes() {
        let mut reg = Registry::default();
        let a = Fingerprint([1; 32]);
        reg.add_paired(a, "x");
        reg.revoke(a);
        reg.add_paired(a, "x2");
        assert_eq!(reg.trust(a), Trust::Paired);
        assert_eq!(reg.devices.len(), 1);
    }

    #[test]
    fn corrupt_file_is_an_error_not_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(REGISTRY_FILE);
        std::fs::write(&path, b"{ nope").unwrap();
        assert!(matches!(
            Registry::load(&path),
            Err(RegistryError::Parse { .. })
        ));
    }
}
