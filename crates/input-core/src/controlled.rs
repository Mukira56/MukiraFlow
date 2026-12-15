//! Receiver-side session state.
//!
//! The receiver accepts control from at most one peer at a time, filters
//! every incoming event by peer, epoch and sequence number, tracks what it
//! has injected, and guarantees release of all injected input when:
//!
//! * the controller revokes the session or sends `ReleaseAll`;
//! * the connection is lost;
//! * no traffic arrives for `watchdog_timeout` (controller hung, Wi-Fi gone
//!   but QUIC has not yet timed out);
//! * a newer epoch replaces the session.
//!
//! The caller injects the events returned by these methods into the OS, in
//! order. Release events are always returned through [`Releases`] so the
//! caller cannot forget them.

use std::time::Instant;

use mf_protocol::{Epoch, InputEvent, InputFrame, MotionDatagram, Point, RejectReason, Seq};

use crate::Timings;
use crate::held::{HeldInput, ReleaseIter, Transition};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Session<P> {
    peer: P,
    epoch: Epoch,
    /// Highest sequence number applied on the reliable input stream.
    last_input_seq: Option<Seq>,
    /// Highest sequence number applied from motion datagrams, or the floor
    /// set by a positioned input event, whichever is greater.
    motion_floor: Option<Seq>,
    last_activity: Instant,
    cursor: Point,
}

/// Why an incoming event was not applied. Dropping is always safe; the
/// variants exist for diagnostics counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Discard {
    NoSession,
    WrongPeer,
    WrongEpoch,
    /// Duplicate or older than something already applied.
    Stale,
    Invalid,
    /// Release of a key/button we never injected.
    Spurious,
}

/// What to inject for an accepted input frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Apply {
    /// Inject this event. For `Button`, move the cursor to `at` first.
    Event(InputEvent),
    /// The controller asked to release everything.
    Releases(Releases),
}

/// Release events to inject, in order.
#[derive(Debug, Clone)]
pub struct Releases(ReleaseIter);

impl Iterator for Releases {
    type Item = InputEvent;
    fn next(&mut self) -> Option<InputEvent> {
        self.0.next()
    }
}

/// Two release sets are equal if they would inject the same events.
impl PartialEq for Releases {
    fn eq(&self, other: &Self) -> bool {
        self.clone().eq(other.clone())
    }
}
impl Eq for Releases {}

#[derive(Debug)]
pub struct ControlledSide<P> {
    session: Option<Session<P>>,
    held: HeldInput,
    timings: Timings,
}

impl<P: Copy + Eq + std::fmt::Debug> ControlledSide<P> {
    pub fn new(timings: Timings) -> Self {
        Self {
            session: None,
            held: HeldInput::default(),
            timings,
        }
    }

    pub fn controller(&self) -> Option<(P, Epoch)> {
        self.session.map(|s| (s.peer, s.epoch))
    }

    pub fn held(&self) -> &HeldInput {
        &self.held
    }

    /// Decide on a grant. `locally_busy` is true while this machine's own
    /// ownership machine is not in an idle state (it is controlling or about
    /// to control another machine).
    ///
    /// On acceptance the returned position is where to place the cursor.
    pub fn on_grant(
        &mut self,
        peer: P,
        epoch: Epoch,
        entry: Point,
        locally_busy: bool,
        now: Instant,
    ) -> Result<Point, RejectReason> {
        if locally_busy {
            return Err(RejectReason::Busy);
        }
        match self.session {
            Some(s) if s.peer != peer => return Err(RejectReason::Busy),
            Some(s) if epoch <= s.epoch => return Err(RejectReason::StaleEpoch),
            _ => {}
        }
        // A newer grant from the current controller supersedes the old
        // session. Nothing should be held across sessions, but if it is,
        // the caller learns about it through `held()`; we keep the held set
        // so a subsequent release still matches.
        self.session = Some(Session {
            peer,
            epoch,
            last_input_seq: None,
            motion_floor: None,
            last_activity: now,
            cursor: entry,
        });
        Ok(entry)
    }

