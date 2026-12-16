//! Connection manager: keeps a live session to every paired device it can
//! reach and plumbs each session into the input engine.
//!
//! * **Accept**: any paired, non-revoked device may connect.
//! * **Dial**: every [`SCAN_INTERVAL`], each paired device with a known
//!   address that is not connected is dialled, with exponential backoff
//!   (1 s → 30 s) per device. Both sides dial, so a link comes back as soon
//!   as either machine can reach the other; the engine drops the duplicate.
//! * **Addresses** are learnt from every session. A session we dialled
//!   proves the full `ip:port`. An inbound one proves only the IP: `ping`
//!   and `pair` connect from throwaway ports, so the listening port already
//!   on record (default 47800) is kept.
//! * **Discovery**: when mDNS is on, a paired device announced on the LAN
//!   is dialled at its announced address, which wins over the stored one
//!   (DHCP may have moved it). The announcement is only a hint: the
//!   handshake still proves the key.
//! * **Layout changes** (`mukiraflow-agent layout`) are picked up from the
//!   registry on the same scan, without a restart.
//!
//! Per session, three reader tasks (control, input stream, motion
//! datagrams) feed the engine, and two writer tasks drain the engine's
//! bounded per-peer queues.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mf_network::{
    Discovery, Endpoint, Fingerprint, IncomingStream, Mode, Registry, Session, Trust,
};
use mf_protocol::{ControlMessage, InputFrame, Side};
use tokio::sync::{mpsc, watch};

use crate::engine::{EngineIn, PeerId, PeerLink};
use crate::net::Ctx;

const SCAN_INTERVAL: Duration = Duration::from_secs(2);
const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// Per-peer outbound queues. Input is never coalesced: a full queue ends the
/// session safely (see the engine), so it is sized well above any burst.
const CONTROL_QUEUE: usize = 64;
const INPUT_QUEUE: usize = 512;

/// Stable small id for a peer, derived from its key.
pub fn peer_id(fp: Fingerprint) -> PeerId {
    u32::from_le_bytes([fp.0[0], fp.0[1], fp.0[2], fp.0[3]])
}

#[derive(Debug, Default)]
struct Book {
    /// Live sessions per device (briefly 2 while a duplicate is resolved).
    connected: HashMap<Fingerprint, usize>,
    /// Live links, so a revoked device can be cut off immediately.
    links: HashMap<Fingerprint, Vec<mf_network::Link>>,
    dialing: HashSet<Fingerprint>,
    /// Next allowed dial time and current backoff, per device.
    backoff: HashMap<Fingerprint, (Instant, Duration)>,
    sides: HashMap<Fingerprint, Option<Side>>,
}

/// Where files from paired devices go, and how large they may be.
#[derive(Debug, Clone)]
pub struct Inbox {
    pub dir: std::path::PathBuf,
    pub max_bytes: u64,
    pub board: Arc<crate::transfers::Board>,
}

impl Inbox {
    /// `None` when receiving is off or no folder can be found.
    pub fn from_config(c: &mf_config::FilesConfig) -> Option<Self> {
        if !c.enabled {
            return None;
        }
        let dir = if c.dir.is_empty() {
            directories::UserDirs::new()
                .and_then(|u| u.download_dir().map(|d| d.join("MukiraFlow")))?
        } else {
            std::path::PathBuf::from(&c.dir)
        };
        Some(Self {
            dir,
            max_bytes: c.max_mb.saturating_mul(1 << 20),
            board: Arc::default(),
        })
    }

