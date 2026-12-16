//! Input capture and injection backends.
//!
//! * **Injection** ([`Injector`]): apply input received from the controlling
//!   peer. Linux: kernel uinput devices. Windows: `SendInput`.
//! * **Capture** ([`CaptureEvent`]): take this machine's physical input when
//!   the pointer leaves through an edge that has a peer behind it. Linux:
//!   the XDG InputCapture portal (Wayland). Windows: low-level hooks.
//!
//! Both backends deliver captured input as relative motion plus key, button
//! and wheel transitions; the agent turns motion into absolute positions on
//! the peer's screen (`mf_input_core::layout`).

use mf_protocol::{HidUsage, MouseButton, Point, Rect, Side};

#[cfg(target_os = "linux")]
pub mod linux_capture;
#[cfg(target_os = "linux")]
pub mod linux_desktop;
#[cfg(target_os = "linux")]
pub mod uinput;
#[cfg(windows)]
pub mod windows_input;

/// Something the capture backend observed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CaptureEvent {
    /// The pointer was pushed through the edge facing `side` at `at` (local
    /// desktop coordinates). Local delivery of input is now suppressed; the
    /// agent must either take control of the peer or call `release`.
    Entered {
        side: Side,
        at: Point,
    },
    /// Relative pointer motion while captured.
    Motion {
        dx: f64,
        dy: f64,
    },
    Button {
        button: MouseButton,
        pressed: bool,
    },
    /// Wheel motion in 1/120 detent units; positive `dy` scrolls up (away
    /// from the user), positive `dx` scrolls right.
    Wheel {
        dx: i32,
        dy: i32,
    },
    Key {
        usage: HidUsage,
        pressed: bool,
    },
    /// The emergency hotkey (Ctrl+Alt+F12) was pressed while captured.
    Emergency,
    /// The system ended the capture on its own (e.g. the portal session
    /// was closed). Input is local again.
    Lost,
    Overflow,
}

#[cfg(any(target_os = "linux", windows))]
#[derive(Debug)]
pub(crate) struct Outbox {
    tx: tokio::sync::mpsc::Sender<CaptureEvent>,
    overflowed: std::sync::atomic::AtomicBool,
}

#[cfg(any(target_os = "linux", windows))]
impl Outbox {
    pub(crate) fn new(tx: tokio::sync::mpsc::Sender<CaptureEvent>) -> Self {
        Self {
            tx,
            overflowed: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub(crate) fn emit(&self, ev: CaptureEvent) {
        use std::sync::atomic::Ordering::Relaxed;
        if self.overflowed.load(Relaxed) {
            if self.tx.try_send(CaptureEvent::Overflow).is_err() {
                return;
            }
            self.overflowed.store(false, Relaxed);
        }
        if self.tx.try_send(ev).is_err() {
            self.overflowed.store(true, Relaxed);
        }
    }
}

#[cfg(all(test, any(target_os = "linux", windows)))]
mod outbox_tests {
    use super::*;

    fn key(u: u16) -> CaptureEvent {
        CaptureEvent::Key {
            usage: HidUsage(u),
            pressed: true,
        }
    }

    #[test]
    fn a_dropped_event_is_reported_before_the_next_one() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let out = Outbox::new(tx);
        for u in [1, 2, 3] {
            out.emit(key(u));
        }
        let mut got = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            got.push(ev);
        }
        out.emit(key(4));
        while let Ok(ev) = rx.try_recv() {
            got.push(ev);
        }
        assert_eq!(got, [key(1), key(2), CaptureEvent::Overflow, key(4)]);
    }
}

/// Applies input from a controlling peer to this machine.
pub trait Injector: Send {
    /// This machine's desktop in injection coordinates.
    fn desktop(&self) -> Rect;
    /// Update the desktop rectangle (topology changed).
    fn set_desktop(&mut self, rect: Rect);
    fn move_to(&mut self, p: Point) -> std::io::Result<()>;
    fn button(&mut self, button: MouseButton, pressed: bool) -> std::io::Result<()>;
    fn wheel(&mut self, dx: i32, dy: i32) -> std::io::Result<()>;
    fn key(&mut self, usage: HidUsage, pressed: bool) -> std::io::Result<()>;
}

/// Tracks Ctrl+Alt+F12 from captured key events.
#[derive(Debug, Default, Clone, Copy)]
pub struct EmergencyChord {
    ctrl: u8,
    alt: u8,
}

impl EmergencyChord {
    /// HID usage of F12.
    const F12: u16 = 0x45;

    /// Feed a key transition; returns true when the chord completes.
    pub fn feed(&mut self, usage: HidUsage, pressed: bool) -> bool {
        let bit = |u: HidUsage| -> u8 {
            match u {
                HidUsage::LEFT_CTRL | HidUsage::LEFT_ALT => 1,
                HidUsage::RIGHT_CTRL | HidUsage::RIGHT_ALT => 2,
                _ => 0,
            }
        };
        let set = |v: &mut u8, b: u8| {
            if pressed {
                *v |= b;
            } else {
                *v &= !b;
            }
        };
        match usage {
            HidUsage::LEFT_CTRL | HidUsage::RIGHT_CTRL => set(&mut self.ctrl, bit(usage)),
            HidUsage::LEFT_ALT | HidUsage::RIGHT_ALT => set(&mut self.alt, bit(usage)),
            HidUsage(Self::F12) => return pressed && self.ctrl != 0 && self.alt != 0,
            _ => {}
        }
        false
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emergency_chord() {
        let mut c = EmergencyChord::default();
        assert!(!c.feed(HidUsage(0x45), true));
        assert!(!c.feed(HidUsage::LEFT_CTRL, true));
        assert!(!c.feed(HidUsage(0x45), true));
        assert!(!c.feed(HidUsage::RIGHT_ALT, true));
        assert!(c.feed(HidUsage(0x45), true));
        assert!(!c.feed(HidUsage(0x45), false));
        c.feed(HidUsage::LEFT_CTRL, false);
        assert!(!c.feed(HidUsage(0x45), true));
    }
}
