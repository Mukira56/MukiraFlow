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
    fn button_bits_are_distinct() {
        let mut seen = 0u8;
        for b in MouseButton::ALL {
            assert_eq!(seen & (1 << b.bit()), 0);
            seen |= 1 << b.bit();
        }
    }
}
