//! Platform-independent core of the MukiraFlow input path.
//!
//! * [`held::HeldInput`] — which keys and buttons are currently down, and how
//!   to release them all (the stuck-key guarantee).
//! * [`ownership::Ownership`] — the controller-side ownership state machine
//!   (`LocalControl`, `TransitionPending`, `RemoteControl`, `Recovering`,
//!   `Disconnected`).
//! * [`controlled::ControlledSide`] — the receiver side: grant arbitration,
//!   epoch/sequence filtering of incoming input, and the liveness watchdog.
//! * [`keymap`] — key identity between HID usages, evdev codes and Windows
//!   scan codes.
//! * [`layout`] — screen edges: where the pointer enters a peer's screen,
//!   the controller's model of the remote cursor, and when it comes back.
//!
//! Everything here is pure, synchronous logic. Time is passed in explicitly
//! so the state machines are deterministic under test. No allocation happens
//! on the per-event paths ([`ownership::Ownership::route`],
//! [`controlled::ControlledSide::on_input`], [`controlled::ControlledSide::on_motion`]).

#![forbid(unsafe_code)]

pub mod controlled;
pub mod held;
pub mod keymap;
pub mod layout;
pub mod ownership;

use std::time::Duration;

/// Timing parameters shared by both sides of a control session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timings {
    /// How long a controller waits for `GrantAccepted` before staying local.
    pub transition_timeout: Duration,
    /// How long a controller waits for a lost peer to return before
    /// abandoning recovery.
    pub recovery_timeout: Duration,
    /// Controller heartbeat period while controlling a peer.
    pub heartbeat_interval: Duration,
    /// Receiver releases all input if nothing arrives for this long.
    pub watchdog_timeout: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            transition_timeout: Duration::from_millis(300),
            recovery_timeout: Duration::from_millis(2000),
            heartbeat_interval: Duration::from_millis(250),
            watchdog_timeout: Duration::from_millis(1000),
        }
    }
}
