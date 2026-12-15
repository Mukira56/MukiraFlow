//! Linux input injection through kernel uinput devices.
//!
//! Two virtual devices are created:
//!
//! * **pointer**: absolute X/Y (normalized 0..=65535 over the desktop
//!   rectangle), five buttons and high-resolution wheels. libinput treats a
//!   device with absolute axes and mouse buttons, but no touch or tool bits,
//!   as an absolute pointer (the same class as a virtual machine's tablet)
//!   and maps it over the whole desktop.
//! * **keyboard**: every key in the HID table (`mf_input_core::keymap`).
//!
//! Injection happens below the compositor, so it works on X11 and every
//! Wayland compositor. It needs write access to `/dev/uinput`, granted by a
//! udev rule (see `docs/BUILDING_LINUX.md`), never root.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;

use mf_input_core::keymap;
use mf_protocol::{HidUsage, MouseButton, Point, Rect};

use super::Injector;

const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_REL: u16 = 0x02;
const EV_ABS: u16 = 0x03;
const SYN_REPORT: u16 = 0;
const REL_HWHEEL: u16 = 0x06;
const REL_WHEEL: u16 = 0x08;
const REL_WHEEL_HI_RES: u16 = 0x0b;
const REL_HWHEEL_HI_RES: u16 = 0x0c;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const BTN_MIDDLE: u16 = 0x112;
const BTN_SIDE: u16 = 0x113;
const BTN_EXTRA: u16 = 0x114;
const BUS_VIRTUAL: u16 = 0x06;

/// Full scale of the absolute axes.
const ABS_MAX: i32 = 65535;

// ioctl request numbers: _IOW('U', nr, size) = 1<<30 | size<<16 | 'U'<<8 | nr.
const UI_DEV_CREATE: libc::c_ulong = 0x5501;
const UI_DEV_DESTROY: libc::c_ulong = 0x5502;
const UI_DEV_SETUP: libc::c_ulong = 0x405c_5503;
const UI_ABS_SETUP: libc::c_ulong = 0x401c_5504;
const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
const UI_SET_RELBIT: libc::c_ulong = 0x4004_5566;
const UI_SET_ABSBIT: libc::c_ulong = 0x4004_5567;

#[repr(C)]
struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
struct UinputSetup {
    id: InputId,
    name: [u8; 80],
    ff_effects_max: u32,
}

#[repr(C)]
struct InputAbsinfo {
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

#[repr(C)]
struct UinputAbsSetup {
    code: u16,
    absinfo: InputAbsinfo,
}

#[repr(C)]
struct InputEvent {
    time: libc::timeval,
    kind: u16,
    code: u16,
    value: i32,
}

const _: () = assert!(std::mem::size_of::<UinputSetup>() == 92);
const _: () = assert!(std::mem::size_of::<UinputAbsSetup>() == 28);
const _: () = assert!(std::mem::size_of::<InputEvent>() == 24);

/// One uinput virtual device. Destroyed on drop.
struct Device {
    file: File,
    batch: Vec<u8>,
}

impl Device {
    fn open() -> io::Result<Self> {
        let file = OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open("/dev/uinput")?;
        Ok(Self {
            file,
            batch: Vec::with_capacity(24 * 8),
        })
    }

