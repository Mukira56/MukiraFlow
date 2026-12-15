//! Windows input capture (low-level hooks) and injection (`SendInput`).
//!
//! **Capture.** A dedicated thread installs `WH_MOUSE_LL` and
//! `WH_KEYBOARD_LL` and runs a message loop (hooks are called on the
//! installing thread's loop). In *local* mode the hooks only watch for the
//! pointer touching an edge that has a peer behind it. In *captured* mode
//! they swallow every physical event (return 1) and forward it: the cursor is
//! parked at the centre of the virtual screen, and each hook call's position
//! minus that centre is the motion delta (this keeps Windows' own pointer
//! acceleration, so the remote cursor feels like the local one).
//!
//! Hook callbacks never block: events are handed over with `try_send` on a
//! bounded channel. Windows removes hooks whose callbacks exceed
//! `LowLevelHooksTimeout`, so nothing slow may happen here.
//!
//! Keys that were already down when capture began keep their key-up local,
//! so a modifier held while crossing the edge is never left stuck on this
//! machine. Crossing is refused while a mouse button is held (no drags
//! across machines yet).
//!
//! **Injection** uses `SendInput` with scan codes (layout independent) and
//! absolute coordinates over the virtual desktop. Limitation: a process at
//! Medium integrity cannot inject into elevated windows or the secure
//! desktop (UIPI); see `docs/ARCHITECTURE.md` §6.

use std::cell::RefCell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use mf_input_core::keymap::{self, WinKey};
use mf_protocol::{HidUsage, MouseButton, Point, Rect, Side};
use tokio::sync::mpsc;
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK,
    MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, SendInput, VK_NUMLOCK,
    VK_PAUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetCursorPos, GetMessageW, GetSystemMetrics, KBDLLHOOKSTRUCT, LLKHF_EXTENDED,
    LLKHF_INJECTED, LLKHF_UP, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, PostThreadMessageW,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SetCursorPos,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_XBUTTONDOWN,
    WM_XBUTTONUP,
};

use super::{CaptureEvent, EmergencyChord, Injector};

/// The virtual screen (all monitors' bounding box) in physical pixels. The
/// process must be per-monitor DPI aware (the agent sets this at start-up).
pub fn virtual_desktop() -> Rect {
    // SAFETY: GetSystemMetrics has no preconditions.
    unsafe {
        Rect::new(
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        )
    }
}

// ---------------------------------------------------------------- capture

const MSG_RELEASE: u32 = WM_APP + 1;

/// Shared between the hook thread and the rest of the agent.
static EVENTS: OnceLock<mpsc::Sender<CaptureEvent>> = OnceLock::new();
/// Bit per `Side` that has a connected peer (see `side_bit`).
static ACTIVE_SIDES: AtomicU8 = AtomicU8::new(0);
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);

fn side_bit(s: Side) -> u8 {
    match s {
        Side::Left => 1,
        Side::Right => 2,
        Side::Above => 4,
        Side::Below => 8,
    }
}

#[derive(Debug, Default)]
struct HookState {
    captured: bool,
    anchor: (i32, i32),
    /// Mouse buttons physically held while local (bitmask).
    local_buttons: u8,
    /// Virtual keys physically down while local; their key-up stays local.
    local_keys: [u64; 4],
    chord: EmergencyChord,
}

impl HookState {
    fn key_bit(vk: u32) -> Option<(usize, u64)> {
        let vk = vk as usize;
        (vk < 256).then(|| (vk / 64, 1u64 << (vk % 64)))
    }
}

thread_local! {
    static STATE: RefCell<HookState> = RefCell::new(HookState::default());
}

fn emit(ev: CaptureEvent) {
    if let Some(tx) = EVENTS.get() {
        // Never block in a hook. A full queue means the agent is stalled;
        // dropping is safer than freezing every mouse on the system.
        let _ = tx.try_send(ev);
    }
}

fn centre(d: Rect) -> (i32, i32) {
    (d.x + d.w / 2, d.y + d.h / 2)
}