    /// Controller ended the session.
    pub fn on_revoke(&mut self, peer: P, epoch: Epoch) -> Option<Releases> {
        match self.session {
            Some(s) if s.peer == peer && s.epoch == epoch => Some(self.end_session()),
            _ => None,
        }
    }

    /// Connection to `peer` lost. Releases everything if it was controlling.
    pub fn on_peer_lost(&mut self, peer: P) -> Option<Releases> {
        match self.session {
            Some(s) if s.peer == peer => Some(self.end_session()),
            _ => None,
        }
    }

    /// Heartbeat or any other traffic from `peer` keeps the session alive.
    pub fn on_activity(&mut self, peer: P, now: Instant) {
        if let Some(s) = self.session.as_mut()
            && s.peer == peer
        {
            s.last_activity = now;
        }
    }

    /// Release-all requested out of band (e.g. controller's emergency or
    /// recovery after reconnect), for any epoch of this peer.
    pub fn on_release_all_request(&mut self, peer: P, _epoch: Epoch) -> Option<Releases> {
        match self.session {
            Some(s) if s.peer != peer => None,
            _ => Some(Releases(self.held.drain_releases(self.cursor_or_default()))),
        }
    }

    /// Filter and apply one frame from the reliable input stream.
    pub fn on_input(
        &mut self,
        peer: P,
        frame: &InputFrame,
        now: Instant,
    ) -> Result<Apply, Discard> {
        let s = self.check(peer, frame.epoch)?;
        if s.last_input_seq.is_some_and(|last| frame.seq <= last) {
            return Err(Discard::Stale);
        }
        if frame.event.validate().is_err() {
            return Err(Discard::Invalid);
        }
        s.last_input_seq = Some(frame.seq);
        s.last_activity = now;

        if let InputEvent::Button { at, .. } = frame.event {
            // Motion older than this click must not move the cursor back.
            s.motion_floor = Some(s.motion_floor.map_or(frame.seq, |f| f.max(frame.seq)));
            s.cursor = at;
        }
        let cursor = s.cursor;

        if frame.event == InputEvent::ReleaseAll {
            return Ok(Apply::Releases(Releases(self.held.drain_releases(cursor))));
        }
        match self.held.apply(&frame.event) {
            Transition::SpuriousRelease => Err(Discard::Spurious),
            _ => Ok(Apply::Event(frame.event)),
        }
    }

    /// Filter one motion datagram. Returns the position to move to.
    pub fn on_motion(
        &mut self,
        peer: P,
        d: &MotionDatagram,
        now: Instant,
    ) -> Result<Point, Discard> {
        let s = self.check(peer, d.epoch)?;
        if s.motion_floor.is_some_and(|f| d.seq <= f) {
            return Err(Discard::Stale);
        }
        s.motion_floor = Some(d.seq);
        s.last_activity = now;
        s.cursor = d.pos;
        Ok(d.pos)
    }

    /// Advance the watchdog. Returns releases if the controller went silent.
    pub fn on_tick(&mut self, now: Instant) -> Option<Releases> {
        let s = self.session?;
        if now.duration_since(s.last_activity) >= self.timings.watchdog_timeout {
            Some(self.end_session())
        } else {
            None
        }
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.session
            .map(|s| s.last_activity + self.timings.watchdog_timeout)
    }

    fn check(&mut self, peer: P, epoch: Epoch) -> Result<&mut Session<P>, Discard> {
        let s = self.session.as_mut().ok_or(Discard::NoSession)?;
        if s.peer != peer {
            return Err(Discard::WrongPeer);
        }
        if s.epoch != epoch {
            return Err(Discard::WrongEpoch);
        }
        Ok(s)
    }

    fn cursor_or_default(&self) -> Point {
        self.session.map(|s| s.cursor).unwrap_or_default()
    }

