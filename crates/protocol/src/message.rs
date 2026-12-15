//! Message definitions for the control, input and motion channels.
//!
//! **Append-only:** never reorder or remove variants or fields; postcard
//! encodes enum variants by index and struct fields by position.

use serde::{Deserialize, Serialize};

use crate::types::{Epoch, HidUsage, MouseButton, Point, Rect, Seq};
use crate::version::{ProtocolVersion, VersionRange};

/// Maximum length of a device's display name, in bytes.
pub const MAX_DEVICE_NAME_LEN: usize = 64;

/// Messages on the control stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlMessage {
    /// First message from each side after the authenticated QUIC handshake.
    Hello(Hello),
    /// Sent by the connection initiator once it has chosen a version.
    VersionSelected(ProtocolVersion),
    /// Controller → receiver: "you now receive my input under `epoch`;
    /// place the cursor at `entry`".
    Grant {
        epoch: Epoch,
        entry: Point,
    },
    /// Receiver → controller: grant accepted.
    GrantAccepted {
        epoch: Epoch,
    },
    /// Receiver → controller: grant refused.
    GrantRejected {
        epoch: Epoch,
        reason: RejectReason,
    },
    /// Controller → receiver: control session `epoch` is over. The receiver
    /// must release everything it injected under that epoch.
    Revoke {
        epoch: Epoch,
    },
    /// Liveness probe. `sent_micros` is the sender's monotonic clock; it is
    /// only ever interpreted by the sender (RTT measurement).
    Heartbeat {
        sent_micros: u64,
    },
    HeartbeatAck {
        echoed_micros: u64,
    },
    /// Orderly shutdown of the connection.
    Goodbye,
    /// Pairing only: the local user confirmed that the 6-digit code shown on
    /// both devices matches. Each side records the peer as paired only after
    /// sending *and* receiving this.
    PairingConfirmed,
    /// Pairing only: the local user rejected the code or cancelled.
    PairingRejected,
    /// The sender's desktop bounding box in its injection coordinate space.
    /// Sent right after the handshake and again whenever it changes. The
    /// controller needs it to map positions onto the receiver's screen.
    Screen(Rect),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RejectReason {
    /// The receiver is already controlled by another device or is itself
    /// controlling a remote device.
    Busy,
    /// The epoch is not newer than one already seen from this peer.
    StaleEpoch,
    /// The user disabled incoming control for this peer.
    NotPermitted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub versions: VersionRange,
    pub device_name: String,
}

impl Hello {
    /// Semantic validation applied after decoding untrusted input.
    pub fn validate(&self) -> Result<(), &'static str> {
        if !self.versions.is_well_formed() {
            return Err("version range min > max");
        }
        if self.device_name.is_empty() || self.device_name.len() > MAX_DEVICE_NAME_LEN {
            return Err("device name length out of range");
        }
        if self.device_name.chars().any(char::is_control) {
            return Err("device name contains control characters");
        }
        Ok(())
    }
}

/// Order-critical input, sent on the reliable input stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputEvent {
    /// Button transitions carry the pointer position so the receiver can
    /// move there first. This makes clicks land correctly even if the
    /// preceding motion datagram was lost or is still in flight.
    Button {
        button: MouseButton,
        pressed: bool,
        at: Point,
    },
    /// Wheel movement in units of 1/120 of a detent (Windows `WHEEL_DELTA`).
    Wheel { dx: i32, dy: i32 },
    /// Key transition. Repeated `pressed: true` for a held key is auto-repeat.
    Key { usage: HidUsage, pressed: bool },
    /// Release every key and button injected in this epoch.
    ReleaseAll,
}

impl InputEvent {
    /// Semantic validation applied after decoding untrusted input.
    pub fn validate(&self) -> Result<(), &'static str> {
        match self {
            InputEvent::Key { usage, .. } if !usage.is_valid() => Err("invalid HID usage"),
            // ±64 detents per event is far beyond any physical wheel.
            // `unsigned_abs`: `abs()` overflows on i32::MIN (panics in debug,
            // wraps negative and would pass this check in release).
            InputEvent::Wheel { dx, dy }
                if dx.unsigned_abs() > 120 * 64 || dy.unsigned_abs() > 120 * 64 =>
            {
                Err("wheel delta out of range")
            }
            _ => Ok(()),
        }
    }
}

/// One event on the input stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputFrame {
    pub epoch: Epoch,
    pub seq: Seq,
    pub event: InputEvent,
}

/// Pointer motion, sent as an unreliable QUIC datagram.
///
/// Motion is *absolute* in the receiver's coordinate space, so a lost or
/// reordered datagram never accumulates error: the receiver applies the
/// newest position and drops anything older (see `mf-input-core`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MotionDatagram {
    pub epoch: Epoch,
    pub seq: Seq,
    pub pos: Point,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_validation() {
        let ok = Hello {
            versions: VersionRange::LOCAL,
            device_name: "parrot-laptop".into(),
        };
        assert!(ok.validate().is_ok());

        let mut bad = ok.clone();
        bad.device_name = String::new();
        assert!(bad.validate().is_err());

        bad.device_name = "x".repeat(MAX_DEVICE_NAME_LEN + 1);
        assert!(bad.validate().is_err());

        bad.device_name = "evil\u{1b}[2J".into();
        assert!(bad.validate().is_err());
    }

    #[test]
    fn input_validation() {
        assert!(
            InputEvent::Key {
                usage: HidUsage(0x04),
                pressed: true
            }
            .validate()
            .is_ok()
        );
        assert!(
            InputEvent::Key {
                usage: HidUsage(0x1FF),
                pressed: true
            }
            .validate()
            .is_err()
        );
        assert!(InputEvent::Wheel { dx: 0, dy: 120 }.validate().is_ok());
        assert!(
            InputEvent::Wheel {
                dx: 0,
                dy: i32::MIN
            }
            .validate()
            .is_err()
        );
    }
}