/// Which edge (if any) with an active peer the point touches.
fn touching_edge(d: Rect, x: i32, y: i32) -> Option<Side> {
    let active = ACTIVE_SIDES.load(Ordering::Relaxed);
    let candidates = [
        (Side::Left, x <= d.x),
        (Side::Right, x >= d.right()),
        (Side::Above, y <= d.y),
        (Side::Below, y >= d.bottom()),
    ];
    candidates
        .into_iter()
        .find(|(s, hit)| *hit && active & side_bit(*s) != 0)
        .map(|(s, _)| s)
}

fn mouse_button_of(msg: u32, data: u32) -> Option<(MouseButton, bool)> {
    let x = || {
        if (data >> 16) & 0xFFFF == 1 {
            MouseButton::Back
        } else {
            MouseButton::Forward
        }
    };
    match msg {
        WM_LBUTTONDOWN => Some((MouseButton::Left, true)),
        WM_LBUTTONUP => Some((MouseButton::Left, false)),
        WM_RBUTTONDOWN => Some((MouseButton::Right, true)),
        WM_RBUTTONUP => Some((MouseButton::Right, false)),
        WM_MBUTTONDOWN => Some((MouseButton::Middle, true)),
        WM_MBUTTONUP => Some((MouseButton::Middle, false)),
        WM_XBUTTONDOWN => Some((x(), true)),
        WM_XBUTTONUP => Some((x(), false)),
        _ => None,
    }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: for WH_MOUSE_LL with code >= 0, lparam points to a valid
        // MSLLHOOKSTRUCT for the duration of the call.
        let info = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        if info.flags & LLMHF_INJECTED == 0 && handle_mouse(wparam as u32, info) {
            return 1;
        }
    }
    // SAFETY: forwarding the unchanged arguments to the next hook.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// Returns true if the event must be swallowed.
fn handle_mouse(msg: u32, info: &MSLLHOOKSTRUCT) -> bool {
    STATE.with_borrow_mut(|st| {
        let (x, y) = (info.pt.x, info.pt.y);
        if !st.captured {
            if let Some((b, pressed)) = mouse_button_of(msg, info.mouseData) {
                let bit = 1u8 << b.bit();
                if pressed {
                    st.local_buttons |= bit;
                } else {
                    st.local_buttons &= !bit;
                }
                return false;
            }
            if msg != WM_MOUSEMOVE || st.local_buttons != 0 {
                return false;
            }
            let d = virtual_desktop();
            let Some(side) = touching_edge(d, x, y) else {
                return false;
            };
            let at = Point::new(x.clamp(d.x, d.right()), y.clamp(d.y, d.bottom()));
            st.captured = true;
            st.chord.reset();
            st.anchor = centre(d);
            // SAFETY: SetCursorPos has no memory-safety preconditions.
            unsafe { SetCursorPos(st.anchor.0, st.anchor.1) };
            emit(CaptureEvent::Entered { side, at });
            return true;
        }
        match msg {
            WM_MOUSEMOVE => {
                let (dx, dy) = (x - st.anchor.0, y - st.anchor.1);
                if dx != 0 || dy != 0 {
                    emit(CaptureEvent::Motion {
                        dx: f64::from(dx),
                        dy: f64::from(dy),
                    });
                }
            }
            WM_MOUSEWHEEL => emit(CaptureEvent::Wheel {
                dx: 0,
                dy: i32::from((info.mouseData >> 16) as u16 as i16),
            }),
            WM_MOUSEHWHEEL => emit(CaptureEvent::Wheel {
                dx: i32::from((info.mouseData >> 16) as u16 as i16),
                dy: 0,
            }),
            _ => {
                if let Some((button, pressed)) = mouse_button_of(msg, info.mouseData) {
                    emit(CaptureEvent::Button { button, pressed });
                }
            }
        }
        true
    })
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: for WH_KEYBOARD_LL with code >= 0, lparam points to a valid
        // KBDLLHOOKSTRUCT for the duration of the call.
        let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        if info.flags & LLKHF_INJECTED == 0 && handle_key(wparam as u32, info) {
            return 1;
        }
    }
    // SAFETY: forwarding the unchanged arguments to the next hook.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

