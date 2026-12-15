//! Protocol version negotiation.
//!
//! Each agent advertises the inclusive range of versions it can speak. The
//! negotiated version is the highest version both ranges contain. Ordering is
//! lexicographic on `(major, minor)`.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A protocol version. Field order matters: derived `Ord` compares `major` first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ProtocolVersion {
    pub major: u16,
    pub minor: u16,
}

impl ProtocolVersion {
    pub const fn new(major: u16, minor: u16) -> Self {
        Self { major, minor }
    }
}

impl std::fmt::Display for ProtocolVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// The version this build speaks natively.
pub const CURRENT: ProtocolVersion = ProtocolVersion::new(1, 0);

/// The oldest version this build still accepts.
pub const MIN_SUPPORTED: ProtocolVersion = ProtocolVersion::new(1, 0);

/// Inclusive range of supported versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionRange {
    pub min: ProtocolVersion,
    pub max: ProtocolVersion,
}

impl VersionRange {
    /// The range supported by this build.
    pub const LOCAL: VersionRange = VersionRange {
        min: MIN_SUPPORTED,
        max: CURRENT,
    };

    pub fn is_well_formed(&self) -> bool {
        self.min <= self.max
    }

    /// Pick the highest version contained in both ranges.
    pub fn negotiate(&self, peer: &VersionRange) -> Result<ProtocolVersion, NegotiationError> {
        if !self.is_well_formed() || !peer.is_well_formed() {
            return Err(NegotiationError::MalformedRange);
        }
        let high = self.max.min(peer.max);
        let low = self.min.max(peer.min);
        if high >= low {
            Ok(high)
        } else {
            Err(NegotiationError::NoCommonVersion {
                local: *self,
                peer: *peer,
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NegotiationError {
    #[error("version range has min > max")]
    MalformedRange,
    #[error("no common protocol version (local {local:?}, peer {peer:?})")]
    NoCommonVersion {
        local: VersionRange,
        peer: VersionRange,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn r(a: (u16, u16), b: (u16, u16)) -> VersionRange {
        VersionRange {
            min: ProtocolVersion::new(a.0, a.1),
            max: ProtocolVersion::new(b.0, b.1),
        }
    }

    #[test]
    fn identical_ranges_pick_max() {
        assert_eq!(
            r((1, 0), (1, 3)).negotiate(&r((1, 0), (1, 3))),
            Ok(ProtocolVersion::new(1, 3))
        );
    }

    #[test]
    fn newer_peer_falls_back_to_our_max() {
        assert_eq!(
            r((1, 0), (1, 2)).negotiate(&r((1, 1), (2, 0))),
            Ok(ProtocolVersion::new(1, 2))
        );
    }

    #[test]
    fn disjoint_ranges_fail() {
        assert!(matches!(
            r((1, 0), (1, 9)).negotiate(&r((2, 0), (2, 1))),
            Err(NegotiationError::NoCommonVersion { .. })
        ));
    }

    #[test]
    fn malformed_range_rejected() {
        assert_eq!(
            r((1, 0), (1, 0)).negotiate(&r((2, 0), (1, 0))),
            Err(NegotiationError::MalformedRange)
        );
    }

    #[test]
    fn negotiation_is_symmetric() {
        let a = r((1, 0), (1, 4));
        let b = r((1, 2), (3, 0));
        assert_eq!(a.negotiate(&b), b.negotiate(&a));
    }
}
