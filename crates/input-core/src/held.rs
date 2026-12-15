//! Held-input tracking.
//!
//! Both sides of a session track what is held down. The receiver tracks what
//! it has *injected*, so that whatever happens to the connection it can
//! release exactly those keys and buttons and nothing else.

use mf_protocol::{HidUsage, InputEvent, MouseButton, Point};

/// What applying an event did to the held state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    Pressed,
    /// Key-down for a key already held: OS auto-repeat. Must be forwarded.
    Repeat,
    Released,
    /// Release of something not held. Harmless; callers may drop it.
    SpuriousRelease,
    /// Event does not change held state (wheel, release-all marker).
    Stateless,
}

/// A 256-bit set over HID usages plus a 5-bit button mask. 33 bytes, `Copy`,
/// no allocation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeldInput {
    keys: [u64; 4],
    buttons: u8,
}

impl HeldInput {
    pub fn is_empty(&self) -> bool {
        self.buttons == 0 && self.keys.iter().all(|w| *w == 0)
    }

    pub fn is_key_held(&self, usage: HidUsage) -> bool {
        let Some((w, bit)) = Self::slot(usage) else {
            return false;
        };
        self.keys[w] & bit != 0
    }

    pub fn is_button_held(&self, button: MouseButton) -> bool {
        self.buttons & (1 << button.bit()) != 0
    }

    pub fn held_key_count(&self) -> u32 {
        self.keys.iter().map(|w| w.count_ones()).sum()
    }

    /// Update state for `event`. Events must already be validated; an
    /// out-of-range key usage is reported as `Stateless` and not tracked.
    pub fn apply(&mut self, event: &InputEvent) -> Transition {
        match *event {
            InputEvent::Key { usage, pressed } => {
                let Some((w, bit)) = Self::slot(usage) else {
                    return Transition::Stateless;
                };
                Self::flip(&mut self.keys[w], bit, pressed)
            }
            InputEvent::Button {
                button, pressed, ..
            } => Self::flip(&mut self.buttons, 1 << button.bit(), pressed),
            InputEvent::Wheel { .. } => Transition::Stateless,
            InputEvent::ReleaseAll => Transition::Stateless,
        }
    }

    /// Clear all state and return the release events that undo it, in safe
    /// order: buttons first (ends drags), then ordinary keys, then modifiers
    /// last (so releasing never completes an unintended shortcut).
    ///
    /// Button releases are reported at `at`, typically the last known cursor
    /// position.
    pub fn drain_releases(&mut self, at: Point) -> ReleaseIter {
        let snapshot = *self;
        *self = HeldInput::default();
        ReleaseIter {
            held: snapshot,
            at,
            phase: Phase::Buttons(0),
        }
    }

    fn slot(usage: HidUsage) -> Option<(usize, u64)> {
        let u = usize::from(usage.0);
        (u < 256).then(|| (u / 64, 1u64 << (u % 64)))
    }