    fn ioctl_int(&self, req: libc::c_ulong, arg: u16) -> io::Result<()> {
        // SAFETY: `fd` is an open uinput descriptor owned by `self.file`;
        // the UI_SET_*BIT requests take an int by value.
        let r = unsafe { libc::ioctl(self.file.as_raw_fd(), req, libc::c_int::from(arg)) };
        if r < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn ioctl_ptr<T>(&self, req: libc::c_ulong, arg: &T) -> io::Result<()> {
        // SAFETY: `req` is one of UI_DEV_SETUP / UI_ABS_SETUP whose argument
        // type matches `T` (sizes checked at compile time above); the kernel
        // only reads `size_of::<T>()` bytes from the valid reference.
        let r = unsafe { libc::ioctl(self.file.as_raw_fd(), req, arg as *const T) };
        if r < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn create(&self, name: &str, product: u16) -> io::Result<()> {
        let mut setup = UinputSetup {
            id: InputId {
                bustype: BUS_VIRTUAL,
                vendor: 0x4d46, // "MF"
                product,
                version: 1,
            },
            name: [0; 80],
            ff_effects_max: 0,
        };
        let n = name.len().min(79);
        setup.name[..n].copy_from_slice(&name.as_bytes()[..n]);
        self.ioctl_ptr(UI_DEV_SETUP, &setup)?;
        // SAFETY: valid uinput descriptor; UI_DEV_CREATE takes no argument.
        let r = unsafe { libc::ioctl(self.file.as_raw_fd(), UI_DEV_CREATE) };
        if r < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn push(&mut self, kind: u16, code: u16, value: i32) {
        let ev = InputEvent {
            time: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            kind,
            code,
            value,
        };
        // SAFETY: `InputEvent` is a plain `repr(C)` struct of integers with
        // no padding (24 bytes, asserted above); viewing it as bytes is sound.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                (&ev as *const InputEvent).cast::<u8>(),
                std::mem::size_of::<InputEvent>(),
            )
        };
        self.batch.extend_from_slice(bytes);
    }

    /// Terminate the batch with SYN_REPORT and write it in one syscall.
    fn flush(&mut self) -> io::Result<()> {
        self.push(EV_SYN, SYN_REPORT, 0);
        let r = self.file.write_all(&self.batch);
        self.batch.clear();
        r
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: valid uinput descriptor; UI_DEV_DESTROY takes no argument.
        // Failure only means the device was never created.
        let _ = unsafe { libc::ioctl(self.file.as_raw_fd(), UI_DEV_DESTROY) };
    }
}

/// Injects input through uinput.
pub struct UinputInjector {
    pointer: Device,
    keyboard: Device,
    desktop: Rect,
    /// Sub-detent wheel remainders (x, y).
    wheel_acc: (i32, i32),
    /// evdev key codes currently pressed (all mapped codes are < 256).
    keys_down: [u64; 4],
    /// Last absolute values written; the kernel keeps the same.
    last_abs: (i32, i32),
}

impl std::fmt::Debug for UinputInjector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UinputInjector")
            .field("desktop", &self.desktop)
            .finish_non_exhaustive()
    }
}

impl UinputInjector {
    pub fn new(desktop: Rect) -> io::Result<Self> {
        let pointer = Device::open()?;
        pointer.ioctl_int(UI_SET_EVBIT, EV_KEY)?;
        pointer.ioctl_int(UI_SET_EVBIT, EV_REL)?;
        pointer.ioctl_int(UI_SET_EVBIT, EV_ABS)?;
        for b in [BTN_LEFT, BTN_RIGHT, BTN_MIDDLE, BTN_SIDE, BTN_EXTRA] {
            pointer.ioctl_int(UI_SET_KEYBIT, b)?;
        }
        for r in [REL_WHEEL, REL_HWHEEL, REL_WHEEL_HI_RES, REL_HWHEEL_HI_RES] {
            pointer.ioctl_int(UI_SET_RELBIT, r)?;
        }
        for axis in [ABS_X, ABS_Y] {
            pointer.ioctl_int(UI_SET_ABSBIT, axis)?;
            pointer.ioctl_ptr(
                UI_ABS_SETUP,
                &UinputAbsSetup {
                    code: axis,
                    absinfo: InputAbsinfo {
                        value: 0,
                        minimum: 0,
                        maximum: ABS_MAX,
                        fuzz: 0,
                        flat: 0,
                        resolution: 0,
                    },
                },
            )?;
        }
        pointer.create("MukiraFlow virtual pointer", 1)?;

        let keyboard = Device::open()?;
        keyboard.ioctl_int(UI_SET_EVBIT, EV_KEY)?;
        for usage in 0x04..=0xE7u16 {
            if let Some(code) = keymap::hid_to_evdev(usage) {
                keyboard.ioctl_int(UI_SET_KEYBIT, code)?;
            }
        }
        keyboard.create("MukiraFlow virtual keyboard", 2)?;

        Ok(Self {
            pointer,
            keyboard,
            desktop,
            wheel_acc: (0, 0),
            keys_down: [0; 4],
            // Matches `absinfo.value` above.
            last_abs: (0, 0),
        })
    }
}

/// Map a desktop coordinate to the device's 0..=ABS_MAX range.
///
/// libinput scales an absolute axis as `pos = v * len / (ABS_MAX + 1)`
/// (`absinfo_scale_axis`), so this is its exact inverse; measured on KWin
/// to land on the requested pixel.
fn normalize(v: i32, lo: i32, len: i32) -> i32 {
    if len <= 0 {
        return 0;
    }
    let off = i64::from((v - lo).clamp(0, len - 1));
    let scaled = (off * i64::from(ABS_MAX + 1) + i64::from(len) / 2) / i64::from(len);
    scaled.clamp(0, i64::from(ABS_MAX)) as i32
}

