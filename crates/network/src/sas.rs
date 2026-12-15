//! Short authentication string for pairing.
//!
//! Both devices derive a 6-digit code from the TLS exporter of the live
//! connection. The exporter secret depends on the full handshake transcript,
//! which includes both certificates (client authentication is mandatory), so
//! a man in the middle — who must run two separate handshakes — produces two
//! different codes. The users compare the codes and confirm on both devices.
//!
//! The context also binds both fingerprints in a fixed (sorted) order, so the
//! code is the same on both sides regardless of who initiated.

use crate::identity::Fingerprint;

/// TLS exporter label (RFC 8446 §7.5).
pub const EXPORTER_LABEL: &[u8] = b"EXPORTER-mukiraflow-pairing-sas-v1";

/// Exporter context for a pair of devices: both fingerprints, sorted.
pub fn context(a: Fingerprint, b: Fingerprint) -> [u8; 64] {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    let mut ctx = [0u8; 64];
    ctx[..32].copy_from_slice(&lo.0);
    ctx[32..].copy_from_slice(&hi.0);
    ctx
}

/// Reduce exporter output to a 6-digit decimal code. 64 bits mod 10^6 has a
/// bias below 10^-13.
pub fn code_from_exporter(material: &[u8; 8]) -> u32 {
    (u64::from_le_bytes(*material) % 1_000_000) as u32
}

/// Format as `123 456` for reading aloud.
pub fn format_code(code: u32) -> String {
    format!("{:03} {:03}", code / 1000, code % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_is_order_independent() {
        let a = Fingerprint([1; 32]);
        let b = Fingerprint([2; 32]);
        assert_eq!(context(a, b), context(b, a));
        assert_ne!(context(a, b), context(a, a));
    }

    #[test]
    fn code_is_six_digits_zero_padded() {
        assert_eq!(format_code(42), "000 042");
        assert_eq!(format_code(999_999), "999 999");
        assert!(code_from_exporter(&[0xFF; 8]) < 1_000_000);
    }
}
