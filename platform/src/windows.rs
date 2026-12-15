//! Windows environment probe (read-only Win32 queries).

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{
    BOOL, CloseHandle, ERROR_SUCCESS, HANDLE, LPARAM, RECT, TRUE,
};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows_sys::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenIntegrityLevel,
};
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, DPI_AWARENESS_PER_MONITOR_AWARE,
    GetAwarenessFromDpiAwarenessContext, GetDpiForMonitor, GetThreadDpiAwarenessContext,
    MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};

use crate::report::{Finding, IntegrityLevel, Monitor, Severity, WindowsReport};

/// `MONITORINFOF_PRIMARY` (winuser.h).
const MONITORINFOF_PRIMARY: u32 = 1;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

const CURRENT_VERSION_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

fn reg_string(value: &str) -> Option<String> {
    let key = wide(CURRENT_VERSION_KEY);
    let name = wide(value);
    let mut buf = [0u16; 256];
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: key/name are NUL-terminated UTF-16 strings that outlive the
    // call; `buf` is writable for `size` bytes and RegGetValueW writes at
    // most `size` bytes, updating `size` with the byte count written.
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast::<c_void>(),
            &mut size,
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let chars = (size as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..chars]);
    Some(s.trim_end_matches('\0').to_owned())
}

fn reg_dword(value: &str) -> Option<u32> {
    let key = wide(CURRENT_VERSION_KEY);
    let name = wide(value);
    let mut out = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: as in `reg_string`; the destination is a u32 of `size` bytes.
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut out as *mut u32).cast::<c_void>(),
            &mut size,
        )
    };
    (rc == ERROR_SUCCESS).then_some(out)
}

/// Mandatory integrity level of this process.
///
/// Relevant because `SendInput` is subject to UIPI: a process may only inject
/// into windows at an equal or lower integrity level.
fn integrity_level() -> IntegrityLevel {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no
    // closing; `token` is a valid out-pointer.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return IntegrityLevel::Unknown;
    }
    // TOKEN_MANDATORY_LABEL is followed by the SID it points to; 128 bytes
    // (as u64 for alignment) is ample for any SID.
    let mut buf = [0u64; 16];
    let mut needed = 0u32;
    // SAFETY: `token` is a valid token handle opened with TOKEN_QUERY; `buf`
    // is writable for the size passed; `needed` is a valid out-pointer.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenIntegrityLevel,
            buf.as_mut_ptr().cast::<c_void>(),
            std::mem::size_of_val(&buf) as u32,
            &mut needed,
        )
    };
    let level = if ok == 0 {
        IntegrityLevel::Unknown
    } else {
        // SAFETY: on success the buffer starts with a TOKEN_MANDATORY_LABEL
        // whose Sid points into the same buffer, which is still alive. The
        // buffer is 8-byte aligned, satisfying the struct's alignment.
        let rid = unsafe {
            let label = &*(buf.as_ptr().cast::<TOKEN_MANDATORY_LABEL>());
            let sid = label.Label.Sid;
            let count = *GetSidSubAuthorityCount(sid);
            *GetSidSubAuthority(sid, u32::from(count).saturating_sub(1))
        };
        // SECURITY_MANDATORY_*_RID values from winnt.h.
        match rid {
            0x0000..0x1000 => IntegrityLevel::Untrusted,
            0x1000..0x2000 => IntegrityLevel::Low,
            0x2000..0x3000 => IntegrityLevel::Medium,
            0x3000..0x4000 => IntegrityLevel::High,
            _ => IntegrityLevel::System,
        }
    };
    // SAFETY: `token` was opened above and is closed exactly once.
    unsafe { CloseHandle(token) };
    level
}

unsafe extern "system" fn monitor_cb(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the `&mut Vec<Monitor>` passed to
    // EnumDisplayMonitors below, valid for the duration of the enumeration.
    let out = unsafe { &mut *(data as *mut Vec<Monitor>) };
    // SAFETY: MONITORINFOEXW is plain data; zero is a valid bit pattern.
    let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `m` comes from the enumerator; `info` is a correctly sized
    // MONITORINFOEXW announced via cbSize.
    if unsafe { GetMonitorInfoW(m, (&mut info as *mut MONITORINFOEXW).cast::<MONITORINFO>()) } == 0
    {
        return TRUE;
    }
    let (mut dx, mut dy) = (0u32, 0u32);
    // SAFETY: valid monitor handle and out-pointers.
    let dpi =
        (unsafe { GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) } >= 0).then_some(dx);
    let r = info.monitorInfo.rcMonitor;
    let name_len = info.szDevice.iter().position(|c| *c == 0).unwrap_or(32);
    out.push(Monitor {
        device: String::from_utf16_lossy(&info.szDevice[..name_len]),
        primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        x: r.left,
        y: r.top,
        width: r.right - r.left,
        height: r.bottom - r.top,
        dpi,
    });
    TRUE
}

