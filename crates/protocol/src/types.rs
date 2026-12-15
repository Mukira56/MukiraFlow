//! Primitive wire types shared by all messages.

use serde::{Deserialize, Serialize};

/// Ownership epoch. A controller allocates a fresh epoch for every grant of
/// control to a peer; the receiver discards any input tagged with another
/// epoch. This makes events from a previous control session harmless even if
/// they are delayed or duplicated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Epoch(pub u32);

impl Epoch {
    /// Next epoch, skipping 0 (reserved for "no epoch").
    #[must_use]
    pub fn next(self) -> Epoch {
        match self.0.wrapping_add(1) {
            0 => Epoch(1),
            n => Epoch(n),
        }
    }
}

/// Sequence number within an epoch. One counter is shared by the input stream
/// and the motion datagrams so the receiver can order them relative to each
/// other (see `docs/NETWORK_PROTOCOL.md`, "Ordering between channels").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Seq(pub u32);

/// A position in the *receiver's* virtual-desktop coordinate space, in
/// physical pixels. The controller computes it from the receiver's advertised
/// screen topology.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// An axis-aligned rectangle: a machine's desktop bounding box in its own
/// injection coordinate space (Windows: physical pixels of the virtual
/// screen; Linux: compositor logical pixels).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    /// Largest accepted dimension: beyond any real desktop, small enough
    /// that edge arithmetic cannot overflow.
    pub const MAX_DIM: i32 = 1 << 16;

    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// Last column inside the rectangle.
    pub const fn right(&self) -> i32 {
        self.x + self.w - 1
    }

    /// Last row inside the rectangle.
    pub const fn bottom(&self) -> i32 {
        self.y + self.h - 1
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x <= self.right() && p.y >= self.y && p.y <= self.bottom()
    }

    /// Semantic validation applied after decoding untrusted input.
    pub fn validate(&self) -> Result<(), &'static str> {
        let ok_dim = |v: i32| (1..=Self::MAX_DIM).contains(&v);
        let ok_pos = |v: i32| (-Self::MAX_DIM..=Self::MAX_DIM).contains(&v);
        if ok_dim(self.w) && ok_dim(self.h) && ok_pos(self.x) && ok_pos(self.y) {
            Ok(())
        } else {
            Err("screen rectangle out of range")
        }
    }
}

/// Where a peer's screen sits relative to this machine's screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
}

impl Side {
    pub const ALL: [Side; 4] = [Side::Left, Side::Right, Side::Above, Side::Below];

    pub fn opposite(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
            Side::Above => Side::Below,
            Side::Below => Side::Above,
        }
    }

    pub fn parse(s: &str) -> Option<Side> {
        match s.trim().to_ascii_lowercase().as_str() {
            "left" | "l" => Some(Side::Left),
            "right" | "r" => Some(Side::Right),
            "above" | "top" | "up" | "a" => Some(Side::Above),
            "below" | "bottom" | "down" | "b" => Some(Side::Below),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
            Side::Above => "above",
            Side::Below => "below",
        }
    }

    pub fn is_horizontal(self) -> bool {
        matches!(self, Side::Left | Side::Right)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

impl MouseButton {
    pub const ALL: [MouseButton; 5] = [
        MouseButton::Left,
        MouseButton::Right,
        MouseButton::Middle,
        MouseButton::Back,
        MouseButton::Forward,
    ];

    /// Bit position used by state trackers.
    pub const fn bit(self) -> u8 {
        match self {
            MouseButton::Left => 0,
            MouseButton::Right => 1,
            MouseButton::Middle => 2,
            MouseButton::Back => 3,
            MouseButton::Forward => 4,
        }
    }
}

/// A key identified by its USB HID usage ID on the Keyboard/Keypad page (0x07).
///
/// HID usages are the platform-neutral key identity: Windows scan codes and
/// Linux evdev `KEY_*` codes both have published mappings to them. Valid
/// values are `0x04..=0xE7`; everything else is rejected by [`HidUsage::is_valid`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct HidUsage(pub u16);

impl HidUsage {
    pub const LEFT_CTRL: HidUsage = HidUsage(0xE0);
    pub const LEFT_SHIFT: HidUsage = HidUsage(0xE1);
    pub const LEFT_ALT: HidUsage = HidUsage(0xE2);
    pub const LEFT_GUI: HidUsage = HidUsage(0xE3);
    pub const RIGHT_CTRL: HidUsage = HidUsage(0xE4);
    pub const RIGHT_SHIFT: HidUsage = HidUsage(0xE5);
    pub const RIGHT_ALT: HidUsage = HidUsage(0xE6);
    pub const RIGHT_GUI: HidUsage = HidUsage(0xE7);

    pub const fn is_valid(self) -> bool {
        self.0 >= 0x04 && self.0 <= 0xE7
    }

    pub const fn is_modifier(self) -> bool {
        self.0 >= 0xE0 && self.0 <= 0xE7
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_next_skips_zero() {
        assert_eq!(Epoch(u32::MAX).next(), Epoch(1));
        assert_eq!(Epoch(0).next(), Epoch(1));
        assert_eq!(Epoch(7).next(), Epoch(8));
    }

    #[test]
    fn hid_validity_and_modifiers() {
        assert!(!HidUsage(0x00).is_valid());
        assert!(!HidUsage(0x03).is_valid());
        assert!(HidUsage(0x04).is_valid()); // 'a'
        assert!(HidUsage::RIGHT_GUI.is_valid());
        assert!(!HidUsage(0xE8).is_valid());
        assert!(HidUsage::LEFT_SHIFT.is_modifier());
        assert!(!HidUsage(0x29).is_modifier()); // Escape
    }

    #[test]
    fn side_parse_roundtrip() {
        for s in Side::ALL {
            assert_eq!(Side::parse(s.as_str()), Some(s));
            assert_eq!(s.opposite().opposite(), s);
        }
        assert_eq!(Side::parse(" Top "), Some(Side::Above));
        assert_eq!(Side::parse("sideways"), None);
    }

    #[test]
    fn rect_validation_and_edges() {
        let r = Rect::new(0, 0, 1920, 1080);
        assert!(r.validate().is_ok());
        assert_eq!((r.right(), r.bottom()), (1919, 1079));
        assert!(r.contains(Point::new(1919, 0)) && !r.contains(Point::new(1920, 0)));
        assert!(Rect::new(0, 0, 0, 1080).validate().is_err());
        assert!(Rect::new(i32::MIN, 0, 10, 10).validate().is_err());
        assert!(Rect::new(0, 0, i32::MAX, 10).validate().is_err());
    }

    #[test]
    fn button_bits_are_distinct() {
        let mut seen = 0u8;
        for b in MouseButton::ALL {
            assert_eq!(seen & (1 << b.bit()), 0);
            seen |= 1 << b.bit();
        }
    }
}