    async fn take(&self, f: mf_network::files::FileReceiver, from: &str) {
        let (name, size) = (f.name().to_owned(), f.size());
        if size > self.max_bytes {
            tracing::warn!(%from, %name, size, max = self.max_bytes, "file refused: larger than [files] max_mb");
            f.refuse(&format!(
                "larger than its limit of {} MiB",
                self.max_bytes >> 20
            ))
            .await;
            return;
        }
        tracing::info!(%from, %name, size, "receiving file");
        let (id, done) = self
            .board
            .start(crate::transfers::Direction::In, &name, from, size);
        let stop = self.board.cancel_flag(id);
        match f.save_into_progress(&self.dir, &done, &stop).await {
            Ok(path) => {
                tracing::info!(%from, path = %path.display(), size, "file received");
                self.board.finish(id, Ok(path.display().to_string()));
            }
            Err(e) => {
                tracing::warn!(%from, %name, "file not received: {e}");
                self.board.finish(id, Err(e.to_string()));
            }
        }
    }
}

pub async fn run(
    ctx: Arc<Ctx>,
    ep: Endpoint,
    disc: Option<Arc<Discovery>>,
    inbox: Option<Inbox>,
    desk: Arc<crate::pairdesk::PairDesk>,
    engine: mpsc::Sender<EngineIn>,
    mut shutdown: watch::Receiver<bool>,
) {
    let book = Arc::new(Mutex::new(Book::default()));
    let inbox = inbox.map(Arc::new);
    let mut scan = tokio::time::interval(SCAN_INTERVAL);
    scan.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = shutdown.changed() => break,
            inc = ep.accept() => {
                let Some(inc) = inc else { break };
                let reg = match registry(&ctx) {
                    Ok(r) => r,
                    Err(e) => {
                        tracing::error!("device registry unreadable, refusing connection: {e}");
                        inc.refuse();
                        continue;
                    }
                };
                let (ctx, engine, book, inbox, desk) =
                    (ctx.clone(), engine.clone(), book.clone(), inbox.clone(), desk.clone());
                tokio::spawn(async move {
                    let remote = inc.remote_address();
                    let claimed = std::sync::atomic::AtomicBool::new(false);
                    let open = || {
                        let ok = desk.claim_incoming();
                        claimed.store(ok, std::sync::atomic::Ordering::Relaxed);
                        ok
                    };
                    match Endpoint::complete_any(inc, open, &ctx.device_name, &reg).await {
                        Ok((Mode::Normal, s)) => attach(ctx, s, false, &reg, engine, book, inbox).await,
                        Ok((Mode::Pairing, s)) => desk.run(ctx, s, remote, false).await,
                        Err(e) => {
                            if claimed.load(std::sync::atomic::Ordering::Relaxed) {
                                desk.release();
                            }
                            tracing::warn!(%remote, "incoming connection failed: {e}");
                        }
                    }
                });
            }
            _ = scan.tick() => scan_registry(&ctx, &ep, disc.as_deref(), inbox.as_ref(), &engine, &book),
        }
    }
}

fn registry(ctx: &Ctx) -> Result<Registry, String> {
    Registry::load(&ctx.registry_path()).map_err(|e| e.to_string())
}