    fn end_session(&mut self) -> Releases {
        let at = self.cursor_or_default();
        self.session = None;
        Releases(self.held.drain_releases(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mf_protocol::{HidUsage, MouseButton};
    use std::time::Duration;

    const A: u8 = 1;
    const B: u8 = 2;

    fn side() -> (ControlledSide<u8>, Instant) {
        (ControlledSide::new(Timings::default()), Instant::now())
    }

    fn key(epoch: u32, seq: u32, usage: u16, pressed: bool) -> InputFrame {
        InputFrame {
            epoch: Epoch(epoch),
            seq: Seq(seq),
            event: InputEvent::Key {
                usage: HidUsage(usage),
                pressed,
            },
        }
    }

    fn motion(epoch: u32, seq: u32, x: i32) -> MotionDatagram {
        MotionDatagram {
            epoch: Epoch(epoch),
            seq: Seq(seq),
            pos: Point::new(x, 0),
        }
    }

    fn released(r: Option<Releases>) -> Vec<InputEvent> {
        r.map(Iterator::collect).unwrap_or_default()
    }

    #[test]
    fn input_without_session_dropped() {
        let (mut c, now) = side();
        assert_eq!(
            c.on_input(A, &key(1, 1, 4, true), now),
            Err(Discard::NoSession)
        );
        assert_eq!(
            c.on_motion(A, &motion(1, 1, 5), now),
            Err(Discard::NoSession)
        );
    }

    #[test]
    fn grant_arbitration() {
        let (mut c, now) = side();
        assert_eq!(
            c.on_grant(A, Epoch(1), Point::default(), true, now),
            Err(RejectReason::Busy)
        );
        assert!(
            c.on_grant(A, Epoch(1), Point::default(), false, now)
                .is_ok()
        );
        assert_eq!(
            c.on_grant(B, Epoch(9), Point::default(), false, now),
            Err(RejectReason::Busy)
        );
        assert_eq!(
            c.on_grant(A, Epoch(1), Point::default(), false, now),
            Err(RejectReason::StaleEpoch)
        );
        assert!(
            c.on_grant(A, Epoch(2), Point::default(), false, now)
                .is_ok()
        );
        assert_eq!(c.controller(), Some((A, Epoch(2))));
    }

    #[test]
    fn wrong_peer_and_epoch_dropped() {
        let (mut c, now) = side();
        c.on_grant(A, Epoch(3), Point::default(), false, now)
            .unwrap();
        assert_eq!(
            c.on_input(B, &key(3, 1, 4, true), now),
            Err(Discard::WrongPeer)
        );
        assert_eq!(
            c.on_input(A, &key(2, 1, 4, true), now),
            Err(Discard::WrongEpoch)
        );
        assert_eq!(
            c.on_motion(A, &motion(4, 1, 0), now),
            Err(Discard::WrongEpoch)
        );
    }

    #[test]
    fn duplicate_and_stale_input_dropped() {
        let (mut c, now) = side();
        c.on_grant(A, Epoch(1), Point::default(), false, now)
            .unwrap();
        assert!(c.on_input(A, &key(1, 5, 4, true), now).is_ok());
        assert_eq!(c.on_input(A, &key(1, 5, 4, true), now), Err(Discard::Stale));
        assert_eq!(
            c.on_input(A, &key(1, 4, 4, false), now),
            Err(Discard::Stale)
        );
    }

    #[test]
    fn motion_keeps_only_newest() {
        let (mut c, now) = side();
        c.on_grant(A, Epoch(1), Point::default(), false, now)
            .unwrap();
        assert_eq!(
            c.on_motion(A, &motion(1, 10, 100), now),
            Ok(Point::new(100, 0))
        );
        assert_eq!(c.on_motion(A, &motion(1, 9, 90), now), Err(Discard::Stale));
        assert_eq!(
            c.on_motion(A, &motion(1, 10, 100), now),
            Err(Discard::Stale)
        );
        assert!(c.on_motion(A, &motion(1, 12, 120), now).is_ok());
    }

    #[test]
    fn click_fences_older_motion() {
        let (mut c, now) = side();
        c.on_grant(A, Epoch(1), Point::default(), false, now)
            .unwrap();
        let click = InputFrame {
            epoch: Epoch(1),
            seq: Seq(20),
            event: InputEvent::Button {
                button: MouseButton::Left,
                pressed: true,
                at: Point::new(500, 500),
            },
        };
        assert!(c.on_input(A, &click, now).is_ok());
        // Motion generated before the click arrives late: must not drag the
        // cursor (and an in-progress drag) back.
        assert_eq!(c.on_motion(A, &motion(1, 19, 1), now), Err(Discard::Stale));
        assert!(c.on_motion(A, &motion(1, 21, 501), now).is_ok());
    }

    #[test]
    fn spurious_release_dropped() {
        let (mut c, now) = side();
        c.on_grant(A, Epoch(1), Point::default(), false, now)
            .unwrap();
        assert_eq!(
            c.on_input(A, &key(1, 1, 4, false), now),
            Err(Discard::Spurious)
        );
    }

    #[test]
    fn invalid_event_dropped() {
        let (mut c, now) = side();
        c.on_grant(A, Epoch(1), Point::default(), false, now)
            .unwrap();
        assert_eq!(
            c.on_input(A, &key(1, 1, 0x300, true), now),
            Err(Discard::Invalid)
        );
    }

    #[test]
    fn connection_loss_releases_held_keys_and_buttons() {
        let (mut c, now) = side();
        c.on_grant(A, Epoch(1), Point::default(), false, now)
            .unwrap();
        c.on_input(A, &key(1, 1, HidUsage::LEFT_CTRL.0, true), now)
            .unwrap();
        c.on_input(
            A,
            &InputFrame {
                epoch: Epoch(1),
                seq: Seq(2),
                event: InputEvent::Button {
                    button: MouseButton::Left,
                    pressed: true,
                    at: Point::new(7, 7),
                },
            },
            now,
        )
        .unwrap();
        let r = released(c.on_peer_lost(A));
        assert_eq!(r.len(), 2);
        assert!(c.held().is_empty());
        assert_eq!(c.controller(), None);
        // Losing an unrelated peer does nothing.
        assert!(c.on_peer_lost(B).is_none());
    }

    #[test]
    fn watchdog_releases_after_silence() {
        let (mut c, now) = side();
        c.on_grant(A, Epoch(1), Point::default(), false, now)
            .unwrap();
        c.on_input(A, &key(1, 1, 0x04, true), now).unwrap();
        let t = Timings::default().watchdog_timeout;
        assert!(c.on_tick(now + t - Duration::from_millis(1)).is_none());
        // Heartbeat extends the deadline.
        c.on_activity(A, now + Duration::from_millis(500));
        assert!(c.on_tick(now + t).is_none());
        let r = released(c.on_tick(now + Duration::from_millis(500) + t));
        assert_eq!(
            r,
            vec![InputEvent::Key {
                usage: HidUsage(0x04),
                pressed: false
            }]
        );
        assert_eq!(c.controller(), None);
    }

    #[test]
    fn revoke_requires_matching_epoch() {
        let (mut c, now) = side();
        c.on_grant(A, Epoch(5), Point::default(), false, now)
            .unwrap();
        c.on_input(A, &key(5, 1, 0x04, true), now).unwrap();
        assert!(c.on_revoke(A, Epoch(4)).is_none());
        assert_eq!(released(c.on_revoke(A, Epoch(5))).len(), 1);
    }

    #[test]
    fn release_all_frame_releases_everything() {
        let (mut c, now) = side();
        c.on_grant(A, Epoch(1), Point::default(), false, now)
            .unwrap();
        c.on_input(A, &key(1, 1, 0x04, true), now).unwrap();
        c.on_input(A, &key(1, 2, 0x05, true), now).unwrap();
        let rel = InputFrame {
            epoch: Epoch(1),
            seq: Seq(3),
            event: InputEvent::ReleaseAll,
        };
        let Ok(Apply::Releases(r)) = c.on_input(A, &rel, now) else {
            panic!("expected releases");
        };
        assert_eq!(r.count(), 2);
        assert!(c.held().is_empty());
        // Session continues.
        assert_eq!(c.controller(), Some((A, Epoch(1))));
    }
}
