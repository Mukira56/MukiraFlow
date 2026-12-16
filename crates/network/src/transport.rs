//! QUIC transport with pinned-key mutual authentication.
//!
//! * TLS 1.3 only, aws-lc-rs provider (hybrid X25519MLKEM768 key exchange
//!   preferred, so recorded keystrokes stay safe against a future quantum
//!   attacker), **0-RTT disabled** on both sides
//!   (rustls defaults: `max_early_data_size = 0`, `enable_early_data = false`;
//!   asserted in tests).
//! * Both peers present a certificate. Trust is decided right after the
//!   handshake: in [`Mode::Normal`] the peer key must be paired and not
//!   revoked, otherwise the connection is closed with [`close::UNTRUSTED`].
//! * ALPN separates normal sessions from pairing, so a pairing attempt can
//!   never be mistaken for (or upgraded into) an input session.
//!
//! Channels (see `docs/NETWORK_PROTOCOL.md`): one bidirectional control
//! stream opened by the initiator, one unidirectional input stream per
//! controller, and QUIC datagrams for motion. Every unidirectional stream
//! starts with a one-byte [`StreamKind`] tag: input, clipboard (file
//! streams later).

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use mf_protocol::codec::{decode_datagram, decode_frame, encode_datagram, encode_frame};
use mf_protocol::message::{ControlMessage, Hello, InputFrame, MotionDatagram};
use mf_protocol::{DecodeError, FrameLimit, ProtocolVersion, VersionRange};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::pki_types::CertificateDer;
use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

use crate::identity::{Fingerprint, Identity};
use crate::registry::{Registry, Trust};
use crate::verify::{PinnedClientVerifier, PinnedServerVerifier};

/// Default UDP port.
pub const DEFAULT_PORT: u16 = 47800;
/// ALPN for normal (input-sharing) sessions.
pub const ALPN_SESSION: &[u8] = b"mukiraflow/1";
/// ALPN for pairing.
pub const ALPN_PAIRING: &[u8] = b"mukiraflow-pair/1";
/// Server name sent in the ClientHello. Meaningless: peers pin keys.
const SERVER_NAME: &str = "mukiraflow.invalid";
/// How long either side waits for the protocol handshake after TLS.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// QUIC application close codes.
pub mod close {
    pub const NORMAL: u32 = 0;
    pub const UNTRUSTED: u32 = 1;
    pub const PROTOCOL: u32 = 2;
    pub const VERSION: u32 = 3;
    pub const PAIRING_REJECTED: u32 = 4;
}

/// Tag byte at the start of every unidirectional stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum StreamKind {
    Input = 1,
    /// One clipboard item: a format byte, then the content until FIN.
    Clipboard = 2,
    /// One file, on a *bidirectional* stream: see [`crate::files`].
    File = 3,
}

/// Clipboard formats on a [`StreamKind::Clipboard`] stream.
pub mod clipboard_format {
    /// UTF-8 text.
    pub const TEXT: u8 = 0;
}

/// Largest clipboard item accepted (8 MiB, as `mf_platform::clipboard`).
pub const MAX_CLIPBOARD: usize = 8 << 20;

/// A unidirectional stream the peer opened.
#[derive(Debug)]
pub enum IncomingStream {
    Input(InputReceiver),
    Clipboard(ClipboardReceiver),
}

/// An incoming clipboard item; read it with [`ClipboardReceiver::text`].
#[derive(Debug)]
pub struct ClipboardReceiver {
    recv: quinn::RecvStream,
}