/// Dial unconnected devices and forward layout changes.
fn scan_registry(
    ctx: &Arc<Ctx>,
    ep: &Endpoint,
    disc: Option<&Discovery>,
    inbox: Option<&Arc<Inbox>>,
    engine: &mpsc::Sender<EngineIn>,
    book: &Arc<Mutex<Book>>,
) {
    let Ok(reg) = registry(ctx) else { return };
    let now = Instant::now();
    let Ok(mut b) = book.lock() else { return };
    for d in &reg.devices {
        if reg.trust(d.fingerprint) != Trust::Paired {
            // Revoked while connected: end the session now.
            if let Some(links) = b.links.get(&d.fingerprint) {
                for l in links {
                    if !l.is_closed() {
                        tracing::warn!(peer = %d.name, "device revoked; closing its session");
                        l.close_with(1, b"revoked");
                    }
                }
            }
            continue;
        }
        let fp = d.fingerprint;
        if b.connected.get(&fp).copied().unwrap_or(0) > 0 {
            if b.sides.get(&fp) != Some(&d.side) {
                b.sides.insert(fp, d.side);
                let _ = engine.try_send(EngineIn::PeerSide {
                    id: peer_id(fp),
                    side: d.side,
                });
            }
            continue;
        }
        let stored = d.addr.as_deref().and_then(|a| a.parse::<SocketAddr>().ok());
        let Some(addr) = disc.and_then(|x| x.addr_of(fp)).or(stored) else {
            continue;
        };
        if b.dialing.contains(&fp) || b.backoff.get(&fp).is_some_and(|(t, _)| now < *t) {
            continue;
        }
        b.dialing.insert(fp);
        let (ctx, ep, engine, book, reg, inbox) = (
            ctx.clone(),
            ep.clone(),
            engine.clone(),
            book.clone(),
            reg.clone(),
            inbox.cloned(),
        );
        tokio::spawn(async move {
            let result = ep.connect(addr, Mode::Normal, &ctx.device_name, &reg).await;
            {
                let Ok(mut b) = book.lock() else { return };
                b.dialing.remove(&fp);
                let next = match &result {
                    Ok(_) => BACKOFF_MIN,
                    Err(_) => b
                        .backoff
                        .get(&fp)
                        .map_or(BACKOFF_MIN, |(_, d)| (*d * 2).min(BACKOFF_MAX)),
                };
                b.backoff.insert(fp, (Instant::now() + next, next));
            }
            match result {
                Ok(s) if s.peer.fingerprint == fp => {
                    attach(ctx, s, true, &reg, engine, book, inbox).await;
                }
                Ok(s) => {
                    // A different paired device answers at this address.
                    tracing::warn!(%addr, "unexpected device at address; closing");
                    s.close_with(0, b"wrong device");
                }
                Err(e) => tracing::debug!(%addr, "dial failed: {e}"),
            }
        });
    }
}

