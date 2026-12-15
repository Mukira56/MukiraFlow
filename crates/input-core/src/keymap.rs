//! Key identity translation between the wire format (USB HID usages, page
//! 0x07) and the native key codes of each platform.
//!
//! * Linux: evdev `KEY_*` codes, following the kernel's own HID table
//!   (`drivers/hid/hid-input.c`, `hid_keyboard[]`).
//! * Windows: PC/AT scan code set 1 plus the `E0` "extended" flag, which is
//!   what `KBDLLHOOKSTRUCT` reports and what `SendInput` with
//!   `KEYEVENTF_SCANCODE` consumes.
//!
//! Keys travel as *positions*, not characters: the receiving machine applies
//! its own keyboard layout, exactly as if the keyboard were plugged into it.

/// `(HID usage, evdev code)` for every key MukiraFlow forwards.
const HID_EVDEV: &[(u16, u16)] = &[
    // Letters a..z
    (0x04, 30),
    (0x05, 48),
    (0x06, 46),
    (0x07, 32),
    (0x08, 18),
    (0x09, 33),
    (0x0A, 34),
    (0x0B, 35),
    (0x0C, 23),
    (0x0D, 36),
    (0x0E, 37),
    (0x0F, 38),
    (0x10, 50),
    (0x11, 49),
    (0x12, 24),
    (0x13, 25),
    (0x14, 16),
    (0x15, 19),
    (0x16, 31),
    (0x17, 20),
    (0x18, 22),
    (0x19, 47),
    (0x1A, 17),
    (0x1B, 45),
    (0x1C, 21),
    (0x1D, 44),
    // Digits 1..9, 0
    (0x1E, 2),
    (0x1F, 3),
    (0x20, 4),
    (0x21, 5),
    (0x22, 6),
    (0x23, 7),
    (0x24, 8),
    (0x25, 9),
    (0x26, 10),
    (0x27, 11),
    // Enter, Esc, Backspace, Tab, Space
    (0x28, 28),
    (0x29, 1),
    (0x2A, 14),
    (0x2B, 15),
    (0x2C, 57),
    // - = [ ] \ (non-US #) ; ' ` , . /
    (0x2D, 12),
    (0x2E, 13),
    (0x2F, 26),
    (0x30, 27),
    (0x31, 43),
    (0x33, 39),
    (0x34, 40),
    (0x35, 41),
    (0x36, 51),
    (0x37, 52),
    (0x38, 53),
    // Caps Lock, F1..F12
    (0x39, 58),
    (0x3A, 59),
    (0x3B, 60),
    (0x3C, 61),
    (0x3D, 62),
    (0x3E, 63),
    (0x3F, 64),
    (0x40, 65),
    (0x41, 66),
    (0x42, 67),
    (0x43, 68),
    (0x44, 87),
    (0x45, 88),
    // Print Screen, Scroll Lock, Pause
    (0x46, 99),
    (0x47, 70),
    (0x48, 119),
    // Insert, Home, Page Up, Delete, End, Page Down
    (0x49, 110),
    (0x4A, 102),
    (0x4B, 104),
    (0x4C, 111),
    (0x4D, 107),
    (0x4E, 109),
    // Right, Left, Down, Up
    (0x4F, 106),
    (0x50, 105),
    (0x51, 108),
    (0x52, 103),
    // Num Lock and keypad
    (0x53, 69),
    (0x54, 98),
    (0x55, 55),
    (0x56, 74),
    (0x57, 78),
    (0x58, 96),
    (0x59, 79),
    (0x5A, 80),
    (0x5B, 81),
    (0x5C, 75),
    (0x5D, 76),
    (0x5E, 77),
    (0x5F, 71),
    (0x60, 72),
    (0x61, 73),
    (0x62, 82),
    (0x63, 83),
    // Non-US \ (102nd key), Menu/Application
    (0x64, 86),
    (0x65, 127),
    // F13..F24
    (0x68, 183),
    (0x69, 184),
    (0x6A, 185),
    (0x6B, 186),
    (0x6C, 187),
    (0x6D, 188),
    (0x6E, 189),
    (0x6F, 190),
    (0x70, 191),
    (0x71, 192),
    (0x72, 193),
    (0x73, 194),
    // Mute, Volume Up, Volume Down
    (0x7F, 113),
    (0x80, 115),
    (0x81, 114),
    // Japanese / Korean keys
    (0x87, 89),
    (0x88, 93),
    (0x89, 124),
    (0x8A, 92),
    (0x8B, 94),
    (0x90, 122),
    (0x91, 123),
    // Modifiers
    (0xE0, 29),
    (0xE1, 42),
    (0xE2, 56),
    (0xE3, 125),
    (0xE4, 97),
    (0xE5, 54),
    (0xE6, 100),
    (0xE7, 126),
];

