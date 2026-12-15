//! Pairing: SAS comparison and mutual confirmation.
//!
//! ```text
//! initiator                                 responder (pairing window open)
//!   │── QUIC/TLS 1.3, mutual certs, ALPN mukiraflow-pair/1 ──│
//!   │── Hello / Hello / VersionSelected ─────────────────────│
//!   │   both show SAS = exporter(transcript, both keys)      │
//!   │   users compare the 6 digits and confirm               │
//!   │── PairingConfirmed ──▶      ◀── PairingConfirmed ──────│
//!   │   each side records the peer only after sending *and* receiving
//!   │   confirmation; any rejection aborts on both sides
//! ```

use crate::identity::Fingerprint;
use crate::sas;
use crate::transport::{NetError, Session, close};
use mf_protocol::message::ControlMessage;

/// A pairing connection waiting for the user's decision.
#[derive(Debug)]
pub struct PairingCandidate {
    session: Session,
    sas: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairOutcome {
    /// Both users confirmed. Record `fingerprint` in the registry.
    Paired {
        fingerprint: Fingerprint,
        name: String,
    },
    /// The local user rejected.
    RejectedLocally,
    /// The peer's user rejected or cancelled.
    RejectedByPeer,
}

impl PairingCandidate {
    /// Wrap a session established in [`crate::Mode::Pairing`].
    pub fn new(session: Session, local: Fingerprint) -> Result<Self, NetError> {
        let mut out = [0u8; 8];
        session.export_keying_material(
            &mut out,
            sas::EXPORTER_LABEL,
            &sas::context(local, session.peer.fingerprint),
        )?;
        Ok(Self {
            sas: sas::code_from_exporter(&out),
            session,
        })
    }

    /// The 6-digit code to show the user.
    pub fn code(&self) -> u32 {
        self.sas
    }

    pub fn peer_name(&self) -> &str {
        &self.session.peer.name
    }

    pub fn peer_fingerprint(&self) -> Fingerprint {
        self.session.peer.fingerprint
    }

    pub fn remote_address(&self) -> std::net::SocketAddr {
        self.session.remote_address()
    }

    /// Send the local decision and wait for the peer's.
    pub async fn finish(mut self, accept: bool) -> Result<PairOutcome, NetError> {
        if !accept {
            let _ = self
                .session
                .control
                .send(&ControlMessage::PairingRejected)
                .await;
            self.session
                .close_with(close::PAIRING_REJECTED, b"rejected");
            return Ok(PairOutcome::RejectedLocally);
        }
        self.session
            .control
            .send(&ControlMessage::PairingConfirmed)
            .await?;
        let reply = self.session.control.recv().await;
        let outcome = match reply {
            Ok(Some(ControlMessage::PairingConfirmed)) => PairOutcome::Paired {
                fingerprint: self.session.peer.fingerprint,
                name: self.session.peer.name.clone(),
            },
            Ok(Some(ControlMessage::PairingRejected)) => PairOutcome::RejectedByPeer,
            // A close with the rejection code races the message itself.
            Err(NetError::Read(quinn::ReadError::ConnectionLost(
                quinn::ConnectionError::ApplicationClosed(c),
            ))) if c.error_code == close::PAIRING_REJECTED.into() => PairOutcome::RejectedByPeer,
            Ok(other) => {
                self.session.close_with(close::PROTOCOL, b"unexpected");
                return Err(NetError::Protocol(format!(
                    "expected pairing decision, got {other:?}"
                )));
            }
            Err(e) => return Err(e),
        };
        self.session.close().await;
        Ok(outcome)
    }
}
