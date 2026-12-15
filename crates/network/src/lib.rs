//! MukiraFlow transport.
//!
//! * [`identity`]: the device's long-term Ed25519 key and its [`Fingerprint`].
//! * [`verify`]: rustls verifiers that check key possession, not CA chains.
//! * [`registry`]: paired devices and revocation.
//! * [`transport`]: QUIC endpoint, trust enforcement, protocol handshake,
//!   control/input streams and motion datagrams.
//! * [`pairing`] and [`sas`]: user-confirmed pairing against MITM.
//!
//! `ipc` is the local control interface shared by the agent and the app.

pub mod discovery;
pub mod identity;
pub mod ipc;
pub mod pairing;
pub mod registry;
pub mod sas;
pub mod transport;
pub mod verify;

pub use discovery::{Discovery, Found};
pub use identity::{Fingerprint, Identity};
pub use pairing::{PairOutcome, PairingCandidate};
pub use registry::{Registry, Trust};
pub use transport::{
    ClipboardReceiver, ControlReceiver, ControlSender, Endpoint, IncomingStream, InputReceiver,
    InputSender, Link, Mode, NetError, PeerInfo, Session,
};