/// Run one established session until it ends.
async fn attach(
    ctx: Arc<Ctx>,
    session: Session,
    dialed_by_me: bool,
    reg: &Registry,
    engine: mpsc::Sender<EngineIn>,
    book: Arc<Mutex<Book>>,
    inbox: Option<Arc<Inbox>>,
) {
    let fp = session.peer.fingerprint;
    let id = peer_id(fp);
    let side = reg.get(fp).and_then(|d| d.side);
    remember_addr(&ctx, fp, session.remote_address(), dialed_by_me);

    let (link, peer, mut ctl_tx, mut ctl_rx) = session.split();
    let conn_id = link.stable_id();
    tracing::info!(peer = %peer.name, fingerprint = %fp, remote = %link.remote_address(),
        dialed_by_me, "session established");
    if let Ok(mut b) = book.lock() {
        *b.connected.entry(fp).or_insert(0) += 1;
        b.links.entry(fp).or_default().push(link.clone());
        b.sides.insert(fp, side);
        b.backoff.remove(&fp);
    }

    let (control_q, mut control_rx) = mpsc::channel::<ControlMessage>(CONTROL_QUEUE);
    let (input_q, mut input_rx) = mpsc::channel::<InputFrame>(INPUT_QUEUE);
    let mut tasks = tokio::task::JoinSet::new();

    // Writers.
    tasks.spawn(async move {
        while let Some(m) = control_rx.recv().await {
            if ctl_tx.send(&m).await.is_err() {
                break;
            }
        }
    });
    let l = link.clone();
    tasks.spawn(async move {
        let Ok(mut tx) = l.open_input().await else {
            return;
        };
        while let Some(f) = input_rx.recv().await {
            if tx.send(&f).await.is_err() {
                break;
            }
        }
    });
    // Readers.
    let e = engine.clone();
    tasks.spawn(async move {
        loop {
            match ctl_rx.recv().await {
                Ok(Some(msg)) => {
                    if e.send(EngineIn::Control { id, msg }).await.is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(err) => {
                    tracing::debug!("control stream ended: {err}");
                    break;
                }
            }
        }
    });
    // Incoming files, each on its own bidirectional stream.
    let (l, from) = (link.clone(), peer.name.clone());
    tasks.spawn(async move {
        let mut files = tokio::task::JoinSet::new();
        while let Ok(f) = l.accept_file().await {
            match &inbox {
                Some(inbox) => {
                    let (inbox, from) = (inbox.clone(), from.clone());
                    files.spawn(async move { inbox.take(f, &from).await });
                }
                None => {
                    tracing::info!(%from, name = f.name(), "file refused: receiving files is off");
                    files.spawn(f.refuse("receiving files is turned off there"));
                }
            }
        }
        files.abort_all();
    });
    // Incoming unidirectional streams: the input stream, clipboard items.
    let (e, l) = (engine.clone(), link.clone());
    tasks.spawn(async move {
        let mut readers = tokio::task::JoinSet::new();
        while let Ok(stream) = l.accept_stream().await {
            match stream {
                IncomingStream::Input(rx) => {
                    readers.spawn(read_input(rx, id, e.clone(), l.clone()));
                }
                IncomingStream::Clipboard(item) => {
                    let e = e.clone();
                    readers.spawn(async move {
                        match item.text().await {
                            Ok(text) => {
                                let _ = e.send(EngineIn::ClipboardIn { id, text }).await;
                            }
                            Err(err) => tracing::warn!("clipboard item dropped: {err}"),
                        }
                    });
                }
            }
        }
        readers.abort_all();
    });
    let (e, l) = (engine.clone(), link.clone());
    tasks.spawn(async move {
        while let Ok(d) = l.recv_motion().await {
            // Motion is lossy by design: if the engine is backed up, newer
            // positions will follow.
            let _ = e.try_send(EngineIn::Motion {
                id,
                d,
                at: Instant::now(),
            });
        }
    });

    let up = EngineIn::PeerUp {
        id,
        name: peer.name.clone(),
        side,
        fingerprint: fp,
        link: PeerLink {
            link: link.clone(),
            control: control_q,
            input: input_q,
            dialed_by_me,
        },
    };
    if engine.send(up).await.is_ok() {
        let reason = link.closed().await;
        tracing::info!(peer = %peer.name, "session ended: {reason}");
        let _ = engine.send(EngineIn::PeerDown { id, conn_id }).await;
    }
    tasks.abort_all();
    if let Ok(mut b) = book.lock() {
        if let Some(n) = b.connected.get_mut(&fp) {
            *n = n.saturating_sub(1);
        }
        if let Some(v) = b.links.get_mut(&fp) {
            v.retain(|l| l.stable_id() != conn_id);
        }
    }
}

async fn read_input(
    mut rx: mf_network::InputReceiver,
    id: PeerId,
    e: mpsc::Sender<EngineIn>,
    l: mf_network::Link,
) {
    loop {
        match rx.recv().await {
            Ok(Some(frame)) => {
                let at = Instant::now();
                if e.send(EngineIn::Input { id, frame, at }).await.is_err() {
                    break;
                }
            }
            Ok(None) => break,
            Err(err) => {
                // Malformed input is a protocol violation: end the session.
                tracing::warn!("input stream error: {err}");
                l.close_with(mf_network::transport::close::PROTOCOL, b"bad input");
                break;
            }
        }
    }
}

fn remember_addr(ctx: &Ctx, fp: Fingerprint, addr: SocketAddr, dialed_by_me: bool) {
    let path = ctx.registry_path();
    let Ok(mut reg) = Registry::load(&path) else {
        return;
    };
    let addr = if dialed_by_me {
        addr
    } else {
        let known_port = reg
            .get(fp)
            .and_then(|d| d.addr.as_deref())
            .and_then(|a| a.parse::<SocketAddr>().ok())
            .map_or(mf_network::transport::DEFAULT_PORT, |a| a.port());
        SocketAddr::new(addr.ip(), known_port)
    };
    if reg.set_addr(fp, &addr.to_string())
        && let Err(e) = reg.save(&path)
    {
        tracing::warn!("could not save peer address: {e}");
    }
}
