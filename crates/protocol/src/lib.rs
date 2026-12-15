//! MukiraFlow wire protocol.
//!
//! This crate defines every message exchanged between MukiraFlow agents and the
//! rules for encoding them. It is transport-agnostic: the QUIC transport
//! (Milestone 2) carries these frames on three logical channels:
//!
//! | Channel          | QUIC primitive          | Carries                                   |
//! |------------------|-------------------------|-------------------------------------------|
//! | control          | bidirectional stream    | [`ControlMessage`]                        |
//! | input (critical) | unidirectional stream   | [`InputFrame`] (keys, buttons, wheel)     |
//! | motion           | unreliable datagrams    | [`MotionDatagram`] (absolute pointer pos) |
//!
//! Wire stability rules (see `docs/NETWORK_PROTOCOL.md`):
//! * enum variants and struct fields are only ever **appended**;
//! * a sender never emits a variant newer than the negotiated version;
//! * golden-byte tests in `tests/wire_format.rs` pin the encoding.

#![forbid(unsafe_code)]

pub mod codec;
pub mod message;
pub mod types;
pub mod version;

pub use codec::{DecodeError, EncodeError, FrameLimit};
pub use message::{ControlMessage, Hello, InputEvent, InputFrame, MotionDatagram, RejectReason};
pub use types::{Epoch, HidUsage, MouseButton, Point, Rect, Seq, Side};
pub use version::{ProtocolVersion, VersionRange};
