//! Linux environment probe. Read-only: it opens device nodes to test access
//! and closes them immediately; it never grabs devices or creates uinput
//! devices.

use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::Path;

use crate::parse;
use crate::report::{
    DeviceAccess, DisplayServer, Finding, InputDevice, InputDeviceKind, LinuxReport, Severity,
};

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|s| !s.is_empty())
}

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

pub(crate) fn hostname() -> Option<String> {
    read("/proc/sys/kernel/hostname").map(|s| s.trim().to_owned())
}

fn access(path: &Path, write: bool) -> DeviceAccess {
    match OpenOptions::new().read(!write).write(write).open(path) {
        Ok(_) => DeviceAccess::Ok,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => DeviceAccess::PermissionDenied,
        Err(e) if e.kind() == ErrorKind::NotFound => DeviceAccess::Missing,
        Err(_) => DeviceAccess::Error,
    }
}

fn uinput_access() -> DeviceAccess {
    match access(Path::new("/dev/uinput"), true) {
        DeviceAccess::Missing => access(Path::new("/dev/input/uinput"), true),
        other => other,
    }
}

fn in_group(name: &str) -> bool {
    let Some(gid) = read("/etc/group").and_then(|g| parse::group_gid(&g, name)) else {
        return false;
    };
    // SAFETY: getgroups(0, NULL) only returns the number of supplementary
    // groups; it does not write through the null pointer.
    let n = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    let Ok(len) = usize::try_from(n) else {
        return false;
    };
    let mut groups = vec![libc::gid_t::default(); len];
    // SAFETY: `groups` has exactly `n` writable elements, matching the size
    // argument, so getgroups cannot write out of bounds.
    let got = unsafe { libc::getgroups(n, groups.as_mut_ptr()) };
    let Ok(got) = usize::try_from(got) else {
        return false;
    };
    // SAFETY: getegid has no preconditions and cannot fail.
    let egid = unsafe { libc::getegid() };
    egid == gid || groups[..got.min(len)].contains(&gid)
}

fn on_path(exe: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(exe).is_file()))
        .unwrap_or(false)
}

pub fn probe() -> LinuxReport {
    let session_type = env("XDG_SESSION_TYPE");
    let wayland_display = env("WAYLAND_DISPLAY");
    let x11_display = env("DISPLAY");
    let display_server = parse::display_server(
        session_type.as_deref(),
        wayland_display.as_deref(),
        x11_display.as_deref(),
    );

    let input_devices = read("/proc/bus/input/devices")
        .map(|t| parse::parse_proc_input_devices(&t))
        .unwrap_or_default()
        .into_iter()
        .map(|d| InputDevice {
            access: d
                .event_node
                .as_deref()
                .map_or(DeviceAccess::Missing, |n| access(Path::new(n), false)),
            name: d.name,
            node: d.event_node,
            kind: d.kind,
        })
        .collect();

    LinuxReport {
        distro: read("/etc/os-release").and_then(|t| parse::os_release_pretty_name(&t)),
        kernel: read("/proc/sys/kernel/osrelease").map(|s| s.trim().to_owned()),
        display_server,
        session_type,
        desktop: env("XDG_CURRENT_DESKTOP"),
        wayland_display,
        x11_display,
        // SAFETY: geteuid has no preconditions and cannot fail.
        is_root: unsafe { libc::geteuid() } == 0,
        in_input_group: in_group("input"),
        uinput: uinput_access(),
        input_devices,
        clipboard_tools: ["wl-copy", "wl-paste", "xclip", "xsel"]
            .into_iter()
            .filter(|t| on_path(t))
            .map(str::to_owned)
            .collect(),
    }
}

pub fn findings(r: &LinuxReport) -> Vec<Finding> {
    let mut f = Vec::new();
    if r.is_root {
        f.push(Finding::new(
            Severity::Warning,
            "linux.running_as_root",
            "Running as root. MukiraFlow is designed to run as the desktop user; only device access is granted via udev rules.",
        ));
    }
    match r.uinput {
        DeviceAccess::Ok => {}
        DeviceAccess::PermissionDenied => f.push(Finding::new(
            Severity::Blocker,
            "linux.uinput.no_access",
            "/dev/uinput exists but is not writable by this user, so remote input cannot be injected. See docs/BUILDING_LINUX.md for the udev rule.",
        )),
        DeviceAccess::Missing => f.push(Finding::new(
            Severity::Blocker,
            "linux.uinput.missing",
            "/dev/uinput not found. The uinput kernel module is not loaded (try `sudo modprobe uinput`).",
        )),
        DeviceAccess::Error => f.push(Finding::new(
            Severity::Blocker,
            "linux.uinput.error",
            "/dev/uinput could not be opened for an unexpected reason.",
        )),
    }
    // Sharing this machine's keyboard and mouse: on Wayland the
    // InputCapture portal needs no device access (the user approves it in a
    // dialog). evdev read access only matters elsewhere, and is a warning:
    // the machine can still be controlled.
    if r.display_server != DisplayServer::Wayland {
        let usable = |k| {
            r.input_devices
                .iter()
                .any(|d| d.kind == k && d.access == DeviceAccess::Ok)
        };
        for (kind, code, what) in [
            (
                InputDeviceKind::Keyboard,
                "linux.evdev.no_keyboard",
                "keyboard",
            ),
            (
                InputDeviceKind::Pointer,
                "linux.evdev.no_pointer",
                "pointing device",
            ),
        ] {
            if !usable(kind) {
                f.push(Finding::new(
                    Severity::Warning,
                    code,
                    format!(
                        "No readable {what} event device: this machine can be controlled, but sharing its own {what} is not supported in this session yet."
                    ),
                ));
            }
        }
    }
    match r.display_server {
        DisplayServer::Wayland => f.push(Finding::new(
            Severity::Info,
            "linux.wayland",
            "Wayland session. Injection uses uinput (validated on KDE Plasma 6.3). Sharing this machine's keyboard and mouse uses the XDG InputCapture portal (verified on KDE Plasma 6.3; MUKIRAFLOW_CAPTURE=off turns it off).",
        )),
        DisplayServer::X11 => f.push(Finding::new(
            Severity::Info,
            "linux.x11",
            "X11 session.",
        )),
        DisplayServer::Tty | DisplayServer::Unknown => f.push(Finding::new(
            Severity::Warning,
            "linux.no_graphical_session",
            "No graphical session detected in this process's environment (started over SSH or as a service?). Display-dependent checks are incomplete.",
        )),
    }
    if r.clipboard_tools.is_empty() {
        f.push(Finding::new(
            Severity::Info,
            "linux.clipboard.no_tools",
            "No wl-clipboard/xclip/xsel found. Clipboard sharing (Milestone 5) will need a backend.",
        ));
    }
    f.sort_by_key(|x| x.severity);
    f
}
