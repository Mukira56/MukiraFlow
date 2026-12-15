//! Controller-side input ownership state machine.
//!
//! This runs on the machine whose *physical* keyboard and mouse are in use.
//! It decides where that physical input goes. Exactly one destination owns
//! it at any instant: either this machine (`route() == Route::Local`) or
//! one remote peer under one epoch.
//!
//! ```text
//!                 PeerConnected                    EdgeCrossed(p)
//!  Disconnected ───────────────▶ LocalControl ───────────────────▶ TransitionPending(p,e)
//!       ▲   ◀── last peer gone ──    ▲  ▲  ▲                          │      │
//!       │                           │  │  └── timeout / reject / lost ─┘      │ GrantAccepted(e)
//!       │             recovery done │  │                                     ▼
//!       │                           │  └─── ReturnLocal / Emergency ── RemoteControl(p,e)
//!       │                    Recovering(p,e) ◀──────── PeerLost(p) ──────────┘
//! ```
//!
//! While in `TransitionPending` input stays **local**: control moves only
//! after the receiver confirms, so a dead or busy peer can never swallow
//! input. On `PeerLost` local control is restored *immediately*; the
//! `Recovering` state only remembers that the peer may still hold injected
//! input, so a `ReleaseAll` is sent if it reconnects.
//!
//! The machine is pure: callers feed events with the current time and carry
//! out the returned [`Action`]s.

use std::time::Instant;

use mf_protocol::{Epoch, RejectReason};

use crate::Timings;

/// Where physical input goes right now. This is the only query on the
/// per-event hot path; it is a copy of two words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route<P> {
    Local,
    Remote { peer: P, epoch: Epoch },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State<P> {
    /// No authenticated peer is connected.
    Disconnected,
    LocalControl,
    TransitionPending {
        target: P,
        epoch: Epoch,
        deadline: Instant,
    },
    RemoteControl {
        target: P,
        epoch: Epoch,
    },
    /// Local control is restored; `peer` vanished while controlled and may
    /// still have injected input held.
    Recovering {
        peer: P,
        epoch: Epoch,
        deadline: Instant,
    },
}

/// Side effects the driver must perform, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action<P> {
    SendGrant {
        peer: P,
        epoch: Epoch,
    },
    SendRevoke {
        peer: P,
        epoch: Epoch,
    },
    /// Tell `peer` to release anything held from `epoch`.
    SendReleaseAll {
        peer: P,
        epoch: Epoch,
    },
    /// Begin suppressing local delivery and forwarding to the route target.
    /// Keys physically held at this moment must be released locally.
    StartCapture {
        peer: P,
        epoch: Epoch,
    },
    /// Stop suppressing local input. Must take effect immediately.
    StopCapture,
}

/// Fixed-capacity action list: transitions never allocate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Actions<P> {
    items: [Option<Action<P>>; 3],
    len: usize,
}

impl<P: Copy> Actions<P> {
    fn none() -> Self {
        Self {
            items: [None; 3],
            len: 0,
        }
    }

    fn push(mut self, a: Action<P>) -> Self {
        // Every transition below emits at most 3 actions.
        if let Some(slot) = self.items.get_mut(self.len) {
            *slot = Some(a);
            self.len += 1;
        }
        self
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = Action<P>> + '_ {
        self.items[..self.len].iter().flatten().copied()
    }
}

/// Maximum number of simultaneously connected peers tracked.
pub const MAX_PEERS: usize = 16;

#[derive(Debug)]
pub struct Ownership<P> {
    state: State<P>,
    peers: Vec<P>,
    last_epoch: Epoch,
    timings: Timings,
}

impl<P: Copy + Eq + std::fmt::Debug> Ownership<P> {
    pub fn new(timings: Timings) -> Self {
        Self {
            state: State::Disconnected,
            peers: Vec::with_capacity(MAX_PEERS),
            last_epoch: Epoch(0),
            timings,
        }
    }

    pub fn state(&self) -> State<P> {
        self.state
    }

    pub fn route(&self) -> Route<P> {
        match self.state {
            State::RemoteControl { target, epoch } => Route::Remote {
                peer: target,
                epoch,
            },
            _ => Route::Local,
        }
    }

    /// Earliest instant at which [`Ownership::on_tick`] must be called.
    pub fn next_deadline(&self) -> Option<Instant> {
        match self.state {
            State::TransitionPending { deadline, .. } | State::Recovering { deadline, .. } => {
                Some(deadline)
            }
            _ => None,
        }
    }