fn monitors() -> Vec<Monitor> {
    let mut out: Vec<Monitor> = Vec::new();
    // SAFETY: the callback only dereferences `data` as the Vec passed here,
    // which outlives this synchronous call.
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(monitor_cb),
            &mut out as *mut Vec<Monitor> as LPARAM,
        );
    }
    out
}

/// Opt this process into per-monitor-v2 DPI awareness so monitor geometry is
/// reported in physical pixels. Must be called before any window is created.
/// Returns false if awareness was already set (e.g. by a manifest).
pub fn enable_per_monitor_dpi_awareness() -> bool {
    // SAFETY: no pointers involved; failure is reported by return value.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) != 0 }
}

fn per_monitor_dpi_aware() -> bool {
    // SAFETY: both calls are side-effect-free queries on the current thread.
    unsafe {
        GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext())
            == DPI_AWARENESS_PER_MONITOR_AWARE
    }
}

/// The registry's `ProductName` still says "Windows 10" on Windows 11; the
/// build number (>= 22000) is the authoritative distinction.
fn product_name(raw: Option<String>, build: Option<u32>) -> Option<String> {
    match (raw, build) {
        (Some(p), Some(b)) if b >= 22000 && p.starts_with("Windows 10") => {
            Some(p.replacen("Windows 10", "Windows 11", 1))
        }
        (p, _) => p,
    }
}

pub fn probe() -> WindowsReport {
    let build = reg_string("CurrentBuildNumber").and_then(|s| s.parse().ok());
    WindowsReport {
        product: product_name(reg_string("ProductName"), build),
        display_version: reg_string("DisplayVersion"),
        build,
        ubr: reg_dword("UBR"),
        integrity: integrity_level(),
        // SAFETY: simple metric query.
        remote_session: unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0,
        per_monitor_dpi_aware: per_monitor_dpi_aware(),
        monitors: monitors(),
    }
}

pub fn findings(r: &WindowsReport) -> Vec<Finding> {
    let mut f = Vec::new();
    match r.build {
        Some(b) if b >= 22000 => {}
        Some(b) => f.push(Finding::new(
            Severity::Warning,
            "windows.not_win11",
            format!("Windows build {b} is older than Windows 11 (22000). Only Windows 11 is a supported target."),
        )),
        None => {}
    }
    match r.integrity {
        IntegrityLevel::Medium => f.push(Finding::new(
            Severity::Info,
            "windows.integrity.medium",
            "Running at Medium integrity. Windows blocks injected input into elevated (administrator) windows and the secure desktop (UAC prompts, lock screen) from this level.",
        )),
        IntegrityLevel::High | IntegrityLevel::System => f.push(Finding::new(
            Severity::Warning,
            "windows.integrity.elevated",
            "Running elevated. MukiraFlow does not need administrator rights for normal operation.",
        )),
        _ => {}
    }
    if r.remote_session {
        f.push(Finding::new(
            Severity::Warning,
            "windows.remote_session",
            "Running inside a Remote Desktop session; local input hooks and injection behave differently there.",
        ));
    }
    if !r.per_monitor_dpi_aware {
        f.push(Finding::new(
            Severity::Warning,
            "windows.dpi_unaware",
            "Process is not per-monitor DPI aware; reported monitor geometry may be scaled.",
        ));
    }
    if r.monitors.is_empty() {
        f.push(Finding::new(
            Severity::Blocker,
            "windows.no_monitors",
            "No monitors enumerated.",
        ));
    }
    f.sort_by_key(|x| x.severity);
    f
}

#[cfg(test)]
mod tests {
    use super::product_name;

    #[test]
    fn corrects_windows_11_product_name() {
        let p = |s: &str| Some(s.to_owned());
        assert_eq!(
            product_name(p("Windows 10 Pro"), Some(22621)),
            p("Windows 11 Pro")
        );
        assert_eq!(
            product_name(p("Windows 10 Pro"), Some(19045)),
            p("Windows 10 Pro")
        );
        assert_eq!(product_name(p("Windows 10 Pro"), None), p("Windows 10 Pro"));
        assert_eq!(product_name(None, Some(22621)), None);
    }
}
