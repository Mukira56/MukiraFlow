//! The input engine: one task that owns every piece of input state.
//!
//! It drives the controller-side [`Ownership`] machine (where *our* physical
//! input goes) and the receiver-side [`ControlledSide`] (input a peer sends
//! us), turns captured relative motion into absolute positions on the
//! peer's screen, and performs the resulting side effects: sending messages,
//! releasing capture and injecting input.
//!
//! Everything arrives through one bounded channel, so the state machines are
//! never touched concurrently and need no locks. Per event the work is a few
//! hundred nanoseconds plus one syscall (datagram send or injection).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use mf_diagnostics::{HistogramSnapshot, LatencyHistogram};
use mf_input_core::Timings;
use mf_input_core::controlled::{Apply, ControlledSide};
use mf_input_core::layout::{self, RemoteCursor, Step};
use mf_input_core::ownership::{Action, Actions, Ownership, Route, State};
use mf_network::{Fingerprint, Link};
use mf_platform::input::{CaptureEvent, Injector};
use mf_protocol::{
    ControlMessage, Epoch, InputEvent, InputFrame, MotionDatagram, Point, Rect, RejectReason, Seq,
    Side,
};
use tokio::sync::{mpsc, oneshot};

use crate::capture::CaptureCtl;

pub type PeerId = u32;

/// Outbound channels of one live connection.
#[derive(Debug)]
pub struct PeerLink {
    pub link: Link,
    pub control: mpsc::Sender<ControlMessage>,
    pub input: mpsc::Sender<InputFrame>,
    pub dialed_by_me: bool,
}

#[derive(Debug)]
pub enum EngineIn {
    Capture(CaptureEvent, Instant),
    CaptureReady(CaptureCtl),
    PeerUp {
        id: PeerId,
        name: String,
        side: Option<Side>,
        fingerprint: Fingerprint,
        link: PeerLink,
    },
    PeerDown {
        id: PeerId,
        conn_id: usize,
    },
    Control {
        id: PeerId,
        msg: ControlMessage,
    },
    Input {
        id: PeerId,
        frame: InputFrame,
        at: Instant,
    },
    Motion {
        id: PeerId,
        d: MotionDatagram,
        at: Instant,
    },
    /// A paired device's screen was placed or moved (`layout` command).
    PeerSide {
        id: PeerId,
        side: Option<Side>,
    },
    /// Snapshot for the local control interface.
    Status(tokio::sync::oneshot::Sender<EngineStatus>),
    Stats(tokio::sync::oneshot::Sender<EngineStats>),
    /// Release everything and take local control back (UI button).
    Emergency,
    /// The link to a connected peer, by name (case-insensitive) or
    /// fingerprint prefix.
    FindPeer {
        who: String,
        reply: tokio::sync::oneshot::Sender<Result<(String, Link), String>>,
    },
    /// A clipboard item from a peer.
    ClipboardIn {
        id: PeerId,
        text: String,
    },
}

/// What the engine is doing right now, for the UI and `status`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct EngineStatus {
    pub capture: &'static str,
    pub injection: bool,
    pub desktop: Rect,
    /// `idle`, `local`, `switching`, `controlling`, `controlled`,
    /// `recovering`.
    pub mode: &'static str,
    /// The device being controlled, or controlling us.
    pub with: Option<String>,
    pub peers: Vec<PeerStatus>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct EngineStats {
    pub send: HistogramSnapshot,
    pub inject: HistogramSnapshot,
    pub rtt: HistogramSnapshot,
    pub motion_sent: u64,
    pub input_sent: u64,
    pub motion_received: u64,
    pub motion_stale: u64,
    pub input_received: u64,
    pub seq_span: u64,
    pub seq_received: u64,
}

#[derive(Debug, Default)]
struct SeqSpan {
    current: Option<(PeerId, Epoch, u32, u32, u64)>,
    span: u64,
    got: u64,
}

impl SeqSpan {
    fn see(&mut self, peer: PeerId, epoch: Epoch, seq: u32) {
        match &mut self.current {
            Some((p, e, first, last, n)) if *p == peer && *e == epoch => {
                *first = (*first).min(seq);
                *last = (*last).max(seq);
                *n += 1;
            }
            _ => {
                self.close();
                self.current = Some((peer, epoch, seq, seq, 1));
            }
        }
    }