    /// An authenticated peer connected (or reconnected).
    pub fn on_peer_connected(&mut self, peer: P) -> Actions<P> {
        if !self.peers.contains(&peer) {
            if self.peers.len() >= MAX_PEERS {
                return Actions::none();
            }
            self.peers.push(peer);
        }
        match self.state {
            State::Disconnected => {
                self.state = State::LocalControl;
                Actions::none()
            }
            State::Recovering {
                peer: lost, epoch, ..
            } if lost == peer => {
                self.state = State::LocalControl;
                Actions::none().push(Action::SendReleaseAll { peer, epoch })
            }
            _ => Actions::none(),
        }
    }

    /// The pointer crossed into `target`'s screen region.
    pub fn on_edge_crossed(&mut self, target: P, now: Instant) -> Actions<P> {
        if self.state != State::LocalControl || !self.peers.contains(&target) {
            return Actions::none();
        }
        let epoch = self.last_epoch.next();
        self.last_epoch = epoch;
        self.state = State::TransitionPending {
            target,
            epoch,
            deadline: now + self.timings.transition_timeout,
        };
        Actions::none().push(Action::SendGrant {
            peer: target,
            epoch,
        })
    }

    pub fn on_grant_accepted(&mut self, peer: P, epoch: Epoch) -> Actions<P> {
        match self.state {
            State::TransitionPending {
                target, epoch: e, ..
            } if target == peer && e == epoch => {
                self.state = State::RemoteControl { target, epoch };
                Actions::none().push(Action::StartCapture { peer, epoch })
            }
            // A late acceptance for a grant we abandoned: make sure the peer
            // does not believe it is controlled.
            _ => Actions::none().push(Action::SendRevoke { peer, epoch }),
        }
    }

    pub fn on_grant_rejected(
        &mut self,
        peer: P,
        epoch: Epoch,
        _reason: RejectReason,
    ) -> Actions<P> {
        if let State::TransitionPending {
            target, epoch: e, ..
        } = self.state
            && target == peer
            && e == epoch
        {
            self.state = self.idle_state();
        }
        Actions::none()
    }

    /// The user moved back across the edge, or pressed the return hotkey.
    pub fn on_return_local(&mut self) -> Actions<P> {
        match self.state {
            State::RemoteControl { target, epoch } => {
                self.state = State::LocalControl;
                Actions::none()
                    .push(Action::StopCapture)
                    .push(Action::SendRevoke {
                        peer: target,
                        epoch,
                    })
            }
            State::TransitionPending { target, epoch, .. } => {
                self.state = State::LocalControl;
                Actions::none().push(Action::SendRevoke {
                    peer: target,
                    epoch,
                })
            }
            _ => Actions::none(),
        }
    }

    /// Emergency restore of local control (UI button or hotkey). Valid in
    /// every state; idempotent.
    pub fn on_emergency(&mut self) -> Actions<P> {
        let actions = match self.state {
            State::RemoteControl { target, epoch } => Actions::none()
                .push(Action::StopCapture)
                .push(Action::SendReleaseAll {
                    peer: target,
                    epoch,
                })
                .push(Action::SendRevoke {
                    peer: target,
                    epoch,
                }),
            State::TransitionPending { target, epoch, .. } => {
                Actions::none().push(Action::SendRevoke {
                    peer: target,
                    epoch,
                })
            }
            // Capture is already off in every other state, but repeating
            // StopCapture is harmless and makes the guarantee unconditional.
            _ => Actions::none().push(Action::StopCapture),
        };
        self.state = self.idle_state();
        actions
    }

    /// The connection to `peer` dropped.
    pub fn on_peer_lost(&mut self, peer: P, now: Instant) -> Actions<P> {
        self.peers.retain(|p| *p != peer);
        match self.state {
            State::RemoteControl { target, epoch } if target == peer => {
                self.state = State::Recovering {
                    peer,
                    epoch,
                    deadline: now + self.timings.recovery_timeout,
                };
                Actions::none().push(Action::StopCapture)
            }
            State::TransitionPending { target, .. } if target == peer => {
                self.state = self.idle_state();
                Actions::none()
            }
            State::LocalControl if self.peers.is_empty() => {
                self.state = State::Disconnected;
                Actions::none()
            }
            _ => Actions::none(),
        }
    }

    /// Advance timers.
    pub fn on_tick(&mut self, now: Instant) -> Actions<P> {
        match self.state {
            State::TransitionPending {
                target,
                epoch,
                deadline,
            } if now >= deadline => {
                self.state = self.idle_state();
                // Revoke in case the grant arrives after we gave up.
                Actions::none().push(Action::SendRevoke {
                    peer: target,
                    epoch,
                })
            }
            State::Recovering { deadline, .. } if now >= deadline => {
                self.state = self.idle_state();
                Actions::none()
            }
            _ => Actions::none(),
        }
    }