fn win_key(info: &KBDLLHOOKSTRUCT) -> WinKey {
    match info.vkCode {
        vk if vk == u32::from(VK_PAUSE) => WinKey::Pause,
        vk if vk == u32::from(VK_NUMLOCK) => WinKey::NumLock,
        _ => WinKey::Scan {
            scan: info.scanCode as u16,
            extended: info.flags & LLKHF_EXTENDED != 0,
        },
    }
}

fn handle_key(msg: u32, info: &KBDLLHOOKSTRUCT) -> bool {
    let pressed = info.flags & LLKHF_UP == 0 && (msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN);
    STATE.with_borrow_mut(|st| {
        let slot = HookState::key_bit(info.vkCode);
        if !st.captured {
            if let Some((i, bit)) = slot {
                if pressed {
                    st.local_keys[i] |= bit;
                } else {
                    st.local_keys[i] &= !bit;
                }
            }
            return false;
        }
        // Key-up of a key that went down before capture: deliver locally.
        if !pressed
            && let Some((i, bit)) = slot
            && st.local_keys[i] & bit != 0
        {
            st.local_keys[i] &= !bit;
            return false;
        }
        if let Some(usage) = keymap::win_to_hid(win_key(info)) {
            let usage = HidUsage(usage);
            if st.chord.feed(usage, pressed) {
                emit(CaptureEvent::Emergency);
            } else {
                emit(CaptureEvent::Key { usage, pressed });
            }
        }
        true
    })
}

fn hook_thread_main() {
    // SAFETY: plain Win32 calls on this thread. The hook procedures have the
    // required `extern "system"` signature; a null module handle is valid
    // for low-level hooks of the current process.
    unsafe {
        HOOK_THREAD.store(GetCurrentThreadId(), Ordering::Release);
        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), std::ptr::null_mut(), 0);
        let kbd = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), std::ptr::null_mut(), 0);
        if mouse.is_null() || kbd.is_null() {
            tracing::error!(
                error = %std::io::Error::last_os_error(),
                "failed to install low-level input hooks"
            );
        } else {
            tracing::info!("low-level input hooks installed");
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.message == MSG_RELEASE {
                let x = (msg.wParam as u32) as i32;
                let y = (msg.lParam as u32) as i32;
                STATE.with_borrow_mut(|st| {
                    st.captured = false;
                    st.chord.reset();
                });
                SetCursorPos(x, y);
            }
        }
        if !mouse.is_null() {
            UnhookWindowsHookEx(mouse);
        }
        if !kbd.is_null() {
            UnhookWindowsHookEx(kbd);
        }
    }
}

/// Handle to the hook thread.
#[derive(Debug)]
pub struct WindowsCapture {
    _thread: std::thread::JoinHandle<()>,
}

impl WindowsCapture {
    /// Start the hook thread. Only one capture may exist per process.
    pub fn start(events: mpsc::Sender<CaptureEvent>) -> std::io::Result<Self> {
        if EVENTS.set(events).is_err() {
            return Err(std::io::Error::other("input capture already started"));
        }
        let thread = std::thread::Builder::new()
            .name("mf-input-hooks".into())
            .spawn(hook_thread_main)?;
        Ok(Self { _thread: thread })
    }

    /// Set which edges have a connected peer behind them.
    pub fn set_sides(&self, sides: &[Side]) {
        let mask = sides.iter().fold(0u8, |m, s| m | side_bit(*s));
        ACTIVE_SIDES.store(mask, Ordering::Relaxed);
    }

    /// End capture and put the cursor at `at`.
    pub fn release(&self, at: Point) {
        let tid = HOOK_THREAD.load(Ordering::Acquire);
        if tid == 0 {
            return;
        }
        // SAFETY: posting a thread message has no memory-safety preconditions.
        unsafe {
            PostThreadMessageW(
                tid,
                MSG_RELEASE,
                at.x as u32 as WPARAM,
                at.y as u32 as LPARAM,
            );
        }
    }

    pub fn desktop(&self) -> Rect {
        virtual_desktop()
    }

