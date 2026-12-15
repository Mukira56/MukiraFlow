//! Screen geometry: where a peer sits, how the pointer enters its screen and
//! when it comes back.
//!
//! Every machine describes its desktop as one bounding rectangle in its own
//! injection coordinate space (Windows: physical pixels of the virtual
//! screen; Linux/Wayland: compositor logical pixels). The controller tracks
//! a virtual cursor inside the receiver's rectangle and sends absolute
//! positions (ADR-0002), so the two machines never need to agree on DPI.
//!
//! Positions across the shared edge are mapped proportionally: leaving the
//! controller's right edge 25 % from the top enters the receiver's left edge
//! 25 % from the top, whatever the two resolutions are.

pub use mf_protocol::Side;
use mf_protocol::{Point, Rect};

/// Distance, in pixels, from the edge at which the pointer is placed when it
/// enters a screen. Not zero, so the arrival itself does not immediately
/// count as touching the edge again.
const ENTRY_INSET: i32 = 2;

/// Position along an edge as a fraction in `[0, 1]`.
fn fraction(rect: Rect, side: Side, p: Point) -> f64 {
    let (v, lo, len) = if side.is_horizontal() {
        (p.y, rect.y, rect.h)
    } else {
        (p.x, rect.x, rect.w)
    };
    if len <= 1 {
        return 0.5;
    }
    (f64::from(v - lo) / f64::from(len - 1)).clamp(0.0, 1.0)
}

/// The point just inside `rect`'s edge on `side`, `frac` of the way along it.
fn point_inside_edge(rect: Rect, side: Side, frac: f64) -> Point {
    let along = |lo: i32, len: i32| lo + (frac * f64::from((len - 1).max(0))).round() as i32;
    let inset = |len: i32| ENTRY_INSET.min((len - 1).max(0));
    match side {
        Side::Left => Point::new(rect.x + inset(rect.w), along(rect.y, rect.h)),
        Side::Right => Point::new(rect.right() - inset(rect.w), along(rect.y, rect.h)),
        Side::Above => Point::new(along(rect.x, rect.w), rect.y + inset(rect.h)),
        Side::Below => Point::new(along(rect.x, rect.w), rect.bottom() - inset(rect.h)),
    }
}

/// Where the pointer enters the peer's screen after leaving `local` at `at`
/// through the edge facing `peer_side`.
pub fn entry_point(local: Rect, peer_side: Side, at: Point, remote: Rect) -> Point {
    let frac = fraction(local, peer_side, at);
    point_inside_edge(remote, peer_side.opposite(), frac)
}

/// Where the pointer reappears locally after leaving the peer at `at`.
pub fn return_point(local: Rect, peer_side: Side, at: Point, remote: Rect) -> Point {
    let frac = fraction(remote, peer_side.opposite(), at);
    point_inside_edge(local, peer_side, frac)
}

/// Result of moving the virtual cursor on a peer's screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The cursor moved (or stayed, if clamped) to this position.
    Moved(Point),
    /// The cursor was pushed back across the edge facing the controller.
    Return(Point),
}

/// The controller's model of the pointer on a remote screen.
#[derive(Debug, Clone, Copy)]
pub struct RemoteCursor {
    x: f64,
    y: f64,
    remote: Rect,
    peer_side: Side,
}

impl RemoteCursor {
    pub fn new(entry: Point, remote: Rect, peer_side: Side) -> Self {
        Self {
            x: f64::from(entry.x),
            y: f64::from(entry.y),
            remote,
            peer_side,
        }
    }

    pub fn position(&self) -> Point {
        Point::new(self.x.round() as i32, self.y.round() as i32)
    }

    /// Apply a relative motion. Sub-pixel deltas accumulate.
    pub fn apply(&mut self, dx: f64, dy: f64) -> Step {
        let r = self.remote;
        let nx = self.x + dx;
        let ny = self.y + dy;
        let (left, right) = (f64::from(r.x), f64::from(r.right()));
        let (top, bottom) = (f64::from(r.y), f64::from(r.bottom()));
        // The edge facing the controller is the opposite of where the peer sits.
        let returned = match self.peer_side {
            Side::Right => nx < left,
            Side::Left => nx > right,
            Side::Below => ny < top,
            Side::Above => ny > bottom,
        };
        self.x = nx.clamp(left, right);
        self.y = ny.clamp(top, bottom);
        let p = self.position();
        if returned {
            Step::Return(p)
        } else {
            Step::Moved(p)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: Rect = Rect::new(0, 0, 1920, 1080);
    const PARROT: Rect = Rect::new(0, 0, 1366, 768);

    #[test]
    fn entry_maps_proportionally_across_resolutions() {
        // Leave Windows' right edge halfway down: enter Parrot's left edge halfway down.
        let e = entry_point(WIN, Side::Right, Point::new(1919, 540), PARROT);
        assert_eq!(e.x, ENTRY_INSET);
        assert!((383..=384).contains(&e.y), "{e:?}");
        // Top and bottom corners map to corners.
        assert_eq!(
            entry_point(WIN, Side::Right, Point::new(1919, 0), PARROT).y,
            0
        );
        assert_eq!(
            entry_point(WIN, Side::Right, Point::new(1919, 1079), PARROT).y,
            767
        );
    }

    #[test]
    fn vertical_layouts() {
        let e = entry_point(WIN, Side::Above, Point::new(960, 0), PARROT);
        assert_eq!(e.y, 767 - ENTRY_INSET);
        let back = return_point(WIN, Side::Above, Point::new(683, 767), PARROT);
        assert_eq!(back.y, ENTRY_INSET);
        assert!((959..=961).contains(&back.x), "{back:?}");
    }

    #[test]
    fn cursor_clamps_and_returns_through_facing_edge_only() {
        let entry = entry_point(WIN, Side::Right, Point::new(1919, 100), PARROT);
        let mut c = RemoteCursor::new(entry, PARROT, Side::Right);
        // Pushing against the far (right) edge clamps, never returns.
        assert_eq!(c.apply(5000.0, 0.0), Step::Moved(Point::new(1365, entry.y)));
        // Pushing past top clamps.
        assert!(matches!(c.apply(0.0, -5000.0), Step::Moved(p) if p.y == 0));
        // Crossing back over the left edge returns.
        assert!(matches!(c.apply(-5000.0, 0.0), Step::Return(p) if p.x == 0));
    }

    #[test]
    fn subpixel_motion_accumulates() {
        let mut c = RemoteCursor::new(Point::new(10, 10), PARROT, Side::Right);
        for _ in 0..4 {
            c.apply(0.25, 0.0);
        }
        assert_eq!(c.position(), Point::new(11, 10));
    }

    #[test]
    fn round_trip_returns_near_departure() {
        let leave = Point::new(1919, 700);
        let entry = entry_point(WIN, Side::Right, leave, PARROT);
        let back = return_point(WIN, Side::Right, entry, PARROT);
        assert_eq!(back.x, 1919 - ENTRY_INSET);
        assert!((back.y - 700).abs() <= 2, "{back:?}");
    }

    #[test]
    fn side_parse() {
        for s in [Side::Left, Side::Right, Side::Above, Side::Below] {
            assert_eq!(Side::parse(s.as_str()), Some(s));
            assert_eq!(s.opposite().opposite(), s);
        }
    }
}