    fn idle_state(&self) -> State<P> {
        if self.peers.is_empty() {
            State::Disconnected
        } else {
            State::LocalControl
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    type O = Ownership<u8>;
    const A: u8 = 1;
    const B: u8 = 2;

    fn acts(a: Actions<u8>) -> Vec<Action<u8>> {
        a.iter().collect()
    }

    fn connected() -> (O, Instant) {
        let mut o = O::new(Timings::default());
        o.on_peer_connected(A);
        o.on_peer_connected(B);
        (o, Instant::now())
    }

    fn take_control(o: &mut O, peer: u8, now: Instant) -> Epoch {
        let a = acts(o.on_edge_crossed(peer, now));
        let Action::SendGrant { epoch, .. } = a[0] else {
            panic!("expected grant, got {a:?}");
        };
        assert_eq!(
            acts(o.on_grant_accepted(peer, epoch)),
            vec![Action::StartCapture { peer, epoch }]
        );
        epoch
    }

    #[test]
    fn starts_disconnected_and_routes_local() {
        let o = O::new(Timings::default());
        assert_eq!(o.state(), State::Disconnected);
        assert_eq!(o.route(), Route::Local);
    }

    #[test]
    fn edge_ignored_without_peer() {
        let mut o = O::new(Timings::default());
        assert!(o.on_edge_crossed(A, Instant::now()).is_empty());
        assert_eq!(o.state(), State::Disconnected);
    }

    #[test]
    fn input_stays_local_until_grant_accepted() {
        let (mut o, now) = connected();
        o.on_edge_crossed(A, now);
        assert!(matches!(o.state(), State::TransitionPending { .. }));
        assert_eq!(o.route(), Route::Local);
    }

    #[test]
    fn full_handoff_and_return() {
        let (mut o, now) = connected();
        let epoch = take_control(&mut o, A, now);
        assert_eq!(o.route(), Route::Remote { peer: A, epoch });
        assert_eq!(
            acts(o.on_return_local()),
            vec![Action::StopCapture, Action::SendRevoke { peer: A, epoch }]
        );
        assert_eq!(o.route(), Route::Local);
    }

    #[test]
    fn epochs_strictly_increase() {
        let (mut o, now) = connected();
        let e1 = take_control(&mut o, A, now);
        o.on_return_local();
        let e2 = take_control(&mut o, B, now);
        assert!(e2 > e1);
    }

    #[test]
    fn transition_timeout_stays_local_and_revokes() {
        let (mut o, now) = connected();
        o.on_edge_crossed(A, now);
        assert!(o.on_tick(now + Duration::from_millis(299)).is_empty());
        let a = acts(o.on_tick(now + Duration::from_millis(300)));
        assert!(matches!(a[..], [Action::SendRevoke { peer: A, .. }]));
        assert_eq!(o.state(), State::LocalControl);
    }

    #[test]
    fn late_acceptance_is_revoked_not_honoured() {
        let (mut o, now) = connected();
        let Action::SendGrant { epoch, .. } = acts(o.on_edge_crossed(A, now))[0] else {
            panic!()
        };
        o.on_tick(now + Duration::from_secs(1));
        assert_eq!(
            acts(o.on_grant_accepted(A, epoch)),
            vec![Action::SendRevoke { peer: A, epoch }]
        );
        assert_eq!(o.route(), Route::Local);
    }

    #[test]
    fn acceptance_for_wrong_epoch_is_revoked() {
        let (mut o, now) = connected();
        o.on_edge_crossed(A, now);
        let a = acts(o.on_grant_accepted(A, Epoch(999)));
        assert_eq!(
            a,
            vec![Action::SendRevoke {
                peer: A,
                epoch: Epoch(999)
            }]
        );
        assert!(matches!(o.state(), State::TransitionPending { .. }));
    }

    #[test]
    fn rejection_returns_to_local() {
        let (mut o, now) = connected();
        let Action::SendGrant { epoch, .. } = acts(o.on_edge_crossed(A, now))[0] else {
            panic!()
        };
        o.on_grant_rejected(A, epoch, RejectReason::Busy);
        assert_eq!(o.state(), State::LocalControl);
    }

    #[test]
    fn second_edge_ignored_while_remote() {
        let (mut o, now) = connected();
        take_control(&mut o, A, now);
        assert!(o.on_edge_crossed(B, now).is_empty());
        assert!(matches!(o.route(), Route::Remote { peer: A, .. }));
    }

    #[test]
    fn peer_loss_restores_local_immediately_then_releases_on_reconnect() {
        let (mut o, now) = connected();
        let epoch = take_control(&mut o, A, now);
        assert_eq!(acts(o.on_peer_lost(A, now)), vec![Action::StopCapture]);
        assert_eq!(o.route(), Route::Local);
        assert!(matches!(o.state(), State::Recovering { peer: A, .. }));
        // While recovering, edges are not honoured.
        assert!(o.on_edge_crossed(B, now).is_empty());
        assert_eq!(
            acts(o.on_peer_connected(A)),
            vec![Action::SendReleaseAll { peer: A, epoch }]
        );
        assert_eq!(o.state(), State::LocalControl);
    }

    #[test]
    fn recovery_times_out() {
        let (mut o, now) = connected();
        take_control(&mut o, A, now);
        o.on_peer_lost(A, now);
        o.on_tick(now + Duration::from_secs(5));
        assert_eq!(o.state(), State::LocalControl); // B still connected
    }

    #[test]
    fn losing_last_peer_disconnects() {
        let mut o = O::new(Timings::default());
        let now = Instant::now();
        o.on_peer_connected(A);
        o.on_peer_lost(A, now);
        assert_eq!(o.state(), State::Disconnected);
    }

    #[test]
    fn emergency_from_every_state_routes_local() {
        let now = Instant::now();
        // Remote control.
        let (mut o, _) = connected();
        let epoch = take_control(&mut o, A, now);
        assert_eq!(
            acts(o.on_emergency()),
            vec![
                Action::StopCapture,
                Action::SendReleaseAll { peer: A, epoch },
                Action::SendRevoke { peer: A, epoch },
            ]
        );
        assert_eq!(o.route(), Route::Local);
        // Pending.
        o.on_edge_crossed(B, now);
        o.on_emergency();
        assert_eq!(o.state(), State::LocalControl);
        // Idle states: always emits StopCapture.
        assert_eq!(acts(o.on_emergency()), vec![Action::StopCapture]);
        let mut d = O::new(Timings::default());
        assert_eq!(acts(d.on_emergency()), vec![Action::StopCapture]);
        assert_eq!(d.state(), State::Disconnected);
    }

    #[test]
    fn deadlines_reported_only_when_timed() {
        let (mut o, now) = connected();
        assert_eq!(o.next_deadline(), None);
        o.on_edge_crossed(A, now);
        assert_eq!(
            o.next_deadline(),
            Some(now + Timings::default().transition_timeout)
        );
    }

    mod prop {
        use super::*;
        use proptest::prelude::*;

        #[derive(Debug, Clone)]
        enum Ev {
            Connect(u8),
            Lost(u8),
            Edge(u8),
            Accept(u8, u32),
            Reject(u8, u32),
            Return,
            Emergency,
            Tick(u64),
        }

        fn ev() -> impl Strategy<Value = Ev> {
            let p = 1u8..4;
            prop_oneof![
                p.clone().prop_map(Ev::Connect),
                p.clone().prop_map(Ev::Lost),
                p.clone().prop_map(Ev::Edge),
                (p.clone(), 0u32..8).prop_map(|(p, e)| Ev::Accept(p, e)),
                (p, 0u32..8).prop_map(|(p, e)| Ev::Reject(p, e)),
                Just(Ev::Return),
                Just(Ev::Emergency),
                (0u64..3000).prop_map(Ev::Tick),
            ]
        }

        proptest! {
            /// Invariants under arbitrary event sequences:
            /// 1. capture is on iff route is Remote (single owner);
            /// 2. the remote route always targets a connected peer;
            /// 3. emergency always yields Route::Local.
            #[test]
            fn ownership_invariants(events in proptest::collection::vec(ev(), 0..120)) {
                let mut o = Ownership::<u8>::new(Timings::default());
                let mut now = Instant::now();
                let mut capturing = false;
                for e in events {
                    let actions = match e {
                        Ev::Connect(p) => o.on_peer_connected(p),
                        Ev::Lost(p) => o.on_peer_lost(p, now),
                        Ev::Edge(p) => o.on_edge_crossed(p, now),
                        Ev::Accept(p, ep) => o.on_grant_accepted(p, Epoch(ep)),
                        Ev::Reject(p, ep) => o.on_grant_rejected(p, Epoch(ep), RejectReason::Busy),
                        Ev::Return => o.on_return_local(),
                        Ev::Emergency => {
                            let a = o.on_emergency();
                            prop_assert_eq!(o.route(), Route::Local);
                            a
                        }
                        Ev::Tick(ms) => { now += Duration::from_millis(ms); o.on_tick(now) }
                    };
                    for a in actions.iter() {
                        match a {
                            Action::StartCapture { .. } => { prop_assert!(!capturing); capturing = true; }
                            Action::StopCapture => capturing = false,
                            _ => {}
                        }
                    }
                    let remote = matches!(o.route(), Route::Remote { .. });
                    prop_assert_eq!(capturing, remote, "state {:?}", o.state());
                    if let Route::Remote { peer, .. } = o.route() {
                        prop_assert!(o.peers.contains(&peer));
                    }
                }
            }
        }
    }
}