/// Emit hi-res wheel units, and a legacy detent each time the accumulated
/// total crosses a multiple of 120. Applications that only read the legacy
/// axis would otherwise never scroll on smooth (sub-detent) wheels.
fn wheel_axis(dev: &mut Device, hi_res: u16, legacy: u16, v: i32, acc: &mut i32) {
    if v == 0 {
        return;
    }
    dev.push(EV_REL, hi_res, v);
    let detents = take_detents(acc, v);
    if detents != 0 {
        dev.push(EV_REL, legacy, detents);
    }
}

/// Add `v` (1/120 units) to `acc` and remove and return whole detents.
fn take_detents(acc: &mut i32, v: i32) -> i32 {
    *acc = acc.saturating_add(v);
    let detents = *acc / 120;
    *acc -= detents * 120;
    detents
}

impl Injector for UinputInjector {
    fn desktop(&self) -> Rect {
        self.desktop
    }

    fn set_desktop(&mut self, rect: Rect) {
        self.desktop = rect;
    }

    fn move_to(&mut self, p: Point) -> io::Result<()> {
        let d = self.desktop;
        let (x, y) = (normalize(p.x, d.x, d.w), normalize(p.y, d.y, d.h));
        // The kernel drops an absolute event equal to the axis's current
        // value. Our value can be stale (the physical mouse moved the
        // cursor since), so when repeating a value, write a neighbour first:
        // both land in the same frame and the compositor sees the final one.
        for (code, v, last) in [(ABS_X, x, self.last_abs.0), (ABS_Y, y, self.last_abs.1)] {
            if v == last {
                self.pointer
                    .push(EV_ABS, code, if v == ABS_MAX { v - 1 } else { v + 1 });
            }
            self.pointer.push(EV_ABS, code, v);
        }
        self.last_abs = (x, y);
        self.pointer.flush()
    }

    fn button(&mut self, button: MouseButton, pressed: bool) -> io::Result<()> {
        let code = match button {
            MouseButton::Left => BTN_LEFT,
            MouseButton::Right => BTN_RIGHT,
            MouseButton::Middle => BTN_MIDDLE,
            MouseButton::Back => BTN_SIDE,
            MouseButton::Forward => BTN_EXTRA,
        };
        self.pointer.push(EV_KEY, code, i32::from(pressed));
        self.pointer.flush()
    }

    fn wheel(&mut self, dx: i32, dy: i32) -> io::Result<()> {
        let (ax, ay) = &mut self.wheel_acc;
        wheel_axis(&mut self.pointer, REL_WHEEL_HI_RES, REL_WHEEL, dy, ay);
        wheel_axis(&mut self.pointer, REL_HWHEEL_HI_RES, REL_HWHEEL, dx, ax);
        self.pointer.flush()
    }

    fn key(&mut self, usage: HidUsage, pressed: bool) -> io::Result<()> {
        let Some(code) = keymap::hid_to_evdev(usage.0) else {
            return Ok(());
        };
        // evdev values: 0 release, 1 press, 2 auto-repeat. A press of a key
        // that is already down is the controller's auto-repeat.
        let (word, bit) = (usize::from(code / 64) % 4, 1u64 << (code % 64));
        let was_down = self.keys_down[word] & bit != 0;
        let value = match (pressed, was_down) {
            (true, true) => 2,
            (true, false) => {
                self.keys_down[word] |= bit;
                1
            }
            (false, _) => {
                self.keys_down[word] &= !bit;
                0
            }
        };
        self.keyboard.push(EV_KEY, code, value);
        self.keyboard.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_covers_full_range() {
        // libinput's forward mapping, truncated as KWin's cursor reports it
        // after rounding: every pixel must map back to itself.
        let back = |v: i32, len: i32| (f64::from(v) * f64::from(len) / 65536.0).round() as i32;
        for len in [1029, 1366, 1829, 2560] {
            for px in [0, 1, len / 2, len - 2, len - 1] {
                assert_eq!(back(normalize(px, 0, len), len), px, "len {len} px {px}");
            }
        }
        assert_eq!(normalize(-10, 0, 1366), 0);
        assert!(normalize(5000, 0, 1366) <= ABS_MAX);
        assert_eq!(normalize(100, 100, 1), 0);
    }

    #[test]
    fn smooth_wheel_accumulates_into_detents() {
        let mut acc = 0;
        let got: Vec<i32> = [30, 30, 30, 30, 30, -60, -100, 240]
            .iter()
            .map(|v| take_detents(&mut acc, *v))
            .collect();
        // 4x30 = one detent; 30-60-100 = -130 -> one detent down, -10 left;
        // -10+240 = 230 -> one detent up, 110 left.
        assert_eq!(got, vec![0, 0, 0, 1, 0, 0, -1, 1]);
        assert_eq!(acc, 110);
    }
}