/// Windows set-1 scan codes for keys whose code differs from the evdev
/// code, or that carry the `E0` prefix. `(evdev, scan, extended)`.
///
/// For evdev codes 1..=88 without an entry here the set-1 scan code equals
/// the evdev code (the kernel numbered those keys after set 1).
const EVDEV_WIN_SPECIAL: &[(u16, u16, bool)] = &[
    (96, 0x1C, true),   // keypad Enter
    (97, 0x1D, true),   // Right Ctrl
    (98, 0x35, true),   // keypad /
    (99, 0x37, true),   // Print Screen
    (100, 0x38, true),  // Right Alt / AltGr
    (102, 0x47, true),  // Home
    (103, 0x48, true),  // Up
    (104, 0x49, true),  // Page Up
    (105, 0x4B, true),  // Left
    (106, 0x4D, true),  // Right
    (107, 0x4F, true),  // End
    (108, 0x50, true),  // Down
    (109, 0x51, true),  // Page Down
    (110, 0x52, true),  // Insert
    (111, 0x53, true),  // Delete
    (113, 0x20, true),  // Mute
    (114, 0x2E, true),  // Volume Down
    (115, 0x30, true),  // Volume Up
    (119, 0x45, false), // Pause (sent by virtual-key code on Windows; see `WinKey`)
    (125, 0x5B, true),  // Left Windows
    (126, 0x5C, true),  // Right Windows
    (127, 0x5D, true),  // Menu / Application
    (183, 0x64, false), // F13
    (184, 0x65, false),
    (185, 0x66, false),
    (186, 0x67, false),
    (187, 0x68, false),
    (188, 0x69, false),
    (189, 0x6A, false),
    (190, 0x6B, false),
    (191, 0x6C, false),
    (192, 0x6D, false),
    (193, 0x6E, false),
    (194, 0x76, false), // F24
    (89, 0x73, false),  // Ro
    (93, 0x70, false),  // Katakana/Hiragana
    (124, 0x7D, false), // Yen
    (92, 0x79, false),  // Henkan
    (94, 0x7B, false),  // Muhenkan
    (122, 0x72, false), // Hangeul
    (123, 0x71, false), // Hanja
];

/// evdev code of Num Lock. On Windows its scan code (0x45) collides with
/// Pause; the two are told apart by the extended flag, inverted relative to
/// what one would expect (Num Lock is reported *with* E0 by the LL hook).
const EVDEV_NUMLOCK: u16 = 69;
const EVDEV_PAUSE: u16 = 119;

pub fn hid_to_evdev(usage: u16) -> Option<u16> {
    HID_EVDEV.iter().find(|(h, _)| *h == usage).map(|(_, e)| *e)
}

pub fn evdev_to_hid(code: u16) -> Option<u16> {
    HID_EVDEV.iter().find(|(_, e)| *e == code).map(|(h, _)| *h)
}

/// A key as Windows identifies it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WinKey {
    /// Set-1 scan code and the `E0` extended flag.
    Scan {
        scan: u16,
        extended: bool,
    },
    /// Keys that `SendInput` only handles reliably by virtual-key code.
    Pause,
    NumLock,
}

fn evdev_to_win(code: u16) -> Option<WinKey> {
    match code {
        EVDEV_PAUSE => return Some(WinKey::Pause),
        EVDEV_NUMLOCK => return Some(WinKey::NumLock),
        _ => {}
    }
    if let Some((_, scan, extended)) = EVDEV_WIN_SPECIAL.iter().find(|(e, _, _)| *e == code) {
        return Some(WinKey::Scan {
            scan: *scan,
            extended: *extended,
        });
    }
    (1..=88).contains(&code).then_some(WinKey::Scan {
        scan: code,
        extended: false,
    })
}

fn win_to_evdev(key: WinKey) -> Option<u16> {
    match key {
        WinKey::Pause => Some(EVDEV_PAUSE),
        WinKey::NumLock => Some(EVDEV_NUMLOCK),
        WinKey::Scan { scan, extended } => {
            if let Some((e, _, _)) = EVDEV_WIN_SPECIAL
                .iter()
                .find(|(e, s, x)| *s == scan && *x == extended && *e != EVDEV_PAUSE)
            {
                return Some(*e);
            }
            (!extended && (1..=88).contains(&scan)).then_some(scan)
        }
    }
}

pub fn hid_to_win(usage: u16) -> Option<WinKey> {
    hid_to_evdev(usage).and_then(evdev_to_win)
}

pub fn win_to_hid(key: WinKey) -> Option<u16> {
    win_to_evdev(key).and_then(evdev_to_hid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_have_no_duplicates() {
        for (i, (h, e)) in HID_EVDEV.iter().enumerate() {
            for (h2, e2) in &HID_EVDEV[i + 1..] {
                assert_ne!(h, h2, "duplicate HID usage {h:#x}");
                assert_ne!(e, e2, "duplicate evdev code {e}");
            }
        }
    }

    #[test]
    fn every_hid_usage_is_valid_and_round_trips() {
        for (h, e) in HID_EVDEV {
            assert!(mf_protocol::HidUsage(*h).is_valid(), "{h:#x}");
            assert_eq!(evdev_to_hid(*e), Some(*h));
            assert_eq!(hid_to_evdev(*h), Some(*e));
            let w = hid_to_win(*h).unwrap_or_else(|| panic!("no Windows key for {h:#x}"));
            assert_eq!(win_to_hid(w), Some(*h), "{h:#x} via {w:?}");
        }
    }

    #[test]
    fn known_windows_scan_codes() {
        // 'A'
        assert_eq!(
            hid_to_win(0x04),
            Some(WinKey::Scan {
                scan: 0x1E,
                extended: false
            })
        );
        // Right Alt (AltGr) is E0 38, Left Alt is 38.
        assert_eq!(
            hid_to_win(0xE6),
            Some(WinKey::Scan {
                scan: 0x38,
                extended: true
            })
        );
        assert_eq!(
            hid_to_win(0xE2),
            Some(WinKey::Scan {
                scan: 0x38,
                extended: false
            })
        );
        // Keypad 8 (48) vs Up arrow (E0 48)
        assert_eq!(
            win_to_hid(WinKey::Scan {
                scan: 0x48,
                extended: false
            }),
            Some(0x60)
        );
        assert_eq!(
            win_to_hid(WinKey::Scan {
                scan: 0x48,
                extended: true
            }),
            Some(0x52)
        );
        assert_eq!(hid_to_win(0x48), Some(WinKey::Pause));
        assert_eq!(hid_to_win(0x53), Some(WinKey::NumLock));
    }
}