    fn flip<T>(word: &mut T, bit: T, pressed: bool) -> Transition
    where
        T: Copy
            + PartialEq
            + Default
            + std::ops::BitAnd<Output = T>
            + std::ops::BitOrAssign
            + std::ops::BitAndAssign
            + std::ops::Not<Output = T>,
    {
        let was = (*word & bit) != T::default();
        match (pressed, was) {
            (true, false) => {
                *word |= bit;
                Transition::Pressed
            }
            (true, true) => Transition::Repeat,
            (false, true) => {
                *word &= !bit;
                Transition::Released
            }
            (false, false) => Transition::SpuriousRelease,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Phase {
    Buttons(u8),
    Keys(u16),
    Modifiers(u16),
    Done,
}

/// Iterator over the release events produced by [`HeldInput::drain_releases`].
#[derive(Debug, Clone)]
pub struct ReleaseIter {
    held: HeldInput,
    at: Point,
    phase: Phase,
}

impl Iterator for ReleaseIter {
    type Item = InputEvent;

    fn next(&mut self) -> Option<InputEvent> {
        loop {
            match self.phase {
                Phase::Buttons(i) => {
                    let Some(&button) = MouseButton::ALL.get(usize::from(i)) else {
                        self.phase = Phase::Keys(0);
                        continue;
                    };
                    self.phase = Phase::Buttons(i + 1);
                    if self.held.is_button_held(button) {
                        return Some(InputEvent::Button {
                            button,
                            pressed: false,
                            at: self.at,
                        });
                    }
                }
                Phase::Keys(u) | Phase::Modifiers(u) => {
                    let modifiers = matches!(self.phase, Phase::Modifiers(_));
                    if u > 0xFF {
                        self.phase = if modifiers {
                            Phase::Done
                        } else {
                            Phase::Modifiers(0)
                        };
                        continue;
                    }
                    self.phase = if modifiers {
                        Phase::Modifiers(u + 1)
                    } else {
                        Phase::Keys(u + 1)
                    };
                    let usage = HidUsage(u);
                    if usage.is_modifier() == modifiers && self.held.is_key_held(usage) {
                        return Some(InputEvent::Key {
                            usage,
                            pressed: false,
                        });
                    }
                }
                Phase::Done => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(u: u16, pressed: bool) -> InputEvent {
        InputEvent::Key {
            usage: HidUsage(u),
            pressed,
        }
    }

    fn button(b: MouseButton, pressed: bool) -> InputEvent {
        InputEvent::Button {
            button: b,
            pressed,
            at: Point::default(),
        }
    }

    #[test]
    fn press_repeat_release() {
        let mut h = HeldInput::default();
        assert_eq!(h.apply(&key(0x04, true)), Transition::Pressed);
        assert_eq!(h.apply(&key(0x04, true)), Transition::Repeat);
        assert!(h.is_key_held(HidUsage(0x04)));
        assert_eq!(h.apply(&key(0x04, false)), Transition::Released);
        assert_eq!(h.apply(&key(0x04, false)), Transition::SpuriousRelease);
        assert!(h.is_empty());
    }

    #[test]
    fn buttons_tracked_independently() {
        let mut h = HeldInput::default();
        h.apply(&button(MouseButton::Left, true));
        h.apply(&button(MouseButton::Right, true));
        h.apply(&button(MouseButton::Left, false));
        assert!(!h.is_button_held(MouseButton::Left));
        assert!(h.is_button_held(MouseButton::Right));
    }

    #[test]
    fn drain_releases_in_safe_order_and_clears() {
        let mut h = HeldInput::default();
        // Ctrl+Shift held, 'c' held, left button dragging.
        h.apply(&key(HidUsage::LEFT_CTRL.0, true));
        h.apply(&key(HidUsage::LEFT_SHIFT.0, true));
        h.apply(&key(0x06, true));
        h.apply(&button(MouseButton::Left, true));

        let at = Point::new(10, 20);
        let releases: Vec<_> = h.drain_releases(at).collect();
        assert_eq!(
            releases,
            vec![
                InputEvent::Button {
                    button: MouseButton::Left,
                    pressed: false,
                    at
                },
                key(0x06, false),
                key(HidUsage::LEFT_CTRL.0, false),
                key(HidUsage::LEFT_SHIFT.0, false),
            ]
        );
        assert!(h.is_empty());
        assert_eq!(h.drain_releases(at).count(), 0);
    }

    #[test]
    fn wheel_and_release_all_are_stateless() {
        let mut h = HeldInput::default();
        assert_eq!(
            h.apply(&InputEvent::Wheel { dx: 0, dy: 120 }),
            Transition::Stateless
        );
        assert_eq!(h.apply(&InputEvent::ReleaseAll), Transition::Stateless);
        assert!(h.is_empty());
    }

    #[test]
    fn out_of_range_usage_not_tracked() {
        let mut h = HeldInput::default();
        assert_eq!(h.apply(&key(0x1FF, true)), Transition::Stateless);
        assert!(h.is_empty());
    }

    mod prop {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            /// After any sequence of events, draining releases exactly the
            /// held set, and re-applying those releases leaves nothing held.
            #[test]
            fn drain_releases_everything_held(
                events in proptest::collection::vec((0u16..=0xFF, any::<bool>()), 0..200)
            ) {
                let mut h = HeldInput::default();
                for (u, p) in &events {
                    h.apply(&key(*u, *p));
                }
                let expected = h.held_key_count() as usize;
                let mut replay = h;
                let releases: Vec<_> = h.drain_releases(Point::default()).collect();
                prop_assert_eq!(releases.len(), expected);
                for r in &releases {
                    prop_assert_eq!(replay.apply(r), Transition::Released);
                }
                prop_assert!(replay.is_empty());
                prop_assert!(h.is_empty());
            }
        }
    }
}
