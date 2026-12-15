//! Long-term device identity.
//!
//! Each device owns one Ed25519 key pair, generated locally on first run. The
//! peer's identity is the SHA-256 of its certificate's SubjectPublicKeyInfo
//! (the [`Fingerprint`]); certificates themselves are throwaway self-signed
//! wrappers regenerated at every start, so only the key is persisted.
//!
//! Storage (see `docs/SECURITY_MODEL.md`):
//! * Linux: PKCS#8 in a file created with mode 0600. A file readable by group
//!   or others is refused, the same way OpenSSH treats private keys.
//! * Windows: PKCS#8 encrypted with DPAPI (current-user scope).

use std::fmt;
use std::path::{Path, PathBuf};

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

/// File name of the protected private key inside the data directory.
pub const KEY_FILE: &str = "device-identity.key";

#[derive(Debug, Error)]
pub enum IdentityError {
    #[error("I/O error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} is accessible by other users (mode {mode:o}); run `chmod 600` on it")]
    InsecurePermissions { path: PathBuf, mode: u32 },
    #[error("could not unprotect the device key: {0}")]
    Unprotect(String),
    #[error("key or certificate error: {0}")]
    Crypto(String),
}

/// SHA-256 of a device's SubjectPublicKeyInfo. This is what peers pin.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fingerprint(pub [u8; 32]);

impl Fingerprint {
    pub fn of_spki(spki_der: &[u8]) -> Self {
        let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, spki_der);
        let mut out = [0u8; 32];
        out.copy_from_slice(digest.as_ref());
        Self(out)
    }

    /// Fingerprint of the public key inside a DER certificate.
    pub fn of_cert(cert: &CertificateDer<'_>) -> Result<Self, IdentityError> {
        let parsed = rustls::server::ParsedCertificate::try_from(cert)
            .map_err(|e| IdentityError::Crypto(e.to_string()))?;
        Ok(Self::of_spki(parsed.subject_public_key_info().as_ref()))
    }

    /// Full lowercase hex (64 characters).
    pub fn to_hex(&self) -> String {
        use fmt::Write;
        self.0.iter().fold(String::with_capacity(64), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
    }

    /// Human-comparable short form: first 8 bytes as four groups, e.g.
    /// `3fa2-91c0-7d1e-b604`.
    pub fn short(&self) -> String {
        let h = self.to_hex();
        format!("{}-{}-{}-{}", &h[0..4], &h[4..8], &h[8..12], &h[12..16])
    }

    pub fn from_hex(s: &str) -> Option<Self> {
        let s = s.trim();
        if s.len() != 64 || !s.is_ascii() {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(Self(out))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({})", self.short())
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.short())
    }
}

impl Serialize for Fingerprint {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Fingerprint {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Fingerprint::from_hex(&s).ok_or_else(|| serde::de::Error::custom("invalid fingerprint"))
    }
}

/// This device's key pair and a freshly generated self-signed certificate.
pub struct Identity {
    key_pkcs8: Vec<u8>,
    cert: CertificateDer<'static>,
    fingerprint: Fingerprint,
}

impl fmt::Debug for Identity {
    // Never print key material.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity")
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

impl Identity {
    /// A new random identity (not persisted).
    pub fn generate() -> Result<Self, IdentityError> {
        let kp = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).map_err(crypto)?;
        Self::from_pkcs8(kp.serialize_der())
    }

    fn from_pkcs8(key_pkcs8: Vec<u8>) -> Result<Self, IdentityError> {
        let der = PrivatePkcs8KeyDer::from(key_pkcs8.as_slice());
        let kp = rcgen::KeyPair::from_pkcs8_der_and_sign_algo(&der, &rcgen::PKCS_ED25519)
            .map_err(crypto)?;
        // The name inside the certificate is irrelevant: peers pin the key.
        let mut params =
            rcgen::CertificateParams::new(vec!["mukiraflow.invalid".to_owned()]).map_err(crypto)?;
        params.distinguished_name = rcgen::DistinguishedName::new();
        let cert = params.self_signed(&kp).map_err(crypto)?;
        let fingerprint = Fingerprint::of_spki(&kp.public_key_der());
        Ok(Self {
            key_pkcs8,
            cert: cert.der().clone(),
            fingerprint,
        })
    }

    /// Load the identity from `dir`, creating and storing a new one if none
    /// exists yet.
    pub fn load_or_create(dir: &Path) -> Result<Self, IdentityError> {
        let path = dir.join(KEY_FILE);
        match store::read(&path) {
            Ok(pkcs8) => Self::from_pkcs8(pkcs8),
            Err(IdentityError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                let id = Self::generate()?;
                store::write_new(&path, &id.key_pkcs8)?;
                tracing::info!(fingerprint = %id.fingerprint, "generated new device identity");
                Ok(id)
            }
            Err(e) => Err(e),
        }
    }

    pub fn fingerprint(&self) -> Fingerprint {
        self.fingerprint
    }