impl ClipboardReceiver {
    /// The whole item as text. Oversized, non-text or invalid UTF-8 items
    /// are protocol errors (the stream is dropped, the session survives).
    pub async fn text(mut self) -> Result<String, NetError> {
        let mut fmt = [0u8; 1];
        self.recv
            .read_exact(&mut fmt)
            .await
            .map_err(|_| NetError::Protocol("clipboard stream ended early".into()))?;
        if fmt[0] != clipboard_format::TEXT {
            return Err(NetError::Protocol(format!(
                "unknown clipboard format {}",
                fmt[0]
            )));
        }
        let bytes = self
            .recv
            .read_to_end(MAX_CLIPBOARD)
            .await
            .map_err(|e| NetError::Protocol(format!("clipboard: {e}")))?;
        String::from_utf8(bytes)
            .map_err(|_| NetError::Protocol("clipboard text is not UTF-8".into()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Input sharing. Only paired, non-revoked peers are accepted.
    Normal,
    /// Pairing. Any key is accepted for the duration of the SAS comparison.
    Pairing,
}

fn alpn_mode(conn: &quinn::Connection) -> Option<Mode> {
    let alpn = conn
        .handshake_data()
        .and_then(|d| d.downcast::<quinn::crypto::rustls::HandshakeData>().ok())
        .and_then(|d| d.protocol)?;
    [Mode::Normal, Mode::Pairing]
        .into_iter()
        .find(|m| m.alpn() == alpn.as_slice())
}

impl Mode {
    fn alpn(self) -> &'static [u8] {
        match self {
            Mode::Normal => ALPN_SESSION,
            Mode::Pairing => ALPN_PAIRING,
        }
    }
}

#[derive(Debug, Error)]
pub enum NetError {
    #[error("TLS configuration: {0}")]
    Tls(#[from] rustls::Error),
    #[error("QUIC configuration: {0}")]
    Config(String),
    #[error("I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("connect: {0}")]
    Connect(#[from] quinn::ConnectError),
    #[error("connection: {0}")]
    Connection(#[from] quinn::ConnectionError),
    #[error("stream write: {0}")]
    Write(#[from] quinn::WriteError),
    #[error("stream read: {0}")]
    Read(#[from] quinn::ReadError),
    #[error("datagram: {0}")]
    Datagram(#[from] quinn::SendDatagramError),
    /// An outcome the other computer reported (refused, could not store).
    #[error("{0}")]
    Peer(String),
    #[error("protocol violation: {0}")]
    Protocol(String),
    #[error("malformed frame: {0}")]
    Decode(#[from] DecodeError),
    #[error("peer {0} is not paired with this device")]
    Untrusted(Fingerprint),
    #[error("peer {0} has been revoked")]
    Revoked(Fingerprint),
    #[error("the peer refused us: this device is not paired with it (or was revoked)")]
    RefusedByPeer,
    #[error("no common protocol version")]
    VersionMismatch,
    #[error("peer did not complete the handshake in time")]
    Timeout,
    #[error("peer is in the wrong mode (pairing vs. session)")]
    WrongMode,
    #[error("this device is not accepting pairing requests right now")]
    PairingClosed,
    #[error("cancelled")]
    Cancelled,
}

impl NetError {
    /// Translate the peer's application close code into a clear error.
    fn from_closed(e: quinn::ConnectionError) -> Self {
        if let quinn::ConnectionError::ApplicationClosed(ref c) = e {
            match u32::try_from(c.error_code.into_inner()) {
                Ok(close::UNTRUSTED) => return NetError::RefusedByPeer,
                Ok(close::VERSION) => return NetError::VersionMismatch,
                _ => {}
            }
        }
        NetError::Connection(e)
    }
}

static TLS13_ONLY: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS13];

fn tls_versions() -> &'static [&'static rustls::SupportedProtocolVersion] {
    TLS13_ONLY
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

fn transport_config() -> Arc<quinn::TransportConfig> {
    let mut t = quinn::TransportConfig::default();
    // Detect a dead peer quickly; keep NAT/Wi-Fi state warm.
    t.keep_alive_interval(Some(Duration::from_millis(500)));
    // The constant is far below the VarInt limit.
    t.max_idle_timeout(quinn::IdleTimeout::try_from(Duration::from_secs(5)).ok());
    t.datagram_receive_buffer_size(Some(64 * 1024));
    // Older motion is worthless; do not let a backlog build up.
    t.datagram_send_buffer_size(16 * 1024);
    // LAN: start from a realistic RTT instead of quinn's 333 ms default so
    // the first loss is detected quickly.
    t.initial_rtt(Duration::from_millis(10));
    Arc::new(t)
}

fn server_crypto(id: &Identity) -> Result<rustls::ServerConfig, NetError> {
    let mut cfg = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(tls_versions())?
        .with_client_cert_verifier(PinnedClientVerifier::new())
        .with_single_cert(vec![id.cert()], id.private_key())?;
    cfg.alpn_protocols = vec![ALPN_SESSION.to_vec(), ALPN_PAIRING.to_vec()];
    cfg.max_early_data_size = 0;
    Ok(cfg)
}

fn client_crypto(id: &Identity, mode: Mode) -> Result<rustls::ClientConfig, NetError> {
    let mut cfg = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(tls_versions())?
        .dangerous()
        .with_custom_certificate_verifier(PinnedServerVerifier::new())
        .with_client_auth_cert(vec![id.cert()], id.private_key())?;
    cfg.alpn_protocols = vec![mode.alpn().to_vec()];
    cfg.enable_early_data = false;
    Ok(cfg)
}

/// A bound QUIC endpoint that can both accept and initiate connections.
#[derive(Debug, Clone)]
pub struct Endpoint {
    inner: quinn::Endpoint,
    session_client: quinn::ClientConfig,
    pairing_client: quinn::ClientConfig,
    local: Fingerprint,
}

impl Endpoint {
    /// Bind to `addr` (use port 0 for an ephemeral port).
    pub fn bind(id: &Identity, addr: SocketAddr) -> Result<Self, NetError> {
        warm_rng();
        let server = QuicServerConfig::try_from(server_crypto(id)?)
            .map_err(|e| NetError::Config(e.to_string()))?;
        let mut server = quinn::ServerConfig::with_crypto(Arc::new(server));
        server.transport_config(transport_config());
        let client = |mode| -> Result<quinn::ClientConfig, NetError> {
            let c = QuicClientConfig::try_from(client_crypto(id, mode)?)
                .map_err(|e| NetError::Config(e.to_string()))?;
            let mut c = quinn::ClientConfig::new(Arc::new(c));
            c.transport_config(transport_config());
            Ok(c)
        };
        Ok(Self {
            inner: quinn::Endpoint::server(server, addr)?,
            session_client: client(Mode::Normal)?,
            pairing_client: client(Mode::Pairing)?,
            local: id.fingerprint(),
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, NetError> {
        Ok(self.inner.local_addr()?)
    }

    pub fn fingerprint(&self) -> Fingerprint {
        self.local
    }

    /// Wait for the next incoming connection attempt. `None` once closed.
    pub async fn accept(&self) -> Option<quinn::Incoming> {
        self.inner.accept().await
    }

    /// Initiate a connection and run the protocol handshake.
    pub async fn connect(
        &self,
        addr: SocketAddr,
        mode: Mode,
        device_name: &str,
        registry: &Registry,
    ) -> Result<Session, NetError> {
        let cfg = match mode {
            Mode::Normal => self.session_client.clone(),
            Mode::Pairing => self.pairing_client.clone(),
        };
        let conn = self
            .inner
            .connect_with(cfg, addr, SERVER_NAME)?
            .await
            .map_err(NetError::from_closed)?;
        let peer = authorize(&conn, mode, registry)?;
        let c = conn.clone();
        let fut = async move {
            let (send, recv) = c.open_bi().await?;
            let mut control = Control::new(send, recv);
            let version = handshake_initiator(&mut control, device_name).await?;
            Ok::<_, NetError>((control, version))
        };
        finish(conn, peer, fut).await
    }

    /// Complete an incoming connection: TLS, trust check, protocol handshake.
    /// Fails with [`NetError::WrongMode`] if the peer used the other ALPN.
    pub async fn complete(
        incoming: quinn::Incoming,
        mode: Mode,
        device_name: &str,
        registry: &Registry,
    ) -> Result<Session, NetError> {
        let conn = incoming.await?;
        if alpn_mode(&conn) != Some(mode) {
            conn.close(close::PROTOCOL.into(), b"wrong mode");
            return Err(NetError::WrongMode);
        }
        Self::complete_conn(conn, mode, device_name, registry).await
    }

    pub async fn complete_any(
        incoming: quinn::Incoming,
        pairing_open: impl FnOnce() -> bool,
        device_name: &str,
        registry: &Registry,
    ) -> Result<(Mode, Session), NetError> {
        let conn = incoming.await?;
        let mode = match alpn_mode(&conn) {
            Some(Mode::Pairing) if !pairing_open() => {
                conn.close(
                    close::PAIRING_REJECTED.into(),
                    b"not accepting pairing requests",
                );
                return Err(NetError::PairingClosed);
            }
            Some(m) => m,
            None => {
                conn.close(close::PROTOCOL.into(), b"wrong mode");
                return Err(NetError::WrongMode);
            }
        };
        let s = Self::complete_conn(conn, mode, device_name, registry).await?;
        Ok((mode, s))
    }

    async fn complete_conn(
        conn: quinn::Connection,
        mode: Mode,
        device_name: &str,
        registry: &Registry,
    ) -> Result<Session, NetError> {
        let peer = authorize(&conn, mode, registry)?;
        let c = conn.clone();
        let fut = async move {
            let (send, recv) = c.accept_bi().await?;
            let mut control = Control::new(send, recv);
            let version = handshake_responder(&mut control, device_name).await?;
            Ok::<_, NetError>((control, version))
        };
        finish(conn, peer, fut).await
    }

    /// Close every connection and stop accepting.
    pub fn close(&self) {
        self.inner.close(close::NORMAL.into(), b"shutdown");
    }

    /// Wait until outgoing close frames have been sent.
    pub async fn wait_idle(&self) {
        self.inner.wait_idle().await;
    }
}

/// aws-lc seeds its DRBG (CPU-jitter entropy) on the first random draw in a
/// process, which measured at 80-90 ms on the Parrot machine (i5-6300U).
/// Pay that at bind time instead of inside the first handshake.
fn warm_rng() {
    use aws_lc_rs::rand::SecureRandom;
    let mut scratch = [0u8; 16];
    let _ = aws_lc_rs::rand::SystemRandom::new().fill(&mut scratch);
}

async fn finish(
    conn: quinn::Connection,
    peer_fp: Fingerprint,
    fut: impl Future<Output = Result<(Control, (ProtocolVersion, String)), NetError>>,
) -> Result<Session, NetError> {
    match tokio::time::timeout(HANDSHAKE_TIMEOUT, fut).await {
        Ok(Ok((control, (version, peer_name)))) => Ok(Session {
            link: Link {
                conn,
                bad_datagrams: Arc::new(AtomicU64::new(0)),
            },
            control,
            peer: PeerInfo {
                fingerprint: peer_fp,
                name: peer_name,
                version,
            },
        }),
        Ok(Err(e)) => {
            let code = match e {
                NetError::VersionMismatch => close::VERSION,
                _ => close::PROTOCOL,
            };
            conn.close(code.into(), b"handshake failed");
            Err(match e {
                NetError::Connection(c) | NetError::Read(quinn::ReadError::ConnectionLost(c)) => {
                    NetError::from_closed(c)
                }
                other => other,
            })
        }
        Err(_) => {
            conn.close(close::PROTOCOL.into(), b"handshake timeout");
            Err(NetError::Timeout)
        }
    }
}

/// Extract the peer's key fingerprint and enforce the trust policy.
fn authorize(
    conn: &quinn::Connection,
    mode: Mode,
    reg: &Registry,
) -> Result<Fingerprint, NetError> {
    let fp = peer_fingerprint(conn)?;
    let verdict = match (mode, reg.trust(fp)) {
        (Mode::Normal, Trust::Paired) | (Mode::Pairing, _) => Ok(fp),
        (Mode::Normal, Trust::Unknown) => Err(NetError::Untrusted(fp)),
        (Mode::Normal, Trust::Revoked) => Err(NetError::Revoked(fp)),
    };
    if let Err(ref e) = verdict {
        tracing::warn!(peer = %fp, remote = %conn.remote_address(), "refusing connection: {e}");
        conn.close(close::UNTRUSTED.into(), b"not paired");
    }
    verdict
}

fn peer_fingerprint(conn: &quinn::Connection) -> Result<Fingerprint, NetError> {
    let certs = conn
        .peer_identity()
        .and_then(|i| i.downcast::<Vec<CertificateDer<'static>>>().ok())
        .ok_or_else(|| NetError::Protocol("peer presented no certificate".into()))?;
    let leaf = certs
        .first()
        .ok_or_else(|| NetError::Protocol("empty certificate chain".into()))?;
    Fingerprint::of_cert(leaf).map_err(|e| NetError::Protocol(e.to_string()))
}

fn hello(device_name: &str) -> ControlMessage {
    ControlMessage::Hello(Hello {
        versions: VersionRange::LOCAL,
        device_name: device_name.to_owned(),
    })
}

fn expect_hello(msg: Option<ControlMessage>) -> Result<Hello, NetError> {
    match msg {
        Some(ControlMessage::Hello(h)) => {
            h.validate().map_err(|e| NetError::Protocol(e.into()))?;
            Ok(h)
        }
        Some(other) => Err(NetError::Protocol(format!("expected Hello, got {other:?}"))),
        None => Err(NetError::Protocol("control stream closed".into())),
    }
}

async fn handshake_initiator(
    c: &mut Control,
    name: &str,
) -> Result<(ProtocolVersion, String), NetError> {
    c.send(&hello(name)).await?;
    let peer = expect_hello(c.recv().await?)?;
    let Ok(v) = VersionRange::LOCAL.negotiate(&peer.versions) else {
        c.send(&ControlMessage::Goodbye).await?;
        return Err(NetError::VersionMismatch);
    };
    c.send(&ControlMessage::VersionSelected(v)).await?;
    Ok((v, peer.device_name))
}

async fn handshake_responder(
    c: &mut Control,
    name: &str,
) -> Result<(ProtocolVersion, String), NetError> {
    let peer = expect_hello(c.recv().await?)?;
    c.send(&hello(name)).await?;
    let ours = VersionRange::LOCAL.negotiate(&peer.versions);
    match c.recv().await? {
        Some(ControlMessage::VersionSelected(v)) if ours.as_ref() == Ok(&v) => {
            Ok((v, peer.device_name))
        }
        Some(ControlMessage::Goodbye) if ours.is_err() => Err(NetError::VersionMismatch),
        other => Err(NetError::Protocol(format!(
            "bad version selection {other:?} (ours {ours:?})"
        ))),
    }
}

/// Length-prefixed frame reader over a QUIC receive stream.
#[derive(Debug)]
struct FrameReader {
    recv: quinn::RecvStream,
    buf: Vec<u8>,
    limit: FrameLimit,
}

impl FrameReader {
    fn new(recv: quinn::RecvStream, limit: FrameLimit) -> Self {
        Self {
            recv,
            buf: Vec::with_capacity(256),
            limit,
        }
    }

    /// Next frame, or `None` on a clean end of stream between frames.
    async fn next<T: DeserializeOwned>(&mut self) -> Result<Option<T>, NetError> {
        loop {
            if let Some((msg, used)) = decode_frame::<T>(&self.buf, self.limit)? {
                self.buf.drain(..used);
                return Ok(Some(msg));
            }
            // The size check above already ran on any complete prefix, so the
            // buffer never exceeds limit + prefix + one chunk.
            let mut chunk = [0u8; 2048];
            match self.recv.read(&mut chunk).await? {
                Some(n) => self.buf.extend_from_slice(&chunk[..n]),
                None if self.buf.is_empty() => return Ok(None),
                None => return Err(NetError::Protocol("stream ended mid-frame".into())),
            }
        }
    }
}

/// The control stream.
#[derive(Debug)]
pub struct Control {
    send: quinn::SendStream,
    reader: FrameReader,
    out: Vec<u8>,
}

impl Control {
    fn new(send: quinn::SendStream, recv: quinn::RecvStream) -> Self {
        Self {
            send,
            reader: FrameReader::new(recv, FrameLimit::CONTROL),
            out: Vec::with_capacity(128),
        }
    }

    pub async fn send(&mut self, msg: &ControlMessage) -> Result<(), NetError> {
        write_frame(&mut self.send, &mut self.out, msg, FrameLimit::CONTROL).await
    }

    /// Next control message; `None` when the peer finished the stream.
    pub async fn recv(&mut self) -> Result<Option<ControlMessage>, NetError> {
        self.reader.next().await
    }

    /// Split into independently owned halves (for a writer and a reader task).
    pub fn split(self) -> (ControlSender, ControlReceiver) {
        (
            ControlSender {
                send: self.send,
                out: self.out,
            },
            ControlReceiver {
                reader: self.reader,
            },
        )
    }
}

/// Write half of the control stream.
#[derive(Debug)]
pub struct ControlSender {
    send: quinn::SendStream,
    out: Vec<u8>,
}

impl ControlSender {
    pub async fn send(&mut self, msg: &ControlMessage) -> Result<(), NetError> {
        write_frame(&mut self.send, &mut self.out, msg, FrameLimit::CONTROL).await
    }
}

/// Read half of the control stream.
#[derive(Debug)]
pub struct ControlReceiver {
    reader: FrameReader,
}

impl ControlReceiver {
    pub async fn recv(&mut self) -> Result<Option<ControlMessage>, NetError> {
        self.reader.next().await
    }
}

async fn write_frame<T: Serialize>(
    send: &mut quinn::SendStream,
    out: &mut Vec<u8>,
    msg: &T,
    limit: FrameLimit,
) -> Result<(), NetError> {
    out.clear();
    encode_frame(msg, limit, out).map_err(|e| NetError::Protocol(e.to_string()))?;
    send.write_all(out).await?;
    Ok(())
}

/// What we know about the peer after the handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    pub fingerprint: Fingerprint,
    /// Self-declared and validated, but not authenticated: display only.
    pub name: String,
    pub version: ProtocolVersion,
}

/// An authenticated, version-negotiated connection to a peer.
#[derive(Debug)]
pub struct Session {
    link: Link,
    pub control: Control,
    pub peer: PeerInfo,
}

impl Session {
    pub fn link(&self) -> &Link {
        &self.link
    }

    pub fn connection(&self) -> &quinn::Connection {
        &self.link.conn
    }

    pub fn remote_address(&self) -> SocketAddr {
        self.link.remote_address()
    }

    pub fn rtt(&self) -> Duration {
        self.link.rtt()
    }

    pub async fn open_input(&self) -> Result<InputSender, NetError> {
        self.link.open_input().await
    }

    pub async fn accept_input(&self) -> Result<InputReceiver, NetError> {
        self.link.accept_input().await
    }

    pub async fn accept_stream(&self) -> Result<IncomingStream, NetError> {
        self.link.accept_stream().await
    }

    pub async fn send_clipboard_text(&self, text: &str) -> Result<(), NetError> {
        self.link.send_clipboard_text(text).await
    }

    pub async fn send_file(&self, path: &std::path::Path, name: &str) -> Result<u64, NetError> {
        self.link.send_file(path, name).await
    }

    pub async fn send_file_progress(
        &self,
        path: &std::path::Path,
        name: &str,
        progress: &AtomicU64,
        cancel: &AtomicBool,
    ) -> Result<u64, NetError> {
        self.link
            .send_file_progress(path, name, progress, cancel)
            .await
    }

    pub async fn accept_file(&self) -> Result<crate::files::FileReceiver, NetError> {
        self.link.accept_file().await
    }

    pub fn send_motion(&self, m: &MotionDatagram) -> Result<(), NetError> {
        self.link.send_motion(m)
    }

    pub async fn recv_motion(&self) -> Result<MotionDatagram, NetError> {
        self.link.recv_motion().await
    }

    pub fn bad_datagrams(&self) -> u64 {
        self.link.bad_datagrams()
    }

    /// Orderly close: Goodbye on the control stream, then a QUIC close.
    ///
    /// A QUIC close discards unsent stream data, so wait (briefly) for the
    /// peer to acknowledge the Goodbye before closing.
    pub async fn close(mut self) {
        let _ = self.control.send(&ControlMessage::Goodbye).await;
        if self.control.send.finish().is_ok() {
            let _ =
                tokio::time::timeout(Duration::from_millis(500), self.control.send.stopped()).await;
        }
        self.link.close_with(close::NORMAL, b"bye");
    }

    pub fn close_with(&self, code: u32, reason: &[u8]) {
        self.link.close_with(code, reason);
    }

    pub async fn closed(&self) -> quinn::ConnectionError {
        self.link.closed().await
    }

    /// TLS exporter (RFC 8446 §7.5), used for the pairing SAS.
    pub fn export_keying_material(
        &self,
        out: &mut [u8],
        label: &[u8],
        context: &[u8],
    ) -> Result<(), NetError> {
        self.link
            .conn
            .export_keying_material(out, label, context)
            .map_err(|_| NetError::Protocol("keying material export failed".into()))
    }

    /// Take the session apart so separate tasks can own each piece.
    pub fn split(self) -> (Link, PeerInfo, ControlSender, ControlReceiver) {
        let (tx, rx) = self.control.split();
        (self.link, self.peer, tx, rx)
    }
}

/// Cheap, cloneable handle to the connection: input stream setup, motion
/// datagrams and lifecycle.
#[derive(Debug, Clone)]
pub struct Link {
    conn: quinn::Connection,
    bad_datagrams: Arc<AtomicU64>,
}

impl Link {
    pub fn remote_address(&self) -> SocketAddr {
        self.conn.remote_address()
    }

    pub fn rtt(&self) -> Duration {
        self.conn.rtt()
    }

    /// Unique for the lifetime of the endpoint; tells a replaced connection
    /// from its successor.
    pub fn stable_id(&self) -> usize {
        self.conn.stable_id()
    }

    pub fn is_closed(&self) -> bool {
        self.conn.close_reason().is_some()
    }

    /// Controller side: open the input stream.
    pub async fn open_input(&self) -> Result<InputSender, NetError> {
        let mut send = self.conn.open_uni().await?;
        send.write_all(&[StreamKind::Input as u8]).await?;
        // Input is latency-critical: schedule it ahead of any bulk stream.
        let _ = send.set_priority(i32::MAX);
        Ok(InputSender {
            send,
            out: Vec::with_capacity(64),
        })
    }

    /// Send one clipboard text item on its own low-priority stream, so a
    /// large copy never delays input.
    pub async fn send_clipboard_text(&self, text: &str) -> Result<(), NetError> {
        if text.len() > MAX_CLIPBOARD {
            return Err(NetError::Protocol("clipboard text too large".into()));
        }
        let mut send = self.conn.open_uni().await?;
        // Below input, above file transfers.
        let _ = send.set_priority(i32::MIN + 1);
        send.write_all(&[StreamKind::Clipboard as u8, clipboard_format::TEXT])
            .await?;
        send.write_all(text.as_bytes()).await?;
        send.finish()
            .map_err(|e| NetError::Protocol(e.to_string()))?;
        Ok(())
    }

    /// Send the file at `path` as `name` on its own lowest-priority stream.
    /// Returns the number of bytes sent once the peer has *stored* them all
    /// (its answer comes after the file is synced and renamed), or an error
    /// if the peer refused, failed, or the link broke.
    pub async fn send_file(&self, path: &std::path::Path, name: &str) -> Result<u64, NetError> {
        self.send_file_progress(path, name, &AtomicU64::new(0), &AtomicBool::new(false))
            .await
    }

    pub async fn send_file_progress(
        &self,
        path: &std::path::Path,
        name: &str,
        progress: &AtomicU64,
        cancel: &AtomicBool,
    ) -> Result<u64, NetError> {
        use tokio::io::AsyncReadExt;
        let mut file = tokio::fs::File::open(path).await?;
        let size = file.metadata().await?.len();
        let header = crate::files::encode_header(name, size)?;
        let (mut send, mut answer) = self.conn.open_bi().await?;
        let _ = send.set_priority(i32::MIN);
        send.write_all(&[StreamKind::File as u8]).await?;
        send.write_all(&header).await?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut sent: u64 = 0;
        while sent < size {
            if cancel.load(Ordering::Relaxed) {
                let _ = send.reset(1u32.into());
                return Err(NetError::Cancelled);
            }
            let n = file.read(&mut buf).await?;
            if n == 0 {
                return Err(NetError::Protocol("file shrank while sending".into()));
            }
            let n = n.min(usize::try_from(size - sent).unwrap_or(usize::MAX));
            if let Err(e) = send.write_all(&buf[..n]).await {
                // The receiver stopped us: its answer says why.
                let why =
                    tokio::time::timeout(Duration::from_secs(2), answer.read_to_end(1024)).await;
                return match why {
                    Ok(Ok(reply)) => crate::files::parse_answer(&reply).and(Err(
                        NetError::Protocol("the transfer was interrupted".into()),
                    )),
                    _ => Err(e.into()),
                };
            }
            sent += n as u64;
            progress.store(sent, Ordering::Relaxed);
        }
        send.finish()
            .map_err(|e| NetError::Protocol(e.to_string()))?;
        let reply = answer
            .read_to_end(1024)
            .await
            .map_err(|e| NetError::Protocol(format!("no answer from the other computer: {e}")))?;
        crate::files::parse_answer(&reply).map(|()| sent)
    }

    /// Wait for the next file the peer sends.
    pub async fn accept_file(&self) -> Result<crate::files::FileReceiver, NetError> {
        let (reply, mut recv) = self.conn.accept_bi().await?;
        let mut kind = [0u8; 1];
        recv.read_exact(&mut kind)
            .await
            .map_err(|_| NetError::Protocol("stream ended before kind byte".into()))?;
        if kind[0] != StreamKind::File as u8 {
            return Err(NetError::Protocol(format!(
                "unknown stream kind {}",
                kind[0]
            )));
        }
        crate::files::FileReceiver::read_header(recv, reply).await
    }

    /// Wait for the next unidirectional stream from the peer.
    pub async fn accept_stream(&self) -> Result<IncomingStream, NetError> {
        let mut recv = self.conn.accept_uni().await?;
        let mut kind = [0u8; 1];
        recv.read_exact(&mut kind).await.map_err(|e| match e {
            quinn::ReadExactError::ReadError(r) => NetError::Read(r),
            quinn::ReadExactError::FinishedEarly(_) => {
                NetError::Protocol("stream ended before kind byte".into())
            }
        })?;
        match kind[0] {
            k if k == StreamKind::Input as u8 => Ok(IncomingStream::Input(InputReceiver {
                reader: FrameReader::new(recv, FrameLimit::INPUT),
            })),
            k if k == StreamKind::Clipboard as u8 => {
                Ok(IncomingStream::Clipboard(ClipboardReceiver { recv }))
            }
            k => Err(NetError::Protocol(format!("unknown stream kind {k}"))),
        }
    }

    /// Receiver side: wait for the peer's input stream.
    pub async fn accept_input(&self) -> Result<InputReceiver, NetError> {
        let mut recv = self.conn.accept_uni().await?;
        let mut kind = [0u8; 1];
        recv.read_exact(&mut kind).await.map_err(|e| match e {
            quinn::ReadExactError::ReadError(r) => NetError::Read(r),
            quinn::ReadExactError::FinishedEarly(_) => {
                NetError::Protocol("stream ended before kind byte".into())
            }
        })?;
        if kind[0] != StreamKind::Input as u8 {
            return Err(NetError::Protocol(format!(
                "unknown stream kind {}",
                kind[0]
            )));
        }
        Ok(InputReceiver {
            reader: FrameReader::new(recv, FrameLimit::INPUT),
        })
    }

    /// Send one motion datagram. Never blocks; if the send buffer is full
    /// the oldest queued datagram is dropped by quinn, which is what we want.
    pub fn send_motion(&self, m: &MotionDatagram) -> Result<(), NetError> {
        let mut buf = [0u8; FrameLimit::MOTION.0];
        let bytes = encode_datagram(m, FrameLimit::MOTION, &mut buf)
            .map_err(|e| NetError::Protocol(e.to_string()))?;
        self.conn
            .send_datagram(bytes::Bytes::copy_from_slice(bytes))?;
        Ok(())
    }

    /// Next well-formed motion datagram. Malformed ones are counted
    /// ([`Link::bad_datagrams`]) and skipped.
    pub async fn recv_motion(&self) -> Result<MotionDatagram, NetError> {
        loop {
            let d = self.conn.read_datagram().await?;
            match decode_datagram::<MotionDatagram>(&d, FrameLimit::MOTION) {
                Ok(m) => return Ok(m),
                Err(_) => {
                    self.bad_datagrams.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    pub fn bad_datagrams(&self) -> u64 {
        self.bad_datagrams.load(Ordering::Relaxed)
    }

    pub fn close_with(&self, code: u32, reason: &[u8]) {
        self.conn.close(code.into(), reason);
    }

    pub async fn closed(&self) -> quinn::ConnectionError {
        self.conn.closed().await
    }
}

/// Controller → receiver input stream.
#[derive(Debug)]
pub struct InputSender {
    send: quinn::SendStream,
    out: Vec<u8>,
}

impl InputSender {
    pub async fn send(&mut self, frame: &InputFrame) -> Result<(), NetError> {
        write_frame(&mut self.send, &mut self.out, frame, FrameLimit::INPUT).await
    }
}

/// Receiver side of the input stream. Frames are decoded and semantically
/// validated; any violation is a protocol error (the caller closes).
#[derive(Debug)]
pub struct InputReceiver {
    reader: FrameReader,
}

impl InputReceiver {
    pub async fn recv(&mut self) -> Result<Option<InputFrame>, NetError> {
        let Some(frame) = self.reader.next::<InputFrame>().await? else {
            return Ok(None);
        };
        frame
            .event
            .validate()
            .map_err(|e| NetError::Protocol(e.into()))?;
        Ok(Some(frame))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_rtt_disabled_and_tls13_only() {
        let id = Identity::generate().unwrap();
        let s = server_crypto(&id).unwrap();
        assert_eq!(s.max_early_data_size, 0);
        let c = client_crypto(&id, Mode::Normal).unwrap();
        assert!(!c.enable_early_data);
        assert_eq!(c.alpn_protocols, vec![ALPN_SESSION.to_vec()]);
    }
}