    fn close(&mut self) {
        if let Some((_, _, first, last, n)) = self.current.take() {
            self.span += u64::from(last - first) + 1;
            self.got += n;
        }
    }

    fn totals(&self) -> (u64, u64) {
        let (span, got) = self
            .current
            .map_or((0, 0), |(_, _, f, l, n)| (u64::from(l - f) + 1, n));
        (self.span + span, self.got + got)
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PeerStatus {
    pub fingerprint: String,
    pub name: String,
    pub side: Option<Side>,
    pub screen: Option<Rect>,
    pub rtt_ms: Option<f64>,
}

struct Peer {
    link: PeerLink,
    fingerprint: Fingerprint,
    name: String,
    side: Option<Side>,
    screen: Option<Rect>,
    rtt: Option<Duration>,
}

/// Critical events typed while the grant is in flight are kept (in order)
/// and sent once the peer accepts.
const MAX_PENDING: usize = 64;
/// After a refused or timed-out grant, or after the pointer comes back, ignore
/// that edge briefly so a pointer resting against it neither hammers the peer
/// nor bounces straight back across.
const EDGE_COOLDOWN: Duration = Duration::from_millis(750);

pub struct Engine {
    me: Fingerprint,
    /// Clipboard sharing at handoff (`[clipboard] enabled`).
    clip: Option<crate::clipboard::ClipSync>,
    rtt_hist: LatencyHistogram,
    send_hist: LatencyHistogram,
    inject_hist: LatencyHistogram,
    capture_at: Option<Instant>,
    counts: [u64; 5],
    seqs: SeqSpan,
    timings: Timings,
    ownership: Ownership<PeerId>,
    controlled: ControlledSide<PeerId>,
    peers: HashMap<PeerId, Peer>,
    capture: CaptureCtl,
    injector: Option<Box<dyn Injector>>,
    cursor: Option<RemoteCursor>,
    /// Where the pointer left this screen (for giving it back on refusal).
    exit: Option<(Side, Point)>,
    seq: u32,
    pending: Vec<InputEvent>,
    next_heartbeat: Option<Instant>,
    cooldown: Option<(Side, Instant)>,
    sides_applied: Option<Vec<Side>>,
    epoch_clock: Instant,
}

impl Engine {
    pub fn new(
        me: Fingerprint,
        timings: Timings,
        capture: CaptureCtl,
        injector: Option<Box<dyn Injector>>,
        clip: Option<crate::clipboard::ClipSync>,
    ) -> Self {
        Self {
            me,
            clip,
            rtt_hist: LatencyHistogram::new(),
            send_hist: LatencyHistogram::new(),
            inject_hist: LatencyHistogram::new(),
            capture_at: None,
            counts: [0; 5],
            seqs: SeqSpan::default(),
            timings,
            ownership: Ownership::new(timings),
            controlled: ControlledSide::new(timings),
            peers: HashMap::new(),
            capture,
            injector,
            cursor: None,
            exit: None,
            seq: 0,
            pending: Vec::with_capacity(MAX_PENDING),
            next_heartbeat: None,
            cooldown: None,
            sides_applied: None,
            epoch_clock: Instant::now(),
        }
    }

    pub async fn run(mut self, mut rx: mpsc::Receiver<EngineIn>, shutdown: oneshot::Receiver<()>) {
        tokio::pin!(shutdown);
        tracing::info!(
            capture = self.capture.kind(),
            injection = self.injector.is_some(),
            desktop = ?self.capture.desktop(),
            "input engine started"
        );
        self.update_sides();
        loop {
            let deadline = self.next_deadline();
            tokio::select! {
                ev = rx.recv() => match ev {
                    Some(ev) => self.handle(ev),
                    None => break,
                },
                () = sleep_until(deadline) => self.on_tick(),
                _ = &mut shutdown => break,
            }
        }
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let acts = self.ownership.on_emergency();
        self.perform(acts);
        if let Some((peer, _)) = self.controlled.controller()
            && let Some(r) = self.controlled.on_peer_lost(peer)
        {
            self.inject_all(r);
        }
        for p in self.peers.values() {
            let _ = p.link.control.try_send(ControlMessage::Goodbye);
        }
        let h = self.rtt_hist.snapshot();
        if h.count > 0 {
            tracing::info!(
                samples = h.count,
                p50_us = h.p50_us,
                p99_us = h.p99_us,
                max_us = h.max_us,
                "control round-trip times this run"
            );
        }
        tracing::info!("input engine stopped; all injected input released");
    }

    fn next_deadline(&self) -> Option<Instant> {
        [
            self.ownership.next_deadline(),
            self.controlled.next_deadline(),
            self.next_heartbeat,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn handle(&mut self, ev: EngineIn) {
        match ev {
            EngineIn::Capture(c, at) => {
                self.capture_at = Some(at);
                self.on_capture(c);
                self.capture_at = None;
            }
            EngineIn::CaptureReady(c) => self.on_capture_ready(c),
            EngineIn::PeerUp {
                id,
                name,
                side,
                fingerprint,
                link,
            } => self.on_peer_up(id, name, side, fingerprint, link),
            EngineIn::PeerDown { id, conn_id } => self.on_peer_down(id, conn_id),
            EngineIn::Control { id, msg } => self.on_control(id, msg),
            EngineIn::Input { id, frame, at } => self.on_input(id, frame, at),
            EngineIn::Motion { id, d, at } => self.on_motion(id, d, at),
            EngineIn::PeerSide { id, side } => {
                if let Some(p) = self.peers.get_mut(&id) {
                    p.side = side;
                }
                self.update_sides();
            }
            EngineIn::Status(reply) => {
                let _ = reply.send(self.status());
            }
            EngineIn::Stats(reply) => {
                let (seq_span, seq_received) = self.seqs.totals();
                let [
                    motion_sent,
                    input_sent,
                    motion_received,
                    motion_stale,
                    input_received,
                ] = self.counts;
                let _ = reply.send(EngineStats {
                    send: self.send_hist.snapshot(),
                    inject: self.inject_hist.snapshot(),
                    rtt: self.rtt_hist.snapshot(),
                    motion_sent,
                    input_sent,
                    motion_received,
                    motion_stale,
                    input_received,
                    seq_span,
                    seq_received,
                });
            }
            EngineIn::Emergency => self.emergency("requested from the app"),
            EngineIn::FindPeer { who, reply } => {
                let _ = reply.send(self.find_peer(&who));
            }
            EngineIn::ClipboardIn { id, text } => {
                if let (Some(c), Some(p)) = (&self.clip, self.peers.get(&id)) {
                    c.received(text, p.name.clone());
                }
            }
        }
    }

    fn find_peer(&self, who: &str) -> Result<(String, Link), String> {
        let want = who.to_lowercase().replace('-', "");
        let hits: Vec<&Peer> = self
            .peers
            .values()
            .filter(|p| {
                p.name.to_lowercase() == who.to_lowercase()
                    || (!want.is_empty() && p.fingerprint.to_hex().starts_with(&want))
            })
            .collect();
        match hits.as_slice() {
            [p] => Ok((p.name.clone(), p.link.link.clone())),
            [] => Err(format!("{who} is not connected")),
            _ => Err(format!("{who} matches more than one connected device")),
        }
    }

    fn push_clipboard(&self, id: PeerId) {
        if let (Some(c), Some(p)) = (&self.clip, self.peers.get(&id)) {
            c.push(p.link.link.clone(), p.name.clone());
        }
    }

    fn status(&self) -> EngineStatus {
        let name = |id: &PeerId| self.peers.get(id).map(|p| p.name.clone());
        let (mode, with) = match self.ownership.state() {
            State::Disconnected => ("idle", None),
            State::LocalControl => ("local", None),
            State::TransitionPending { target, .. } => ("switching", name(&target)),
            State::RemoteControl { target, .. } => ("controlling", name(&target)),
            State::Recovering { peer, .. } => ("recovering", name(&peer)),
        };
        let (mode, with) = match self.controlled.controller() {
            Some((peer, _)) if matches!(mode, "idle" | "local") => ("controlled", name(&peer)),
            _ => (mode, with),
        };
        let mut peers: Vec<PeerStatus> = self
            .peers
            .values()
            .map(|p| PeerStatus {
                fingerprint: p.fingerprint.to_hex(),
                name: p.name.clone(),
                side: p.side,
                screen: p.screen,
                rtt_ms: p.rtt.map(|d| d.as_secs_f64() * 1e3),
            })
            .collect();
        peers.sort_by(|a, b| a.name.cmp(&b.name));
        EngineStatus {
            capture: self.capture.kind(),
            injection: self.injector.is_some(),
            desktop: self.capture.desktop(),
            mode,
            with,
            peers,
        }
    }

    // ------------------------------------------------------------ peers

    fn on_peer_up(
        &mut self,
        id: PeerId,
        name: String,
        side: Option<Side>,
        fingerprint: Fingerprint,
        link: PeerLink,
    ) {
        if let Some(old) = self.peers.get_mut(&id) {
            // Both sides may dial at once. Keep, on both machines, the
            // connection dialed by the device with the smaller fingerprint.
            let prefer_new = (self.me < fingerprint) == link.dialed_by_me;
            if !old.link.link.is_closed() && !prefer_new {
                link.link.close_with(0, b"duplicate");
                return;
            }
            old.link.link.close_with(0, b"replaced");
            old.link = link;
            old.screen = None;
            tracing::info!(peer = %name, "connection replaced");
        } else {
            tracing::info!(peer = %name, side = side.map_or("unplaced", Side::as_str), "peer connected");
            self.peers.insert(
                id,
                Peer {
                    link,
                    fingerprint,
                    name,
                    side,
                    screen: None,
                    rtt: None,
                },
            );
        }
        // The controller needs our screen to map positions onto it.
        let desktop = self.capture.desktop();
        self.send_control(id, ControlMessage::Screen(desktop));
        let acts = self.ownership.on_peer_connected(id);
        self.perform(acts);
        self.update_sides();
    }

    fn on_peer_down(&mut self, id: PeerId, conn_id: usize) {
        let Some(p) = self.peers.get(&id) else { return };
        if p.link.link.stable_id() != conn_id {
            return; // an old, replaced connection
        }
        tracing::warn!(peer = %p.name, "peer disconnected");
        self.peers.remove(&id);
        let now = Instant::now();
        let acts = self.ownership.on_peer_lost(id, now);
        self.perform(acts);
        if let Some(r) = self.controlled.on_peer_lost(id) {
            tracing::warn!("controller lost: released all injected keys and buttons");
            self.inject_all(r);
        }
        self.update_sides();
    }

    /// Arm edge capture on the sides that have a connected peer with a
    /// known screen, unless a peer is controlling us.
    fn update_sides(&mut self) {
        let sides: Vec<Side> = if self.controlled.controller().is_some() {
            Vec::new()
        } else {
            let mut s: Vec<Side> = self
                .peers
                .values()
                .filter(|p| p.screen.is_some())
                .filter_map(|p| p.side)
                .collect();
            s.sort_by_key(|s| s.as_str());
            s.dedup();
            s
        };
        if self.sides_applied.as_ref() != Some(&sides) {
            tracing::debug!(?sides, "edge capture sides");
            self.capture.set_sides(&sides);
            self.sides_applied = Some(sides);
        }
    }

    fn peer_on(&self, side: Side) -> Option<(PeerId, Rect)> {
        self.peers
            .iter()
            .filter(|(_, p)| p.side == Some(side))
            .find_map(|(id, p)| p.screen.map(|s| (*id, s)))
    }

    // ---------------------------------------------------------- capture

    fn on_capture_ready(&mut self, c: CaptureCtl) {
        let desktop = c.desktop();
        let moved = desktop != self.capture.desktop();
        self.capture = c;
        tracing::info!(
            capture = self.capture.kind(),
            ?desktop,
            "capture backend ready"
        );
        if moved {
            let ids: Vec<PeerId> = self.peers.keys().copied().collect();
            for id in ids {
                self.send_control(id, ControlMessage::Screen(desktop));
            }
        }
        self.sides_applied = None;
        self.update_sides();
    }

    fn on_capture(&mut self, ev: CaptureEvent) {
        match ev {
            CaptureEvent::Entered { side, at } => self.on_entered(side, at),
            CaptureEvent::Motion { dx, dy } => self.on_local_motion(dx, dy),
            CaptureEvent::Button { button, pressed } => {
                let at = self.cursor.map(|c| c.position()).unwrap_or_default();
                self.forward(InputEvent::Button {
                    button,
                    pressed,
                    at,
                });
            }
            CaptureEvent::Wheel { dx, dy } => {
                // Clamp to the protocol's accepted range.
                let lim = 120 * 64;
                self.forward(InputEvent::Wheel {
                    dx: dx.clamp(-lim, lim),
                    dy: dy.clamp(-lim, lim),
                });
            }
            CaptureEvent::Key { usage, pressed } => {
                self.forward(InputEvent::Key { usage, pressed });
            }
            CaptureEvent::Emergency => self.emergency("hotkey Ctrl+Alt+F12"),
            CaptureEvent::Overflow => {
                self.emergency("captured input arrived faster than it could be handled")
            }
            CaptureEvent::Lost => {
                if !matches!(self.ownership.route(), Route::Local)
                    || matches!(self.ownership.state(), State::TransitionPending { .. })
                {
                    tracing::warn!("capture ended by the system; returning control");
                    let acts = self.ownership.on_emergency();
                    // Capture is already gone; skip the StopCapture release.
                    for a in acts.iter() {
                        if !matches!(a, Action::StopCapture) {
                            self.perform_one(a);
                        }
                    }
                    self.cursor = None;
                }
            }
        }
    }

    fn on_entered(&mut self, side: Side, at: Point) {
        let now = Instant::now();
        let local = self.capture.desktop();
        let cooling = matches!(self.cooldown, Some((s, until)) if s == side && now < until);
        let target = if cooling { None } else { self.peer_on(side) };
        let Some((peer, screen)) = target else {
            self.capture.release(inside(local, side, at));
            return;
        };
        let acts = self.ownership.on_edge_crossed(peer, now);
        let Some(Action::SendGrant { epoch, .. }) = acts.iter().next() else {
            self.capture.release(inside(local, side, at));
            return;
        };
        let entry = layout::entry_point(local, side, at, screen);
        self.cursor = Some(RemoteCursor::new(entry, screen, side));
        self.exit = Some((side, at));
        self.pending.clear();
        self.seq = 0;
        tracing::debug!(epoch = epoch.0, ?entry, "granting control");
        self.send_control(peer, ControlMessage::Grant { epoch, entry });
    }

    fn on_local_motion(&mut self, dx: f64, dy: f64) {
        let Some(cursor) = self.cursor.as_mut() else {
            return;
        };
        let step = cursor.apply(dx, dy);
        match (self.ownership.route(), step) {
            (Route::Remote { peer, epoch }, Step::Moved(pos)) => {
                self.seq = self.seq.wrapping_add(1);
                let d = MotionDatagram {
                    epoch,
                    seq: Seq(self.seq),
                    pos,
                };
                self.send_motion(peer, &d);
            }
            (Route::Remote { peer, .. }, Step::Return(pos)) => {
                let Some(p) = self.peers.get(&peer) else {
                    return;
                };
                let (Some(screen), Some(side)) = (p.screen, p.side) else {
                    return;
                };
                let back = layout::return_point(self.capture.desktop(), side, pos, screen);
                tracing::debug!(?back, "pointer returned");
                self.cooldown = Some((side, Instant::now() + EDGE_COOLDOWN));
                let acts = self.ownership.on_return_local();
                self.cursor = None;
                self.perform_with_release_at(acts, back);
            }
            // Pending: the cursor model moves, nothing is sent yet.
            _ => {}
        }
    }

    fn forward(&mut self, event: InputEvent) {
        match self.ownership.route() {
            Route::Remote { peer, epoch } => self.send_input(peer, epoch, event),
            Route::Local => {
                if matches!(self.ownership.state(), State::TransitionPending { .. })
                    && self.pending.len() < MAX_PENDING
                {
                    self.pending.push(event);
                }
            }
        }
    }

    fn emergency(&mut self, why: &str) {
        tracing::warn!(reason = why, "emergency: restoring local control");
        let at = self.capture.desktop();
        let acts = self.ownership.on_emergency();
        self.cursor = None;
        self.perform_with_release_at(acts, Point::new(at.x + at.w / 2, at.y + at.h / 2));
        if let Some((peer, _)) = self.controlled.controller()
            && let Some(r) = self.controlled.on_peer_lost(peer)
        {
            self.inject_all(r);
            self.update_sides();
        }
    }

    // ---------------------------------------------------------- actions

    fn perform(&mut self, acts: Actions<PeerId>) {
        let at = self.give_back_point();
        self.perform_with_release_at(acts, at);
    }

    fn perform_with_release_at(&mut self, acts: Actions<PeerId>, at: Point) {
        for a in acts.iter() {
            match a {
                Action::StopCapture => {
                    self.capture.release(at);
                    self.cursor = None;
                    self.next_heartbeat = None;
                }
                other => self.perform_one(other),
            }
        }
    }

    fn perform_one(&mut self, a: Action<PeerId>) {
        match a {
            Action::SendGrant { .. } => {} // sent by on_entered with the entry point
            Action::SendRevoke { peer, epoch } => {
                self.send_control(peer, ControlMessage::Revoke { epoch });
            }
            Action::SendReleaseAll { peer, epoch } => {
                self.seq = self.seq.wrapping_add(1);
                self.send_input(peer, epoch, InputEvent::ReleaseAll);
            }
            Action::StartCapture { peer, epoch } => {
                // Capture is already active (the backend suppressed local
                // input when the edge was crossed). Flush what was typed
                // while the grant was in flight, then the current position.
                for ev in std::mem::take(&mut self.pending) {
                    self.send_input(peer, epoch, ev);
                }
                if let Some(c) = self.cursor {
                    self.seq = self.seq.wrapping_add(1);
                    let d = MotionDatagram {
                        epoch,
                        seq: Seq(self.seq),
                        pos: c.position(),
                    };
                    self.send_motion(peer, &d);
                }
                self.next_heartbeat = Some(Instant::now());
            }
            Action::StopCapture => {
                let at = self.give_back_point();
                self.capture.release(at);
            }
        }
    }

    /// Where to put the local cursor when control returns without the user
    /// crossing back (refusal, timeout, loss).
    fn give_back_point(&self) -> Point {
        let local = self.capture.desktop();
        match self.exit {
            Some((side, at)) => inside(local, side, at),
            None => Point::new(local.x + local.w / 2, local.y + local.h / 2),
        }
    }

    // ------------------------------------------------------ peer → us

    fn on_control(&mut self, id: PeerId, msg: ControlMessage) {
        let now = Instant::now();
        self.controlled.on_activity(id, now);
        match msg {
            ControlMessage::Screen(rect) => {
                if rect.validate().is_err() {
                    tracing::warn!(?rect, "peer sent an invalid screen; ignored");
                    return;
                }
                if let Some(p) = self.peers.get_mut(&id) {
                    tracing::info!(peer = %p.name, ?rect, "peer screen");
                    p.screen = Some(rect);
                }
                self.update_sides();
            }
            ControlMessage::Grant { epoch, entry } => {
                let busy = !matches!(
                    self.ownership.state(),
                    State::LocalControl | State::Disconnected | State::Recovering { .. }
                );
                let reply = if self.injector.is_none() {
                    ControlMessage::GrantRejected {
                        epoch,
                        reason: RejectReason::NotPermitted,
                    }
                } else {
                    match self.controlled.on_grant(id, epoch, entry, busy, now) {
                        Ok(p) => {
                            self.inject(|i| i.move_to(p));
                            tracing::debug!(epoch = epoch.0, "controlled by peer");
                            ControlMessage::GrantAccepted { epoch }
                        }
                        Err(reason) => ControlMessage::GrantRejected { epoch, reason },
                    }
                };
                self.send_control(id, reply);
                self.update_sides();
            }
            ControlMessage::GrantAccepted { epoch } => {
                let acts = self.ownership.on_grant_accepted(id, epoch);
                self.perform(acts);
                // Control moved there: what was copied here should paste there.
                if matches!(self.ownership.state(), State::RemoteControl { target, .. } if target == id)
                {
                    self.push_clipboard(id);
                }
            }
            ControlMessage::GrantRejected { epoch, reason } => {
                tracing::info!(?reason, "peer refused control");
                let was_pending = matches!(self.ownership.state(), State::TransitionPending { .. });
                let acts = self.ownership.on_grant_rejected(id, epoch, reason);
                self.perform(acts);
                if was_pending && matches!(self.ownership.state(), State::LocalControl) {
                    self.give_back_after_failure();
                }
            }
            ControlMessage::Revoke { epoch } => {
                if let Some(r) = self.controlled.on_revoke(id, epoch) {
                    self.inject_all(r);
                    tracing::debug!(epoch = epoch.0, "control returned to peer");
                    // What was copied here while controlled goes back with it.
                    self.push_clipboard(id);
                }
                self.update_sides();
            }
            ControlMessage::Heartbeat { sent_micros } => {
                self.send_control(
                    id,
                    ControlMessage::HeartbeatAck {
                        echoed_micros: sent_micros,
                    },
                );
            }
            ControlMessage::HeartbeatAck { echoed_micros } => {
                let now_us = self.epoch_clock.elapsed().as_micros() as u64;
                if let Some(p) = self.peers.get_mut(&id)
                    && now_us >= echoed_micros
                {
                    let rtt = Duration::from_micros(now_us - echoed_micros);
                    p.rtt = Some(rtt);
                    self.rtt_hist.record_duration(rtt);
                }
            }
            ControlMessage::Hello(_)
            | ControlMessage::VersionSelected(_)
            | ControlMessage::PairingConfirmed
            | ControlMessage::PairingRejected => {}
            ControlMessage::Goodbye => {
                tracing::info!("peer is shutting down");
            }
        }
    }

    fn give_back_after_failure(&mut self) {
        let at = self.give_back_point();
        if let Some((side, _)) = self.exit {
            self.cooldown = Some((side, Instant::now() + EDGE_COOLDOWN));
        }
        self.cursor = None;
        self.pending.clear();
        self.capture.release(at);
    }

    fn on_input(&mut self, id: PeerId, frame: InputFrame, at: Instant) {
        self.counts[4] += 1;
        self.seqs.see(id, frame.epoch, frame.seq.0);
        match self.controlled.on_input(id, &frame, Instant::now()) {
            Ok(Apply::Event(ev)) => {
                self.inject_event(ev);
                self.inject_hist.record_duration(at.elapsed());
            }
            Ok(Apply::Releases(r)) => self.inject_all(r),
            Err(d) => tracing::trace!(?d, "input frame discarded"),
        }
    }

    fn on_motion(&mut self, id: PeerId, d: MotionDatagram, at: Instant) {
        self.counts[2] += 1;
        self.seqs.see(id, d.epoch, d.seq.0);
        match self.controlled.on_motion(id, &d, Instant::now()) {
            Ok(p) => {
                self.inject(|i| i.move_to(p));
                self.inject_hist.record_duration(at.elapsed());
            }
            Err(_) => self.counts[3] += 1,
        }
    }

    fn on_tick(&mut self) {
        let now = Instant::now();
        let was_pending = matches!(self.ownership.state(), State::TransitionPending { .. });
        let acts = self.ownership.on_tick(now);
        self.perform(acts);
        if was_pending
            && matches!(
                self.ownership.state(),
                State::LocalControl | State::Disconnected
            )
        {
            tracing::warn!("peer did not answer the grant in time; staying local");
            self.give_back_after_failure();
        }
        if let Some(r) = self.controlled.on_tick(now) {
            tracing::warn!("controller went silent: released all injected keys and buttons");
            self.inject_all(r);
            self.update_sides();
        }
        if let Some(t) = self.next_heartbeat
            && now >= t
        {
            if let Route::Remote { peer, .. } = self.ownership.route() {
                let sent_micros = self.epoch_clock.elapsed().as_micros() as u64;
                self.send_control(peer, ControlMessage::Heartbeat { sent_micros });
                self.next_heartbeat = Some(now + self.timings.heartbeat_interval);
            } else {
                self.next_heartbeat = None;
            }
        }
    }

    // -------------------------------------------------------- injection

    fn inject(&mut self, f: impl FnOnce(&mut dyn Injector) -> std::io::Result<()>) {
        if let Some(inj) = self.injector.as_deref_mut()
            && let Err(e) = f(inj)
        {
            tracing::debug!(error = %e, "injection failed");
        }
    }

    fn inject_event(&mut self, ev: InputEvent) {
        match ev {
            InputEvent::Button {
                button,
                pressed,
                at,
            } => self.inject(|i| {
                i.move_to(at)?;
                i.button(button, pressed)
            }),
            InputEvent::Wheel { dx, dy } => self.inject(|i| i.wheel(dx, dy)),
            InputEvent::Key { usage, pressed } => self.inject(|i| i.key(usage, pressed)),
            InputEvent::ReleaseAll => {}
        }
    }

    fn inject_all(&mut self, releases: impl Iterator<Item = InputEvent>) {
        for ev in releases {
            self.inject_event(ev);
        }
    }

    // ---------------------------------------------------------- sending

    fn send_control(&self, peer: PeerId, msg: ControlMessage) {
        if let Some(p) = self.peers.get(&peer)
            && p.link.control.try_send(msg).is_err()
        {
            tracing::warn!(peer = %p.name, "control queue full or closed");
        }
    }

    fn send_input(&mut self, peer: PeerId, epoch: Epoch, event: InputEvent) {
        self.seq = self.seq.wrapping_add(1);
        let frame = InputFrame {
            epoch,
            seq: Seq(self.seq),
            event,
        };
        let failed = match self.peers.get(&peer) {
            Some(p) => p.link.input.try_send(frame).is_err(),
            None => true,
        };
        if !failed {
            self.counts[1] += 1;
            if let Some(t) = self.capture_at {
                self.send_hist.record_duration(t.elapsed());
            }
        }
        if failed {
            // Never drop a key or button silently: end the session instead,
            // which releases everything on both sides.
            self.emergency("input queue full or peer gone");
        }
    }

    fn send_motion(&mut self, peer: PeerId, d: &MotionDatagram) {
        let Some(p) = self.peers.get(&peer) else {
            return;
        };
        if let Err(e) = p.link.link.send_motion(d) {
            tracing::trace!(error = %e, "motion datagram not sent");
            return;
        }
        self.counts[0] += 1;
        if let Some(t) = self.capture_at {
            self.send_hist.record_duration(t.elapsed());
        }
    }
}

/// `at` moved a few pixels inside `local` away from the edge on `side`.
fn inside(local: Rect, side: Side, at: Point) -> Point {
    let inset = 3;
    let x = at.x.clamp(local.x, local.right());
    let y = at.y.clamp(local.y, local.bottom());
    match side {
        Side::Left => Point::new((local.x + inset).min(local.right()), y),
        Side::Right => Point::new((local.right() - inset).max(local.x), y),
        Side::Above => Point::new(x, (local.y + inset).min(local.bottom())),
        Side::Below => Point::new(x, (local.bottom() - inset).max(local.y)),
    }
}

async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(tokio::time::Instant::from_std(d)).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seq_span_counts_gaps_per_session() {
        let mut s = SeqSpan::default();
        for seq in [1, 2, 4, 3, 7] {
            s.see(1, Epoch(1), seq);
        }
        assert_eq!(s.totals(), (7, 5));
        for seq in [1, 2] {
            s.see(1, Epoch(2), seq);
        }
        assert_eq!(s.totals(), (9, 7));
        s.see(2, Epoch(2), 10);
        assert_eq!(s.totals(), (10, 8));
    }
}