    pub fn cert(&self) -> CertificateDer<'static> {
        self.cert.clone()
    }

    pub fn private_key(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key_pkcs8.clone()))
    }
}

fn crypto(e: rcgen::Error) -> IdentityError {
    IdentityError::Crypto(e.to_string())
}

#[cfg(unix)]
mod store {
    use super::IdentityError;
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::path::Path;

    pub fn read(path: &Path) -> Result<Vec<u8>, IdentityError> {
        let io = |source| IdentityError::Io {
            path: path.to_owned(),
            source,
        };
        let meta = std::fs::metadata(path).map_err(io)?;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(IdentityError::InsecurePermissions {
                path: path.to_owned(),
                mode,
            });
        }
        std::fs::read(path).map_err(io)
    }

    pub fn write_new(path: &Path, data: &[u8]) -> Result<(), IdentityError> {
        let io = |source| IdentityError::Io {
            path: path.to_owned(),
            source,
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        // create_new: never clobber an existing key; mode applies atomically
        // at creation, so the key is never briefly world-readable.
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(io)?;
        f.write_all(data).map_err(io)?;
        f.sync_all().map_err(io)
    }
}

#[cfg(windows)]
mod store {
    use super::IdentityError;
    use std::io::Write;
    use std::path::Path;

    pub fn read(path: &Path) -> Result<Vec<u8>, IdentityError> {
        let blob = std::fs::read(path).map_err(|source| IdentityError::Io {
            path: path.to_owned(),
            source,
        })?;
        super::dpapi::unprotect(&blob).map_err(IdentityError::Unprotect)
    }

    pub fn write_new(path: &Path, data: &[u8]) -> Result<(), IdentityError> {
        let io = |source| IdentityError::Io {
            path: path.to_owned(),
            source,
        };
        let blob = super::dpapi::protect(data).map_err(IdentityError::Unprotect)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(io)?;
        f.write_all(&blob).map_err(io)?;
        f.sync_all().map_err(io)
    }
}

/// DPAPI wrappers (current-user scope, no UI).
#[cfg(windows)]
pub(crate) mod dpapi {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    fn blob(data: &[u8]) -> Result<CRYPT_INTEGER_BLOB, String> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(data.len()).map_err(|_| "data too large".to_owned())?,
            // DPAPI only reads the input blob.
            pbData: data.as_ptr().cast_mut(),
        })
    }

    /// Copy the output blob into a Vec and free the LocalAlloc'd buffer.
    ///
    /// # Safety
    /// `out` must have been filled by a successful DPAPI call.
    unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        // SAFETY: on success DPAPI sets pbData to a LocalAlloc buffer of
        // cbData bytes, which we copy and then free exactly once.
        unsafe {
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData.cast());
            v
        }
    }

    pub fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
        let input = blob(data)?;
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: all pointers are valid for the call; optional ones are null.
        let ok = unsafe {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(format!(
                "CryptProtectData failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: the call succeeded.
        Ok(unsafe { take(out) })
    }

    pub fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
        let input = blob(data)?;
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: all pointers are valid for the call; optional ones are null.
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(format!(
                "CryptUnprotectData failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: the call succeeded.
        Ok(unsafe { take(out) })
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn roundtrip() {
            let secret = b"not really a key".to_vec();
            let sealed = super::protect(&secret).unwrap();
            assert_ne!(sealed, secret);
            assert_eq!(super::unprotect(&sealed).unwrap(), secret);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_matches_certificate_key() {
        let id = Identity::generate().unwrap();
        assert_eq!(Fingerprint::of_cert(&id.cert()).unwrap(), id.fingerprint());
    }

    #[test]
    fn hex_roundtrip_and_rejects_garbage() {
        let id = Identity::generate().unwrap();
        let fp = id.fingerprint();
        assert_eq!(Fingerprint::from_hex(&fp.to_hex()), Some(fp));
        assert_eq!(Fingerprint::from_hex("zz"), None);
        assert_eq!(Fingerprint::from_hex(&"é".repeat(32)), None);
        assert_eq!(fp.short().len(), 19);
    }

    #[test]
    fn persisted_identity_is_stable() {
        let dir = tempfile::tempdir().unwrap();
        let a = Identity::load_or_create(dir.path()).unwrap();
        let b = Identity::load_or_create(dir.path()).unwrap();
        assert_eq!(a.fingerprint(), b.fingerprint());
        // Certificates differ (fresh each start) but pin the same key.
        assert_eq!(Fingerprint::of_cert(&b.cert()).unwrap(), a.fingerprint());
    }

    #[test]
    fn debug_does_not_leak_key() {
        let id = Identity::generate().unwrap();
        let dbg = format!("{id:?}");
        assert!(!dbg.contains("key_pkcs8"));
    }

    #[cfg(unix)]
    #[test]
    fn key_file_is_owner_only_and_loose_mode_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        Identity::load_or_create(dir.path()).unwrap();
        let path = dir.path().join(KEY_FILE);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            Identity::load_or_create(dir.path()),
            Err(IdentityError::InsecurePermissions { .. })
        ));
    }
}