    pub fn cursor(&self) -> Option<Point> {
        let mut p = POINT { x: 0, y: 0 };
        // SAFETY: `p` is a valid, writable POINT.
        (unsafe { GetCursorPos(&mut p) } != 0).then(|| Point::new(p.x, p.y))
    }
}

impl Drop for WindowsCapture {
    fn drop(&mut self) {
        let tid = HOOK_THREAD.load(Ordering::Acquire);
        if tid != 0 {
            // SAFETY: posting WM_QUIT ends the hook thread's message loop.
            unsafe { PostThreadMessageW(tid, WM_QUIT, 0, 0) };
        }
    }
}

// -------------------------------------------------------------- injection

/// Injects input with `SendInput`.
#[derive(Debug)]
pub struct SendInputInjector {
    desktop: Rect,
}

impl SendInputInjector {
    pub fn new() -> Self {
        Self {
            desktop: virtual_desktop(),
        }
    }
}

impl Default for SendInputInjector {
    fn default() -> Self {
        Self::new()
    }
}

fn send(inputs: &[INPUT]) -> std::io::Result<()> {
    // SAFETY: `inputs` is a valid slice of initialized INPUT structures and
    // cbSize is the size of one INPUT.
    let n = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
    };
    if n as usize == inputs.len() {
        Ok(())
    } else {
        // Typically UIPI: the foreground window belongs to an elevated process.
        Err(std::io::Error::last_os_error())
    }
}

fn mouse_input(flags: u32, dx: i32, dy: i32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn key_input(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Map a virtual-desktop coordinate to SendInput's 0..=65535 range.
fn normalize(v: i32, lo: i32, len: i32) -> i32 {
    if len <= 1 {
        return 0;
    }
    let off = i64::from((v - lo).clamp(0, len - 1));
    ((off * 65535 + i64::from(len - 1) / 2) / i64::from(len - 1)) as i32
}

impl Injector for SendInputInjector {
    fn desktop(&self) -> Rect {
        self.desktop
    }

    fn set_desktop(&mut self, rect: Rect) {
        self.desktop = rect;
    }

    fn move_to(&mut self, p: Point) -> std::io::Result<()> {
        let d = self.desktop;
        send(&[mouse_input(
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            normalize(p.x, d.x, d.w),
            normalize(p.y, d.y, d.h),
            0,
        )])
    }

    fn button(&mut self, button: MouseButton, pressed: bool) -> std::io::Result<()> {
        let (down, up, data) = match button {
            MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
            MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
            MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
            MouseButton::Back => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 1),
            MouseButton::Forward => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 2),
        };
        send(&[mouse_input(if pressed { down } else { up }, 0, 0, data)])
    }

    fn wheel(&mut self, dx: i32, dy: i32) -> std::io::Result<()> {
        if dy != 0 {
            send(&[mouse_input(MOUSEEVENTF_WHEEL, 0, 0, dy)])?;
        }
        if dx != 0 {
            send(&[mouse_input(MOUSEEVENTF_HWHEEL, 0, 0, dx)])?;
        }
        Ok(())
    }

    fn key(&mut self, usage: HidUsage, pressed: bool) -> std::io::Result<()> {
        let up = if pressed { 0 } else { KEYEVENTF_KEYUP };
        let input = match keymap::hid_to_win(usage.0) {
            Some(WinKey::Scan { scan, extended }) => key_input(
                0,
                scan,
                KEYEVENTF_SCANCODE | up | if extended { KEYEVENTF_EXTENDEDKEY } else { 0 },
            ),
            Some(WinKey::Pause) => key_input(VK_PAUSE, 0, up),
            Some(WinKey::NumLock) => key_input(VK_NUMLOCK, 0, KEYEVENTF_EXTENDEDKEY | up),
            None => return Ok(()),
        };
        send(&[input])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization() {
        assert_eq!(normalize(0, 0, 1920), 0);
        assert_eq!(normalize(1919, 0, 1920), 65535);
        assert_eq!(normalize(-1920, -1920, 3840), 0);
    }
}
